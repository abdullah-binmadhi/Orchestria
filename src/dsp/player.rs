//! Real-Time Audio Track Player in Pure Rust using `symphonia` (with `ffmpeg` fallback).
//!
//! ## Architecture (Separated Playback & Preparation)
//! - **Streaming Playback Path (Bounded PCM Ring):** `start_streaming_file()` decodes audio on a
//!   cancellable background worker directly into a bounded lock-free stereo PCM ring
//!   (`STREAM_RING_CAPACITY = 131,072` frames, ~2.73 s at 48 kHz = 1 MiB) using a stateful
//!   `FixedRateConverter` when source and device sample rates differ. Playback begins as soon as
//!   the prefill watermark is reached, and switching tracks cancels any in-flight decode immediately.
//! - **Starvation Recovery:** If the bounded streaming ring runs dry before EOF, `read_frames()`
//!   fades smoothly to silence over 128 samples, counts the starvation event, and recovers with a
//!   clickless 128-sample fade-in once refilled above the recovery watermark.
//! - **Whole-Buffer Editing Path (Lock-Free Slot Bank):** Editor previews (`load_pcm_buffer`),
//!   offline/synchronous loads (`load_file`), and A-B loop playback read from a 4-slot wait-free
//!   hazard-pinned buffer bank (`LockFreePcmBank`). The audio callback NEVER takes a `Mutex`, NEVER
//!   allocates, and NEVER frees retired buffers (reclamation occurs exclusively on the control thread).

mod controls;
mod decode;
mod load;
mod pcm_bank;
mod realtime;
mod ring;
mod session;

#[cfg(test)]
pub(crate) mod test_support;
#[cfg(test)]
mod tests;

pub use decode::decode_whole_file;
use pcm_bank::LockFreePcmBank;
pub(crate) use ring::BoundedStreamRing;

use super::callback_metrics::{create_snapshot_channel, SnapshotReader, SnapshotWriter};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

/// Bounded streaming PCM ring capacity in stereo frames (power of two: 131,072f ~= 2.73s @ 48 kHz, 1 MiB).
pub const STREAM_RING_CAPACITY: usize = 131_072;
/// Prefill watermark before streaming playback begins or recovers after starvation.
pub const STREAM_PREFILL_WATERMARK: usize = 2_048;
/// Maximum queued completion reports retained for background async loads.
pub const MAX_ASYNC_LOAD_RESULTS: usize = 64;
/// Maximum concurrent background streaming decode worker threads per `TrackPlayer`.
pub const MAX_DECODE_WORKERS: usize = 2;

const MODE_IN_MEMORY: u8 = 0;
const MODE_STREAMING_RING: u8 = 1;

const NO_COMPLETION: u64 = 0;

/// Logical subsystem that owns the active `TrackPlayer` session.
/// Tracked independently of UI workspace focus and queue indices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlaybackOwner {
    #[default]
    None,
    Library,
    Editor,
    StreamingHub,
}

/// Immutable identity captured when a playback session becomes authoritative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PlaybackSession {
    /// Monotonic player generation (`decode_generation`).
    pub generation: u64,
    /// Owning subsystem independent of workspace focus.
    pub owner: PlaybackOwner,
    /// Opaque owner-local correlation id (e.g., streaming `entry_id`).
    pub owner_entry_id: u64,
    /// Opaque owner-local context id (e.g., streaming `queue_generation`).
    pub owner_context_id: u64,
}

/// End-of-track event bound to the session that produced the final frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackCompletion {
    pub session: PlaybackSession,
}

struct SessionState {
    generation: u64,
    owner: PlaybackOwner,
    owner_entry_id: u64,
    owner_context_id: u64,
    desired_playing: bool,
    streaming_needs_reopen: bool,
    last_completed_gen: Option<u64>,
    session_writer: SnapshotWriter<PlaybackSession>,
}

#[derive(Debug, Clone)]
pub struct TrackInfo {
    pub file_path: PathBuf,
    pub title: String,
    pub artist: String,
    pub duration_secs: f32,
    pub sample_rate: u32,
    pub channels: u32,
    pub format: String,
}

/// Classified playback preparation failure so callers never confuse cancellation,
/// missing files, missing external decoders, and corrupt cache entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackErrorKind {
    Cancelled,
    MissingFile,
    CorruptCache,
    MissingDecoder,
    DecoderFailed,
}

