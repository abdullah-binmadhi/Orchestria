//! Phase 2 (v1.3.8) — Deterministic Offline Audio Accuracy Conformance Harness.
//!
//! Independently validates all five audio accuracy work items against analytical references,
//! Rubato v0.16.2, ITU-R BS.1770-5 / EBU Tech 3341 criteria, and FFmpeg `ebur128` (when available):
//! 1. Rate conversion across all 44.1 / 48 / 96 / 192 kHz pairs + Rubato head-to-head comparison
//! 2. Continuous stereo K-weighted loudness (400 ms M, 3 s S, gated I) across EBU Tech 3341 scenarios
//! 3. Rolling 2,048-sample fixed-hop spectrum invariance across 64..2,048 and irregular callbacks
//! 4. ITU-R BS.1770-5 true-peak limiting (live & exported) including `[+0.9, +0.9, -0.9, -0.9]`
//! 5. Test signal calibration (`-7.96 dBFS` 1 kHz sine & continuous-phase 20 Hz–20 kHz log sweep)
//! 6. Gain-matched bypass and preset transitions (silence, impulses, sweeps, stereo signals)
//!
//! Set `ORCHESTRIA_ACCURACY_REPORT_DIR=<path>` to emit machine-readable JSON and Markdown
//! numerical reports suitable for CI artifacts.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use orchestria::dsp::editor_dsp::{apply_processing_chain, ExportConfig, ExportFormat};
use orchestria::dsp::enhancer::MasteringPreset;
use orchestria::dsp::limiter::{BrickwallLimiter, LimiterMode, TruePeakDetector};
use orchestria::dsp::resampler::{
    resample_stereo_hq, FixedRateConverter, RateConversionSpec, SUPPORTED_SAMPLE_RATES,
};
use orchestria::dsp::restoration::LosslessRestorer;
use orchestria::dsp::streamer::TestToneMode;
use orchestria::dsp::telemetry::{
    LoudnessMeasurementLocation, TelemetryEngine, SPECTRUM_FFT_SIZE, SPECTRUM_HOP_SIZE,
};
use orchestria::dsp::test_signals::{
    TestSignalGenerator, SINE_1K_AMPLITUDE, SINE_1K_DBFS, SWEEP_AMPLITUDE, SWEEP_DURATION_SECS,
};
use orchestria::dsp::AudioPipeline;

use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use serde::Serialize;

const IRREGULAR_BLOCK_SCHEDULE: &[usize] = &[13, 64, 127, 256, 513, 19, 1024, 333, 47, 777];

// ---------------------------------------------------------------------------
// Independent Reference Evaluators (zero shared code with production DSP)
// ---------------------------------------------------------------------------

/// Independent double-precision Hann-windowed Goertzel/DFT tone amplitude evaluator (dBFS).
fn ref_measure_tone_dbfs(samples: &[[f32; 2]], sample_rate: f64, freq_hz: f64) -> f64 {
    let n = samples.len();
    assert!(n >= 256, "Need >= 256 samples for DFT tone measurement");
    let mut re = 0.0f64;
    let mut im = 0.0f64;
    let mut win_sum = 0.0f64;
    let omega = std::f64::consts::TAU * freq_hz / sample_rate;
    for (i, frame) in samples.iter().enumerate() {
        let w = 0.5 * (1.0 - (std::f64::consts::TAU * (i as f64) / (n as f64)).cos());
        let x = (frame[0] as f64) * w;
        let theta = omega * (i as f64);
        re += x * theta.cos();
        im -= x * theta.sin();
        win_sum += w;
    }
    let amp = (2.0 * (re * re + im * im).sqrt()) / win_sum.max(1e-12);
    20.0 * amp.max(1e-12).log10()
}

/// Independent ITU-R BS.1770-5 Annex 2 reference 4x oversampling true-peak evaluator (dBTP).
/// Uses a standalone 64-tap double-precision Blackman-windowed sinc interpolator at 4x oversampling
/// (phases 0.0, 0.25, 0.50, 0.75) with zero code shared with `src/dsp/limiter.rs`.
fn ref_bs1770_true_peak_dbtp(samples: &[[f32; 2]]) -> f64 {
    if samples.is_empty() {
        return -120.0;
    }
    const HALF: isize = 16; // 32 taps per phase (128-tap prototype)
    let mut kernels = [[0.0f64; 32]; 4];
    for p in 0..4 {
        let frac = p as f64 * 0.25;
        let mut sum = 0.0f64;
        for k in 0..32 {
            let d = (k as isize - (HALF - 1)) as f64 - frac;
            let u = (k as f64 + 0.5) / 32.0;
            let win = 0.42 - 0.5 * (std::f64::consts::TAU * u).cos()
                + 0.08 * (2.0 * std::f64::consts::TAU * u).cos();
            let sinc = if d.abs() < 1e-12 {
                1.0
            } else {
                let x = std::f64::consts::PI * d;
                x.sin() / x
            };
            kernels[p][k] = sinc * win;
            sum += kernels[p][k];
        }
        for k in 0..32 {
            kernels[p][k] /= sum;
        }
    }

    let n = samples.len() as isize;
    let mut peak = 0.0f64;
    for ch in 0..2 {
        for i in 0..n {
            for p in 0..4 {
                let mut acc = 0.0f64;
                for k in 0..32 {
                    let idx = i + (k as isize - (HALF - 1));
                    let x = if idx >= 0 && idx < n {
                        samples[idx as usize][ch] as f64
                    } else {
                        0.0
                    };
                    acc += x * kernels[p][k];
                }
                peak = peak.max(acc.abs());
            }
        }
    }
    if peak > 1e-9 {
        20.0 * peak.log10()
    } else {
        -120.0
    }
}

/// Independent stereo ITU-R BS.1770 / EBU R128 integrated loudness evaluator (for cross-check).
fn ref_ebur128_integrated_lufs(samples: &[[f32; 2]], sample_rate: f64) -> f64 {
    // Direct independent bilinear K-weighting
    let k1 = (std::f64::consts::PI * 1681.974450955533 / sample_rate).tan();
    let vh = 10.0_f64.powf(3.999843853973347 / 20.0);
    let vb = vh.powf(0.4996667741545416);
    let q1 = 0.7071752369554196;
    let a0_1 = 1.0 + k1 / q1 + k1 * k1;
    let b1 = [
        (vh + vb * k1 / q1 + k1 * k1) / a0_1,
        2.0 * (k1 * k1 - vh) / a0_1,
        (vh - vb * k1 / q1 + k1 * k1) / a0_1,
    ];
    let a1 = [
        2.0 * (k1 * k1 - 1.0) / a0_1,
        (1.0 - k1 / q1 + k1 * k1) / a0_1,
    ];

    let k2 = (std::f64::consts::PI * 38.13547087602444 / sample_rate).tan();
    let q2 = 0.5003270373238773;
    let a0_2 = 1.0 + k2 / q2 + k2 * k2;
    let a2 = [
        2.0 * (k2 * k2 - 1.0) / a0_2,
        (1.0 - k2 / q2 + k2 * k2) / a0_2,
    ];

    let mut filtered = Vec::with_capacity(samples.len());
    let mut s1 = [[0.0f64; 2]; 2];
    let mut s2 = [[0.0f64; 2]; 2];
    for frame in samples {
        let mut y = [0.0f64; 2];
        for ch in 0..2 {
            let x = frame[ch] as f64;
            let y1 = b1[0] * x + s1[ch][0];
            s1[ch][0] = b1[1] * x - a1[0] * y1 + s1[ch][1];
            s1[ch][1] = b1[2] * x - a1[1] * y1;

            let y2 = y1 + s2[ch][0];
            s2[ch][0] = -2.0 * y1 - a2[0] * y2 + s2[ch][1];
            s2[ch][1] = y1 - a2[1] * y2;
            y[ch] = y2;
        }
        filtered.push(y);
    }

    let block_len = (0.4 * sample_rate).round() as usize;
    let hop_len = (0.1 * sample_rate).round() as usize;
    if filtered.len() < block_len {
        return -120.0;
    }

    let mut abs_blocks = Vec::new();
    let mut start = 0usize;
    while start + block_len <= filtered.len() {
        let mut e = 0.0f64;
        for f in &filtered[start..start + block_len] {
            e += f[0] * f[0] + f[1] * f[1];
        }
        let z = e / block_len as f64;
        let l = -0.691 + 10.0 * z.max(1e-12).log10();
        if l > -70.0 {
            abs_blocks.push((z, l));
        }
        start += hop_len;
    }
    if abs_blocks.is_empty() {
        return -120.0;
    }
    let abs_mean = abs_blocks.iter().map(|(z, _)| *z).sum::<f64>() / abs_blocks.len() as f64;
    let gamma_r = -0.691 + 10.0 * abs_mean.log10() - 10.0;
    let rel: Vec<f64> = abs_blocks
        .iter()
        .filter(|(_, l)| *l > gamma_r)
        .map(|(z, _)| *z)
        .collect();
    if rel.is_empty() {
        return -120.0;
    }
    let rel_mean = rel.iter().sum::<f64>() / rel.len() as f64;
    -0.691 + 10.0 * rel_mean.log10()
}

