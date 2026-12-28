//! Real-time Mastering Telemetry: ITU-R BS.1770-5 / EBU R128 Loudness & Rolling 2,048-Sample Spectrum.
//!
//! ## Measurement Location & Reset Semantics
//! - **Measurement location:** By default, `AudioPipeline::process` feeds `TelemetryEngine` at the
//!   **post-processing output** (after DAC mimicker, preamp/boost, balance, EQ, enhancer, and limiter),
//!   or directly on the **bypass input** when `AudioPipeline::bypass` is enabled. The active location is
//!   recorded on `TelemetrySnapshot::measurement_location`.
//! - **Reset behavior:** Call `TelemetryEngine::reset_loudness()` (or `TelemetryEngine::reset()`) on
//!   track changes, sample-rate switches, or explicit meter resets. Transient silence during playback
//!   (`update_silent_frames`) advances the 400 ms momentary and 3 s short-term loudness windows with
//!   zero-energy frames while **preserving** gated integrated loudness across silent passages.

use rustfft::{num_complex::Complex, FftPlanner};
use std::sync::Arc;

/// ISO 266 standard 32-band 1/3-octave center frequencies (20 Hz - 20 kHz).
pub const ISO_32_CENTER_FREQS: [f32; 32] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0,
    500.0, 630.0, 800.0, 1000.0, 1250.0, 1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0,
    8000.0, 10000.0, 12500.0, 16000.0, 18000.0, 20000.0,
];

/// Rolling FFT window length in samples (fixed regardless of callback block size).
pub const SPECTRUM_FFT_SIZE: usize = 2048;

/// Fixed analysis hop size in samples (75% overlap; ensures identical readings at aligned timestamps
/// across callback block sizes from 64 to 2,048 frames and irregular block schedules).
pub const SPECTRUM_HOP_SIZE: usize = 512;

/// Floor returned for silent / ungated loudness readings (LUFS).
pub const LOUDNESS_SILENCE_FLOOR_LUFS: f32 = -96.0;

/// Absolute gating threshold defined by ITU-R BS.1770 / EBU R128 (-70.0 LKFS/LUFS).
const ABSOLUTE_GATE_LUFS: f64 = -70.0;

/// Relative gating offset below ungated (absolute-gated) average loudness (-10.0 LU).
const RELATIVE_GATE_OFFSET_LU: f64 = -10.0;

/// Fine sub-window duration for Momentary (400 ms = 40 slots) and Short-Term (3,000 ms = 300 slots).
const LOUDNESS_FINE_SLOT_MS: f64 = 10.0;
const MOMENTARY_SLOTS: usize = 40; // 400 ms
const SHORT_TERM_SLOTS: usize = 300; // 3,000 ms
const INTEGRATED_HOP_SLOTS: usize = 10; // 100 ms (75% overlap of 400 ms gating blocks)

/// Bounded 0.01 LU histogram covering [-70.00 LUFS, +20.00 LUFS] for zero-allocation O(1)
/// two-stage EBU R128 relative gating over arbitrary playback durations.
const HIST_MIN_LUFS: f64 = -70.0;
const HIST_MAX_LUFS: f64 = 20.0;
const HIST_BINS_PER_LU: usize = 100;
const HIST_NUM_BINS: usize = ((HIST_MAX_LUFS - HIST_MIN_LUFS) as usize) * HIST_BINS_PER_LU + 1;

/// Where in the audio signal path `TelemetryEngine` is measuring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LoudnessMeasurementLocation {
    #[default]
    PostProcessingOutput,
    BypassInput,
}

/// Double-precision ITU-R BS.1770-4 / BS.1770-5 two-stage K-weighting filter cascade.
///
/// Uses the exact continuous-time bilinear prototypes from ITU-R BS.1770 (matching the published
/// 48 kHz Table 1 coefficients to 14 significant digits and scaling cleanly across 44.1, 48, 96,
/// and 192 kHz).
#[derive(Debug, Clone)]
struct KWeightingFilter {
    // Stage 1: +4 dB high-shelf pre-filter (acoustic head effect)
    s1_b0: f64,
    s1_b1: f64,
    s1_b2: f64,
    s1_a1: f64,
    s1_a2: f64,
    // Stage 2: RLB high-pass weighting filter
    s2_b0: f64,
    s2_b1: f64,
    s2_b2: f64,
    s2_a1: f64,
    s2_a2: f64,
    // Direct Form II Transposed states [channel][z1, z2]
    s1_state: [[f64; 2]; 2],
    s2_state: [[f64; 2]; 2],
}

impl KWeightingFilter {
    fn new(sample_rate: f64) -> Self {
        let mut f = Self {
            s1_b0: 1.0,
            s1_b1: 0.0,
            s1_b2: 0.0,
            s1_a1: 0.0,
            s1_a2: 0.0,
            s2_b0: 1.0,
            s2_b1: 0.0,
            s2_b2: 0.0,
            s2_a1: 0.0,
            s2_a2: 0.0,
            s1_state: [[0.0; 2]; 2],
            s2_state: [[0.0; 2]; 2],
        };
        f.configure(sample_rate);
        f
    }

