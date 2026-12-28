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

use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use super::callback_metrics::{create_snapshot_channel, SnapshotReader, SnapshotWriter};
use super::resampler::FixedRateConverter;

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
const PCM_SLOTS: usize = 4;
const NO_SLOT: usize = usize::MAX;
const NO_COMPLETION: u64 = 0;
const RAMP_FRAMES: u32 = 128;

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

#[inline]
fn pack_stereo(frame: [f32; 2]) -> u64 {
    (frame[0].to_bits() as u64) | ((frame[1].to_bits() as u64) << 32)
}

#[inline]
fn unpack_stereo(bits: u64) -> [f32; 2] {
    [
        f32::from_bits(bits as u32),
        f32::from_bits((bits >> 32) as u32),
    ]
}

/// 100% safe-Rust lock-free bounded SPSC stereo PCM ring buffer using `AtomicU64`.
///
/// The audio callback pops frames with `&self`, zero mutexes, zero allocations, and zero frees.
pub(crate) struct BoundedStreamRing {
    buf: Box<[AtomicU64]>,
    mask: usize,
    write_pos: AtomicUsize,
    read_pos: AtomicUsize,
    eof: AtomicBool,
    primed: AtomicBool,
    recovering: AtomicBool,
    ramp_pos: AtomicU32, // 0..=RAMP_FRAMES (0 = silent, RAMP_FRAMES = unity)
    last_frame_bits: AtomicU64,
    starvation_events: AtomicU64,
    total_frames_hint: AtomicUsize,
}

impl BoundedStreamRing {
    fn new(capacity: usize) -> Self {
        let cap = capacity.next_power_of_two().max(4096);
        let buf: Vec<AtomicU64> = (0..cap).map(|_| AtomicU64::new(0)).collect();
        Self {
            buf: buf.into_boxed_slice(),
            mask: cap - 1,
            write_pos: AtomicUsize::new(0),
            read_pos: AtomicUsize::new(0),
            eof: AtomicBool::new(false),
            primed: AtomicBool::new(false),
            recovering: AtomicBool::new(false),
            ramp_pos: AtomicU32::new(RAMP_FRAMES),
            last_frame_bits: AtomicU64::new(0),
            starvation_events: AtomicU64::new(0),
            total_frames_hint: AtomicUsize::new(0),
        }
    }

    fn capacity(&self) -> usize {
        self.mask + 1
    }

    fn clear(&self) {
        let w = self.write_pos.load(Ordering::Acquire);
        self.read_pos.store(w, Ordering::Release);
        self.eof.store(false, Ordering::Release);
        self.primed.store(false, Ordering::Release);
        self.recovering.store(false, Ordering::Release);
        self.ramp_pos.store(RAMP_FRAMES, Ordering::Release);
        self.last_frame_bits.store(0, Ordering::Relaxed);
    }

    #[inline]
    fn available(&self) -> usize {
        let w = self.write_pos.load(Ordering::Acquire);
        let r = self.read_pos.load(Ordering::Acquire);
        w.wrapping_sub(r)
    }

    #[inline]
    fn free_slots(&self) -> usize {
        self.capacity().saturating_sub(self.available() + 1)
    }

    /// Pushes as many frames as fit without blocking; returns count written.
    fn push_chunk(&self, frames: &[[f32; 2]]) -> usize {
        let avail_space = self.free_slots();
        let take = frames.len().min(avail_space);
        if take == 0 {
            return 0;
        }
        let mut w = self.write_pos.load(Ordering::Relaxed);
        for &f in &frames[..take] {
            self.buf[w & self.mask].store(pack_stereo(f), Ordering::Relaxed);
            w = w.wrapping_add(1);
        }
        self.write_pos.store(w, Ordering::Release);
        take
    }

    fn mark_eof(&self) {
        self.eof.store(true, Ordering::Release);
    }

    /// Pops frames into `out` on the real-time audio thread with zero locks and zero allocations.
    /// Returns `(frames_written, reached_eof)`.
    #[inline]
    fn pop_realtime(&self, out: &mut [[f32; 2]]) -> (usize, bool) {
        let needed = out.len();
        if needed == 0 {
            return (0, false);
        }

        let avail = self.available();
        let is_eof = self.eof.load(Ordering::Acquire);

        // Wait for prefill watermark on initial start or after starvation recovery
        if !self.primed.load(Ordering::Relaxed) {
            let watermark = STREAM_PREFILL_WATERMARK.min(self.capacity() / 4);
            if avail < watermark && !is_eof {
                // Smoothly finish any fade-out ramp, then emit silence while buffering
                let mut ramp = self.ramp_pos.load(Ordering::Relaxed);
                let mut last = unpack_stereo(self.last_frame_bits.load(Ordering::Relaxed));
                for frame in out.iter_mut() {
                    if ramp > 0 {
                        ramp -= 1;
                        let g = ramp as f32 / RAMP_FRAMES as f32;
                        last = [last[0] * 0.985, last[1] * 0.985];
                        *frame = [last[0] * g, last[1] * g];
                    } else {
                        *frame = [0.0, 0.0];
                    }
                }
                self.ramp_pos.store(ramp, Ordering::Relaxed);
                self.last_frame_bits
                    .store(pack_stereo(last), Ordering::Relaxed);
                return (needed, false);
            }
            if avail == 0 && is_eof {
                out.fill([0.0, 0.0]);
                return (0, true);
            }
            self.primed.store(true, Ordering::Relaxed);
        }

        let take = needed.min(avail);
        let mut r = self.read_pos.load(Ordering::Relaxed);
        let mut recovering = self.recovering.load(Ordering::Relaxed);
        let mut ramp = self.ramp_pos.load(Ordering::Relaxed);
        let mut last = unpack_stereo(self.last_frame_bits.load(Ordering::Relaxed));

        for frame in out[..take].iter_mut() {
            let mut s = unpack_stereo(self.buf[r & self.mask].load(Ordering::Relaxed));
            r = r.wrapping_add(1);
            last = s;
            if recovering {
                if ramp < RAMP_FRAMES {
                    ramp += 1;
                    let g = ramp as f32 / RAMP_FRAMES as f32;
                    s = [s[0] * g, s[1] * g];
                } else {
                    recovering = false;
                }
            }
            *frame = s;
        }
        self.read_pos.store(r, Ordering::Release);

        if take < needed {
            // Re-check EOF after draining ring
            if self.eof.load(Ordering::Acquire) && self.available() == 0 {
                out[take..].fill([0.0, 0.0]);
                self.ramp_pos.store(RAMP_FRAMES, Ordering::Relaxed);
                self.recovering.store(false, Ordering::Relaxed);
                self.last_frame_bits.store(0, Ordering::Relaxed);
                return (take, true);
            }

            // Starvation mid-track: record event, drop primed, smoothly fade out tail
            self.starvation_events.fetch_add(1, Ordering::Relaxed);
            self.primed.store(false, Ordering::Relaxed);
            self.recovering.store(true, Ordering::Relaxed);
            for frame in out[take..].iter_mut() {
                if ramp > 0 {
                    ramp -= 1;
                    let g = ramp as f32 / RAMP_FRAMES as f32;
                    last = [last[0] * 0.985, last[1] * 0.985];
                    *frame = [last[0] * g, last[1] * g];
                } else {
                    *frame = [0.0, 0.0];
                }
            }
            self.ramp_pos.store(ramp, Ordering::Relaxed);
            self.last_frame_bits
                .store(pack_stereo(last), Ordering::Relaxed);
            return (needed, false);
        }

        self.recovering.store(recovering, Ordering::Relaxed);
        self.ramp_pos.store(ramp, Ordering::Relaxed);
        self.last_frame_bits
            .store(pack_stereo(last), Ordering::Relaxed);
        (take, false)
    }
}

/// 4-slot wait-free hazard-pinned PCM buffer bank for lock-free audio-thread rendering.
///
/// Writers (control thread) serialize via `write_lock` (never touched by the audio thread),
/// install new `Arc<Vec<[f32; 2]>>` into an unpinned inactive slot, flip `active_slot` with
/// `Release`, and drop retired buffers strictly on the control thread.
///
/// The real-time audio callback pins `active_slot`, reads directly from `&[[f32; 2]]`, and
/// unpins — zero mutex locks, zero allocations, and zero `Arc` deallocations on the RT thread.
struct LockFreePcmBank {
    slots: [UnsafeCell<Option<Arc<Vec<[f32; 2]>>>>; PCM_SLOTS],
    readers: [AtomicU32; PCM_SLOTS],
    active_slot: AtomicUsize,
    active_len: AtomicUsize,
    write_lock: Mutex<()>,
}

// SAFETY: Writers are serialized by `write_lock` and publish `active_slot` with `SeqCst` before
// checking `readers[s].load(SeqCst) == 0`. Readers pin `idx` with `SeqCst`, re-verify
// `active_slot.load(SeqCst) == idx`, only take a shared `&[[f32; 2]]` reference, and release the
// pin with `Release`. The `SeqCst` total order prevents StoreLoad reordering UAF on weak and
// TSO architectures alike.
unsafe impl Send for LockFreePcmBank {}
unsafe impl Sync for LockFreePcmBank {}

impl LockFreePcmBank {
    fn new() -> Self {
        Self {
            slots: [
                UnsafeCell::new(None),
                UnsafeCell::new(None),
                UnsafeCell::new(None),
                UnsafeCell::new(None),
            ],
            readers: [
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
                AtomicU32::new(0),
            ],
            active_slot: AtomicUsize::new(NO_SLOT),
            active_len: AtomicUsize::new(0),
            write_lock: Mutex::new(()),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        self.active_len.load(Ordering::Acquire)
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Publishes a new buffer on the control thread, reclaiming any idle retired slots.
    fn publish(&self, data: Vec<[f32; 2]>) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        let new_len = data.len();
        if new_len == 0 {
            self.active_slot.store(NO_SLOT, Ordering::SeqCst);
            self.active_len.store(0, Ordering::Release);
            self.reclaim_locked();
            return;
        }

        let cur = self.active_slot.load(Ordering::SeqCst);
        let mut chosen = None;
        for s in 0..PCM_SLOTS {
            if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                chosen = Some(s);
                break;
            }
        }
        // Fallback wait if all 3 alternate slots were momentarily pinned (extremely unlikely).
        let target = loop {
            if let Some(s) = chosen {
                break s;
            }
            std::thread::yield_now();
            for s in 0..PCM_SLOTS {
                if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                    chosen = Some(s);
                    break;
                }
            }
        };

        let arc = Arc::new(data);
        // SAFETY: Writer holds `write_lock`, `target != active_slot`, and `readers[target] == 0`
        // observed with `SeqCst`.
        unsafe {
            *self.slots[target].get() = Some(arc);
        }
        self.active_len.store(new_len, Ordering::Release);
        self.active_slot.store(target, Ordering::SeqCst);
        self.reclaim_locked();
    }

    fn clear(&self) {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.active_slot.store(NO_SLOT, Ordering::SeqCst);
        self.active_len.store(0, Ordering::Release);
        self.reclaim_locked();
    }

    /// Drops retired `Arc<Vec<[f32; 2]>>` buffers on the control thread once no reader holds them.
    fn reclaim_retired(&self) -> usize {
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        self.reclaim_locked()
    }

    fn reclaim_locked(&self) -> usize {
        let cur = self.active_slot.load(Ordering::SeqCst);
        let mut reclaimed = 0;
        for s in 0..PCM_SLOTS {
            if s != cur && self.readers[s].load(Ordering::SeqCst) == 0 {
                // SAFETY: Exclusive control-thread access; slot is inactive and has zero readers.
                let prev = unsafe { (*self.slots[s].get()).take() };
                if prev.is_some() {
                    reclaimed += 1;
                }
            }
        }
        reclaimed
    }

    /// Clones the currently active buffer (control-thread helper for whole-buffer editing).
    fn clone_active(&self) -> Option<Vec<[f32; 2]>> {
        self.with_active_slice(|slice| slice.to_vec())
    }

    /// Wait-free, lock-free read of the active PCM slice on the real-time audio thread.
    #[inline]
    fn with_active_slice<R>(&self, f: impl FnOnce(&[[f32; 2]]) -> R) -> Option<R> {
        loop {
            let idx = self.active_slot.load(Ordering::SeqCst);
            if idx >= PCM_SLOTS {
                return None;
            }
            self.readers[idx].fetch_add(1, Ordering::SeqCst);
            if self.active_slot.load(Ordering::SeqCst) == idx {
                // SAFETY: `idx` is pinned (`readers[idx] >= 1`) so no writer can mutate or drop it.
                let opt = unsafe { &*self.slots[idx].get() };
                let result = opt.as_ref().map(|arc| f(arc.as_slice()));
                self.readers[idx].fetch_sub(1, Ordering::Release);
                return result;
            }
            self.readers[idx].fetch_sub(1, Ordering::Release);
        }
    }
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