/// Optional external FFmpeg `ebur128=peak=true` reference check (returns `(integrated_lufs, true_peak_dbtp)`).
fn ffmpeg_ebur128_measure(samples: &[[f32; 2]], sample_rate: u32) -> Option<(f64, f64)> {
    let sr_str = sample_rate.to_string();
    let mut proc = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "info",
            "-f",
            "f32le",
            "-ar",
            &sr_str,
            "-ac",
            "2",
            "-i",
            "pipe:0",
            "-af",
            "ebur128=peak=true",
            "-f",
            "null",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;

    if let Some(mut stdin) = proc.stdin.take() {
        let mut bytes = Vec::with_capacity(samples.len() * 8);
        for f in samples {
            bytes.extend_from_slice(&f[0].to_le_bytes());
            bytes.extend_from_slice(&f[1].to_le_bytes());
        }
        stdin.write_all(&bytes).ok()?;
    }

    let out = proc.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let mut in_summary = false;
    let mut integrated = None;
    let mut true_peak = None;
    for line in stderr.lines() {
        let trimmed = line.trim();
        if trimmed.contains("Summary:") {
            in_summary = true;
            continue;
        }
        if !in_summary {
            continue;
        }
        if trimmed.starts_with("I:") && trimmed.ends_with("LUFS") {
            let num = trimmed
                .trim_start_matches("I:")
                .trim_end_matches("LUFS")
                .trim();
            integrated = num.parse::<f64>().ok();
        } else if trimmed.starts_with("Peak:") && trimmed.ends_with("dBFS") {
            let num = trimmed
                .trim_start_matches("Peak:")
                .trim_end_matches("dBFS")
                .trim();
            true_peak = num.parse::<f64>().ok();
        }
    }
    match (integrated, true_peak) {
        (Some(i), Some(p)) => Some((i, p)),
        _ => None,
    }
}

