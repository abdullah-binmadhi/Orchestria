//! Fixed-Rate Sample Rate Conversion separated from live clock-drift tracking.
//!
//! Provides a Kaiser-windowed polyphase sinc filter bank (`AntiAliasSincBank`),
//! explicit per-rate-pair passband/transition/stopband specifications (`RateConversionSpec`),
//! a stateful block-streaming `FixedRateConverter`, and an offline `resample_stereo_hq` helper.
//!
//! Live asynchronous hardware clock-drift tracking (PID PLL + underrun concealment)
//! remains isolated in `crate::dsp::servo::ServoReader`.

/// Supported nominal audio sample rates covered by accuracy conformance tests.
pub const SUPPORTED_SAMPLE_RATES: [u32; 4] = [44_100, 48_000, 96_000, 192_000];

/// Documented frequency-domain specification for a fixed-rate conversion pair.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RateConversionSpec {
    pub src_rate_hz: u32,
    pub dst_rate_hz: u32,
    /// Upper edge of the declared flat passband (Hz), target ripple `<= ±0.1 dB`.
    pub passband_end_hz: f64,
    /// Lower edge of the transition band (Hz).
    pub transition_start_hz: f64,
    /// Lower edge of the stopband (Hz), target alias/image rejection `>= 90 dB`.
    pub stopband_start_hz: f64,
    /// Target maximum passband magnitude deviation (`±dB`).
    pub max_passband_ripple_db: f64,
    /// Target minimum stopband attenuation (`dB`).
    pub min_stopband_rejection_db: f64,
    /// Polyphase kernel tap count (even) used for this ratio.
    pub kernel_taps: usize,
}

impl RateConversionSpec {
    /// Returns the declared passband, transition band, and stopband for `src_rate_hz -> dst_rate_hz`.
    ///
    /// With 128 output-rate Kaiser (`beta = 10.5`) taps and cutoff at `0.465 * min(src, dst)`:
    /// - Passband (`±0.1 dB` target): `0 .. 0.43 * min(src, dst)`
    ///   (e.g., `18.96 kHz` at 44.1 kHz, `20.64 kHz` at 48 kHz, `41.28 kHz` at 96 kHz)
    /// - Transition band: `0.43 * min(src, dst) .. 0.50 * min(src, dst)`
    /// - Stopband (`>= 90 dB` target): `>= 0.50 * min(src, dst)` (exact Nyquist and above)
    pub fn for_pair(src_rate_hz: u32, dst_rate_hz: u32) -> Self {
        let min_rate = src_rate_hz.min(dst_rate_hz) as f64;
        let ratio = if dst_rate_hz > 0 {
            src_rate_hz as f64 / dst_rate_hz as f64
        } else {
            1.0
        };
        let kernel_taps = if src_rate_hz == dst_rate_hz {
            1
        } else {
            AntiAliasSincBank::kernel_taps_for_ratio(ratio)
        };
        let passband_end_hz = 0.43 * min_rate;
        let stopband_start_hz = 0.50 * min_rate;
        Self {
            src_rate_hz,
            dst_rate_hz,
            passband_end_hz,
            transition_start_hz: passband_end_hz,
            stopband_start_hz,
            max_passband_ripple_db: 0.1,
            min_stopband_rejection_db: 90.0,
            kernel_taps,
        }
    }
}

/// Zeroth-order modified Bessel function of the first kind `I_0(x)` for Kaiser window design.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let half_x_sq = 0.25 * x * x;
    for k in 1..=32 {
        term *= half_x_sq / ((k * k) as f64);
        sum += term;
        if term < sum * 1e-15 {
            break;
        }
    }
    sum
}

/// Polyphase Kaiser-windowed sinc filter bank with ratio-dependent anti-aliasing / anti-imaging cutoff.
///
/// Designed for `±0.1 dB` passband flatness (typically `< ±0.02 dB`) up to `0.43 * min(src, dst)`
/// and `>= 90 dB` (typically `> 100 dB`) stopband rejection from `0.50 * min(src, dst)` upward
/// across all combinations of 44.1, 48, 96, and 192 kHz.
#[derive(Clone)]
pub struct AntiAliasSincBank {
    phases: usize,
    taps: usize,
    /// Flattened `(phases + 1) * taps` table so linear interpolation between phase `p` and `p + 1`
    /// never needs modulo wraparound in the inner loop.
    table: Vec<f32>,
    designed_ratio: f64,
}

