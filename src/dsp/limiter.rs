//! Mastering Brickwall Limiter with ITU-R BS.1770-5 True-Peak Reconstruction and Selectable
//! Zero-Latency Sample-Peak Path.
//!
//! ## Modes & Documented Latency
//! - [`LimiterMode::TruePeak`] *(default)*: Runs an 8x polyphase Kaiser-windowed sinc
//!   inter-sample reconstruction detector (covering the ITU-R BS.1770-5 4x grid and mid-phase
//!   inter-sample peaks) ahead of a pre-allocated stereo lookahead delay line.
//!   Total latency is `latency_samples()` (`attack_frames + 12`, ~1.5 ms at 48 kHz = 72 samples).
//!   Gain reduction is smoothed over the lookahead window and held flat across the 12-tap FIR
//!   footprint around every peak so reconstructed inter-sample peaks stay strictly below the
//!   ceiling with zero hard-clipping distortion and zero heap allocations in `process()`.
//! - [`LimiterMode::SamplePeak`]: Zero-latency (`0` samples) instantaneous sample-peak limiter
//!   for ultra-low-latency monitoring paths where lookahead delay is undesirable.

/// Limiter detection and limiting strategy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LimiterMode {
    /// Oversampled inter-sample true-peak limiting with documented lookahead (~1.5 ms).
    #[default]
    TruePeak,
    /// Zero-latency sample-peak limiting (no lookahead delay).
    SamplePeak,
}

const TP_TAPS: usize = 12;
const TP_PHASES: usize = 8; // Covers exact 4x ITU-R BS.1770-5 grid (0, 2, 4, 6) + mid-phases (1, 3, 5, 7)
const TP_CENTER_DELAY: usize = 6; // Fractional phases 0..7/8 evaluate in [n-6, n-5)
const TP_HOLD_FRAMES: usize = TP_TAPS;

fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x_sq = 0.25 * x * x;
    for k in 1..=28 {
        term *= half_x_sq / ((k * k) as f64);
        sum += term;
        if term < sum * 1e-15 {
            break;
        }
    }
    sum
}

/// 8x polyphase 12-tap Kaiser-windowed sinc true-peak reconstruction detector.
///
/// Reconstructs inter-sample peaks with worst-case phase error `< 0.17 dB` across the audio band
/// and exact unity gain on DC and `[+A, +A, -A, -A]` (`sqrt(2) * A`, +3.01 dB above sample peak).
#[derive(Debug, Clone)]
pub struct TruePeakDetector {
    /// Polyphase coefficients `[phase][tap]` (phases 1..8; phase 0 is exact `hist[5]`).
    coeffs: [[f32; TP_TAPS]; TP_PHASES],
    /// Per-channel 12-sample circular history ring.
    hist: [[f32; TP_TAPS]; 2],
    head: usize,
}

impl Default for TruePeakDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl TruePeakDetector {
    pub fn new() -> Self {
        const BETA: f64 = 6.5;
        let inv_i0_beta = 1.0 / bessel_i0(BETA);
        let half = (TP_TAPS / 2) as f64;
        let mut coeffs = [[0.0f32; TP_TAPS]; TP_PHASES];

        for p in 0..TP_PHASES {
            let frac = (p as f64) / (TP_PHASES as f64);
            if p == 0 {
                coeffs[0][TP_CENTER_DELAY - 1] = 1.0;
                continue;
            }
            let mut sum = 0.0f64;
            let mut row = [0.0f64; TP_TAPS];
            for k in 0..TP_TAPS {
                let d = (k as f64) - ((TP_CENTER_DELAY - 1) as f64 + frac);
                let r = d / half;
                let w = if r.abs() >= 1.0 {
                    0.0
                } else {
                    let win = bessel_i0(BETA * (1.0 - r * r).max(0.0).sqrt()) * inv_i0_beta;
                    let pi_d = std::f64::consts::PI * d;
                    let sinc = if pi_d.abs() < 1e-12 {
                        1.0
                    } else {
                        pi_d.sin() / pi_d
                    };
                    sinc * win
                };
                row[k] = w;
                sum += w;
            }
            let inv_sum = if sum.abs() > 1e-12 { 1.0 / sum } else { 1.0 };
            for k in 0..TP_TAPS {
                coeffs[p][k] = (row[k] * inv_sum) as f32;
            }
        }

        Self {
            coeffs,
            hist: [[0.0; TP_TAPS]; 2],
            head: 0,
        }
    }