fn detect_ffmpeg_version() -> Option<String> {
    let out = Command::new("ffmpeg").arg("-version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(|s| s.trim().to_string())
}

fn detect_rustc_version() -> String {
    Command::new("rustc")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Evaluates `rubato::SincFixedIn` (v0.16.2) on the same stereo PCM input for head-to-head comparison.
fn resample_with_rubato(src: &[[f32; 2]], src_rate: u32, dst_rate: u32) -> Vec<[f32; 2]> {
    if src_rate == dst_rate || src.is_empty() {
        return src.to_vec();
    }
    let ratio = dst_rate as f64 / src_rate as f64;
    let params = SincInterpolationParameters {
        sinc_len: 256,
        f_cutoff: 0.93,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 256,
        window: WindowFunction::BlackmanHarris2,
    };
    let chunk_size = 1024usize;
    let mut resampler =
        SincFixedIn::<f32>::new(ratio, 1.0, params, chunk_size, 2).expect("rubato SincFixedIn");

    let mut out = Vec::with_capacity(((src.len() as f64) * ratio).ceil() as usize + 256);
    let mut pos = 0usize;
    while pos + chunk_size <= src.len() {
        let mut l = Vec::with_capacity(chunk_size);
        let mut r = Vec::with_capacity(chunk_size);
        for f in &src[pos..pos + chunk_size] {
            l.push(f[0]);
            r.push(f[1]);
        }
        let waves_out = resampler.process(&[l, r], None).expect("rubato process");
        for i in 0..waves_out[0].len() {
            out.push([waves_out[0][i], waves_out[1][i]]);
        }
        pos += chunk_size;
    }
    if pos < src.len() {
        let rem = src.len() - pos;
        let mut l = Vec::with_capacity(rem);
        let mut r = Vec::with_capacity(rem);
        for f in &src[pos..] {
            l.push(f[0]);
            r.push(f[1]);
        }
        let waves_out = resampler
            .process_partial(Some(&[l, r]), None)
            .expect("rubato process_partial");
        for i in 0..waves_out[0].len() {
            out.push([waves_out[0][i], waves_out[1][i]]);
        }
    }
    out
}

/// Feeds `input` through `pipeline` in blocks following `schedule`, returning full processed output.
fn run_pipeline_with_schedule(
    pipeline: &mut AudioPipeline,
    input: &[[f32; 2]],
    schedule: &[usize],
) -> Vec<[f32; 2]> {
    let mut out = Vec::with_capacity(input.len());
    let mut pos = 0usize;
    let mut step = 0usize;
    while pos < input.len() {
        let n = schedule[step % schedule.len()].min(input.len() - pos);
        let mut block = input[pos..pos + n].to_vec();
        pipeline.process(&mut block);
        out.extend_from_slice(&block);
        pos += n;
        step += 1;
    }
    out
}

fn make_stereo_sine(sample_rate: f64, freq_hz: f64, amp: f64, frames: usize) -> Vec<[f32; 2]> {
    (0..frames)
        .map(|i| {
            let s =
                (amp * (std::f64::consts::TAU * freq_hz * (i as f64) / sample_rate).sin()) as f32;
            [s, s]
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Serializable Report Structures for CI Artifacts
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
struct RatePairReport {
    src_rate_hz: u32,
    dst_rate_hz: u32,
    passband_end_hz: f64,
    stopband_start_hz: f64,
    kernel_taps: usize,
    orchestria_max_passband_error_db: f64,
    orchestria_min_stopband_rejection_db: f64,
    rubato_max_passband_error_db: f64,
    rubato_min_stopband_rejection_db: f64,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct LoudnessScenarioReport {
    scenario: String,
    sample_rate_hz: u32,
    measured_momentary_lufs: f32,
    measured_short_term_lufs: f32,
    measured_integrated_lufs: f32,
    reference_lufs: f64,
    ffmpeg_lufs: Option<f64>,
    max_error_lu: f64,
    tolerance_lu: f64,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct SpectrumBlockReport {
    block_schedule: String,
    band_1khz_calibrated_db: f32,
    max_diff_vs_2048_db: f32,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct TruePeakCaseReport {
    path: String,
    input_true_peak_dbtp: f64,
    ceiling_dbtp: f64,
    output_true_peak_ref_dbtp: f64,
    output_true_peak_ffmpeg_dbtp: Option<f64>,
    measured_gr_db: f32,
    lookahead_samples: usize,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct TestSignalReport {
    sine_1k_peak_dbfs: f64,
    sine_1k_measured_hz: f64,
    sine_1k_label: String,
    sweep_peak_dbfs: f64,
    sweep_start_hz: f64,
    sweep_mid_hz: f64,
    sweep_end_hz: f64,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct BypassTransitionReport {
    bypass_max_error: f32,
    preset01_1khz_gain_diff_db: f64,
    presets_tested: usize,
    max_transition_peak: f32,
    all_finite: bool,
    passed: bool,
}

#[derive(Debug, Serialize)]
struct Phase2AccuracyReport {
    milestone: String,
    rustc_version: String,
    os: String,
    arch: String,
    rubato_version: String,
    ffmpeg_version: Option<String>,
    standards_references: Vec<String>,
    rate_conversion: Vec<RatePairReport>,
    loudness: Vec<LoudnessScenarioReport>,
    spectrum: Vec<SpectrumBlockReport>,
    true_peak: Vec<TruePeakCaseReport>,
    test_signals: TestSignalReport,
    bypass_and_transitions: BypassTransitionReport,
    all_gates_passed: bool,
}

// ---------------------------------------------------------------------------
// 1. Rate Conversion Across All 44.1 / 48 / 96 / 192 kHz Pairs + Rubato Eval
// ---------------------------------------------------------------------------

fn evaluate_rate_conversion_matrix() -> Vec<RatePairReport> {
    let mut results = Vec::new();

    for &src_rate in &SUPPORTED_SAMPLE_RATES {
        for &dst_rate in &SUPPORTED_SAMPLE_RATES {
            if src_rate == dst_rate {
                continue;
            }
            let spec = RateConversionSpec::for_pair(src_rate, dst_rate);
            let min_rate = src_rate.min(dst_rate) as f64;

            // Choose test tones across declared passband: 1 kHz, 0.25*min_rate, and 0.42*min_rate (near passband edge)
            let pass_freqs = [1_000.0, 0.25 * min_rate, 0.42 * min_rate];
            // Choose test frequency in declared stopband:
            // - Downsampling (`src > dst`): input tone above output Nyquist (0.525 * dst_rate and 0.625 * dst_rate)
            //   that aliases back into the audible band at `|dst_rate - f_in|`!
            // - Upsampling (`src < dst`): input tone near input passband (`0.35 * src_rate`), measure
            //   spectral image in output stopband at `src_rate - f_in` (`0.65 * src_rate >= 0.50 * src_rate`).
            let n_in = ((src_rate as f64) * 0.35).round() as usize; // 350 ms gives sharp DFT resolution
            let trim_out = 512usize;

            // Build passband multi-tone test signal
            let amp_each = 0.25f64;
            let expected_db = 20.0 * amp_each.log10();
            let pass_src: Vec<[f32; 2]> = (0..n_in)
                .map(|i| {
                    let t = i as f64 / src_rate as f64;
                    let mut s = 0.0f64;
                    for &f in &pass_freqs {
                        s += amp_each * (std::f64::consts::TAU * f * t).sin();
                    }
                    [s as f32, s as f32]
                })
                .collect();

            // Evaluate Orchestria FixedRateConverter (irregular chunks) AND offline resample_stereo_hq
            let mut conv = FixedRateConverter::new(src_rate, dst_rate);
            let mut orch_pass_out = Vec::new();
            let mut pos = 0usize;
            let mut step = 0usize;
            while pos < pass_src.len() {
                let n = IRREGULAR_BLOCK_SCHEDULE[step % IRREGULAR_BLOCK_SCHEDULE.len()]
                    .min(pass_src.len() - pos);
                conv.process_block(&pass_src[pos..pos + n], &mut orch_pass_out);
                pos += n;
                step += 1;
            }
            conv.flush(&mut orch_pass_out);

            let rubato_pass_out = resample_with_rubato(&pass_src, src_rate, dst_rate);

            let orch_mid = &orch_pass_out[trim_out..orch_pass_out.len() - trim_out];
            let rub_mid = &rubato_pass_out[trim_out..rubato_pass_out.len() - trim_out];

            let mut orch_max_err = 0.0f64;
            let mut rub_max_err = 0.0f64;
            for &f in &pass_freqs {
                let m_orch = ref_measure_tone_dbfs(orch_mid, dst_rate as f64, f);
                let m_rub = ref_measure_tone_dbfs(rub_mid, dst_rate as f64, f);
                orch_max_err = orch_max_err.max((m_orch - expected_db).abs());
                rub_max_err = rub_max_err.max((m_rub - expected_db).abs());
            }

            // Stopband alias / image rejection test
            let (stop_in_freq, stop_measure_freq) = if src_rate > dst_rate {
                // Choose a frequency well inside (0.50*dst_rate, 0.50*src_rate) that aliases cleanly:
                // e.g. for 48->44.1: 23,000 Hz -> aliases to 21,100 Hz
                // for 96->48: 30,000 Hz -> aliases to 18,000 Hz
                let f_in = if src_rate == 48_000 && dst_rate == 44_100 {
                    23_000.0
                } else if src_rate == 96_000 && dst_rate == 48_000 {
                    30_000.0
                } else {
                    (0.55 * dst_rate as f64).min(0.45 * src_rate as f64)
                };
                // Fold f_in into [0, dst_rate/2]
                let rem = f_in % (dst_rate as f64);
                let alias_hz = if rem > 0.5 * dst_rate as f64 {
                    dst_rate as f64 - rem
                } else {
                    rem
                };
                (f_in, alias_hz)
            } else {
                // Upsampling: tone at 0.35 * src_rate -> first spectral image lies at src_rate - 0.35*src_rate = 0.65 * src_rate
                let f_in = 0.35 * src_rate as f64;
                let image_hz = src_rate as f64 - f_in;
                // Fold into output Nyquist if dst_rate < src_rate*2 (e.g. 44.1 -> 48: 0.65*44100 = 28,665 -> folds to 19,335 Hz!)
                let rem = image_hz % (dst_rate as f64);
                let folded_img = if rem > 0.5 * dst_rate as f64 {
                    dst_rate as f64 - rem
                } else {
                    rem
                };
                (f_in, folded_img)
            };

            let stop_amp = 0.8f64;
            let stop_in_db = 20.0 * stop_amp.log10();
            let stop_src = make_stereo_sine(src_rate as f64, stop_in_freq, stop_amp, n_in);

            let orch_stop_out = resample_stereo_hq(&stop_src, src_rate, dst_rate);
            let rub_stop_out = resample_with_rubato(&stop_src, src_rate, dst_rate);

            let orch_stop_mid = &orch_stop_out[trim_out..orch_stop_out.len() - trim_out];
            let rub_stop_mid = &rub_stop_out[trim_out..rub_stop_out.len() - trim_out];

            let orch_alias_db =
                ref_measure_tone_dbfs(orch_stop_mid, dst_rate as f64, stop_measure_freq);
            let rub_alias_db =
                ref_measure_tone_dbfs(rub_stop_mid, dst_rate as f64, stop_measure_freq);

            let orch_rej = stop_in_db - orch_alias_db;
            let rub_rej = stop_in_db - rub_alias_db;

            let passed = orch_max_err <= spec.max_passband_ripple_db
                && orch_rej >= spec.min_stopband_rejection_db;

            results.push(RatePairReport {
                src_rate_hz: src_rate,
                dst_rate_hz: dst_rate,
                passband_end_hz: spec.passband_end_hz,
                stopband_start_hz: spec.stopband_start_hz,
                kernel_taps: spec.kernel_taps,
                orchestria_max_passband_error_db: orch_max_err,
                orchestria_min_stopband_rejection_db: orch_rej,
                rubato_max_passband_error_db: rub_max_err,
                rubato_min_stopband_rejection_db: rub_rej,
                passed,
            });
        }
    }

    results
}

// ---------------------------------------------------------------------------
// 2. ITU-R BS.1770 / EBU Tech 3341 Loudness Conformance
// ---------------------------------------------------------------------------

fn evaluate_loudness_suite() -> Vec<LoudnessScenarioReport> {
    let mut reports = Vec::new();

    // A. Baseline regression: stereo 1 kHz, -20.0 dBFS peak across 44.1, 48, 96, 192 kHz
    //    using irregular block schedule -> must match -20.0 LUFS (±0.1 LU) & FFmpeg ebur128.
    for &sr in &SUPPORTED_SAMPLE_RATES {
        let frames = (sr as usize) * 4;
        let audio = make_stereo_sine(sr as f64, 1_000.0, 0.1, frames);
        let mut tel = TelemetryEngine::new(sr as f32);
        let mut pos = 0usize;
        let mut step = 0usize;
        while pos < audio.len() {
            let n = IRREGULAR_BLOCK_SCHEDULE[step % IRREGULAR_BLOCK_SCHEDULE.len()]
                .min(audio.len() - pos);
            tel.update(&audio[pos..pos + n]);
            pos += n;
            step += 1;
        }
        let ref_i = ref_ebur128_integrated_lufs(&audio, sr as f64);
        let ff_i = if sr == 48_000 {
            ffmpeg_ebur128_measure(&audio, sr).map(|(i, _)| i)
        } else {
            None
        };
        let err_m = (tel.lufs_momentary as f64 - (-20.0)).abs();
        let err_s = (tel.lufs_short_term as f64 - (-20.0)).abs();
        let err_i = (tel.lufs_integrated as f64 - ref_i).abs();
        let max_err = err_m.max(err_s).max(err_i);
        let passed = max_err <= 0.15
            && ff_i
                .map(|f| (tel.lufs_integrated as f64 - f).abs() <= 0.15)
                .unwrap_or(true);
        reports.push(LoudnessScenarioReport {
            scenario: format!("stereo_1khz_minus20dbfs_{}hz_irregular", sr),
            sample_rate_hz: sr,
            measured_momentary_lufs: tel.lufs_momentary,
            measured_short_term_lufs: tel.lufs_short_term,
            measured_integrated_lufs: tel.lufs_integrated,
            reference_lufs: ref_i,
            ffmpeg_lufs: ff_i,
            max_error_lu: max_err,
            tolerance_lu: 0.15,
            passed,
        });
    }

    // B. EBU Tech 3341-1 & 3341-2: -23.0 LUFS and -33.0 LUFS steady 1 kHz stereo tones (48 kHz)
    for (name, target_lufs) in [
        ("ebu_3341_1_minus23_lufs", -23.0f64),
        ("ebu_3341_2_minus33_lufs", -33.0f64),
    ] {
        let sr = 48_000u32;
        let amp = 10.0_f64.powf(target_lufs / 20.0);
        let audio = make_stereo_sine(sr as f64, 1_000.0, amp, sr as usize * 5);
        let mut tel = TelemetryEngine::new(sr as f32);
        for chunk in audio.chunks(256) {
            tel.update(chunk);
        }
        let ref_i = ref_ebur128_integrated_lufs(&audio, sr as f64);
        let ff_i = ffmpeg_ebur128_measure(&audio, sr).map(|(i, _)| i);
        let max_err = (tel.lufs_integrated as f64 - target_lufs)
            .abs()
            .max((tel.lufs_momentary as f64 - target_lufs).abs())
            .max((tel.lufs_short_term as f64 - target_lufs).abs());
        reports.push(LoudnessScenarioReport {
            scenario: name.to_string(),
            sample_rate_hz: sr,
            measured_momentary_lufs: tel.lufs_momentary,
            measured_short_term_lufs: tel.lufs_short_term,
            measured_integrated_lufs: tel.lufs_integrated,
            reference_lufs: ref_i,
            ffmpeg_lufs: ff_i,
            max_error_lu: max_err,
            tolerance_lu: 0.1,
            passed: max_err <= 0.1,
        });
    }

    // C. EBU Tech 3341 relative gating (-23 LUFS + -40 LUFS quiet section that MUST be gated out)
    {
        let sr = 48_000u32;
        let mut audio = Vec::new();
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            sr as usize * 4,
        ));
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-40.0 / 20.0),
            sr as usize * 4,
        ));
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            sr as usize * 4,
        ));

        let mut tel = TelemetryEngine::new(sr as f32);
        for chunk in audio.chunks(128) {
            tel.update(chunk);
        }
        let ref_i = ref_ebur128_integrated_lufs(&audio, sr as f64);
        let ff_i = ffmpeg_ebur128_measure(&audio, sr).map(|(i, _)| i);
        let err = (tel.lufs_integrated as f64 - ref_i).abs();
        let ff_ok = ff_i
            .map(|f| (tel.lufs_integrated as f64 - f).abs() <= 0.15)
            .unwrap_or(true);
        // Without relative gating, 8s @ -23 + 4s @ -40 averages ~-24.7 LUFS;
        // with relative gating, -40 LUFS blocks are excluded so I sits near -23.16 LUFS (matching ref & FFmpeg).
        reports.push(LoudnessScenarioReport {
            scenario: "ebu_3341_relative_gate_minus23_vs_minus40".to_string(),
            sample_rate_hz: sr,
            measured_momentary_lufs: tel.lufs_momentary,
            measured_short_term_lufs: tel.lufs_short_term,
            measured_integrated_lufs: tel.lufs_integrated,
            reference_lufs: ref_i,
            ffmpeg_lufs: ff_i,
            max_error_lu: err,
            tolerance_lu: 0.1,
            passed: err <= 0.1 && ff_ok && tel.lufs_integrated > -23.5,
        });
    }

    // D. EBU Tech 3341 absolute gate (-23 LUFS + -75 LUFS silence + pure 0.0 silence through AudioPipeline)
    {
        let sr = 48_000u32;
        let mut audio = Vec::new();
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            sr as usize * 3,
        ));
        audio.extend(vec![[0.0f32, 0.0f32]; sr as usize * 3]); // triggers AudioPipeline 0.5s silence fast-path
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-75.0 / 20.0),
            sr as usize * 2,
        ));
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            sr as usize * 3,
        ));

        let mut pipe = AudioPipeline::new(sr as f32);
        pipe.bypass = true;
        let _ = run_pipeline_with_schedule(&mut pipe, &audio, &[128]);
        let ref_i = ref_ebur128_integrated_lufs(&audio, sr as f64);
        let ff_i = ffmpeg_ebur128_measure(&audio, sr).map(|(i, _)| i);
        let err = (pipe.telemetry.lufs_integrated as f64 - ref_i).abs();
        let ff_ok = ff_i
            .map(|f| (pipe.telemetry.lufs_integrated as f64 - f).abs() <= 0.15)
            .unwrap_or(true);
        // Without absolute/relative gating, 6s @ -23 + 5s silence averages ~-25.6 LUFS;
        // with gating and silence fast-path preservation, I matches ref & FFmpeg (~-23.22 LUFS).
        reports.push(LoudnessScenarioReport {
            scenario: "ebu_3341_absolute_gate_with_pipeline_silence".to_string(),
            sample_rate_hz: sr,
            measured_momentary_lufs: pipe.telemetry.lufs_momentary,
            measured_short_term_lufs: pipe.telemetry.lufs_short_term,
            measured_integrated_lufs: pipe.telemetry.lufs_integrated,
            reference_lufs: ref_i,
            ffmpeg_lufs: ff_i,
            max_error_lu: err,
            tolerance_lu: 0.1,
            passed: err <= 0.1 && ff_ok && pipe.telemetry.lufs_integrated > -23.5,
        });
    }

    // E. EBU Tech 3341-10 (200 ms burst -> Momentary max = -23 - 3.01 = -26.01 LUFS)
    {
        let sr = 48_000u32;
        let mut audio = vec![[0.0f32, 0.0f32]; sr as usize]; // 1s lead silence
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            (sr as f64 * 0.2) as usize,
        ));
        audio.extend(vec![[0.0f32, 0.0f32]; sr as usize]); // 1s tail silence

        let mut tel = TelemetryEngine::new(sr as f32);
        let mut max_m = -96.0f32;
        for chunk in audio.chunks(128) {
            tel.update(chunk);
            if tel.lufs_momentary > max_m {
                max_m = tel.lufs_momentary;
            }
        }
        let expected_m = -23.0 + 10.0 * (0.2f64 / 0.4f64).log10(); // -26.0103 LUFS
        let err = (max_m as f64 - expected_m).abs();
        reports.push(LoudnessScenarioReport {
            scenario: "ebu_3341_10_momentary_200ms_burst".to_string(),
            sample_rate_hz: sr,
            measured_momentary_lufs: max_m,
            measured_short_term_lufs: tel.lufs_short_term,
            measured_integrated_lufs: tel.lufs_integrated,
            reference_lufs: expected_m,
            ffmpeg_lufs: None,
            max_error_lu: err,
            tolerance_lu: 0.2,
            passed: err <= 0.2,
        });
    }

    // F. EBU Tech 3341-11 (1.0 s burst -> Short-Term max = -23 - 4.77 = -27.77 LUFS)
    {
        let sr = 48_000u32;
        let mut audio = vec![[0.0f32, 0.0f32]; sr as usize]; // 1s lead silence
        audio.extend(make_stereo_sine(
            sr as f64,
            1_000.0,
            10.0_f64.powf(-23.0 / 20.0),
            sr as usize,
        ));
        audio.extend(vec![[0.0f32, 0.0f32]; sr as usize * 3]); // 3s tail silence

        let mut tel = TelemetryEngine::new(sr as f32);
        let mut max_s = -96.0f32;
        for chunk in audio.chunks(128) {
            tel.update(chunk);
            if tel.lufs_short_term > max_s {
                max_s = tel.lufs_short_term;
            }
        }
        let expected_s = -23.0 + 10.0 * (1.0f64 / 3.0f64).log10(); // -27.7712 LUFS
        let err = (max_s as f64 - expected_s).abs();
        reports.push(LoudnessScenarioReport {
            scenario: "ebu_3341_11_short_term_1s_burst".to_string(),
            sample_rate_hz: sr,
            measured_momentary_lufs: tel.lufs_momentary,
            measured_short_term_lufs: max_s,
            measured_integrated_lufs: tel.lufs_integrated,
            reference_lufs: expected_s,
            ffmpeg_lufs: None,
            max_error_lu: err,
            tolerance_lu: 0.2,
            passed: err <= 0.2,
        });
    }

    reports
}

