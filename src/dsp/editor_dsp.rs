//! Pure-Rust in-memory stereo PCM Audio Editor DSP & offline export engine.
//!
//! Provides click-free trim, cut-with-crossfade, loop-bake, multi-track merge,
//! cosine fades, peak normalization, waveform peak extraction, and offline
//! EQ / restoration / brickwall-limited rendering to FLAC, WAV, MP3, AAC, and Opus.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use lofty::prelude::*;
use lofty::probe::Probe;

use super::biquad::{BiquadFilter, BiquadFilterType, FastSosFilter};
use super::limiter::BrickwallLimiter;
use super::restoration::{LosslessRestorer, ISO_10_BAND_FREQS};
use crate::harvest::tagger::{read_tags, write_tags};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MergeTransition {
    Gapless,
    EqualPowerCrossfade(f32),
    SilenceGap(f32),
}

impl Default for MergeTransition {
    fn default() -> Self {
        MergeTransition::EqualPowerCrossfade(2.0)
    }
}

impl MergeTransition {
    pub fn label(&self) -> String {
        match self {
            MergeTransition::Gapless => "Gapless".to_string(),
            MergeTransition::EqualPowerCrossfade(s) => format!("Xfade {:.1}s", s),
            MergeTransition::SilenceGap(s) => format!("Gap {:.1}s", s),
        }
    }

    pub fn next(&self) -> Self {
        match self {
            MergeTransition::Gapless => MergeTransition::EqualPowerCrossfade(1.0),
            MergeTransition::EqualPowerCrossfade(s) if *s < 1.5 => {
                MergeTransition::EqualPowerCrossfade(2.0)
            }
            MergeTransition::EqualPowerCrossfade(s) if *s < 2.5 => {
                MergeTransition::EqualPowerCrossfade(3.0)
            }
            MergeTransition::EqualPowerCrossfade(s) if *s < 4.0 => {
                MergeTransition::EqualPowerCrossfade(5.0)
            }
            MergeTransition::EqualPowerCrossfade(_) => MergeTransition::SilenceGap(1.0),
            MergeTransition::SilenceGap(s) if *s < 1.5 => MergeTransition::SilenceGap(2.0),
            MergeTransition::SilenceGap(_) => MergeTransition::Gapless,
        }
    }

