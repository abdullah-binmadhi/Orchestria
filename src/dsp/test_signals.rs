//! Deterministic calibrated test signal generator used by the audio callback and offline accuracy tests.
//!
//! - `Sine1k`: Exact 1,000 Hz stereo sine at amplitude `0.4` (`-7.9588 dBFS` ≈ `-7.96 dBFS` before processing)
//!   with continuous double-precision phase accumulation.
//! - `FrequencySweep`: 20 Hz – 20 kHz logarithmic sweep over 2.0 s with instantaneous frequency
//!   integrated into continuous phase (`phi[n] = phi[n-1] + 2*pi*f(u)/fs`), amplitude `0.35` (`-9.12 dBFS`).
//! - `AcousticHarmonics`: Multi-octave chord (55 Hz – 12 kHz) with continuous phase.
//! - `PinkNoise`: Deterministic Paul Kellet / Gardner pink-filtered white noise.

use super::streamer::TestToneMode;

/// Reference amplitude of `TestToneMode::Sine1k` (`20 * log10(0.4) = -7.9588 dBFS`).
pub const SINE_1K_AMPLITUDE: f64 = 0.4;
/// Exact dBFS peak level of `TestToneMode::Sine1k` before processing (`-7.9588 dBFS`).
pub const SINE_1K_DBFS: f64 = -7.958800173440752;

/// Logarithmic sweep endpoints and cycle duration.
pub const SWEEP_START_HZ: f64 = 20.0;
pub const SWEEP_END_HZ: f64 = 20_000.0;
pub const SWEEP_DURATION_SECS: f64 = 2.0;
pub const SWEEP_AMPLITUDE: f64 = 0.35;

/// Stateful, continuous-phase stereo test signal generator.
#[derive(Debug, Clone)]
pub struct TestSignalGenerator {
    sample_rate: f64,
    sample_idx: u64,
    sine_phase: f64,
    sweep_phase: f64,
    harm_phases: [f64; 5],
    b0: f32,
    b1: f32,
    b2: f32,
    seed: u64,
}