// ---------------------------------------------------------------------------
// 3. Rolling 2,048-Sample Fixed-Hop Spectrum Block-Size Invariance
// ---------------------------------------------------------------------------

fn evaluate_spectrum_invariance() -> Vec<SpectrumBlockReport> {
    let sr = 48_000.0f64;
    let total = SPECTRUM_FFT_SIZE * 4; // 8,192 frames = exact multiple of 64..2048 and 512 hop
                                       // Multi-tone signal: 100 Hz + 1,000 Hz (-20 dBFS peak) + 10,000 Hz
    let audio: Vec<[f32; 2]> = (0..total)
        .map(|i| {
            let t = i as f64 / sr;
            let s = (0.1 * (std::f64::consts::TAU * 1_000.0 * t).sin()
                + 0.05 * (std::f64::consts::TAU * 100.0 * t).sin()
                + 0.05 * (std::f64::consts::TAU * 10_000.0 * t).sin()) as f32;
            [s, s]
        })
        .collect();

    // Baseline 2,048-frame callback reference
    let mut ref_tel = TelemetryEngine::new(sr as f32);
    for chunk in audio.chunks(2048) {
        ref_tel.update(chunk);
    }
    let ref_spec = ref_tel.calibrated_spectrum_32;
    assert_eq!(
        ref_tel.fft_frames_analyzed(),
        (total / SPECTRUM_HOP_SIZE) as u64
    );

    let schedules: Vec<(&str, Vec<usize>)> = vec![
        ("fixed_64", vec![64]),
        ("fixed_128", vec![128]),
        ("fixed_256", vec![256]),
        ("fixed_512", vec![512]),
        ("fixed_1024", vec![1024]),
        ("fixed_2048", vec![2048]),
        ("irregular_prime_mix", IRREGULAR_BLOCK_SCHEDULE.to_vec()),
    ];

    let mut reports = Vec::new();
    for (name, sched) in schedules {
        let mut tel = TelemetryEngine::new(sr as f32);
        let mut pos = 0usize;
        let mut step = 0usize;
        while pos < audio.len() {
            let n = sched[step % sched.len()].min(audio.len() - pos);
            tel.update(&audio[pos..pos + n]);
            pos += n;
            step += 1;
        }
        let mut max_diff = 0.0f32;
        for b in 0..32 {
            max_diff = max_diff.max((tel.calibrated_spectrum_32[b] - ref_spec[b]).abs());
        }
        // 1 kHz (-20 dBFS peak -> -23.01 dBFS RMS) must be well above the -60 dB floor!
        let band_1k = tel.calibrated_spectrum_32[17];
        let passed = max_diff < 1e-3 && (band_1k - (-23.01)).abs() < 0.35;
        reports.push(SpectrumBlockReport {
            block_schedule: name.to_string(),
            band_1khz_calibrated_db: band_1k,
            max_diff_vs_2048_db: max_diff,
            passed,
        });
    }

    // Verify visual smoothing & tilt do NOT mutate calibrated_spectrum_32
    let mut vis_tel = TelemetryEngine::new(sr as f32);
    vis_tel.visual_smoothing = 0.8;
    vis_tel.visual_tilt_db_per_oct = 3.0;
    for chunk in audio.chunks(256) {
        vis_tel.update(chunk);
    }
    for b in 0..32 {
        assert!(
            (vis_tel.calibrated_spectrum_32[b] - ref_spec[b]).abs() < 1e-4,
            "Visual smoothing/tilt must never alter calibrated_spectrum_32 at band {}",
            b
        );
    }
    assert!(
        (vis_tel.spectrum_32[27] - vis_tel.calibrated_spectrum_32[27]).abs() > 3.0,
        "Visual tilt should visibly offset high-frequency display spectrum"
    );

    reports
}

