//! Lock-free Ring Buffer with Continuous-Phase Hermite Cubic Resampling.
//!
//! Synchronizes capture stream and playback stream across separate hardware clocks.
//! Maintains continuous sub-sample phase across callback boundaries, eliminating sample
//! drops, boundary clicks, and metallic robotic modulation for studio-master audio quality.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

pub use super::resampler::{resample_stereo_hq, AntiAliasSincBank};

/// Precomputed 4-term Blackman-Harris window (-92 dB sidelobes) for 16 taps,
/// pre-multiplied by `(-1)^i` so `sinc_interp_16` needs zero `sin()`/`cos()` calls per sample.
/// Derivation: for `t = (i - 7) - frac`, `sin(pi * t) = (-1)^i * sin(pi * frac)`.
/// Since `sin(pi * frac) / pi` is a positive scalar shared across all 16 taps, it cancels
/// exactly during weight normalization (`sum / sum_w`).
const SIGNED_BH_WINDOW_16: [f32; 16] = [
    0.00006000,  // i=0,  +w
    -0.00462877, // i=1,  -w
    0.03140020,  // i=2,  +w
    -0.11121011, // i=3,  -w
    0.27386510,  // i=4,  +w
    -0.52057500, // i=5,  -w
    0.79383430,  // i=6,  +w
    -0.97565573, // i=7,  -w
    0.97565573,  // i=8,  +w
    -0.79383430, // i=9,  -w
    0.52057500,  // i=10, +w
    -0.27386510, // i=11, -w
    0.11121011,  // i=12, +w
    -0.03140020, // i=13, -w
    0.00462877,  // i=14, +w
    -0.00006000, // i=15, -w
];