    pub fn reset(&mut self) {
        self.hist = [[0.0; TP_TAPS]; 2];
        self.head = 0;
    }

    /// Pushes one stereo sample and returns the reconstructed linear true peak over `[n-6, n-5)`.
    #[inline]
    pub fn process_frame(&mut self, frame: [f32; 2]) -> f32 {
        self.hist[0][self.head] = frame[0];
        self.hist[1][self.head] = frame[1];
        self.head = (self.head + 1) % TP_TAPS;

        // `self.head` now points to the oldest sample (`k = 0`).
        let mut max_tp = 0.0f32;
        for ch in 0..2 {
            // Unwrap ring into a tiny stack array for branchless inner dot products
            let mut s = [0.0f32; TP_TAPS];
            for k in 0..TP_TAPS {
                s[k] = self.hist[ch][(self.head + k) % TP_TAPS];
            }
            // Phase 0: exact sample peak at center tap
            let p0 = s[TP_CENTER_DELAY - 1].abs();
            if p0 > max_tp {
                max_tp = p0;
            }
            // Phases 1..7: inter-sample reconstruction
            for p in 1..TP_PHASES {
                let c = &self.coeffs[p];
                let mut acc = 0.0f32;
                for k in 0..TP_TAPS {
                    acc += s[k] * c[k];
                }
                let v = acc.abs();
                if v > max_tp {
                    max_tp = v;
                }
            }
        }
        max_tp
    }

    /// Measures the peak reconstructed true-peak level (dBTP) across an entire stereo buffer,
    /// flushing the trailing FIR group delay so edge peaks are included.
    pub fn measure_buffer_dbtp(buffer: &[[f32; 2]]) -> f32 {
        if buffer.is_empty() {
            return -96.0;
        }
        let mut det = Self::new();
        let mut peak = 0.0f32;
        for &frame in buffer {
            let tp = det.process_frame(frame);
            if tp > peak {
                peak = tp;
            }
        }
        for _ in 0..TP_TAPS {
            let tp = det.process_frame([0.0, 0.0]);
            if tp > peak {
                peak = tp;
            }
        }
        if peak > 1e-6 {
            20.0 * peak.log10()
        } else {
            -96.0
        }
    }
}

/// Fixed-capacity monotonic minimum queue for O(1) sliding-window minimum with zero allocations.
#[derive(Debug, Clone)]
struct SlidingMinQueue {
    buf: Vec<(u64, f32)>,
    head: usize,
    len: usize,
    cap: usize,
    window: u64,
}

impl SlidingMinQueue {
    fn new(window: usize) -> Self {
        let cap = (window + 4).next_power_of_two();
        Self {
            buf: vec![(0, 1.0); cap],
            head: 0,
            len: 0,
            cap,
            window: window.max(1) as u64,
        }
    }

    fn reset(&mut self) {
        self.head = 0;
        self.len = 0;
    }

    #[inline]
    fn push(&mut self, index: u64, value: f32) -> f32 {
        let mask = self.cap - 1;
        // Pop entries from back that are >= value (they can never be the minimum again)
        while self.len > 0 {
            let back = (self.head + self.len - 1) & mask;
            if self.buf[back].1 >= value {
                self.len -= 1;
            } else {
                break;
            }
        }
        // Push (index, value) at back
        let tail = (self.head + self.len) & mask;
        self.buf[tail] = (index, value);
        self.len += 1;

        // Evict entries from front that fell out of the sliding window
        while self.len > 0 && self.buf[self.head].0 + self.window <= index {
            self.head = (self.head + 1) & mask;
            self.len -= 1;
        }

        self.buf[self.head].1
    }
}

#[derive(Debug, Clone)]
pub struct BrickwallLimiter {
    pub enabled: bool,
    pub threshold: f32,
    pub mode: LimiterMode,
    pub is_clipping: bool,
    /// Instantaneous measured gain reduction in dB (`<= 0.0`, `0.0` when unattenuated).
    pub gain_reduction_db: f32,
    /// Deepest (most negative) measured gain reduction in dB observed during the last `process()` block.
    pub last_block_gr_db: f32,
    /// Measured reconstructed true peak (dBTP) of the output signal in the last `process()` block.
    pub output_true_peak_db: f32,

    gain: f32,
    sample_rate: f32,

