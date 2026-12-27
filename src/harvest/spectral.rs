//! Pure Rust Spectral Cutoff & Fake Lossless Analyzer (Spectral v2).
//!
//! Decodes audio streams (full files or growing `.part` transfers) using Symphonia
//! and analyzes frequency distribution using a 4096-point Hann-windowed RustFFT with:
//! - True 0.0 dB peak normalization (mean power per bin across active frames)
//! - RMS active-frame gating (`>= -35 dBFS`) to ignore silent/quiet intros
//! - Multi-window sampling (15% / 50% / 80%) for full files
//! - Brickwall cliff-slope + dead-zone floor discrimination so warm acoustic/vinyl
//!   recordings with natural high-frequency rolloff are never falsely flagged as fakes
//! - 3-tier `SpectralConfidence` (`ConfirmedAuthentic`, `Inconclusive`, `ConfirmedFake`)
//!   to safely gate mid-download aborts
//! - Hi-Res upsample detection (`is_upsampled_hires`) for 88.2/96/192 kHz containers

use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Cursor;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::DecoderOptions;
use symphonia::core::errors::Error;
use symphonia::core::formats::{FormatOptions, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

/// 4096-point FFT (~10.77 Hz/bin at 44.1 kHz) for crisp brickwall shelf detection.
const FFT_SIZE: usize = 4096;
const FFT_STEP: usize = FFT_SIZE / 2; // 50% overlap

/// Active-frame RMS gate: `-35 dBFS` linear amplitude (`10^(-35/20)`).
const ACTIVE_RMS_GATE: f32 = 0.017_782_794;

/// Minimum seconds of active (`>= -35 dBFS`) audio required before returning
/// `SpectralConfidence::ConfirmedFake` (protects mid-stream aborts on quiet intros).
pub const MIN_ACTIVE_SECONDS_FOR_CONFIRMED_FAKE: f32 = 5.0;

/// Minimum brickwall drop (dB over a ~1.5 kHz transition band) that distinguishes
/// a lossy encoder lowpass shelf from a natural warm acoustic/vinyl rolloff.
const BRICKWALL_CLIFF_MIN_DB: f32 = 22.0;

/// Maximum median power (dB relative to peak) in the dead zone above the cutoff
/// required to confirm digital silence from a lossy encoder.
const DEAD_ZONE_MAX_DB: f32 = -72.0;

/// Cutoff threshold below which a confirmed brickwall lossless container is
/// aborted mid-stream (`18.8 kHz` reliably catches 128k / 160k / 192k MP3 & low AAC/Opus).
const MID_STREAM_FAKE_CUTOFF_MAX_HZ: f32 = 18_800.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SpectralConfidence {
    /// Spectral energy clearly confirms genuine lossless audio (or natural warm rolloff).
    ConfirmedAuthentic,
    /// Not enough active audio (`< 5s`) or borderline high-bitrate shelf — do NOT mid-stream abort.
    #[default]
    Inconclusive,
    /// Lossless container with `>= 5s` active audio, sharp brickwall cliff (`>= 22 dB`),
    /// deep digital dead zone (`<= -72 dB`), and cutoff below `18.8 kHz`. Safe to abort mid-stream.
    ConfirmedFake,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum QualityVerdict {
    TrueLosslessHiRes,
    TrueLosslessCD,
    NearLossless320k,
    LossyCutoff(u32),
    FakeLossless(u32),
}

impl QualityVerdict {
    pub fn description(&self) -> String {
        match self {
            QualityVerdict::TrueLosslessHiRes => {
                "TRUE LOSSLESS (Hi-Res Audio: Energy extends beyond 22 kHz)".to_string()
            }
            QualityVerdict::TrueLosslessCD => {
                "TRUE LOSSLESS (Standard CD: Full bandwidth up to ~21 kHz)".to_string()
            }
            QualityVerdict::NearLossless320k => {
                "NEAR-LOSSLESS (High-Bitrate MP3/AAC: Sharp brickwall ~20 kHz)".to_string()
            }
            QualityVerdict::LossyCutoff(hz) => {
                format!(
                    "COMPRESSED LOSSY (Cutoff at ~{} Hz, ~128-192 kbps quality)",
                    hz
                )
            }
            QualityVerdict::FakeLossless(hz) => {
                format!(
                    "FAKE LOSSLESS DETECTED (Lossless container with lossy ~{} Hz cutoff)",
                    hz
                )
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpectralAnalysisResult {
    pub sample_rate: u32,
    pub cutoff_freq_hz: f32,
    pub dynamic_range_db: f32,
    pub verdict: QualityVerdict,
    /// Sharpest spectral drop across a 1.5 kHz band in `13.5 kHz..Nyquist`.
    #[serde(default)]
    pub cliff_drop_db: f32,
    /// Median dB level in the dead zone `(cutoff + 1.2 kHz)..(Nyquist - 0.5 kHz)`.
    #[serde(default)]
    pub dead_zone_db: f32,
    /// Seconds of non-silent (`>= -35 dBFS`) audio actually analyzed.
    #[serde(default)]
    pub active_seconds: f32,
    /// 3-tier confidence level used to gate mid-stream aborts safely.
    #[serde(default)]
    pub confidence: SpectralConfidence,
    /// True if `sample_rate >= 88.2 kHz` yet ultrasonic band (`> 22.5 kHz`) is dead (`< -80 dB`).
    #[serde(default)]
    pub is_upsampled_hires: bool,
}

impl SpectralAnalysisResult {
    /// Helper for metadata-based heuristic estimates when a remote file is not yet on disk.
    pub fn heuristic(
        sample_rate: u32,
        cutoff_freq_hz: f32,
        dynamic_range_db: f32,
        verdict: QualityVerdict,
    ) -> Self {
        Self {
            sample_rate,
            cutoff_freq_hz,
            dynamic_range_db,
            verdict,
            cliff_drop_db: 0.0,
            dead_zone_db: 0.0,
            active_seconds: 0.0,
            confidence: SpectralConfidence::Inconclusive,
            is_upsampled_hires: false,
        }
    }

    /// Returns `true` strictly when this analysis has enough evidence to abort a FLAC mid-stream.
    pub fn should_abort_mid_stream(&self) -> bool {
        self.confidence == SpectralConfidence::ConfirmedFake
    }

    /// Plain-English confidence label suitable for user-facing inspection views.
    pub fn confidence_label(&self) -> &'static str {
        if self.active_seconds <= 0.0 {
            "Metadata heuristic only (not spectrally measured)"
        } else {
            match self.confidence {
                SpectralConfidence::ConfirmedFake => "High confidence (possible transcode)",
                SpectralConfidence::ConfirmedAuthentic => "High confidence (no brickwall cutoff)",
                SpectralConfidence::Inconclusive => "Inconclusive",
            }
        }
    }

    /// Supporting numerical evidence for the verdict & confidence tier.
    pub fn evidence_summary(&self) -> String {
        if self.active_seconds <= 0.0 {
            return format!(
                "{} — estimate from file metadata (~{:.1} kHz expected); press [V] after download to measure spectrum",
                self.confidence_label(),
                self.cutoff_freq_hz / 1000.0
            );
        }
        let hires_note = if self.is_upsampled_hires {
            " · dead ultrasonic band above 22.5 kHz"
        } else {
            ""
        };
        format!(
            "{} — cutoff ~{:.1} kHz · cliff {:.1} dB · floor {:.1} dB · {:.1}s active{}",
            self.confidence_label(),
            self.cutoff_freq_hz / 1000.0,
            self.cliff_drop_db,
            self.dead_zone_db,
            self.active_seconds,
            hires_note
        )
    }
}

/// Computes the 0.0 dB-normalized mean power spectrum (in dB) over RMS-gated active frames.
/// Returns `(power_db, active_seconds, active_frame_count)`.
#[cfg(test)]
pub(crate) fn compute_normalized_spectrum_db(
    samples: &[f32],
    sample_rate: u32,
) -> (Vec<f32>, f32, usize) {
    compute_normalized_spectrum_db_channels(&[samples], sample_rate)
}

fn compute_normalized_spectrum_db_channels(
    channels: &[&[f32]],
    sample_rate: u32,
) -> (Vec<f32>, f32, usize) {
    let valid_channels: Vec<&[f32]> = channels
        .iter()
        .copied()
        .filter(|c| c.len() >= FFT_SIZE)
        .collect();
    if valid_channels.is_empty() || sample_rate == 0 {
        return (Vec::new(), 0.0, 0);
    }

    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(FFT_SIZE);

    // 4-term Blackman-Harris window (-92 dB sidelobe suppression) prevents bass energy
    // leakage from raising the high-frequency dead-zone floor during brickwall detection.
    let window: Vec<f32> = (0..FFT_SIZE)
        .map(|i| {
            let x = 2.0 * std::f32::consts::PI * i as f32 / (FFT_SIZE - 1) as f32;
            0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
        })
        .collect();

    let num_bins = FFT_SIZE / 2;
    let mut power_accum = vec![0.0f64; num_bins];
    let mut active_frames: usize = 0;

    // Limit total processed active time steps so very long tracks remain instant (<15ms).
    const MAX_ACTIVE_FRAMES: usize = 1200;

    let mut buffer = vec![Complex::new(0.0f32, 0.0f32); FFT_SIZE];
    let min_len = valid_channels.iter().map(|c| c.len()).min().unwrap_or(0);
    let mut offset = 0;

    while offset + FFT_SIZE <= min_len && active_frames < MAX_ACTIVE_FRAMES {
        let mut frame_had_signal = false;
        for ch in &valid_channels {
            let frame = &ch[offset..offset + FFT_SIZE];

            // Reject corrupt float PCM frames containing NaN, Inf, or absurd overflow spikes.
            if frame.iter().any(|&s| !s.is_finite() || s.abs() > 1.0e6) {
                continue;
            }

            // RMS loudness gate: skip silent/near-silent frames (`< -35 dBFS`).
            let sum_sq: f64 = frame.iter().map(|&s| (s as f64) * (s as f64)).sum();
            let rms = (sum_sq / FFT_SIZE as f64).sqrt() as f32;
            if rms.is_finite() && rms >= ACTIVE_RMS_GATE {
                for i in 0..FFT_SIZE {
                    buffer[i] = Complex::new(frame[i] * window[i], 0.0);
                }
                fft.process(&mut buffer);

                if buffer
                    .iter()
                    .take(num_bins)
                    .all(|c| c.norm_sqr().is_finite())
                {
                    for (b, acc) in power_accum.iter_mut().enumerate() {
                        *acc += buffer[b].norm_sqr() as f64;
                    }
                    frame_had_signal = true;
                }
            }
        }
        if frame_had_signal {
            active_frames += 1;
        }

        offset += FFT_STEP;
    }

    if active_frames == 0 {
        return (Vec::new(), 0.0, 0);
    }

    let inv_frames = 1.0 / (active_frames * valid_channels.len()) as f64;
    let mut mean_power = vec![0.0f64; num_bins];
    let mut max_mean_power = 1e-20f64;
    for b in 0..num_bins {
        let mp = power_accum[b] * inv_frames;
        mean_power[b] = mp;
        // Ignore DC bin (0) when locating peak signal power.
        if b >= 1 && mp > max_mean_power {
            max_mean_power = mp;
        }
    }

    let mut power_db = vec![-120.0f32; num_bins];
    for (b, &mp) in mean_power.iter().enumerate() {
        let ratio = (mp / max_mean_power).max(1e-12);
        power_db[b] = (10.0 * ratio.log10()) as f32;
    }

    let active_seconds = (active_frames as f32 * FFT_STEP as f32) / sample_rate as f32;
    (power_db, active_seconds, active_frames)
}

/// Computes the mean linear power (expressed in dB) across bins covering `[low_hz, high_hz]`.
fn band_mean_db(power_db: &[f32], bin_hz: f32, low_hz: f32, high_hz: f32) -> Option<f32> {
    if power_db.is_empty() || bin_hz <= 0.0 || high_hz <= low_hz {
        return None;
    }
    let start = ((low_hz / bin_hz).floor().max(1.0)) as usize;
    let end = ((high_hz / bin_hz).ceil() as usize).min(power_db.len());
    if start >= end {
        return None;
    }
    let mut sum_lin = 0.0f64;
    for &db in &power_db[start..end] {
        sum_lin += 10.0f64.powf(db as f64 / 10.0);
    }
    let mean_lin = (sum_lin / (end - start) as f64).max(1e-12);
    Some((10.0 * mean_lin.log10()) as f32)
}

/// Computes the median dB across bins covering `[low_hz, high_hz]`.
fn band_median_db(power_db: &[f32], bin_hz: f32, low_hz: f32, high_hz: f32) -> Option<f32> {
    if power_db.is_empty() || bin_hz <= 0.0 || high_hz <= low_hz {
        return None;
    }
    let start = ((low_hz / bin_hz).floor().max(1.0)) as usize;
    let end = ((high_hz / bin_hz).ceil() as usize).min(power_db.len());
    if start >= end {
        return None;
    }
    let mut slice: Vec<f32> = power_db[start..end].to_vec();
    slice.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    Some(slice[slice.len() / 2])
}

/// Analyzes raw mono PCM floating-point samples to determine high-frequency cutoff,
/// brickwall cliff slope, dead-zone floor, Hi-Res authenticity, and 3-tier confidence.
pub fn analyze_samples(
    samples: &[f32],
    sample_rate: u32,
    is_lossless_container: bool,
) -> SpectralAnalysisResult {
    analyze_channels(&[samples], sample_rate, is_lossless_container)
}

fn analyze_channels(
    channels: &[&[f32]],
    sample_rate: u32,
    is_lossless_container: bool,
) -> SpectralAnalysisResult {
    let (power_db, active_seconds, active_frames) =
        compute_normalized_spectrum_db_channels(channels, sample_rate);

    if active_frames == 0 || power_db.is_empty() {
        return SpectralAnalysisResult {
            sample_rate,
            cutoff_freq_hz: 0.0,
            dynamic_range_db: 0.0,
            verdict: if is_lossless_container {
                QualityVerdict::TrueLosslessCD
            } else {
                QualityVerdict::LossyCutoff(0)
            },
            cliff_drop_db: 0.0,
            dead_zone_db: 0.0,
            active_seconds: 0.0,
            confidence: SpectralConfidence::Inconclusive,
            is_upsampled_hires: false,
        };
    }

    let bin_hz = sample_rate as f32 / FFT_SIZE as f32;
    let nyquist = sample_rate as f32 / 2.0;

    // Low-sample-rate audio (< 40 kHz, e.g. 8/16/22.05/32 kHz) naturally has Nyquist <= 16 kHz.
    // Clamp scan bounds below Nyquist and never flag valid low-rate PCM as a fake MP3 transcode.
    if sample_rate < 40_000 {
        let floor_hz = (nyquist * 0.25).max(500.0);
        let mut cutoff_hz = floor_hz;
        let mut probe_f = (nyquist - 200.0).max(floor_hz);
        while probe_f >= floor_hz {
            let is_active = band_mean_db(
                &power_db,
                bin_hz,
                (probe_f - 150.0).max(bin_hz),
                probe_f + 150.0,
            )
            .map(|db| db >= -62.0)
            .unwrap_or(false);
            if is_active {
                cutoff_hz = probe_f.min(nyquist);
                break;
            }
            probe_f -= 200.0;
        }
        return SpectralAnalysisResult {
            sample_rate,
            cutoff_freq_hz: cutoff_hz.min(nyquist),
            dynamic_range_db: 0.0,
            verdict: if is_lossless_container {
                QualityVerdict::TrueLosslessCD
            } else {
                QualityVerdict::LossyCutoff(cutoff_hz.min(nyquist).round() as u32)
            },
            cliff_drop_db: 0.0,
            dead_zone_db: -40.0,
            active_seconds,
            confidence: if active_seconds >= 2.0 {
                SpectralConfidence::ConfirmedAuthentic
            } else {
                SpectralConfidence::Inconclusive
            },
            is_upsampled_hires: false,
        };
    }

    // 1. Cutoff frequency: scan downward from Nyquist-300 Hz to 10 kHz in 200 Hz steps
    //    requiring 2 consecutive 350 Hz bands >= -62 dB (prevents isolated MP3 sfb21 spikes
    //    from masking a dead upper spectrum). Single-tone high-freq signals (e.g. 21 kHz test
    //    tone) still match via the single-band fallback when no brickwall cliff is present.
    const CUTOFF_THRESHOLD_DB: f32 = -62.0;
    let mut cutoff_hz = 10_000.0f32;
    let mut single_band_cutoff_hz = 10_000.0f32;
    let mut prev_above_thresh = false;
    let mut probe_f = (nyquist - 300.0).max(10_000.0);
    while probe_f >= 10_000.0 {
        let is_active = band_mean_db(&power_db, bin_hz, probe_f - 175.0, probe_f + 175.0)
            .map(|db| db >= CUTOFF_THRESHOLD_DB)
            .unwrap_or(false);
        if is_active {
            if single_band_cutoff_hz <= 10_000.0 {
                single_band_cutoff_hz = probe_f;
            }
            if prev_above_thresh {
                cutoff_hz = probe_f + 200.0;
                break;
            }
        }
        prev_above_thresh = is_active;
        probe_f -= 200.0;
    }
    if cutoff_hz <= 10_000.0 && single_band_cutoff_hz > 10_000.0 {
        cutoff_hz = single_band_cutoff_hz;
    }

    // 2. Brickwall cliff slope: steepest drop across a 1.5 kHz transition in 13.5 kHz..min(Nyquist-1.2k, 21.5k)
    //    (only where the pre-shelf band carries real audio > -68 dB so noise jitter is ignored).
    let mut max_cliff_db = 0.0f32;
    let mut cliff_freq_hz = cutoff_hz;
    let cliff_start = 13_500.0f32;
    let cliff_end = (nyquist - 1_200.0).min(21_500.0);
    let mut f = cliff_start;
    while f <= cliff_end {
        if let (Some(below), Some(above)) = (
            band_mean_db(&power_db, bin_hz, f - 1_000.0, f),
            band_median_db(&power_db, bin_hz, f + 400.0, f + 1_500.0),
        ) {
            if below > -68.0 {
                let drop = below - above;
                if drop > max_cliff_db {
                    max_cliff_db = drop;
                    cliff_freq_hz = f;
                }
            }
        }
        f += 250.0;
    }

    // 3. Dead-zone floor: median energy above the detected shelf (or cutoff) up to Nyquist-500 Hz.
    //    When a sharp brickwall cliff (>= 22 dB) drops directly into digital silence (<= -72 dB)
    //    across the upper spectrum, anchor `cutoff_hz` to `cliff_freq_hz` so isolated LAME sfb21
    //    aliasing blips near 20 kHz cannot hide a 16 kHz / 18 kHz MP3 transcode.
    let cliff_dead_low = cliff_freq_hz + 1_000.0;
    let dead_high = (nyquist - 500.0).max(cliff_dead_low);
    let cliff_dead_zone_db =
        if max_cliff_db >= BRICKWALL_CLIFF_MIN_DB && dead_high - cliff_dead_low >= 400.0 {
            band_median_db(&power_db, bin_hz, cliff_dead_low, dead_high).unwrap_or(-20.0)
        } else {
            0.0
        };

    let dead_zone_db =
        if max_cliff_db >= BRICKWALL_CLIFF_MIN_DB && cliff_dead_zone_db <= DEAD_ZONE_MAX_DB {
            cutoff_hz = cutoff_hz.min(cliff_freq_hz);
            cliff_dead_zone_db
        } else {
            let dead_low = cutoff_hz + 1_200.0;
            let dh = (nyquist - 500.0).max(dead_low);
            if dh - dead_low >= 400.0 {
                band_median_db(&power_db, bin_hz, dead_low, dh).unwrap_or(-20.0)
            } else {
                band_median_db(
                    &power_db,
                    bin_hz,
                    (nyquist - 1_500.0).max(10_000.0),
                    nyquist - 200.0,
                )
                .unwrap_or(-20.0)
            }
        };

    // 4. Hi-Res upsample check: container claims >= 88.2 kHz, yet 22.5 kHz..(Nyquist-1k) is dead.
    let is_upsampled_hires = if sample_rate >= 88_200 && active_seconds >= 1.5 {
        let ultra_high = (nyquist - 1_000.0).min(44_000.0);
        if let Some(ultra_db) = band_median_db(&power_db, bin_hz, 22_500.0, ultra_high) {
            cutoff_hz < 22_500.0 && ultra_db < -80.0
        } else {
            false
        }
    } else {
        false
    };

    let min_db = power_db.iter().copied().fold(0.0f32, f32::min);
    let dynamic_range_db = -min_db;

    let has_brickwall_signature =
        max_cliff_db >= BRICKWALL_CLIFF_MIN_DB && dead_zone_db <= DEAD_ZONE_MAX_DB;

    let verdict = if cutoff_hz >= 22_500.0 && !is_upsampled_hires {
        QualityVerdict::TrueLosslessHiRes
    } else if cutoff_hz >= 20_200.0 {
        QualityVerdict::TrueLosslessCD
    } else if cutoff_hz >= 19_200.0 && has_brickwall_signature {
        QualityVerdict::NearLossless320k
    } else if has_brickwall_signature && cutoff_hz < 19_200.0 {
        if is_lossless_container {
            QualityVerdict::FakeLossless(cutoff_hz as u32)
        } else {
            QualityVerdict::LossyCutoff(cutoff_hz as u32)
        }
    } else if !is_lossless_container && cutoff_hz < 19_500.0 {
        QualityVerdict::LossyCutoff(cutoff_hz as u32)
    } else {
        // Warm natural rolloff (acoustic, vintage vinyl, mellow jazz) with NO brickwall shelf.
        QualityVerdict::TrueLosslessCD
    };

    // 5. 3-tier Confidence Classifier:
    //    `ConfirmedFake` is strictly gated on lossless container + >=5.0s active audio +
    //    sharp brickwall cliff + deep digital dead zone + cutoff < 18.8 kHz.
    let confidence = if active_seconds < MIN_ACTIVE_SECONDS_FOR_CONFIRMED_FAKE {
        if !is_upsampled_hires
            && matches!(
                verdict,
                QualityVerdict::TrueLosslessHiRes | QualityVerdict::TrueLosslessCD
            )
            && cutoff_hz >= 20_200.0
            && active_seconds >= 1.5
        {
            SpectralConfidence::ConfirmedAuthentic
        } else {
            SpectralConfidence::Inconclusive
        }
    } else if is_lossless_container
        && has_brickwall_signature
        && cutoff_hz < MID_STREAM_FAKE_CUTOFF_MAX_HZ
    {
        SpectralConfidence::ConfirmedFake
    } else if !is_upsampled_hires
        && matches!(
            verdict,
            QualityVerdict::TrueLosslessHiRes | QualityVerdict::TrueLosslessCD
        )
    {
        SpectralConfidence::ConfirmedAuthentic
    } else {
        // Borderline 18.8-20.2 kHz (e.g. 256k/320k MP3), upsampled Hi-Res, or lossy container.
        SpectralConfidence::Inconclusive
    };

    SpectralAnalysisResult {
        sample_rate,
        cutoff_freq_hz: cutoff_hz,
        dynamic_range_db,
        verdict,
        cliff_drop_db: max_cliff_db,
        dead_zone_db,
        active_seconds,
        confidence,
        is_upsampled_hires,
    }
}

/// Decodes up to `max_samples` mono f32 samples from the current position of `format`,
/// stopping gracefully on `UnexpectedEof` (required for growing `.part` files).
fn decode_window(
    format: &mut Box<dyn symphonia::core::formats::FormatReader>,
    decoder: &mut Box<dyn symphonia::core::codecs::Decoder>,
    track_id: u32,
    max_samples: usize,
    out_l: &mut Vec<f32>,
    out_r: &mut Vec<f32>,
    graceful_partial: bool,
) -> Result<(), String> {
    let target_len = out_l.len().saturating_add(max_samples);
    let mut consecutive_decode_errors = 0u32;
    let mut reset_retries = 0u32;

    while out_l.len() < target_len {
        let packet = match format.next_packet() {
            Ok(p) => {
                reset_retries = 0;
                p
            }
            Err(Error::IoError(ref e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(Error::IoError(_)) if graceful_partial => break,
            Err(Error::ResetRequired) => {
                reset_retries += 1;
                if reset_retries >= 8 {
                    if graceful_partial {
                        break;
                    }
                    return Err("Stream exceeded ResetRequired retry limit".to_string());
                }
                decoder.reset();
                continue;
            }
            Err(_) if graceful_partial => break,
            Err(e) => return Err(format!("Stream error: {}", e)),
        };

        if packet.track_id() != track_id {
            continue;
        }

        let decoded = match decoder.decode(&packet) {
            Ok(d) => {
                consecutive_decode_errors = 0;
                d
            }
            Err(Error::DecodeError(_)) => {
                consecutive_decode_errors += 1;
                if graceful_partial && consecutive_decode_errors >= 3 {
                    // Hit the truncated tail of a growing `.part` file.
                    break;
                }
                continue;
            }
            Err(_) if graceful_partial => break,
            Err(e) => return Err(format!("Decode failure: {}", e)),
        };

        let raw_channels = decoded.spec().channels.count();
        if decoded.frames() == 0 || raw_channels == 0 {
            continue;
        }

        let mut sample_buf = SampleBuffer::<f32>::new(decoded.capacity() as u64, *decoded.spec());
        sample_buf.copy_interleaved_ref(decoded);

        let frame_samples = sample_buf.samples();
        // Keep Left & Right channels separate so linear per-channel FFT preserves
        // out-of-phase stereo high frequencies with zero nonlinear distortion.
        for chunk in frame_samples.chunks(raw_channels) {
            out_l.push(chunk[0]);
            if raw_channels >= 2 {
                out_r.push(chunk[1]);
            }
            if out_l.len() >= target_len {
                break;
            }
        }
    }

    Ok(())
}

/// Analyzes an audio stream provided via `MediaSourceStream`.
/// For seekable full-length tracks (> 45s), samples 3 distributed windows (15%, 50%, 80%)
/// so quiet intros or outros never bias the spectral verdict.
pub fn analyze_media_source(
    mss: MediaSourceStream,
    hint: &Hint,
    is_lossless: bool,
) -> Result<SpectralAnalysisResult, String> {
    analyze_media_source_inner(mss, hint, is_lossless, false)
}

fn analyze_media_source_inner(
    mss: MediaSourceStream,
    hint: &Hint,
    is_lossless: bool,
    graceful_partial: bool,
) -> Result<SpectralAnalysisResult, String> {
    let probed = symphonia::default::get_probe()
        .format(
            hint,
            mss,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|e| format!("Unsupported container format: {}", e))?;

    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != symphonia::core::codecs::CODEC_TYPE_NULL)
        .ok_or_else(|| "No supported audio tracks found".to_string())?;

    let track_id = track.id;
    let sample_rate = track.codec_params.sample_rate.unwrap_or(44100);
    if sample_rate == 0 || sample_rate > 768_000 {
        return Err(format!(
            "Unsupported or corrupt sample rate: {} Hz",
            sample_rate
        ));
    }
    let total_frames = track.codec_params.n_frames;

    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("Unsupported codec: {}", e))?;

    let cap = (sample_rate as usize).saturating_mul(30).min(2_000_000);
    let mut samples_l: Vec<f32> = Vec::with_capacity(cap);
    let mut samples_r: Vec<f32> = Vec::new();

    // Full-file multi-window sampling (15%, 50%, 80%, 12s each) when total duration > 45s.
    let total_secs = total_frames.map(|n| n as f64 / sample_rate as f64);
    let mut any_seek_ok = false;
    let used_multi_window = if !graceful_partial {
        if let Some(dur) = total_secs.filter(|&d| d > 45.0) {
            let window_samples = (sample_rate as usize).saturating_mul(12).min(1_000_000);
            for frac in [0.15f64, 0.50f64, 0.80f64] {
                let target_sec = dur * frac;
                let seek_time = Time::new(target_sec as u64, target_sec.fract());
                if format
                    .seek(
                        SeekMode::Coarse,
                        SeekTo::Time {
                            time: seek_time,
                            track_id: Some(track_id),
                        },
                    )
                    .is_ok()
                {
                    decoder.reset();
                    any_seek_ok = true;
                    let _ = decode_window(
                        &mut format,
                        &mut decoder,
                        track_id,
                        window_samples,
                        &mut samples_l,
                        &mut samples_r,
                        true,
                    );
                }
            }
            any_seek_ok && samples_l.len() >= FFT_SIZE
        } else {
            false
        }
    } else {
        false
    };

    if !used_multi_window {
        if any_seek_ok {
            let _ = format.seek(
                SeekMode::Coarse,
                SeekTo::Time {
                    time: Time::new(0, 0.0),
                    track_id: Some(track_id),
                },
            );
            decoder.reset();
            samples_l.clear();
            samples_r.clear();
        }
        // Sequential decode: up to 35s for full files, up to 25s for `.part` streams.
        let max_secs = if graceful_partial { 25 } else { 35 };
        let max_samples = (sample_rate as usize)
            .saturating_mul(max_secs)
            .min(3_000_000);
        decode_window(
            &mut format,
            &mut decoder,
            track_id,
            max_samples,
            &mut samples_l,
            &mut samples_r,
            graceful_partial,
        )?;
    }

    if samples_r.len() == samples_l.len() && !samples_r.is_empty() {
        Ok(analyze_channels(
            &[&samples_l, &samples_r],
            sample_rate,
            is_lossless,
        ))
    } else {
        Ok(analyze_channels(&[&samples_l], sample_rate, is_lossless))
    }
}

/// Infers the underlying audio extension from either a final filename (`foo.flac`)
/// or a partial download filename (`foo.flac.1a2b3c4d.part` or `foo.flac.part`).
pub fn infer_audio_extension(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let stripped = name.strip_suffix(".part").unwrap_or(name);
    let candidate = Path::new(stripped);
    if let Some(ext) = candidate.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "flac" | "wav" | "aiff" | "aif" | "alac" | "mp3" | "ogg" | "m4a" | "opus" | "aac"
        ) {
            return Some(lower);
        }
        // Strip soulseek-rs-lib's 8-hex hash suffix (e.g. `track.flac.a1b2c3d4.part`).
        if let Some(stem) = candidate.file_stem().and_then(|s| s.to_str()) {
            if let Some(inner_ext) = Path::new(stem).extension().and_then(|e| e.to_str()) {
                return Some(inner_ext.to_ascii_lowercase());
            }
        }
    }
    None
}

fn is_lossless_extension(ext: &str) -> bool {
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "flac" | "wav" | "aiff" | "aif" | "alac"
    )
}

/// Decodes a complete audio file at `path` and performs Spectral v2 analysis.
pub fn analyze_file<P: AsRef<Path>>(path: P) -> Result<SpectralAnalysisResult, String> {
    let path_ref = path.as_ref();
    let file = File::open(path_ref).map_err(|e| format!("Cannot open file: {}", e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    let ext = infer_audio_extension(path_ref);
    if let Some(ref e) = ext {
        hint.with_extension(e);
    }

    let is_lossless = ext.as_deref().map(is_lossless_extension).unwrap_or(false);
    analyze_media_source(mss, &hint, is_lossless)
}

/// Decodes a growing `.part` download file gracefully up to `UnexpectedEof` and runs
/// Spectral v2 analysis. Always returns `SpectralConfidence::Inconclusive` if fewer
/// than `MIN_ACTIVE_SECONDS_FOR_CONFIRMED_FAKE` (5.0s) of active audio are available.
pub fn analyze_partial_file<P: AsRef<Path>>(path: P) -> Result<SpectralAnalysisResult, String> {
    let path_ref = path.as_ref();
    let file = File::open(path_ref).map_err(|e| format!("Cannot open partial file: {}", e))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    let ext = infer_audio_extension(path_ref);
    if let Some(ref e) = ext {
        hint.with_extension(e);
    }

    let is_lossless = ext.as_deref().map(is_lossless_extension).unwrap_or(false);
    let mut res = analyze_media_source_inner(mss, &hint, is_lossless, true)?;
    if res.active_seconds < MIN_ACTIVE_SECONDS_FOR_CONFIRMED_FAKE {
        res.confidence = SpectralConfidence::Inconclusive;
    }
    Ok(res)
}

/// Decodes an in-memory chunk of audio bytes (e.g. from pre-flight probe) and performs spectral analysis.
pub fn analyze_bytes(bytes: &[u8], extension: &str) -> Result<SpectralAnalysisResult, String> {
    let cursor = Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());

    let mut hint = Hint::new();
    hint.with_extension(extension);

    let is_lossless = is_lossless_extension(extension);
    analyze_media_source_inner(mss, &hint, is_lossless, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    /// Deterministic xorshift64 PRNG so synthetic noise tests are 100% reproducible.
    struct Rng(u64);
    impl Rng {
        fn next_f32(&mut self) -> f32 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            // Map to [-1.0, 1.0]
            ((x as f64 / u64::MAX as f64) * 2.0 - 1.0) as f32
        }
    }

    /// Generates broadband spectrum by synthesizing densely spaced harmonics with
    /// configurable spectral tilt (`rolloff_db_per_oct` above `rolloff_start_hz`)
    /// and optional hard brickwall lowpass (`brickwall_hz`).
    fn synthesize_broadband(
        sample_rate: u32,
        duration_secs: f32,
        rolloff_start_hz: f32,
        rolloff_db_per_oct: f32,
        brickwall_hz: Option<f32>,
    ) -> Vec<f32> {
        let total = (sample_rate as f32 * duration_secs) as usize;
        let nyquist = sample_rate as f32 / 2.0;
        let max_freq = brickwall_hz.unwrap_or(nyquist - 400.0).min(nyquist - 400.0);

        // Synthesize in frequency domain via 75% Blackman-Harris overlap-add IFFT blocks so
        // the synthetic test waveform itself has >95 dB stopband attenuation above `brickwall_hz`.
        let block = FFT_SIZE;
        let hop = block / 4;
        let mut planner = FftPlanner::<f32>::new();
        let ifft = planner.plan_fft_inverse(block);
        let bin_hz = sample_rate as f32 / block as f32;
        let mut rng = Rng(0xDEADBEEF_CAFEBABE);
        let synth_win: Vec<f32> = (0..block)
            .map(|i| {
                let x = 2.0 * PI * i as f32 / block as f32;
                0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()
            })
            .collect();

        let mut out = vec![0.0f32; total + block];
        let mut pos = 0;
        while pos + block <= out.len() {
            let mut spec = vec![Complex::new(0.0f32, 0.0f32); block];
            for b in 2..(block / 2) {
                let freq = b as f32 * bin_hz;
                if freq > max_freq {
                    continue;
                }
                // Base pink-noise tilt (-3 dB/oct relative to 200 Hz)
                let base_db = -3.0 * (freq / 200.0).max(1.0).log2();
                // Optional extra warm rolloff above rolloff_start_hz
                let extra_db = if freq > rolloff_start_hz && rolloff_db_per_oct > 0.0 {
                    -rolloff_db_per_oct * (freq / rolloff_start_hz).log2()
                } else {
                    0.0
                };
                let amp = 10.0f32.powf((base_db + extra_db) / 20.0);
                let phase = rng.next_f32() * PI;
                let c = Complex::from_polar(amp, phase);
                spec[b] = c;
                spec[block - b] = c.conj();
            }
            ifft.process(&mut spec);
            let scale = 1.0 / (block as f32).sqrt();
            for i in 0..block {
                out[pos + i] += spec[i].re * scale * synth_win[i];
            }
            pos += hop;
        }
        // Drop the first full block fade-in and trim to exact length.
        let mut trimmed = out[block..(block + total).min(out.len())].to_vec();
        trimmed.resize(total, 0.0);
        let mut out = trimmed;
        // Normalize RMS to ~ -14 dBFS (typical mastered music)
        let rms = (out.iter().map(|&s| (s as f64) * (s as f64)).sum::<f64>()
            / out.len().max(1) as f64)
            .sqrt() as f32;
        if rms > 1e-6 {
            let gain = 0.20 / rms;
            for s in &mut out {
                *s = (*s * gain).clamp(-0.98, 0.98);
            }
        }
        out
    }

    #[test]
    fn test_analyze_samples_lossless_high_freq() {
        let sample_rate = 48000;
        let mut samples = Vec::new();
        for i in 0..(sample_rate * 2) {
            let t = i as f32 / sample_rate as f32;
            let s = 0.5 * (2.0 * PI * 1000.0 * t).sin() + 0.3 * (2.0 * PI * 21000.0 * t).sin();
            samples.push(s);
        }

        let result = analyze_samples(&samples, sample_rate, true);
        assert!(result.cutoff_freq_hz >= 20000.0);
        assert!(matches!(
            result.verdict,
            QualityVerdict::TrueLosslessCD | QualityVerdict::TrueLosslessHiRes
        ));
    }

    #[test]
    fn test_analyze_samples_fake_lossless() {
        let sample_rate = 44100;
        let mut samples = Vec::new();
        for i in 0..(sample_rate * 2) {
            let t = i as f32 / sample_rate as f32;
            let s = 0.8 * (2.0 * PI * 14000.0 * t).sin();
            samples.push(s);
        }

        let result = analyze_samples(&samples, sample_rate, true);
        assert!(result.cutoff_freq_hz < 18000.0);
        assert!(matches!(result.verdict, QualityVerdict::FakeLossless(_)));
    }

    #[test]
    fn test_normalization_peak_is_zero_db() {
        let samples = synthesize_broadband(44100, 6.0, 22050.0, 0.0, None);
        let (power_db, active_secs, frames) = compute_normalized_spectrum_db(&samples, 44100);
        assert!(frames > 100);
        assert!(active_secs >= 5.0);
        let peak_db = power_db[1..]
            .iter()
            .copied()
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(
            peak_db.abs() < 1e-3,
            "Peak normalized bin must be 0.0 dB (v1 bug dropped it by -23 dB), got {} dB",
            peak_db
        );
    }

    #[test]
    fn test_authentic_cd_broadband_pink_noise_passes() {
        let samples = synthesize_broadband(44100, 8.0, 22050.0, 0.0, None);
        let res = analyze_samples(&samples, 44100, true);
        assert!(
            res.cutoff_freq_hz >= 20_500.0,
            "Expected full CD bandwidth, got {} Hz",
            res.cutoff_freq_hz
        );
        assert_eq!(res.verdict, QualityVerdict::TrueLosslessCD);
        assert_eq!(res.confidence, SpectralConfidence::ConfirmedAuthentic);
        assert!(!res.should_abort_mid_stream());
    }

    #[test]
    fn test_warm_acoustic_gradual_rolloff_not_flagged_fake() {
        // Warm vintage acoustic master: smooth -18 dB/oct rolloff above 10 kHz, NO brickwall cliff.
        let samples = synthesize_broadband(44100, 8.0, 10_000.0, 18.0, None);
        let res = analyze_samples(&samples, 44100, true);
        assert_ne!(
            res.confidence,
            SpectralConfidence::ConfirmedFake,
            "Warm acoustic gradual rolloff must NEVER trigger ConfirmedFake abort (cliff={} dB, dead={} dB, cutoff={} Hz)",
            res.cliff_drop_db,
            res.dead_zone_db,
            res.cutoff_freq_hz
        );
        assert!(!res.should_abort_mid_stream());
    }

    #[test]
    fn test_quiet_intro_returns_inconclusive_never_false_aborts() {
        let sr = 44100;
        // 10 seconds of very quiet pad (-50 dBFS = ~0.00316 amplitude) followed by 1.5s of fake 15 kHz audio.
        let mut samples = vec![0.0f32; sr as usize * 10];
        for (i, s) in samples.iter_mut().enumerate() {
            let t = i as f32 / sr as f32;
            *s = 0.003 * (2.0 * PI * 440.0 * t).sin();
        }
        let tail = synthesize_broadband(sr, 1.5, 22050.0, 0.0, Some(15_800.0));
        samples.extend(tail);

        let res = analyze_samples(&samples, sr, true);
        assert!(
            res.active_seconds < MIN_ACTIVE_SECONDS_FOR_CONFIRMED_FAKE,
            "Expected < 5s active audio, got {}",
            res.active_seconds
        );
        assert_eq!(res.confidence, SpectralConfidence::Inconclusive);
        assert!(!res.should_abort_mid_stream());
    }

    #[test]
    fn test_sharp_brickwall_16khz_and_18khz_confirmed_fake() {
        // 128 kbps MP3 equivalent (~16 kHz brickwall)
        let mp3_128 = synthesize_broadband(44100, 8.0, 22050.0, 0.0, Some(16_000.0));
        let res_128 = analyze_samples(&mp3_128, 44100, true);
        assert_eq!(
            res_128.confidence,
            SpectralConfidence::ConfirmedFake,
            "16 kHz brickwall must be ConfirmedFake: {:?}",
            res_128
        );
        assert!(matches!(res_128.verdict, QualityVerdict::FakeLossless(_)));
        assert!(res_128.cliff_drop_db >= BRICKWALL_CLIFF_MIN_DB);
        assert!(res_128.dead_zone_db <= DEAD_ZONE_MAX_DB);

        // 192 kbps MP3 equivalent (~18 kHz brickwall)
        let mp3_192 = synthesize_broadband(44100, 8.0, 22050.0, 0.0, Some(18_000.0));
        let res_192 = analyze_samples(&mp3_192, 44100, true);
        assert_eq!(
            res_192.confidence,
            SpectralConfidence::ConfirmedFake,
            "18 kHz brickwall must be ConfirmedFake: {:?}",
            res_192
        );
        assert!(matches!(res_192.verdict, QualityVerdict::FakeLossless(_)));
    }

    #[test]
    fn test_upsampled_hires_24_96_from_cd_detected() {
        // 96 kHz container whose actual signal stops at 21 kHz (CD upsample).
        let upsampled = synthesize_broadband(96000, 6.0, 48000.0, 0.0, Some(21_000.0));
        let res = analyze_samples(&upsampled, 96000, true);
        assert!(
            res.is_upsampled_hires,
            "CD-band audio inside 96 kHz container must flag is_upsampled_hires: {:?}",
            res
        );
        assert_ne!(res.verdict, QualityVerdict::TrueLosslessHiRes);

        // Genuine 96 kHz Hi-Res extending to 36 kHz must pass as TrueLosslessHiRes.
        let genuine_hires = synthesize_broadband(96000, 6.0, 48000.0, 0.0, Some(36_000.0));
        let res_hi = analyze_samples(&genuine_hires, 96000, true);
        assert!(!res_hi.is_upsampled_hires);
        assert_eq!(res_hi.verdict, QualityVerdict::TrueLosslessHiRes);
        assert_eq!(res_hi.confidence, SpectralConfidence::ConfirmedAuthentic);
    }

    #[test]
    fn test_infer_audio_extension_handles_part_and_hash_suffixes() {
        assert_eq!(
            infer_audio_extension(Path::new("/tmp/01 - Track.flac")).as_deref(),
            Some("flac")
        );
        assert_eq!(
            infer_audio_extension(Path::new("/tmp/01 - Track.flac.part")).as_deref(),
            Some("flac")
        );
        assert_eq!(
            infer_audio_extension(Path::new("/tmp/01 - Track.flac.a1b2c3d4.part")).as_deref(),
            Some("flac")
        );
    }

    fn write_wav_16bit_stereo(path: &Path, left: &[f32], right: &[f32], sample_rate: u32) {
        use std::io::Write;
        let frames = left.len().min(right.len());
        let data_bytes = (frames * 4) as u32;
        let mut f = File::create(path).expect("create wav");
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
        f.write_all(b"WAVE").unwrap();
        f.write_all(b"fmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&2u16.to_le_bytes()).unwrap(); // Stereo
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&(sample_rate * 4).to_le_bytes()).unwrap();
        f.write_all(&4u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for i in 0..frames {
            let l = (left[i].clamp(-1.0, 1.0) * 32767.0) as i16;
            let r = (right[i].clamp(-1.0, 1.0) * 32767.0) as i16;
            f.write_all(&l.to_le_bytes()).unwrap();
            f.write_all(&r.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn test_real_ffmpeg_mp3_128_and_192_to_flac_roundtrip() {
        use std::process::Command;

        if Command::new("ffmpeg").arg("-version").output().is_err() {
            // Skip cleanly on environments without ffmpeg.
            return;
        }

        let tmp = std::env::temp_dir().join(format!(
            "orchestria_spectral_torture_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        // Generate 15 seconds of genuine broadband stereo CD audio (44.1 kHz).
        // Stereo is critical because LAME 128k/192k bitrates are per-stream (64k/96k per channel).
        let left = synthesize_broadband(44100, 15.0, 22050.0, 0.0, None);
        let mut right = left.clone();
        right.rotate_left(137);
        let wav_path = tmp.join("master.wav");
        write_wav_16bit_stereo(&wav_path, &left, &right, 44100);

        let genuine_flac = tmp.join("genuine.flac");
        let mp3_128 = tmp.join("enc128.mp3");
        let fake_128_flac = tmp.join("fake128.flac");
        let mp3_192 = tmp.join("enc192.mp3");
        let fake_192_flac = tmp.join("fake192.flac");

        let run_ff = |args: &[&str]| {
            let status = Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error"])
                .args(args)
                .status()
                .expect("run ffmpeg");
            assert!(status.success(), "ffmpeg failed for {:?}", args);
        };

        // 1. Genuine WAV -> FLAC
        run_ff(&[
            "-i",
            wav_path.to_str().unwrap(),
            genuine_flac.to_str().unwrap(),
        ]);

        // 2. Real LAME MP3 128k -> transcoded fake FLAC
        run_ff(&[
            "-i",
            wav_path.to_str().unwrap(),
            "-b:a",
            "128k",
            mp3_128.to_str().unwrap(),
        ]);
        run_ff(&[
            "-i",
            mp3_128.to_str().unwrap(),
            fake_128_flac.to_str().unwrap(),
        ]);

        // 3. Real LAME MP3 192k -> transcoded fake FLAC
        run_ff(&[
            "-i",
            wav_path.to_str().unwrap(),
            "-b:a",
            "192k",
            mp3_192.to_str().unwrap(),
        ]);
        run_ff(&[
            "-i",
            mp3_192.to_str().unwrap(),
            fake_192_flac.to_str().unwrap(),
        ]);

        // Verify genuine FLAC passes as ConfirmedAuthentic!
        let res_genuine = analyze_file(&genuine_flac).expect("analyze genuine flac");
        assert_eq!(
            res_genuine.confidence,
            SpectralConfidence::ConfirmedAuthentic,
            "Genuine FLAC must be ConfirmedAuthentic: {:?}",
            res_genuine
        );
        assert_eq!(res_genuine.verdict, QualityVerdict::TrueLosslessCD);

        // Verify real MP3 128k -> FLAC is ConfirmedFake!
        let res_128 = analyze_file(&fake_128_flac).expect("analyze fake 128 flac");
        assert_eq!(
            res_128.confidence,
            SpectralConfidence::ConfirmedFake,
            "Real MP3 128k -> FLAC must be ConfirmedFake: {:?}",
            res_128
        );

        // Verify real MP3 192k -> FLAC is ConfirmedFake!
        let res_192 = analyze_file(&fake_192_flac).expect("analyze fake 192 flac");
        assert_eq!(
            res_192.confidence,
            SpectralConfidence::ConfirmedFake,
            "Real MP3 192k -> FLAC must be ConfirmedFake: {:?}",
            res_192
        );

        // Verify truncated mid-stream `.part` prefix of fake 128k FLAC is caught mid-download!
        let full_bytes = std::fs::read(&fake_128_flac).unwrap();
        let part_len = (full_bytes.len() * 60 / 100)
            .max(200_000)
            .min(full_bytes.len());
        let part_path = tmp.join("fake128.flac.deadbeef.part");
        std::fs::write(&part_path, &full_bytes[..part_len]).unwrap();

        let res_part = analyze_partial_file(&part_path).expect("analyze partial fake flac");
        assert_eq!(
            res_part.confidence,
            SpectralConfidence::ConfirmedFake,
            "Truncated `.part` fake 128k FLAC must trigger ConfirmedFake mid-stream: {:?}",
            res_part
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