    fn configure(&mut self, sample_rate: f64) {
        let fs = sample_rate.max(8000.0);

        // Stage 1: ITU-R BS.1770 spherical-head high-shelf pre-filter
        let f0_1 = 1681.974450955533_f64;
        let g_db = 3.999843853973347_f64;
        let q_1 = 0.7071752369554196_f64;
        let k1 = (std::f64::consts::PI * f0_1 / fs).tan();
        let vh = 10.0_f64.powf(g_db / 20.0);
        let vb = vh.powf(0.4996667741545416);
        let a0_1 = 1.0 + k1 / q_1 + k1 * k1;
        self.s1_b0 = (vh + vb * k1 / q_1 + k1 * k1) / a0_1;
        self.s1_b1 = 2.0 * (k1 * k1 - vh) / a0_1;
        self.s1_b2 = (vh - vb * k1 / q_1 + k1 * k1) / a0_1;
        self.s1_a1 = 2.0 * (k1 * k1 - 1.0) / a0_1;
        self.s1_a2 = (1.0 - k1 / q_1 + k1 * k1) / a0_1;

        // Stage 2: ITU-R BS.1770 Revised Low-frequency B-weighting (RLB) high-pass filter
        let f0_2 = 38.13547087602444_f64;
        let q_2 = 0.5003270373238773_f64;
        let k2 = (std::f64::consts::PI * f0_2 / fs).tan();
        let a0_2 = 1.0 + k2 / q_2 + k2 * k2;
        self.s2_b0 = 1.0;
        self.s2_b1 = -2.0;
        self.s2_b2 = 1.0;
        self.s2_a1 = 2.0 * (k2 * k2 - 1.0) / a0_2;
        self.s2_a2 = (1.0 - k2 / q_2 + k2 * k2) / a0_2;

        self.reset();
    }

    #[inline]
    fn reset(&mut self) {
        self.s1_state = [[0.0; 2]; 2];
        self.s2_state = [[0.0; 2]; 2];
    }

    /// Processes a single stereo sample through Stage 1 -> Stage 2 and returns `(y_l, y_r)`.
    #[inline]
    fn process_frame(&mut self, l: f64, r: f64) -> (f64, f64) {
        let mut out = [l, r];
        for ch in 0..2 {
            let x = out[ch];
            let s1 = &mut self.s1_state[ch];
            let y1 = self.s1_b0 * x + s1[0];
            s1[0] = self.s1_b1 * x - self.s1_a1 * y1 + s1[1];
            s1[1] = self.s1_b2 * x - self.s1_a2 * y1;

            let s2 = &mut self.s2_state[ch];
            let y2 = self.s2_b0 * y1 + s2[0];
            s2[0] = self.s2_b1 * y1 - self.s2_a1 * y2 + s2[1];
            s2[1] = self.s2_b2 * y1 - self.s2_a2 * y2;

            out[ch] = y2;
        }
        (out[0], out[1])
    }
}

/// Default staleness threshold (ms) after which live telemetry readings are flagged unavailable.
pub const TELEMETRY_STALE_MS: u64 = 1_500;

/// Lock-free copy of live metering values safe to share with the UI render loop.
#[derive(Debug, Clone, Copy)]
pub struct TelemetrySnapshot {
    pub peak_left_db: f32,
    pub peak_right_db: f32,
    pub true_peak_db: f32,
    pub limiter_gr_db: f32,
    pub limiter_mode: super::limiter::LimiterMode,
    pub limiter_lookahead_ms: f32,
    pub limiter_ceiling_db: f32,
    pub deesser_gr_db: f32,
    pub deharsh_gr_db: f32,
    pub comp_gr_db: f32,
    pub phase_correlation: f32,
    pub lufs_momentary: f32,
    pub lufs_short_term: f32,
    pub lufs_integrated: f32,
    pub crest_factor_db: f32,
    /// Calibrated 32-band 1/3-octave RMS spectrum in dBFS (no visual tilt or display smoothing).
    pub calibrated_spectrum_32: [f32; 32],
    /// Visual display 32-band spectrum (clamped to [-60, 0] dB with optional display smoothing/tilt).
    pub spectrum_32: [f32; 32],
    pub mid_side_ratio: (f32, f32),
    pub measurement_location: LoudnessMeasurementLocation,
    pub is_idle_silent: bool,
    /// Wall-clock timestamp (epoch ms) when this snapshot was published (`0` = never published / absent).
    pub timestamp_epoch_ms: u64,
    /// Monotonic sequence number incremented on every publication.
    pub monotonic_seq: u64,
    pub sample_rate_hz: u32,
}

impl Default for TelemetrySnapshot {
    fn default() -> Self {
        Self {
            peak_left_db: -96.0,
            peak_right_db: -96.0,
            true_peak_db: -96.0,
            limiter_gr_db: 0.0,
            limiter_mode: super::limiter::LimiterMode::TruePeak,
            limiter_lookahead_ms: 1.5,
            limiter_ceiling_db: -0.2,
            deesser_gr_db: 0.0,
            deharsh_gr_db: 0.0,
            comp_gr_db: 0.0,
            phase_correlation: 1.0,
            lufs_momentary: LOUDNESS_SILENCE_FLOOR_LUFS,
            lufs_short_term: LOUDNESS_SILENCE_FLOOR_LUFS,
            lufs_integrated: LOUDNESS_SILENCE_FLOOR_LUFS,
            crest_factor_db: 0.0,
            calibrated_spectrum_32: [-96.0; 32],
            spectrum_32: [-60.0; 32],
            mid_side_ratio: (1.0, 0.0),
            measurement_location: LoudnessMeasurementLocation::PostProcessingOutput,
            is_idle_silent: true,
            timestamp_epoch_ms: 0,
            monotonic_seq: 0,
            sample_rate_hz: 48_000,
        }
    }
}

impl TelemetrySnapshot {
    /// Returns `true` when no snapshot has been published or the reading is older than `max_age_ms`.
    #[inline]
    pub fn is_stale(&self, now_epoch_ms: u64, max_age_ms: u64) -> bool {
        self.timestamp_epoch_ms == 0
            || now_epoch_ms.saturating_sub(self.timestamp_epoch_ms) > max_age_ms
    }
}