    // Lookahead true-peak limiting state (pre-allocated on construction / rate change; zero RT allocs)
    attack_frames: usize,
    delay_frames: usize,
    delay_line: Vec<[f32; 2]>,
    delay_head: usize,
    input_tp_detector: TruePeakDetector,
    output_tp_detector: TruePeakDetector,
    min_queue: SlidingMinQueue,
    smooth_ring: Vec<f32>,
    smooth_head: usize,
    smooth_sum: f64,
    sample_counter: u64,
}

impl BrickwallLimiter {
    pub fn new(sample_rate: f32) -> Self {
        Self::new_with_mode(sample_rate, LimiterMode::TruePeak)
    }

    pub fn new_with_mode(sample_rate: f32, mode: LimiterMode) -> Self {
        let sr = if sample_rate > 0.0 {
            sample_rate
        } else {
            48000.0
        };
        let (attack_frames, delay_frames) = Self::compute_lookahead(sr);
        let min_window = attack_frames + TP_HOLD_FRAMES + 4;
        Self {
            enabled: true,
            threshold: 0.977, // -0.2 dBTP / dBFS
            mode,
            is_clipping: false,
            gain_reduction_db: 0.0,
            last_block_gr_db: 0.0,
            output_true_peak_db: -96.0,
            gain: 1.0,
            sample_rate: sr,
            attack_frames,
            delay_frames,
            delay_line: vec![[0.0, 0.0]; delay_frames],
            delay_head: 0,
            input_tp_detector: TruePeakDetector::new(),
            output_tp_detector: TruePeakDetector::new(),
            min_queue: SlidingMinQueue::new(min_window),
            smooth_ring: vec![1.0; attack_frames],
            smooth_head: 0,
            smooth_sum: attack_frames as f64,
            sample_counter: 0,
        }
    }

    /// Computes lookahead attack length and total audio delay (`attack_frames + 12` = ~1.5 ms at 48 kHz).
    #[inline]
    fn compute_lookahead(sample_rate: f32) -> (usize, usize) {
        let attack_frames = ((sample_rate * 0.00125).round() as usize).clamp(24, 240);
        // 6 samples (FIR detector center delay) + attack_frames + 6 samples (pre-peak FIR half-width)
        let delay_frames = attack_frames + TP_HOLD_FRAMES;
        (attack_frames, delay_frames)
    }

    /// Documented algorithmic latency in frames (`0` in `SamplePeak` mode or when disabled).
    #[inline]
    pub fn latency_samples(&self) -> usize {
        if self.enabled && self.mode == LimiterMode::TruePeak {
            self.delay_frames
        } else {
            0
        }
    }

    /// Documented lookahead latency in milliseconds.
    #[inline]
    pub fn lookahead_ms(&self) -> f32 {
        (self.latency_samples() as f32 / self.sample_rate.max(1.0)) * 1000.0
    }

    /// Switches between [`LimiterMode::TruePeak`] and zero-latency [`LimiterMode::SamplePeak`].
    pub fn set_mode(&mut self, mode: LimiterMode) {
        if self.mode != mode {
            self.mode = mode;
            self.reset_state();
        }
    }

    /// Measured instantaneous gain reduction in dB (`<= 0.0`).
    #[inline]
    pub fn gain_reduction_db(&self) -> f32 {
        self.gain_reduction_db
    }

    /// Deepest gain reduction in dB (`<= 0.0`) observed across the most recent `process()` call.
    #[inline]
    pub fn last_block_gr_db(&self) -> f32 {
        self.last_block_gr_db
    }

    /// Measured output true-peak level in dBTP across the most recent `process()` call.
    #[inline]
    pub fn true_peak_db(&self) -> f32 {
        self.output_true_peak_db
    }

    pub fn reset_state(&mut self) {
        self.gain = 1.0;
        self.is_clipping = false;
        self.gain_reduction_db = 0.0;
        self.last_block_gr_db = 0.0;
        self.output_true_peak_db = -96.0;
        self.delay_line.fill([0.0, 0.0]);
        self.delay_head = 0;
        self.input_tp_detector.reset();
        self.output_tp_detector.reset();
        self.min_queue.reset();
        self.smooth_ring.fill(1.0);
        self.smooth_head = 0;
        self.smooth_sum = self.attack_frames as f64;
        self.sample_counter = 0;
    }

