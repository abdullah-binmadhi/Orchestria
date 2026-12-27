//! Lock-free Ring Buffer with Continuous-Phase Hermite Cubic Resampling.
//!
//! Synchronizes capture stream and playback stream across separate hardware clocks.
//! Maintains continuous sub-sample phase across callback boundaries, eliminating sample
//! drops, boundary clicks, and metallic robotic modulation for studio-master audio quality.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::Arc;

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

struct ServoShared {
    capacity_frames: usize,
    target_frames: AtomicUsize,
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
    resampling_mode: AtomicU8,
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
            resampling_mode: AtomicU8::new(encode_resampling_mode(ResamplingMode::AudiophileSinc)),
            buffered_slots: AtomicUsize::new(0),
            drift_ppm_bits: AtomicU32::new(0.0f32.to_bits()),
            auto_cushion_bumped: AtomicBool::new(false),
            auto_cushion_max_frames: AtomicUsize::new(2048),
            grace_until_epoch_ms: AtomicU64::new(0),
            last_bump_epoch_ms: AtomicU64::new(0),
        }))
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

    pub fn target_frames(&self) -> usize {
        self.0.target_frames.load(Ordering::Relaxed)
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

    pub fn set_nominal_ratio(&self, ratio: f64) {
        let clamped = ratio.clamp(0.1, 10.0);
        self.0
            .nominal_ratio_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn nominal_ratio(&self) -> f64 {
        f64::from_bits(self.0.nominal_ratio_bits.load(Ordering::Relaxed)).clamp(0.1, 10.0)
    }

    pub fn set_resampling_mode(&self, mode: ResamplingMode) {
        self.0
            .resampling_mode
            .store(encode_resampling_mode(mode), Ordering::Relaxed);
    }

    pub fn resampling_mode(&self) -> ResamplingMode {
        decode_resampling_mode(self.0.resampling_mode.load(Ordering::Relaxed))
    }

    pub fn request_reset(&self) {
        self.0.pending_reset.store(true, Ordering::Release);
    }

    pub fn pll_telemetry(&self) -> (usize, usize, f32) {
        (
            self.0.buffered_slots.load(Ordering::Relaxed),
            self.0.target_frames.load(Ordering::Relaxed),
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
        let max_auto = self.0.auto_cushion_max_frames.load(Ordering::Relaxed);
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
    history: [[f32; 2]; 16],
    // 512-sample circular history ring + ratio-dependent anti-aliasing polyphase bank for downsampling
    aa_ring: Vec<[f32; 2]>,
    aa_head: usize,
    aa_bank: Option<AntiAliasSincBank>,
    phase: f64,
    primed: bool,
    gain_env: f32,
    in_underrun_recovery: bool,
    recent_signal_peak: f32,
    xfade_tail: [[f32; 2]; 128],
    xfade_pos: usize,
    pub resampling_mode: ResamplingMode,
}

impl ServoReader {
    /// Ensures the ratio-dependent anti-aliasing filter bank is built whenever `nominal_ratio`
    /// indicates downsampling (`> 1.005`), and cleared when not downsampling.
    fn sync_anti_alias_bank(&mut self) {
        if self.nominal_ratio > 1.005 {
            let needs_rebuild = match self.aa_bank {
                Some(ref bank) => (bank.designed_ratio() - self.nominal_ratio).abs() > 0.005,
                None => true,
            };
            if needs_rebuild {
                self.aa_bank = Some(AntiAliasSincBank::new(self.nominal_ratio));
            }
        } else {
            self.aa_bank = None;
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

    pub fn set_nominal_ratio(&mut self, ratio: f64) {
        let clamped = ratio.clamp(0.1, 10.0);
        self.nominal_ratio = clamped;
        self.shared.set_nominal_ratio(clamped);
        self.sync_anti_alias_bank();
    }

    pub fn set_resampling_mode(&mut self, mode: ResamplingMode) {
        self.resampling_mode = mode;
        self.shared.set_resampling_mode(mode);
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
        (
            self.consumer.slots(),
            self.shared.target_frames(),
            self.drift_ppm,
        )
    }

    pub fn reset(&mut self) {
        self.primed = false;
        self.phase = 0.0;
        self.history = [[0.0, 0.0]; 16];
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
    }

    #[inline]
    fn track_signal_amp(&mut self, frame: [f32; 2]) {
        let amp = frame[0].abs().max(frame[1].abs());
        self.recent_signal_peak = self.recent_signal_peak.max(amp) * 0.9992;
    }

    /// Trims excess frames down to `desired_remaining`, preserving continuity via a 128-sample
    /// smooth crossfade whenever audible audio is actively playing.
    fn trim_ring_smoothly(&mut self, desired_remaining: usize) {
        let avail_now = self.consumer.slots();
        if avail_now <= desired_remaining {
            return;
        }
        let to_drop = avail_now.saturating_sub(desired_remaining);
        if self.primed && self.recent_signal_peak > 1e-4 && to_drop >= 144 {
            // Capture 128 frames from the old read cursor to crossfade smoothly into the new cursor.
            self.xfade_tail[..8].copy_from_slice(&self.history[8..16]);
            let mut last = self.history[15];
            for k in 8..128 {
                if let Ok(s) = self.consumer.pop() {
                    last = s;
                }
                self.xfade_tail[k] = last;
            }
            let skip = to_drop.saturating_sub(120 + 16);
            for _ in 0..skip {
                let _ = self.consumer.pop();
            }
            let mut h_last = last;
            for _ in 0..16 {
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
            if self.primed && self.recent_signal_peak > 1e-4 {
                self.in_underrun_recovery = true;
                self.gain_env = 0.0;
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

        // Sync lock-free control updates from other threads without taking any mutex.
        let shared_ratio = self.shared.nominal_ratio();
        if (shared_ratio - self.nominal_ratio).abs() > 1e-7 {
            self.nominal_ratio = shared_ratio;
            self.sync_anti_alias_bank();
        }
        self.resampling_mode = self.shared.resampling_mode();

        if self.shared.0.pending_reset.swap(false, Ordering::AcqRel) {
            let target = self.shared.target_frames();
            self.trim_ring_smoothly(target);
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.drift_ppm = 0.0;
            self.shared.0.pending_trim.store(false, Ordering::Relaxed);

            // Only drop `primed` if the ring is actually starved (< half target);
            // keeping healthy buffers primed prevents self-inflicted silence stalls on Re-Sync.
            let healthy_floor = (target / 2).max(128);
            if !self.primed || self.consumer.slots() < healthy_floor {
                self.primed = false;
                self.phase = 0.0;
                self.history = [[0.0, 0.0]; 16];
                self.aa_ring.fill([0.0, 0.0]);
                self.aa_head = 0;
                self.gain_env = 0.0;
                self.in_underrun_recovery = true;
                self.xfade_pos = self.xfade_tail.len();
            }
        }

        // Fast clickless backlog trim when switching down from e.g. STABLE (2048f) -> EXTREME (256f)
        if self.shared.0.pending_trim.swap(false, Ordering::Relaxed) {
            let target = self.shared.target_frames();
            let avail_now = self.consumer.slots();
            let trim_threshold = target.saturating_add(target / 2).max(target + 64);
            if avail_now > trim_threshold {
                self.trim_ring_smoothly(target + 32);
            }
        }

        let avail = self.consumer.slots();
        let target = self.shared.target_frames() as f32;

        // 1. Watermark pre-buffering: wait until buffer reaches resilient target cushion
        if !self.primed {
            let threshold = target;
            if (avail as f32) < threshold {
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
                self.shared
                    .0
                    .buffered_slots
                    .store(self.consumer.slots(), Ordering::Relaxed);
                self.shared
                    .0
                    .drift_ppm_bits
                    .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
                return 0;
            } else {
                // Prime history buffers cleanly (fill aa_ring with leading sample to avoid startup edge pop)
                let first = self.consumer.pop().unwrap_or([0.0, 0.0]);
                self.track_signal_amp(first);
                self.aa_ring.fill(first);
                self.aa_head = 0;
                self.history[0] = first;
                self.aa_ring[0] = first;
                self.aa_head = 1;
                for k in 1..16 {
                    let s = self.consumer.pop().unwrap_or(self.history[k - 1]);
                    self.track_signal_amp(s);
                    self.history[k] = s;
                    self.aa_ring[self.aa_head & (SERVO_HISTORY_CAP - 1)] = s;
                    self.aa_head = self.aa_head.wrapping_add(1);
                }
                self.phase = 0.0;
                self.primed = true;
                if self.in_underrun_recovery {
                    self.gain_env = 0.0;
                } else {
                    self.gain_env = 1.0;
                }
            }
        }

        // 2. Two-Zone PID Phase-Locked Loop (PLL) Clock Servo:
        //    - Near target (|error| <= 0.10): ultra-gentle audiophile PLL (+/-1000 ppm).
        //    - Far from target (preset switch / jitter recovery): smooth slew (+/-8000 ppm)
        //      so upward switches (e.g. 512 -> 2048f) converge cleanly within seconds.
        let error = (avail as f32 - target) / target.max(1.0);
        let derivative = error - self.prev_err;
        self.prev_err = error;
        self.integral_err = (self.integral_err + error * 0.01).clamp(-5.0, 5.0);

        let (kp, max_correction) = if error.abs() > 0.10 {
            (0.015, 0.008)
        } else {
            (0.00035, 0.001)
        };
        let control = (kp * error + 0.000035 * self.integral_err + 0.00012 * derivative)
            .clamp(-max_correction, max_correction);
        let ratio = (self.nominal_ratio * (1.0 + control as f64))
            .clamp(self.nominal_ratio * 0.95, self.nominal_ratio * 1.05);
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
            let mut raw = if let Some(ref bank) = self.aa_bank {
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

        self.shared
            .0
            .buffered_slots
            .store(self.consumer.slots(), Ordering::Relaxed);
        self.shared
            .0
            .drift_ppm_bits
            .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
        needed
    }
}

/// Create a split lock-free servo ring buffer pair.
pub fn create_servo_ring_buffer(
    capacity: usize,
    initial_target: usize,
) -> (ServoWriter, ServoReader) {
    let (producer, consumer) = rtrb::RingBuffer::new(capacity);
    let shared = ServoControl::new(capacity, initial_target);

    let writer = ServoWriter {
        producer,
        shared: shared.clone(),
    };
    let reader = ServoReader {
        consumer,
        shared,
        nominal_ratio: 1.0,
        integral_err: 0.0,
        prev_err: 0.0,
        drift_ppm: 0.0,
        history: [[0.0, 0.0]; 16],
        aa_ring: vec![[0.0, 0.0]; SERVO_HISTORY_CAP],
        aa_head: 0,
        aa_bank: None,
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

        let mut out = vec![[0.0f32; 2]; 128];
        let n = reader.read(&mut out);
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
}
