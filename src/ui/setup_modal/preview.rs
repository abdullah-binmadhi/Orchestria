use super::*;

impl SetupModalState {
    /// Toggles the RMS level-matched A/B comparison (Flat Reference vs gentle Warm EQ)
    /// so loudness differences never bias first-time tuning impressions.
    pub fn toggle_level_matched_comparison(&mut self) -> SetupModalAction {
        self.level_matched_eq_on = !self.level_matched_eq_on;
        let (flat, eq_matched, delta_db) = build_level_matched_comparison_pair(48_000, 0.30);
        self.last_compare_rms_delta_db = delta_db;
        let samples = if self.level_matched_eq_on {
            &eq_matched
        } else {
            &flat
        };
        let play_note = if play_mono_preview_buffer(samples, 48_000).is_ok() {
            ""
        } else {
            " (audio preview unavailable)"
        };
        let msg = if self.level_matched_eq_on {
            format!(
                "Level-matched A/B: Warm EQ ON (+3 dB bass / +2 dB presence, RMS Δ {:.2} dB){}.",
                delta_db, play_note
            )
        } else {
            format!(
                "Level-matched A/B: Flat Reference (RMS Δ {:.2} dB){}.",
                delta_db, play_note
            )
        };
        self.download_status = msg.clone();
        SetupModalAction::StatusUpdate(msg)
    }
}

/// Computes a safe linear gain multiplier that matches `processed_rms` to `reference_rms`.
/// Clamped to `±12 dB` (`[0.25, 4.0]`) and returns `1.0` for silent or non-finite inputs.
pub fn compute_level_match_gain(reference_rms: f32, processed_rms: f32) -> f32 {
    if !reference_rms.is_finite()
        || !processed_rms.is_finite()
        || reference_rms <= 1e-6
        || processed_rms <= 1e-6
    {
        return 1.0;
    }
    (reference_rms / processed_rms).clamp(0.25, 4.0)
}

fn buffer_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Builds a gentle flat reference tone and an RMS level-matched warm EQ variant
/// (+3.0 dB low shelf @ 120 Hz, +2.0 dB peaking @ 3.5 kHz) for unbiased onboarding A/B comparison.
/// Returns `(flat_reference, eq_matched, residual_rms_delta_db)`.
pub fn build_level_matched_comparison_pair(
    sample_rate: u32,
    duration_secs: f32,
) -> (Vec<f32>, Vec<f32>, f32) {
    use crate::dsp::biquad::{BiquadFilter, BiquadFilterType, FastSosFilter};

    let sr = sample_rate.max(8_000) as f32;
    let total = (sr * duration_secs.max(0.05)) as usize;
    let mut flat = Vec::with_capacity(total);
    let mut stereo = Vec::with_capacity(total);

    let bass = BiquadFilter::new(BiquadFilterType::LowShelf, 120.0, 3.0, 0.707, sr);
    let pres = BiquadFilter::new(BiquadFilterType::Peaking, 3_500.0, 2.0, 1.2, sr);
    let mut sos = FastSosFilter::new();
    sos.update_filters(&[bass, pres]);

    let fade_len = (sr * 0.02).max(1.0);
    for i in 0..total {
        let t = i as f32 / sr;
        let env_in = (i as f32 / fade_len).min(1.0);
        let env_out = ((total.saturating_sub(i)) as f32 / fade_len).min(1.0);
        // Gentle chord-like harmonic mix (-18 dBFS nominal) exercising bass, mids & presence.
        let s = (0.45 * (std::f32::consts::TAU * 110.0 * t).sin()
            + 0.30 * (std::f32::consts::TAU * 440.0 * t).sin()
            + 0.25 * (std::f32::consts::TAU * 3_500.0 * t).sin())
            * 0.14
            * env_in
            * env_out;
        flat.push(s);
        stereo.push([s, s]);
    }

    sos.process(&mut stereo);
    let mut eq: Vec<f32> = stereo.into_iter().map(|f| f[0]).collect();

    let flat_rms = buffer_rms(&flat);
    let eq_rms = buffer_rms(&eq);
    let gain = compute_level_match_gain(flat_rms, eq_rms);
    for sample in &mut eq {
        *sample = (*sample * gain).clamp(-0.98, 0.98);
    }
    let matched_rms = buffer_rms(&eq);
    let delta_db = if flat_rms > 1e-6 && matched_rms > 1e-6 {
        20.0 * (matched_rms / flat_rms).log10()
    } else {
        0.0
    };
    (flat, eq, delta_db)
}