/// Decodes a complete audio file into a whole in-memory stereo PCM buffer for offline editing,
/// merging, or export — explicitly separated from bounded-ring streaming playback.
pub fn decode_whole_file(
    path: &Path,
    target_sr: u32,
) -> Result<(Vec<[f32; 2]>, TrackInfo), String> {
    let decoder = TrackPlayer::new(target_sr.max(8_000) as f32);
    let info = decoder.load_file(path)?;
    let (pcm, _) = decoder
        .clone_samples()
        .ok_or_else(|| "Decoded zero audio samples".to_string())?;
    Ok((pcm, info))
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

    #[inline]
    fn encode_play_state(generation: u64, playing: bool) -> u64 {
        (generation << 1) | u64::from(playing)
    }

    #[inline]
    fn set_playing_for_gen(play_state: &AtomicU64, generation: u64, playing: bool) {
        play_state.store(
            Self::encode_play_state(generation, playing),
            Ordering::SeqCst,
        );
    }

    fn advance_session_locked(
        &self,
        state: &mut SessionState,
        new_owner: Option<(PlaybackOwner, u64, u64)>,
        desired_playing: Option<bool>,
    ) -> PlaybackSession {
        state.generation = state.generation.wrapping_add(1).max(1);
        if let Some((owner, entry_id, context_id)) = new_owner {
            state.owner = owner;
            state.owner_entry_id = entry_id;
            state.owner_context_id = context_id;
        }
        if let Some(dp) = desired_playing {
            state.desired_playing = dp;
        }
        state.streaming_needs_reopen = false;
        state.last_completed_gen = None;
        let session = PlaybackSession {
            generation: state.generation,
            owner: state.owner,
            owner_entry_id: state.owner_entry_id,
            owner_context_id: state.owner_context_id,
        };
        self.decode_generation
            .store(session.generation, Ordering::SeqCst);
        Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
        let _ = state.session_writer.publish(session);
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.has_finished.store(false, Ordering::SeqCst);
        if let Ok(mut q) = self.async_load_results.lock() {
            q.clear();
        }
        Self::reap_stale_children(
            &self.active_children,
            &self.reaper_tx,
            Some(session.generation),
        );
        session
    }

    fn reap_stale_children(
        active_children: &Mutex<Vec<(u64, Child)>>,
        reaper_tx: &Mutex<Option<std::sync::mpsc::Sender<Child>>>,
        keep_gen: Option<u64>,
    ) {
        let to_reap: Vec<Child> = {
            let Ok(mut children) = active_children.lock() else {
                return;
            };
            let mut extracted = Vec::new();
            let mut i = 0;
            while i < children.len() {
                let stale = match keep_gen {
                    Some(g) => children[i].0 != g,
                    None => true,
                };
                if stale {
                    extracted.push(children.swap_remove(i).1);
                } else {
                    i += 1;
                }
            }
            extracted
        };
        if to_reap.is_empty() {
            return;
        }
        let tx = {
            let Ok(mut slot) = reaper_tx.lock() else {
                for mut child in to_reap {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return;
            };
            if slot.is_none() {
                let (new_tx, rx) = std::sync::mpsc::channel::<Child>();
                let spawned = std::thread::Builder::new()
                    .name("orchestria-proc-reaper".to_string())
                    .spawn(move || {
                        while let Ok(mut child) = rx.recv() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    });
                if spawned.is_ok() {
                    *slot = Some(new_tx);
                }
            }
            slot.clone()
        };
        if let Some(sender) = tx {
            for child in to_reap {
                if let Err(err) = sender.send(child) {
                    let mut unsent = err.0;
                    let _ = unsent.kill();
                    let _ = unsent.wait();
                }
            }
        } else {
            for mut child in to_reap {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn push_async_result_locked(
        results_arc: &Mutex<VecDeque<AsyncLoadResult>>,
        current_gen: u64,
        result: AsyncLoadResult,
    ) {
        if let Ok(mut q) = results_arc.lock() {
            q.retain(|r| r.generation == current_gen);
            while q.len() >= MAX_ASYNC_LOAD_RESULTS {
                q.pop_front();
            }
            q.push_back(result);
        }
    }

    pub fn current_session(&self) -> PlaybackSession {
        if let Ok(state) = self.session_state.lock() {
            PlaybackSession {
                generation: state.generation,
                owner: state.owner,
                owner_entry_id: state.owner_entry_id,
                owner_context_id: state.owner_context_id,
            }
        } else {
            self.active_session_rx.load()
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.decode_generation.load(Ordering::Acquire)
    }

    /// Cancels any active background streaming decode worker immediately.
    pub fn cancel_decode(&self) -> u64 {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let gen = self
            .advance_session_locked(&mut state, None, Some(false))
            .generation;
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            state.streaming_needs_reopen = true;
        }
        gen
    }

    /// Reclaims retired in-memory PCM slots on the control thread (never called from RT callback).
    pub fn reclaim_retired(&self) -> usize {
        self.pcm_bank.reclaim_retired()
    }

    /// Number of streaming starvation (underrun) recovery events recorded.
    pub fn starvation_events(&self) -> u64 {
        self.stream_ring.starvation_events.load(Ordering::Relaxed)
    }

    /// Current frames buffered inside the bounded streaming PCM ring.
    pub fn streaming_buffered_frames(&self) -> usize {
        self.stream_ring.available()
    }

    /// Number of active background streaming decode worker threads (`<= MAX_DECODE_WORKERS`).
    pub fn active_decode_workers(&self) -> usize {
        self.decode_pool
            .lock()
            .map(|p| p.active_workers)
            .unwrap_or(0)
    }

    /// Number of live `ffmpeg` child decoder processes registered for cancellation/reaping.
    pub fn active_ffmpeg_children(&self) -> usize {
        self.active_children.lock().map(|c| c.len()).unwrap_or(0)
    }

    pub fn is_loading(&self) -> bool {
        self.is_loading.load(Ordering::Acquire)
    }

    pub fn is_streaming_mode(&self) -> bool {
        self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING
    }

    fn poll_async_load_internal(
        &self,
        expected_owner: Option<PlaybackOwner>,
    ) -> Option<AsyncLoadResult> {
        let state = self.session_state.lock().ok()?;
        let cur_gen = state.generation;
        let mut q = self.async_load_results.lock().ok()?;
        while let Some(front) = q.front() {
            if front.generation != cur_gen {
                q.pop_front();
            } else {
                break;
            }
        }
        if let Some(expected) = expected_owner {
            if q.front().map(|r| r.owner) != Some(expected) {
                return None;
            }
        }
        q.pop_front()
    }

    /// Non-blocking poll for completed background file loads (safe to call from UI event loops).
    /// Discards stale results without starving the active session's result.
    pub fn poll_async_load(&self) -> Option<AsyncLoadResult> {
        self.poll_async_load_internal(None)
    }

    /// Non-blocking poll restricted to a specific playback owner. Stale results are discarded;
    /// a valid result belonging to a different owner is left intact.
    pub fn poll_async_load_for_owner(&self, owner: PlaybackOwner) -> Option<AsyncLoadResult> {
        self.poll_async_load_internal(Some(owner))
    }

    /// Starts decoding `path` on a cancellable background worker directly into the bounded PCM ring,
    /// returning immediately without blocking UI event polling.
    pub fn start_streaming_file(&self, path: PathBuf, autoplay: bool) -> u64 {
        self.start_streaming_session(path, 0.0, autoplay, PlaybackOwner::None, 0, 0)
    }

    /// Starts (or seeks) streaming playback of `path` from `start_secs` on a cancellable worker.
    pub fn start_streaming_file_from_secs(
        &self,
        path: PathBuf,
        start_secs: f32,
        autoplay: bool,
    ) -> u64 {
        self.start_streaming_session(path, start_secs, autoplay, PlaybackOwner::None, 0, 0)
    }

    /// Starts a streaming session bound to an explicit playback owner and correlation ids.
    /// The replacement becomes authoritative at the moment `session_state` is updated below.
    pub fn start_streaming_session(
        &self,
        path: PathBuf,
        start_secs: f32,
        autoplay: bool,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) -> u64 {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(8_000);
        let start_frame = (start_secs.max(0.0) * target_sr as f32).round() as usize;

        let session = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            let session = self.advance_session_locked(
                &mut state,
                Some((owner, owner_entry_id, owner_context_id)),
                Some(autoplay),
            );
            Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
            self.loop_enabled.store(false, Ordering::SeqCst);
            self.is_loading.store(true, Ordering::Release);
            self.playback_mode
                .store(MODE_STREAMING_RING, Ordering::Release);
            self.stream_ring.clear();
            self.position.store(start_frame, Ordering::SeqCst);
            if let Ok(mut sp) = self.streaming_path.lock() {
                if sp.as_deref() != Some(path.as_path()) {
                    self.stream_ring
                        .total_frames_hint
                        .store(0, Ordering::Release);
                }
                *sp = Some(path.clone());
            }
            // Clear whole-buffer slot and metadata so stale audio/tags cannot remain visible.
            self.pcm_bank.clear();
            if let Ok(mut src_guard) = self.source_samples.lock() {
                *src_guard = None;
            }
            if let Ok(mut ti) = self.track_info.lock() {
                *ti = None;
            }
            session
        };
        let gen = session.generation;

        let req = DecodeRequest {
            gen,
            path: path.clone(),
            start_secs,
            target_sr,
        };
        let spawn_shared = {
            let mut pool = self.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
            if pool.active_workers < MAX_DECODE_WORKERS {
                pool.active_workers += 1;
                Some(DecodeWorkerShared {
                    stream_ring: Arc::clone(&self.stream_ring),
                    decode_generation: Arc::clone(&self.decode_generation),
                    session_state: Arc::clone(&self.session_state),
                    session_play_state: Arc::clone(&self.session_play_state),
                    is_loading: Arc::clone(&self.is_loading),
                    track_info: Arc::clone(&self.track_info),
                    async_load_results: Arc::clone(&self.async_load_results),
                    playback_mode: Arc::clone(&self.playback_mode),
                    active_children: Arc::clone(&self.active_children),
                    decode_pool: Arc::clone(&self.decode_pool),
                    #[cfg(test)]
                    async_gate: Arc::clone(&self.async_gate),
                    #[cfg(test)]
                    ffmpeg_bin_override: Arc::clone(&self.ffmpeg_bin_override),
                })
            } else {
                // Bounded worker ceiling reached: coalesce superseded pending request.
                pool.pending = Some(req);
                return gen;
            }
        };

        if let Some(shared) = spawn_shared {
            struct DecodePoolGuard {
                pool: Arc<Mutex<DecodePoolState>>,
                completed: bool,
            }
            impl Drop for DecodePoolGuard {
                fn drop(&mut self) {
                    if !self.completed {
                        let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                        pool.active_workers = pool.active_workers.saturating_sub(1);
                        if pool.active_workers == 0 {
                            pool.pending = None;
                        }
                    }
                }
            }

            let spawn_res = std::thread::Builder::new()
                .name(format!("orchestria-decode-{}", gen))
                .spawn(move || {
                    let mut guard = DecodePoolGuard {
                        pool: Arc::clone(&shared.decode_pool),
                        completed: false,
                    };
                    let mut next_req = Some(req);
                    while let Some(cur) = next_req {
                        Self::execute_decode_request(&shared, cur);
                        let mut pool = shared.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
                        next_req = pool.pending.take();
                        if next_req.is_none() {
                            pool.active_workers = pool.active_workers.saturating_sub(1);
                            guard.completed = true;
                        }
                    }
                });
            if let Err(err) = spawn_res {
                {
                    let mut pool = self.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
                    pool.active_workers = pool.active_workers.saturating_sub(1);
                    if pool.active_workers == 0 {
                        pool.pending = None;
                    }
                }
                if let Ok(state) = self.session_state.lock() {
                    if state.generation == gen {
                        self.is_loading.store(false, Ordering::Release);
                        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
                        Self::push_async_result_locked(
                            &self.async_load_results,
                            gen,
                            AsyncLoadResult {
                                generation: gen,
                                owner: state.owner,
                                owner_entry_id: state.owner_entry_id,
                                owner_context_id: state.owner_context_id,
                                path,
                                autoplay: state.desired_playing,
                                error_kind: Some(PlaybackErrorKind::DecoderFailed),
                                result: Err(format!("Failed to spawn decode worker: {}", err)),
                            },
                        );
                    }
                }
            }
        }

        gen
    }

    fn execute_decode_request(shared: &DecodeWorkerShared, req: DecodeRequest) {
        let DecodeRequest {
            gen,
            path,
            start_secs,
            target_sr,
        } = req;
        let ring = &shared.stream_ring;
        let gen_arc = &shared.decode_generation;
        let session_state = &shared.session_state;
        let play_state = &shared.session_play_state;
        let is_loading = &shared.is_loading;
        let track_info_arc = &shared.track_info;
        let results_arc = &shared.async_load_results;
        let playback_mode = &shared.playback_mode;

        #[cfg(test)]
        let gate_opt = shared.async_gate.lock().unwrap().take();
        #[cfg(test)]
        if let Some(gate) = gate_opt {
            gate.wait();
        }

        let is_cancelled = || gen_arc.load(Ordering::Acquire) != gen;
        if is_cancelled() {
            return;
        }
        let push_chunk = |slice: &[[f32; 2]]| -> Option<usize> {
            let state = session_state.lock().ok()?;
            if state.generation != gen {
                return None;
            }
            Some(ring.push_chunk(slice))
        };

        if !path.exists() {
            if let Ok(state) = session_state.lock() {
                if state.generation == gen {
                    is_loading.store(false, Ordering::Release);
                    Self::push_async_result_locked(
                        results_arc,
                        gen,
                        AsyncLoadResult {
                            generation: gen,
                            owner: state.owner,
                            owner_entry_id: state.owner_entry_id,
                            owner_context_id: state.owner_context_id,
                            path,
                            autoplay: state.desired_playing,
                            error_kind: Some(PlaybackErrorKind::MissingFile),
                            result: Err("File does not exist".to_string()),
                        },
                    );
                }
            }
            return;
        }

        let notified_ready = AtomicBool::new(false);
        let mut publish_ready = |info: &TrackInfo| {
            if notified_ready.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(state) = session_state.lock() {
                if state.generation != gen {
                    return;
                }
                notified_ready.store(true, Ordering::Relaxed);
                let total_f = (info.duration_secs.max(0.0) * target_sr as f32).round() as usize;
                ring.total_frames_hint.store(total_f, Ordering::Release);
                if let Ok(mut ti) = track_info_arc.lock() {
                    *ti = Some(info.clone());
                }
                let effective_autoplay = state.desired_playing;
                is_loading.store(false, Ordering::Release);
                Self::set_playing_for_gen(play_state, gen, effective_autoplay);
                Self::push_async_result_locked(
                    results_arc,
                    gen,
                    AsyncLoadResult {
                        generation: gen,
                        owner: state.owner,
                        owner_entry_id: state.owner_entry_id,
                        owner_context_id: state.owner_context_id,
                        path: path.clone(),
                        autoplay: effective_autoplay,
                        error_kind: None,
                        result: Ok(info.clone()),
                    },
                );
            }
        };

        let mark_eof_if_current = || {
            if let Ok(state) = session_state.lock() {
                if state.generation == gen {
                    ring.mark_eof();
                }
            }
        };

        // Try streaming native Symphonia decode first; fall back to streaming ffmpeg pipe.
        let sym_res = Self::stream_with_symphonia(
            &path,
            target_sr,
            start_secs,
            &push_chunk,
            &is_cancelled,
            &mark_eof_if_current,
            &mut publish_ready,
        );

        #[cfg(test)]
        let ffmpeg_bin: std::ffi::OsString = shared
            .ffmpeg_bin_override
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| std::ffi::OsString::from("ffmpeg"));
        #[cfg(not(test))]
        let ffmpeg_bin: std::ffi::OsString = std::ffi::OsString::from("ffmpeg");

        let final_res: Result<TrackInfo, (PlaybackErrorKind, String)> = match sym_res {
            Ok(info) => Ok(info),
            Err(sym_err) => {
                if is_cancelled() {
                    return;
                }
                if !notified_ready.load(Ordering::Relaxed) {
                    if let Ok(state) = session_state.lock() {
                        if state.generation != gen {
                            return;
                        }
                        ring.clear();
                    }
                    Self::stream_with_ffmpeg(
                        gen,
                        &ffmpeg_bin,
                        &path,
                        target_sr,
                        start_secs,
                        &push_chunk,
                        &is_cancelled,
                        &mark_eof_if_current,
                        &mut publish_ready,
                        &shared.active_children,
                    )
                    .map_err(|(kind, ff_err)| {
                        let effective_kind = if kind == PlaybackErrorKind::MissingDecoder
                            && Self::is_symphonia_native_extension(&path)
                        {
                            PlaybackErrorKind::DecoderFailed
                        } else {
                            kind
                        };
                        let msg = if effective_kind == PlaybackErrorKind::MissingDecoder {
                            format!("Missing decoder ({}) | Symphonia: {}", ff_err, sym_err)
                        } else {
                            format!("Decoder error: Symphonia: {} | ffmpeg: {}", sym_err, ff_err)
                        };
                        (effective_kind, msg)
                    })
                } else {
                    Err((PlaybackErrorKind::DecoderFailed, sym_err))
                }
            }
        };

        match final_res {
            Ok(info) => {
                if let Ok(state) = session_state.lock() {
                    if state.generation != gen {
                        return;
                    }
                    if start_secs <= 0.05 && info.duration_secs > 0.0 {
                        let total_f =
                            (info.duration_secs.max(0.0) * target_sr as f32).round() as usize;
                        ring.total_frames_hint.store(total_f, Ordering::Release);
                        if let Ok(mut ti) = track_info_arc.lock() {
                            if let Some(ref mut cur) = *ti {
                                cur.duration_secs = info.duration_secs;
                            } else {
                                *ti = Some(info.clone());
                            }
                        }
                    }
                    ring.mark_eof();
                }
                publish_ready(&info);
            }
            Err((err_kind, err)) => {
                if is_cancelled() {
                    return;
                }
                if let Ok(state) = session_state.lock() {
                    if state.generation != gen {
                        return;
                    }
                    ring.mark_eof();
                    is_loading.store(false, Ordering::Release);
                    if !notified_ready.load(Ordering::Relaxed) {
                        playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
                        Self::push_async_result_locked(
                            results_arc,
                            gen,
                            AsyncLoadResult {
                                generation: gen,
                                owner: state.owner,
                                owner_entry_id: state.owner_entry_id,
                                owner_context_id: state.owner_context_id,
                                path,
                                autoplay: state.desired_playing,
                                error_kind: Some(err_kind),
                                result: Err(err),
                            },
                        );
                    }
                }
            }
        }
    }

    fn push_blocking_cancellable(
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        mut slice: &[[f32; 2]],
        is_cancelled: &impl Fn() -> bool,
    ) -> bool {
        while !slice.is_empty() {
            if is_cancelled() {
                return false;
            }
            match push_chunk(slice) {
                Some(written) if written > 0 => {
                    slice = &slice[written..];
                }
                Some(_) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                None => return false,
            }
        }
        true
    }

    /// Formats whose standard codecs are natively decoded by Symphonia (`features = ["all"]`).
    /// When Symphonia fails on one of these and `ffmpeg` is absent, the file itself is corrupt or
    /// truncated (`DecoderFailed`) rather than waiting on an external decoder (`MissingDecoder`).
    fn is_symphonia_native_extension(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "wav" | "flac" | "mp3" | "aiff" | "aif" | "caf"
                )
            })
            .unwrap_or(false)
    }

    fn stream_with_symphonia(
        path: &Path,
        target_sr: u32,
        start_secs: f32,
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        is_cancelled: &impl Fn() -> bool,
        mark_eof: &impl Fn(),
        on_ready: &mut impl FnMut(&TrackInfo),
    ) -> Result<TrackInfo, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                mss,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .map_err(|e| format!("Failed to probe audio format: {}", e))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track found in file".to_string())?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let mut original_rate = codec_params.sample_rate.unwrap_or(44_100).max(8_000);
        let expected_frames = codec_params.n_frames;
        let channels = codec_params.channels.map(|c| c.count() as u32).unwrap_or(2);

        let est_duration = expected_frames
            .map(|nf| nf as f32 / original_rate as f32)
            .unwrap_or(0.0);

        if start_secs > 0.05 {
            let secs = start_secs.floor() as u64;
            let frac = (start_secs as f64) - (secs as f64);
            let _ = format.seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: Time::new(secs, frac.clamp(0.0, 0.999999)),
                    track_id: Some(track_id),
                },
            );
        }

        let mut decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Failed to create audio decoder: {}", e))?;

        let mut info = build_track_info(path, est_duration, target_sr);
        let mut converter: Option<FixedRateConverter> = if original_rate != target_sr {
            Some(FixedRateConverter::new(original_rate, target_sr))
        } else {
            None
        };
        let mut chunk_stereo: Vec<[f32; 2]> = Vec::with_capacity(4096);
        let mut resampled_buf: Vec<[f32; 2]> = Vec::with_capacity(4096);
        let mut total_src_frames: u64 = 0;
        let mut total_out_frames: u64 = 0;

        loop {
            if is_cancelled() {
                return Ok(info);
            }
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(Error::ResetRequired) => continue,
                Err(_) => break,
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = *audio_buf.spec();
                    if spec.rate > 0 && spec.rate != original_rate {
                        original_rate = spec.rate;
                        converter = if original_rate != target_sr {
                            Some(FixedRateConverter::new(original_rate, target_sr))
                        } else {
                            None
                        };
                    }
                    let buf_channels = spec.channels.count().max(1);
                    let mut sample_buf =
                        SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(audio_buf);
                    let raw = sample_buf.samples();

                    chunk_stereo.clear();
                    if buf_channels >= 2 {
                        for c in raw.chunks_exact(buf_channels) {
                            chunk_stereo.push([c[0], c[1]]);
                        }
                    } else if channels == 1 || buf_channels == 1 {
                        for &s in raw {
                            chunk_stereo.push([s, s]);
                        }
                    }
                    if chunk_stereo.is_empty() {
                        continue;
                    }
                    total_src_frames += chunk_stereo.len() as u64;

                    let to_push: &[[f32; 2]] = if let Some(conv) = converter.as_mut() {
                        resampled_buf.clear();
                        conv.process_block(&chunk_stereo, &mut resampled_buf);
                        &resampled_buf
                    } else {
                        &chunk_stereo
                    };

                    if !to_push.is_empty() {
                        total_out_frames += to_push.len() as u64;
                        if !Self::push_blocking_cancellable(push_chunk, to_push, is_cancelled) {
                            return Ok(info);
                        }
                        if total_out_frames >= STREAM_PREFILL_WATERMARK as u64 {
                            on_ready(&info);
                        }
                    }
                }
                Err(Error::DecodeError(_)) => continue,
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(_) => break,
            }
        }

        if let Some(conv) = converter.as_mut() {
            resampled_buf.clear();
            conv.flush(&mut resampled_buf);
            if !resampled_buf.is_empty() {
                let _ = Self::push_blocking_cancellable(push_chunk, &resampled_buf, is_cancelled);
            }
        }

        if total_src_frames == 0 {
            return Err("Decoded zero audio samples from track".to_string());
        }

        if start_secs <= 0.05 {
            if let Some(expected) = expected_frames {
                if expected > 0 && (total_src_frames as f64) < (expected as f64) * 0.95 {
                    return Err(format!(
                        "Symphonia decoded incomplete stream ({} of {} frames)",
                        total_src_frames, expected
                    ));
                }
            }
            info.duration_secs = total_src_frames as f32 / (original_rate.max(1) as f32);
        }
        // Mark EOF before publishing ready so short tracks (< STREAM_PREFILL_WATERMARK) drain cleanly.
        mark_eof();
        on_ready(&info);
        Ok(info)
    }

    #[allow(clippy::too_many_arguments)]
    fn stream_with_ffmpeg(
        gen: u64,
        ffmpeg_bin: &std::ffi::OsStr,
        path: &Path,
        target_sr: u32,
        start_secs: f32,
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        is_cancelled: &impl Fn() -> bool,
        mark_eof: &impl Fn(),
        on_ready: &mut impl FnMut(&TrackInfo),
        active_children: &Mutex<Vec<(u64, Child)>>,
    ) -> Result<TrackInfo, (PlaybackErrorKind, String)> {
        let probed_dur = crate::harvest::stream_resolver::probe_media(path)
            .and_then(|m| m.duration_secs)
            .map(|d| d as f32)
            .unwrap_or(0.0);
        let mut info = build_track_info(path, probed_dur, target_sr);

        let sr_str = format!("{}", target_sr);
        let mut cmd = Command::new(ffmpeg_bin);
        cmd.args(["-nostdin", "-v", "error"]);
        if start_secs > 0.05 {
            cmd.args(["-ss", &format!("{:.3}", start_secs)]);
        }
        cmd.args([
            "-i",
            path.to_str()
                .ok_or((PlaybackErrorKind::DecoderFailed, "Invalid path".to_string()))?,
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-ar",
            &sr_str,
            "-ac",
            "2",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());

        let mut child = cmd.spawn().map_err(|e| {
            let kind = if e.kind() == std::io::ErrorKind::NotFound {
                PlaybackErrorKind::MissingDecoder
            } else {
                PlaybackErrorKind::DecoderFailed
            };
            (kind, format!("Failed to spawn ffmpeg decoder: {}", e))
        })?;
        let mut stdout = match child.stdout.take() {
            Some(s) => s,
            None => {
                let _ = child.kill();
                let _ = child.wait();
                return Err((
                    PlaybackErrorKind::DecoderFailed,
                    "Failed to capture ffmpeg stdout".to_string(),
                ));
            }
        };

        // Register child so cancellation on the UI thread can hand it to the off-UI reaper.
        if is_cancelled() {
            drop(stdout);
            let _ = child.kill();
            let _ = child.wait();
            return Ok(info);
        }
        if let Ok(mut children) = active_children.lock() {
            children.push((gen, child));
        }
        // Re-check after registration to close the cancellation TOCTOU window.
        let take_child = || -> Option<Child> {
            let mut children = active_children.lock().ok()?;
            let pos = children.iter().position(|(g, _)| *g == gen)?;
            Some(children.swap_remove(pos).1)
        };
        if is_cancelled() {
            drop(stdout);
            if let Some(mut c) = take_child() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(info);
        }

        let mut byte_buf = [0u8; 8192]; // 1024 stereo frames per read
        let mut frames = Vec::with_capacity(1024);
        let mut carry = [0u8; 8];
        let mut carry_len = 0usize;
        let mut total_out_frames: u64 = 0;

        loop {
            if is_cancelled() {
                drop(stdout);
                if let Some(mut c) = take_child() {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                return Ok(info);
            }
            match stdout.read(&mut byte_buf) {
                Ok(0) => break,
                Ok(n) => {
                    frames.clear();
                    let mut offset = 0usize;
                    if carry_len > 0 {
                        let need = 8 - carry_len;
                        if n < need {
                            carry[carry_len..carry_len + n].copy_from_slice(&byte_buf[..n]);
                            carry_len += n;
                            continue;
                        }
                        carry[carry_len..8].copy_from_slice(&byte_buf[..need]);
                        let l = f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]);
                        let r = f32::from_le_bytes([carry[4], carry[5], carry[6], carry[7]]);
                        frames.push([l, r]);
                        offset = need;
                        carry_len = 0;
                    }
                    let rem = n - offset;
                    for chunk in byte_buf[offset..offset + (rem / 8) * 8].chunks_exact(8) {
                        let l = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
                        let r = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
                        frames.push([l, r]);
                    }
                    let tail = rem % 8;
                    if tail > 0 {
                        carry[..tail].copy_from_slice(&byte_buf[n - tail..n]);
                        carry_len = tail;
                    }
                    if !frames.is_empty() {
                        total_out_frames += frames.len() as u64;
                        if !Self::push_blocking_cancellable(push_chunk, &frames, is_cancelled) {
                            drop(stdout);
                            if let Some(mut c) = take_child() {
                                let _ = c.kill();
                                let _ = c.wait();
                            }
                            return Ok(info);
                        }
                        if total_out_frames >= STREAM_PREFILL_WATERMARK as u64 {
                            on_ready(&info);
                        }
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }

        drop(stdout);
        if is_cancelled() {
            if let Some(mut c) = take_child() {
                let _ = c.kill();
                let _ = c.wait();
            }
            return Ok(info);
        }
        let Some(mut child) = take_child() else {
            return Ok(info);
        };
        let status = child.wait().map_err(|e| {
            (
                PlaybackErrorKind::DecoderFailed,
                format!("ffmpeg decoder failed to exit: {}", e),
            )
        })?;
        if !status.success() || total_out_frames == 0 {
            return Err((
                PlaybackErrorKind::DecoderFailed,
                "ffmpeg decoding returned empty or error exit status".to_string(),
            ));
        }
        if info.duration_secs <= 0.01 && start_secs <= 0.05 {
            info.duration_secs = total_out_frames as f32 / (target_sr.max(1) as f32);
        }
        mark_eof();
        on_ready(&info);
        Ok(info)
    }

    /// Decodes an audio file using Symphonia (native pure-Rust for MP3, FLAC, WAV, OGG).
    pub fn decode_with_symphonia(&self, path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
        let file = std::fs::File::open(path).map_err(|e| format!("Failed to open file: {}", e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions::default();
        let metadata_opts = MetadataOptions::default();
        let probed = symphonia::default::get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| format!("Failed to probe audio format: {}", e))?;

        let mut format = probed.format;
        let track = format
            .tracks()
            .iter()
            .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
            .ok_or_else(|| "No supported audio track found in file".to_string())?;

        let track_id = track.id;
        let mut original_rate = track.codec_params.sample_rate.unwrap_or(44100);
        let expected_frames = track.codec_params.n_frames;
        let channels = track
            .codec_params
            .channels
            .map(|c| c.count() as u32)
            .unwrap_or(2);

        let decoder_opts = DecoderOptions::default();
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &decoder_opts)
            .map_err(|e| format!("Failed to create audio decoder: {}", e))?;

        let mut decoded_stereo: Vec<[f32; 2]> = Vec::new();

        loop {
            let packet = match format.next_packet() {
                Ok(p) => p,
                Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
                Err(Error::ResetRequired) => continue,
                Err(_) => break,
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(audio_buf) => {
                    let spec = *audio_buf.spec();
                    if spec.rate > 0 {
                        original_rate = spec.rate;
                    }
                    let buf_channels = spec.channels.count().max(1);
                    let mut sample_buf =
                        SampleBuffer::<f32>::new(audio_buf.capacity() as u64, spec);
                    sample_buf.copy_interleaved_ref(audio_buf);
                    let raw_samples = sample_buf.samples();

                    if buf_channels >= 2 {
                        for chunk in raw_samples.chunks_exact(buf_channels) {
                            decoded_stereo.push([chunk[0], chunk[1]]);
                        }
                    } else if channels == 1 || buf_channels == 1 {
                        for &s in raw_samples {
                            decoded_stereo.push([s, s]);
                        }
                    }
                }
                Err(Error::DecodeError(_)) => continue,
                Err(Error::ResetRequired) => {
                    decoder.reset();
                    continue;
                }
                Err(_) => break,
            }
        }

        if decoded_stereo.is_empty() {
            return Err("Decoded zero audio samples from track".to_string());
        }

        if let Some(expected) = expected_frames {
            if expected > 0 && (decoded_stereo.len() as f64) < (expected as f64) * 0.95 {
                return Err(format!(
                    "Symphonia decoded incomplete stream ({} of {} frames)",
                    decoded_stereo.len(),
                    expected
                ));
            }
        }

        Ok((decoded_stereo, original_rate))
    }

    /// Decodes an audio file using ffmpeg fallback (seamlessly decodes WebM, Opus, AAC, M4A, ALAC, etc.).
    pub fn decode_with_ffmpeg(&self, path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(8000);
        let sr_str = format!("{}", target_sr);
        let mut decode_proc = Command::new("ffmpeg")
            .args([
                "-nostdin",
                "-v",
                "error",
                "-i",
                path.to_str().ok_or("Invalid path")?,
                "-f",
                "f32le",
                "-acodec",
                "pcm_f32le",
                "-ar",
                &sr_str,
                "-ac",
                "2",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to spawn ffmpeg decoder: {}", e))?;

        let mut raw_bytes = Vec::new();
        if let Some(mut stdout) = decode_proc.stdout.take() {
            let _ = stdout.read_to_end(&mut raw_bytes);
        }

        let status = decode_proc
            .wait()
            .map_err(|e| format!("ffmpeg decoder failed to exit: {}", e))?;
        if !status.success() || raw_bytes.len() < 8 {
            return Err("ffmpeg decoding returned empty or error exit status".to_string());
        }

        let total_frames = (raw_bytes.len() / 4) / 2;
        let mut buffer: Vec<[f32; 2]> = Vec::with_capacity(total_frames);
        for chunk in raw_bytes.chunks_exact(8) {
            let left = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
            let right = f32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
            buffer.push([left, right]);
        }

        Ok((buffer, target_sr))
    }

    /// Synchronously decodes an audio file into the lock-free in-memory PCM bank.
    /// Prefer `start_streaming_file()` for interactive UI playback so UI event polling never blocks.
    pub fn load_file(&self, path: &Path) -> Result<TrackInfo, String> {
        self.load_file_for_session(path, PlaybackOwner::None, 0, 0)
    }

    /// Synchronously decodes `path` for an explicit playback owner and correlation ids.
    /// If another operation supersedes this load while decoding, nothing is overwritten.
    pub fn load_file_for_session(
        &self,
        path: &Path,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) -> Result<TrackInfo, String> {
        if !path.exists() {
            return Err(format!("File does not exist: {:?}", path));
        }

        let gen = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            let session = self.advance_session_locked(
                &mut state,
                Some((owner, owner_entry_id, owner_context_id)),
                Some(false),
            );
            Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
            self.is_loading.store(true, Ordering::Release);
            session.generation
        };

        #[cfg(test)]
        let gate_opt = self.decode_gate.lock().unwrap().take();
        #[cfg(test)]
        if let Some(gate) = gate_opt {
            gate.wait();
        }

        // Try native Symphonia decoding first, seamlessly fall back to ffmpeg for Opus/WebM/AAC
        let decoded = match self.decode_with_symphonia(path) {
            Ok(res) => Ok(res),
            Err(sym_err) => self.decode_with_ffmpeg(path).map_err(|ff_err| {
                format!("Decoder error: Symphonia: {} | ffmpeg: {}", sym_err, ff_err)
            }),
        };
        let (decoded_stereo, original_rate) = match decoded {
            Ok(res) => res,
            Err(err) => {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                if state.generation == gen {
                    self.is_loading.store(false, Ordering::Release);
                }
                return Err(err);
            }
        };

        // Retain original unmodified decoded source PCM so subsequent device sample-rate switches
        // resample cleanly from the original source without compounding conversion damage.
        let target_sr = self.sample_rate();
        let target_sr_u32 = target_sr.round() as u32;
        let duration_secs = decoded_stereo.len() as f32 / (original_rate.max(1) as f32);
        let final_samples = if original_rate != target_sr_u32 {
            Self::resample_stereo(&decoded_stereo, original_rate, target_sr_u32)
        } else {
            decoded_stereo.clone()
        };

        let info = build_track_info(path, duration_secs, target_sr_u32);

        let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != gen {
            return Err("Load superseded by newer playback session".to_string());
        }

        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((decoded_stereo, original_rate));
        }
        self.pcm_bank.publish(final_samples);
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
        self.is_loading.store(false, Ordering::Release);
        Self::set_playing_for_gen(
            &self.session_play_state,
            state.generation,
            state.desired_playing,
        );
        self.has_finished.store(false, Ordering::SeqCst);
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(0, Ordering::SeqCst);
        self.loop_end_frame.store(0, Ordering::SeqCst);
        if let Ok(mut la) = self.loop_anchor.lock() {
            *la = None;
        }
        if let Ok(mut t) = self.track_info.lock() {
            *t = Some(info.clone());
        }

        Ok(info)
    }

    /// Loads an in-memory stereo PCM buffer directly into the lock-free player bank (Editor preview).
    pub fn load_pcm_buffer(&self, samples: Vec<[f32; 2]>, info: TrackInfo) {
        self.load_pcm_buffer_for_session(samples, info, PlaybackOwner::None, 0, 0);
    }

    /// Loads an in-memory stereo PCM buffer bound to an explicit playback owner.
    pub fn load_pcm_buffer_for_session(
        &self,
        samples: Vec<[f32; 2]>,
        mut info: TrackInfo,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(1);
        let src_rate = if info.sample_rate > 0 {
            info.sample_rate
        } else {
            target_sr
        };
        let active_samples = if src_rate != target_sr {
            Self::resample_stereo(&samples, src_rate, target_sr)
        } else {
            samples.clone()
        };
        info.duration_secs = samples.len() as f32 / (src_rate.max(1) as f32);
        info.sample_rate = target_sr;

        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.advance_session_locked(
            &mut state,
            Some((owner, owner_entry_id, owner_context_id)),
            Some(false),
        );
        self.is_loading.store(false, Ordering::Release);
        Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((samples, src_rate));
        }
        self.pcm_bank.publish(active_samples);
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(0, Ordering::SeqCst);
        self.loop_end_frame.store(0, Ordering::SeqCst);
        if let Ok(mut la) = self.loop_anchor.lock() {
            *la = None;
        }
        if let Ok(mut t) = self.track_info.lock() {
            *t = Some(info);
        }
    }

    pub(crate) fn resample_stereo(src: &[[f32; 2]], src_rate: u32, dst_rate: u32) -> Vec<[f32; 2]> {
        crate::dsp::servo::resample_stereo_hq(src, src_rate, dst_rate)
    }

    /// Updates the player's target DAC sample rate.
    /// - In streaming mode, reopens the original source file at the current wall-clock position
    ///   using the new target sample rate.
    /// - In whole-buffer mode, always resamples directly from the retained original source PCM
    ///   so repeated device rate switches preserve duration, pitch, playhead, and loop positions.
    pub fn set_target_sample_rate(&self, new_rate: u32) {
        let clamped = new_rate.max(8000);
        let old_rate = self
            .target_sample_rate
            .swap(clamped, Ordering::SeqCst)
            .max(1);
        if old_rate == clamped {
            return;
        }

        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (was_playing, owner, entry_id, ctx_id) = {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                let active = if self.is_loading.load(Ordering::Acquire) {
                    state.desired_playing
                } else {
                    self.is_playing()
                };
                (
                    active,
                    state.owner,
                    state.owner_entry_id,
                    state.owner_context_id,
                )
            };
            let old_pos = self.position.load(Ordering::SeqCst);
            let pos_secs = (old_pos as f64 / old_rate as f64) as f32;
            let path_opt = self.streaming_path.lock().ok().and_then(|g| g.clone());
            if let Some(path) = path_opt {
                self.start_streaming_session(path, pos_secs, was_playing, owner, entry_id, ctx_id);
            }
            return;
        }

        let (new_len, exact_duration_secs) = {
            let src_opt = self.source_samples.lock().ok().and_then(|g| g.clone());
            if let Some((orig, orig_rate)) = src_opt {
                if orig.is_empty() {
                    (0, 0.0f32)
                } else {
                    let dur = orig.len() as f32 / (orig_rate.max(1) as f32);
                    let resampled = if orig_rate == clamped {
                        orig
                    } else {
                        Self::resample_stereo(&orig, orig_rate, clamped)
                    };
                    let len = resampled.len();
                    self.pcm_bank.publish(resampled);
                    (len, dur)
                }
            } else if let Some(orig) = self.pcm_bank.clone_active() {
                if orig.is_empty() {
                    (0, 0.0f32)
                } else {
                    if let Ok(mut src_guard) = self.source_samples.lock() {
                        *src_guard = Some((orig.clone(), old_rate));
                    }
                    let dur = orig.len() as f32 / (old_rate.max(1) as f32);
                    let resampled = Self::resample_stereo(&orig, old_rate, clamped);
                    let len = resampled.len();
                    self.pcm_bank.publish(resampled);
                    (len, dur)
                }
            } else {
                (0, 0.0f32)
            }
        };

        if new_len > 0 {
            let max_pos = new_len.saturating_sub(1);
            let old_pos = self.position.load(Ordering::SeqCst);
            let pos_secs = self
                .position_anchor
                .lock()
                .ok()
                .and_then(|g| {
                    g.as_ref()
                        .filter(|a| a.frame == old_pos)
                        .map(|a| a.exact_secs)
                })
                .unwrap_or_else(|| (old_pos as f64) / (old_rate as f64));
            let new_pos = ((pos_secs * (clamped as f64)).round() as usize).min(max_pos);
            self.position.store(new_pos, Ordering::SeqCst);
            if let Ok(mut a) = self.position_anchor.lock() {
                *a = Some(RateAnchor {
                    frame: new_pos,
                    exact_secs: pos_secs,
                });
            }

            let old_ls = self.loop_start_frame.load(Ordering::SeqCst);
            let old_le = self.loop_end_frame.load(Ordering::SeqCst);
            let (ls_secs, le_secs) = self
                .loop_anchor
                .lock()
                .ok()
                .and_then(|g| {
                    g.as_ref()
                        .filter(|(s_a, e_a)| s_a.frame == old_ls && e_a.frame == old_le)
                        .map(|(s_a, e_a)| (s_a.exact_secs, e_a.exact_secs))
                })
                .unwrap_or_else(|| {
                    (
                        (old_ls as f64) / (old_rate as f64),
                        (old_le as f64) / (old_rate as f64),
                    )
                });
            let new_ls = ((ls_secs * (clamped as f64)).round() as usize).min(new_len);
            let new_le = ((le_secs * (clamped as f64)).round() as usize).min(new_len);
            self.loop_start_frame.store(new_ls, Ordering::SeqCst);
            self.loop_end_frame.store(new_le, Ordering::SeqCst);
            if let Ok(mut la) = self.loop_anchor.lock() {
                *la = Some((
                    RateAnchor {
                        frame: new_ls,
                        exact_secs: ls_secs,
                    },
                    RateAnchor {
                        frame: new_le,
                        exact_secs: le_secs,
                    },
                ));
            }

            if let Ok(mut t) = self.track_info.lock() {
                if let Some(ref mut info) = *t {
                    info.sample_rate = clamped;
                    info.duration_secs = exact_duration_secs;
                }
            }
        }
    }

    /// Clones the currently loaded whole PCM buffer and sample rate without blocking the audio callback.
    pub fn clone_samples(&self) -> Option<(Vec<[f32; 2]>, u32)> {
        let s = self.pcm_bank.clone_active()?;
        if s.is_empty() {
            return None;
        }
        Some((s, self.target_sample_rate.load(Ordering::Relaxed).max(1)))
    }

    pub fn sample_rate(&self) -> f32 {
        self.target_sample_rate.load(Ordering::Relaxed).max(1) as f32
    }

    fn total_frames_current(&self) -> usize {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            self.stream_ring.total_frames_hint.load(Ordering::Acquire)
        } else {
            self.pcm_bank.len()
        }
    }

    /// Returns `(current_frame, total_frames)` for exact frame-locked timeline tracking.
    pub fn position_frame(&self) -> (usize, usize) {
        let cur = self.position.load(Ordering::SeqCst);
        let total = self.total_frames_current();
        if total > 0 {
            (cur.min(total), total)
        } else {
            (cur, 0)
        }
    }

    /// Configures real-time A-B loop playback. When enabled with `end_frame > start_frame`,
    /// playback seamlessly wraps back to `start_frame` at `end_frame`.
    pub fn set_loop_region(&self, enabled: bool, start_frame: usize, end_frame: usize) {
        let (s, e) = if start_frame <= end_frame {
            (start_frame, end_frame)
        } else {
            (end_frame, start_frame)
        };
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(s, Ordering::SeqCst);
        self.loop_end_frame.store(e, Ordering::SeqCst);
        self.loop_enabled.store(enabled && e > s, Ordering::SeqCst);
    }

    pub fn is_loop_enabled(&self) -> bool {
        self.loop_enabled.load(Ordering::Relaxed)
    }

    /// Returns true if decoded audio samples or an active streaming source are loaded.
    pub fn has_loaded_audio(&self) -> bool {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            self.stream_ring.available() > 0
                || self.is_loading.load(Ordering::Acquire)
                || self
                    .streaming_path
                    .lock()
                    .map(|p| p.is_some())
                    .unwrap_or(false)
        } else {
            !self.pcm_bank.is_empty()
        }
    }

    pub fn load_test_samples(&self, samples: Vec<[f32; 2]>) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let _ =
            self.advance_session_locked(&mut state, Some((PlaybackOwner::None, 0, 0)), Some(false));
        self.is_loading.store(false, Ordering::Release);
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        let sr = self.target_sample_rate.load(Ordering::Relaxed).max(8000);
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((samples.clone(), sr));
        }
        self.pcm_bank.publish(samples);
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
    }

    pub fn play(&self) {
        let reopen_target = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            if !self.has_loaded_audio() {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                return;
            }
            let is_streaming = self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING;
            let ring_exhausted = !self.is_loading.load(Ordering::Acquire)
                && self.stream_ring.available() == 0
                && self.stream_ring.eof.load(Ordering::Acquire);
            if is_streaming && (state.streaming_needs_reopen || ring_exhausted) {
                self.streaming_path
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .map(|path| {
                        (
                            path,
                            state.owner,
                            state.owner_entry_id,
                            state.owner_context_id,
                        )
                    })
            } else {
                state.desired_playing = true;
                state.last_completed_gen = None;
                self.pending_completion_gen
                    .store(NO_COMPLETION, Ordering::SeqCst);
                self.has_finished.store(false, Ordering::SeqCst);
                if !self.is_loading.load(Ordering::Acquire) {
                    Self::set_playing_for_gen(&self.session_play_state, state.generation, true);
                }
                None
            }
        };
        if let Some((path, owner, entry_id, ctx_id)) = reopen_target {
            self.start_streaming_session(path, 0.0, true, owner, entry_id, ctx_id);
        }
    }

    pub fn pause(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        state.desired_playing = false;
        Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
    }

    /// Stops playback, rewinds to 0, and invalidates pending async loads and completions
    /// from the stopped session without altering ownership metadata.
    pub fn stop(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let _ = self.advance_session_locked(&mut state, None, Some(false));
        self.position.store(0, Ordering::SeqCst);
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            state.streaming_needs_reopen = true;
        }
    }

    /// Completely purges loaded audio samples, cancels streaming decode, clears owner,
    /// and clears metadata.
    pub fn clear(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let _ =
            self.advance_session_locked(&mut state, Some((PlaybackOwner::None, 0, 0)), Some(false));
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(0, Ordering::SeqCst);
        self.loop_end_frame.store(0, Ordering::SeqCst);
        if let Ok(mut la) = self.loop_anchor.lock() {
            *la = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = None;
        }
        self.pcm_bank.clear();
        if let Ok(mut t) = self.track_info.lock() {
            *t = None;
        }
    }

    pub fn toggle(&self) -> bool {
        let (next, reopen_target) = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            if !self.has_loaded_audio() {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                return false;
            }
            let currently_playing = if self.is_loading.load(Ordering::Acquire) {
                state.desired_playing
            } else {
                self.is_playing()
            };
            let next = !currently_playing;
            if next {
                let is_streaming =
                    self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING;
                let ring_exhausted = !self.is_loading.load(Ordering::Acquire)
                    && self.stream_ring.available() == 0
                    && self.stream_ring.eof.load(Ordering::Acquire);
                if is_streaming && (state.streaming_needs_reopen || ring_exhausted) {
                    let target =
                        self.streaming_path
                            .lock()
                            .ok()
                            .and_then(|g| g.clone())
                            .map(|path| {
                                (
                                    path,
                                    state.owner,
                                    state.owner_entry_id,
                                    state.owner_context_id,
                                )
                            });
                    if target.is_some() {
                        (true, target)
                    } else {
                        state.desired_playing = false;
                        Self::set_playing_for_gen(
                            &self.session_play_state,
                            state.generation,
                            false,
                        );
                        (false, None)
                    }
                } else {
                    state.desired_playing = true;
                    state.last_completed_gen = None;
                    self.pending_completion_gen
                        .store(NO_COMPLETION, Ordering::SeqCst);
                    self.has_finished.store(false, Ordering::SeqCst);
                    if !self.is_loading.load(Ordering::Acquire) {
                        Self::set_playing_for_gen(&self.session_play_state, state.generation, true);
                    }
                    (true, None)
                }
            } else {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                (false, None)
            }
        };
        if let Some((path, owner, entry_id, ctx_id)) = reopen_target {
            self.start_streaming_session(path, 0.0, true, owner, entry_id, ctx_id);
        }
        next
    }

    pub fn restart(&self) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (owner, entry_id, ctx_id) = {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                (state.owner, state.owner_entry_id, state.owner_context_id)
            };
            if let Some(path) = self.streaming_path.lock().ok().and_then(|g| g.clone()) {
                self.start_streaming_session(path, 0.0, true, owner, entry_id, ctx_id);
                return;
            }
        }
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let session = self.advance_session_locked(&mut state, None, Some(true));
        self.position.store(0, Ordering::SeqCst);
        Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
    }

    pub fn seek_by(&self, delta_secs: f32) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let sr = self.sample_rate().max(1.0);
            let cur_secs = self.position.load(Ordering::SeqCst) as f32 / sr;
            let total_secs = self.total_frames_current() as f32 / sr;
            let target = (cur_secs + delta_secs).clamp(0.0, total_secs.max(0.0));
            self.seek_to_secs(target);
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        let delta_frames = (delta_secs * self.sample_rate()) as isize;
        let cur = self.position.load(Ordering::SeqCst) as isize;
        let max_pos = total.saturating_sub(1) as isize;
        let new_pos = (cur + delta_frames).clamp(0, max_pos) as usize;
        self.position.store(new_pos, Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn seek_to_secs(&self, target_secs: f32) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (was_playing, owner, entry_id, ctx_id) = {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                let active = if self.is_loading.load(Ordering::Acquire) {
                    state.desired_playing
                } else {
                    self.is_playing()
                };
                (
                    active,
                    state.owner,
                    state.owner_entry_id,
                    state.owner_context_id,
                )
            };
            if let Some(path) = self.streaming_path.lock().ok().and_then(|g| g.clone()) {
                self.start_streaming_session(
                    path,
                    target_secs.max(0.0),
                    was_playing,
                    owner,
                    entry_id,
                    ctx_id,
                );
            }
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        let target_frame = (target_secs.max(0.0) * self.sample_rate()).round() as usize;
        self.position
            .store(target_frame.min(total.saturating_sub(1)), Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn seek_to_frame(&self, frame: usize) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let target_secs = frame as f32 / self.sample_rate().max(1.0);
            self.seek_to_secs(target_secs);
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        self.position
            .store(frame.min(total.saturating_sub(1)), Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn is_playing(&self) -> bool {
        (self.session_play_state.load(Ordering::SeqCst) & 1) != 0
    }

    pub fn is_finished(&self) -> bool {
        let enc = self.pending_completion_gen.load(Ordering::SeqCst);
        enc != NO_COMPLETION && (enc - 1) == self.decode_generation.load(Ordering::Acquire)
    }

    pub fn set_finished(&self, finished: bool) {
        if let Ok(mut state) = self.session_state.lock() {
            if finished {
                state.last_completed_gen = None;
                self.has_finished.store(true, Ordering::SeqCst);
                self.pending_completion_gen
                    .store(state.generation.saturating_add(1), Ordering::SeqCst);
            } else {
                self.has_finished.store(false, Ordering::SeqCst);
                self.pending_completion_gen
                    .store(NO_COMPLETION, Ordering::SeqCst);
            }
        }
    }

    fn consume_completion_internal(
        &self,
        expected_owner: Option<PlaybackOwner>,
    ) -> Option<TrackCompletion> {
        let mut state = self.session_state.lock().ok()?;
        let enc = self.pending_completion_gen.load(Ordering::SeqCst);
        if enc == NO_COMPLETION {
            return None;
        }
        let completed_gen = enc - 1;
        if completed_gen != state.generation || state.last_completed_gen == Some(completed_gen) {
            let _ = self.pending_completion_gen.compare_exchange(
                enc,
                NO_COMPLETION,
                Ordering::SeqCst,
                Ordering::Relaxed,
            );
            if completed_gen != state.generation {
                self.has_finished.store(false, Ordering::SeqCst);
            }
            return None;
        }
        if let Some(expected) = expected_owner {
            if state.owner != expected {
                // Leave the pending completion intact for its rightful owner.
                return None;
            }
        }
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.has_finished.store(false, Ordering::SeqCst);
        state.desired_playing = false;
        state.last_completed_gen = Some(completed_gen);
        Some(TrackCompletion {
            session: PlaybackSession {
                generation: state.generation,
                owner: state.owner,
                owner_entry_id: state.owner_entry_id,
                owner_context_id: state.owner_context_id,
            },
        })
    }

    /// Consumes the pending completion event once, returning the owning session identity.
    pub fn consume_completion(&self) -> Option<TrackCompletion> {
        self.consume_completion_internal(None)
    }

    /// Consumes the pending completion event only if it belongs to `expected_owner`.
    pub fn consume_completion_if_owner(
        &self,
        expected_owner: PlaybackOwner,
    ) -> Option<TrackCompletion> {
        self.consume_completion_internal(Some(expected_owner))
    }

    pub fn consume_finished(&self) -> bool {
        self.consume_completion().is_some()
    }

    #[cfg(test)]
    pub(crate) fn set_session_owner_for_test(
        &self,
        owner: PlaybackOwner,
        entry_id: u64,
        context_id: u64,
    ) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        state.owner = owner;
        state.owner_entry_id = entry_id;
        state.owner_context_id = context_id;
        let session = PlaybackSession {
            generation: state.generation,
            owner,
            owner_entry_id: entry_id,
            owner_context_id: context_id,
        };
        let _ = state.session_writer.publish(session);
    }

    #[cfg(test)]
    pub(crate) fn inject_stale_async_result_for_test(&self, result: AsyncLoadResult) {
        if let Ok(mut q) = self.async_load_results.lock() {
            q.push_back(result);
        }
    }

    #[cfg(test)]
    pub(crate) fn push_streaming_chunk_for_test(
        &self,
        gen: u64,
        slice: &[[f32; 2]],
    ) -> Option<usize> {
        let state = self.session_state.lock().ok()?;
        if state.generation != gen {
            return None;
        }
        Some(self.stream_ring.push_chunk(slice))
    }

    #[cfg(test)]
    pub(crate) fn async_result_queue_len_for_test(&self) -> usize {
        self.async_load_results.lock().map(|q| q.len()).unwrap_or(0)
    }

    #[cfg(test)]
    pub(crate) fn set_raw_pending_completion_for_test(&self, gen: u64) {
        self.pending_completion_gen
            .fetch_max(gen.saturating_add(1), Ordering::SeqCst);
    }

    pub fn has_track(&self) -> bool {
        self.track_info.lock().map(|t| t.is_some()).unwrap_or(false)
    }

    pub fn track_info(&self) -> Option<TrackInfo> {
        self.track_info.lock().ok().and_then(|t| t.clone())
    }

    pub fn progress(&self) -> (f32, f32) {
        let cur = self.position.load(Ordering::SeqCst);
        let total = self.total_frames_current();
        let sr = self.sample_rate();
        let cur_secs = cur as f32 / sr;
        let total_secs = total as f32 / sr;
        (cur_secs, total_secs)
    }

    pub fn position(&self) -> (f32, f32) {
        self.progress()
    }

    #[cfg(all(target_os = "macos", not(test)))]
    fn sync_macos_system_volume(pct: usize) {
        let script = format!("set volume output volume {}", pct);
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output();
    }

    #[cfg(all(target_os = "macos", not(test)))]
    pub fn get_macos_system_volume() -> Option<usize> {
        let output = std::process::Command::new("osascript")
            .args(["-e", "output volume of (get volume settings)"])
            .output()
            .ok()?;
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout);
            s.trim().parse::<usize>().ok()
        } else {
            None
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume_pct() as f32 / 100.0
    }

    pub fn volume_pct(&self) -> usize {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            static LAST_CHECK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let last = LAST_CHECK.load(Ordering::Relaxed);
            if now.saturating_sub(last) > 800 {
                LAST_CHECK.store(now, Ordering::Relaxed);
                if let Some(sys) = Self::get_macos_system_volume() {
                    self.volume.store(sys, Ordering::Relaxed);
                    return sys;
                }
            }
        }
        self.volume.load(Ordering::Relaxed)
    }

    pub fn set_volume(&self, vol: f32) {
        let pct = (vol * 100.0).clamp(0.0, 100.0).round() as usize;
        self.set_volume_pct(pct);
    }

    pub fn set_volume_pct(&self, pct: usize) {
        let safe = pct.min(100);
        self.volume.store(safe, Ordering::Relaxed);
        #[cfg(all(target_os = "macos", not(test)))]
        {
            Self::sync_macos_system_volume(safe);
        }
        let (_, sys) = crate::dsp::volume_storage::load_volume_settings();
        crate::dsp::volume_storage::save_volume_settings(safe, sys);
    }

    pub fn adjust_volume(&self, delta: f32) -> f32 {
        let step = (delta * 100.0).round() as isize;
        let new_pct = self.adjust_volume_pct(step);
        new_pct as f32 / 100.0
    }

    pub fn adjust_volume_pct(&self, delta: isize) -> usize {
        let cur = self.volume_pct();
        let new_pct = (cur as isize + delta).clamp(0, 100) as usize;
        self.set_volume_pct(new_pct);
        new_pct
    }

    /// Read stereo frames into `out` buffer in real time with ZERO mutex locks, ZERO heap
    /// allocations, and ZERO deallocations.
    ///
    /// Guarantees that any unwritten tail `out[count..]` when reaching end-of-track is
    /// explicitly zero-filled (`[0.0, 0.0]`) so callers can never observe stale scratch data.
    #[inline]
    pub fn read_frames(&self, out: &mut [[f32; 2]]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let play_state = self.session_play_state.load(Ordering::Acquire);
        if (play_state & 1) == 0 {
            return 0;
        }
        let play_gen = play_state >> 1;

        let mark_eof = || {
            let expected = Self::encode_play_state(play_gen, true);
            let cleared = Self::encode_play_state(play_gen, false);
            if self
                .session_play_state
                .compare_exchange(expected, cleared, Ordering::SeqCst, Ordering::Acquire)
                .is_ok()
            {
                self.has_finished.store(true, Ordering::SeqCst);
                self.pending_completion_gen
                    .fetch_max(play_gen.saturating_add(1), Ordering::SeqCst);
            }
        };

        let count = if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (written, eof) = self.stream_ring.pop_realtime(out);
            if written > 0 && self.decode_generation.load(Ordering::Acquire) == play_gen {
                self.position.fetch_add(written, Ordering::Relaxed);
            }
            if eof {
                mark_eof();
            }
            written
        } else {
            let Some(count) = self.pcm_bank.with_active_slice(|samples| {
                if samples.is_empty() {
                    mark_eof();
                    out.fill([0.0, 0.0]);
                    return 0;
                }

                let orig_cur = self.position.load(Ordering::Relaxed);
                let mut cur = orig_cur;
                let needed = out.len();
                let loop_on = self.loop_enabled.load(Ordering::Relaxed);
                let l_start = self.loop_start_frame.load(Ordering::Relaxed);
                let l_end = self
                    .loop_end_frame
                    .load(Ordering::Relaxed)
                    .min(samples.len());

                if loop_on && l_end > l_start {
                    let mut written = 0usize;
                    while written < needed {
                        if cur < l_start || cur >= l_end {
                            cur = l_start;
                        }
                        let avail = l_end - cur;
                        let take = (needed - written).min(avail);
                        out[written..written + take].copy_from_slice(&samples[cur..cur + take]);
                        written += take;
                        cur += take;
                        if cur >= l_end {
                            cur = l_start;
                        }
                    }
                    if self.decode_generation.load(Ordering::Acquire) == play_gen {
                        let _ = self.position.compare_exchange(
                            orig_cur,
                            cur,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                    }
                    written
                } else {
                    let available = samples.len().saturating_sub(cur);

                    if available == 0 {
                        mark_eof();
                        out.fill([0.0, 0.0]);
                        return 0;
                    }

                    let count = needed.min(available);
                    out[..count].copy_from_slice(&samples[cur..cur + count]);
                    if self.decode_generation.load(Ordering::Acquire) == play_gen {
                        let _ = self.position.compare_exchange(
                            orig_cur,
                            cur + count,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                    }
                    if count < needed {
                        out[count..].fill([0.0, 0.0]);
                        mark_eof();
                    }
                    count
                }
            }) else {
                mark_eof();
                out.fill([0.0, 0.0]);
                return 0;
            };
            count
        };

        #[cfg(all(target_os = "macos", not(test)))]
        {
            // Hardware DAC volume is in 1:1 control of output. Pass at unity dynamic range.
        }
        #[cfg(any(not(target_os = "macos"), test))]
        {
            let vol = self.volume.load(Ordering::Relaxed) as f32 / 100.0;
            if (vol - 1.0).abs() > 1e-4 {
                for frame in out[..count].iter_mut() {
                    frame[0] *= vol;
                    frame[1] *= vol;
                }
            }
        }

        count
    }
}