/// Non-blocking completion report produced by the cancellable background decode worker.
#[derive(Debug, Clone)]
pub struct AsyncLoadResult {
    pub generation: u64,
    pub owner: PlaybackOwner,
    pub owner_entry_id: u64,
    pub owner_context_id: u64,
    pub path: PathBuf,
    pub autoplay: bool,
    pub error_kind: Option<PlaybackErrorKind>,
    pub result: Result<TrackInfo, String>,
}

struct DecodeRequest {
    gen: u64,
    path: PathBuf,
    start_secs: f32,
    target_sr: u32,
    duration_hint_secs: Option<f32>,
}

struct DecodePoolState {
    active_workers: usize,
    pending: Option<DecodeRequest>,
}

#[derive(Clone)]
struct DecodeWorkerShared {
    stream_ring: Arc<BoundedStreamRing>,
    decode_generation: Arc<AtomicU64>,
    session_state: Arc<Mutex<SessionState>>,
    session_play_state: Arc<AtomicU64>,
    is_loading: Arc<AtomicBool>,
    track_info: Arc<Mutex<Option<TrackInfo>>>,
    async_load_results: Arc<Mutex<VecDeque<AsyncLoadResult>>>,
    playback_mode: Arc<AtomicU8>,
    active_children: Arc<Mutex<Vec<(u64, Child)>>>,
    decode_pool: Arc<Mutex<DecodePoolState>>,
    #[cfg(test)]
    async_gate: Arc<Mutex<Option<test_support::DecodeGate>>>,
    #[cfg(test)]
    ffmpeg_bin_override: Arc<Mutex<Option<std::ffi::OsString>>>,
}

struct RateAnchor {
    /// Target-rate frame position when `exact_secs` was last recorded.
    frame: usize,
    /// Exact wall-clock position in seconds (avoids cumulative rounding drift across repeated rate switches).
    exact_secs: f64,
}

pub struct TrackPlayer {
    /// Original unmodified decoded PCM frames & sample rate retained for whole-buffer loads so
    /// repeated device sample-rate switches resample directly from source without compounding damage.
    source_samples: Arc<Mutex<Option<(Vec<[f32; 2]>, u32)>>>,
    /// Lock-free 4-slot active PCM bank for whole-buffer / Editor playback (zero RT mutexes).
    pcm_bank: Arc<LockFreePcmBank>,
    /// Bounded lock-free SPSC PCM ring fed by the cancellable background decode worker.
    stream_ring: Arc<BoundedStreamRing>,
    /// Active playback source (`MODE_IN_MEMORY` vs `MODE_STREAMING_RING`).
    playback_mode: Arc<AtomicU8>,
    /// Monotonic generation used to cancel in-flight background decodes immediately.
    decode_generation: Arc<AtomicU64>,
    /// Linearizes session replacement, validation, publication, errors, and completion delivery.
    /// Lock ordering: always acquire `session_state` before `async_load_results`, `track_info`,
    /// `streaming_path`, or `source_samples`. Never locked on the real-time audio thread.
    session_state: Arc<Mutex<SessionState>>,
    /// Wait-free/lock-free snapshot of the active `PlaybackSession` read on the audio thread.
    active_session_rx: SnapshotReader<PlaybackSession>,
    /// Encoded completion generation (`0` = none, `gen + 1` = EOF reached for `gen`).
    pending_completion_gen: Arc<AtomicU64>,
    /// Path of the currently streaming file (used for seek / rate-switch re-open).
    streaming_path: Arc<Mutex<Option<PathBuf>>>,
    /// Known/probed duration hint in seconds for the currently streaming file (preserved across seeks & rate switches).
    streaming_duration_hint: Arc<Mutex<Option<f32>>>,
    /// Non-blocking bounded queue of completed async load reports polled by UI event loops.
    async_load_results: Arc<Mutex<VecDeque<AsyncLoadResult>>>,
    /// Bounded decode worker pool state (`active_workers <= MAX_DECODE_WORKERS`) with coalesced pending request.
    decode_pool: Arc<Mutex<DecodePoolState>>,
    /// Live `ffmpeg` child handles keyed by decode generation for off-UI cancellation & reaping.
    active_children: Arc<Mutex<Vec<(u64, Child)>>>,
    /// Lazy single-thread process reaper channel (never executes `kill`/`wait` on UI thread).
    reaper_tx: Arc<Mutex<Option<std::sync::mpsc::Sender<Child>>>>,
    #[cfg(test)]
    pub(crate) decode_gate: Mutex<Option<test_support::DecodeGate>>,
    #[cfg(test)]
    pub(crate) async_gate: Arc<Mutex<Option<test_support::DecodeGate>>>,
    #[cfg(test)]
    pub(crate) ffmpeg_bin_override: Arc<Mutex<Option<std::ffi::OsString>>>,
    is_loading: Arc<AtomicBool>,
    position: Arc<AtomicUsize>,
    position_anchor: Arc<Mutex<Option<RateAnchor>>>,
    session_play_state: Arc<AtomicU64>,
    track_info: Arc<Mutex<Option<TrackInfo>>>,
    volume: Arc<AtomicUsize>,
    target_sample_rate: Arc<AtomicU32>,
    has_finished: Arc<AtomicBool>,
    loop_enabled: Arc<AtomicBool>,
    loop_start_frame: Arc<AtomicUsize>,
    loop_end_frame: Arc<AtomicUsize>,
    loop_anchor: Arc<Mutex<Option<(RateAnchor, RateAnchor)>>>,
}