// ---------------------------------------------------------------------------
// 4. ITU-R BS.1770-5 True-Peak Limiter (Live & Exported)
// ---------------------------------------------------------------------------

fn evaluate_true_peak_limiting() -> Vec<TruePeakCaseReport> {
    let sr = 48_000u32;
    let pattern = [0.9f32, 0.9, -0.9, -0.9];
    // 1 second of repeated [+0.9, +0.9, -0.9, -0.9] with 256-sample lead/tail silence
    let mut intersample_sig = vec![[0.0f32, 0.0f32]; 256];
    for i in 0..sr as usize {
        let s = pattern[i % 4];
        intersample_sig.push([s, s]);
    }
    intersample_sig.extend(vec![[0.0f32, 0.0f32]; 256]);
    let raw_tp_ref = ref_bs1770_true_peak_dbtp(&intersample_sig);
    assert!(
        raw_tp_ref > 2.0,
        "Unprocessed [+0.9, +0.9, -0.9, -0.9] must exceed +2.0 dBTP, got {:.2}",
        raw_tp_ref
    );

    let mut reports = Vec::new();

    // Case 1: Live AudioPipeline (Preset 01 / -0.2 dBTP ceiling) with irregular block schedule
    {
        let mut pipe = AudioPipeline::new(sr as f32);
        pipe.limiter.threshold = 10.0f32.powf(-0.2 / 20.0);
        let lat = pipe.limiter.latency_samples();
        let out = run_pipeline_with_schedule(&mut pipe, &intersample_sig, IRREGULAR_BLOCK_SCHEDULE);
        let out_tp_ref = ref_bs1770_true_peak_dbtp(&out);
        let out_tp_ff = ffmpeg_ebur128_measure(&out, sr).map(|(_, p)| p);
        // Track peak GR across a fresh limiter run on the same signal
        let mut lim_probe = BrickwallLimiter::new_with_mode(sr as f32, LimiterMode::TruePeak);
        lim_probe.threshold = pipe.limiter.threshold;
        let mut probe_buf = intersample_sig.clone();
        lim_probe.process(&mut probe_buf);
        let gr = lim_probe.last_block_gr_db();

        let passed = out_tp_ref <= -0.15
            && out_tp_ff.map(|p| p <= -0.10).unwrap_or(true)
            && gr <= -2.0
            && lat > 0;
        reports.push(TruePeakCaseReport {
            path: "live_pipeline_true_peak_irregular_blocks".to_string(),
            input_true_peak_dbtp: raw_tp_ref,
            ceiling_dbtp: -0.2,
            output_true_peak_ref_dbtp: out_tp_ref,
            output_true_peak_ffmpeg_dbtp: out_tp_ff,
            measured_gr_db: gr,
            lookahead_samples: lat,
            passed,
        });
    }

    // Case 2: Exported Audio Editor chain (`editor_dsp::apply_processing_chain`, -1.0 dBTP ceiling)
    {
        let mut buf = intersample_sig.clone();
        let cfg = ExportConfig {
            output_path: PathBuf::from("/tmp/unused.flac"),
            source_path: None,
            format: ExportFormat::Flac24,
            apply_eq: false,
            eq_gains: [0.0; 10],
            hpf_30hz: false,
            air_boost: false,
            apply_restoration: false,
            apply_limiter: true,
            preserve_tags: false,
            title_suffix: None,
        };
        apply_processing_chain(&mut buf, sr as f32, &cfg);
        let out_tp_ref = ref_bs1770_true_peak_dbtp(&buf);
        let out_tp_ff = ffmpeg_ebur128_measure(&buf, sr).map(|(_, p)| p);
        let passed = out_tp_ref <= -0.95 && out_tp_ff.map(|p| p <= -0.90).unwrap_or(true);
        reports.push(TruePeakCaseReport {
            path: "exported_editor_dsp_chain_compensated".to_string(),
            input_true_peak_dbtp: raw_tp_ref,
            ceiling_dbtp: -1.0,
            output_true_peak_ref_dbtp: out_tp_ref,
            output_true_peak_ffmpeg_dbtp: out_tp_ff,
            measured_gr_db: (out_tp_ref - raw_tp_ref) as f32,
            lookahead_samples: 0, // latency-compensated offline export
            passed,
        });
    }

    // Case 3: Exported LosslessRestorer chain (-0.2 dBTP ceiling)
    {
        let mut buf = intersample_sig.clone();
        let mut restorer = LosslessRestorer::new(sr as f32);
        restorer.process_stereo_buffer(&mut buf, &[0.0; 10], false, false);
        let out_tp_ref = ref_bs1770_true_peak_dbtp(&buf);
        let out_tp_ff = ffmpeg_ebur128_measure(&buf, sr).map(|(_, p)| p);
        let passed = out_tp_ref <= -0.15 && out_tp_ff.map(|p| p <= -0.10).unwrap_or(true);
        reports.push(TruePeakCaseReport {
            path: "exported_lossless_restorer_compensated".to_string(),
            input_true_peak_dbtp: raw_tp_ref,
            ceiling_dbtp: -0.2,
            output_true_peak_ref_dbtp: out_tp_ref,
            output_true_peak_ffmpeg_dbtp: out_tp_ff,
            measured_gr_db: restorer.limiter.last_block_gr_db(),
            lookahead_samples: 0,
            passed,
        });
    }

    // Case 4: Selectable zero-latency SamplePeak path check (must have 0 latency & sample ceiling <= -0.2 dBFS)
    {
        let mut lim = BrickwallLimiter::new_with_mode(sr as f32, LimiterMode::SamplePeak);
        assert_eq!(lim.latency_samples(), 0);
        let mut hot = vec![[1.8f32, -1.8f32]; 1024];
        lim.process(&mut hot);
        let max_sample = hot
            .iter()
            .fold(0.0f32, |acc, f| acc.max(f[0].abs()).max(f[1].abs()));
        let max_sample_db = 20.0 * (max_sample as f64).log10();
        let passed = lim.latency_samples() == 0
            && max_sample <= lim.threshold + 1e-4
            && lim.last_block_gr_db() < -5.0;
        reports.push(TruePeakCaseReport {
            path: "selectable_zero_latency_sample_peak".to_string(),
            input_true_peak_dbtp: 20.0 * 1.8f64.log10(),
            ceiling_dbtp: -0.2,
            output_true_peak_ref_dbtp: max_sample_db,
            output_true_peak_ffmpeg_dbtp: None,
            measured_gr_db: lim.last_block_gr_db(),
            lookahead_samples: 0,
            passed,
        });
    }

    // Verify TruePeakDetector::measure_buffer_dbtp agrees closely with independent ref_bs1770_true_peak_dbtp
    let prod_tp = TruePeakDetector::measure_buffer_dbtp(&intersample_sig) as f64;
    assert!(
        (prod_tp - raw_tp_ref).abs() < 0.25,
        "Production TruePeakDetector ({:.3} dBTP) diverged from independent BS.1770 ref ({:.3} dBTP)",
        prod_tp,
        raw_tp_ref
    );

    reports
}