/// Unified, timestamped real-time diagnostic snapshot supplied to every UI view.
///
/// Combines measured audio loudness/peaks/gain-reduction, off-thread spectral & stimulus-gated
/// THD+N analysis, servo clock drift, ring occupancy, per-frame accounting, and complete callback
/// timing / latency separation.
#[derive(Debug, Clone, Copy)]
pub struct DiagnosticSnapshot {
    pub audio: TelemetrySnapshot,
    /// Measured THD+N in percent (`Some` ONLY when the 1 kHz test stimulus is active).
    pub thd_n_percent: Option<f32>,
    /// Measured THD+N in dB (`Some` ONLY when the 1 kHz test stimulus is active).
    pub thd_n_db: Option<f32>,
    pub thd_n_stimulus_active: bool,
    /// Ring fill at the last control sample, in input frames.
    pub servo_available_frames: usize,
    /// Effective pre-read cushion in input frames.
    pub servo_target_frames: usize,
    pub servo_capacity_frames: usize,
    pub drift_ppm: f32,
    pub servo_active: bool,
    /// End-to-end frame accounting.
    pub frames_requested: u64,
    pub frames_accepted: u64,
    pub frames_dropped: u64,
    pub frames_rendered: u64,
    pub ring_overflow_events: u64,
    pub ring_underrun_events: u64,
    pub player_starvation_events: u64,
    pub analysis_dropped_blocks: u64,
    /// IPC transport status & sequence integrity.
    pub ipc_listener_ok: bool,
    pub ipc_active_clients: usize,
    pub ipc_sequence_gaps: u64,
    pub ipc_rejected_packets: u64,
    /// Complete callback timing (measured before parameter application) & latency separation.
    pub callback: super::callback_metrics::CallbackMetricsSnapshot,
    pub latency: super::callback_metrics::LatencyBreakdown,
    /// Timestamp when this diagnostic snapshot was assembled (`0` if audio engine never published).
    pub timestamp_epoch_ms: u64,
}

impl Default for DiagnosticSnapshot {
    fn default() -> Self {
        Self {
            audio: TelemetrySnapshot::default(),
            thd_n_percent: None,
            thd_n_db: None,
            thd_n_stimulus_active: false,
            servo_available_frames: 0,
            servo_target_frames: 0,
            servo_capacity_frames: 0,
            drift_ppm: 0.0,
            servo_active: false,
            frames_requested: 0,
            frames_accepted: 0,
            frames_dropped: 0,
            frames_rendered: 0,
            ring_overflow_events: 0,
            ring_underrun_events: 0,
            player_starvation_events: 0,
            analysis_dropped_blocks: 0,
            ipc_listener_ok: true,
            ipc_active_clients: 0,
            ipc_sequence_gaps: 0,
            ipc_rejected_packets: 0,
            callback: super::callback_metrics::CallbackMetricsSnapshot::default(),
            latency: super::callback_metrics::LatencyBreakdown::default(),
            timestamp_epoch_ms: 0,
        }
    }
}

impl DiagnosticSnapshot {
    /// Returns `true` when audio telemetry is absent or older than `TELEMETRY_STALE_MS`.
    #[inline]
    pub fn is_stale(&self, now_epoch_ms: u64) -> bool {
        self.audio.is_stale(now_epoch_ms, TELEMETRY_STALE_MS)
    }
}

#[inline]
fn energy_to_lufs(mean_sq_sum: f64) -> f64 {
    if mean_sq_sum > 1e-12 {
        -0.691 + 10.0 * mean_sq_sum.log10()
    } else {
        f64::NEG_INFINITY
    }
}

#[derive(Clone)]
pub struct TelemetryEngine {
    pub peak_left_db: f32,
    pub peak_right_db: f32,
    pub true_peak_db: f32,
    pub limiter_gr_db: f32,
    pub limiter_mode: super::limiter::LimiterMode,
    pub limiter_lookahead_ms: f32,
    pub limiter_ceiling_db: f32,
    pub deesser_gr_db: f32,
    pub deharsh_gr_db: f32,
    pub comp_gr_db: f32,
    pub phase_correlation: f32,
    pub lufs_momentary: f32,
    pub lufs_short_term: f32,
    pub lufs_integrated: f32,
    pub crest_factor_db: f32,
    /// Calibrated 32-band 1/3-octave RMS spectrum (dBFS, unsmoothed, untilted).
    pub calibrated_spectrum_32: [f32; 32],
    /// Visual 32-band display spectrum (clamped [-60, 0] dB, with optional visual smoothing & tilt).
    pub spectrum_32: [f32; 32],
    pub mid_side_ratio: (f32, f32),
    pub measurement_location: LoudnessMeasurementLocation,
    /// Visual display smoothing factor in `[0.0, 0.95]` (0.0 = raw calibrated responsiveness).
    pub visual_smoothing: f32,
    /// Optional visual tilt in dB/octave anchored at 1 kHz (0.0 = calibrated pink-flat 1/3-oct power).
    pub visual_tilt_db_per_oct: f32,
    /// When `true`, skips inline FFT on the real-time audio callback because `AnalysisWorker`
    /// computes the rolling 2,048-sample spectrum off-thread.
    pub defer_spectrum_fft: bool,

    sample_rate: f32,
    // Continuous BS.1770 K-weighting & EBU R128 loudness integrator
    k_filter: KWeightingFilter,
    fine_slot_samples: usize,
    cur_slot_energy: f64,
    cur_slot_samples: usize,
    /// Circular ring of 300 x 10 ms linear stereo energy sums (3.0 s total).
    slot_ring: Vec<f64>,
    slot_ring_head: usize,
    slots_completed: u64,
    hop_slot_counter: usize,
    /// Running exact sums over the last 40 slots (400 ms) and 300 slots (3,000 ms).
    momentary_energy_sum: f64,
    short_term_energy_sum: f64,
    /// Stage 1 & Stage 2 EBU R128 gated integrated loudness histogram (`(count, sum_z)` per 0.01 LU).
    abs_gated_count: u64,
    abs_gated_energy_sum: f64,
    gating_histogram: Vec<(u64, f64)>,

    // Rolling 2,048-sample fixed-hop FFT analyzer with reused scratch storage (zero RT allocs)
    fft_planner: Arc<dyn rustfft::Fft<f32>>,
    fft_buffer: Vec<Complex<f32>>,
    fft_scratch: Vec<Complex<f32>>,
    hanning_window: Vec<f32>,
    hanning_sq_sum: f64,
    fft_ring: Vec<f32>,
    fft_ring_head: usize,
    fft_hop_accum: usize,
    fft_frames_analyzed: u64,
    total_samples_processed: u64,
}

