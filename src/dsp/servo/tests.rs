use super::*;
use std::time::Instant;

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
fn a1_capacity_limits_are_reachable() {
    for capacity in [1, 8, 64, 128, 140, 256] {
        let (mut writer, mut reader) = create_servo_ring_buffer(capacity, usize::MAX);
        let control = reader.control();
        let mut out = [[0.0; 2]; 128];
        assert_eq!(reader.startup_watermark(out.len()), capacity);
        assert_eq!(control.effective_target_frames(), capacity);
        assert_eq!(writer.write(&vec![[0.25; 2]; capacity]), capacity);
        assert_eq!(reader.read(&mut out), out.len());
        if capacity < out.len() {
            // The full ring cannot supply this block. Conceal the missing
            // tail and allow the next full ring to start another block.
            assert_eq!(control.underrun_count(), 1);
            assert_eq!(reader.available(), 0);
            assert_eq!(writer.write(&vec![[0.25; 2]; capacity]), capacity);
            assert_eq!(reader.read(&mut out), out.len());
            continue;
        }
        for _ in 0..1000 {
            assert_eq!(writer.write(&[[0.25; 2]; 128]), 128);
            assert_eq!(reader.read(&mut out), 128);
            assert!(out.iter().all(|frame| (frame[0] - 0.25).abs() < 0.001));
        }
        assert_eq!(control.underrun_count(), 0);
        assert_eq!(control.frame_accounting().dropped_frames, 0);
    }
}

