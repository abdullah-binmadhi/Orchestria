//! Cascaded Second-Order Sections (SOS) Biquad Filtering Engine in pure Rust.
//!
//! Implements Transposed Direct Form II filtering with a dual-engine clickless crossfader
//! to eliminate zipper noise and transient pops during filter parameter changes.

use std::f32::consts::PI;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BiquadFilterType {
    Peaking,
    LowShelf,
    HighShelf,
    LowPass,
    HighPass,
    Notch,
    BandPass,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefficients {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
}

impl Default for BiquadCoefficients {
    fn default() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct BiquadFilter {
    pub filter_type: BiquadFilterType,
    pub frequency: f32,
    pub gain_db: f32,
    pub q: f32,
    pub sample_rate: f32,
    pub enabled: bool,
}

impl BiquadFilter {
    pub fn new(
        filter_type: BiquadFilterType,
        frequency: f32,
        gain_db: f32,
        q: f32,
        sample_rate: f32,
    ) -> Self {
        let safe_sr = if sample_rate.is_finite() && sample_rate >= 1000.0 {
            sample_rate
        } else {
            48_000.0
        };
        let safe_freq = if frequency.is_finite() && frequency > 0.0 {
            frequency
        } else {
            1000.0
        };
        let safe_gain = if gain_db.is_finite() {
            gain_db.clamp(-48.0, 48.0)
        } else {
            0.0
        };
        let safe_q = if q.is_finite() && q > 0.0 {
            q.clamp(0.05, 50.0)
        } else {
            0.707
        };
        Self {
            filter_type,
            frequency: safe_freq,
            gain_db: safe_gain,
            q: safe_q,
            sample_rate: safe_sr,
            enabled: true,
        }
    }

    /// Compute Robert Bristow-Johnson Audio EQ Cookbook coefficients.
    pub fn compute_coefficients(&self) -> BiquadCoefficients {
        let sr = if self.sample_rate.is_finite() && self.sample_rate >= 1000.0 {
            self.sample_rate
        } else {
            48_000.0
        };
        let nyquist = sr / 2.0;
        let max_freq = (nyquist - 100.0).max(20.0);
        let raw_freq = if self.frequency.is_finite() {
            self.frequency
        } else {
            1000.0
        };
        let clamped_freq = raw_freq.clamp(10.0, max_freq);
        let safe_q = if self.q.is_finite() && self.q > 0.0 {
            self.q.clamp(0.05, 50.0)
        } else {
            0.707
        };
        let safe_gain = if self.gain_db.is_finite() {
            self.gain_db.clamp(-48.0, 48.0)
        } else {
            0.0
        };
        let w0 = 2.0 * PI * clamped_freq / sr;
        let cos_w0 = w0.cos();
        let sin_w0 = w0.sin();
        let alpha = sin_w0 / (2.0 * safe_q);
        let a = 10.0f32.powf(safe_gain / 40.0); // sqrt(10^(gain/20))

        let (b0, b1, b2, a0, a1, a2) = match self.filter_type {
            BiquadFilterType::Peaking => {
                let b0 = 1.0 + alpha * a;
                let b1 = -2.0 * cos_w0;
                let b2 = 1.0 - alpha * a;
                let a0 = 1.0 + alpha / a;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha / a;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::LowShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                let a_plus_1 = a + 1.0;
                let a_minus_1 = a - 1.0;
                let b0 = a * (a_plus_1 - a_minus_1 * cos_w0 + two_sqrt_a_alpha);
                let b1 = 2.0 * a * (a_minus_1 - a_plus_1 * cos_w0);
                let b2 = a * (a_plus_1 - a_minus_1 * cos_w0 - two_sqrt_a_alpha);
                let a0 = a_plus_1 + a_minus_1 * cos_w0 + two_sqrt_a_alpha;
                let a1 = -2.0 * (a_minus_1 + a_plus_1 * cos_w0);
                let a2 = a_plus_1 + a_minus_1 * cos_w0 - two_sqrt_a_alpha;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::HighShelf => {
                let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
                let a_plus_1 = a + 1.0;
                let a_minus_1 = a - 1.0;
                let b0 = a * (a_plus_1 + a_minus_1 * cos_w0 + two_sqrt_a_alpha);
                let b1 = -2.0 * a * (a_minus_1 + a_plus_1 * cos_w0);
                let b2 = a * (a_plus_1 + a_minus_1 * cos_w0 - two_sqrt_a_alpha);
                let a0 = a_plus_1 - a_minus_1 * cos_w0 + two_sqrt_a_alpha;
                let a1 = 2.0 * (a_minus_1 - a_plus_1 * cos_w0);
                let a2 = a_plus_1 - a_minus_1 * cos_w0 - two_sqrt_a_alpha;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::LowPass => {
                let b0 = (1.0 - cos_w0) / 2.0;
                let b1 = 1.0 - cos_w0;
                let b2 = (1.0 - cos_w0) / 2.0;
                let a0 = 1.0 + alpha;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::HighPass => {
                let b0 = (1.0 + cos_w0) / 2.0;
                let b1 = -(1.0 + cos_w0);
                let b2 = (1.0 + cos_w0) / 2.0;
                let a0 = 1.0 + alpha;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::Notch => {
                let b0 = 1.0;
                let b1 = -2.0 * cos_w0;
                let b2 = 1.0;
                let a0 = 1.0 + alpha;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha;
                (b0, b1, b2, a0, a1, a2)
            }
            BiquadFilterType::BandPass => {
                let b0 = alpha;
                let b1 = 0.0;
                let b2 = -alpha;
                let a0 = 1.0 + alpha;
                let a1 = -2.0 * cos_w0;
                let a2 = 1.0 - alpha;
                (b0, b1, b2, a0, a1, a2)
            }
        };

        if !a0.is_finite() || a0.abs() < 1e-12 {
            return BiquadCoefficients::default();
        }
        let inv_a0 = 1.0 / a0;
        let coeffs = BiquadCoefficients {
            b0: b0 * inv_a0,
            b1: b1 * inv_a0,
            b2: b2 * inv_a0,
            a1: a1 * inv_a0,
            a2: a2 * inv_a0,
        };
        if coeffs.b0.is_finite()
            && coeffs.b1.is_finite()
            && coeffs.b2.is_finite()
            && coeffs.a1.is_finite()
            && coeffs.a2.is_finite()
        {
            coeffs
        } else {
            BiquadCoefficients::default()
        }
    }

    /// Compute frequency response magnitude in dB at `freq` Hz.
    pub fn magnitude_db_at(&self, freq: f32) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let coeffs = self.compute_coefficients();
        let w = 2.0 * PI * freq / self.sample_rate;
        let phi = (w / 2.0).sin().powi(2);

        // |H(e^jw)|^2 using algebraic formulation
        let num = (coeffs.b0 + coeffs.b1 + coeffs.b2).powi(2)
            - 4.0
                * (coeffs.b0 * coeffs.b1 + 4.0 * coeffs.b0 * coeffs.b2 + coeffs.b1 * coeffs.b2)
                * phi
            + 16.0 * coeffs.b0 * coeffs.b2 * phi * phi;
        let den = (1.0 + coeffs.a1 + coeffs.a2).powi(2)
            - 4.0 * (coeffs.a1 + 4.0 * coeffs.a2 + coeffs.a1 * coeffs.a2) * phi
            + 16.0 * coeffs.a2 * phi * phi;

        if den <= 1e-12 {
            return 0.0;
        }
        let mag_sq = (num / den).max(1e-12);
        10.0 * mag_sq.log10()
    }
}

/// Maximum number of cascaded second-order sections supported in zero-allocation real-time filter banks.
pub const MAX_SOS_SECTIONS: usize = 16;

/// Precomputed fixed-capacity SOS coefficient bank prepared off-thread for lock-free,
/// zero-allocation application on the real-time audio thread.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreparedSosBank {
    pub coeffs: [BiquadCoefficients; MAX_SOS_SECTIONS],
    pub len: usize,
    pub sample_rate: f32,
}

impl Default for PreparedSosBank {
    fn default() -> Self {
        Self {
            coeffs: [BiquadCoefficients::default(); MAX_SOS_SECTIONS],
            len: 0,
            sample_rate: 48000.0,
        }
    }
}

impl PreparedSosBank {
    /// Computes coefficients for up to `MAX_SOS_SECTIONS` enabled filters off-thread.
    pub fn from_filters(filters: &[BiquadFilter], sample_rate: f32) -> Self {
        let sr = if sample_rate > 0.0 {
            sample_rate
        } else {
            48000.0
        };
        let mut bank = Self {
            coeffs: [BiquadCoefficients::default(); MAX_SOS_SECTIONS],
            len: 0,
            sample_rate: sr,
        };
        for f in filters.iter().filter(|f| f.enabled) {
            if bank.len >= MAX_SOS_SECTIONS {
                break;
            }
            let mut normalized = f.clone();
            normalized.sample_rate = sr;
            bank.coeffs[bank.len] = normalized.compute_coefficients();
            bank.len += 1;
        }
        bank
    }

    #[inline]
    pub fn as_slice(&self) -> &[BiquadCoefficients] {
        &self.coeffs[..self.len]
    }
}

/// Compact 2-section precomputed SOS bank for enhancer sub-filters (zero heap, `Copy`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PreparedMiniSosBank {
    pub coeffs: [BiquadCoefficients; 2],
    pub len: usize,
}

impl PreparedMiniSosBank {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn from_one(filter: BiquadFilter) -> Self {
        let mut coeffs = [BiquadCoefficients::default(); 2];
        coeffs[0] = filter.compute_coefficients();
        Self { coeffs, len: 1 }
    }

    pub fn from_slice(filters: &[BiquadFilter]) -> Self {
        let mut bank = Self::default();
        for f in filters.iter().filter(|f| f.enabled) {
            if bank.len >= 2 {
                break;
            }
            bank.coeffs[bank.len] = f.compute_coefficients();
            bank.len += 1;
        }
        bank
    }

    #[inline]
    pub fn as_slice(&self) -> &[BiquadCoefficients] {
        &self.coeffs[..self.len]
    }
}

/// Cascaded Second-Order Sections (SOS) with persistent Direct Form II Transposed states.
/// Uses fixed inline storage so updates and processing never allocate or free heap memory.
#[derive(Debug, Clone)]
pub struct FastSosFilter {
    pub sos: [BiquadCoefficients; MAX_SOS_SECTIONS],
    pub len: usize,
    // states[section][channel][state_index]
    pub states: [[[f32; 2]; 2]; MAX_SOS_SECTIONS],
}

impl Default for FastSosFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl FastSosFilter {
    pub fn new() -> Self {
        Self {
            sos: [BiquadCoefficients::default(); MAX_SOS_SECTIONS],
            len: 0,
            states: [[[0.0; 2]; 2]; MAX_SOS_SECTIONS],
        }
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Applies precomputed coefficients in-place with zero allocations, zero frees, and zero trig.
    /// Preserves filter delay states when section count is unchanged.
    #[inline]
    pub fn apply_prepared_coeffs(&mut self, coeffs: &[BiquadCoefficients]) {
        let num_sections = coeffs.len().min(MAX_SOS_SECTIONS);
        self.sos[..num_sections].copy_from_slice(&coeffs[..num_sections]);
        if self.len != num_sections {
            for s in &mut self.states[..MAX_SOS_SECTIONS] {
                *s = [[0.0; 2]; 2];
            }
            self.len = num_sections;
        }
    }

    /// Computes coefficients from filter definitions into inline storage (zero heap allocations).
    pub fn update_filters(&mut self, filters: &[BiquadFilter]) {
        let mut count = 0usize;
        for f in filters.iter().filter(|f| f.enabled) {
            if count >= MAX_SOS_SECTIONS {
                break;
            }
            self.sos[count] = f.compute_coefficients();
            count += 1;
        }
        if self.len != count {
            for s in &mut self.states[..MAX_SOS_SECTIONS] {
                *s = [[0.0; 2]; 2];
            }
            self.len = count;
        }
    }

    /// Process a stereo block in-place using Transposed Direct Form II.
    #[inline]
    pub fn process(&mut self, buffer: &mut [[f32; 2]]) {
        if self.len == 0 {
            return;
        }

        for section_idx in 0..self.len {
            let coeffs = self.sos[section_idx];
            let state = &mut self.states[section_idx];
            let b0 = coeffs.b0;
            let b1 = coeffs.b1;
            let b2 = coeffs.b2;
            let a1 = coeffs.a1;
            let a2 = coeffs.a2;

            for frame in buffer.iter_mut() {
                for ch in 0..2 {
                    let x = frame[ch];
                    let s = &mut state[ch];
                    let y = b0 * x + s[0];
                    s[0] = b1 * x - a1 * y + s[1];
                    s[1] = b2 * x - a2 * y;
                    frame[ch] = y;
                }
            }
        }
    }
}

/// Dual-Engine Clickless Crossfader: smoothly ramps biquad filter coefficients across 20ms
/// while preserving filter state memory (Transposed Direct Form II) to eliminate clicks, pops, and zipper noise.
///
/// The real-time `apply_prepared()` and `process()` paths use fixed inline arrays exclusively
/// and perform zero heap allocations, zero frees, and zero trigonometric calculations.
#[derive(Debug, Clone)]
pub struct DualEngineCrossfader {
    current_coeffs: [BiquadCoefficients; MAX_SOS_SECTIONS],
    target_coeffs: [BiquadCoefficients; MAX_SOS_SECTIONS],
    states: [[[f32; 2]; 2]; MAX_SOS_SECTIONS],
    num_sections: usize,
    last_filters: Vec<BiquadFilter>,
    ramp_total: usize,
    ramp_remaining: usize,
}

impl Default for DualEngineCrossfader {
    fn default() -> Self {
        Self::new()
    }
}

impl DualEngineCrossfader {
    pub fn new() -> Self {
        Self {
            current_coeffs: [BiquadCoefficients::default(); MAX_SOS_SECTIONS],
            target_coeffs: [BiquadCoefficients::default(); MAX_SOS_SECTIONS],
            states: [[[0.0; 2]; 2]; MAX_SOS_SECTIONS],
            num_sections: 0,
            last_filters: Vec::new(),
            ramp_total: 0,
            ramp_remaining: 0,
        }
    }

    pub fn last_filters(&self) -> &[BiquadFilter] {
        &self.last_filters
    }

    /// Prepares an off-thread `PreparedSosBank` from the currently stored filter descriptors.
    pub fn prepare_bank(&self, sample_rate: f32) -> PreparedSosBank {
        PreparedSosBank::from_filters(&self.last_filters, sample_rate)
    }

    /// Real-time safe update: applies an off-thread prepared coefficient bank with
    /// zero allocations, zero frees, and zero trigonometric calculations.
    #[inline]
    pub fn apply_prepared(&mut self, bank: &PreparedSosBank) {
        let n = bank.len.min(MAX_SOS_SECTIONS);
        if self.num_sections == n && self.target_coeffs[..n] == bank.coeffs[..n] {
            return;
        }

        if self.num_sections == n && n > 0 {
            // If already mid-ramp, snapshot the current interpolated position as new start
            // so rapid edits remain completely continuous without step jumps.
            if self.ramp_remaining > 0 && self.ramp_total > 0 {
                let p = 1.0 - (self.ramp_remaining as f32 / self.ramp_total as f32);
                for idx in 0..n {
                    let c = &mut self.current_coeffs[idx];
                    let t = &self.target_coeffs[idx];
                    c.b0 += p * (t.b0 - c.b0);
                    c.b1 += p * (t.b1 - c.b1);
                    c.b2 += p * (t.b2 - c.b2);
                    c.a1 += p * (t.a1 - c.a1);
                    c.a2 += p * (t.a2 - c.a2);
                }
            }
            self.target_coeffs[..n].copy_from_slice(&bank.coeffs[..n]);
            let ramp = (bank.sample_rate.max(8000.0) * 0.020) as usize; // 20 ms ramp
            self.ramp_total = ramp.max(128);
            self.ramp_remaining = self.ramp_total;
        } else {
            self.current_coeffs[..n].copy_from_slice(&bank.coeffs[..n]);
            self.target_coeffs[..n].copy_from_slice(&bank.coeffs[..n]);
            for s in &mut self.states[..MAX_SOS_SECTIONS] {
                *s = [[0.0; 2]; 2];
            }
            self.num_sections = n;
            self.ramp_total = 0;
            self.ramp_remaining = 0;
        }
    }

    /// Control-thread / offline update: stores filter metadata and applies computed coefficients.
    pub fn update_filters(&mut self, filters: &[BiquadFilter], sample_rate: f32) {
        self.last_filters.clear();
        self.last_filters.extend_from_slice(filters);
        if sample_rate > 0.0 {
            for f in &mut self.last_filters {
                f.sample_rate = sample_rate;
            }
        }
        let bank = PreparedSosBank::from_filters(&self.last_filters, sample_rate);
        self.apply_prepared(&bank);
    }

    #[inline]
    pub fn process(&mut self, buffer: &mut [[f32; 2]]) {
        if self.num_sections == 0 || buffer.is_empty() {
            return;
        }

        let n_frames = buffer.len();
        let is_ramping = self.ramp_remaining > 0 && self.ramp_total > 0;

        for idx in 0..self.num_sections {
            let curr = &self.current_coeffs[idx];
            let target = &self.target_coeffs[idx];
            let state = &mut self.states[idx];

            if is_ramping {
                let start_prog = 1.0 - (self.ramp_remaining as f32 / self.ramp_total as f32);
                let rem = self.ramp_remaining.saturating_sub(n_frames);
                let end_prog = 1.0 - (rem as f32 / self.ramp_total as f32);
                let step = if n_frames > 1 {
                    (end_prog - start_prog) / (n_frames - 1) as f32
                } else {
                    0.0
                };

                for (i, frame) in buffer.iter_mut().enumerate() {
                    let p = start_prog + step * i as f32;
                    let b0 = curr.b0 + p * (target.b0 - curr.b0);
                    let b1 = curr.b1 + p * (target.b1 - curr.b1);
                    let b2 = curr.b2 + p * (target.b2 - curr.b2);
                    let a1 = curr.a1 + p * (target.a1 - curr.a1);
                    let a2 = curr.a2 + p * (target.a2 - curr.a2);

                    for ch in 0..2 {
                        let x = frame[ch];
                        let s = &mut state[ch];
                        let y = b0 * x + s[0];
                        s[0] = b1 * x - a1 * y + s[1];
                        s[1] = b2 * x - a2 * y;
                        frame[ch] = y;
                    }
                }
            } else {
                let b0 = curr.b0;
                let b1 = curr.b1;
                let b2 = curr.b2;
                let a1 = curr.a1;
                let a2 = curr.a2;

                for frame in buffer.iter_mut() {
                    for ch in 0..2 {
                        let x = frame[ch];
                        let s = &mut state[ch];
                        let y = b0 * x + s[0];
                        s[0] = b1 * x - a1 * y + s[1];
                        s[1] = b2 * x - a2 * y;
                        frame[ch] = y;
                    }
                }
            }
        }

        if is_ramping {
            self.ramp_remaining = self.ramp_remaining.saturating_sub(n_frames);
            if self.ramp_remaining == 0 {
                let n = self.num_sections;
                self.current_coeffs[..n].copy_from_slice(&self.target_coeffs[..n]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_peaking_filter_boost() {
        let filter = BiquadFilter::new(BiquadFilterType::Peaking, 1000.0, 6.0, 1.414, 48000.0);
        let resp_1k = filter.magnitude_db_at(1000.0);
        assert!((resp_1k - 6.0).abs() < 0.1);

        let resp_100hz = filter.magnitude_db_at(100.0);
        assert!(resp_100hz.abs() < 0.5);
    }

    #[test]
    fn test_filter_stability_and_no_nans() {
        let mut filter = FastSosFilter::new();
        let filters = vec![
            BiquadFilter::new(BiquadFilterType::Peaking, 100.0, 3.0, 1.0, 48000.0),
            BiquadFilter::new(BiquadFilterType::HighShelf, 10000.0, -4.0, 0.707, 48000.0),
        ];
        filter.update_filters(&filters);

        let mut audio = vec![[0.5f32, 0.5f32]; 512];
        filter.process(&mut audio);

        for frame in audio {
            assert!(!frame[0].is_nan());
            assert!(!frame[1].is_nan());
            assert!(frame[0].abs() < 2.0);
        }
    }

    #[test]
    fn test_dual_engine_crossfade() {
        let mut crossfader = DualEngineCrossfader::new();
        let f1 = vec![BiquadFilter::new(
            BiquadFilterType::Peaking,
            1000.0,
            6.0,
            1.0,
            48000.0,
        )];
        crossfader.update_filters(&f1, 48000.0);

        let mut audio = vec![[0.5f32, 0.5f32]; 256];
        crossfader.process(&mut audio);

        // Change filter to -6dB: crossfader should transition smoothly without clipping
        let f2 = vec![BiquadFilter::new(
            BiquadFilterType::Peaking,
            1000.0,
            -6.0,
            1.0,
            48000.0,
        )];
        crossfader.update_filters(&f2, 48000.0);

        crossfader.process(&mut audio);
        assert!(!audio[0][0].is_nan());
        assert!(audio[0][0].abs() < 1.0);
    }
}