impl AntiAliasSincBank {
    pub const DEFAULT_PHASES: usize = 512;
    /// Holds 128 output-rate lobes even for the largest supported ratio (`192 -> 44.1` = 4.354x -> 558 taps).
    pub const MAX_TAPS: usize = 640;

    #[inline]
    pub fn kernel_taps_for_ratio(ratio: f64) -> usize {
        let clamped_ratio = ratio.clamp(0.1, 8.0);
        let base_taps = if clamped_ratio > 1.0 {
            ((128.0 * clamped_ratio).ceil() as usize).clamp(128, Self::MAX_TAPS)
        } else {
            128
        };
        (base_taps + 1) & !1 // ensure even
    }

    /// Builds a validated polyphase low-pass sinc bank tailored to `ratio = src_rate / dst_rate`.
    /// - Downsampling (`ratio > 1.0`): cutoff at `0.93 * (0.5 / ratio)` cycles/input-sample,
    ///   kernel span scales proportionally (`128 * ratio`) so output transition sharpness stays constant.
    /// - Upsampling (`ratio <= 1.0`): 128-tap anti-imaging filter with cutoff at `0.465` cycles/input-sample.
    pub fn try_new(ratio: f64) -> Result<Self, String> {
        if !ratio.is_finite() {
            return Err(format!("invalid resampling ratio {ratio}: must be finite"));
        }
        if !(0.1..=8.0).contains(&ratio) {
            return Err(format!(
                "unsupported resampling ratio {ratio}: must be in [0.1, 8.0]"
            ));
        }

        let phases = Self::DEFAULT_PHASES;
        let taps = Self::kernel_taps_for_ratio(ratio);
        if !(2..=Self::MAX_TAPS).contains(&taps) || !taps.is_multiple_of(2) {
            return Err(format!(
                "invalid kernel tap count {taps} for resampling ratio {ratio}"
            ));
        }
        let half = (taps / 2) as f64;

        // Cutoff in cycles per input sample (0.5 = input Nyquist).
        // 0.93 * 0.5 = 0.465 places the transition band squarely inside [0.43, 0.50] * min(src, dst)
        // for both upsampling and downsampling.
        let cutoff = if ratio > 1.0 {
            (0.93 * (0.5 / ratio)).clamp(0.01, 0.465)
        } else {
            0.465
        };

        // Kaiser beta = 10.5 yields ~104 dB sidelobe attenuation.
        const BETA: f64 = 10.5;
        let inv_i0_beta = 1.0 / bessel_i0(BETA);

        let mut table = vec![0.0f32; (phases + 1) * taps];
        let two_fc = 2.0 * cutoff;

        for p in 0..=phases {
            let frac = (p as f64) / (phases as f64);
            let row_start = p * taps;
            let mut sum = 0.0f64;

            for k in 0..taps {
                // Sample index offset relative to fractional center `center_idx + frac`
                let x = (k as f64) - (half - 1.0) - frac;
                let norm_r = x / half;
                let weight = if norm_r.abs() >= 1.0 {
                    0.0
                } else {
                    let arg = BETA * (1.0 - norm_r * norm_r).max(0.0).sqrt();
                    let win = bessel_i0(arg) * inv_i0_beta;
                    let arg_sinc = std::f64::consts::PI * two_fc * x;
                    let sinc = if arg_sinc.abs() < 1e-12 {
                        two_fc
                    } else {
                        arg_sinc.sin() / (std::f64::consts::PI * x)
                    };
                    sinc * win
                };
                table[row_start + k] = weight as f32;
                sum += weight;
            }

            if !sum.is_finite() || sum.abs() <= 1e-12 {
                return Err(format!(
                    "degenerate filter row {p} for resampling ratio {ratio}"
                ));
            }
            // Normalize every phase row to exact unity DC gain and verify finite weights.
            let inv_sum = (1.0 / sum) as f32;
            let mut norm_sum = 0.0f64;
            for k in 0..taps {
                let w = table[row_start + k] * inv_sum;
                if !w.is_finite() {
                    return Err(format!(
                        "non-finite filter coefficient at phase {p} tap {k} for ratio {ratio}"
                    ));
                }
                table[row_start + k] = w;
                norm_sum += w as f64;
            }
            if (norm_sum - 1.0).abs() > 1e-3 {
                return Err(format!(
                    "phase {p} failed DC normalization (sum={norm_sum}) for ratio {ratio}"
                ));
            }
        }

        Ok(Self {
            phases,
            taps,
            table,
            designed_ratio: ratio,
        })
    }