// ---------------------------------------------------------------------------
// 5. Test Signals Calibration & Continuous-Phase Sweep
// ---------------------------------------------------------------------------

fn evaluate_test_signals() -> TestSignalReport {
    let sr = 48_000.0;
    let mut gen = TestSignalGenerator::new(sr);

    // 1 kHz Sine
    let sine = gen.generate(TestToneMode::Sine1k, sr as usize);
    let sine_peak = sine.iter().fold(0.0f64, |a, f| a.max((f[0] as f64).abs()));
    let sine_peak_db = 20.0 * sine_peak.log10();
    let sine_1k_dft = ref_measure_tone_dbfs(&sine, sr, 1_000.0);
    let zc_1k = sine
        .windows(2)
        .filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0)
        .count() as f64;
    let label = TestToneMode::Sine1k.label().to_string();
    let desc = TestToneMode::Sine1k.description().to_string();

    // 20 Hz - 20 kHz Continuous-Phase Log Sweep
    gen.reset();
    let n_sweep = (SWEEP_DURATION_SECS * sr) as usize;
    let sweep = gen.generate(TestToneMode::FrequencySweep, n_sweep);
    let sweep_peak = sweep.iter().fold(0.0f64, |a, f| a.max((f[0] as f64).abs()));
    let sweep_peak_db = 20.0 * sweep_peak.log10();

    let zc_rate = |t0: f64, t1: f64| -> f64 {
        let i0 = (t0 * sr) as usize;
        let i1 = (t1 * sr).min(n_sweep as f64) as usize;
        let zc = sweep[i0..i1]
            .windows(2)
            .filter(|w| w[0][0] <= 0.0 && w[1][0] > 0.0)
            .count();
        zc as f64 / (t1 - t0)
    };
    let f_start = zc_rate(0.0, 0.20); // ~28.5 Hz
    let f_mid = zc_rate(0.95, 1.05); // ~632.5 Hz
    let f_end = zc_rate(1.96, 1.999); // ~18.6 kHz (<= 20 kHz, zero Nyquist aliasing!)

    let passed = (sine_peak - SINE_1K_AMPLITUDE).abs() < 1e-3
        && (sine_peak_db - SINE_1K_DBFS).abs() < 0.02
        && (sine_1k_dft - SINE_1K_DBFS).abs() < 0.05
        && (zc_1k - 1_000.0).abs() <= 1.0
        && label.contains("-7.96 dBFS")
        && desc.contains("-7.96 dBFS")
        && !desc.contains("0.0dBFS")
        && sweep_peak <= SWEEP_AMPLITUDE + 1e-4
        && (f_start - 28.5).abs() < 8.0
        && (f_mid - 632.5).abs() < 40.0
        && f_end > 16_500.0
        && f_end <= 20_500.0;

    TestSignalReport {
        sine_1k_peak_dbfs: sine_peak_db,
        sine_1k_measured_hz: zc_1k,
        sine_1k_label: label,
        sweep_peak_dbfs: sweep_peak_db,
        sweep_start_hz: f_start,
        sweep_mid_hz: f_mid,
        sweep_end_hz: f_end,
        passed,
    }
}

