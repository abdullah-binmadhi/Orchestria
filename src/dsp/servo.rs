//! Lock-free Ring Buffer with Continuous-Phase Hermite Cubic Resampling.
//!
//! Synchronizes capture stream and playback stream across separate hardware clocks.
//! Maintains continuous sub-sample phase across callback boundaries, eliminating sample
//! drops, boundary clicks, and metallic robotic modulation for studio-master audio quality.

mod control;
mod interpolation;
mod reader;
mod worker;

#[cfg(test)]
mod tests;

pub use interpolation::{hermite_interp_4, sinc_interp_16};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

pub use super::resampler::{resample_stereo_hq, AntiAliasSincBank};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResamplingMode {
    #[default]
    AudiophileSinc,
    FastHermite,
}

/// Per-frame accounting snapshot across producers, ring buffer, and output rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FrameAccountingSnapshot {
    pub requested_frames: u64,
    pub accepted_frames: u64,
    pub dropped_frames: u64,
    pub rendered_frames: u64,
    pub overflow_events: u64,
    pub underrun_events: u64,
}

pub struct ServoWriter {
    producer: rtrb::Producer<[f32; 2]>,
    shared: ServoControl,
}

impl ServoWriter {
    /// Write stereo frames into lock-free ring buffer and account for every requested,
    /// accepted, and overflow-dropped frame without allocating or locking.
    #[inline]
    pub fn write(&mut self, frames: &[[f32; 2]]) -> usize {
        let req = frames.len();
        if req == 0 {
            return 0;
        }
        self.shared
            .0
            .requested_frames
            .fetch_add(req as u64, Ordering::Relaxed);
        let mut written = 0;
        for &frame in frames {
            if self.producer.push(frame).is_ok() {
                written += 1;
            } else {
                break; // Buffer full (overflow)
            }
        }
        if written > 0 {
            self.shared
                .0
                .accepted_frames
                .fetch_add(written as u64, Ordering::Relaxed);
        }
        if written < req {
            let dropped = (req - written) as u64;
            self.shared
                .0
                .dropped_frames
                .fetch_add(dropped, Ordering::Relaxed);
            self.shared
                .0
                .overflow_events
                .fetch_add(1, Ordering::Relaxed);
        }
        written
    }

    pub fn control(&self) -> ServoControl {
        self.shared.clone()
    }

    pub fn slots(&self) -> usize {
        self.producer.slots()
    }
}

const CUSHION_LADDER: [usize; 9] = [256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096];
const AUTO_CUSHION_GRACE_MS: u64 = 2_000;
const AUTO_CUSHION_COOLDOWN_MS: u64 = 10_000;
const AUTO_CUSHION_UNDERRUN_THRESHOLD: u64 = 3;
const MAX_CORRECTION: f32 = 0.008;
const HISTORY_FRAMES: usize = 16;
// Keep a small input reserve even when the requested cushion is one block or less.
const INPUT_RESERVE: usize = 16;
const RESAMPLER_QUEUE_CAP: usize = 4;
const FORMAT_CHANGE_TOL: f64 = 0.005;
const DOWNSAMPLE_THRESHOLD: f64 = 1.005;
const MIN_RESAMPLER_RATIO: f64 = 0.1;
const MAX_RESAMPLER_RATIO: f64 = 8.0;
const WORKER_POLL_INTERVAL: Duration = Duration::from_millis(2);

#[inline]
fn encode_resampling_mode(mode: ResamplingMode) -> u8 {
    match mode {
        ResamplingMode::FastHermite => 0,
        ResamplingMode::AudiophileSinc => 1,
    }
}

#[inline]
fn decode_resampling_mode(raw: u8) -> ResamplingMode {
    match raw {
        0 => ResamplingMode::FastHermite,
        _ => ResamplingMode::AudiophileSinc,
    }
}

fn validate_resampler_ratio(ratio: f64) -> Result<f64, String> {
    if !ratio.is_finite() {
        return Err(format!("invalid resampling ratio {ratio}: must be finite"));
    }
    if !(MIN_RESAMPLER_RATIO..=MAX_RESAMPLER_RATIO).contains(&ratio) {
        return Err(format!(
            "unsupported resampling ratio {ratio}: must be in [{MIN_RESAMPLER_RATIO}, {MAX_RESAMPLER_RATIO}]"
        ));
    }
    Ok(ratio)
}