    /// Builds a polyphase low-pass sinc bank tailored to `ratio = src_rate / dst_rate`,
    /// clamping finite inputs into `[0.1, 8.0]`.
    pub fn new(ratio: f64) -> Self {
        let clamped_ratio = if ratio.is_finite() {
            ratio.clamp(0.1, 8.0)
        } else {
            1.0
        };
        Self::try_new(clamped_ratio).expect("clamped finite resampling ratio must be valid")
    }

    #[inline]
    pub fn table_bytes(&self) -> usize {
        self.table.len() * std::mem::size_of::<f32>()
    }

    #[inline]
    pub fn taps(&self) -> usize {
        self.taps
    }

    #[inline]
    pub fn designed_ratio(&self) -> f64 {
        self.designed_ratio
    }

    /// Evaluates the filter on a linear stereo slice centered at `center_idx + frac`.
    #[inline]
    pub fn eval_slice(&self, src: &[[f32; 2]], center_idx: isize, frac: f64) -> [f32; 2] {
        let f_pos = frac.clamp(0.0, 1.0) * (self.phases as f64);
        let p0 = (f_pos.floor() as usize).min(self.phases - 1);
        let alpha = (f_pos - p0 as f64) as f32;
        let row0 = &self.table[p0 * self.taps..(p0 + 1) * self.taps];
        let row1 = &self.table[(p0 + 1) * self.taps..(p0 + 2) * self.taps];

        let half_minus_1 = (self.taps / 2 - 1) as isize;
        let max_idx = src.len().saturating_sub(1) as isize;
        let start = center_idx - half_minus_1;

        let mut acc_l = 0.0f64;
        let mut acc_r = 0.0f64;

        if start >= 0 && start + (self.taps as isize) <= src.len() as isize {
            let base = start as usize;
            let s = &src[base..base + self.taps];
            for k in 0..self.taps {
                let w = (row0[k] + (row1[k] - row0[k]) * alpha) as f64;
                acc_l += (s[k][0] as f64) * w;
                acc_r += (s[k][1] as f64) * w;
            }
        } else {
            for k in 0..self.taps {
                let idx = (start + k as isize).clamp(0, max_idx) as usize;
                let w = (row0[k] + (row1[k] - row0[k]) * alpha) as f64;
                acc_l += (src[idx][0] as f64) * w;
                acc_r += (src[idx][1] as f64) * w;
            }
        }

        [acc_l as f32, acc_r as f32]
    }

    /// Evaluates the filter on a power-of-two circular stereo history ring of length `HIST_CAP`
    /// where `hist_head` points to the slot where the *next* sample will be written
    /// (so `hist_head - 1` is the newest sample and `hist_head - taps` is the oldest tap).
    #[inline]
    pub fn eval_ring(&self, ring: &[[f32; 2]], hist_head: usize, frac: f64) -> [f32; 2] {
        let mask = ring.len() - 1;
        let f_pos = frac.clamp(0.0, 1.0) * (self.phases as f64);
        let p0 = (f_pos.floor() as usize).min(self.phases - 1);
        let alpha = (f_pos - p0 as f64) as f32;
        let row0 = &self.table[p0 * self.taps..(p0 + 1) * self.taps];
        let row1 = &self.table[(p0 + 1) * self.taps..(p0 + 2) * self.taps];

        let oldest = hist_head.wrapping_sub(self.taps);
        let mut acc_l = 0.0f64;
        let mut acc_r = 0.0f64;
        for k in 0..self.taps {
            let s = ring[oldest.wrapping_add(k) & mask];
            let w = (row0[k] + (row1[k] - row0[k]) * alpha) as f64;
            acc_l += (s[0] as f64) * w;
            acc_r += (s[1] as f64) * w;
        }
        [acc_l as f32, acc_r as f32]
    }
}