impl TestSignalGenerator {
    pub fn new(sample_rate: f64) -> Self {
        Self {
            sample_rate: sample_rate.max(8000.0),
            sample_idx: 0,
            sine_phase: 0.0,
            sweep_phase: 0.0,
            harm_phases: [0.0; 5],
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            seed: 987654321,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: f64) {
        if sample_rate > 0.0 {
            self.sample_rate = sample_rate;
        }
    }

    pub fn reset(&mut self) {
        self.sample_idx = 0;
        self.sine_phase = 0.0;
        self.sweep_phase = 0.0;
        self.harm_phases = [0.0; 5];
        self.b0 = 0.0;
        self.b1 = 0.0;
        self.b2 = 0.0;
        self.seed = 987654321;
    }

    /// Returns the instantaneous sweep frequency (Hz) at `sweep_pos_secs` inside `[0.0, SWEEP_DURATION_SECS)`.
    #[inline]
    pub fn sweep_frequency_at(sweep_pos_secs: f64, sample_rate: f64) -> f64 {
        let u = (sweep_pos_secs / SWEEP_DURATION_SECS).clamp(0.0, 1.0);
        let max_end = SWEEP_END_HZ.min(0.47 * sample_rate.max(8000.0));
        SWEEP_START_HZ * (max_end / SWEEP_START_HZ).powf(u)
    }

    /// Generates the next stereo sample `(left, right)` for `mode` with continuous phase.
    #[inline]
    pub fn next_frame(&mut self, mode: TestToneMode) -> [f32; 2] {
        let sr = self.sample_rate;
        let tau = std::f64::consts::TAU;
        let out = match mode {
            TestToneMode::AcousticHarmonics => {
                const FREQS: [f64; 5] = [55.0, 220.0, 880.0, 3520.0, 12000.0];
                let sub = 0.35 * self.harm_phases[0].sin();
                let mid = 0.25 * self.harm_phases[1].sin();
                let pres = 0.18 * self.harm_phases[2].sin();
                let air = 0.12 * self.harm_phases[3].sin();
                let sheen = 0.06 * self.harm_phases[4].sin();
                for k in 0..5 {
                    self.harm_phases[k] = (self.harm_phases[k] + tau * FREQS[k] / sr) % tau;
                }
                let mono = sub + mid + pres + air + sheen;
                [
                    (mono * 0.7) as f32,
                    ((mono + 0.15 * air - 0.15 * pres) * 0.7) as f32,
                ]
            }
            TestToneMode::PinkNoise => {
                self.seed = self.seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let white = ((self.seed >> 32) as f32 / (u32::MAX as f32)) * 2.0 - 1.0;
                self.b0 = 0.99886 * self.b0 + white * 0.0555179;
                self.b1 = 0.99332 * self.b1 + white * 0.0750759;
                self.b2 = 0.96900 * self.b2 + white * 0.1538520;
                let pink = (self.b0 + self.b1 + self.b2 + white * 0.5362) * 0.12;
                [pink, pink]
            }
            TestToneMode::Sine1k => {
                let s = (SINE_1K_AMPLITUDE * self.sine_phase.sin()) as f32;
                self.sine_phase = (self.sine_phase + tau * 1000.0 / sr) % tau;
                [s, s]
            }
            TestToneMode::FrequencySweep => {
                let cycle_samples = (SWEEP_DURATION_SECS * sr).round().max(1.0) as u64;
                let pos_in_cycle = (self.sample_idx % cycle_samples) as f64 / sr;
                let inst_freq = Self::sweep_frequency_at(pos_in_cycle, sr);
                let s = (SWEEP_AMPLITUDE * self.sweep_phase.sin()) as f32;
                self.sweep_phase = (self.sweep_phase + tau * inst_freq / sr) % tau;
                [s, s]
            }
        };
        self.sample_idx = self.sample_idx.wrapping_add(1);
        out
    }

    /// Generates `len` stereo frames into a newly allocated buffer (for offline tests & analysis).
    pub fn generate(&mut self, mode: TestToneMode, len: usize) -> Vec<[f32; 2]> {
        let mut out = Vec::with_capacity(len);
        for _ in 0..len {
            out.push(self.next_frame(mode));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sine_1k_amplitude_and_frequency() {
        let sr = 48_000.0;
        let mut gen = TestSignalGenerator::new(sr);
        let buf = gen.generate(TestToneMode::Sine1k, 48_000);

        let peak = buf
            .iter()
            .fold(0.0f64, |acc, f| acc.max((f[0] as f64).abs()));
        let peak_db = 20.0 * peak.log10();
        assert!(
            (peak_db - (-7.96)).abs() < 0.02,
            "Sine1k peak must be -7.96 dBFS (0.4 amp), got {:.4} dBFS",
            peak_db
        );

        // Count positive-going zero crossings over 1.0 s -> must equal 1000 Hz
        let crossings = buf
            .windows(2)
            .filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0)
            .count();
        assert!(
            (crossings as isize - 1000).abs() <= 1,
            "Expected ~1000 Hz, measured {} crossings/sec",
            crossings
        );
    }

    #[test]
    fn test_frequency_sweep_continuous_phase_and_exact_endpoints() {
        let sr = 48_000.0;
        let n = (SWEEP_DURATION_SECS * sr) as usize;
        let mut gen = TestSignalGenerator::new(sr);
        let buf = gen.generate(TestToneMode::FrequencySweep, n);

        // Amplitude must stay at or below 0.35 (-9.12 dBFS)
        let peak = buf
            .iter()
            .fold(0.0f64, |acc, f| acc.max((f[0] as f64).abs()));
        assert!(peak <= SWEEP_AMPLITUDE + 1e-4 && peak >= SWEEP_AMPLITUDE - 0.01);

        // Estimate instantaneous frequency via positive-going zero crossings in short windows:
        // Start window [0.0..0.15s]: center 0.075s -> f = 20 * 1000^(0.075/2) ≈ 25.9 Hz
        let measure_zc_hz = |start_s: f64, end_s: f64| -> f64 {
            let i0 = (start_s * sr) as usize;
            let i1 = (end_s * sr).min(n as f64) as usize;
            let zc = buf[i0..i1]
                .windows(2)
                .filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0)
                .count();
            zc as f64 / (end_s - start_s)
        };

        let f_start = measure_zc_hz(0.0, 0.20);
        let f_mid = measure_zc_hz(0.95, 1.05);
        let f_end = measure_zc_hz(1.96, 1.999);

        // Expected geometric mean frequencies in each window:
        // [0.0, 0.20]: ~28.5 Hz; [0.95, 1.05]: ~632 Hz; [1.96, 1.999]: ~18,650 Hz (NOT 158 kHz!)
        assert!(
            (f_start - 28.5).abs() < 8.0,
            "Sweep start frequency out of range: {:.1} Hz",
            f_start
        );
        assert!(
            (f_mid - 632.5).abs() < 40.0,
            "Sweep midpoint frequency should be ~632.5 Hz, got {:.1} Hz",
            f_mid
        );
        assert!(
            f_end > 16_500.0 && f_end <= 20_500.0,
            "Sweep end frequency should approach 20 kHz without aliasing, got {:.1} Hz",
            f_end
        );
    }
}
