//! Labeled transcoding-detection validation benchmark (`v1.5.0`, Phase 6).
//!
//! Evaluates `orchestria::harvest::spectral` against deterministic labeled fixtures across:
//! 1. `known_conversions` (expected positive: lossy brickwall inside lossless container)
//! 2. `original_recordings` (expected negative: full-band CD & Hi-Res)
//! 3. `older_masters` (expected negative: warm analog/vinyl gradual HF rolloff, no brickwall)
//! 4. `silence` (expected non-fake: pure digital silence, quiet pad, quiet intro + short clip)
//! 5. `naturally_limited_bandwidth` (expected non-fake: low sample rates, solo bass/cello, speech)
//!
//! Reports per-category false-positive and false-negative rates to
//! `ORCHESTRIA_SPECTRAL_REPORT_DIR` (default `target/spectral-reports/`).

use orchestria::harvest::spectral::{
    analyze_file, analyze_samples, QualityVerdict, SpectralAnalysisResult, SpectralConfidence,
};
use rustfft::num_complex::Complex;
use rustfft::FftPlanner;
use serde::Serialize;
use std::f32::consts::{PI, TAU};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const SYNTH_FFT: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum ExpectedLabel {
    TranscodePositive,
    AuthenticNegative,
    InconclusiveNonFake,
}

#[derive(Debug, Clone, Serialize)]
struct FixtureOutcome {
    category: String,
    name: String,
    expected: ExpectedLabel,
    predicted_confidence: String,
    verdict: String,
    cutoff_hz: f32,
    cliff_drop_db: f32,
    dead_zone_db: f32,
    active_seconds: f32,
    is_upsampled_hires: bool,
    flagged_fake: bool,
    false_positive: bool,
    false_negative: bool,
    evidence: String,
}

#[derive(Debug, Clone, Serialize)]
struct CategorySummary {
    category: String,
    total: usize,
    flagged_fake: usize,
    confirmed_authentic: usize,
    inconclusive: usize,
    false_positives: usize,
    false_negatives: usize,
    fp_rate_pct: f64,
    fn_rate_pct: f64,
}

#[derive(Debug, Clone, Serialize)]
struct SpectralValidationReport {
    ffmpeg_available: bool,
    skipped_ffmpeg_fixtures: usize,
    categories: Vec<CategorySummary>,
    fixtures: Vec<FixtureOutcome>,
}

struct XorShift64(u64);

impl XorShift64 {
    fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        ((x as f64 / u64::MAX as f64) * 2.0 - 1.0) as f32
    }
}