    pub fn delta_secs(&self) -> f32 {
        match self {
            MergeTransition::Gapless => 0.0,
            MergeTransition::EqualPowerCrossfade(s) => -(*s).max(0.0),
            MergeTransition::SilenceGap(s) => (*s).max(0.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExportFormat {
    #[default]
    Flac24,
    Wav24,
    Mp3_320,
    Aac256,
    Opus160,
}

impl ExportFormat {
    pub fn label(&self) -> &'static str {
        match self {
            ExportFormat::Flac24 => "FLAC 24-bit Lossless",
            ExportFormat::Wav24 => "WAV 24-bit PCM",
            ExportFormat::Mp3_320 => "MP3 320k (CBR)",
            ExportFormat::Aac256 => "AAC 256k (M4A)",
            ExportFormat::Opus160 => "Opus 160k",
        }
    }

    pub fn ext(&self) -> &'static str {
        match self {
            ExportFormat::Flac24 => "flac",
            ExportFormat::Wav24 => "wav",
            ExportFormat::Mp3_320 => "mp3",
            ExportFormat::Aac256 => "m4a",
            ExportFormat::Opus160 => "opus",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            ExportFormat::Flac24 => ExportFormat::Wav24,
            ExportFormat::Wav24 => ExportFormat::Mp3_320,
            ExportFormat::Mp3_320 => ExportFormat::Aac256,
            ExportFormat::Aac256 => ExportFormat::Opus160,
            ExportFormat::Opus160 => ExportFormat::Flac24,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            ExportFormat::Flac24 => ExportFormat::Opus160,
            ExportFormat::Wav24 => ExportFormat::Flac24,
            ExportFormat::Mp3_320 => ExportFormat::Wav24,
            ExportFormat::Aac256 => ExportFormat::Mp3_320,
            ExportFormat::Opus160 => ExportFormat::Aac256,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportConfig {
    pub output_path: PathBuf,
    pub source_path: Option<PathBuf>,
    pub format: ExportFormat,
    pub apply_eq: bool,
    pub eq_gains: [f32; 10],
    pub hpf_30hz: bool,
    pub air_boost: bool,
    pub apply_restoration: bool,
    pub apply_limiter: bool,
    pub preserve_tags: bool,
    pub title_suffix: Option<String>,
}

/// Normalizes an optional range `[start, end)` to valid ordered bounds inside `len`.
fn clamp_range(len: usize, start_frame: usize, end_frame: usize) -> (usize, usize) {
    if len == 0 {
        return (0, 0);
    }
    let a = start_frame.min(len);
    let b = end_frame.min(len);
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

#[inline]
fn sanitize_sample(x: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

/// Applies a short anti-click cosine ramp at the very start and end of a buffer.
fn apply_edge_ramp(buf: &mut [[f32; 2]], ramp_frames: usize) {
    let n = buf.len();
    if n < 2 || ramp_frames == 0 {
        return;
    }
    let r = ramp_frames.min(n / 2);
    if r == 0 {
        return;
    }
    for i in 0..r {
        let t = i as f32 / r as f32;
        let g = 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
        buf[i][0] *= g;
        buf[i][1] *= g;
        let tail = n - 1 - i;
        buf[tail][0] *= g;
        buf[tail][1] *= g;
    }
}

/// Trims `samples` to `[start_frame..end_frame)` with a short 5ms anti-click edge ramp.
pub fn trim_buffer(
    samples: &[[f32; 2]],
    start_frame: usize,
    end_frame: usize,
    sample_rate: f32,
) -> Vec<[f32; 2]> {
    let (s, e) = clamp_range(samples.len(), start_frame, end_frame);
    if s >= e {
        return Vec::new();
    }
    let mut out = samples[s..e].to_vec();
    let sr = sample_rate.max(8000.0);
    let ramp = ((sr * 0.005).round() as usize).min(out.len() / 8);
    apply_edge_ramp(&mut out, ramp);
    out
}

/// Removes `[start_frame..end_frame)` and splices left and right segments with an
/// equal-power cosine crossfade so cuts are completely click-free.
pub fn cut_out_region(
    samples: &[[f32; 2]],
    start_frame: usize,
    end_frame: usize,
    crossfade_ms: f32,
    sample_rate: f32,
) -> Vec<[f32; 2]> {
    if samples.is_empty() {
        return Vec::new();
    }
    let (s, e) = clamp_range(samples.len(), start_frame, end_frame);
    if s >= e {
        return samples.to_vec();
    }
    let left = &samples[..s];
    let right = &samples[e..];
    if left.is_empty() {
        let mut out = right.to_vec();
        let ramp = ((sample_rate.max(8000.0) * 0.005).round() as usize).min(out.len() / 8);
        apply_edge_ramp(&mut out, ramp);
        return out;
    }
    if right.is_empty() {
        let mut out = left.to_vec();
        let ramp = ((sample_rate.max(8000.0) * 0.005).round() as usize).min(out.len() / 8);
        apply_edge_ramp(&mut out, ramp);
        return out;
    }

    let sr = sample_rate.max(8000.0);
    let xf_frames = ((sr * crossfade_ms.max(0.0) / 1000.0).round() as usize)
        .min(left.len())
        .min(right.len());

    let mut out = Vec::with_capacity(left.len() + right.len() - xf_frames);
    out.extend_from_slice(&left[..left.len() - xf_frames]);

    if xf_frames > 0 {
        let left_tail = &left[left.len() - xf_frames..];
        let right_head = &right[..xf_frames];
        for i in 0..xf_frames {
            let t = i as f32 / xf_frames.max(1) as f32;
            let angle = t * std::f32::consts::FRAC_PI_2;
            let g_out = angle.cos();
            let g_in = angle.sin();
            out.push([
                sanitize_sample(left_tail[i][0] * g_out + right_head[i][0] * g_in),
                sanitize_sample(left_tail[i][1] * g_out + right_head[i][1] * g_in),
            ]);
        }
    }

    out.extend_from_slice(&right[xf_frames..]);
    out
}

/// Loops `[start_frame..end_frame)` `repeat_count` times with optional boundary crossfade.
/// If `start_frame == 0 && end_frame == samples.len()`, the whole buffer is looped.
pub fn loop_region(
    samples: &[[f32; 2]],
    start_frame: usize,
    end_frame: usize,
    repeat_count: usize,
    crossfade_ms: f32,
    sample_rate: f32,
) -> Vec<[f32; 2]> {
    if samples.is_empty() {
        return Vec::new();
    }
    let repeats = repeat_count.clamp(1, 100);
    let (s, e) = clamp_range(samples.len(), start_frame, end_frame);
    let segment = if s < e { &samples[s..e] } else { samples };
    if segment.is_empty() {
        return Vec::new();
    }
    if repeats == 1 {
        return segment.to_vec();
    }

    let sr = sample_rate.max(8000.0);
    let xf = ((sr * crossfade_ms.max(0.0) / 1000.0).round() as usize).min(segment.len() / 2);

    let out_cap = segment.len() * repeats - xf * (repeats - 1);
    let mut out = Vec::with_capacity(out_cap);
    out.extend_from_slice(segment);

    for _ in 1..repeats {
        if xf > 0 && out.len() >= xf {
            let tail_start = out.len() - xf;
            for i in 0..xf {
                let t = i as f32 / xf.max(1) as f32;
                let angle = t * std::f32::consts::FRAC_PI_2;
                let g_out = angle.cos();
                let g_in = angle.sin();
                out[tail_start + i][0] =
                    sanitize_sample(out[tail_start + i][0] * g_out + segment[i][0] * g_in);
                out[tail_start + i][1] =
                    sanitize_sample(out[tail_start + i][1] * g_out + segment[i][1] * g_in);
            }
            out.extend_from_slice(&segment[xf..]);
        } else {
            out.extend_from_slice(segment);
        }
    }

    out
}

/// Concatenates 1 or more stereo PCM buffers using the specified transition.
pub fn merge_buffers(
    tracks: &[Vec<[f32; 2]>],
    transition: MergeTransition,
    sample_rate: f32,
) -> Vec<[f32; 2]> {
    let non_empty: Vec<&[[f32; 2]]> = tracks
        .iter()
        .map(|t| t.as_slice())
        .filter(|s| !s.is_empty())
        .collect();
    if non_empty.is_empty() {
        return Vec::new();
    }
    if non_empty.len() == 1 {
        return non_empty[0].to_vec();
    }

    let sr = sample_rate.max(1.0);
    let mut out = non_empty[0].to_vec();

    for next in &non_empty[1..] {
        match transition {
            MergeTransition::Gapless => {
                out.extend_from_slice(next);
            }
            MergeTransition::SilenceGap(secs) => {
                let gap_frames = (sr * secs.max(0.0)).round() as usize;
                out.reserve(gap_frames + next.len());
                out.resize(out.len() + gap_frames, [0.0, 0.0]);
                out.extend_from_slice(next);
            }
            MergeTransition::EqualPowerCrossfade(secs) => {
                let xf = ((sr * secs.max(0.0)).round() as usize)
                    .min(out.len())
                    .min(next.len());
                if xf == 0 {
                    out.extend_from_slice(next);
                } else {
                    let tail_start = out.len() - xf;
                    for i in 0..xf {
                        let t = i as f32 / xf.max(1) as f32;
                        let angle = t * std::f32::consts::FRAC_PI_2;
                        let g_out = angle.cos();
                        let g_in = angle.sin();
                        out[tail_start + i][0] =
                            sanitize_sample(out[tail_start + i][0] * g_out + next[i][0] * g_in);
                        out[tail_start + i][1] =
                            sanitize_sample(out[tail_start + i][1] * g_out + next[i][1] * g_in);
                    }
                    out.extend_from_slice(&next[xf..]);
                }
            }
        }
    }

    out
}

/// Applies smooth raised-cosine fade-in and fade-out in-place.
pub fn apply_fades(
    samples: &mut [[f32; 2]],
    fade_in_secs: f32,
    fade_out_secs: f32,
    sample_rate: f32,
) {
    let n = samples.len();
    if n == 0 {
        return;
    }
    let sr = sample_rate.max(8000.0);
    let fi = ((sr * fade_in_secs.max(0.0)).round() as usize).min(n);
    let fo = ((sr * fade_out_secs.max(0.0)).round() as usize).min(n);

    for (i, frame) in samples.iter_mut().take(fi).enumerate() {
        let t = if fi <= 1 {
            1.0
        } else {
            i as f32 / (fi - 1) as f32
        };
        let g = 0.5 * (1.0 - (std::f32::consts::PI * t).cos());
        frame[0] = sanitize_sample(frame[0] * g);
        frame[1] = sanitize_sample(frame[1] * g);
    }

    if fo > 0 {
        let start = n - fo;
        for (idx, frame) in samples[start..].iter_mut().enumerate() {
            let t = if fo <= 1 {
                1.0
            } else {
                idx as f32 / (fo - 1) as f32
            };
            let g = 0.5 * (1.0 + (std::f32::consts::PI * t).cos());
            frame[0] = sanitize_sample(frame[0] * g);
            frame[1] = sanitize_sample(frame[1] * g);
        }
    }
}

/// Peak-normalizes `samples` in-place so the highest absolute sample hits `target_dbfs`.
/// Safe on silent or NaN-containing buffers.
pub fn normalize_peak(samples: &mut [[f32; 2]], target_dbfs: f32) {
    if samples.is_empty() {
        return;
    }
    let mut peak = 0.0f32;
    for frame in samples.iter() {
        let l = sanitize_sample(frame[0]).abs();
        let r = sanitize_sample(frame[1]).abs();
        if l > peak {
            peak = l;
        }
        if r > peak {
            peak = r;
        }
    }
    if peak < 1e-6 || !peak.is_finite() {
        return;
    }
    let target_amp = 10.0f32.powf(target_dbfs.clamp(-24.0, 0.0) / 20.0);
    let gain = target_amp / peak;
    for frame in samples.iter_mut() {
        frame[0] = (sanitize_sample(frame[0]) * gain).clamp(-1.0, 1.0);
        frame[1] = (sanitize_sample(frame[1]) * gain).clamp(-1.0, 1.0);
    }
}

/// Computes `num_buckets` peak amplitudes in `[0.0, 1.0]` over the visible slice
/// `[view_start_ratio, view_end_ratio]` for fast terminal waveform rendering.
pub fn compute_waveform_peaks(
    samples: &[[f32; 2]],
    num_buckets: usize,
    view_start_ratio: f32,
    view_end_ratio: f32,
) -> Vec<f32> {
    if num_buckets == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![0.0; num_buckets];
    }

    let len = samples.len();
    let r0 = view_start_ratio.clamp(0.0, 1.0);
    let r1 = view_end_ratio.clamp(r0, 1.0);
    let start_idx = ((r0 * len as f32).floor() as usize).min(len.saturating_sub(1));
    let mut end_idx = ((r1 * len as f32).ceil() as usize).min(len);
    if end_idx <= start_idx {
        end_idx = (start_idx + 1).min(len);
    }

    let slice = &samples[start_idx..end_idx];
    let span = slice.len();
    let mut peaks = Vec::with_capacity(num_buckets);

    for b in 0..num_buckets {
        let b_start = (b as f64 * span as f64 / num_buckets as f64).floor() as usize;
        let b_end = (((b + 1) as f64 * span as f64 / num_buckets as f64).ceil() as usize)
            .max(b_start + 1)
            .min(span);
        let mut p = 0.0f32;
        if b_start < span {
            let chunk = &slice[b_start..b_end];
            // Stride large buckets so UI waveform generation stays sub-millisecond on 10-min FLACs.
            let step = (chunk.len() / 256).max(1);
            let mut idx = 0;
            while idx < chunk.len() {
                let l = sanitize_sample(chunk[idx][0]).abs();
                let r = sanitize_sample(chunk[idx][1]).abs();
                let m = l.max(r);
                if m > p {
                    p = m;
                }
                idx += step;
            }
        }
        peaks.push(p.clamp(0.0, 1.0));
    }

    peaks
}

/// Rich per-column stereo & spectral summary for multi-style waveform timelines.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct WaveformBucket {
    pub peak_l: f32,
    pub peak_r: f32,
    pub rms_l: f32,
    pub rms_r: f32,
    pub brightness: f32,
}

/// Computes `num_buckets` stereo peak, RMS, and spectral brightness summaries over
/// `[view_start_ratio, view_end_ratio]` using a fast strided single-pass scan.
pub fn compute_waveform_buckets(
    samples: &[[f32; 2]],
    num_buckets: usize,
    view_start_ratio: f32,
    view_end_ratio: f32,
) -> Vec<WaveformBucket> {
    if num_buckets == 0 {
        return Vec::new();
    }
    if samples.is_empty() {
        return vec![WaveformBucket::default(); num_buckets];
    }

    let len = samples.len();
    let r0 = view_start_ratio.clamp(0.0, 1.0);
    let r1 = view_end_ratio.clamp(r0, 1.0);
    let start_idx = ((r0 * len as f32).floor() as usize).min(len.saturating_sub(1));
    let mut end_idx = ((r1 * len as f32).ceil() as usize).min(len);
    if end_idx <= start_idx {
        end_idx = (start_idx + 1).min(len);
    }

    let slice = &samples[start_idx..end_idx];
    let span = slice.len();
    let mut buckets = Vec::with_capacity(num_buckets);

    for b in 0..num_buckets {
        let b_start = (b as f64 * span as f64 / num_buckets as f64).floor() as usize;
        let b_end = (((b + 1) as f64 * span as f64 / num_buckets as f64).ceil() as usize)
            .max(b_start + 1)
            .min(span);

        if b_start >= span {
            buckets.push(WaveformBucket::default());
            continue;
        }

        let chunk = &slice[b_start..b_end];
        // Stride large buckets to ~128 samples so even 10-min lossless files render in <2ms.
        let step = (chunk.len() / 128).max(1);
        let mut peak_l = 0.0f32;
        let mut peak_r = 0.0f32;
        let mut sum_sq_l = 0.0f32;
        let mut sum_sq_r = 0.0f32;
        let mut sum_sq_m = 0.0f32;
        let mut diff_sum = 0.0f32;
        let mut prev_m: Option<f32> = None;
        let mut count = 0usize;
        let mut diff_count = 0usize;

        let mut idx = 0;
        while idx < chunk.len() {
            let l = sanitize_sample(chunk[idx][0]);
            let r = sanitize_sample(chunk[idx][1]);
            let al = l.abs();
            let ar = r.abs();
            if al > peak_l {
                peak_l = al;
            }
            if ar > peak_r {
                peak_r = ar;
            }
            sum_sq_l += l * l;
            sum_sq_r += r * r;

            let m = 0.5 * (l + r);
            sum_sq_m += m * m;
            // Measure high-frequency energy via adjacent sample slope when contiguous,
            // or step-1 neighbor directly inside `chunk` so striding never aliases pitch.
            let prev_val = if step == 1 {
                prev_m
            } else if idx > 0 {
                let pl = sanitize_sample(chunk[idx - 1][0]);
                let pr = sanitize_sample(chunk[idx - 1][1]);
                Some(0.5 * (pl + pr))
            } else {
                None
            };
            if let Some(pm) = prev_val {
                diff_sum += (m - pm).abs();
                diff_count += 1;
            }
            prev_m = Some(m);
            count += 1;
            idx += step;
        }

        let inv_n = 1.0 / count.max(1) as f32;
        let pl = peak_l.clamp(0.0, 1.0);
        let pr = peak_r.clamp(0.0, 1.0);
        let rms_l = (sum_sq_l * inv_n).sqrt().clamp(0.0, pl);
        let rms_r = (sum_sq_r * inv_n).sqrt().clamp(0.0, pr);
        let rms_m = (sum_sq_m * inv_n).sqrt();
        let brightness = if diff_count > 0 && rms_m > 1e-4 {
            let avg_diff = diff_sum / diff_count as f32;
            // Map normalized first-difference slope into perceptual [0.0, 1.0] spectral warmth.
            ((avg_diff / (rms_m * 1.65)).clamp(0.0, 1.0)).powf(0.85)
        } else {
            0.0
        };

        buckets.push(WaveformBucket {
            peak_l: pl,
            peak_r: pr,
            rms_l,
            rms_r,
            brightness,
        });
    }

    buckets
}

/// Applies the offline EQ / restoration / brickwall-limiter chain to `buffer` in-place.
pub fn apply_processing_chain(buffer: &mut [[f32; 2]], sample_rate: f32, config: &ExportConfig) {
    if buffer.is_empty() {
        return;
    }
    let sr = sample_rate.max(8000.0);

    if config.apply_restoration {
        let gains = if config.apply_eq {
            config.eq_gains
        } else {
            [0.0; 10]
        };
        let hpf = config.apply_eq && config.hpf_30hz;
        let air = config.apply_eq && config.air_boost;
        let mut restorer = LosslessRestorer::new(sr);
        restorer.process_stereo_buffer(buffer, &gains, hpf, air);
    } else if config.apply_eq {
        let max_band_boost = config.eq_gains.iter().copied().fold(0.0f32, f32::max);
        let air_boost_db = if config.air_boost { 3.0 } else { 0.0 };
        let headroom_db = max_band_boost.max(air_boost_db);
        if headroom_db > 0.1 {
            let mult = 10.0f32.powf(-headroom_db / 20.0);
            for frame in buffer.iter_mut() {
                frame[0] = sanitize_sample(frame[0] * mult);
                frame[1] = sanitize_sample(frame[1] * mult);
            }
        }

        let mut filters = Vec::with_capacity(12);
        if config.hpf_30hz {
            filters.push(BiquadFilter::new(
                BiquadFilterType::HighPass,
                30.0,
                0.0,
                1.414,
                sr,
            ));
        }
        for (i, &gain) in config.eq_gains.iter().enumerate() {
            if gain.abs() > 0.05 {
                let ft = if i == 0 {
                    BiquadFilterType::LowShelf
                } else if i == 9 {
                    BiquadFilterType::HighShelf
                } else {
                    BiquadFilterType::Peaking
                };
                filters.push(BiquadFilter::new(ft, ISO_10_BAND_FREQS[i], gain, 1.414, sr));
            }
        }
        if config.air_boost {
            filters.push(BiquadFilter::new(
                BiquadFilterType::HighShelf,
                16000.0,
                3.0,
                0.707,
                sr,
            ));
        }
        if !filters.is_empty() {
            let mut sos = FastSosFilter::new();
            sos.update_filters(&filters);
            sos.process(buffer);
        }
    }

    // Sanitize before limiting/encoding
    for frame in buffer.iter_mut() {
        frame[0] = sanitize_sample(frame[0]);
        frame[1] = sanitize_sample(frame[1]);
    }

    if config.apply_limiter && !config.apply_restoration {
        let mut limiter = BrickwallLimiter::new(sr);
        limiter.threshold = 10.0f32.powf(-1.0 / 20.0); // -1.0 dBTP true-peak ceiling
        limiter.process_offline_compensated(buffer);
    }
}

/// Renders `samples` through the configured EQ/restoration/limiter chain, encodes via
/// `ffmpeg`, and optionally copies metadata tags & embedded cover art from `config.source_path`.
pub fn export_processed_audio(
    samples: &[[f32; 2]],
    sample_rate: f32,
    config: &ExportConfig,
) -> Result<PathBuf, String> {
    if samples.is_empty() {
        return Err("Cannot export empty audio buffer.".to_string());
    }
    let sr = sample_rate.max(8000.0).round() as u32;
    let mut working = samples.to_vec();
    apply_processing_chain(&mut working, sr as f32, config);

    if let Some(parent) = config.output_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create output directory: {}", e))?;
    }

    let out_str = config
        .output_path
        .to_str()
        .ok_or_else(|| "Output path contains invalid Unicode.".to_string())?;
    let sr_str = sr.to_string();

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
        "-nostdin", "-v", "error", "-y", "-f", "f32le", "-ar", &sr_str, "-ac", "2", "-i", "pipe:0",
    ]);

    match config.format {
        ExportFormat::Flac24 => {
            cmd.args([
                "-c:a",
                "flac",
                "-sample_fmt",
                "s32",
                "-compression_level",
                "8",
            ]);
        }
        ExportFormat::Wav24 => {
            cmd.args(["-c:a", "pcm_s24le"]);
        }
        ExportFormat::Mp3_320 => {
            cmd.args(["-c:a", "libmp3lame", "-b:a", "320k"]);
        }
        ExportFormat::Aac256 => {
            cmd.args(["-c:a", "aac", "-b:a", "256k"]);
        }
        ExportFormat::Opus160 => {
            cmd.args(["-c:a", "libopus", "-b:a", "160k"]);
        }
    }

    cmd.arg(out_str)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    let mut proc = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn ffmpeg encoder: {}", e))?;

    if let Some(mut stdin) = proc.stdin.take() {
        // Write in chunks to keep peak memory small while avoiding excessive syscalls.
        let mut chunk_bytes = Vec::with_capacity(8192 * 8);
        for frames in working.chunks(8192) {
            chunk_bytes.clear();
            for frame in frames {
                chunk_bytes.extend_from_slice(&frame[0].to_le_bytes());
                chunk_bytes.extend_from_slice(&frame[1].to_le_bytes());
            }
            stdin
                .write_all(&chunk_bytes)
                .map_err(|e| format!("Failed writing PCM to ffmpeg: {}", e))?;
        }
    }

    let output = proc
        .wait_with_output()
        .map_err(|e| format!("ffmpeg encoder failed to exit: {}", e))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("ffmpeg encoding failed: {}", stderr.trim()));
    }