/// Immutable resampler configuration exchanged between the control worker and `ServoReader`.
/// Transferred with unique ownership (`Box`) over preallocated bounded SPSC rings so the audio
/// callback never constructs or drops a filter bank.
struct ResamplerConfig {
    generation: u64,
    nominal_ratio: f64,
    mode: ResamplingMode,
    aa_bank: Option<AntiAliasSincBank>,
    bank_bytes: usize,
    owner: Option<std::sync::Weak<ServoShared>>,
}

impl ResamplerConfig {
    fn initial(shared: &Arc<ServoShared>) -> Self {
        Self {
            generation: 0,
            nominal_ratio: 1.0,
            mode: ResamplingMode::AudiophileSinc,
            aa_bank: None,
            bank_bytes: 0,
            owner: Some(Arc::downgrade(shared)),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct ResamplerRequest {
    generation: u64,
    ratio: f64,
    mode: ResamplingMode,
}

/// Snapshot of off-thread resampler configuration preparation and memory reclamation counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResamplerWorkerStats {
    pub requested_generation: u64,
    pub processed_generation: u64,
    pub applied_generation: u64,
    pub configs_built: u64,
    pub configs_destroyed: u64,
    pub coalesced_requests: u64,
    pub banks_live: usize,
    pub bank_bytes_live: usize,
    pub ready_queued: usize,
    pub retire_queued: usize,
    pub worker_running: bool,
}

#[cfg(test)]
pub(crate) struct ResamplerWorkerGate {
    pub entered: std::sync::mpsc::SyncSender<u64>,
    pub resume: std::sync::mpsc::Receiver<()>,
}

#[cfg(test)]
impl ResamplerWorkerGate {
    fn wait(self, tag: u64) {
        let _ = self.entered.send(tag);
        let _ = self.resume.recv_timeout(Duration::from_secs(10));
    }
}

struct ResamplerWorkerState {
    latest_request: Option<ResamplerRequest>,
    last_error: Option<String>,
    shutdown: bool,
    reader_dropped: bool,
    #[cfg(test)]
    pause_before_build: Option<ResamplerWorkerGate>,
    #[cfg(test)]
    pause_before_retire: Option<ResamplerWorkerGate>,
}

struct ServoShared {
    capacity_frames: usize,
    target_frames: AtomicUsize,
    minimum_frames: AtomicUsize,
    base_target_frames: AtomicUsize,
    underrun_count: AtomicU64,
    total_underrun_events: AtomicU64,
    requested_frames: AtomicU64,
    accepted_frames: AtomicU64,
    dropped_frames: AtomicU64,
    rendered_frames: AtomicU64,
    overflow_events: AtomicU64,
    pending_trim: AtomicBool,
    pending_reset: AtomicBool,
    nominal_ratio_bits: AtomicU64,
    applied_ratio_bits: AtomicU64,
    resampling_mode: AtomicU8,
    desired_generation: AtomicU64,
    processed_generation: AtomicU64,
    applied_generation: AtomicU64,
    configs_built: AtomicU64,
    configs_destroyed: AtomicU64,
    coalesced_requests: AtomicU64,
    banks_live: AtomicUsize,
    bank_bytes_live: AtomicUsize,
    ready_queued: AtomicUsize,
    retire_queued: AtomicUsize,
    worker_running: AtomicBool,
    worker_state: Mutex<ResamplerWorkerState>,
    worker_cvar: Condvar,
    worker_handle: Mutex<Option<thread::JoinHandle<()>>>,
    buffered_slots: AtomicUsize,
    drift_ppm_bits: AtomicU32,
    auto_cushion_bumped: AtomicBool,
    auto_cushion_max_frames: AtomicUsize,
    grace_until_epoch_ms: AtomicU64,
    last_bump_epoch_ms: AtomicU64,
}

/// Lock-free atomic control handle shared between UI, capture reader, watchdog, and `ServoReader`.
#[derive(Clone)]
pub struct ServoControl(Arc<ServoShared>);

impl ServoControl {
    fn new(capacity_frames: usize, initial_target: usize) -> Self {
        let clamped = initial_target.max(64);
        Self(Arc::new(ServoShared {
            capacity_frames,
            target_frames: AtomicUsize::new(clamped),
            minimum_frames: AtomicUsize::new(0),
            base_target_frames: AtomicUsize::new(clamped),
            underrun_count: AtomicU64::new(0),
            total_underrun_events: AtomicU64::new(0),
            requested_frames: AtomicU64::new(0),
            accepted_frames: AtomicU64::new(0),
            dropped_frames: AtomicU64::new(0),
            rendered_frames: AtomicU64::new(0),
            overflow_events: AtomicU64::new(0),
            pending_trim: AtomicBool::new(false),
            pending_reset: AtomicBool::new(false),
            nominal_ratio_bits: AtomicU64::new(1.0f64.to_bits()),
            applied_ratio_bits: AtomicU64::new(1.0f64.to_bits()),
            resampling_mode: AtomicU8::new(encode_resampling_mode(ResamplingMode::AudiophileSinc)),
            desired_generation: AtomicU64::new(0),
            processed_generation: AtomicU64::new(0),
            applied_generation: AtomicU64::new(0),
            // Starts at 1 for the initial `1.0x` config owned by `ServoReader`.
            configs_built: AtomicU64::new(1),
            configs_destroyed: AtomicU64::new(0),
            coalesced_requests: AtomicU64::new(0),
            banks_live: AtomicUsize::new(0),
            bank_bytes_live: AtomicUsize::new(0),
            ready_queued: AtomicUsize::new(0),
            retire_queued: AtomicUsize::new(0),
            worker_running: AtomicBool::new(false),
            worker_state: Mutex::new(ResamplerWorkerState {
                latest_request: None,
                last_error: None,
                shutdown: false,
                reader_dropped: false,
                #[cfg(test)]
                pause_before_build: None,
                #[cfg(test)]
                pause_before_retire: None,
            }),
            worker_cvar: Condvar::new(),
            worker_handle: Mutex::new(None),
            buffered_slots: AtomicUsize::new(0),
            drift_ppm_bits: AtomicU32::new(0.0f32.to_bits()),
            auto_cushion_bumped: AtomicBool::new(false),
            auto_cushion_max_frames: AtomicUsize::new(2048),
            grace_until_epoch_ms: AtomicU64::new(0),
            last_bump_epoch_ms: AtomicU64::new(0),
        }))
    }
}

const SERVO_HISTORY_CAP: usize = 1024; // power of two; holds up to 640-tap anti-alias kernel (192->44.1 kHz)

pub struct ServoReader {
    consumer: rtrb::Consumer<[f32; 2]>,
    shared: ServoControl,
    nominal_ratio: f64,
    integral_err: f32,
    prev_err: f32,
    drift_ppm: f32,
    // 16-sample history buffer for fast matched-rate/upsampling Blackman-Harris sinc & Hermite
    history: [[f32; 2]; HISTORY_FRAMES],
    // 1024-sample circular history ring + immutable off-thread-built anti-alias config
    aa_ring: Vec<[f32; 2]>,
    aa_head: usize,
    active_config: Option<Box<ResamplerConfig>>,
    ready_rx: rtrb::Consumer<Box<ResamplerConfig>>,
    retire_tx: rtrb::Producer<Box<ResamplerConfig>>,
    phase: f64,
    primed: bool,
    gain_env: f32,
    in_underrun_recovery: bool,
    recent_signal_peak: f32,
    xfade_tail: [[f32; 2]; 128],
    xfade_pos: usize,
    pub resampling_mode: ResamplingMode,
}

/// Create a split lock-free servo ring buffer pair backed by an off-thread resampler worker.
pub fn create_servo_ring_buffer(
    capacity: usize,
    initial_target: usize,
) -> (ServoWriter, ServoReader) {
    let (producer, consumer) = rtrb::RingBuffer::new(capacity);
    let (ready_tx, ready_rx) = rtrb::RingBuffer::new(RESAMPLER_QUEUE_CAP);
    let (retire_tx, retire_rx) = rtrb::RingBuffer::new(RESAMPLER_QUEUE_CAP);
    let shared = ServoControl::new(capacity, initial_target);
    shared.spawn_resampler_worker(ready_tx, retire_rx);

    let writer = ServoWriter {
        producer,
        shared: shared.clone(),
    };
    let initial_config = Box::new(ResamplerConfig::initial(&shared.0));
    let reader = ServoReader {
        consumer,
        shared,
        nominal_ratio: 1.0,
        integral_err: 0.0,
        prev_err: 0.0,
        drift_ppm: 0.0,
        history: [[0.0, 0.0]; HISTORY_FRAMES],
        aa_ring: vec![[0.0, 0.0]; SERVO_HISTORY_CAP],
        aa_head: 0,
        active_config: Some(initial_config),
        ready_rx,
        retire_tx,
        phase: 0.0,
        primed: false,
        gain_env: 1.0,
        in_underrun_recovery: false,
        recent_signal_peak: 0.0,
        xfade_tail: [[0.0, 0.0]; 128],
        xfade_pos: 128,
        resampling_mode: ResamplingMode::AudiophileSinc,
    };

    (writer, reader)
}