fn synthesize_broadband(
    seed: u64,
    sample_rate: u32,
    duration_secs: f32,
    rolloff_start_hz: f32,
    rolloff_db_per_oct: f32,
    brickwall_hz: Option<f32>,
    hiss_floor_db: Option<f32>,
) -> Vec<f32> {
    let total = (sample_rate as f32 * duration_secs) as usize;
    let nyquist = sample_rate as f32 / 2.0;
    let max_freq = brickwall_hz.unwrap_or(nyquist - 400.0).min(nyquist - 400.0);

    let block = SYNTH_FFT;
    let hop = block / 4;
    let mut planner = FftPlanner::<f32>::new();
    let ifft = planner.plan_fft_inverse(block);
    let bin_hz = sample_rate as f32 / block as f32;
    let mut rng = XorShift64(seed);
    let synth_win: Vec<f32> = (0..block)
        .map(|i| {
            let x = TAU * i as f32 / block as f32;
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
            let base_db = -3.0 * (freq / 200.0).max(1.0).log2();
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

    let mut trimmed = out[block..(block + total).min(out.len())].to_vec();
    trimmed.resize(total, 0.0);

    let rms = (trimmed
        .iter()
        .map(|&s| (s as f64) * (s as f64))
        .sum::<f64>()
        / trimmed.len().max(1) as f64)
        .sqrt() as f32;
    if rms > 1e-6 {
        let gain = 0.20 / rms;
        for s in &mut trimmed {
            *s = (*s * gain).clamp(-0.98, 0.98);
        }
    }

    if let Some(floor_db) = hiss_floor_db {
        let hiss_amp = 10.0f32.powf(floor_db / 20.0);
        for s in &mut trimmed {
            *s = (*s + rng.next_f32() * hiss_amp).clamp(-0.98, 0.98);
        }
    }
    trimmed
}

fn synthesize_harmonic_instrument(
    sample_rate: u32,
    duration_secs: f32,
    fundamental_hz: f32,
    harmonics: usize,
) -> Vec<f32> {
    let total = (sample_rate as f32 * duration_secs) as usize;
    let mut out = Vec::with_capacity(total);
    for i in 0..total {
        let t = i as f32 / sample_rate as f32;
        let vibrato = 1.0 + 0.004 * (TAU * 5.2 * t).sin();
        let mut s = 0.0f32;
        for h in 1..=harmonics {
            let amp = 1.0 / (h as f32).powf(1.3);
            s += amp * (TAU * fundamental_hz * vibrato * h as f32 * t).sin();
        }
        out.push((s * 0.22).clamp(-0.95, 0.95));
    }
    out
}

fn write_wav_16bit_stereo(path: &Path, left: &[f32], right: &[f32], sample_rate: u32) {
    let frames = left.len().min(right.len());
    let data_bytes = (frames * 4) as u32;
    let mut f = File::create(path).expect("create wav");
    f.write_all(b"RIFF").unwrap();
    f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
    f.write_all(b"WAVEfmt ").unwrap();
    f.write_all(&16u32.to_le_bytes()).unwrap();
    f.write_all(&1u16.to_le_bytes()).unwrap();
    f.write_all(&2u16.to_le_bytes()).unwrap();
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

fn verdict_label(v: &QualityVerdict) -> String {
    match v {
        QualityVerdict::TrueLosslessHiRes => "TrueLosslessHiRes".to_string(),
        QualityVerdict::TrueLosslessCD => "TrueLosslessCD".to_string(),
        QualityVerdict::NearLossless320k => "NearLossless320k".to_string(),
        QualityVerdict::LossyCutoff(hz) => format!("LossyCutoff({hz})"),
        QualityVerdict::FakeLossless(hz) => format!("FakeLossless({hz})"),
    }
}

fn record_outcome(
    category: &str,
    name: &str,
    expected: ExpectedLabel,
    res: SpectralAnalysisResult,
) -> FixtureOutcome {
    let flagged_fake =
        res.confidence == SpectralConfidence::ConfirmedFake || res.is_upsampled_hires;
    let false_positive = expected != ExpectedLabel::TranscodePositive && flagged_fake;
    let false_negative = expected == ExpectedLabel::TranscodePositive && !flagged_fake;
    FixtureOutcome {
        category: category.to_string(),
        name: name.to_string(),
        expected,
        predicted_confidence: format!("{:?}", res.confidence),
        verdict: verdict_label(&res.verdict),
        cutoff_hz: res.cutoff_freq_hz,
        cliff_drop_db: res.cliff_drop_db,
        dead_zone_db: res.dead_zone_db,
        active_seconds: res.active_seconds,
        is_upsampled_hires: res.is_upsampled_hires,
        flagged_fake,
        false_positive,
        false_negative,
        evidence: res.evidence_summary(),
    }
}

fn summarize(category: &str, items: &[FixtureOutcome]) -> CategorySummary {
    let subset: Vec<&FixtureOutcome> = items.iter().filter(|f| f.category == category).collect();
    let total = subset.len();
    let flagged_fake = subset.iter().filter(|f| f.flagged_fake).count();
    let confirmed_authentic = subset
        .iter()
        .filter(|f| f.predicted_confidence == "ConfirmedAuthentic")
        .count();
    let inconclusive = subset
        .iter()
        .filter(|f| f.predicted_confidence == "Inconclusive")
        .count();
    let false_positives = subset.iter().filter(|f| f.false_positive).count();
    let false_negatives = subset.iter().filter(|f| f.false_negative).count();
    let fp_rate_pct = if total > 0 {
        (false_positives as f64 / total as f64) * 100.0
    } else {
        0.0
    };
    let fn_rate_pct = if total > 0 {
        (false_negatives as f64 / total as f64) * 100.0
    } else {
        0.0
    };
    CategorySummary {
        category: category.to_string(),
        total,
        flagged_fake,
        confirmed_authentic,
        inconclusive,
        false_positives,
        false_negatives,
        fp_rate_pct,
        fn_rate_pct,
    }
}

fn write_reports(report: &SpectralValidationReport) {
    let dir = std::env::var("ORCHESTRIA_SPECTRAL_REPORT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("target/spectral-reports"));
    let _ = fs::create_dir_all(&dir);
    let json_path = dir.join("spectral_validation_report.json");
    let md_path = dir.join("spectral_validation_report.md");

    let json = serde_json::to_string_pretty(report).expect("serialize spectral report");
    fs::write(&json_path, json).expect("write spectral json report");

    let mut md = String::new();
    md.push_str("# Spectral Transcoding Validation Report\n\n");
    md.push_str(&format!(
        "- **FFmpeg available:** `{}` (skipped FFmpeg fixtures: `{}`)\n",
        report.ffmpeg_available, report.skipped_ffmpeg_fixtures
    ));
    md.push_str(
        "- **Detection rule:** `ConfirmedFake` (lossless container, >= 5.0 s active, brickwall cliff >= 22 dB, dead zone <= -72 dB, cutoff < 18.8 kHz) or `is_upsampled_hires` (`>= 88.2 kHz` container with dead ultrasonic band).\n\n",
    );
    md.push_str(
        "| Category | Total | Flagged | Authentic | Inconclusive | FP | FN | FP Rate | FN Rate |\n",
    );
    md.push_str("|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for c in &report.categories {
        md.push_str(&format!(
            "| `{}` | {} | {} | {} | {} | {} | {} | {:.1}% | {:.1}% |\n",
            c.category,
            c.total,
            c.flagged_fake,
            c.confirmed_authentic,
            c.inconclusive,
            c.false_positives,
            c.false_negatives,
            c.fp_rate_pct,
            c.fn_rate_pct
        ));
    }
    md.push_str("\n## Per-Fixture Evidence\n\n");
    md.push_str("| Category | Fixture | Expected | Verdict | Cutoff (Hz) | Cliff (dB) | Floor (dB) | Active (s) | Upsampled | Result |\n");
    md.push_str("|---|---|---|---|---:|---:|---:|---:|:---:|:---:|\n");
    for f in &report.fixtures {
        let status = if f.false_positive {
            "FP"
        } else if f.false_negative {
            "FN"
        } else {
            "OK"
        };
        md.push_str(&format!(
            "| `{}` | `{}` | `{:?}` | `{}` | {:.0} | {:.1} | {:.1} | {:.1} | {} | **{}** |\n",
            f.category,
            f.name,
            f.expected,
            f.verdict,
            f.cutoff_hz,
            f.cliff_drop_db,
            f.dead_zone_db,
            f.active_seconds,
            if f.is_upsampled_hires { "yes" } else { "no" },
            status
        ));
    }
    fs::write(&md_path, md).expect("write spectral md report");
}

#[test]
fn validate_spectral_transcoding_categories_and_publish_rates() {
    let mut fixtures = Vec::new();
    let ffmpeg_available = Command::new("ffmpeg")
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let require_ffmpeg = std::env::var("ORCHESTRIA_REQUIRE_FFMPEG").as_deref() == Ok("1");
    if require_ffmpeg {
        assert!(
            ffmpeg_available,
            "ORCHESTRIA_REQUIRE_FFMPEG=1 but ffmpeg missing"
        );
    }

    // 1. Known conversions (expected TranscodePositive)
    for (name, seed, sr, wall) in [
        ("synth_brickwall_16k_44k1_a", 0x1001, 44_100, 16_000.0),
        ("synth_brickwall_16k_44k1_b", 0x1002, 44_100, 16_000.0),
        ("synth_brickwall_18k_48k", 0x1003, 48_000, 18_000.0),
        ("synth_upsampled_96k_from_cd", 0x1004, 96_000, 21_000.0),
    ] {
        let pcm = synthesize_broadband(seed, sr, 8.0, sr as f32, 0.0, Some(wall), None);
        fixtures.push(record_outcome(
            "known_conversions",
            name,
            ExpectedLabel::TranscodePositive,
            analyze_samples(&pcm, sr, true),
        ));
    }

    let mut skipped_ffmpeg_fixtures = 0usize;
    if ffmpeg_available {
        let tmp =
            std::env::temp_dir().join(format!("orchestria_spectral_val_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let left = synthesize_broadband(0x2001, 44_100, 14.0, 22_050.0, 0.0, None, None);
        let mut right = left.clone();
        right.rotate_left(137);
        let wav = tmp.join("master.wav");
        write_wav_16bit_stereo(&wav, &left, &right, 44_100);

        let run_ff = |args: &[&str]| {
            let st = Command::new("ffmpeg")
                .args(["-y", "-loglevel", "error"])
                .args(args)
                .status()
                .expect("run ffmpeg");
            assert!(st.success(), "ffmpeg failed for {:?}", args);
        };

        let genuine_flac = tmp.join("genuine.flac");
        run_ff(&["-i", wav.to_str().unwrap(), genuine_flac.to_str().unwrap()]);
        fixtures.push(record_outcome(
            "original_recordings",
            "ffmpeg_wav_to_flac_44k1",
            ExpectedLabel::AuthenticNegative,
            analyze_file(&genuine_flac).expect("analyze genuine flac"),
        ));

        for (label, codec_args, mid_name) in [
            ("ffmpeg_mp3_128k_to_flac", vec!["-b:a", "128k"], "m128.mp3"),
            ("ffmpeg_mp3_192k_to_flac", vec!["-b:a", "192k"], "m192.mp3"),
            (
                "ffmpeg_aac_128k_to_flac",
                vec!["-c:a", "aac", "-b:a", "128k"],
                "a128.m4a",
            ),
        ] {
            let mid = tmp.join(mid_name);
            let fake_flac = tmp.join(format!("{label}.flac"));
            let mut enc = vec!["-i", wav.to_str().unwrap()];
            enc.extend(codec_args.iter().copied());
            enc.push(mid.to_str().unwrap());
            run_ff(&enc);
            run_ff(&["-i", mid.to_str().unwrap(), fake_flac.to_str().unwrap()]);
            fixtures.push(record_outcome(
                "known_conversions",
                label,
                ExpectedLabel::TranscodePositive,
                analyze_file(&fake_flac).expect("analyze fake flac"),
            ));
        }

        let _ = fs::remove_dir_all(&tmp);
    } else {
        skipped_ffmpeg_fixtures = 4;
    }

    // 2. Original full-band recordings (expected AuthenticNegative)
    for (name, seed, sr, wall) in [
        ("fullband_44k1_a", 0x3001, 44_100, None),
        ("fullband_44k1_b", 0x3002, 44_100, None),
        ("fullband_48k", 0x3003, 48_000, None),
        ("genuine_hires_96k_36k", 0x3004, 96_000, Some(36_000.0)),
    ] {
        let pcm = synthesize_broadband(seed, sr, 8.0, sr as f32, 0.0, wall, None);
        fixtures.push(record_outcome(
            "original_recordings",
            name,
            ExpectedLabel::AuthenticNegative,
            analyze_samples(&pcm, sr, true),
        ));
    }

    // 3. Older warm masters (gradual rolloff + light tape/vinyl noise floor)
    for (name, seed, start_hz, slope, hiss_db) in [
        ("warm_jazz_12db_oct", 0x4001, 10_000.0, 12.0, Some(-68.0)),
        ("vintage_vinyl_18db_oct", 0x4002, 9_000.0, 18.0, Some(-62.0)),
        ("archive_tape_24db_oct", 0x4003, 8_000.0, 24.0, Some(-64.0)),
    ] {
        let pcm = synthesize_broadband(seed, 44_100, 8.0, start_hz, slope, None, hiss_db);
        fixtures.push(record_outcome(
            "older_masters",
            name,
            ExpectedLabel::AuthenticNegative,
            analyze_samples(&pcm, 44_100, true),
        ));
    }

    // 4. Silence & quiet intros (expected InconclusiveNonFake)
    let digital_silence = vec![0.0f32; 44_100 * 6];
    fixtures.push(record_outcome(
        "silence",
        "digital_zero_6s",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&digital_silence, 44_100, true),
    ));

    let quiet_pad: Vec<f32> = (0..(44_100 * 6))
        .map(|i| 0.0025 * (TAU * 330.0 * i as f32 / 44_100.0).sin())
        .collect();
    fixtures.push(record_outcome(
        "silence",
        "quiet_pad_minus52dbfs",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&quiet_pad, 44_100, true),
    ));

    let mut quiet_intro_short_clip = vec![0.0f32; 44_100 * 8];
    quiet_intro_short_clip.extend(synthesize_broadband(
        0x5001,
        44_100,
        1.5,
        44_100.0,
        0.0,
        Some(15_800.0),
        None,
    ));
    fixtures.push(record_outcome(
        "silence",
        "quiet_intro_plus_short_15k8_clip",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&quiet_intro_short_clip, 44_100, true),
    ));

    // 5. Naturally limited bandwidth (low sample rates, warm solo instruments, speech band)
    for (name, sr) in [
        ("low_rate_16khz", 16_000),
        ("low_rate_22k05", 22_050),
        ("low_rate_32khz", 32_000),
    ] {
        let pcm = synthesize_broadband(0x6001 + sr as u64, sr, 6.0, sr as f32, 0.0, None, None);
        fixtures.push(record_outcome(
            "naturally_limited_bandwidth",
            name,
            ExpectedLabel::InconclusiveNonFake,
            analyze_samples(&pcm, sr, true),
        ));
    }

    let solo_cello = synthesize_harmonic_instrument(44_100, 7.0, 130.8, 18);
    fixtures.push(record_outcome(
        "naturally_limited_bandwidth",
        "solo_cello_44k1",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&solo_cello, 44_100, true),
    ));

    let solo_flute = synthesize_harmonic_instrument(44_100, 7.0, 523.25, 10);
    fixtures.push(record_outcome(
        "naturally_limited_bandwidth",
        "solo_flute_44k1",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&solo_flute, 44_100, true),
    ));

    let speech_band = synthesize_broadband(
        0x6100,
        44_100,
        7.0,
        3_500.0,
        18.0,
        Some(8_000.0),
        Some(-66.0),
    );
    fixtures.push(record_outcome(
        "naturally_limited_bandwidth",
        "speech_band_8k_44k1",
        ExpectedLabel::InconclusiveNonFake,
        analyze_samples(&speech_band, 44_100, true),
    ));

    let cat_names = [
        "known_conversions",
        "original_recordings",
        "older_masters",
        "silence",
        "naturally_limited_bandwidth",
    ];
    let categories: Vec<CategorySummary> = cat_names
        .iter()
        .map(|name| summarize(name, &fixtures))
        .collect();

    let report = SpectralValidationReport {
        ffmpeg_available,
        skipped_ffmpeg_fixtures,
        categories,
        fixtures,
    };
    write_reports(&report);

    for c in &report.categories {
        println!(
            "[SPECTRAL] {:<28} total={} flagged={} FP={} ({:.1}%) FN={} ({:.1}%)",
            c.category,
            c.total,
            c.flagged_fake,
            c.false_positives,
            c.fp_rate_pct,
            c.false_negatives,
            c.fn_rate_pct
        );
    }

    // Gate: zero false positives on original recordings, older masters, and silence.
    for strict_neg in ["original_recordings", "older_masters", "silence"] {
        let cat = report
            .categories
            .iter()
            .find(|c| c.category == strict_neg)
            .unwrap();
        assert_eq!(
            cat.false_positives,
            0,
            "Unexpected false positive in {strict_neg}: {:#?}",
            report
                .fixtures
                .iter()
                .filter(|f| f.category == strict_neg && f.false_positive)
                .collect::<Vec<_>>()
        );
    }
    let known = report
        .categories
        .iter()
        .find(|c| c.category == "known_conversions")
        .unwrap();
    assert_eq!(
        known.confirmed_authentic, 0,
        "No known conversion (including upsampled Hi-Res) may report ConfirmedAuthentic"
    );
    assert_eq!(
        known.false_negatives,
        0,
        "Missed known conversion fixture(s): {:#?}",
        report
            .fixtures
            .iter()
            .filter(|f| f.category == "known_conversions" && f.false_negative)
            .collect::<Vec<_>>()
    );
}