impl Drop for TrackPlayer {
    fn drop(&mut self) {
        self.decode_generation.fetch_add(1, Ordering::SeqCst);
        Self::reap_stale_children(&self.active_children, &self.reaper_tx, None);
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::mpsc::{Receiver, SyncSender};
    use std::thread::ThreadId;
    use std::time::Instant;

    pub(crate) struct DecodeGate {
        pub entered: SyncSender<ThreadId>,
        pub resume: Receiver<()>,
    }

    impl DecodeGate {
        pub(super) fn wait(self) {
            self.entered.send(std::thread::current().id()).unwrap();
            self.resume
                .recv_timeout(Duration::from_secs(10))
                .expect("decode gate watchdog");
        }
    }

    // Observe the publication barrier without draining the UI's result queue.
    pub(crate) fn wait_for_result(player: &TrackPlayer, generation: u64) -> AsyncLoadResult {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(result) = player
                .async_load_results
                .lock()
                .unwrap()
                .iter()
                .find(|result| result.generation == generation)
            {
                return result.clone();
            }
            assert!(
                Instant::now() < deadline,
                "no queued result for generation {generation}"
            );
            std::thread::yield_now();
        }
    }

    pub(crate) fn write_wav(path: &Path, sample_rate: u32, samples: &[i16]) {
        let bytes = samples.len() as u32 * 4;
        let mut wav = Vec::with_capacity(44 + bytes as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + bytes).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&sample_rate.to_le_bytes());
        wav.extend_from_slice(&(sample_rate * 4).to_le_bytes());
        wav.extend_from_slice(&4u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&bytes.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        std::fs::write(path, wav).expect("write test wav");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_track_player_initial_state() {
        let player = TrackPlayer::new(48000.0);
        assert!(!player.is_playing());
        assert!(!player.has_track());
        assert_eq!(player.progress(), (0.0, 0.0));
    }

    #[test]
    fn test_track_player_toggle_and_seek() {
        let player = TrackPlayer::new(48000.0);
        player.load_test_samples(vec![[0.5, -0.5]; 48000 * 10]); // 10 seconds of audio
        assert!(!player.is_playing());
        assert!(player.toggle());
        assert!(player.is_playing());
        assert!(!player.toggle());
        assert!(!player.is_playing());

        // Seek forward 3 seconds
        player.seek_by(3.0);
        assert_eq!(player.position.load(Ordering::SeqCst), 48000 * 3);

        // Read 100 frames with full volume
        let mut buf = [[0.0f32; 2]; 100];
        player.set_volume(1.0);
        player.play();
        let read = player.read_frames(&mut buf);
        assert_eq!(read, 100);
        assert_eq!(buf[0], [0.5, -0.5]);
    }

    #[test]
    fn test_track_player_volume_adjustment() {
        let player = TrackPlayer::new(48000.0);
        player.set_volume(1.0);
        assert_eq!(player.volume(), 1.0);

        // Adjust volume down by 20%
        let v = player.adjust_volume(-0.2);
        assert!((v - 0.8).abs() < 1e-4);
        assert!((player.volume() - 0.8).abs() < 1e-4);

        // Read frames with volume scaling applied
        player.load_test_samples(vec![[1.0, 1.0]; 100]);
        player.play();
        let mut buf = [[0.0f32; 2]; 10];
        let read = player.read_frames(&mut buf);
        assert_eq!(read, 10);
        assert!((buf[0][0] - 0.8).abs() < 1e-4);
        assert!((buf[0][1] - 0.8).abs() < 1e-4);

        // Mute
        player.set_volume(0.0);
        assert_eq!(player.volume(), 0.0);
        let mut mute_buf = [[0.0f32; 2]; 10];
        player.seek_by(-1.0);
        player.read_frames(&mut mute_buf);
        assert_eq!(mute_buf[0], [0.0, 0.0]);

        // Restore audible volume so filtered test runs do not inherit 0.0 from temp volume.json.
        player.set_volume(1.0);
    }

    #[test]
    fn test_track_player_finished_detection() {
        let player = TrackPlayer::new(48000.0);
        assert!(!player.is_finished());

        player.load_test_samples(vec![[0.1, 0.1]; 50]);

        player.play();
        assert!(!player.is_finished());

        // Read all 50 frames
        let mut buf = [[0.0f32; 2]; 50];
        let read = player.read_frames(&mut buf);
        assert_eq!(read, 50);

        // Next read will trigger auto-pause and mark finished
        let mut extra_buf = [[0.0f32; 2]; 10];
        let extra_read = player.read_frames(&mut extra_buf);
        assert_eq!(extra_read, 0);
        assert!(!player.is_playing());
        assert!(player.is_finished());

        // Test atomic consumption
        assert!(player.consume_finished());
        assert!(!player.is_finished());
        assert!(!player.consume_finished());

        // Stopping resets finished flag
        player.stop();
        assert!(!player.is_finished());
    }

    #[test]
    fn test_sinc_resampler_treble_linearity() {
        let in_rate = 44100.0f64;
        let out_rate = 48000.0f64;
        let n_in = 2048;
        let freq = 12000.0f64;
        let mut input_audio = Vec::with_capacity(n_in);
        for i in 0..n_in {
            let s = (2.0 * std::f64::consts::PI * freq * (i as f64) / in_rate).sin() as f32 * 0.70;
            input_audio.push([s, s]);
        }

        let ratio = in_rate / out_rate;
        let out_len = ((input_audio.len() as f64) / ratio) as usize;
        let mut resampled = Vec::with_capacity(out_len);
        let mut history = [[0.0f32; 2]; 16];
        let n_samples = input_audio.len();

        for i in 0..out_len {
            let src_pos = i as f64 * ratio;
            let center_idx = src_pos.floor() as isize;
            let frac = (src_pos - center_idx as f64) as f32;

            for k in 0..16 {
                let sample_idx = (center_idx - 7 + k as isize)
                    .clamp(0, n_samples.saturating_sub(1) as isize)
                    as usize;
                history[k] = input_audio[sample_idx];
            }
            resampled.push(crate::dsp::servo::sinc_interp_16(&history, frac));
        }

        let interior_peak = resampled[200..resampled.len() - 200]
            .iter()
            .map(|f| f[0].abs())
            .fold(0.0f32, f32::max);

        assert!(
            (interior_peak - 0.70).abs() < 0.035,
            "12kHz treble tone amplitude must be preserved by sinc resampler: got {}, expected ~0.70",
            interior_peak
        );
    }

    #[test]
    fn test_probe_real_files() {
        let player = TrackPlayer::new(48000.0);
        let webm_path = std::env::temp_dir()
            .join("orchestria_stream_BriCie - 【BriCie】 White Silence (English Cover).webm");
        if webm_path.exists() {
            let res_webm = player.load_file(&webm_path);
            assert!(
                res_webm.is_ok(),
                "BriCie webm should decode successfully via ffmpeg fallback"
            );
            let info = res_webm.unwrap();
            assert!(info.duration_secs > 400.0);
            assert_eq!(info.channels, 2);
        }
    }

    #[test]
    fn test_v1_2_1_empty_player_cannot_fake_play_or_toggle() {
        let player = TrackPlayer::new(48000.0);
        assert!(!player.has_loaded_audio());
        assert!(!player.is_playing());

        player.play();
        assert!(
            !player.is_playing(),
            "Empty TrackPlayer::play() must not fake-play"
        );

        let toggled = player.toggle();
        assert!(!toggled, "Empty TrackPlayer::toggle() must return false");
        assert!(
            !player.is_playing(),
            "Empty TrackPlayer::toggle() must keep is_playing=false"
        );
    }

    #[test]
    fn test_track_player_load_pcm_and_ab_loop() {
        let player = TrackPlayer::new(1000.0);
        let data: Vec<[f32; 2]> = (0..100).map(|i| [i as f32, -(i as f32)]).collect();
        let info = TrackInfo {
            file_path: PathBuf::from("mem.wav"),
            title: "Mem".to_string(),
            artist: "Test".to_string(),
            duration_secs: 0.1,
            sample_rate: 1000,
            channels: 2,
            format: "WAV".to_string(),
        };
        player.load_pcm_buffer(data, info);
        player.set_volume(1.0);
        assert!(player.has_loaded_audio());

        player.set_loop_region(true, 10, 20);
        assert!(player.is_loop_enabled());
        player.play();

        let mut buf = [[0.0f32; 2]; 25];
        let read = player.read_frames(&mut buf);
        assert_eq!(read, 25);
        assert_eq!(buf[0][0], 10.0);
        assert_eq!(buf[9][0], 19.0);
        assert_eq!(buf[10][0], 10.0);
        assert_eq!(buf[24][0], 14.0);
        assert!(player.is_playing());
        assert!(!player.is_finished());

        player.seek_to_secs(0.05);
        assert_eq!(player.position.load(Ordering::SeqCst), 50);
    }

    #[test]
    fn test_track_player_set_target_sample_rate_preserves_duration_and_position() {
        let player = TrackPlayer::new(44100.0);
        let one_sec_44k = vec![[0.5, -0.5]; 44100];
        let info = TrackInfo {
            file_path: PathBuf::from("tone.wav"),
            title: "Tone".to_string(),
            artist: "Test".to_string(),
            duration_secs: 1.0,
            sample_rate: 44100,
            channels: 2,
            format: "WAV".to_string(),
        };
        player.load_pcm_buffer(one_sec_44k, info);
        player.seek_to_secs(0.5);
        player.set_loop_region(true, 11025, 33075);

        player.set_target_sample_rate(48000);
        assert_eq!(player.sample_rate() as u32, 48000);
        let (cur_s, total_s) = player.progress();
        assert!(
            (total_s - 1.0).abs() < 0.01,
            "Expected ~1.0s duration, got {}",
            total_s
        );
        assert!(
            (cur_s - 0.5).abs() < 0.01,
            "Expected ~0.5s position, got {}",
            cur_s
        );
        let (cur_f, total_f) = player.position_frame();
        assert_eq!(total_f, 48000);
        assert!((cur_f as isize - 24000).abs() <= 2);
        assert_eq!(player.track_info().unwrap().sample_rate, 48000);

        player.set_target_sample_rate(44100);
        assert_eq!(player.sample_rate() as u32, 44100);
        let (cur_s2, total_s2) = player.progress();
        assert!(
            (total_s2 - 1.0).abs() < 0.01,
            "Expected ~1.0s duration, got {}",
            total_s2
        );
        assert!(
            (cur_s2 - 0.5).abs() < 0.01,
            "Expected ~0.5s position, got {}",
            cur_s2
        );
    }

    #[test]
    fn test_track_player_repeated_rate_switches_preserve_source_fidelity_playhead_and_loop() {
        let player = TrackPlayer::new(96000.0);
        let orig_sr = 96_000u32;
        let orig_samples: Vec<[f32; 2]> = (0..orig_sr as usize)
            .map(|i| {
                let t = i as f64 / orig_sr as f64;
                let s = (0.4 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin()
                    + 0.4 * (2.0 * std::f64::consts::PI * 28_000.0 * t).sin())
                    as f32;
                [s, s]
            })
            .collect();

        let info = TrackInfo {
            file_path: PathBuf::from("hires96.flac"),
            title: "HiRes".to_string(),
            artist: "Test".to_string(),
            duration_secs: 1.0,
            sample_rate: orig_sr,
            channels: 2,
            format: "FLAC".to_string(),
        };
        player.load_pcm_buffer(orig_samples.clone(), info);
        player.seek_to_frame(48_000);
        player.set_loop_region(true, 24_000, 72_000);

        for &rate in &[44_100u32, 48_000, 96_000, 44_100, 48_000, 96_000] {
            player.set_target_sample_rate(rate);
            let (cur_s, total_s) = player.progress();
            assert!(
                (total_s - 1.0).abs() < 1e-3,
                "Duration drifted at {} Hz: {}",
                rate,
                total_s
            );
            assert!(
                (cur_s - 0.5).abs() < 1e-3,
                "Playhead drifted at {} Hz: {}",
                rate,
                cur_s
            );
            let ls = player.loop_start_frame.load(Ordering::SeqCst) as f64 / rate as f64;
            let le = player.loop_end_frame.load(Ordering::SeqCst) as f64 / rate as f64;
            assert!(
                (ls - 0.25).abs() < 1e-3,
                "Loop start drifted at {} Hz: {}",
                rate,
                ls
            );
            assert!(
                (le - 0.75).abs() < 1e-3,
                "Loop end drifted at {} Hz: {}",
                rate,
                le
            );
        }

        let (final_buf, final_sr) = player.clone_samples().expect("samples loaded");
        assert_eq!(final_sr, 96_000);
        assert_eq!(final_buf.len(), orig_samples.len());
        assert_eq!(
            final_buf, orig_samples,
            "Returning to source rate must preserve original samples verbatim"
        );
        assert_eq!(player.position_frame().0, 48_000);
        assert_eq!(player.loop_start_frame.load(Ordering::SeqCst), 24_000);
        assert_eq!(player.loop_end_frame.load(Ordering::SeqCst), 72_000);
    }

    #[test]
    fn test_streaming_ring_starvation_recovery_and_eof() {
        let player = TrackPlayer::new(48_000.0);
        player.set_volume(1.0);
        player
            .playback_mode
            .store(MODE_STREAMING_RING, Ordering::Release);
        player.stream_ring.clear();
        // Prefill above watermark
        let prefill = vec![[0.6f32, -0.6f32]; STREAM_PREFILL_WATERMARK + 64];
        assert_eq!(player.stream_ring.push_chunk(&prefill), prefill.len());
        TrackPlayer::set_playing_for_gen(
            &player.session_play_state,
            player.current_generation(),
            true,
        );

        // Drain past available frames while eof == false -> triggers smooth starvation recovery
        let mut out = vec![[0.0f32; 2]; 256];
        let mut total_blocks = 0;
        while player.starvation_events() == 0 && total_blocks < 20 {
            let n = player.read_frames(&mut out);
            assert_eq!(n, 256);
            total_blocks += 1;
        }
        assert_eq!(
            player.starvation_events(),
            1,
            "Must record starvation event on mid-stream underrun"
        );
        assert!(
            player.is_playing(),
            "Starvation must not prematurely terminate playback"
        );

        // Refill ring above recovery watermark + mark EOF -> recovers smoothly and finishes cleanly
        let refill = vec![[0.5f32, 0.5f32]; STREAM_PREFILL_WATERMARK + 128];
        player.stream_ring.push_chunk(&refill);
        player.stream_ring.mark_eof();

        let n1 = player.read_frames(&mut out);
        assert_eq!(n1, 256);
        assert!(
            out[0][0].abs() < out[127][0].abs(),
            "Recovery must fade in smoothly"
        );

        // Drain to EOF
        let mut safety = 0;
        while player.is_playing() && safety < 32 {
            let _ = player.read_frames(&mut out);
            safety += 1;
        }
        assert!(
            player.is_finished(),
            "Must mark finished cleanly once streaming ring hits EOF"
        );
    }

    #[test]
    fn test_cancellable_streaming_worker_and_async_wav_decode() {
        let tmp = std::env::temp_dir().join(format!(
            "orchestria_stream_worker_test_{}.wav",
            std::process::id()
        ));
        // Write a tiny valid 44.1 kHz stereo 16-bit PCM WAV (~0.25s = 11,025 frames)
        let samples: Vec<i16> = (0..11_025)
            .map(|i| {
                ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 44_100.0).sin() * 16_000.0) as i16
            })
            .collect();
        test_support::write_wav(&tmp, 44_100, &samples);