    if config.preserve_tags {
        if let Some(ref src) = config.source_path {
            if src.exists() {
                if let Ok(mut tags) = read_tags(src) {
                    // Preserve front cover art directly from the source container if present
                    if let Ok(probe) = Probe::open(src) {
                        if let Ok(tagged) = probe.read() {
                            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                                if let Some(pic) = tag.pictures().first() {
                                    tags.cover_art = Some(pic.data().to_vec());
                                }
                            }
                        }
                    }
                    if let Some(ref suffix) = config.title_suffix {
                        let base_title = tags.title.clone().unwrap_or_else(|| {
                            src.file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Track")
                                .to_string()
                        });
                        if !base_title.ends_with(suffix) {
                            tags.title = Some(format!("{} {}", base_title, suffix));
                        }
                    }
                    let _ = write_tags(&config.output_path, &tags);
                }
            }
        }
    }

    Ok(config.output_path.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_buffer(frames: usize, freq: f32, sr: f32, amp: f32) -> Vec<[f32; 2]> {
        (0..frames)
            .map(|i| {
                let s = amp * (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin();
                [s, s]
            })
            .collect()
    }

    #[test]
    fn test_trim_buffer_exact_and_edge_cases() {
        let buf = vec![[0.5, -0.5]; 1000];
        let trimmed = trim_buffer(&buf, 200, 700, 48000.0);
        assert_eq!(trimmed.len(), 500);
        // Interior stays untouched
        assert!((trimmed[250][0] - 0.5).abs() < 1e-5);
        // Inverted range yields same result
        let inverted = trim_buffer(&buf, 700, 200, 48000.0);
        assert_eq!(inverted.len(), 500);
        // Empty input or zero-width range
        assert!(trim_buffer(&[], 0, 10, 48000.0).is_empty());
        assert!(trim_buffer(&buf, 300, 300, 48000.0).is_empty());
        assert!(trim_buffer(&buf, 5000, 9000, 48000.0).is_empty());
    }

    #[test]
    fn test_cut_out_region_crossfade_click_free() {
        let sr = 48000.0;
        let mut buf = vec![[0.6, 0.6]; 10000];
        for f in &mut buf[6000..] {
            *f = [-0.6, -0.6];
        }
        let out = cut_out_region(&buf, 4000, 6000, 10.0, sr);
        // 10ms @ 48kHz = 480 frames crossfade
        assert_eq!(out.len(), 4000 + 4000 - 480);
        assert!(out.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        // Check no huge single-sample jump across splice
        let splice_start = 4000 - 480;
        for i in splice_start..(splice_start + 479) {
            let diff = (out[i + 1][0] - out[i][0]).abs();
            assert!(diff < 0.05, "Click detected at frame {}: diff={}", i, diff);
        }
    }

    #[test]
    fn test_cut_out_edge_cases() {
        let buf = vec![[0.5, 0.5]; 200];
        assert!(cut_out_region(&[], 0, 50, 10.0, 48000.0).is_empty());
        assert_eq!(cut_out_region(&buf, 50, 50, 10.0, 48000.0).len(), 200);
        assert!(cut_out_region(&buf, 0, 200, 10.0, 48000.0).is_empty());
        assert_eq!(cut_out_region(&buf, 0, 50, 10.0, 48000.0).len(), 150);
        assert_eq!(cut_out_region(&buf, 150, 200, 10.0, 48000.0).len(), 150);
    }

    #[test]
    fn test_loop_region_repeat_count_and_crossfade() {
        let sr = 48000.0;
        let buf = sine_buffer(2000, 440.0, sr, 0.5);
        let no_xf = loop_region(&buf, 500, 1500, 3, 0.0, sr);
        assert_eq!(no_xf.len(), 3000);

        let with_xf = loop_region(&buf, 500, 1500, 3, 5.0, sr);
        // 5ms @ 48kHz = 240 frames overlap per join (2 joins)
        assert_eq!(with_xf.len(), 3000 - 480);
        assert!(with_xf.iter().all(|f| f[0].is_finite()));
        assert!(loop_region(&[], 0, 10, 3, 5.0, sr).is_empty());
    }

    #[test]
    fn test_merge_buffers_all_transitions() {
        let sr = 1000.0;
        let a = vec![[0.4, 0.4]; 500];
        let b = vec![[0.2, 0.2]; 400];

        let gapless = merge_buffers(&[a.clone(), b.clone()], MergeTransition::Gapless, sr);
        assert_eq!(gapless.len(), 900);

        let silence = merge_buffers(
            &[a.clone(), b.clone()],
            MergeTransition::SilenceGap(0.5),
            sr,
        );
        assert_eq!(silence.len(), 1400);
        assert_eq!(silence[600], [0.0, 0.0]);

        let xfade = merge_buffers(&[a, b], MergeTransition::EqualPowerCrossfade(0.2), sr);
        assert_eq!(xfade.len(), 700);
        assert!(xfade.iter().all(|f| f[0].is_finite()));
        assert!(merge_buffers(&[], MergeTransition::Gapless, sr).is_empty());
    }

    #[test]
    fn test_fades_and_normalize_peak() {
        let mut buf = vec![[0.25, -0.25]; 1000];
        apply_fades(&mut buf, 0.01, 0.01, 10000.0); // 100-frame fades
        assert!(buf[0][0].abs() < 1e-4);
        assert!(buf[999][0].abs() < 1e-4);
        assert!((buf[500][0] - 0.25).abs() < 1e-4);

        normalize_peak(&mut buf, -1.0);
        let peak = buf
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0f32, f32::max);
        let target = 10.0f32.powf(-1.0 / 20.0);
        assert!(
            (peak - target).abs() < 0.01,
            "Expected peak ~{}, got {}",
            target,
            peak
        );

        // Silent buffer stays silent without NaN
        let mut silent = vec![[0.0, 0.0]; 100];
        normalize_peak(&mut silent, -1.0);
        assert_eq!(silent[50], [0.0, 0.0]);
    }

    #[test]
    fn test_compute_waveform_peaks_bounds_and_zoom() {
        let mut buf = vec![[0.1, 0.1]; 1000];
        for f in &mut buf[500..600] {
            *f = [0.9, -0.9];
        }
        let peaks = compute_waveform_peaks(&buf, 20, 0.0, 1.0);
        assert_eq!(peaks.len(), 20);
        assert!(peaks.iter().all(|&p| (0.0..=1.0).contains(&p)));
        assert!(peaks[10] > 0.85);
        assert!(peaks[0] < 0.2);

        let zoomed = compute_waveform_peaks(&buf, 10, 0.5, 0.6);
        assert_eq!(zoomed.len(), 10);
        assert!(zoomed.iter().all(|&p| p > 0.85));

        assert_eq!(compute_waveform_peaks(&[], 10, 0.0, 1.0), vec![0.0; 10]);
        assert!(compute_waveform_peaks(&buf, 0, 0.0, 1.0).is_empty());
    }

    #[test]
    fn test_compute_waveform_buckets_stereo_rms_and_brightness() {
        // Stereo separation: L loud, R quiet
        let stereo = vec![[0.8, 0.1]; 256];
        let buckets = compute_waveform_buckets(&stereo, 4, 0.0, 1.0);
        assert_eq!(buckets.len(), 4);
        for b in &buckets {
            assert!(b.peak_l > 0.75 && b.peak_r < 0.15);
            assert!(b.rms_l <= b.peak_l + 1e-5 && b.rms_r <= b.peak_r + 1e-5);
            assert!((0.0..=1.0).contains(&b.peak_l));
            assert!((0.0..=1.0).contains(&b.peak_r));
            assert!((0.0..=1.0).contains(&b.brightness));
        }

        // Brightness ordering: low bass sine < high treble sine
        let sr = 48000.0;
        let bass = sine_buffer(4096, 80.0, sr, 0.7);
        let treble = sine_buffer(4096, 12000.0, sr, 0.7);
        let bass_b = compute_waveform_buckets(&bass, 4, 0.0, 1.0);
        let treble_b = compute_waveform_buckets(&treble, 4, 0.0, 1.0);
        let avg_bass: f32 = bass_b.iter().map(|b| b.brightness).sum::<f32>() / bass_b.len() as f32;
        let avg_treble: f32 =
            treble_b.iter().map(|b| b.brightness).sum::<f32>() / treble_b.len() as f32;
        assert!(
            avg_treble > avg_bass + 0.3,
            "Treble brightness ({:.3}) should exceed bass ({:.3})",
            avg_treble,
            avg_bass
        );

        // Edge cases
        assert!(compute_waveform_buckets(&bass, 0, 0.0, 1.0).is_empty());
        assert_eq!(
            compute_waveform_buckets(&[], 3, 0.0, 1.0),
            vec![WaveformBucket::default(); 3]
        );
    }

    #[test]
    fn test_apply_processing_chain_eq_and_limiter_safe() {
        let sr = 48000.0;
        let mut buf = sine_buffer(4096, 1000.0, sr, 0.9);
        let cfg = ExportConfig {
            output_path: PathBuf::from("unused.flac"),
            source_path: None,
            format: ExportFormat::Flac24,
            apply_eq: true,
            eq_gains: [6.0, 4.0, 2.0, 0.0, 0.0, 6.0, 3.0, 2.0, 4.0, 6.0],
            hpf_30hz: true,
            air_boost: true,
            apply_restoration: false,
            apply_limiter: true,
            preserve_tags: false,
            title_suffix: None,
        };
        apply_processing_chain(&mut buf, sr, &cfg);
        assert!(buf.iter().all(|f| f[0].is_finite() && f[1].is_finite()));
        let peak = buf
            .iter()
            .map(|f| f[0].abs().max(f[1].abs()))
            .fold(0.0f32, f32::max);
        assert!(
            peak <= 1.0,
            "Limiter must prevent digital clipping: peak={}",
            peak
        );
    }
}