#[test]
fn a1_trim_reset_and_automatic_target_changes_preserve_input() {
    let (mut writer, mut reader) = create_servo_ring_buffer(8192, 2048);
    let control = reader.control();
    let mut out = [[0.0; 2]; 512];
    let input = [[0.25; 2]; 512];
    assert_eq!(writer.write(&[[0.25; 2]; 4096]), 4096);
    control.set_user_target_frames(256, 2048, 0);
    assert_eq!(reader.read(&mut out), 512);
    assert_eq!(control.target_frames(), 256);
    assert_eq!(control.effective_target_frames(), 533);
    assert_eq!(control.maybe_step_up_cushion(3_000, 3), Some(384));
    assert_eq!(control.effective_target_frames(), 533);
    for call in 1..=3000 {
        match call {
            1 => control.request_reset(),
            2 => assert_eq!(control.maybe_step_up_cushion(14_000, 3), Some(512)),
            3 => assert_eq!(control.maybe_step_up_cushion(25_000, 3), Some(768)),
            1500 => control.set_target_frames(256),
            1501 => control.request_reset(),
            _ => {}
        }
        assert_eq!(writer.write(&input), 512);
        assert_eq!(reader.read(&mut out), 512);
        assert_eq!(control.underrun_count(), 0);
        assert_eq!(
            control.effective_target_frames(),
            control.target_frames().max(533)
        );
        assert!(out.iter().all(|frame| (frame[0] - 0.25).abs() < 0.001));
    }
    assert_eq!(control.frame_accounting().dropped_frames, 0);
    assert!(reader.available() < 64);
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

    assert_eq!(reader.read(&mut [[0.0; 2]; 128]), 128);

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
    let target_gen = ctrl.requested_config_generation();
    assert!(ctrl.wait_for_config_published(target_gen, Duration::from_secs(2)));

    let mut out = vec![[0.0f32; 2]; 128];
    let mut n = 0;
    for _ in 0..4 {
        n = reader.read(&mut out);
        if ctrl.applied_config_generation() == target_gen {
            break;
        }
    }
    assert_eq!(ctrl.applied_config_generation(), target_gen);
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
    assert_eq!(reader.read(&mut out[..128]), 128);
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
    assert_eq!(reader.read(&mut out[..128]), 128);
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

#[test]
fn a2_coalesces_superseded_requests_while_worker_is_gated() {
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let ctrl = reader.control();
    let (entered, ready) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::channel();
    ctrl.0.worker_state.lock().unwrap().pause_before_build =
        Some(ResamplerWorkerGate { entered, resume });

    ctrl.set_nominal_ratio(2.0);
    let gated_gen = ready.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(gated_gen, 1);

    // Rapid reversals while worker is blocked on generation 1.
    for i in 0..20 {
        ctrl.set_nominal_ratio(if i % 2 == 0 { 1.5 } else { 2.5 });
    }
    ctrl.set_nominal_ratio(48_000.0 / 44_100.0);
    let final_gen = ctrl.requested_config_generation();
    assert!(final_gen > 20);

    release.send(()).unwrap();
    assert!(ctrl.wait_for_config_published(final_gen, Duration::from_secs(2)));
    assert_eq!(writer.write(&[[0.25; 2]; 2048]), 2048);
    let mut out = [[0.0; 2]; 128];
    for _ in 0..4 {
        reader.read(&mut out);
        if ctrl.applied_config_generation() == final_gen {
            break;
        }
    }
    let stats = ctrl.resampler_stats();
    assert_eq!(stats.applied_generation, final_gen);
    assert!(
        stats.coalesced_requests >= 20,
        "expected rapid burst to coalesce, got {:?}",
        stats
    );
    assert!(
        (ctrl.applied_nominal_ratio() - 48_000.0 / 44_100.0).abs() < 1e-6,
        "newest valid ratio must win"
    );
}

#[test]
fn a2_stall_retains_same_format_and_fades_on_format_change() {
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let ctrl = reader.control();
    assert_eq!(writer.write(&[[0.5; 2]; 2048]), 2048);
    let mut out = [[0.0; 2]; 256];
    assert_eq!(reader.read(&mut out), 256);
    assert!(out.iter().all(|f| (f[0] - 0.5).abs() < 0.01));

    // 1. Stall preparation during a mode-only change (format unchanged): retain valid pair.
    let (entered1, ready1) = std::sync::mpsc::sync_channel(1);
    let (release1, resume1) = std::sync::mpsc::channel();
    ctrl.0.worker_state.lock().unwrap().pause_before_build = Some(ResamplerWorkerGate {
        entered: entered1,
        resume: resume1,
    });
    ctrl.set_resampling_mode(ResamplingMode::FastHermite);
    let mode_gen = ready1.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(reader.read(&mut out), 256);
    assert!(out.iter().all(|f| (f[0] - 0.5).abs() < 0.01));
    assert_eq!(ctrl.applied_config_generation(), 0);
    release1.send(()).unwrap();
    assert!(ctrl.wait_for_config_published(mode_gen, Duration::from_secs(2)));
    assert_eq!(reader.read(&mut out), 256);
    assert_eq!(ctrl.applied_config_generation(), mode_gen);
    assert_eq!(reader.resampling_mode(), ResamplingMode::FastHermite);

    // 2. Stall preparation after format change (1x -> 2x): fade to silence, then re-prime.
    let (entered2, ready2) = std::sync::mpsc::sync_channel(1);
    let (release2, resume2) = std::sync::mpsc::channel();
    ctrl.0.worker_state.lock().unwrap().pause_before_build = Some(ResamplerWorkerGate {
        entered: entered2,
        resume: resume2,
    });
    ctrl.set_nominal_ratio(2.0);
    let rate_gen = ready2.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(reader.read(&mut out), 0);
    assert_eq!(ctrl.underrun_count(), 0);
    assert!(
        out[0][0] > out[127][0] && out[128..].iter().all(|f| f[0] == 0.0),
        "expected clickless fade to silence while awaiting matching bank"
    );
    release2.send(()).unwrap();
    assert!(ctrl.wait_for_config_published(rate_gen, Duration::from_secs(2)));
    assert_eq!(writer.write(&[[0.5; 2]; 2048]), 2048);
    assert_eq!(reader.read(&mut out), 256);
    assert_eq!(ctrl.applied_config_generation(), rate_gen);
    assert!(
        out[255][0] > 0.4,
        "expected clean re-prime with matching 2x bank, got {}",
        out[255][0]
    );
    assert_eq!(ctrl.underrun_count(), 0);
}

#[test]
fn a2_full_ready_and_retire_queues_stay_bounded_and_recover() {
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let ctrl = reader.control();
    assert_eq!(writer.write(&[[0.25; 2]; 4096]), 4096);
    let mut out = [[0.0; 2]; 128];
    assert_eq!(reader.read(&mut out), 128);

    // 1. Fill ready queue while reader is idle: worker keeps newest config without deadlocking.
    let mut last_gen = 0;
    for step in 0..(RESAMPLER_QUEUE_CAP + 4) {
        let ratio = if step % 2 == 0 { 2.0 } else { 1.5 };
        ctrl.set_nominal_ratio(ratio);
        last_gen = ctrl.requested_config_generation();
        // Let the worker finish building so ready_tx actually fills to capacity.
        if step < RESAMPLER_QUEUE_CAP {
            assert!(ctrl.wait_for_config_published(last_gen, Duration::from_secs(2)));
        } else {
            thread::sleep(Duration::from_millis(20));
        }
    }
    assert!(ctrl.resampler_stats().ready_queued <= RESAMPLER_QUEUE_CAP);
    // Drain ready_rx across simulated callbacks while giving the worker a chance to drain
    // retire_rx whenever the bounded retirement ring fills up (otherwise `read()` must refuse
    // to swap until a retirement slot is free).
    let adopt_deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.applied_config_generation() != last_gen && Instant::now() < adopt_deadline {
        reader.read(&mut out);
        if ctrl.applied_config_generation() == last_gen {
            break;
        }
        if ctrl.resampler_stats().ready_queued == 0
            || ctrl.resampler_stats().retire_queued >= RESAMPLER_QUEUE_CAP
        {
            thread::sleep(Duration::from_millis(1));
        }
    }
    assert!(ctrl.wait_for_config_published(last_gen, Duration::from_secs(2)));
    assert_eq!(ctrl.applied_config_generation(), last_gen);
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));

    // 2. Fill retire queue while worker is blocked before draining retire_rx.
    // Switch back to 1.0 first so banks_live starts at 0.
    ctrl.set_nominal_ratio(1.0);
    let base_gen = ctrl.requested_config_generation();
    assert!(ctrl.wait_for_config_published(base_gen, Duration::from_secs(2)));
    reader.read(&mut out);
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    assert_eq!(ctrl.resampler_stats().banks_live, 0);

    let (entered, ready) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::channel();
    ctrl.0.worker_state.lock().unwrap().pause_before_retire =
        Some(ResamplerWorkerGate { entered, resume });
    // Trigger worker wake so it pauses inside the retire gate.
    ctrl.set_resampling_mode(ResamplingMode::FastHermite);
    let _ = ready.recv_timeout(Duration::from_secs(2)).unwrap();
    // Wait for the mode gen? No, worker is paused before draining; use direct setup swaps
    // to fill retire_tx deterministically without needing the worker to run.
    for step in 0..RESAMPLER_QUEUE_CAP {
        let mode = if step % 2 == 0 {
            ResamplingMode::AudiophileSinc
        } else {
            ResamplingMode::FastHermite
        };
        reader.set_resampling_mode(mode);
    }
    assert_eq!(ctrl.resampler_stats().retire_queued, RESAMPLER_QUEUE_CAP);

    // Re-prime above the 512-frame target after the ratio changes so this read
    // exercises the full retirement queue even when the earlier reads drained it.
    let prev_applied = ctrl.applied_config_generation();
    assert_eq!(writer.write(&[[0.25; 2]; 1024]), 1024);
    let n = reader.read(&mut out);
    assert_eq!(n, 128);
    assert_eq!(ctrl.applied_config_generation(), prev_applied);
    assert_eq!(ctrl.resampler_stats().retire_queued, RESAMPLER_QUEUE_CAP);

    release.send(()).unwrap();
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    assert_eq!(ctrl.resampler_stats().retire_queued, 0);
    assert_eq!(ctrl.resampler_stats().banks_live, 0);
}