/// Deterministic streaming fixed-rate stereo converter with zero PLL drift.
///
/// Produces bit-consistent output regardless of how the input PCM stream is chunked
/// (fixed or irregular block sizes), completely independent of live clock-drift tracking.
pub struct FixedRateConverter {
    spec: RateConversionSpec,
    bank: Option<AntiAliasSincBank>,
    ratio: f64,
    /// Input staging buffer retaining the trailing kernel overlap between blocks.
    pending: Vec<[f32; 2]>,
    /// Next output sample position in input-frame coordinates relative to `pending[0]`.
    next_src_pos: f64,
    /// Group delay in input samples (`taps / 2 - 1`) for causal streaming alignment.
    half_taps: usize,
    total_in_frames: u64,
    total_out_frames: u64,
}

impl FixedRateConverter {
    pub fn new(src_rate_hz: u32, dst_rate_hz: u32) -> Self {
        let spec = RateConversionSpec::for_pair(src_rate_hz, dst_rate_hz);
        let ratio = if dst_rate_hz > 0 && src_rate_hz > 0 {
            src_rate_hz as f64 / dst_rate_hz as f64
        } else {
            1.0
        };
        let bank = if src_rate_hz > 0 && dst_rate_hz > 0 && src_rate_hz != dst_rate_hz {
            Some(AntiAliasSincBank::new(ratio))
        } else {
            None
        };
        let half_taps = bank.as_ref().map(|b| b.taps() / 2).unwrap_or(0);
        // Pre-seed leading zeros so the first output sample aligns causally with input frame 0
        // after `half_taps` input latency.
        let pending = if half_taps > 0 {
            vec![[0.0f32, 0.0f32]; half_taps]
        } else {
            Vec::new()
        };
        Self {
            spec,
            bank,
            ratio,
            pending,
            next_src_pos: half_taps as f64,
            half_taps,
            total_in_frames: 0,
            total_out_frames: 0,
        }
    }

    pub fn spec(&self) -> RateConversionSpec {
        self.spec
    }

    /// Input-rate algorithmic group delay in input samples (`0` when `src_rate == dst_rate`).
    pub fn input_delay_frames(&self) -> usize {
        self.half_taps
    }

    /// Resets internal overlap state for a fresh stream.
    pub fn reset(&mut self) {
        self.pending.clear();
        if self.half_taps > 0 {
            self.pending.resize(self.half_taps, [0.0f32, 0.0f32]);
        }
        self.next_src_pos = self.half_taps as f64;
        self.total_in_frames = 0;
        self.total_out_frames = 0;
    }

    /// Feeds an arbitrary-sized stereo input block and appends converted output frames to `out`.
    pub fn process_block(&mut self, input: &[[f32; 2]], out: &mut Vec<[f32; 2]>) {
        if input.is_empty() {
            return;
        }
        self.total_in_frames += input.len() as u64;

        let Some(ref bank) = self.bank else {
            out.extend_from_slice(input);
            self.total_out_frames += input.len() as u64;
            return;
        };

        self.pending.extend_from_slice(input);
        let half_ahead = bank.taps() / 2 + 1;

        while (self.next_src_pos.floor() as usize) + half_ahead < self.pending.len() {
            let center_idx = self.next_src_pos.floor() as isize;
            let frac = self.next_src_pos - center_idx as f64;
            out.push(bank.eval_slice(&self.pending, center_idx, frac));
            self.next_src_pos += self.ratio;
            self.total_out_frames += 1;
        }

        // Discard input samples that are strictly older than the left edge of the next kernel window.
        let min_keep = (self.next_src_pos.floor() as usize).saturating_sub(self.half_taps);
        if min_keep > 0 {
            self.pending.drain(..min_keep);
            self.next_src_pos -= min_keep as f64;
        }
    }