impl std::fmt::Debug for TelemetryEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelemetryEngine")
            .field("peak_left_db", &self.peak_left_db)
            .field("peak_right_db", &self.peak_right_db)
            .field("true_peak_db", &self.true_peak_db)
            .field("limiter_gr_db", &self.limiter_gr_db)
            .field("phase_correlation", &self.phase_correlation)
            .field("lufs_momentary", &self.lufs_momentary)
            .field("lufs_short_term", &self.lufs_short_term)
            .field("lufs_integrated", &self.lufs_integrated)
            .field("crest_factor_db", &self.crest_factor_db)
            .field("mid_side_ratio", &self.mid_side_ratio)
            .field("measurement_location", &self.measurement_location)
            .finish()
    }
}

impl TelemetryEngine {
    pub fn new(sample_rate: f32) -> Self {
        let sr = if sample_rate > 0.0 {
            sample_rate
        } else {
            48000.0
        };
        let fine_slot_samples =
            ((sr as f64 * LOUDNESS_FINE_SLOT_MS / 1000.0).round() as usize).max(1);

        let mut planner = FftPlanner::new();
        let fft = planner.plan_fft_forward(SPECTRUM_FFT_SIZE);
        let scratch_len = fft.get_inplace_scratch_len();

        let hanning: Vec<f32> = (0..SPECTRUM_FFT_SIZE)
            .map(|i| {
                0.5 * (1.0
                    - (2.0 * std::f32::consts::PI * i as f32 / SPECTRUM_FFT_SIZE as f32).cos())
            })
            .collect();
        let hanning_sq_sum: f64 = hanning.iter().map(|&w| (w as f64) * (w as f64)).sum();

        Self {
            peak_left_db: -96.0,
            peak_right_db: -96.0,
            true_peak_db: -96.0,
            limiter_gr_db: 0.0,
            limiter_mode: super::limiter::LimiterMode::TruePeak,
            limiter_lookahead_ms: 1.5,
            limiter_ceiling_db: -0.2,
            deesser_gr_db: 0.0,
            deharsh_gr_db: 0.0,
            comp_gr_db: 0.0,
            phase_correlation: 1.0,
            lufs_momentary: LOUDNESS_SILENCE_FLOOR_LUFS,
            lufs_short_term: LOUDNESS_SILENCE_FLOOR_LUFS,
            lufs_integrated: LOUDNESS_SILENCE_FLOOR_LUFS,
            crest_factor_db: 0.0,
            calibrated_spectrum_32: [-96.0; 32],
            spectrum_32: [-60.0; 32],
            mid_side_ratio: (1.0, 0.0),
            measurement_location: LoudnessMeasurementLocation::PostProcessingOutput,
            visual_smoothing: 0.0,
            visual_tilt_db_per_oct: 0.0,
            defer_spectrum_fft: false,
            sample_rate: sr,
            k_filter: KWeightingFilter::new(sr as f64),
            fine_slot_samples,
            cur_slot_energy: 0.0,
            cur_slot_samples: 0,
            slot_ring: vec![0.0f64; SHORT_TERM_SLOTS],
            slot_ring_head: 0,
            slots_completed: 0,
            hop_slot_counter: 0,
            momentary_energy_sum: 0.0,
            short_term_energy_sum: 0.0,
            abs_gated_count: 0,
            abs_gated_energy_sum: 0.0,
            gating_histogram: vec![(0u64, 0.0f64); HIST_NUM_BINS],
            fft_planner: fft,
            fft_buffer: vec![Complex::new(0.0, 0.0); SPECTRUM_FFT_SIZE],
            fft_scratch: vec![Complex::new(0.0, 0.0); scratch_len],
            hanning_window: hanning,
            hanning_sq_sum,
            fft_ring: vec![0.0f32; SPECTRUM_FFT_SIZE],
            fft_ring_head: 0,
            fft_hop_accum: 0,
            fft_frames_analyzed: 0,
            total_samples_processed: 0,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        if sample_rate > 0.0 && (self.sample_rate - sample_rate).abs() > 1.0 {
            self.sample_rate = sample_rate;
            self.fine_slot_samples =
                ((sample_rate as f64 * LOUDNESS_FINE_SLOT_MS / 1000.0).round() as usize).max(1);
            self.k_filter.configure(sample_rate as f64);
            self.reset_loudness();
            self.reset_spectrum();
        }
    }

    /// Explicitly resets ITU-R BS.1770 / EBU R128 loudness filter states, sliding windows,
    /// and gated integrated loudness history (e.g., on track change or user reset).
    pub fn reset_loudness(&mut self) {
        self.k_filter.reset();
        self.cur_slot_energy = 0.0;
        self.cur_slot_samples = 0;
        self.slot_ring.fill(0.0);
        self.slot_ring_head = 0;
        self.slots_completed = 0;
        self.hop_slot_counter = 0;
        self.momentary_energy_sum = 0.0;
        self.short_term_energy_sum = 0.0;
        self.abs_gated_count = 0;
        self.abs_gated_energy_sum = 0.0;
        self.gating_histogram.fill((0, 0.0));
        self.lufs_momentary = LOUDNESS_SILENCE_FLOOR_LUFS;
        self.lufs_short_term = LOUDNESS_SILENCE_FLOOR_LUFS;
        self.lufs_integrated = LOUDNESS_SILENCE_FLOOR_LUFS;
    }

    /// Resets rolling FFT window state and spectrum readings.
    pub fn reset_spectrum(&mut self) {
        self.fft_ring.fill(0.0);
        self.fft_ring_head = 0;
        self.fft_hop_accum = 0;
        self.fft_frames_analyzed = 0;
        self.calibrated_spectrum_32 = [-96.0; 32];
        self.spectrum_32 = [-60.0; 32];
    }

    /// Full telemetry reset (loudness + spectrum + peak/phase meters).
    pub fn reset(&mut self) {
        self.reset_loudness();
        self.reset_spectrum();
        self.peak_left_db = -96.0;
        self.peak_right_db = -96.0;
        self.true_peak_db = -96.0;
        self.limiter_gr_db = 0.0;
        self.phase_correlation = 1.0;
        self.crest_factor_db = 0.0;
        self.mid_side_ratio = (1.0, 0.0);
        self.total_samples_processed = 0;
    }

    /// Total stereo frames processed since initialization or last `reset()`.
    pub fn total_samples_processed(&self) -> u64 {
        self.total_samples_processed
    }

    /// Number of completed fixed-hop 2,048-sample FFT evaluations since last reset.
    pub fn fft_frames_analyzed(&self) -> u64 {
        self.fft_frames_analyzed
    }

    /// Records the measured true peak (dBTP) and limiter gain reduction (dB <= 0.0) for the current block.
    #[inline]
    pub fn set_limiter_metrics(&mut self, true_peak_db: f32, limiter_gr_db: f32) {
        self.true_peak_db = true_peak_db;
        self.limiter_gr_db = limiter_gr_db;
    }

    /// Records active limiter mode/lookahead/ceiling and enhancer dynamics gain reduction.
    #[inline]
    pub fn set_dynamics_metrics(
        &mut self,
        limiter_mode: super::limiter::LimiterMode,
        limiter_lookahead_ms: f32,
        limiter_ceiling_db: f32,
        deesser_gr_db: f32,
        deharsh_gr_db: f32,
        comp_gr_db: f32,
    ) {
        self.limiter_mode = limiter_mode;
        self.limiter_lookahead_ms = limiter_lookahead_ms;
        self.limiter_ceiling_db = limiter_ceiling_db;
        self.deesser_gr_db = deesser_gr_db;
        self.deharsh_gr_db = deharsh_gr_db;
        self.comp_gr_db = comp_gr_db;
    }

    #[inline]
    pub fn snapshot(&self, is_idle_silent: bool) -> TelemetrySnapshot {
        self.snapshot_stamped(is_idle_silent, 0, 0)
    }

    #[inline]
    pub fn snapshot_stamped(
        &self,
        is_idle_silent: bool,
        timestamp_epoch_ms: u64,
        monotonic_seq: u64,
    ) -> TelemetrySnapshot {
        TelemetrySnapshot {
            peak_left_db: self.peak_left_db,
            peak_right_db: self.peak_right_db,
            true_peak_db: self.true_peak_db,
            limiter_gr_db: self.limiter_gr_db,
            limiter_mode: self.limiter_mode,
            limiter_lookahead_ms: self.limiter_lookahead_ms,
            limiter_ceiling_db: self.limiter_ceiling_db,
            deesser_gr_db: self.deesser_gr_db,
            deharsh_gr_db: self.deharsh_gr_db,
            comp_gr_db: self.comp_gr_db,
            phase_correlation: self.phase_correlation,
            lufs_momentary: self.lufs_momentary,
            lufs_short_term: self.lufs_short_term,
            lufs_integrated: self.lufs_integrated,
            crest_factor_db: self.crest_factor_db,
            calibrated_spectrum_32: self.calibrated_spectrum_32,
            spectrum_32: self.spectrum_32,
            mid_side_ratio: self.mid_side_ratio,
            measurement_location: self.measurement_location,
            is_idle_silent,
            timestamp_epoch_ms,
            monotonic_seq,
            sample_rate_hz: self.sample_rate.round() as u32,
        }
    }

    /// Commits one completed 10 ms loudness slot into the 400 ms / 3,000 ms sliding windows
    /// and (every 100 ms once >= 400 ms have elapsed) pushes a 400 ms gating block into the
    /// EBU R128 integrated loudness estimator.
    fn commit_fine_slot(&mut self, slot_energy: f64) {
        // Evict outgoing 3,000 ms slot
        let outgoing_st = self.slot_ring[self.slot_ring_head];
        self.short_term_energy_sum =
            (self.short_term_energy_sum - outgoing_st + slot_energy).max(0.0);

        // Evict outgoing 400 ms slot (40 slots behind head)
        let mom_evict_idx =
            (self.slot_ring_head + SHORT_TERM_SLOTS - MOMENTARY_SLOTS) % SHORT_TERM_SLOTS;
        let outgoing_mom = self.slot_ring[mom_evict_idx];
        self.momentary_energy_sum =
            (self.momentary_energy_sum - outgoing_mom + slot_energy).max(0.0);

        self.slot_ring[self.slot_ring_head] = slot_energy;
        self.slot_ring_head = (self.slot_ring_head + 1) % SHORT_TERM_SLOTS;
        self.slots_completed += 1;
        self.hop_slot_counter += 1;

        let mom_samples = (MOMENTARY_SLOTS * self.fine_slot_samples) as f64;
        let st_samples = (SHORT_TERM_SLOTS * self.fine_slot_samples) as f64;

        // Momentary (400 ms linear stereo energy sum: z_L + z_R, NO division by 2)
        let mom_mean_sq = self.momentary_energy_sum / mom_samples;
        let mom_lufs = energy_to_lufs(mom_mean_sq);
        self.lufs_momentary = if mom_lufs.is_finite() {
            (mom_lufs as f32).max(LOUDNESS_SILENCE_FLOOR_LUFS)
        } else {
            LOUDNESS_SILENCE_FLOOR_LUFS
        };

        // Short-Term (3,000 ms linear stereo energy sum: z_L + z_R)
        let st_mean_sq = self.short_term_energy_sum / st_samples;
        let st_lufs = energy_to_lufs(st_mean_sq);
        self.lufs_short_term = if st_lufs.is_finite() {
            (st_lufs as f32).max(LOUDNESS_SILENCE_FLOOR_LUFS)
        } else {
            LOUDNESS_SILENCE_FLOOR_LUFS
        };

        // Every 100 ms once >= 400 ms have elapsed, record a 400 ms gating block for Integrated loudness
        if self.hop_slot_counter >= INTEGRATED_HOP_SLOTS {
            self.hop_slot_counter = 0;
            if self.slots_completed >= MOMENTARY_SLOTS as u64 {
                self.record_gating_block(mom_mean_sq);
            }
        }
    }

    /// Applies ITU-R BS.1770 / EBU R128 two-stage gating (-70 LUFS absolute, -10 LU relative).
    fn record_gating_block(&mut self, block_z: f64) {
        let block_lufs = energy_to_lufs(block_z);
        if !block_lufs.is_finite() || block_lufs <= ABSOLUTE_GATE_LUFS {
            return;
        }

        // Stage 1: Absolute gate (> -70.0 LUFS)
        self.abs_gated_count += 1;
        self.abs_gated_energy_sum += block_z;

        let bin = (((block_lufs - HIST_MIN_LUFS) * (HIST_BINS_PER_LU as f64)).floor() as isize)
            .clamp(0, (HIST_NUM_BINS - 1) as isize) as usize;
        self.gating_histogram[bin].0 += 1;
        self.gating_histogram[bin].1 += block_z;

        // Stage 2: Relative gate (> ungated_lufs - 10.0 LU)
        let abs_mean_z = self.abs_gated_energy_sum / (self.abs_gated_count as f64);
        let gamma_r = energy_to_lufs(abs_mean_z) + RELATIVE_GATE_OFFSET_LU;

        // Start iterating from the first bin whose upper edge exceeds gamma_r
        let start_bin = if gamma_r <= HIST_MIN_LUFS {
            0
        } else {
            (((gamma_r - HIST_MIN_LUFS) * (HIST_BINS_PER_LU as f64)).ceil() as isize)
                .clamp(0, HIST_NUM_BINS as isize) as usize
        };

        let mut rel_count = 0u64;
        let mut rel_energy = 0.0f64;
        for &(c, e) in &self.gating_histogram[start_bin..] {
            rel_count += c;
            rel_energy += e;
        }

        if rel_count > 0 {
            let int_lufs = energy_to_lufs(rel_energy / (rel_count as f64));
            self.lufs_integrated = if int_lufs.is_finite() {
                (int_lufs as f32).max(LOUDNESS_SILENCE_FLOOR_LUFS)
            } else {
                LOUDNESS_SILENCE_FLOOR_LUFS
            };
        }
    }

    /// Evaluates the rolling 2,048-sample Hann-windowed FFT into calibrated 32-band 1/3-octave RMS
    /// levels (`calibrated_spectrum_32`) and applies separate visual display mapping into `spectrum_32`.
    fn run_rolling_fft(&mut self) {
        let mask = SPECTRUM_FFT_SIZE - 1;
        for i in 0..SPECTRUM_FFT_SIZE {
            let sample = self.fft_ring[(self.fft_ring_head + i) & mask];
            self.fft_buffer[i] = Complex::new(sample * self.hanning_window[i], 0.0);
        }

        // Reuse preallocated scratch buffer so FFT never allocates on the audio thread.
        self.fft_planner
            .process_with_scratch(&mut self.fft_buffer, &mut self.fft_scratch);
        self.fft_frames_analyzed += 1;

        let bin_hz = self.sample_rate as f64 / SPECTRUM_FFT_SIZE as f64;
        // Parseval scaling for one-sided positive-frequency power of a real Hann-windowed signal:
        // sum_{k in band} |X[k]|^2 * (2 / (N * sum(w^2))) == exact band RMS^2 power.
        let power_scale = 2.0 / ((SPECTRUM_FFT_SIZE as f64) * self.hanning_sq_sum);
        let half_bins = SPECTRUM_FFT_SIZE / 2;

        for (b, &fc) in ISO_32_CENTER_FREQS.iter().enumerate() {
            let fc_f64 = fc as f64;
            let f_lower = fc_f64 * 0.8908987181403393; // 2^(-1/6)
            let f_upper = fc_f64 * 1.122462048309373; // 2^(+1/6)
            let nyquist = 0.5 * self.sample_rate as f64;

            let calibrated_db = if f_lower >= nyquist {
                -96.0f32
            } else {
                let mut start_bin = (f_lower / bin_hz).ceil() as usize;
                let mut end_bin = (f_upper / bin_hz).floor() as usize + 1;
                if start_bin >= end_bin {
                    let nearest = (fc_f64 / bin_hz).round() as usize;
                    start_bin = nearest.clamp(1, half_bins - 1);
                    end_bin = (start_bin + 1).min(half_bins);
                } else {
                    start_bin = start_bin.clamp(1, half_bins - 1);
                    end_bin = end_bin.clamp(start_bin + 1, half_bins);
                }

                let mut sum_sq = 0.0f64;
                for k in start_bin..end_bin {
                    let c = self.fft_buffer[k];
                    let mag_sq = (c.re as f64) * (c.re as f64) + (c.im as f64) * (c.im as f64);
                    sum_sq += mag_sq;
                }
                let band_power = sum_sq * power_scale;
                if band_power > 1e-10 {
                    (10.0 * band_power.log10()).clamp(-96.0, 6.0) as f32
                } else {
                    -96.0f32
                }
            };

            self.calibrated_spectrum_32[b] = calibrated_db;

            // Separate visual presentation: optional tilt & display smoothing, clamped to [-60, 0] dB
            let tilt_db = if self.visual_tilt_db_per_oct.abs() > 1e-4 {
                self.visual_tilt_db_per_oct * (fc / 1000.0).log2()
            } else {
                0.0
            };
            let display_target = (calibrated_db + tilt_db).clamp(-60.0, 0.0);
            let alpha = self.visual_smoothing.clamp(0.0, 0.95);
            if alpha > 0.0 {
                self.spectrum_32[b] = self.spectrum_32[b] * alpha + display_target * (1.0 - alpha);
            } else {
                self.spectrum_32[b] = display_target;
            }
        }
    }

    /// Fast-path update for sustained digital silence: advances the loudness windows and rolling
    /// FFT buffer with `frames` of zero energy so Momentary/Short-Term decay cleanly while
    /// **preserving** gated Integrated loudness across silent passages.
    #[inline]
    pub fn update_silent_frames(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        self.peak_left_db = -96.0;
        self.peak_right_db = -96.0;
        self.true_peak_db = -96.0;
        self.limiter_gr_db = 0.0;
        self.phase_correlation = 1.0;
        self.crest_factor_db = 0.0;
        self.mid_side_ratio = (1.0, 0.0);
        self.total_samples_processed += frames as u64;

        // Advance loudness timeline by `frames` zero-energy samples (K-filter states decay to zero)
        let mut rem = frames;
        while rem > 0 {
            let need = self.fine_slot_samples - self.cur_slot_samples;
            let take = rem.min(need);
            self.cur_slot_samples += take;
            rem -= take;
            if self.cur_slot_samples >= self.fine_slot_samples {
                let slot_e = self.cur_slot_energy;
                self.cur_slot_energy = 0.0;
                self.cur_slot_samples = 0;
                self.commit_fine_slot(slot_e);
            }
        }

        // Advance rolling FFT ring with zeros (skipped when offloaded to AnalysisWorker)
        if self.defer_spectrum_fft {
            self.calibrated_spectrum_32 = [-96.0; 32];
            self.spectrum_32 = [-60.0; 32];
        } else if frames >= SPECTRUM_FFT_SIZE {
            self.fft_ring.fill(0.0);
            self.fft_ring_head = (self.fft_ring_head + frames) & (SPECTRUM_FFT_SIZE - 1);
            self.fft_hop_accum = (self.fft_hop_accum + frames) % SPECTRUM_HOP_SIZE;
            self.calibrated_spectrum_32 = [-96.0; 32];
            self.spectrum_32 = [-60.0; 32];
        } else {
            let mask = SPECTRUM_FFT_SIZE - 1;
            for _ in 0..frames {
                self.fft_ring[self.fft_ring_head] = 0.0;
                self.fft_ring_head = (self.fft_ring_head + 1) & mask;
                self.fft_hop_accum += 1;
                if self.fft_hop_accum >= SPECTRUM_HOP_SIZE {
                    self.fft_hop_accum -= SPECTRUM_HOP_SIZE;
                    self.run_rolling_fft();
                }
            }
        }
    }

    /// Backwards-compatible silence helper (advances 1,024 silent frames).
    #[inline]
    pub fn update_silent(&mut self) {
        self.update_silent_frames(1024);
    }

    /// Continuously analyzes every stereo sample in `buffer`:
    /// - Peak levels (L/R dBFS), phase correlation, Mid/Side ratio, and crest factor
    /// - Continuous ITU-R BS.1770 K-weighting -> 400 ms Momentary, 3 s Short-Term, and gated Integrated LUFS
    /// - Rolling 2,048-sample fixed-hop (512-sample) calibrated 1/3-octave spectrum
    #[inline]
    pub fn update(&mut self, buffer: &[[f32; 2]]) {
        if buffer.is_empty() {
            return;
        }

        let mut max_l = 0.0f32;
        let mut max_r = 0.0f32;
        let mut sum_dot = 0.0f64;
        let mut sum_l_sq = 0.0f64;
        let mut sum_r_sq = 0.0f64;
        let mut sum_mid_sq = 0.0f64;
        let mut sum_side_sq = 0.0f64;
        let mask = SPECTRUM_FFT_SIZE - 1;

        for frame in buffer.iter() {
            let l = frame[0];
            let r = frame[1];
            let abs_l = l.abs();
            let abs_r = r.abs();
            if abs_l > max_l {
                max_l = abs_l;
            }
            if abs_r > max_r {
                max_r = abs_r;
            }

            let ld = l as f64;
            let rd = r as f64;
            sum_dot += ld * rd;
            sum_l_sq += ld * ld;
            sum_r_sq += rd * rd;
            let mid = (ld + rd) * 0.5;
            let side = (ld - rd) * 0.5;
            sum_mid_sq += mid * mid;
            sum_side_sq += side * side;

            // Continuous ITU-R BS.1770 K-weighting on BOTH channels with linear energy summation (L^2 + R^2)
            let (kl, kr) = self.k_filter.process_frame(ld, rd);
            self.cur_slot_energy += kl * kl + kr * kr;
            self.cur_slot_samples += 1;
            if self.cur_slot_samples >= self.fine_slot_samples {
                let slot_e = self.cur_slot_energy;
                self.cur_slot_energy = 0.0;
                self.cur_slot_samples = 0;
                self.commit_fine_slot(slot_e);
            }

            // Rolling 2,048-sample circular FFT window with exact fixed 512-sample hop
            // (skipped when live visualization FFT is offloaded to AnalysisWorker).
            if !self.defer_spectrum_fft {
                self.fft_ring[self.fft_ring_head] = (l + r) * 0.5;
                self.fft_ring_head = (self.fft_ring_head + 1) & mask;
                self.fft_hop_accum += 1;
                if self.fft_hop_accum >= SPECTRUM_HOP_SIZE {
                    self.fft_hop_accum -= SPECTRUM_HOP_SIZE;
                    self.run_rolling_fft();
                }
            }
        }

        self.total_samples_processed += buffer.len() as u64;

        // 1. Sample Peak levels (dBFS)
        self.peak_left_db = if max_l > 1e-5 {
            20.0 * max_l.log10()
        } else {
            -96.0
        };
        self.peak_right_db = if max_r > 1e-5 {
            20.0 * max_r.log10()
        } else {
            -96.0
        };

        // 2. Normalized Phase Correlation
        let denom = (sum_l_sq * sum_r_sq).sqrt();
        if denom > 1e-12 {
            self.phase_correlation = (sum_dot / denom).clamp(-1.0, 1.0) as f32;
        } else {
            self.phase_correlation = 1.0;
        }

        // 3. Mid / Side Energy Ratio
        let total_ms = sum_mid_sq + sum_side_sq;
        if total_ms > 1e-12 {
            let m_pct = (sum_mid_sq / total_ms).clamp(0.0, 1.0) as f32;
            self.mid_side_ratio = (m_pct, 1.0 - m_pct);
        }

        // 4. Crest Factor: Peak dBFS - RMS dBFS
        let rms = ((sum_l_sq + sum_r_sq) / (buffer.len() as f64 * 2.0)).sqrt() as f32;
        let peak = max_l.max(max_r);
        if rms > 1e-5 && peak > 1e-5 {
            self.crest_factor_db = (20.0 * (peak / rms).log10()).clamp(0.0, 30.0);
        } else {
            self.crest_factor_db = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_telemetry_peak_and_phase() {
        let mut telemetry = TelemetryEngine::new(48000.0);
        // Feed 0.5 seconds (> 400 ms BS.1770 momentary window) of -3 dBFS stereo 1 kHz sine
        let n_samples = 24_000;
        let mut sine_stereo = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f64 / 48000.0;
            let s = (std::f64::consts::FRAC_1_SQRT_2
                * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()) as f32;
            sine_stereo.push([s, s]);
        }

        telemetry.update(&sine_stereo);

        assert!((telemetry.peak_left_db - (-3.01)).abs() < 0.1);
        assert!((telemetry.phase_correlation - 1.0).abs() < 1e-3);
        // Stereo 1 kHz sine with -3.01 dBFS peak -> ~ -3.01 LUFS
        assert!(
            (telemetry.lufs_momentary - (-3.01)).abs() < 0.15,
            "Expected ~-3.01 LUFS, got {}",
            telemetry.lufs_momentary
        );
    }

    #[test]
    fn test_stereo_1khz_minus20_dbfs_measures_minus20_lufs() {
        // Plan baseline bug: previously measured ~ -23 LUFS instead of -20.0 LUFS
        let mut telemetry = TelemetryEngine::new(48000.0);
        let n_samples = 48000 * 4; // 4 seconds for M, S, and I to settle completely
        let amp = 0.1f64; // -20.0 dBFS peak
        let audio: Vec<[f32; 2]> = (0..n_samples)
            .map(|i| {
                let t = i as f64 / 48000.0;
                let s = (amp * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()) as f32;
                [s, s]
            })
            .collect();

        for chunk in audio.chunks(128) {
            telemetry.update(chunk);
        }

        assert!(
            (telemetry.lufs_momentary - (-20.0)).abs() < 0.1,
            "Momentary LUFS must be -20.0 +/- 0.1, got {:.3}",
            telemetry.lufs_momentary
        );
        assert!(
            (telemetry.lufs_short_term - (-20.0)).abs() < 0.1,
            "Short-term LUFS must be -20.0 +/- 0.1, got {:.3}",
            telemetry.lufs_short_term
        );
        assert!(
            (telemetry.lufs_integrated - (-20.0)).abs() < 0.1,
            "Integrated LUFS must be -20.0 +/- 0.1, got {:.3}",
            telemetry.lufs_integrated
        );
    }

    #[test]
    fn test_spectrum_32_frequency_coverage() {
        let mut telemetry = TelemetryEngine::new(48000.0);
        let n_samples = 2048;

        // 1. Test 1000 Hz tone excitation (Band index 17)
        let mut sine_1k = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f32 / 48000.0;
            let s = 0.5 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
            sine_1k.push([s, s]);
        }
        telemetry.update(&sine_1k);
        assert!(
            telemetry.spectrum_32[17] > -20.0,
            "1 kHz band must be active, got {}",
            telemetry.spectrum_32[17]
        );

        // 2. Test 10,000 Hz tone excitation (Band index 27)
        telemetry.reset_spectrum();
        let mut sine_10k = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f32 / 48000.0;
            let s = 0.5 * (2.0 * std::f32::consts::PI * 10000.0 * t).sin();
            sine_10k.push([s, s]);
        }
        telemetry.update(&sine_10k);
        assert!(
            telemetry.spectrum_32[27] > -20.0,
            "10 kHz band must be active, got {}",
            telemetry.spectrum_32[27]
        );

        // 3. Test 100 Hz tone excitation (Band index 7)
        telemetry.reset_spectrum();
        let mut sine_100 = Vec::with_capacity(n_samples);
        for i in 0..n_samples {
            let t = i as f32 / 48000.0;
            let s = 0.5 * (2.0 * std::f32::consts::PI * 100.0 * t).sin();
            sine_100.push([s, s]);
        }
        telemetry.update(&sine_100);
        assert!(
            telemetry.spectrum_32[7] > -20.0,
            "100 Hz band must be active, got {}",
            telemetry.spectrum_32[7]
        );
    }