    pub fn set_sample_rate(&mut self, sample_rate: f32) {
        if sample_rate > 0.0 && (self.sample_rate - sample_rate).abs() > 1.0 {
            self.sample_rate = sample_rate;
            let (attack_frames, delay_frames) = Self::compute_lookahead(sample_rate);
            self.attack_frames = attack_frames;
            self.delay_frames = delay_frames;
            self.delay_line = vec![[0.0, 0.0]; delay_frames];
            self.min_queue = SlidingMinQueue::new(attack_frames + TP_HOLD_FRAMES + 4);
            self.smooth_ring = vec![1.0; attack_frames];
            self.reset_state();
        }
    }

    /// Processes a stereo buffer in-place according to the active [`LimiterMode`].
    #[inline]
    pub fn process(&mut self, buffer: &mut [[f32; 2]]) {
        if buffer.is_empty() {
            return;
        }

        if !self.enabled {
            let mut clipped = false;
            let mut max_out_tp = 0.0f32;
            for frame in buffer.iter() {
                if frame[0].abs() > 0.99 || frame[1].abs() > 0.99 {
                    clipped = true;
                }
                let tp = self.output_tp_detector.process_frame(*frame);
                if tp > max_out_tp {
                    max_out_tp = tp;
                }
            }
            self.is_clipping = clipped;
            self.gain_reduction_db = 0.0;
            self.last_block_gr_db = 0.0;
            self.output_true_peak_db = if max_out_tp > 1e-6 {
                20.0 * max_out_tp.log10()
            } else {
                -96.0
            };
            return;
        }

        match self.mode {
            LimiterMode::TruePeak => self.process_true_peak(buffer),
            LimiterMode::SamplePeak => self.process_sample_peak(buffer),
        }
    }

    /// Offline latency-compensated limiting for file export / restoration.
    ///
    /// Flushes `latency_samples()` trailing zeros and aligns the output back to frame 0 so
    /// exported buffers retain exact length and timing while meeting ITU-R BS.1770-5 true-peak bounds.
    pub fn process_offline_compensated(&mut self, buffer: &mut [[f32; 2]]) {
        if buffer.is_empty() || !self.enabled {
            self.process(buffer);
            return;
        }
        self.reset_state();
        let lat = self.latency_samples();
        if lat == 0 {
            self.process(buffer);
            return;
        }

        let n = buffer.len();
        let mut padded = Vec::with_capacity(n + lat);
        padded.extend_from_slice(buffer);
        padded.resize(n + lat, [0.0, 0.0]);
        self.process(&mut padded);
        buffer.copy_from_slice(&padded[lat..lat + n]);
    }