/// 16-point Blackman-Harris windowed sinc interpolator.
/// Provides -100 dB alias rejection and true mathematical bandlimited reconstruction
/// with zero trigonometric calls per sample.
#[inline(always)]
pub fn sinc_interp_16(history: &[[f32; 2]; 16], frac: f32) -> [f32; 2] {
    if frac <= 1e-5 {
        return history[7];
    }
    if frac >= 1.0 - 1e-5 {
        return history[8];
    }

    let mut sum_l = 0.0f32;
    let mut sum_r = 0.0f32;
    let mut sum_w = 0.0f32;

    for i in 0..16 {
        let t = (i as f32 - 7.0) - frac;
        let weight = SIGNED_BH_WINDOW_16[i] / t;
        sum_l += history[i][0] * weight;
        sum_r += history[i][1] * weight;
        sum_w += weight;
    }

    let norm = if sum_w.abs() > 1e-6 { 1.0 / sum_w } else { 1.0 };
    [sum_l * norm, sum_r * norm]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResamplingMode {
    #[default]
    AudiophileSinc,
    FastHermite,
}

/// 4-point Hermite cubic polynomial interpolator (Catmull-Rom).
/// Executes in nanoseconds with zero trigonometric calculations.
#[inline(always)]
pub fn hermite_interp_4(
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
    frac: f32,
) -> [f32; 2] {
    let f2 = frac * frac;
    let f3 = f2 * frac;

    let c0 = p1;
    let c1 = [0.5 * (p2[0] - p0[0]), 0.5 * (p2[1] - p0[1])];
    let c2 = [
        p0[0] - 2.5 * p1[0] + 2.0 * p2[0] - 0.5 * p3[0],
        p0[1] - 2.5 * p1[1] + 2.0 * p2[1] - 0.5 * p3[1],
    ];
    let c3 = [
        0.5 * (p3[0] - p0[0]) + 1.5 * (p1[0] - p2[0]),
        0.5 * (p3[1] - p0[1]) + 1.5 * (p1[1] - p2[1]),
    ];

    [
        c3[0] * f3 + c2[0] * f2 + c1[0] * frac + c0[0],
        c3[1] * f3 + c2[1] * f2 + c1[1] * frac + c0[1],
    ]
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

const CUSHION_LADDER: [usize; 7] = [256, 384, 512, 768, 1024, 1536, 2048];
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

impl Drop for ResamplerConfig {
    fn drop(&mut self) {
        // Fallback accounting only when an rtrb ring drops a stranded config during teardown
        // (never invoked on the RT audio thread, which only moves configs into `retire_tx`).
        if let Some(weak) = self.owner.take() {
            if let Some(shared) = weak.upgrade() {
                if self.bank_bytes > 0 {
                    shared.banks_live.fetch_sub(1, Ordering::Relaxed);
                    shared
                        .bank_bytes_live
                        .fetch_sub(self.bank_bytes, Ordering::Relaxed);
                }
                shared.configs_destroyed.fetch_add(1, Ordering::Release);
            }
        }
    }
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

fn build_resampler_config(
    generation: u64,
    ratio: f64,
    mode: ResamplingMode,
    shared: &Arc<ServoShared>,
) -> Result<Box<ResamplerConfig>, String> {
    let valid_ratio = validate_resampler_ratio(ratio)?;
    let aa_bank = if valid_ratio > DOWNSAMPLE_THRESHOLD {
        Some(AntiAliasSincBank::try_new(valid_ratio)?)
    } else {
        None
    };
    let bank_bytes = aa_bank.as_ref().map_or(0, AntiAliasSincBank::table_bytes);
    shared.configs_built.fetch_add(1, Ordering::Relaxed);
    if bank_bytes > 0 {
        shared.banks_live.fetch_add(1, Ordering::Relaxed);
        shared
            .bank_bytes_live
            .fetch_add(bank_bytes, Ordering::Relaxed);
    }
    Ok(Box::new(ResamplerConfig {
        generation,
        nominal_ratio: valid_ratio,
        mode,
        aa_bank,
        bank_bytes,
        owner: Some(Arc::downgrade(shared)),
    }))
}

fn destroy_resampler_config(mut cfg: Box<ResamplerConfig>, shared: &ServoShared) {
    cfg.owner = None;
    let bank_bytes = cfg.bank_bytes;
    drop(cfg);
    if bank_bytes > 0 {
        shared.banks_live.fetch_sub(1, Ordering::Relaxed);
        shared
            .bank_bytes_live
            .fetch_sub(bank_bytes, Ordering::Relaxed);
    }
    shared.configs_destroyed.fetch_add(1, Ordering::Release);
}

fn drain_retired_configs(
    retire_rx: &mut rtrb::Consumer<Box<ResamplerConfig>>,
    shared: &ServoShared,
) {
    while let Ok(old) = retire_rx.pop() {
        destroy_resampler_config(old, shared);
        shared.retire_queued.fetch_sub(1, Ordering::Release);
    }
}

fn record_worker_error(shared: &ServoShared, generation: u64, message: String) {
    if let Ok(mut st) = shared.worker_state.lock() {
        st.last_error = Some(message);
    }
    shared
        .processed_generation
        .fetch_max(generation, Ordering::Release);
    shared.worker_cvar.notify_all();
}

fn resampler_worker_loop(
    weak_shared: std::sync::Weak<ServoShared>,
    mut ready_tx: rtrb::Producer<Box<ResamplerConfig>>,
    mut retire_rx: rtrb::Consumer<Box<ResamplerConfig>>,
) {
    let mut pending_ready: Option<Box<ResamplerConfig>> = None;

    loop {
        let Some(shared) = weak_shared.upgrade() else {
            break;
        };

        #[cfg(test)]
        let retire_gate = shared
            .worker_state
            .lock()
            .ok()
            .and_then(|mut st| st.pause_before_retire.take());
        #[cfg(test)]
        if let Some(gate) = retire_gate {
            gate.wait(shared.retire_queued.load(Ordering::Acquire) as u64);
        }

        drain_retired_configs(&mut retire_rx, &shared);

        // Flush any previously prepared config waiting for space in the bounded ready ring.
        // Hold `worker_state` across checking `shutdown || reader_dropped` and pushing into
        // `ready_tx` so a config is never stranded in an abandoned ready ring after teardown.
        if let Some(cfg) = pending_ready.take() {
            let mut drop_cfg: Option<Box<ResamplerConfig>> = None;
            let mut notify_ready = false;
            {
                let Ok(st) = shared.worker_state.lock() else {
                    destroy_resampler_config(cfg, &shared);
                    break;
                };
                let desired_gen = shared.desired_generation.load(Ordering::Acquire);
                if st.shutdown || st.reader_dropped {
                    drop_cfg = Some(cfg);
                } else if cfg.generation < desired_gen {
                    shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
                    drop_cfg = Some(cfg);
                } else {
                    let cfg_gen = cfg.generation;
                    shared.ready_queued.fetch_add(1, Ordering::AcqRel);
                    match ready_tx.push(cfg) {
                        Ok(()) => {
                            shared
                                .processed_generation
                                .fetch_max(cfg_gen, Ordering::Release);
                            notify_ready = true;
                        }
                        Err(rtrb::PushError::Full(returned)) => {
                            shared.ready_queued.fetch_sub(1, Ordering::Release);
                            pending_ready = Some(returned);
                        }
                    }
                }
            }
            if let Some(stale) = drop_cfg {
                destroy_resampler_config(stale, &shared);
            }
            if notify_ready {
                shared.worker_cvar.notify_all();
            }
        }

        #[cfg(test)]
        let (req, should_exit, build_gate) = {
            let Ok(mut st) = shared.worker_state.lock() else {
                break;
            };
            let gate = if st.latest_request.is_some() {
                st.pause_before_build.take()
            } else {
                None
            };

            if st.shutdown || st.reader_dropped {
                (None, true, gate)
            } else if let Some(req) = st.latest_request.take() {
                (Some(req), false, gate)
            } else {
                let in_flight = shared
                    .configs_built
                    .load(Ordering::Relaxed)
                    .saturating_sub(shared.configs_destroyed.load(Ordering::Relaxed));
                let needs_poll = pending_ready.is_some()
                    || shared.ready_queued.load(Ordering::Acquire) > 0
                    || shared.retire_queued.load(Ordering::Acquire) > 0
                    || in_flight > 1;
                if needs_poll {
                    drop(shared.worker_cvar.wait_timeout(st, WORKER_POLL_INTERVAL));
                } else {
                    drop(shared.worker_cvar.wait(st));
                }
                continue;
            }
        };
        #[cfg(not(test))]
        let (req, should_exit) = {
            let Ok(mut st) = shared.worker_state.lock() else {
                break;
            };
            if st.shutdown || st.reader_dropped {
                (None, true)
            } else if let Some(req) = st.latest_request.take() {
                (Some(req), false)
            } else {
                let in_flight = shared
                    .configs_built
                    .load(Ordering::Relaxed)
                    .saturating_sub(shared.configs_destroyed.load(Ordering::Relaxed));
                let needs_poll = pending_ready.is_some()
                    || shared.ready_queued.load(Ordering::Acquire) > 0
                    || shared.retire_queued.load(Ordering::Acquire) > 0
                    || in_flight > 1;
                if needs_poll {
                    drop(shared.worker_cvar.wait_timeout(st, WORKER_POLL_INTERVAL));
                } else {
                    drop(shared.worker_cvar.wait(st));
                }
                continue;
            }
        };

        if should_exit {
            let st_guard = shared.worker_state.lock();
            drain_retired_configs(&mut retire_rx, &shared);
            if let Some(cfg) = pending_ready.take() {
                destroy_resampler_config(cfg, &shared);
            }
            shared.worker_running.store(false, Ordering::Release);
            drop(st_guard);
            shared.worker_cvar.notify_all();
            break;
        }

        let Some(req) = req else {
            continue;
        };

        #[cfg(test)]
        if let Some(gate) = build_gate {
            gate.wait(req.generation);
        }

        // Coalesce immediately if a newer request already superseded this one while waking/gated.
        let newer_waiting = shared
            .worker_state
            .lock()
            .ok()
            .map(|st| st.latest_request.is_some() || st.shutdown || st.reader_dropped)
            .unwrap_or(true);
        if newer_waiting || req.generation < shared.desired_generation.load(Ordering::Acquire) {
            shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
            continue;
        }

        // If an older un-sent config is still waiting for ready queue space, retire it off-thread.
        if let Some(stale) = pending_ready.take() {
            shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
            destroy_resampler_config(stale, &shared);
        }

        match build_resampler_config(req.generation, req.ratio, req.mode, &shared) {
            Ok(cfg) => {
                let mut drop_cfg: Option<Box<ResamplerConfig>> = None;
                let mut notify_ready = false;
                {
                    let Ok(st) = shared.worker_state.lock() else {
                        destroy_resampler_config(cfg, &shared);
                        break;
                    };
                    if st.shutdown || st.reader_dropped {
                        drop_cfg = Some(cfg);
                    } else if st.latest_request.is_some()
                        || cfg.generation < shared.desired_generation.load(Ordering::Acquire)
                    {
                        shared.coalesced_requests.fetch_add(1, Ordering::Relaxed);
                        drop_cfg = Some(cfg);
                    } else {
                        let built_gen = cfg.generation;
                        shared.ready_queued.fetch_add(1, Ordering::AcqRel);
                        match ready_tx.push(cfg) {
                            Ok(()) => {
                                shared
                                    .processed_generation
                                    .fetch_max(built_gen, Ordering::Release);
                                notify_ready = true;
                            }
                            Err(rtrb::PushError::Full(returned)) => {
                                shared.ready_queued.fetch_sub(1, Ordering::Release);
                                pending_ready = Some(returned);
                            }
                        }
                    }
                }
                if let Some(stale) = drop_cfg {
                    destroy_resampler_config(stale, &shared);
                }
                if notify_ready {
                    shared.worker_cvar.notify_all();
                }
            }
            Err(err) => {
                record_worker_error(&shared, req.generation, err);
            }
        }
    }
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

impl ServoShared {
    fn shutdown_worker(&self) {
        if let Ok(mut st) = self.worker_state.lock() {
            st.shutdown = true;
            st.latest_request = None;
        }
        self.worker_cvar.notify_all();
        let handle = self.worker_handle.lock().ok().and_then(|mut g| g.take());
        if let Some(handle) = handle {
            if handle.thread().id() != thread::current().id() {
                let _ = handle.join();
            }
        }
        self.worker_running.store(false, Ordering::Release);
    }

    fn enqueue_config_request(&self, ratio: Option<f64>, mode: Option<ResamplingMode>) -> u64 {
        let mut st = match self.worker_state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if st.shutdown || st.reader_dropped || !self.worker_running.load(Ordering::Acquire) {
            st.last_error = Some("resampler control worker is shut down".to_string());
            self.worker_cvar.notify_all();
            return self.desired_generation.load(Ordering::Acquire);
        }
        let effective_ratio = match ratio {
            Some(r) => match validate_resampler_ratio(r) {
                Ok(valid) => valid,
                Err(err) => {
                    st.last_error = Some(err);
                    self.worker_cvar.notify_all();
                    return self.desired_generation.load(Ordering::Acquire);
                }
            },
            None => f64::from_bits(self.nominal_ratio_bits.load(Ordering::Acquire))
                .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO),
        };
        let effective_mode = mode.unwrap_or_else(|| {
            decode_resampling_mode(self.resampling_mode.load(Ordering::Acquire))
        });

        let gen = self.desired_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if ratio.is_some() {
            self.nominal_ratio_bits
                .store(effective_ratio.to_bits(), Ordering::Release);
        }
        if mode.is_some() {
            self.resampling_mode
                .store(encode_resampling_mode(effective_mode), Ordering::Release);
        }
        if st
            .latest_request
            .replace(ResamplerRequest {
                generation: gen,
                ratio: effective_ratio,
                mode: effective_mode,
            })
            .is_some()
        {
            self.coalesced_requests.fetch_add(1, Ordering::Relaxed);
        }
        self.worker_cvar.notify_all();
        gen
    }
}

impl Drop for ServoShared {
    fn drop(&mut self) {
        self.shutdown_worker();
    }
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

    fn spawn_resampler_worker(
        &self,
        ready_tx: rtrb::Producer<Box<ResamplerConfig>>,
        retire_rx: rtrb::Consumer<Box<ResamplerConfig>>,
    ) {
        let weak = Arc::downgrade(&self.0);
        match thread::Builder::new()
            .name("orchestria-resampler-ctrl".to_string())
            .spawn(move || resampler_worker_loop(weak, ready_tx, retire_rx))
        {
            Ok(handle) => {
                self.0.worker_running.store(true, Ordering::Release);
                if let Ok(mut g) = self.0.worker_handle.lock() {
                    *g = Some(handle);
                }
            }
            Err(err) => {
                if let Ok(mut st) = self.0.worker_state.lock() {
                    st.last_error = Some(format!("failed to spawn resampler worker: {err}"));
                }
            }
        }
    }

    pub fn capacity_frames(&self) -> usize {
        self.0.capacity_frames
    }

    #[inline]
    pub fn record_rendered_frames(&self, frames: u64) {
        self.0.rendered_frames.fetch_add(frames, Ordering::Relaxed);
    }

    /// Accounts for frames requested from an external transport/capture source that were dropped
    /// before entering the ring (e.g., rejected IPC packet or contended writer).
    #[inline]
    pub fn record_external_drop(&self, requested: u64, dropped: u64) {
        if requested > 0 {
            self.0
                .requested_frames
                .fetch_add(requested, Ordering::Relaxed);
        }
        if dropped > 0 {
            self.0.dropped_frames.fetch_add(dropped, Ordering::Relaxed);
        }
    }

    pub fn frame_accounting(&self) -> FrameAccountingSnapshot {
        FrameAccountingSnapshot {
            requested_frames: self.0.requested_frames.load(Ordering::Relaxed),
            accepted_frames: self.0.accepted_frames.load(Ordering::Relaxed),
            dropped_frames: self.0.dropped_frames.load(Ordering::Relaxed),
            rendered_frames: self.0.rendered_frames.load(Ordering::Relaxed),
            overflow_events: self.0.overflow_events.load(Ordering::Relaxed),
            underrun_events: self.0.total_underrun_events.load(Ordering::Relaxed),
        }
    }

    /// Requested cushion, including any automatic step-up, in input frames.
    pub fn target_frames(&self) -> usize {
        self.0.target_frames.load(Ordering::Relaxed)
    }

    /// Pre-read target after applying the last block's demand and the ring capacity.
    pub fn effective_target_frames(&self) -> usize {
        self.target_frames()
            .max(self.0.minimum_frames.load(Ordering::Relaxed))
            .min(self.capacity_frames())
    }

    pub fn underrun_count(&self) -> u64 {
        self.0.underrun_count.load(Ordering::Relaxed)
    }

    pub fn reset_underrun_counter(&self) {
        self.0.underrun_count.store(0, Ordering::Relaxed);
    }

    pub fn set_target_frames(&self, target: usize) {
        let clamped = target.max(64);
        let prev = self.0.target_frames.swap(clamped, Ordering::Relaxed);
        if clamped < prev {
            self.0.pending_trim.store(true, Ordering::Relaxed);
        }
    }

    /// Sets a user-chosen cushion target, resets the auto-cushion flag, and starts the 2s grace window.
    pub fn set_user_target_frames(&self, target: usize, max_auto: usize, now_ms: u64) {
        let clamped = target.max(64);
        let clamped_max = max_auto.max(clamped);
        let prev = self.0.target_frames.swap(clamped, Ordering::Relaxed);
        self.0.base_target_frames.store(clamped, Ordering::Relaxed);
        self.0
            .auto_cushion_max_frames
            .store(clamped_max, Ordering::Relaxed);
        self.0.auto_cushion_bumped.store(false, Ordering::Relaxed);
        self.0.underrun_count.store(0, Ordering::Relaxed);
        self.0.grace_until_epoch_ms.store(
            now_ms.saturating_add(AUTO_CUSHION_GRACE_MS),
            Ordering::Relaxed,
        );
        if clamped < prev {
            self.0.pending_trim.store(true, Ordering::Relaxed);
        }
    }

    pub fn request_trim(&self) {
        self.0.pending_trim.store(true, Ordering::Relaxed);
    }

    /// Queues a ratio update on the off-thread resampler control worker.
    /// Non-blocking for the audio callback; invalid ratios and post-shutdown requests are rejected
    /// without disturbing the active or pending configuration and surfaced via
    /// `resampler_error()` / `take_resampler_error()`.
    pub fn set_nominal_ratio(&self, ratio: f64) {
        self.0.enqueue_config_request(Some(ratio), None);
    }

    /// Returns the latest validated source/requested nominal ratio (`input_rate / output_rate`).
    pub fn nominal_ratio(&self) -> f64 {
        f64::from_bits(self.0.nominal_ratio_bits.load(Ordering::Acquire))
            .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO)
    }

    /// Returns the nominal ratio of the configuration currently active inside `ServoReader`.
    pub fn applied_nominal_ratio(&self) -> f64 {
        f64::from_bits(self.0.applied_ratio_bits.load(Ordering::Acquire))
            .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO)
    }

    /// Queues a resampling mode update on the off-thread resampler control worker.
    pub fn set_resampling_mode(&self, mode: ResamplingMode) {
        self.0.enqueue_config_request(None, Some(mode));
    }

    pub fn resampling_mode(&self) -> ResamplingMode {
        decode_resampling_mode(self.0.resampling_mode.load(Ordering::Acquire))
    }

    pub fn requested_config_generation(&self) -> u64 {
        self.0.desired_generation.load(Ordering::Acquire)
    }

    pub fn applied_config_generation(&self) -> u64 {
        self.0.applied_generation.load(Ordering::Acquire)
    }

    pub fn resampler_error(&self) -> Option<String> {
        self.0
            .worker_state
            .lock()
            .ok()
            .and_then(|st| st.last_error.clone())
    }

    pub fn take_resampler_error(&self) -> Option<String> {
        self.0
            .worker_state
            .lock()
            .ok()
            .and_then(|mut st| st.last_error.take())
    }

    pub fn resampler_stats(&self) -> ResamplerWorkerStats {
        ResamplerWorkerStats {
            requested_generation: self.0.desired_generation.load(Ordering::Acquire),
            processed_generation: self.0.processed_generation.load(Ordering::Acquire),
            applied_generation: self.0.applied_generation.load(Ordering::Acquire),
            configs_built: self.0.configs_built.load(Ordering::Acquire),
            configs_destroyed: self.0.configs_destroyed.load(Ordering::Acquire),
            coalesced_requests: self.0.coalesced_requests.load(Ordering::Acquire),
            banks_live: self.0.banks_live.load(Ordering::Acquire),
            bank_bytes_live: self.0.bank_bytes_live.load(Ordering::Acquire),
            ready_queued: self.0.ready_queued.load(Ordering::Acquire),
            retire_queued: self.0.retire_queued.load(Ordering::Acquire),
            worker_running: self.0.worker_running.load(Ordering::Acquire),
        }
    }

    /// Blocks (off the audio thread) until the control worker has published or rejected at least
    /// `min_gen`, or until `timeout` elapses / the worker stops.
    pub fn wait_for_config_published(&self, min_gen: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let Ok(mut st) = self.0.worker_state.lock() else {
            return false;
        };
        loop {
            if self.0.processed_generation.load(Ordering::Acquire) >= min_gen {
                return true;
            }
            if st.shutdown || !self.0.worker_running.load(Ordering::Acquire) {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let Ok((guard, timeout_res)) = self.0.worker_cvar.wait_timeout(st, remaining) else {
                return false;
            };
            st = guard;
            if timeout_res.timed_out()
                && self.0.processed_generation.load(Ordering::Acquire) < min_gen
            {
                return false;
            }
        }
    }

    /// Blocks (off the audio thread) until all retired configurations have been destroyed by the
    /// control worker, or until `timeout` elapses.
    pub fn wait_for_retirement_drain(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let reader_dropped = self
                .0
                .worker_state
                .lock()
                .map(|st| st.reader_dropped)
                .unwrap_or(false);
            let retired = self.0.retire_queued.load(Ordering::Acquire);
            let ready = self.0.ready_queued.load(Ordering::Acquire);
            let in_flight = self
                .0
                .configs_built
                .load(Ordering::Acquire)
                .saturating_sub(self.0.configs_destroyed.load(Ordering::Acquire));
            let max_in_flight = if reader_dropped { 0 } else { 1 };
            if retired == 0 && ready == 0 && in_flight <= max_in_flight {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Explicitly stops and joins the background resampler control worker.
    /// Existing active audio configuration continues running lock-free and allocation-free.
    pub fn shutdown_resampler_worker(&self) {
        self.0.shutdown_worker();
    }

    pub fn request_reset(&self) {
        self.0.pending_reset.store(true, Ordering::Release);
    }

    /// Last pre-read fill after priming, effective target and drift in ppm.
    /// The reader's available() reports the current unconsumed frames.
    pub fn pll_telemetry(&self) -> (usize, usize, f32) {
        (
            self.0.buffered_slots.load(Ordering::Relaxed),
            self.effective_target_frames(),
            f32::from_bits(self.0.drift_ppm_bits.load(Ordering::Relaxed)),
        )
    }

    pub fn is_auto_cushion_bumped(&self) -> bool {
        self.0.auto_cushion_bumped.load(Ordering::Relaxed)
    }

    /// Extends the transition/resync grace window until at least `now_ms + duration_ms`.
    pub fn start_grace_window(&self, now_ms: u64, duration_ms: u64) {
        let until = now_ms.saturating_add(duration_ms);
        self.0
            .grace_until_epoch_ms
            .fetch_max(until, Ordering::Relaxed);
    }

    /// Returns true while inside the post-start, preset-switch, or resync settling window.
    pub fn is_in_grace_window(&self, now_ms: u64) -> bool {
        now_ms < self.0.grace_until_epoch_ms.load(Ordering::Relaxed)
    }

    /// Quietly steps the safety cushion up one notch after repeated underruns,
    /// respecting the post-start/mode-switch grace window, 10s cooldown, and mode cap.
    pub fn maybe_step_up_cushion(&self, now_ms: u64, recent_underruns: u64) -> Option<usize> {
        if recent_underruns < AUTO_CUSHION_UNDERRUN_THRESHOLD {
            return None;
        }
        let grace_until = self.0.grace_until_epoch_ms.load(Ordering::Relaxed);
        if now_ms < grace_until {
            return None;
        }
        let last_bump = self.0.last_bump_epoch_ms.load(Ordering::Relaxed);
        if last_bump > 0 && now_ms.saturating_sub(last_bump) < AUTO_CUSHION_COOLDOWN_MS {
            return None;
        }

        let current = self.0.target_frames.load(Ordering::Relaxed);
        let max_auto = self
            .0
            .auto_cushion_max_frames
            .load(Ordering::Relaxed)
            .min(self.capacity_frames());
        let next = CUSHION_LADDER
            .iter()
            .copied()
            .find(|&step| step > current && step <= max_auto)?;

        self.0.target_frames.store(next, Ordering::Relaxed);
        self.0.auto_cushion_bumped.store(true, Ordering::Relaxed);
        self.0.last_bump_epoch_ms.store(now_ms, Ordering::Relaxed);
        self.0.pending_trim.store(true, Ordering::Relaxed);
        Some(next)
    }

    #[cfg(test)]
    pub fn set_grace_until_for_test(&self, epoch_ms: u64) {
        self.0
            .grace_until_epoch_ms
            .store(epoch_ms, Ordering::Relaxed);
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

impl Drop for ServoReader {
    fn drop(&mut self) {
        let mut sent_any = false;
        let mut to_destroy_local: Vec<Box<ResamplerConfig>> = Vec::new();
        // Hold `worker_state` across the `worker_running` check and retire pushes so shutdown
        // cannot exit between checking liveness and enqueueing the final retired configs.
        {
            let mut st = match self.shared.0.worker_state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let can_send_to_worker = !st.shutdown
                && !self.retire_tx.is_abandoned()
                && self.shared.0.worker_running.load(Ordering::Acquire);

            if let Some(cfg) = self.active_config.take() {
                if can_send_to_worker && self.retire_tx.slots() > 0 {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(cfg) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        to_destroy_local.push(unsent);
                    } else {
                        sent_any = true;
                    }
                } else {
                    to_destroy_local.push(cfg);
                }
            }

            // Drain any unconsumed ready configurations on teardown so accounting returns to zero.
            while let Ok(cfg) = self.ready_rx.pop() {
                self.shared.0.ready_queued.fetch_sub(1, Ordering::Relaxed);
                if can_send_to_worker && self.retire_tx.slots() > 0 {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(cfg) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        to_destroy_local.push(unsent);
                    } else {
                        sent_any = true;
                    }
                } else {
                    to_destroy_local.push(cfg);
                }
            }
            st.reader_dropped = true;
        }
        for cfg in to_destroy_local {
            destroy_resampler_config(cfg, &self.shared.0);
        }
        // Always wake the worker after setting `reader_dropped = true` so it drains any
        // remaining retired configs and exits without leaking its `Arc<ServoShared>`.
        let _ = sent_any;
        self.shared.0.worker_cvar.notify_all();
    }
}

impl ServoReader {
    /// Installs a new immutable configuration synchronously (setup/control callers only, never
    /// invoked from `read()`). Retires the previous configuration to the worker when possible.
    fn install_config_sync(&mut self, ratio: f64, mode: ResamplingMode) -> Result<(), String> {
        let valid_ratio = validate_resampler_ratio(ratio)?;
        let prev_ratio = self.nominal_ratio;
        let gen = {
            let mut st = match self.shared.0.worker_state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let gen = self
                .shared
                .0
                .desired_generation
                .fetch_add(1, Ordering::AcqRel)
                + 1;
            st.latest_request = None;
            st.last_error = None;
            self.shared
                .0
                .nominal_ratio_bits
                .store(valid_ratio.to_bits(), Ordering::Release);
            self.shared
                .0
                .resampling_mode
                .store(encode_resampling_mode(mode), Ordering::Release);
            gen
        };

        let new_cfg = build_resampler_config(gen, valid_ratio, mode, &self.shared.0)?;
        self.apply_config_fields(&new_cfg, prev_ratio);
        if let Some(old) = self.active_config.replace(new_cfg) {
            let mut local_destroy = None;
            {
                let st = match self.shared.0.worker_state.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !st.shutdown
                    && !self.retire_tx.is_abandoned()
                    && self.shared.0.worker_running.load(Ordering::Acquire)
                    && self.retire_tx.slots() > 0
                {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(old) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        local_destroy = Some(unsent);
                    }
                } else {
                    local_destroy = Some(old);
                }
            }
            if let Some(unsent) = local_destroy {
                destroy_resampler_config(unsent, &self.shared.0);
            } else {
                self.shared.0.worker_cvar.notify_all();
            }
        }
        self.shared
            .0
            .processed_generation
            .fetch_max(gen, Ordering::Release);
        self.shared.0.worker_cvar.notify_all();
        Ok(())
    }

    #[inline]
    fn apply_config_fields(&mut self, cfg: &ResamplerConfig, prev_ratio: f64) {
        self.nominal_ratio = cfg.nominal_ratio;
        self.resampling_mode = cfg.mode;
        self.shared
            .0
            .applied_ratio_bits
            .store(cfg.nominal_ratio.to_bits(), Ordering::Release);
        self.shared
            .0
            .applied_generation
            .store(cfg.generation, Ordering::Release);
        if (cfg.nominal_ratio - prev_ratio).abs() > FORMAT_CHANGE_TOL {
            self.history = [[0.0, 0.0]; HISTORY_FRAMES];
            self.aa_ring.fill([0.0, 0.0]);
            self.aa_head = 0;
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.drift_ppm = 0.0;
            if self.primed {
                self.primed = false;
                self.in_underrun_recovery = true;
            }
            self.xfade_pos = self.xfade_tail.len();
        }
    }

    /// Adopts at most one immutable configuration prepared by the control worker at a block
    /// boundary. Never allocates, never drops, and never blocks.
    #[inline]
    fn try_adopt_ready_config(&mut self) {
        // Reserve retirement space BEFORE popping so swapping can never drop on the audio thread.
        if self.retire_tx.is_abandoned() || self.retire_tx.slots() == 0 {
            return;
        }
        let Ok(new_cfg) = self.ready_rx.pop() else {
            return;
        };
        self.shared.0.ready_queued.fetch_sub(1, Ordering::Relaxed);

        let active_gen = self.active_config.as_ref().map_or(0, |c| c.generation);
        if new_cfg.generation <= active_gen {
            // Retire superseded config straight back to the worker without touching the heap.
            self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
            if self.retire_tx.push(new_cfg).is_err() {
                self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
            }
            return;
        }

        let prev_ratio = self.nominal_ratio;
        self.apply_config_fields(&new_cfg, prev_ratio);
        if let Some(old) = self.active_config.replace(new_cfg) {
            self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
            if self.retire_tx.push(old).is_err() {
                self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                // Unreachable because we reserved a slot above and own the sole producer.
                debug_assert!(false, "reserved retirement slot disappeared");
            }
        }
    }

    #[inline]
    fn push_history(&mut self, sample: [f32; 2]) {
        for k in 0..15 {
            self.history[k] = self.history[k + 1];
        }
        self.history[15] = sample;
        self.aa_ring[self.aa_head & (SERVO_HISTORY_CAP - 1)] = sample;
        self.aa_head = self.aa_head.wrapping_add(1);
    }

    pub fn control(&self) -> ServoControl {
        self.shared.clone()
    }

    pub fn set_target_frames(&self, target: usize) {
        self.shared.set_target_frames(target);
    }

    pub fn request_trim(&self) {
        self.shared.request_trim();
    }

    /// Synchronously configures `nominal_ratio` (setup/non-callback path).
    /// Invalid ratios are rejected and recorded in `control().resampler_error()`.
    pub fn set_nominal_ratio(&mut self, ratio: f64) {
        let mode = self.resampling_mode;
        if let Err(err) = self.install_config_sync(ratio, mode) {
            if let Ok(mut st) = self.shared.0.worker_state.lock() {
                st.last_error = Some(err);
            }
            self.shared.0.worker_cvar.notify_all();
        }
    }

    /// Synchronously configures `resampling_mode` (setup/non-callback path).
    pub fn set_resampling_mode(&mut self, mode: ResamplingMode) {
        let ratio = self.nominal_ratio;
        if let Err(err) = self.install_config_sync(ratio, mode) {
            if let Ok(mut st) = self.shared.0.worker_state.lock() {
                st.last_error = Some(err);
            }
            self.shared.0.worker_cvar.notify_all();
        }
    }

    pub fn resampling_mode(&self) -> ResamplingMode {
        self.resampling_mode
    }

    pub fn available(&self) -> usize {
        self.consumer.slots()
    }

    pub fn underrun_count(&self) -> u64 {
        self.shared.underrun_count()
    }

    pub fn pll_telemetry(&self) -> (usize, usize, f32) {
        self.shared.pll_telemetry()
    }

    /// Input position relative to the current history, including pending whole frames.
    pub fn input_phase(&self) -> f64 {
        self.phase
    }

    /// Upper bound on input pops before the last output sample. The first sample uses the phase
    /// carried from the previous block. Each subsequent sample adds one step.
    pub fn block_demand(&self, frames: usize) -> usize {
        if frames == 0 {
            return 0;
        }
        let phase = if self.primed { self.phase } else { 0.0 };
        (phase + (frames - 1) as f64 * self.max_step()).ceil() as usize
    }

    fn max_step(&self) -> f64 {
        self.nominal_ratio * (1.0 + f64::from(MAX_CORRECTION))
    }

    /// Use a whole block for the steady target so the fractional phase cannot
    /// move the PLL set point every callback. A rate change can leave a larger
    /// pending phase than the new step, so also cover the actual block demand.
    fn minimum_frames(&self, frames: usize) -> usize {
        let block = (frames as f64 * self.max_step()).ceil() as usize;
        block
            .max(self.block_demand(frames))
            .saturating_add(INPUT_RESERVE)
    }

    /// Input watermark for a cold start or recovery with the current ratio.
    pub fn startup_watermark(&self, frames: usize) -> usize {
        self.watermark(self.shared.target_frames(), self.minimum_frames(frames))
    }

    fn watermark(&self, requested: usize, minimum: usize) -> usize {
        requested
            .max(minimum.saturating_add(HISTORY_FRAMES))
            .min(self.shared.capacity_frames())
    }

    pub fn reset(&mut self) {
        self.primed = false;
        self.phase = 0.0;
        self.history = [[0.0, 0.0]; HISTORY_FRAMES];
        self.aa_ring.fill([0.0, 0.0]);
        self.aa_head = 0;
        self.integral_err = 0.0;
        self.prev_err = 0.0;
        self.drift_ppm = 0.0;
        self.gain_env = 1.0;
        self.in_underrun_recovery = false;
        self.recent_signal_peak = 0.0;
        self.xfade_pos = self.xfade_tail.len();
        self.shared.0.pending_trim.store(false, Ordering::Relaxed);
        self.shared.0.pending_reset.store(false, Ordering::Relaxed);
        self.shared.0.minimum_frames.store(0, Ordering::Relaxed);
        self.shared.0.drift_ppm_bits.store(0, Ordering::Relaxed);
        self.shared
            .0
            .buffered_slots
            .store(self.available(), Ordering::Relaxed);
    }

    #[inline]
    fn track_signal_amp(&mut self, frame: [f32; 2]) {
        let amp = frame[0].abs().max(frame[1].abs());
        self.recent_signal_peak = self.recent_signal_peak.max(amp) * 0.9992;
    }

    /// Trims excess frames down to `desired_remaining`, preserving continuity via a 128-sample
    /// smooth crossfade whenever audible audio is actively playing.
    fn trim_ring_smoothly(&mut self, to_drop: usize) {
        // Leave small differences to the PLL. A live trim needs both
        // the old crossfade tail and fresh interpolation history.
        if to_drop == 0 || (self.primed && to_drop < self.xfade_tail.len() + HISTORY_FRAMES) {
            return;
        }
        if self.primed && self.recent_signal_peak > 1e-4 {
            // Capture 128 frames from the old read cursor to crossfade smoothly into the new cursor.
            self.xfade_tail[..8].copy_from_slice(&self.history[8..16]);
            let mut last = self.history[15];
            for k in 8..128 {
                if let Ok(s) = self.consumer.pop() {
                    last = s;
                }
                self.xfade_tail[k] = last;
            }
            let skip = to_drop.saturating_sub(120 + HISTORY_FRAMES);
            for _ in 0..skip {
                let _ = self.consumer.pop();
            }
            let mut h_last = last;
            for _ in 0..HISTORY_FRAMES {
                if let Ok(s) = self.consumer.pop() {
                    self.track_signal_amp(s);
                    h_last = s;
                }
                self.push_history(h_last);
            }
            self.phase = 0.0;
            self.xfade_pos = 0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
        } else {
            for _ in 0..to_drop {
                let _ = self.consumer.pop();
            }
            self.integral_err = 0.0;
            self.prev_err = 0.0;
        }
    }

    /// Reads requested `frames` into `out`, dynamically applying continuous-phase resampling
    /// and a 128-sample (~2.7ms) clickless raised-cosine ramp during underrun concealment / recovery.
    #[inline]
    pub fn read(&mut self, out: &mut [[f32; 2]]) -> usize {
        const RAMP_STEP: f32 = 1.0 / 128.0;

        let needed = out.len();
        if needed == 0 {
            return 0;
        }

        // 1. Adopt at most one complete, immutable configuration from the control worker at
        //    this block boundary (zero allocation, zero free, zero locking).
        self.try_adopt_ready_config();

        // Check whether the incoming source format has already diverged from the active bank.
        let source_ratio = self.shared.nominal_ratio();
        let format_mismatch = (source_ratio - self.nominal_ratio).abs() > FORMAT_CHANGE_TOL;
        if format_mismatch && self.primed {
            self.primed = false;
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.in_underrun_recovery = true;
            self.xfade_pos = self.xfade_tail.len();
        }

        let reset = self.shared.0.pending_reset.swap(false, Ordering::AcqRel);
        let trim = self.shared.0.pending_trim.swap(false, Ordering::Relaxed);
        let requested = self.shared.target_frames();
        let capacity = self.shared.capacity_frames();
        let minimum = self.minimum_frames(needed);
        self.shared
            .0
            .minimum_frames
            .store(minimum, Ordering::Relaxed);
        let target = requested.max(minimum).min(capacity);
        let watermark = self.watermark(requested, minimum);

        // A reset can keep a healthy stream running. Trim against the same
        // pre-read occupancy used by the PLL, allowing for history on cold starts.
        // While waiting for a matching bank after a format change, preserve unread input.
        let mut avail = self.consumer.slots();
        if !format_mismatch && (reset || trim) {
            let keep = if self.primed { target } else { watermark };
            let threshold = keep.saturating_add((keep / 2).max(64));
            if reset || avail > threshold {
                self.trim_ring_smoothly(avail.saturating_sub(keep));
                avail = self.consumer.slots();
            }
            if reset {
                self.integral_err = 0.0;
                self.prev_err = 0.0;
                self.drift_ppm = 0.0;
                if !self.primed || avail < self.block_demand(needed) {
                    self.primed = false;
                    self.phase = 0.0;
                    self.gain_env = 0.0;
                    self.in_underrun_recovery = true;
                    self.xfade_pos = self.xfade_tail.len();
                }
            }
        } else if reset {
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.drift_ppm = 0.0;
        }

        let starting = !self.primed;
        if starting {
            if format_mismatch || avail < watermark || avail == 0 {
                for frame in out.iter_mut() {
                    if self.in_underrun_recovery && self.gain_env > 0.0 {
                        self.gain_env = (self.gain_env - RAMP_STEP).max(0.0);
                        self.history[15][0] *= 0.992;
                        self.history[15][1] *= 0.992;
                        *frame = [
                            self.history[15][0] * self.gain_env,
                            self.history[15][1] * self.gain_env,
                        ];
                    } else {
                        *frame = [0.0, 0.0];
                    }
                }
                self.shared.0.buffered_slots.store(avail, Ordering::Relaxed);
                self.shared
                    .0
                    .drift_ppm_bits
                    .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
                return 0;
            }

            // A full, undersized ring can start with a padded history. Preserve
            // as much real input as possible for this block, even at capacity.
            let demand = if minimum > capacity {
                ((needed - 1) as f64 * self.nominal_ratio) as usize
            } else {
                self.block_demand(needed)
            };
            let history = avail.saturating_sub(demand).clamp(1, HISTORY_FRAMES);
            let first = self.consumer.pop().unwrap_or_default();
            self.track_signal_amp(first);
            self.aa_ring.fill(first);
            self.history.fill(first);
            self.aa_head = 0;
            for _ in 1..history {
                let sample = self.consumer.pop().unwrap_or(first);
                self.track_signal_amp(sample);
                self.push_history(sample);
            }
            avail -= history;
            self.phase = 0.0;
            self.primed = true;
            self.gain_env = if self.in_underrun_recovery { 0.0 } else { 1.0 };
        }

        // 2. Two-Zone PID Phase-Locked Loop (PLL) Clock Servo:
        //    - Near target (|error| <= 0.10): ultra-gentle audiophile PLL (+/-1000 ppm).
        //    - Far from target (preset switch / jitter recovery): smooth slew (+/-8000 ppm)
        //      so upward switches (e.g. 512 -> 2048f) converge cleanly within seconds.
        let error = (avail as f32 - target as f32) / target.max(1) as f32;
        let derivative = error - self.prev_err;
        self.prev_err = error;
        self.integral_err = (self.integral_err + error * 0.01).clamp(-5.0, 5.0);

        let (kp, max_correction) = if error.abs() > 0.10 {
            (0.015, MAX_CORRECTION)
        } else {
            (0.00035, 0.001)
        };
        let mut control = (kp * error + 0.000035 * self.integral_err + 0.00012 * derivative)
            .clamp(-max_correction, max_correction);
        // The gentle near-target gain alone cannot follow a slow input clock
        // when the cushion is close to one block. Use the reserve to reach
        // full negative correction before the last real input frame is needed.
        let deficit = minimum.min(capacity).saturating_sub(avail);
        if deficit > 0 {
            let pressure = (deficit as f32 / INPUT_RESERVE as f32).min(1.0);
            control = control.min(-MAX_CORRECTION * pressure);
        }
        // With no space for a reserve, a full ring must drain at the nominal
        // rate to make room for the next write. History costs one fewer step
        // on a cold start because the first output uses the primed samples.
        if minimum > capacity && (avail == capacity || starting) {
            control = 0.0;
        }
        let ratio = self.nominal_ratio * (1.0 + f64::from(control));
        self.drift_ppm = (control * 1_000_000.0).clamp(-8000.0, 8000.0);

        // 3. Continuous-phase resampling (Anti-Aliased Polyphase Sinc on downsampling,
        //    16-tap Blackman-Harris Sinc on matched/upsampling, or Fast Hermite) + Clickless Concealer
        let mut hit_underrun = false;
        for out_frame in out.iter_mut() {
            while self.phase >= 1.0 {
                let next_sample = if let Ok(next) = self.consumer.pop() {
                    self.track_signal_amp(next);
                    next
                } else {
                    // Underflow concealment: ramp gain smoothly down instead of hard step to zero.
                    // Only count audible underruns (ignore digital silence when desktop playback pauses).
                    if !hit_underrun {
                        hit_underrun = true;
                        if self.recent_signal_peak > 1e-4 {
                            self.shared.0.underrun_count.fetch_add(1, Ordering::Relaxed);
                            self.shared
                                .0
                                .total_underrun_events
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        self.in_underrun_recovery = true;
                    }
                    self.primed = false;
                    [self.history[15][0] * 0.985, self.history[15][1] * 0.985]
                };
                self.push_history(next_sample);
                self.phase -= 1.0;
            }

            let frac = self.phase as f32;
            let aa_bank = self.active_config.as_ref().and_then(|c| c.aa_bank.as_ref());
            let mut raw = if let Some(bank) = aa_bank {
                // Ratio-dependent anti-aliased decimation (guarantees >= 90 dB alias rejection)
                bank.eval_ring(&self.aa_ring, self.aa_head, self.phase)
            } else {
                match self.resampling_mode {
                    ResamplingMode::AudiophileSinc => sinc_interp_16(&self.history, frac),
                    ResamplingMode::FastHermite => hermite_interp_4(
                        self.history[6],
                        self.history[7],
                        self.history[8],
                        self.history[9],
                        frac,
                    ),
                }
            };

            // Apply smooth 128-sample crossfade after an in-place downward trim/resync.
            if self.xfade_pos < self.xfade_tail.len() {
                let t = (self.xfade_pos as f32 + 0.5) / (self.xfade_tail.len() as f32);
                let w = t * t * (3.0 - 2.0 * t); // C1-continuous smoothstep
                let old = self.xfade_tail[self.xfade_pos];
                raw = [
                    old[0] * (1.0 - w) + raw[0] * w,
                    old[1] * (1.0 - w) + raw[1] * w,
                ];
                self.xfade_pos += 1;
            }

            if !self.primed {
                // Mid-callback underrun tail: clickless fade down to 0
                self.gain_env = (self.gain_env - RAMP_STEP).max(0.0);
                *out_frame = [raw[0] * self.gain_env, raw[1] * self.gain_env];
            } else if self.in_underrun_recovery {
                // Recovering after an underrun: clickless fade up to 1.0
                self.gain_env = (self.gain_env + RAMP_STEP).min(1.0);
                *out_frame = [raw[0] * self.gain_env, raw[1] * self.gain_env];
                if self.gain_env >= 0.9999 {
                    self.gain_env = 1.0;
                    self.in_underrun_recovery = false;
                }
            } else {
                *out_frame = raw;
            }

            self.phase += ratio;
        }

        if hit_underrun {
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.xfade_pos = self.xfade_tail.len();
        }
        self.shared.0.buffered_slots.store(avail, Ordering::Relaxed);
        self.shared
            .0
            .drift_ppm_bits
            .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
        needed
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sinc_interp_16_dc_unity_gain() {
        // DC test: constant signal input should yield exactly identical output at all fractions
        let history = [[0.75f32, 0.75f32]; 16];
        for step in 0..10 {
            let frac = step as f32 / 10.0;
            let out = sinc_interp_16(&history, frac);
            assert!(
                (out[0] - 0.75).abs() < 1e-3,
                "DC gain deviation at frac {}: {}",
                frac,
                out[0]
            );
            assert!(
                (out[1] - 0.75).abs() < 1e-3,
                "DC gain deviation at frac {}: {}",
                frac,
                out[1]
            );
        }
    }

    #[test]
    fn a1_capacity_limits_are_reachable() {
        for capacity in [1, 8, 64, 128, 140, 256] {
            let (mut writer, mut reader) = create_servo_ring_buffer(capacity, usize::MAX);
            let control = reader.control();
            let mut out = [[0.0; 2]; 128];
            assert_eq!(reader.startup_watermark(out.len()), capacity);
            assert_eq!(control.effective_target_frames(), capacity);
            assert_eq!(writer.write(&vec![[0.25; 2]; capacity]), capacity);
            assert_eq!(reader.read(&mut out), out.len());
            if capacity < out.len() {
                // The full ring cannot supply this block. Conceal the missing
                // tail and allow the next full ring to start another block.
                assert_eq!(control.underrun_count(), 1);
                assert_eq!(reader.available(), 0);
                assert_eq!(writer.write(&vec![[0.25; 2]; capacity]), capacity);
                assert_eq!(reader.read(&mut out), out.len());
                continue;
            }
            for _ in 0..1000 {
                assert_eq!(writer.write(&[[0.25; 2]; 128]), 128);
                assert_eq!(reader.read(&mut out), 128);
                assert!(out.iter().all(|frame| (frame[0] - 0.25).abs() < 0.001));
            }
            assert_eq!(control.underrun_count(), 0);
            assert_eq!(control.frame_accounting().dropped_frames, 0);
        }
    }

    #[test]
    fn a1_trim_reset_and_automatic_target_changes_preserve_input() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 2048);
        let control = reader.control();
        let mut out = [[0.0; 2]; 512];
        let input = [[0.25; 2]; 512];
        assert_eq!(writer.write(&[[0.25; 2]; 4096]), 4096);
        control.set_user_target_frames(256, 2048, 0);
        assert_eq!(reader.read(&mut out), 512);
        assert_eq!(control.target_frames(), 256);
        assert_eq!(control.effective_target_frames(), 533);
        assert_eq!(control.maybe_step_up_cushion(3_000, 3), Some(384));
        assert_eq!(control.effective_target_frames(), 533);
        for call in 1..=3000 {
            match call {
                1 => control.request_reset(),
                2 => assert_eq!(control.maybe_step_up_cushion(14_000, 3), Some(512)),
                3 => assert_eq!(control.maybe_step_up_cushion(25_000, 3), Some(768)),
                1500 => control.set_target_frames(256),
                1501 => control.request_reset(),
                _ => {}
            }
            assert_eq!(writer.write(&input), 512);
            assert_eq!(reader.read(&mut out), 512);
            assert_eq!(control.underrun_count(), 0);
            assert_eq!(
                control.effective_target_frames(),
                control.target_frames().max(533)
            );
            assert!(out.iter().all(|frame| (frame[0] - 0.25).abs() < 0.001));
        }
        assert_eq!(control.frame_accounting().dropped_frames, 0);
        assert!(reader.available() < 64);
    }

    #[test]
    fn test_servo_ring_buffer_write_read() {
        let (mut writer, mut reader) = create_servo_ring_buffer(4096, 256);
        let in_data = vec![[0.5f32, 0.5f32]; 512];
        let written = writer.write(&in_data);
        assert_eq!(written, 512);

        let mut out = vec![[0.0f32, 0.0f32]; 256];
        let read_n = reader.read(&mut out);
        assert_eq!(read_n, 256);
        assert!(!out[0][0].is_nan());
        assert!((out[0][0] - 0.5).abs() < 1e-2);
    }

    #[test]
    fn test_servo_drift_stability() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 512);

        // Pre-fill buffer to target
        let seed = vec![[0.1f32, 0.1f32]; 512];
        writer.write(&seed);

        // Simulate clock drift: input produces 515 frames while output consumes 512
        let in_block = vec![[0.3f32, 0.3f32]; 515];
        let mut out_block = vec![[0.0f32, 0.0f32]; 512];

        for _ in 0..100 {
            writer.write(&in_block);
            let n = reader.read(&mut out_block);
            assert_eq!(n, 512);
        }

        // Buffer should remain bounded near target cushion
        let remaining = reader.available();
        assert!(remaining > 50 && remaining < 2000);
    }

    #[test]
    fn test_servo_prebuffering_and_underrun_fade() {
        let (mut writer, mut reader) = create_servo_ring_buffer(4096, 256);
        let mut out = vec![[1.0f32, 1.0f32]; 256];

        // Before buffer is primed with target_frames, reading outputs silence
        writer.write(&vec![[0.8f32, 0.8f32]; 100]);
        let n = reader.read(&mut out);
        assert_eq!(n, 0);
        assert_eq!(out[0], [0.0, 0.0]);

        // Once buffer reaches target, it becomes primed
        writer.write(&vec![[0.8f32, 0.8f32]; 200]);
        let n = reader.read(&mut out);
        assert_eq!(n, 256);
        assert!((out[0][0] - 0.8).abs() < 1e-2);
    }

    #[test]
    fn test_servo_continuous_spectral_purity() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 512);
        let block_size = 256;
        let mut total_written = 0usize;

        // Pre-fill target cushion
        for _ in 0..512 {
            let t = total_written as f32 / 48000.0;
            let s = (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
            writer.write(&[[s, s]]);
            total_written += 1;
        }

        let mut prev_out_sample = 0.0f32;
        let mut max_boundary_jump = 0.0f32;

        for block_idx in 0..300 {
            let mut in_block = Vec::with_capacity(block_size);
            for _ in 0..block_size {
                let t = total_written as f32 / 48000.0;
                let s = (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
                in_block.push([s, s]);
                total_written += 1;
            }
            writer.write(&in_block);

            let mut out_block = vec![[0.0f32, 0.0f32]; block_size];
            let read_n = reader.read(&mut out_block);
            assert_eq!(read_n, block_size);

            if block_idx > 0 {
                let jump = (out_block[0][0] - prev_out_sample).abs();
                if jump > max_boundary_jump {
                    max_boundary_jump = jump;
                }
                assert!(
                    jump <= 0.15,
                    "Discontinuity glitch at block {}: {:.4}",
                    block_idx,
                    jump
                );
            }
            prev_out_sample = out_block[block_size - 1][0];
        }

        assert!(
            max_boundary_jump <= 0.14,
            "Max boundary jump was {:.4}",
            max_boundary_jump
        );
    }

    #[test]
    fn test_hermite_interp_4_accuracy_and_fast_mode() {
        // DC Test: constant signal input should yield identical output across all fractions
        let p = [0.85f32, 0.85f32];
        for step in 0..10 {
            let frac = step as f32 / 10.0;
            let out = hermite_interp_4(p, p, p, p, frac);
            assert!((out[0] - 0.85).abs() < 1e-5);
            assert!((out[1] - 0.85).abs() < 1e-5);
        }

        // Linear Ramp Test: interpolation between 1.0 and 2.0 at frac 0.5 should yield 1.5
        let p0 = [0.0f32, 0.0f32];
        let p1 = [1.0f32, 1.0f32];
        let p2 = [2.0f32, 2.0f32];
        let p3 = [3.0f32, 3.0f32];
        let mid = hermite_interp_4(p0, p1, p2, p3, 0.5);
        assert!((mid[0] - 1.5).abs() < 1e-5);
        assert!((mid[1] - 1.5).abs() < 1e-5);

        // Reader FastHermite Mode Switch Test
        let (_, mut reader) = create_servo_ring_buffer(4096, 512);
        assert_eq!(reader.resampling_mode(), ResamplingMode::AudiophileSinc);
        reader.set_resampling_mode(ResamplingMode::FastHermite);
        assert_eq!(reader.resampling_mode(), ResamplingMode::FastHermite);
    }

    #[test]
    fn test_servo_underrun_and_reprime_no_step_clipping() {
        let (mut writer, mut reader) = create_servo_ring_buffer(4096, 256);

        // Prime cleanly with a smooth continuous 440Hz sine
        let mut init_wave = Vec::with_capacity(300);
        for i in 0..300 {
            let s = 0.7 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
            init_wave.push([s, s]);
        }
        writer.write(&init_wave);

        assert_eq!(reader.read(&mut [[0.0; 2]; 128]), 128);

        // Drain more frames than available to deliberately induce an underrun mid-callback
        let mut out = vec![[0.0f32; 2]; 384];
        reader.read(&mut out);
        assert!(reader.underrun_count() >= 1);

        // Sample-to-sample steps during the underrun concealment fade must stay smooth (zero hard pop)
        for pair in out.windows(2) {
            let step = (pair[1][0] - pair[0][0]).abs();
            assert!(
                step < 0.12,
                "Hard step discontinuity detected during underrun fade: {:.4}",
                step
            );
        }
    }

    #[test]
    fn test_servo_downgrade_trim_shrinks_backlog_immediately() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 2048);
        writer.write(&vec![[0.25f32, 0.25f32]; 2500]);

        let mut out = vec![[0.0f32; 2]; 128];
        reader.read(&mut out);
        assert!(reader.available() > 2000);

        // Switch target down from 2048 -> 256: next read must trim excess immediately
        reader.set_target_frames(256);
        reader.read(&mut out);
        assert!(
            reader.available() < 512,
            "Backlog should trim quickly on downgrade, remaining={}",
            reader.available()
        );
    }

    #[test]
    fn test_sinc_interp_16_matches_exact_trig_reference() {
        let mut history = [[0.0f32; 2]; 16];
        for i in 0..16 {
            let t = i as f32 * 0.37;
            history[i] = [t.sin() * 0.8, (t * 1.3 + 0.5).cos() * 0.6];
        }

        let reference_sinc = |hist: &[[f32; 2]; 16], frac: f32| -> [f32; 2] {
            let mut sum_l = 0.0f32;
            let mut sum_r = 0.0f32;
            let mut sum_w = 0.0f32;
            for i in 0..16 {
                let t = (i as f32 - 7.0) - frac;
                let sinc = if t.abs() < 1e-5 {
                    1.0
                } else {
                    let pi_t = std::f32::consts::PI * t;
                    pi_t.sin() / pi_t
                };
                let tau = (i as f32) / 15.0;
                let two_pi_tau = 2.0 * std::f32::consts::PI * tau;
                let w = 0.35875 - 0.48829 * two_pi_tau.cos() + 0.14128 * (2.0 * two_pi_tau).cos()
                    - 0.01168 * (3.0 * two_pi_tau).cos();
                let weight = sinc * w;
                sum_l += hist[i][0] * weight;
                sum_r += hist[i][1] * weight;
                sum_w += weight;
            }
            let norm = if sum_w.abs() > 1e-6 { 1.0 / sum_w } else { 1.0 };
            [sum_l * norm, sum_r * norm]
        };

        for step in 0..=100 {
            let frac = step as f32 / 100.0;
            let fast = sinc_interp_16(&history, frac);
            let exact = reference_sinc(&history, frac);
            assert!(
                (fast[0] - exact[0]).abs() < 1e-4 && (fast[1] - exact[1]).abs() < 1e-4,
                "Mismatch at frac={}: fast={:?} exact={:?}",
                frac,
                fast,
                exact
            );
        }
    }

    #[test]
    fn test_servo_control_atomic_ratio_trim_and_reset() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 512);
        let ctrl = reader.control();

        writer.write(&vec![[0.5f32, 0.5f32]; 1800]);
        ctrl.set_nominal_ratio(44100.0 / 48000.0);
        ctrl.set_resampling_mode(ResamplingMode::FastHermite);
        ctrl.set_target_frames(256);
        let target_gen = ctrl.requested_config_generation();
        assert!(ctrl.wait_for_config_published(target_gen, Duration::from_secs(2)));

        let mut out = vec![[0.0f32; 2]; 128];
        let mut n = 0;
        for _ in 0..4 {
            n = reader.read(&mut out);
            if ctrl.applied_config_generation() == target_gen {
                break;
            }
        }
        assert_eq!(ctrl.applied_config_generation(), target_gen);
        assert_eq!(n, 128);
        assert_eq!(reader.resampling_mode(), ResamplingMode::FastHermite);
        assert!((reader.nominal_ratio - 44100.0 / 48000.0).abs() < 1e-6);

        let (slots, target, _) = ctrl.pll_telemetry();
        assert_eq!(target, 256);
        assert!(
            slots < 512,
            "Expected backlog trimmed near 256, got {}",
            slots
        );

        writer.write(&vec![[0.25f32, 0.25f32]; 1200]);
        ctrl.request_reset();
        let n2 = reader.read(&mut out);
        assert_eq!(n2, 128);
        let (slots_after, _, _) = ctrl.pll_telemetry();
        assert!(
            slots_after <= 256,
            "Expected reset to drain down to <= 256, got {}",
            slots_after
        );
    }

    #[test]
    fn test_servo_auto_cushion_grace_cooldown_and_caps() {
        let (_, reader) = create_servo_ring_buffer(8192, 256);
        let ctrl = reader.control();

        // Gaming Mode cap: 512, with 2s grace window from t = 10_000.
        ctrl.set_user_target_frames(256, 512, 10_000);
        assert!(!ctrl.is_auto_cushion_bumped());
        // Inside 2s grace window -> blocked
        assert_eq!(ctrl.maybe_step_up_cushion(11_500, 5), None);
        // Past grace window but < 3 underruns -> blocked
        assert_eq!(ctrl.maybe_step_up_cushion(12_500, 2), None);
        // Past grace window and >= 3 underruns -> steps 256 -> 384
        assert_eq!(ctrl.maybe_step_up_cushion(12_500, 3), Some(384));
        assert!(ctrl.is_auto_cushion_bumped());
        // Inside 10s cooldown -> blocked
        assert_eq!(ctrl.maybe_step_up_cushion(20_000, 5), None);
        // After 10s cooldown -> steps 384 -> 512
        assert_eq!(ctrl.maybe_step_up_cushion(22_600, 4), Some(512));
        // At Gaming Mode cap -> blocked
        assert_eq!(ctrl.maybe_step_up_cushion(40_000, 10), None);

        // Switching to normal mode resets auto-cushion flag and unlocks cap up to 2048.
        ctrl.set_user_target_frames(1024, 2048, 50_000);
        assert!(!ctrl.is_auto_cushion_bumped());
        assert_eq!(ctrl.maybe_step_up_cushion(52_100, 3), Some(1536));
        assert_eq!(ctrl.maybe_step_up_cushion(62_200, 3), Some(2048));
        assert_eq!(ctrl.maybe_step_up_cushion(80_000, 9), None);
    }

    #[test]
    fn test_servo_silence_starvation_does_not_count_underrun() {
        let (mut writer, mut reader) = create_servo_ring_buffer(4096, 256);
        writer.write(&vec![[0.0f32, 0.0f32]; 300]);

        let mut out = vec![[0.0f32; 2]; 512];
        assert_eq!(reader.read(&mut out[..128]), 128);
        reader.read(&mut out);
        assert_eq!(
            reader.underrun_count(),
            0,
            "Draining pure digital silence must not count as an audible hiccup"
        );

        // Now feed an audible 440 Hz sine and intentionally starve -> must count as an underrun.
        let sine: Vec<[f32; 2]> = (0..300)
            .map(|i| {
                let s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
                [s, s]
            })
            .collect();
        writer.write(&sine);
        assert_eq!(reader.read(&mut out[..128]), 128);
        reader.read(&mut out);
        assert!(
            reader.underrun_count() >= 1,
            "Draining audible audio must increment underrun_count"
        );
    }

    #[test]
    fn test_servo_upward_preset_switch_converges_smoothly_without_underrun() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();

        let mut idx = 0usize;
        let mut next_block = |len: usize| -> Vec<[f32; 2]> {
            let mut v = Vec::with_capacity(len);
            for _ in 0..len {
                let s = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * (idx as f32 / 48000.0)).sin();
                v.push([s, s]);
                idx += 1;
            }
            v
        };

        // Prime at 512 frames (Fast)
        writer.write(&next_block(512));
        let mut out = vec![[0.0f32; 2]; 256];
        reader.read(&mut out);

        // Switch UP in-place to 2048 frames (Extra Smooth)
        ctrl.set_user_target_frames(2048, 2048, 10_000);

        // Stream 1200 blocks (~6.4 seconds at 256f/48kHz) at 1:1 nominal rate
        for _ in 0..1200 {
            writer.write(&next_block(256));
            let n = reader.read(&mut out);
            assert_eq!(n, 256);
        }

        assert_eq!(
            reader.underrun_count(),
            0,
            "Upward preset switch must produce zero underruns"
        );
        assert!(
            reader.available() >= 1550,
            "Two-zone PLL should converge smoothly toward 2048f (post-read >= 1550 / pre-read >= 1806), got {}",
            reader.available()
        );
    }

    #[test]
    fn test_servo_downward_preset_switch_crossfades_clicklessly() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 2048);
        let ctrl = reader.control();

        let sine: Vec<[f32; 2]> = (0..3000)
            .map(|i| {
                let s = 0.5 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
                [s, s]
            })
            .collect();
        writer.write(&sine);

        let mut out = vec![[0.0f32; 2]; 256];
        reader.read(&mut out);
        assert!(reader.available() > 2000);

        // Switch DOWN in-place from 2048 -> 256
        ctrl.set_user_target_frames(256, 2048, 10_000);
        let n = reader.read(&mut out);
        assert_eq!(n, 256);
        assert_eq!(reader.underrun_count(), 0);
        assert!(
            reader.available() < 512,
            "Downward trim must reduce backlog immediately, got {}",
            reader.available()
        );
        // Crossfade must keep transitions smooth without hard step pops or muting to 0.
        let peak = out.iter().fold(0.0f32, |acc, f| acc.max(f[0].abs()));
        assert!(
            peak > 0.2,
            "Crossfade should preserve audible continuity, peak={}",
            peak
        );
        for pair in out.windows(2) {
            let step = (pair[1][0] - pair[0][0]).abs();
            assert!(
                step < 0.20,
                "Click detected during downward preset crossfade: {:.4}",
                step
            );
        }
    }

    #[test]
    fn test_servo_resync_keeps_healthy_buffer_continuous() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8192, 1024);
        let ctrl = reader.control();

        let sine: Vec<[f32; 2]> = (0..1200)
            .map(|i| {
                let s = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * (i as f32 / 48000.0)).sin();
                [s, s]
            })
            .collect();
        writer.write(&sine);

        let mut out = vec![[0.0f32; 2]; 256];
        assert_eq!(reader.read(&mut out), 256);

        // Healthy buffer (~928f >= 512f): request_reset must keep streaming continuously without silence stall.
        ctrl.request_reset();
        let n = reader.read(&mut out);
        assert_eq!(
            n, 256,
            "Re-Sync on a healthy buffer must not inject a silence stall"
        );
        assert_eq!(reader.underrun_count(), 0);
        let peak = out.iter().fold(0.0f32, |acc, f| acc.max(f[0].abs()));
        assert!(
            peak > 0.2,
            "Expected continuous audio across Re-Sync, got peak={}",
            peak
        );
    }

    /// Measures the exact DFT magnitude (in dB relative to a full-scale 1.0-amplitude sine)
    /// of `freq_hz` in the interior of `samples` using a Hann window.
    fn measure_tone_dbfs(samples: &[[f32; 2]], sample_rate: f64, freq_hz: f64) -> f64 {
        let n = samples.len();
        assert!(n >= 256);
        let mut re = 0.0f64;
        let mut im = 0.0f64;
        let mut win_sum = 0.0f64;
        let omega = 2.0 * std::f64::consts::PI * freq_hz / sample_rate;
        for (i, frame) in samples.iter().enumerate() {
            let w = 0.5 * (1.0 - (2.0 * std::f64::consts::PI * (i as f64) / (n as f64)).cos());
            let x = (frame[0] as f64) * w;
            let theta = omega * (i as f64);
            re += x * theta.cos();
            im -= x * theta.sin();
            win_sum += w;
        }
        // For a cosine/sine of amplitude A, |sum x*w*e^{-j*w*n}| = (A / 2) * win_sum
        let amp = (2.0 * (re * re + im * im).sqrt()) / win_sum.max(1e-12);
        20.0 * amp.max(1e-12).log10()
    }

    fn run_servo_downsample(src: &[[f32; 2]], src_rate: f64, dst_rate: f64) -> Vec<[f32; 2]> {
        let ratio = src_rate / dst_rate;
        let (mut writer, mut reader) = create_servo_ring_buffer(src.len() + 8192, 1024);
        reader.set_nominal_ratio(ratio);
        reader.set_resampling_mode(ResamplingMode::AudiophileSinc);

        // Stream in steady matched-rate chunks so PLL error stays tiny (~0 ppm)
        let out_block = 256usize;
        let mut out_all = Vec::new();
        let mut in_pos = 0usize;

        // Pre-fill so occupancy after the first write primes cleanly right at target (1024 + 16 prime samples)
        let first_block_in = ((out_block as f64) * ratio).floor() as usize;
        let prefill = (1024usize + 16)
            .saturating_sub(first_block_in)
            .min(src.len());
        writer.write(&src[..prefill]);
        in_pos += prefill;

        let mut in_frac = 0.0f64;
        let mut out_buf = vec![[0.0f32; 2]; out_block];
        while in_pos < src.len() {
            let want_in = (out_block as f64) * ratio + in_frac;
            let take_in = (want_in.floor() as usize).min(src.len() - in_pos);
            in_frac = want_in - (take_in as f64);
            if take_in > 0 {
                writer.write(&src[in_pos..in_pos + take_in]);
                in_pos += take_in;
            }
            let n = reader.read(&mut out_buf);
            if n > 0 {
                out_all.extend_from_slice(&out_buf[..n]);
            }
        }
        out_all
    }

    #[test]
    fn test_downsampling_96_to_48_rejects_30khz_alias_over_90db() {
        let src_rate = 96_000.0f64;
        let dst_rate = 48_000.0f64;
        let n_in = 32_768usize;
        let alias_input_amp = 0.8f64;
        let control_amp = 0.4f64;
        let alias_input_db = 20.0 * alias_input_amp.log10();
        let control_input_db = 20.0 * control_amp.log10();

        let src: Vec<[f32; 2]> = (0..n_in)
            .map(|i| {
                let t = i as f64 / src_rate;
                let s = (alias_input_amp * (2.0 * std::f64::consts::PI * 30_000.0 * t).sin()
                    + control_amp * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin())
                    as f32;
                [s, s]
            })
            .collect();

        // 1. Offline high-quality resampler (player.rs path)
        let offline = resample_stereo_hq(&src, 96_000, 48_000);
        let offline_mid = &offline[512..offline.len() - 512];
        let alias_18k_db = measure_tone_dbfs(offline_mid, dst_rate, 18_000.0);
        let ctrl_1k_db = measure_tone_dbfs(offline_mid, dst_rate, 1_000.0);
        let rejection_db = alias_input_db - alias_18k_db;
        assert!(
            rejection_db >= 90.0,
            "96->48 offline 30kHz->18kHz alias rejection must be >= 90 dB, got {:.2} dB (alias={:.2} dBFS)",
            rejection_db,
            alias_18k_db
        );
        assert!(
            (ctrl_1k_db - control_input_db).abs() < 0.1,
            "96->48 offline 1kHz control must stay flat within 0.1 dB, got {:.3} vs {:.3}",
            ctrl_1k_db,
            control_input_db
        );

        // 2. Real-time ServoReader downsampling path (servo.rs path)
        let live = run_servo_downsample(&src, src_rate, dst_rate);
        let live_mid = &live[1024..live.len() - 1024];
        let live_alias_db = measure_tone_dbfs(live_mid, dst_rate, 18_000.0);
        let live_ctrl_db = measure_tone_dbfs(live_mid, dst_rate, 1_000.0);
        let live_rejection_db = alias_input_db - live_alias_db;
        assert!(
            live_rejection_db >= 90.0,
            "96->48 ServoReader 30kHz->18kHz alias rejection must be >= 90 dB, got {:.2} dB (alias={:.2} dBFS)",
            live_rejection_db,
            live_alias_db
        );
        assert!(
            (live_ctrl_db - control_input_db).abs() < 0.15,
            "96->48 ServoReader 1kHz control must stay flat, got {:.3} vs {:.3}",
            live_ctrl_db,
            control_input_db
        );
    }

    #[test]
    fn test_downsampling_48_to_44_1_rejects_23khz_alias_and_preserves_1khz() {
        let src_rate = 48_000.0f64;
        let dst_rate = 44_100.0f64;
        let n_in = 32_768usize;
        let alias_input_amp = 0.8f64;
        let control_amp = 0.4f64;
        let alias_input_db = 20.0 * alias_input_amp.log10();
        let control_input_db = 20.0 * control_amp.log10();

        let src: Vec<[f32; 2]> = (0..n_in)
            .map(|i| {
                let t = i as f64 / src_rate;
                let s = (alias_input_amp * (2.0 * std::f64::consts::PI * 23_000.0 * t).sin()
                    + control_amp * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin())
                    as f32;
                [s, s]
            })
            .collect();

        // 23 kHz aliased across 44.1 kHz lands at 44.1 - 23.0 = 21.1 kHz
        let offline = resample_stereo_hq(&src, 48_000, 44_100);
        let offline_mid = &offline[512..offline.len() - 512];
        let alias_21_1k_db = measure_tone_dbfs(offline_mid, dst_rate, 21_100.0);
        let ctrl_1k_db = measure_tone_dbfs(offline_mid, dst_rate, 1_000.0);
        let rejection_db = alias_input_db - alias_21_1k_db;
        assert!(
            rejection_db >= 90.0,
            "48->44.1 offline 23kHz->21.1kHz alias rejection must be >= 90 dB, got {:.2} dB (alias={:.2} dBFS)",
            rejection_db,
            alias_21_1k_db
        );
        assert!(
            (ctrl_1k_db - control_input_db).abs() < 0.1,
            "48->44.1 offline 1kHz control must stay flat within 0.1 dB, got {:.3} vs {:.3}",
            ctrl_1k_db,
            control_input_db
        );

        // Real-time ServoReader path
        let live = run_servo_downsample(&src, src_rate, dst_rate);
        let live_mid = &live[1024..live.len() - 1024];
        let live_alias_db = measure_tone_dbfs(live_mid, dst_rate, 21_100.0);
        let live_ctrl_db = measure_tone_dbfs(live_mid, dst_rate, 1_000.0);
        let live_rejection_db = alias_input_db - live_alias_db;
        assert!(
            live_rejection_db >= 90.0,
            "48->44.1 ServoReader 23kHz->21.1kHz alias rejection must be >= 90 dB, got {:.2} dB (alias={:.2} dBFS)",
            live_rejection_db,
            live_alias_db
        );
        assert!(
            (live_ctrl_db - control_input_db).abs() < 0.15,
            "48->44.1 ServoReader 1kHz control must stay flat, got {:.3} vs {:.3}",
            live_ctrl_db,
            control_input_db
        );
    }

    #[test]
    fn a2_coalesces_superseded_requests_while_worker_is_gated() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();
        let (entered, ready) = std::sync::mpsc::sync_channel(1);
        let (release, resume) = std::sync::mpsc::channel();
        ctrl.0.worker_state.lock().unwrap().pause_before_build =
            Some(ResamplerWorkerGate { entered, resume });

        ctrl.set_nominal_ratio(2.0);
        let gated_gen = ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(gated_gen, 1);

        // Rapid reversals while worker is blocked on generation 1.
        for i in 0..20 {
            ctrl.set_nominal_ratio(if i % 2 == 0 { 1.5 } else { 2.5 });
        }
        ctrl.set_nominal_ratio(48_000.0 / 44_100.0);
        let final_gen = ctrl.requested_config_generation();
        assert!(final_gen > 20);

        release.send(()).unwrap();
        assert!(ctrl.wait_for_config_published(final_gen, Duration::from_secs(2)));
        assert_eq!(writer.write(&[[0.25; 2]; 2048]), 2048);
        let mut out = [[0.0; 2]; 128];
        for _ in 0..4 {
            reader.read(&mut out);
            if ctrl.applied_config_generation() == final_gen {
                break;
            }
        }
        let stats = ctrl.resampler_stats();
        assert_eq!(stats.applied_generation, final_gen);
        assert!(
            stats.coalesced_requests >= 20,
            "expected rapid burst to coalesce, got {:?}",
            stats
        );
        assert!(
            (ctrl.applied_nominal_ratio() - 48_000.0 / 44_100.0).abs() < 1e-6,
            "newest valid ratio must win"
        );
    }

    #[test]
    fn a2_stall_retains_same_format_and_fades_on_format_change() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();
        assert_eq!(writer.write(&[[0.5; 2]; 2048]), 2048);
        let mut out = [[0.0; 2]; 256];
        assert_eq!(reader.read(&mut out), 256);
        assert!(out.iter().all(|f| (f[0] - 0.5).abs() < 0.01));

        // 1. Stall preparation during a mode-only change (format unchanged): retain valid pair.
        let (entered1, ready1) = std::sync::mpsc::sync_channel(1);
        let (release1, resume1) = std::sync::mpsc::channel();
        ctrl.0.worker_state.lock().unwrap().pause_before_build = Some(ResamplerWorkerGate {
            entered: entered1,
            resume: resume1,
        });
        ctrl.set_resampling_mode(ResamplingMode::FastHermite);
        let mode_gen = ready1.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(reader.read(&mut out), 256);
        assert!(out.iter().all(|f| (f[0] - 0.5).abs() < 0.01));
        assert_eq!(ctrl.applied_config_generation(), 0);
        release1.send(()).unwrap();
        assert!(ctrl.wait_for_config_published(mode_gen, Duration::from_secs(2)));
        assert_eq!(reader.read(&mut out), 256);
        assert_eq!(ctrl.applied_config_generation(), mode_gen);
        assert_eq!(reader.resampling_mode(), ResamplingMode::FastHermite);

        // 2. Stall preparation after format change (1x -> 2x): fade to silence, then re-prime.
        let (entered2, ready2) = std::sync::mpsc::sync_channel(1);
        let (release2, resume2) = std::sync::mpsc::channel();
        ctrl.0.worker_state.lock().unwrap().pause_before_build = Some(ResamplerWorkerGate {
            entered: entered2,
            resume: resume2,
        });
        ctrl.set_nominal_ratio(2.0);
        let rate_gen = ready2.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(reader.read(&mut out), 0);
        assert_eq!(ctrl.underrun_count(), 0);
        assert!(
            out[0][0] > out[127][0] && out[128..].iter().all(|f| f[0] == 0.0),
            "expected clickless fade to silence while awaiting matching bank"
        );
        release2.send(()).unwrap();
        assert!(ctrl.wait_for_config_published(rate_gen, Duration::from_secs(2)));
        assert_eq!(writer.write(&[[0.5; 2]; 2048]), 2048);
        assert_eq!(reader.read(&mut out), 256);
        assert_eq!(ctrl.applied_config_generation(), rate_gen);
        assert!(
            out[255][0] > 0.4,
            "expected clean re-prime with matching 2x bank, got {}",
            out[255][0]
        );
        assert_eq!(ctrl.underrun_count(), 0);
    }

    #[test]
    fn a2_full_ready_and_retire_queues_stay_bounded_and_recover() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();
        assert_eq!(writer.write(&[[0.25; 2]; 4096]), 4096);
        let mut out = [[0.0; 2]; 128];
        assert_eq!(reader.read(&mut out), 128);

        // 1. Fill ready queue while reader is idle: worker keeps newest config without deadlocking.
        let mut last_gen = 0;
        for step in 0..(RESAMPLER_QUEUE_CAP + 4) {
            let ratio = if step % 2 == 0 { 2.0 } else { 1.5 };
            ctrl.set_nominal_ratio(ratio);
            last_gen = ctrl.requested_config_generation();
            // Let the worker finish building so ready_tx actually fills to capacity.
            if step < RESAMPLER_QUEUE_CAP {
                assert!(ctrl.wait_for_config_published(last_gen, Duration::from_secs(2)));
            } else {
                thread::sleep(Duration::from_millis(20));
            }
        }
        assert!(ctrl.resampler_stats().ready_queued <= RESAMPLER_QUEUE_CAP);
        for _ in 0..(RESAMPLER_QUEUE_CAP + 4) {
            reader.read(&mut out);
            if ctrl.applied_config_generation() == last_gen {
                break;
            }
        }
        assert!(ctrl.wait_for_config_published(last_gen, Duration::from_secs(2)));
        for _ in 0..(RESAMPLER_QUEUE_CAP + 2) {
            reader.read(&mut out);
            if ctrl.applied_config_generation() == last_gen {
                break;
            }
        }
        assert_eq!(ctrl.applied_config_generation(), last_gen);
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));

        // 2. Fill retire queue while worker is blocked before draining retire_rx.
        // Switch back to 1.0 first so banks_live starts at 0.
        ctrl.set_nominal_ratio(1.0);
        let base_gen = ctrl.requested_config_generation();
        assert!(ctrl.wait_for_config_published(base_gen, Duration::from_secs(2)));
        reader.read(&mut out);
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
        assert_eq!(ctrl.resampler_stats().banks_live, 0);

        let (entered, ready) = std::sync::mpsc::sync_channel(1);
        let (release, resume) = std::sync::mpsc::channel();
        ctrl.0.worker_state.lock().unwrap().pause_before_retire =
            Some(ResamplerWorkerGate { entered, resume });
        // Trigger worker wake so it pauses inside the retire gate.
        ctrl.set_resampling_mode(ResamplingMode::FastHermite);
        let _ = ready.recv_timeout(Duration::from_secs(2)).unwrap();
        // Wait for the mode gen? No, worker is paused before draining; use direct setup swaps
        // to fill retire_tx deterministically without needing the worker to run.
        for step in 0..RESAMPLER_QUEUE_CAP {
            let mode = if step % 2 == 0 {
                ResamplingMode::AudiophileSinc
            } else {
                ResamplingMode::FastHermite
            };
            reader.set_resampling_mode(mode);
        }
        assert_eq!(ctrl.resampler_stats().retire_queued, RESAMPLER_QUEUE_CAP);

        // Push one ready config via the ring? With retire full, read() must NOT drop or swap.
        let prev_applied = ctrl.applied_config_generation();
        assert_eq!(writer.write(&[[0.25; 2]; 256]), 256);
        let n = reader.read(&mut out);
        assert_eq!(n, 128);
        assert_eq!(ctrl.applied_config_generation(), prev_applied);
        assert_eq!(ctrl.resampler_stats().retire_queued, RESAMPLER_QUEUE_CAP);

        release.send(()).unwrap();
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
        assert_eq!(ctrl.resampler_stats().retire_queued, 0);
        assert_eq!(ctrl.resampler_stats().banks_live, 0);
    }

    #[test]
    fn a2_invalid_ratios_shutdown_and_last_bank_destruction() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8_192, 512);
        let ctrl = reader.control();
        assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
        let mut out = [[0.0; 2]; 128];
        assert_eq!(reader.read(&mut out), 128);

        // Invalid ratios are rejected off-thread and leave playback running cleanly.
        for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0, 9.0] {
            ctrl.set_nominal_ratio(bad);
            let gen = ctrl.requested_config_generation();
            assert!(ctrl.wait_for_config_published(gen, Duration::from_secs(2)));
            assert!(
                ctrl.take_resampler_error().is_some(),
                "expected error for ratio {bad}"
            );
            assert_eq!(ctrl.nominal_ratio(), 1.0);
            assert_eq!(reader.read(&mut out), 128);
        }

        // Load a 2x bank and confirm dropping ServoReader returns the last bank to the worker.
        ctrl.set_nominal_ratio(2.0);
        let gen_2x = ctrl.requested_config_generation();
        assert!(ctrl.wait_for_config_published(gen_2x, Duration::from_secs(2)));
        assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
        assert_eq!(reader.read(&mut out), 128);
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
        assert_eq!(ctrl.resampler_stats().banks_live, 1);
        assert!(ctrl.resampler_stats().bank_bytes_live > 500_000);

        drop(reader);
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
        let after_drop = ctrl.resampler_stats();
        assert_eq!(after_drop.banks_live, 0);
        assert_eq!(after_drop.bank_bytes_live, 0);
        assert_eq!(after_drop.configs_built, after_drop.configs_destroyed);

        // Explicit shutdown stops the worker and surfaces an error on subsequent requests
        // without clobbering the active ratio or muting audio.
        ctrl.shutdown_resampler_worker();
        assert!(!ctrl.resampler_stats().worker_running);
        let before_shutdown_gen = ctrl.requested_config_generation();
        ctrl.set_nominal_ratio(1.5);
        assert!(ctrl.take_resampler_error().is_some());
        assert_eq!(ctrl.requested_config_generation(), before_shutdown_gen);
        assert_eq!(ctrl.nominal_ratio(), 2.0);
    }

    #[test]
    fn a2_invalid_ratio_does_not_clobber_inflight_valid_request() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();
        let (entered, ready) = std::sync::mpsc::sync_channel(1);
        let (release, resume) = std::sync::mpsc::channel();
        ctrl.0.worker_state.lock().unwrap().pause_before_build =
            Some(ResamplerWorkerGate { entered, resume });

        // Queue valid 2.0x and hold worker at gate before building.
        ctrl.set_nominal_ratio(2.0);
        let valid_gen = ready.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(valid_gen, 1);

        // Invalid request while valid 2.0x is in flight must be rejected without superseding gen 1.
        ctrl.set_nominal_ratio(f64::NAN);
        assert!(ctrl.take_resampler_error().is_some());
        assert_eq!(ctrl.requested_config_generation(), valid_gen);
        assert_eq!(ctrl.nominal_ratio(), 2.0);

        release.send(()).unwrap();
        assert!(ctrl.wait_for_config_published(valid_gen, Duration::from_secs(2)));
        assert_eq!(writer.write(&[[0.4; 2]; 2048]), 2048);
        let mut out = [[0.0; 2]; 128];
        assert_eq!(reader.read(&mut out), 128);
        assert_eq!(ctrl.applied_config_generation(), valid_gen);
        assert_eq!(ctrl.applied_nominal_ratio(), 2.0);
        assert!(out[127][0] > 0.3);

        // Post-shutdown invalid/valid requests leave the active 2.0x pair unmuted.
        ctrl.shutdown_resampler_worker();
        ctrl.set_nominal_ratio(1.5);
        assert!(ctrl.take_resampler_error().is_some());
        assert_eq!(ctrl.nominal_ratio(), 2.0);
        assert_eq!(writer.write(&[[0.4; 2]; 2048]), 2048);
        assert_eq!(reader.read(&mut out), 128);
        assert!(out[127][0] > 0.3);
    }

    #[test]
    fn a2_reader_drop_exits_worker_without_leaking_arc_or_thread() {
        let (mut writer, mut reader) = create_servo_ring_buffer(8_192, 512);
        let ctrl = reader.control();
        ctrl.set_nominal_ratio(2.0);
        let g = ctrl.requested_config_generation();
        assert!(ctrl.wait_for_config_published(g, Duration::from_secs(2)));
        assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
        let mut out = [[0.0; 2]; 128];
        assert_eq!(reader.read(&mut out), 128);
        assert_eq!(ctrl.resampler_stats().banks_live, 1);

        // Drop reader while writer + control remain alive: worker must drain the last bank
        // and exit cleanly without requiring explicit shutdown_resampler_worker().
        drop(reader);
        assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
        let deadline = Instant::now() + Duration::from_secs(2);
        while ctrl.resampler_stats().worker_running && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(2));
        }
        let stats = ctrl.resampler_stats();
        assert!(!stats.worker_running, "worker must exit after reader drops");
        assert_eq!(stats.banks_live, 0);
        assert_eq!(stats.bank_bytes_live, 0);
        assert_eq!(stats.configs_built, stats.configs_destroyed);

        // Post-drop config request must be rejected without pushing into abandoned ready_tx.
        ctrl.set_nominal_ratio(1.5);
        assert!(ctrl.take_resampler_error().is_some());
        assert_eq!(ctrl.resampler_stats().ready_queued, 0);
        assert_eq!(ctrl.resampler_stats().banks_live, 0);
    }
}