    /// Flushes remaining tail frames at end-of-stream so total output length matches
    /// `round(total_in_frames * dst_rate / src_rate)`.
    pub fn flush(&mut self, out: &mut Vec<[f32; 2]>) {
        let Some(ref bank) = self.bank else {
            return;
        };
        let target_out = ((self.total_in_frames as f64) / self.ratio).round() as u64;
        if self.total_out_frames >= target_out {
            return;
        }
        let pad = bank.taps() + 4;
        self.pending
            .resize(self.pending.len() + pad, [0.0f32, 0.0f32]);

        while self.total_out_frames < target_out {
            let center_idx = self.next_src_pos.floor() as isize;
            let frac = self.next_src_pos - center_idx as f64;
            out.push(bank.eval_slice(&self.pending, center_idx, frac));
            self.next_src_pos += self.ratio;
            self.total_out_frames += 1;
        }
    }
}

/// High-quality offline stereo resampler with ratio-dependent anti-aliasing and anti-imaging
/// filtering (`±0.1 dB` passband, `>= 90 dB` stopband rejection across 44.1/48/96/192 kHz).
pub fn resample_stereo_hq(src: &[[f32; 2]], src_rate: u32, dst_rate: u32) -> Vec<[f32; 2]> {
    if src.is_empty() || src_rate == 0 || dst_rate == 0 || src_rate == dst_rate {
        return src.to_vec();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((src.len() as f64) / ratio).round() as usize;
    let mut resampled = Vec::with_capacity(out_len);
    let bank = AntiAliasSincBank::new(ratio);

    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let center_idx = src_pos.floor() as isize;
        let frac = src_pos - center_idx as f64;
        resampled.push(bank.eval_slice(src, center_idx, frac));
    }
    resampled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fixed_rate_converter_chunk_invariance() {
        let src_rate = 96_000u32;
        let dst_rate = 48_000u32;
        let src: Vec<[f32; 2]> = (0..16_384)
            .map(|i| {
                let t = i as f64 / src_rate as f64;
                let l = (0.5 * (2.0 * std::f64::consts::PI * 1_000.0 * t).sin()
                    + 0.25 * (2.0 * std::f64::consts::PI * 12_000.0 * t).sin())
                    as f32;
                let r = (0.4 * (2.0 * std::f64::consts::PI * 3_500.0 * t).cos()) as f32;
                [l, r]
            })
            .collect();

        // Single-shot conversion
        let mut c_full = FixedRateConverter::new(src_rate, dst_rate);
        let mut out_full = Vec::new();
        c_full.process_block(&src, &mut out_full);
        c_full.flush(&mut out_full);

        // Irregular block sizes
        let schedule = [13usize, 64, 127, 256, 513, 19, 1024, 333];
        let mut c_irreg = FixedRateConverter::new(src_rate, dst_rate);
        let mut out_irreg = Vec::new();
        let mut pos = 0usize;
        let mut step = 0usize;
        while pos < src.len() {
            let n = schedule[step % schedule.len()].min(src.len() - pos);
            c_irreg.process_block(&src[pos..pos + n], &mut out_irreg);
            pos += n;
            step += 1;
        }
        c_irreg.flush(&mut out_irreg);

        assert_eq!(out_full.len(), out_irreg.len());
        let max_diff = out_full
            .iter()
            .zip(out_irreg.iter())
            .fold(0.0f32, |acc, (a, b)| {
                acc.max((a[0] - b[0]).abs()).max((a[1] - b[1]).abs())
            });
        assert!(
            max_diff < 1e-6,
            "FixedRateConverter must be chunk-size invariant, max_diff={}",
            max_diff
        );
    }
}