impl Default for TrackPlayer {
    fn default() -> Self {
        Self::new(48000.0)
    }
}

fn build_track_info(path: &Path, duration_secs: f32, sample_rate: u32) -> TrackInfo {
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track");
    let format_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("audio")
        .to_uppercase();

    let (artist, title) = if let Some((a, t)) = file_stem.split_once(" - ") {
        (a.trim().to_string(), t.trim().to_string())
    } else {
        ("Unknown Artist".to_string(), file_stem.to_string())
    };

    TrackInfo {
        file_path: path.to_path_buf(),
        title,
        artist,
        duration_secs,
        sample_rate,
        channels: 2,
        format: format_ext,
    }
}

impl TrackPlayer {
    pub fn new(target_sample_rate: f32) -> Self {
        let (saved_pct, _) = crate::dsp::volume_storage::load_volume_settings();
        let (session_writer, active_session_rx) =
            create_snapshot_channel(PlaybackSession::default());
        Self {
            source_samples: Arc::new(Mutex::new(None)),
            pcm_bank: Arc::new(LockFreePcmBank::new()),
            stream_ring: Arc::new(BoundedStreamRing::new(STREAM_RING_CAPACITY)),
            playback_mode: Arc::new(AtomicU8::new(MODE_IN_MEMORY)),
            decode_generation: Arc::new(AtomicU64::new(0)),
            session_state: Arc::new(Mutex::new(SessionState {
                generation: 0,
                owner: PlaybackOwner::None,
                owner_entry_id: 0,
                owner_context_id: 0,
                desired_playing: false,
                streaming_needs_reopen: false,
                last_completed_gen: None,
                session_writer,
            })),
            active_session_rx,
            pending_completion_gen: Arc::new(AtomicU64::new(NO_COMPLETION)),
            streaming_path: Arc::new(Mutex::new(None)),
            streaming_duration_hint: Arc::new(Mutex::new(None)),
            async_load_results: Arc::new(Mutex::new(VecDeque::new())),
            decode_pool: Arc::new(Mutex::new(DecodePoolState {
                active_workers: 0,
                pending: None,
            })),
            active_children: Arc::new(Mutex::new(Vec::new())),
            reaper_tx: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            decode_gate: Mutex::new(None),
            #[cfg(test)]
            async_gate: Arc::new(Mutex::new(None)),
            #[cfg(test)]
            ffmpeg_bin_override: Arc::new(Mutex::new(None)),
            is_loading: Arc::new(AtomicBool::new(false)),
            position: Arc::new(AtomicUsize::new(0)),
            position_anchor: Arc::new(Mutex::new(None)),
            session_play_state: Arc::new(AtomicU64::new(0)),
            track_info: Arc::new(Mutex::new(None)),
            volume: Arc::new(AtomicUsize::new(saved_pct)),
            target_sample_rate: Arc::new(
                AtomicU32::new(target_sample_rate.max(1.0).round() as u32),
            ),
            has_finished: Arc::new(AtomicBool::new(false)),
            loop_enabled: Arc::new(AtomicBool::new(false)),
            loop_start_frame: Arc::new(AtomicUsize::new(0)),
            loop_end_frame: Arc::new(AtomicUsize::new(0)),
            loop_anchor: Arc::new(Mutex::new(None)),
        }
    }
}

impl Drop for TrackPlayer {
    fn drop(&mut self) {
        self.decode_generation.fetch_add(1, Ordering::SeqCst);
        Self::reap_stale_children(&self.active_children, &self.reaper_tx, None);
    }
}