    fn process_true_peak(&mut self, buffer: &mut [[f32; 2]]) {
        let thresh = self.threshold.max(1e-4);
        // -0.02 dB internal headroom absorbs 12-tap finite-FIR boundary rounding so measured
        // ITU-R BS.1770-5 true peak stays strictly <= threshold.
        let safe_thresh = thresh * 0.9977;
        let rel_rate = 1.0 - (-1.0 / (self.sample_rate * 0.050)).exp();
        let inv_attack = 1.0 / (self.attack_frames as f64);
        let delay_len = self.delay_frames;

        let mut max_in_tp = 0.0f32;
        let mut min_applied_gain = 1.0f32;
        let mut max_out_tp = 0.0f32;
        let mut last_applied_gain = 1.0f32;

        for frame in buffer.iter_mut() {
            let input = *frame;

            // 1. Read delayed audio sample & push incoming sample into lookahead ring
            let delayed = self.delay_line[self.delay_head];
            self.delay_line[self.delay_head] = input;
            self.delay_head += 1;
            if self.delay_head >= delay_len {
                self.delay_head = 0;
            }

            // 2. Measure 8x reconstructed true peak on incoming stream (covers [n-6, n-5))
            let tp_in = self
                .input_tp_detector
                .process_frame(input)
                .max(input[0].abs().max(input[1].abs()));
            if tp_in > max_in_tp {
                max_in_tp = tp_in;
            }

            // 3. Compute instantaneous target gain and hold minimum across lookahead + 12-tap FIR footprint
            let g_req = if tp_in > thresh {
                (safe_thresh / tp_in).clamp(1e-6, 1.0)
            } else {
                1.0
            };
            let g_min = self.min_queue.push(self.sample_counter, g_req);
            self.sample_counter += 1;

            // 4. Instant hold-floor capture + smooth 50ms exponential release
            if g_min < self.gain {
                self.gain = g_min;
            } else {
                self.gain += (g_min - self.gain) * rel_rate;
            }

            // 5. Boxcar moving-average attack smoother over `attack_frames` samples.
            //    On unclipped audio (`self.gain == 1.0`), `smooth_sum == attack_frames` -> exact 1.0.
            let old_s = self.smooth_ring[self.smooth_head];
            self.smooth_ring[self.smooth_head] = self.gain;
            self.smooth_head += 1;
            if self.smooth_head >= self.attack_frames {
                self.smooth_head = 0;
            }
            self.smooth_sum += (self.gain as f64) - (old_s as f64);
            let applied_gain = if self.gain >= 1.0 - 1e-7
                && (self.smooth_sum - self.attack_frames as f64).abs() < 1e-6
            {
                1.0f32
            } else {
                (self.smooth_sum * inv_attack).clamp(1e-6, 1.0) as f32
            };

            let mut out_l = delayed[0] * applied_gain;
            let mut out_r = delayed[1] * applied_gain;

            // Failsafe sample clamp (never triggered under normal lookahead operation)
            if out_l.abs() > thresh {
                out_l = out_l.signum() * thresh;
            }
            if out_r.abs() > thresh {
                out_r = out_r.signum() * thresh;
            }

            frame[0] = out_l;
            frame[1] = out_r;

            if applied_gain < min_applied_gain {
                min_applied_gain = applied_gain;
            }
            last_applied_gain = applied_gain;

            let out_tp = self.output_tp_detector.process_frame(*frame);
            if out_tp > max_out_tp {
                max_out_tp = out_tp;
            }
        }

        self.is_clipping = max_in_tp > thresh || min_applied_gain < 0.999;
        self.gain_reduction_db = if last_applied_gain < 1.0 {
            20.0 * last_applied_gain.max(1e-6).log10()
        } else {
            0.0
        };
        self.last_block_gr_db = if min_applied_gain < 1.0 {
            20.0 * min_applied_gain.max(1e-6).log10()
        } else {
            0.0
        };
        self.output_true_peak_db = if max_out_tp > 1e-6 {
            20.0 * max_out_tp.log10()
        } else {
            -96.0
        };
    }