fn play_mono_preview_buffer(samples: &[f32], sample_rate: u32) -> Result<(), String> {
    if cfg!(test)
        || std::env::var_os("CI").is_some()
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        return Ok(());
    }
    let buf = samples.to_vec();
    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            return;
        };
        let Ok(supported) = device.default_output_config() else {
            return;
        };
        let format = supported.sample_format();
        let out_sr = supported.sample_rate().0 as f32;
        let channels = (supported.channels() as usize).max(1);
        let config: cpal::StreamConfig = supported.into();
        let src_sr = sample_rate.max(8_000) as f32;
        let ratio = src_sr / out_sr.max(1.0);
        let mut pos = 0.0f32;
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    for frame in data.chunks_mut(channels) {
                        let idx = pos as usize;
                        let s = buf.get(idx).copied().unwrap_or(0.0);
                        pos += ratio;
                        for out in frame.iter_mut() {
                            *out = s;
                        }
                    }
                },
                |_err| {},
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    for frame in data.chunks_mut(channels) {
                        let idx = pos as usize;
                        let s = (buf.get(idx).copied().unwrap_or(0.0) * i16::MAX as f32) as i16;
                        pos += ratio;
                        for out in frame.iter_mut() {
                            *out = s;
                        }
                    }
                },
                |_err| {},
                None,
            ),
            _ => return,
        };
        if let Ok(s) = stream {
            if s.play().is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(340));
            }
        }
    });
    Ok(())
}

/// Plays a brief, gentle two-note chime (440 Hz -> 660 Hz at -18 dBFS) on a physical output device
/// to verify audio hardware is unmuted and live. Handles F32, I16, and U16 sample formats cleanly
/// and skips actual playback in tests/CI.
pub(super) fn play_gentle_verification_chime() -> Result<(), String> {
    if cfg!(test)
        || std::env::var_os("CI").is_some()
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        return Ok(());
    }
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();

    #[cfg(target_os = "linux")]
    let device = {
        crate::driver::linux::ensure_valid_default_sink_before_open();
        host.default_output_device()
            .ok_or_else(|| "No default audio output device found.".to_string())?
    };

    #[cfg(not(target_os = "linux"))]
    let device = {
        let default_dev = host.default_output_device();
        let default_is_virtual = default_dev
            .as_ref()
            .and_then(|d| d.name().ok())
            .map(|n| crate::driver::is_virtual_audio_device_name(&n))
            .unwrap_or(false);
        if default_is_virtual {
            host.output_devices()
                .ok()
                .and_then(|mut iter| {
                    iter.find(|d| {
                        d.name()
                            .map(|n| !crate::driver::is_virtual_audio_device_name(&n))
                            .unwrap_or(false)
                    })
                })
                .or(default_dev)
                .ok_or_else(|| "No physical audio output device found.".to_string())?
        } else {
            default_dev.ok_or_else(|| "No default audio output device found.".to_string())?
        }
    };

    let supported = device
        .default_output_config()
        .map_err(|e| format!("Could not query default output config: {}", e))?;
    let sample_format = supported.sample_format();
    let sample_rate = supported.sample_rate().0 as f32;
    let channels = (supported.channels() as usize).max(1);
    let config: cpal::StreamConfig = supported.into();

    let total_frames = (sample_rate * 0.36) as usize;
    let half_frames = total_frames / 2;

    let synth_sample = move |frame_idx: usize| -> f32 {
        if frame_idx < total_frames {
            let freq = if frame_idx < half_frames {
                440.0
            } else {
                660.0
            };
            let local = if frame_idx < half_frames {
                frame_idx
            } else {
                frame_idx - half_frames
            };
            let env_in = (local as f32 / (sample_rate * 0.015)).min(1.0);
            let env_out =
                ((half_frames.saturating_sub(local)) as f32 / (sample_rate * 0.03)).min(1.0);
            let phase = 2.0 * std::f32::consts::PI * freq * (frame_idx as f32) / sample_rate;
            phase.sin() * 0.12 * env_in * env_out
        } else {
            0.0
        }
    };

    let mut frame_idx = 0usize;
    let stream = match sample_format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let s = synth_sample(frame_idx);
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            &config,
            move |data: &mut [i16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = (synth_sample(frame_idx) * i16::MAX as f32) as i16;
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &config,
            move |data: &mut [u16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = ((synth_sample(frame_idx) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        other => {
            return Err(format!(
                "Unsupported sample format {:?} on output device.",
                other
            ));
        }
    }
    .map_err(|e| format!("Failed to build verification output stream: {}", e))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start verification audio stream: {}", e))?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    drop(stream);
    Ok(())
}