    #[test]
    fn test_rolling_spectrum_identical_across_block_sizes_64_to_2048() {
        let total = 4096usize;
        let audio: Vec<[f32; 2]> = (0..total)
            .map(|i| {
                let t = i as f64 / 48000.0;
                let s = (0.5 * (2.0 * std::f64::consts::PI * 1000.0 * t).sin()) as f32;
                [s, s]
            })
            .collect();

        let mut ref_eng = TelemetryEngine::new(48000.0);
        for chunk in audio.chunks(2048) {
            ref_eng.update(chunk);
        }
        let ref_spec = ref_eng.calibrated_spectrum_32;

        // 0.5 amplitude sine = -6.02 dBFS peak = -9.03 dBFS RMS
        assert!(
            (ref_spec[17] - (-9.03)).abs() < 0.3,
            "Calibrated 1 kHz RMS should be ~-9.03 dBFS, got {:.2}",
            ref_spec[17]
        );

        for &block in &[64usize, 128, 256, 512, 1024, 2048] {
            let mut eng = TelemetryEngine::new(48000.0);
            for chunk in audio.chunks(block) {
                eng.update(chunk);
            }
            for b in 0..32 {
                assert!(
                    (eng.calibrated_spectrum_32[b] - ref_spec[b]).abs() < 1e-4,
                    "Block size {} band {} differed: {} vs {}",
                    block,
                    b,
                    eng.calibrated_spectrum_32[b],
                    ref_spec[b]
                );
            }
        }
    }
}