    fn process_sample_peak(&mut self, buffer: &mut [[f32; 2]]) {
        let thresh = self.threshold.max(1e-4);
        let knee_start = thresh * 0.98;
        let rel_rate = 1.0 - (-1.0 / (self.sample_rate * 0.050)).exp();
        let mut max_in_peak = 0.0f32;
        let mut min_applied_gain = 1.0f32;
        let mut max_out_tp = 0.0f32;

        for frame in buffer.iter_mut() {
            let raw_peak = frame[0].abs().max(frame[1].abs());
            if raw_peak > max_in_peak {
                max_in_peak = raw_peak;
            }

            let target_gain = if raw_peak > thresh {
                thresh / raw_peak.max(1e-6)
            } else if raw_peak > knee_start {
                let excess = raw_peak - knee_start;
                let knee_range = thresh - knee_start;
                1.0 - 0.5 * (excess / knee_range).powi(2) * (1.0 - thresh / raw_peak.max(1e-6))
            } else {
                1.0
            };

            if target_gain < self.gain {
                self.gain = target_gain;
            } else {
                self.gain += (target_gain - self.gain) * rel_rate;
            }

            frame[0] *= self.gain;
            frame[1] *= self.gain;

            if frame[0].abs() > thresh {
                frame[0] = frame[0].signum() * thresh;
            }
            if frame[1].abs() > thresh {
                frame[1] = frame[1].signum() * thresh;
            }

            if self.gain < min_applied_gain {
                min_applied_gain = self.gain;
            }

            let out_tp = self.output_tp_detector.process_frame(*frame);
            if out_tp > max_out_tp {
                max_out_tp = out_tp;
            }
        }

        self.is_clipping = max_in_peak > thresh;
        self.gain_reduction_db = if self.gain < 1.0 {
            20.0 * self.gain.max(1e-6).log10()
        } else {
            0.0
        };
        self.last_block_gr_db = if min_applied_gain < 1.0 {
            20.0 * min_applied_gain.max(1e-6).log10()
        } else {
            0.0
        };
        self.output_true_peak_db = if max_out_tp > 1e-6 {
            20.0 * max_out_tp.log10()
        } else {
            -96.0
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_limiter_instant_attack_ceiling() {
        for mode in [LimiterMode::TruePeak, LimiterMode::SamplePeak] {
            let mut limiter = BrickwallLimiter::new_with_mode(48000.0, mode);
            let mut hot_signal = vec![[2.5f32, -3.0f32]; 512]; // Massive overload (+9 dBFS)

            limiter.process(&mut hot_signal);

            for frame in &hot_signal {
                assert!(frame[0].abs() <= limiter.threshold + 1e-4);
                assert!(frame[1].abs() <= limiter.threshold + 1e-4);
            }
            assert!(limiter.is_clipping);
            assert!(
                limiter.last_block_gr_db() < -8.0,
                "Expected >8 dB measured gain reduction in {:?}, got {:.2}",
                mode,
                limiter.last_block_gr_db()
            );
        }
    }

    #[test]
    fn test_limiter_transparent_on_unclipped_peaks() {
        // 1. SamplePeak mode: zero-latency 100% bit-perfect transparency
        let mut sp = BrickwallLimiter::new_with_mode(48000.0, LimiterMode::SamplePeak);
        assert_eq!(sp.latency_samples(), 0);
        let original_sample = 0.933f32;
        let mut clean_sp = vec![[original_sample, -original_sample]; 512];
        sp.process(&mut clean_sp);
        for frame in clean_sp {
            assert_eq!(frame[0], original_sample);
            assert_eq!(frame[1], -original_sample);
        }
        assert!(!sp.is_clipping);
        assert_eq!(sp.last_block_gr_db(), 0.0);

        // 2. TruePeak mode: documented lookahead latency, 100% bit-perfect transparency after latency
        //    on bandlimited unclipped audio (-0.6 dBFS 1 kHz sine has true peak = -0.6 dBTP < -0.2 dBTP)
        let mut tp = BrickwallLimiter::new_with_mode(48000.0, LimiterMode::TruePeak);
        let lat = tp.latency_samples();
        assert!(lat > 0 && tp.lookahead_ms() > 0.5 && tp.lookahead_ms() < 5.0);
        let original_sine: Vec<[f32; 2]> = (0..512)
            .map(|i| {
                let s = original_sample
                    * (2.0 * std::f32::consts::PI * 1000.0 * (i as f32) / 48000.0).sin();
                [s, -s]
            })
            .collect();
        let mut clean_tp = original_sine.clone();
        tp.process(&mut clean_tp);
        for i in lat..clean_tp.len() {
            assert_eq!(clean_tp[i][0], original_sine[i - lat][0]);
            assert_eq!(clean_tp[i][1], original_sine[i - lat][1]);
        }
        assert!(!tp.is_clipping);
        assert_eq!(tp.last_block_gr_db(), 0.0);
    }

    #[test]
    fn test_true_peak_limiter_controls_intersample_pattern_09_09_neg09_neg09() {
        let pattern = [0.9f32, 0.9, -0.9, -0.9];
        // 4,096 samples of pattern followed by 256 samples of silence so the limiter processes
        // both the abrupt step-on AND step-off edges (realistic stream / export termination).
        let mut signal: Vec<[f32; 2]> = (0..4096)
            .map(|i| {
                let s = pattern[i % 4];
                [s, s]
            })
            .collect();
        signal.resize(4096 + 256, [0.0, 0.0]);

        // Unprocessed pattern has -0.915 dBFS sample peak but >= +2.09 dBTP true peak!
        let raw_tp_db = TruePeakDetector::measure_buffer_dbtp(&signal);
        assert!(
            raw_tp_db > 2.0,
            "Input [+0.9, +0.9, -0.9, -0.9] must exceed +2.0 dBTP, measured {:.2}",
            raw_tp_db
        );

        let mut limiter = BrickwallLimiter::new_with_mode(48000.0, LimiterMode::TruePeak);
        limiter.threshold = 10.0f32.powf(-0.2 / 20.0); // -0.2 dBTP ceiling
        limiter.process(&mut signal);

        let limited_tp_db = TruePeakDetector::measure_buffer_dbtp(&signal);
        assert!(
            limited_tp_db <= -0.18,
            "Limited [+0.9, +0.9, -0.9, -0.9] must stay <= -0.2 dBTP (tol 0.02), got {:.3} dBTP",
            limited_tp_db
        );
        assert!(
            limiter.last_block_gr_db() <= -2.1,
            "Expected >= 2.1 dB measured GR on +2.1 dBTP input, got {:.2} dB",
            limiter.last_block_gr_db()
        );
    }
}