// ---------------------------------------------------------------------------
// 6. Gain-Matched Bypass & Preset Transitions (Exit Gate)
// ---------------------------------------------------------------------------

fn evaluate_bypass_and_preset_transitions() -> BypassTransitionReport {
    let sr = 48_000.0f64;

    // 4 canonical stimuli: silence, unit impulse, continuous log sweep, asymmetric stereo signal
    let silence = vec![[0.0f32, 0.0f32]; 4096];
    let mut impulse = vec![[0.0f32, 0.0f32]; 4096];
    impulse[512] = [0.8, 0.8];
    let mut gen = TestSignalGenerator::new(sr);
    let sweep = gen.generate(TestToneMode::FrequencySweep, 8192);
    let stereo: Vec<[f32; 2]> = (0..8192)
        .map(|i| {
            let t = i as f64 / sr;
            let l = (0.35 * (std::f64::consts::TAU * 1_000.0 * t).sin()) as f32;
            let r = (0.35 * (std::f64::consts::TAU * 1_500.0 * t + 0.7).sin()) as f32;
            [l, r]
        })
        .collect();

    // A. Bypass bit-exact verification across all 4 stimuli with irregular blocks
    let mut bypass_max_err = 0.0f32;
    for stimulus in [&silence, &impulse, &sweep, &stereo] {
        let mut pipe = AudioPipeline::new(sr as f32);
        pipe.bypass = true;
        let out = run_pipeline_with_schedule(&mut pipe, stimulus, IRREGULAR_BLOCK_SCHEDULE);
        assert_eq!(
            pipe.telemetry.measurement_location,
            LoudnessMeasurementLocation::BypassInput
        );
        for (a, b) in out.iter().zip(stimulus.iter()) {
            bypass_max_err = bypass_max_err
                .max((a[0] - b[0]).abs())
                .max((a[1] - b[1]).abs());
        }
    }

    // B. Gain-matched Preset 01 (Flat / Pure Direct) vs Bypass on 1 kHz stereo sine
    let presets = MasteringPreset::all();
    let tone = make_stereo_sine(sr, 1_000.0, 0.35, 16_384);
    let mut pipe_flat = AudioPipeline::new(sr as f32);
    pipe_flat.apply_mastering_preset(&presets[0]);
    let flat_out = run_pipeline_with_schedule(&mut pipe_flat, &tone, IRREGULAR_BLOCK_SCHEDULE);
    let in_db = ref_measure_tone_dbfs(&tone[2048..14_336], sr, 1_000.0);
    let flat_db = ref_measure_tone_dbfs(&flat_out[2048..14_336], sr, 1_000.0);
    let preset01_gain_diff = (flat_db - in_db).abs();

    // C. Live preset transitions across all 35 presets & bypass on all 4 stimuli
    let mut all_finite = true;
    let mut max_peak = 0.0f32;
    let mut pipe = AudioPipeline::new(sr as f32);

    // Rapid live sequence: Bypass -> Preset 01 -> 21 (Esports) -> 22 (Hip-Hop) -> all 35 presets -> Bypass
    let transition_order: Vec<Option<usize>> = std::iter::once(None)
        .chain((0..presets.len()).map(Some))
        .chain(std::iter::once(None))
        .collect();

    for stimulus in [&silence, &impulse, &sweep, &stereo] {
        let mut cursor = 0usize;
        for (step, maybe_preset) in transition_order.iter().enumerate() {
            match maybe_preset {
                Some(idx) => {
                    pipe.bypass = false;
                    pipe.apply_mastering_preset(&presets[*idx]);
                }
                None => {
                    pipe.bypass = true;
                }
            }
            let block_len =
                IRREGULAR_BLOCK_SCHEDULE[step % IRREGULAR_BLOCK_SCHEDULE.len()].min(stimulus.len());
            let mut block = Vec::with_capacity(block_len);
            for k in 0..block_len {
                block.push(stimulus[(cursor + k) % stimulus.len()]);
            }
            cursor = (cursor + block_len) % stimulus.len();
            pipe.process(&mut block);

            for frame in &block {
                if !frame[0].is_finite() || !frame[1].is_finite() {
                    all_finite = false;
                }
                max_peak = max_peak.max(frame[0].abs()).max(frame[1].abs());
            }
        }
    }

    // Verify silence input decays to near-zero after transitions (zero runaway oscillation)
    pipe.bypass = false;
    pipe.apply_mastering_preset(&presets[0]);
    let mut tail = vec![[0.0f32, 0.0f32]; 48_000];
    pipe.process(&mut tail);
    let final_tail_peak = tail[44_000..]
        .iter()
        .fold(0.0f32, |acc, f| acc.max(f[0].abs()).max(f[1].abs()));

    let passed = bypass_max_err == 0.0
        && preset01_gain_diff < 0.25
        && all_finite
        && max_peak <= 1.05
        && final_tail_peak < 1e-4;

    BypassTransitionReport {
        bypass_max_error: bypass_max_err,
        preset01_1khz_gain_diff_db: preset01_gain_diff,
        presets_tested: presets.len(),
        max_transition_peak: max_peak,
        all_finite,
        passed,
    }
}