#[test]
fn a2_invalid_ratios_shutdown_and_last_bank_destruction() {
    let (mut writer, mut reader) = create_servo_ring_buffer(8_192, 512);
    let ctrl = reader.control();
    assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
    let mut out = [[0.0; 2]; 128];
    assert_eq!(reader.read(&mut out), 128);

    // Invalid ratios are rejected off-thread and leave playback running cleanly.
    for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0, 9.0] {
        ctrl.set_nominal_ratio(bad);
        let gen = ctrl.requested_config_generation();
        assert!(ctrl.wait_for_config_published(gen, Duration::from_secs(2)));
        assert!(
            ctrl.take_resampler_error().is_some(),
            "expected error for ratio {bad}"
        );
        assert_eq!(ctrl.nominal_ratio(), 1.0);
        assert_eq!(reader.read(&mut out), 128);
    }

    // Load a 2x bank and confirm dropping ServoReader returns the last bank to the worker.
    ctrl.set_nominal_ratio(2.0);
    let gen_2x = ctrl.requested_config_generation();
    assert!(ctrl.wait_for_config_published(gen_2x, Duration::from_secs(2)));
    assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
    assert_eq!(reader.read(&mut out), 128);
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    assert_eq!(ctrl.resampler_stats().banks_live, 1);
    assert!(ctrl.resampler_stats().bank_bytes_live > 500_000);

    drop(reader);
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    let after_drop = ctrl.resampler_stats();
    assert_eq!(after_drop.banks_live, 0);
    assert_eq!(after_drop.bank_bytes_live, 0);
    assert_eq!(after_drop.configs_built, after_drop.configs_destroyed);

    // Explicit shutdown stops the worker and surfaces an error on subsequent requests
    // without clobbering the active ratio or muting audio.
    ctrl.shutdown_resampler_worker();
    assert!(!ctrl.resampler_stats().worker_running);
    let before_shutdown_gen = ctrl.requested_config_generation();
    ctrl.set_nominal_ratio(1.5);
    assert!(ctrl.take_resampler_error().is_some());
    assert_eq!(ctrl.requested_config_generation(), before_shutdown_gen);
    assert_eq!(ctrl.nominal_ratio(), 2.0);
}