        let player = TrackPlayer::new(48_000.0);
        let gen = player.start_streaming_file(tmp.clone(), true);

        let mut loaded = None;
        for _ in 0..100 {
            if let Some(res) = player.poll_async_load() {
                loaded = Some(res);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let res = loaded.expect("streaming worker must deliver AsyncLoadResult");
        assert_eq!(res.generation, gen);
        assert!(res.result.is_ok());
        assert!(player.is_playing());
        assert!(player.streaming_buffered_frames() > 0);

        let mut block = [[0.0f32; 2]; 256];
        let got = player.read_frames(&mut block);
        assert_eq!(got, 256);
        assert!(block.iter().any(|f| f[0].abs() > 0.05));

        // Cancel decode cleanly
        let next_gen = player.cancel_decode();
        assert!(next_gen > gen);
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn b2_stale_play_state_cas_cannot_pause_restarted_session() {
        let player = TrackPlayer::new(48_000.0);
        player.load_test_samples(vec![[0.25, 0.25]; 512]);
        player.play();
        let old_gen = player.current_generation();
        player.restart();
        let new_gen = player.current_generation();
        assert!(new_gen > old_gen);
        assert!(player.is_playing());

        // Simulate a preempted audio callback attempting to mark EOF for `old_gen`.
        let stale_expected = TrackPlayer::encode_play_state(old_gen, true);
        let stale_cleared = TrackPlayer::encode_play_state(old_gen, false);
        assert!(player
            .session_play_state
            .compare_exchange(
                stale_expected,
                stale_cleared,
                Ordering::SeqCst,
                Ordering::Acquire,
            )
            .is_err());
        assert!(player.is_playing());
        assert!(!player.is_finished());
    }

    #[test]
    fn b2_in_memory_seek_preserves_playing_and_post_eof_toggle_resumes() {
        let player = TrackPlayer::new(48_000.0);
        player.load_test_samples(vec![[0.5, -0.5]; 48_000]);
        player.play();
        assert!(player.is_playing());

        let mut buf = [[0.0f32; 2]; 256];
        player.seek_by(0.25);
        assert!(player.is_playing(), "seek_by must preserve active playback");
        assert_eq!(player.read_frames(&mut buf), 256);

        player.seek_to_secs(0.5);
        assert!(
            player.is_playing(),
            "seek_to_secs must preserve active playback"
        );
        assert_eq!(player.read_frames(&mut buf), 256);

        player.seek_to_frame(47_900);
        assert!(
            player.is_playing(),
            "seek_to_frame must preserve active playback"
        );
        let tail = player.read_frames(&mut buf);
        assert_eq!(tail, 100);
        assert!(!player.is_playing(), "natural EOF must stop playback");
        assert!(player.is_finished());

        // Seeking back and pressing toggle() once after EOF must resume immediately.
        player.seek_to_frame(0);
        assert!(
            !player.is_playing(),
            "seeking while paused/EOF must stay paused"
        );
        assert!(
            player.toggle(),
            "first toggle() after EOF must resume playback"
        );
        assert!(player.is_playing());
        assert_eq!(player.read_frames(&mut buf), 256);
    }

    #[test]
    fn test_native_format_decode_failure_without_ffmpeg_reports_decoder_failed() {
        let dir = std::env::temp_dir().join(format!(
            "orchestria_native_decode_err_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let corrupt_flac = dir.join("corrupt.flac");
        let trunc_wav = dir.join("truncated.wav");
        let opus_file = dir.join("external.opus");
        std::fs::write(&corrupt_flac, b"NOT_A_REAL_FLAC_HEADER_BYTES").unwrap();
        std::fs::write(&trunc_wav, b"RIFF\x10\x00\x00\x00WAVEfmt ").unwrap();
        std::fs::write(&opus_file, b"OggS\x00\x02fake_opus_payload").unwrap();

        let player = TrackPlayer::new(48_000.0);
        *player.ffmpeg_bin_override.lock().unwrap() = Some(std::ffi::OsString::from(
            "orchestria-nonexistent-ffmpeg-bin",
        ));

        let wait_err = |path: PathBuf| -> Option<PlaybackErrorKind> {
            let gen = player.start_streaming_file(path, true);
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if let Some(res) = player.poll_async_load() {
                    if res.generation == gen {
                        return res.error_kind;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            panic!("timed out waiting for decode result for gen {gen}");
        };

        assert_eq!(
            wait_err(corrupt_flac),
            Some(PlaybackErrorKind::DecoderFailed),
            "corrupt native FLAC must report DecoderFailed even when ffmpeg is missing"
        );
        assert_eq!(
            wait_err(trunc_wav),
            Some(PlaybackErrorKind::DecoderFailed),
            "truncated native WAV must report DecoderFailed even when ffmpeg is missing"
        );
        assert_eq!(
            wait_err(opus_file),
            Some(PlaybackErrorKind::MissingDecoder),
            "external-decoder format (.opus) must still report MissingDecoder when ffmpeg is missing"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_cancel_decode_streaming_reopens_cleanly_on_play() {
        let tmp = std::env::temp_dir().join(format!(
            "orchestria_cancel_reopen_test_{}.wav",
            std::process::id()
        ));
        let samples: Vec<i16> = (0..24_000)
            .map(|i| {
                ((2.0 * std::f64::consts::PI * 440.0 * i as f64 / 48_000.0).sin() * 14_000.0) as i16
            })
            .collect();
        test_support::write_wav(&tmp, 48_000, &samples);

        let player = TrackPlayer::new(48_000.0);
        player.set_volume(1.0);
        let gen1 = player.start_streaming_file(tmp.clone(), true);
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(res) = player.poll_async_load() {
                if res.generation == gen1 {
                    assert!(res.result.is_ok());
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for gen1"
            );
            std::thread::sleep(Duration::from_millis(5));
        }

        let _ = player.cancel_decode();
        assert!(!player.is_playing());

        // Resuming after cancel_decode() must reopen the streaming decoder cleanly.
        player.play();
        let gen2 = player.current_generation();
        assert!(gen2 > gen1, "play() after cancel_decode must reopen stream");
        let deadline2 = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(res) = player.poll_async_load() {
                if res.generation == gen2 {
                    assert!(res.result.is_ok());
                    break;
                }
            }
            assert!(
                std::time::Instant::now() < deadline2,
                "timed out waiting for gen2"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(player.is_playing());
        let mut block = [[0.0f32; 2]; 256];
        assert_eq!(player.read_frames(&mut block), 256);
        assert!(block.iter().any(|f| f[0].abs() > 0.05));

        let _ = player.cancel_decode();
        let _ = std::fs::remove_file(&tmp);
    }
}