fn format_markdown_report(r: &Phase2AccuracyReport) -> String {
    let mut md = String::new();
    md.push_str("# Orchestria Phase 2 (v1.3.8) — Audio Accuracy Report\n\n");
    md.push_str(&format!("- **Toolchain:** `{}`\n", r.rustc_version));
    md.push_str(&format!("- **Platform:** `{}` / `{}`\n", r.os, r.arch));
    md.push_str(&format!(
        "- **Rubato Comparison:** `{}`\n",
        r.rubato_version
    ));
    md.push_str(&format!(
        "- **FFmpeg Reference:** `{}`\n",
        r.ffmpeg_version.as_deref().unwrap_or("unavailable")
    ));
    md.push_str(&format!(
        "- **Overall Conformance Gate:** `{}`\n\n",
        if r.all_gates_passed { "PASS" } else { "FAIL" }
    ));

    md.push_str("## 1. Rate Conversion (44.1 / 48 / 96 / 192 kHz vs Rubato)\n\n");
    md.push_str("| Pair | Passband (Hz) | Stopband (Hz) | Taps | Orchestria Ripple (dB) | Orchestria Stopband (dB) | Rubato Ripple (dB) | Rubato Stopband (dB) | Gate |\n");
    md.push_str("|---|---:|---:|---:|---:|---:|---:|---:|:---:|\n");
    for p in &r.rate_conversion {
        md.push_str(&format!(
            "| {} -> {} | {:.0} | {:.0} | {} | {:.4} | {:.2} | {:.4} | {:.2} | {} |\n",
            p.src_rate_hz,
            p.dst_rate_hz,
            p.passband_end_hz,
            p.stopband_start_hz,
            p.kernel_taps,
            p.orchestria_max_passband_error_db,
            p.orchestria_min_stopband_rejection_db,
            p.rubato_max_passband_error_db,
            p.rubato_min_stopband_rejection_db,
            if p.passed { "PASS" } else { "FAIL" }
        ));
    }

    md.push_str("\n## 2. ITU-R BS.1770 / EBU R128 Loudness\n\n");
    md.push_str("| Scenario | Rate | M (LUFS) | S (LUFS) | I (LUFS) | Ref (LUFS) | FFmpeg (LUFS) | Error (LU) | Gate |\n");
    md.push_str("|---|---:|---:|---:|---:|---:|---:|---:|:---:|\n");
    for l in &r.loudness {
        let ff = l
            .ffmpeg_lufs
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "n/a".to_string());
        md.push_str(&format!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} | {} | {:.3} | {} |\n",
            l.scenario,
            l.sample_rate_hz,
            l.measured_momentary_lufs,
            l.measured_short_term_lufs,
            l.measured_integrated_lufs,
            l.reference_lufs,
            ff,
            l.max_error_lu,
            if l.passed { "PASS" } else { "FAIL" }
        ));
    }

    md.push_str("\n## 3. Rolling 2,048-Sample Fixed-Hop Spectrum Invariance\n\n");
    md.push_str("| Schedule | 1 kHz Calibrated (dBFS) | Max Diff vs 2048f (dB) | Gate |\n");
    md.push_str("|---|---:|---:|:---:|\n");
    for s in &r.spectrum {
        md.push_str(&format!(
            "| {} | {:.3} | {:.5} | {} |\n",
            s.block_schedule,
            s.band_1khz_calibrated_db,
            s.max_diff_vs_2048_db,
            if s.passed { "PASS" } else { "FAIL" }
        ));
    }

    md.push_str("\n## 4. ITU-R BS.1770-5 True-Peak Limiter\n\n");
    md.push_str("| Path | Input (dBTP) | Ceiling (dBTP) | Out Ref (dBTP) | Out FFmpeg (dBTP) | GR (dB) | Latency (f) | Gate |\n");
    md.push_str("|---|---:|---:|---:|---:|---:|---:|:---:|\n");
    for t in &r.true_peak {
        let ff = t
            .output_true_peak_ffmpeg_dbtp
            .map(|v| format!("{:.2}", v))
            .unwrap_or_else(|| "n/a".to_string());
        md.push_str(&format!(
            "| {} | {:.2} | {:.2} | {:.3} | {} | {:.2} | {} | {} |\n",
            t.path,
            t.input_true_peak_dbtp,
            t.ceiling_dbtp,
            t.output_true_peak_ref_dbtp,
            ff,
            t.measured_gr_db,
            t.lookahead_samples,
            if t.passed { "PASS" } else { "FAIL" }
        ));
    }

    md.push_str("\n## 5. Test Signals & 6. Bypass / Preset Transitions\n\n");
    md.push_str(&format!(
        "- **Sine1k:** `{}` | peak `{:.3} dBFS` | freq `{:.1} Hz` | Gate: `{}`\n",
        r.test_signals.sine_1k_label,
        r.test_signals.sine_1k_peak_dbfs,
        r.test_signals.sine_1k_measured_hz,
        if r.test_signals.passed {
            "PASS"
        } else {
            "FAIL"
        }
    ));
    md.push_str(&format!(
        "- **Log Sweep:** peak `{:.3} dBFS` | start `{:.1} Hz` | mid `{:.1} Hz` | end `{:.1} Hz`\n",
        r.test_signals.sweep_peak_dbfs,
        r.test_signals.sweep_start_hz,
        r.test_signals.sweep_mid_hz,
        r.test_signals.sweep_end_hz
    ));
    md.push_str(&format!(
        "- **Bypass & Transitions ({} presets):** bypass max diff `{:.6}` | Preset 01 1 kHz gain diff `{:.4} dB` | max peak `{:.4}` | all finite `{}` | Gate: `{}`\n",
        r.bypass_and_transitions.presets_tested,
        r.bypass_and_transitions.bypass_max_error,
        r.bypass_and_transitions.preset01_1khz_gain_diff_db,
        r.bypass_and_transitions.max_transition_peak,
        r.bypass_and_transitions.all_finite,
        if r.bypass_and_transitions.passed { "PASS" } else { "FAIL" }
    ));

    md
}

#[test]
fn test_phase2_audio_accuracy_conformance_and_report() {
    let rate_conversion = evaluate_rate_conversion_matrix();
    let loudness = evaluate_loudness_suite();
    let spectrum = evaluate_spectrum_invariance();
    let true_peak = evaluate_true_peak_limiting();
    let test_signals = evaluate_test_signals();
    let bypass_and_transitions = evaluate_bypass_and_preset_transitions();

    let all_gates_passed = rate_conversion.iter().all(|r| r.passed)
        && loudness.iter().all(|l| l.passed)
        && spectrum.iter().all(|s| s.passed)
        && true_peak.iter().all(|t| t.passed)
        && test_signals.passed
        && bypass_and_transitions.passed;

    let report = Phase2AccuracyReport {
        milestone: "v1.3.8 — Audio accuracy".to_string(),
        rustc_version: detect_rustc_version(),
        os: std::env::consts::OS.to_string(),
        arch: std::env::consts::ARCH.to_string(),
        rubato_version: "0.16.2".to_string(),
        ffmpeg_version: detect_ffmpeg_version(),
        standards_references: vec![
            "ITU-R BS.1770-5 (K-weighting & 4x oversampled true-peak)".to_string(),
            "EBU R128 / EBU Tech 3341 (400 ms M, 3 s S, -70 LUFS / -10 LU gated I)".to_string(),
            "ISO 266 1/3-octave calibrated band RMS".to_string(),
        ],
        rate_conversion,
        loudness,
        spectrum,
        true_peak,
        test_signals,
        bypass_and_transitions,
        all_gates_passed,
    };

    let md = format_markdown_report(&report);
    if let Ok(dir) = std::env::var("ORCHESTRIA_ACCURACY_REPORT_DIR") {
        let out_dir = PathBuf::from(dir);
        std::fs::create_dir_all(&out_dir).expect("create accuracy report directory");
        let json = serde_json::to_string_pretty(&report).expect("serialize accuracy report JSON");
        std::fs::write(out_dir.join("audio_accuracy_report.json"), json)
            .expect("write audio_accuracy_report.json");
        std::fs::write(out_dir.join("audio_accuracy_report.md"), &md)
            .expect("write audio_accuracy_report.md");
    }

    assert!(
        report.all_gates_passed,
        "One or more Phase 2 audio accuracy conformance gates failed:\n{}",
        md
    );
}