#[test]
fn a2_invalid_ratio_does_not_clobber_inflight_valid_request() {
    let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
    let ctrl = reader.control();
    let (entered, ready) = std::sync::mpsc::sync_channel(1);
    let (release, resume) = std::sync::mpsc::channel();
    ctrl.0.worker_state.lock().unwrap().pause_before_build =
        Some(ResamplerWorkerGate { entered, resume });

    // Queue valid 2.0x and hold worker at gate before building.
    ctrl.set_nominal_ratio(2.0);
    let valid_gen = ready.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(valid_gen, 1);

    // Invalid request while valid 2.0x is in flight must be rejected without superseding gen 1.
    ctrl.set_nominal_ratio(f64::NAN);
    assert!(ctrl.take_resampler_error().is_some());
    assert_eq!(ctrl.requested_config_generation(), valid_gen);
    assert_eq!(ctrl.nominal_ratio(), 2.0);

    release.send(()).unwrap();
    assert!(ctrl.wait_for_config_published(valid_gen, Duration::from_secs(2)));
    assert_eq!(writer.write(&[[0.4; 2]; 2048]), 2048);
    let mut out = [[0.0; 2]; 128];
    assert_eq!(reader.read(&mut out), 128);
    assert_eq!(ctrl.applied_config_generation(), valid_gen);
    assert_eq!(ctrl.applied_nominal_ratio(), 2.0);
    assert!(out[127][0] > 0.3);

    // Post-shutdown invalid/valid requests leave the active 2.0x pair unmuted.
    ctrl.shutdown_resampler_worker();
    ctrl.set_nominal_ratio(1.5);
    assert!(ctrl.take_resampler_error().is_some());
    assert_eq!(ctrl.nominal_ratio(), 2.0);
    assert_eq!(writer.write(&[[0.4; 2]; 2048]), 2048);
    assert_eq!(reader.read(&mut out), 128);
    assert!(out[127][0] > 0.3);
}

#[test]
fn a2_reader_drop_exits_worker_without_leaking_arc_or_thread() {
    let (mut writer, mut reader) = create_servo_ring_buffer(8_192, 512);
    let ctrl = reader.control();
    ctrl.set_nominal_ratio(2.0);
    let g = ctrl.requested_config_generation();
    assert!(ctrl.wait_for_config_published(g, Duration::from_secs(2)));
    assert_eq!(writer.write(&[[0.3; 2]; 1024]), 1024);
    let mut out = [[0.0; 2]; 128];
    assert_eq!(reader.read(&mut out), 128);
    assert_eq!(ctrl.resampler_stats().banks_live, 1);

    // Drop reader while writer + control remain alive: worker must drain the last bank
    // and exit cleanly without requiring explicit shutdown_resampler_worker().
    drop(reader);
    assert!(ctrl.wait_for_retirement_drain(Duration::from_secs(2)));
    let deadline = Instant::now() + Duration::from_secs(2);
    while ctrl.resampler_stats().worker_running && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(2));
    }
    let stats = ctrl.resampler_stats();
    assert!(!stats.worker_running, "worker must exit after reader drops");
    assert_eq!(stats.banks_live, 0);
    assert_eq!(stats.bank_bytes_live, 0);
    assert_eq!(stats.configs_built, stats.configs_destroyed);

    // Post-drop config request must be rejected without pushing into abandoned ready_tx.
    ctrl.set_nominal_ratio(1.5);
    assert!(ctrl.take_resampler_error().is_some());
    assert_eq!(ctrl.resampler_stats().ready_queued, 0);
    assert_eq!(ctrl.resampler_stats().banks_live, 0);
}
