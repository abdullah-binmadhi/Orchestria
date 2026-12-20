//! Lock-free real-time output callback, cpal output opener, and legacy input stream builder.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{Device, Stream, StreamConfig};

use super::types::{now_epoch_ms, TestToneMode};
use super::AudioStreamer;
use crate::dsp::player::TrackPlayer;
use crate::dsp::servo::ServoReader;
use crate::dsp::{AudioPipeline, PipelineParams, TelemetrySnapshot};

/// One-time handoff factory that lets output stream setup retry from `BufferSize::Fixed`
/// to `BufferSize::Default` while keeping the steady-state audio callback completely
/// lock-free on the reader, DSP pipeline, and parameter ring.
pub(super) struct OutputCallbackFactory {
    pub reader_handoff: Arc<Mutex<Option<ServoReader>>>,
    pub pipe_handoff: Arc<Mutex<Option<AudioPipeline>>>,
    pub param_rx_handoff: Arc<Mutex<Option<rtrb::Consumer<PipelineParams>>>>,
    pub telemetry_out: Arc<Mutex<TelemetrySnapshot>>,
    pub test_active: Arc<AtomicBool>,
    pub test_mode_arc: Arc<Mutex<TestToneMode>>,
    pub is_paused_out: Arc<AtomicBool>,
    pub player_arc: Arc<TrackPlayer>,
    pub last_cb_arc: Arc<AtomicU64>,
    pub dsp_load_arc: Arc<AtomicU32>,
    pub hw_buf_arc: Arc<AtomicUsize>,
    pub sys_vol_arc: Arc<AtomicU32>,
    pub out_is_external_dac: bool,
    pub callback_sr: f64,
}

impl OutputCallbackFactory {
    pub(super) fn build_cb(&self) -> impl FnMut(&mut [f32]) + Send + 'static {
        let reader_handoff = Arc::clone(&self.reader_handoff);
        let pipe_handoff = Arc::clone(&self.pipe_handoff);
        let param_rx_handoff = Arc::clone(&self.param_rx_handoff);
        let telemetry_out = Arc::clone(&self.telemetry_out);
        let test_active = Arc::clone(&self.test_active);
        let test_mode_arc = Arc::clone(&self.test_mode_arc);
        let is_paused_out = Arc::clone(&self.is_paused_out);
        let player_arc = Arc::clone(&self.player_arc);
        let last_cb_arc = Arc::clone(&self.last_cb_arc);
        let dsp_load_arc = Arc::clone(&self.dsp_load_arc);
        let hw_buf_arc = Arc::clone(&self.hw_buf_arc);
        let sys_vol_arc = Arc::clone(&self.sys_vol_arc);
        let out_is_external_dac = self.out_is_external_dac;
        let callback_sr = self.callback_sr;

        let mut local_reader: Option<ServoReader> = None;
        let mut local_pipe: Option<AudioPipeline> = None;
        let mut local_param_rx: Option<rtrb::Consumer<PipelineParams>> = None;
        let mut scratch = vec![[0.0f32, 0.0f32]; 2048];
        let mut smoothed_gain = 1.0f32;
        let mut sample_idx: u64 = 0;
        let mut b0 = 0.0f32;
        let mut b1 = 0.0f32;
        let mut b2 = 0.0f32;
        let mut seed: u64 = 987654321;
        let mut rt_promoted = false;

        move |data: &mut [f32]| {
            if !rt_promoted {
                crate::dsp::rt_priority::promote_audio_thread_realtime(10.0);
                rt_promoted = true;
            }

            if local_reader.is_none() {
                if let Ok(mut slot) = reader_handoff.lock() {
                    local_reader = slot.take();
                }
            }
            if local_pipe.is_none() {
                if let Ok(mut slot) = pipe_handoff.lock() {
                    local_pipe = slot.take();
                }
            }
            if local_param_rx.is_none() {
                if let Ok(mut slot) = param_rx_handoff.lock() {
                    local_param_rx = slot.take();
                }
            }

            let total_frames = data.len() / 2;
            if total_frames > 0 {
                hw_buf_arc.store(total_frames, Ordering::Relaxed);
            }

            // Drain queued UI parameter snapshots even while paused so rapid edits
            // never fill the ring or stall on resume.
            if let (Some(rx), Some(pipe)) = (local_param_rx.as_mut(), local_pipe.as_mut()) {
                let mut latest = None;
                while let Ok(p) = rx.pop() {
                    latest = Some(p);
                }
                if let Some(p) = latest {
                    pipe.apply_params(&p);
                }
            }

            if is_paused_out.load(Ordering::SeqCst) {
                data.fill(0.0);
                return;
            }

            let cb_t0 = std::time::Instant::now();
            let v = f32::from_bits(sys_vol_arc.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let target_gain = if v <= 0.001 {
                0.0f32
            } else if out_is_external_dac {
                v * v * v
            } else {
                1.0f32
            };

            // Process in 2,048-frame chunks so callbacks >2,048 frames never leave silent tails
            // and internal DSP scratch buffers never reallocate.
            let mut offset = 0usize;
            while offset < total_frames {
                let chunk = (total_frames - offset).min(2048);
                let slice = &mut scratch[..chunk];

                let player_frames = if player_arc.is_playing() {
                    player_arc.read_frames(slice)
                } else {
                    0
                };

                if player_frames == 0 {
                    if let Some(r) = local_reader.as_mut() {
                        r.read(slice);
                    } else {
                        slice.fill([0.0, 0.0]);
                    }
                }

                if test_active.load(Ordering::SeqCst) {
                    let current_mode = test_mode_arc
                        .try_lock()
                        .map(|m| *m)
                        .unwrap_or(TestToneMode::AcousticHarmonics);
                    let sr = callback_sr as f32;

                    for frame in slice.iter_mut() {
                        let t = sample_idx as f32 / sr;
                        let (sig_l, sig_r) = match current_mode {
                            TestToneMode::AcousticHarmonics => {
                                let sub = 0.35 * (2.0 * std::f32::consts::PI * 55.0 * t).sin();
                                let mid = 0.25 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
                                let pres = 0.18 * (2.0 * std::f32::consts::PI * 880.0 * t).sin();
                                let air = 0.12 * (2.0 * std::f32::consts::PI * 3520.0 * t).sin();
                                let sheen = 0.06 * (2.0 * std::f32::consts::PI * 12000.0 * t).sin();
                                let mono = sub + mid + pres + air + sheen;
                                (mono * 0.7, (mono + 0.15 * air - 0.15 * pres) * 0.7)
                            }
                            TestToneMode::PinkNoise => {
                                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                                let white = ((seed >> 32) as f32 / (u32::MAX as f32)) * 2.0 - 1.0;
                                b0 = 0.99886 * b0 + white * 0.0555179;
                                b1 = 0.99332 * b1 + white * 0.0750759;
                                b2 = 0.96900 * b2 + white * 0.1538520;
                                let pink = (b0 + b1 + b2 + white * 0.5362) * 0.12;
                                (pink, pink)
                            }
                            TestToneMode::Sine1k => {
                                let s = 0.4 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
                                (s, s)
                            }
                            TestToneMode::FrequencySweep => {
                                let sweep_t = (t % 2.0) / 2.0;
                                let f = 20.0 * (1000.0_f32).powf(sweep_t);
                                let s = 0.35 * (2.0 * std::f32::consts::PI * f * t).sin();
                                (s, s)
                            }
                        };

                        frame[0] += sig_l;
                        frame[1] += sig_r;
                        sample_idx = sample_idx.wrapping_add(1);
                    }
                }

                if let Some(pipe) = local_pipe.as_mut() {
                    pipe.process(slice);
                }

                for frame in slice.iter_mut() {
                    smoothed_gain += (target_gain - smoothed_gain) * 0.1f32;
                    frame[0] *= smoothed_gain;
                    frame[1] *= smoothed_gain;
                }

                let out_base = offset * 2;
                for i in 0..chunk {
                    data[out_base + i * 2] = slice[i][0];
                    data[out_base + i * 2 + 1] = slice[i][1];
                }

                offset += chunk;
            }

            if let Some(pipe) = local_pipe.as_ref() {
                if let Ok(mut snap) = telemetry_out.try_lock() {
                    *snap = pipe.telemetry.snapshot(pipe.is_idle_silent());
                }
            }

            let budget_secs = (total_frames.max(1) as f64) / callback_sr;
            if budget_secs > 0.0 {
                let used_per_mille = ((cb_t0.elapsed().as_secs_f64() / budget_secs) * 1000.0)
                    .clamp(2.0, 1000.0) as u32;
                let prev = dsp_load_arc.load(Ordering::Relaxed);
                let smoothed = ((prev * 7) + used_per_mille) / 8;
                dsp_load_arc.store(smoothed.max(1), Ordering::Relaxed);
            }

            last_cb_arc.store(now_epoch_ms(), Ordering::SeqCst);
        }
    }
}

/// Opens a cpal output stream trying the preset's `Fixed` hardware quantum first and
/// transparently falling back to OS `Default` if the driver rejects fixed buffer sizes.
pub(super) fn open_cpal_output_stream<F, Cb>(
    out_dev: &Device,
    config: &mut StreamConfig,
    requested_hw_frames: Option<u32>,
    needs_rebuild_out: Arc<AtomicBool>,
    make_pcm_cb: F,
) -> Result<Stream, String>
where
    F: Fn() -> Cb,
    Cb: FnMut(&mut [f32]) + Send + 'static,
{
    let err_cb = {
        let needs_rebuild_out = Arc::clone(&needs_rebuild_out);
        move |_err| {
            needs_rebuild_out.store(true, Ordering::SeqCst);
        }
    };

    let mut cb1 = make_pcm_cb();
    let stream = match out_dev.build_output_stream(
        config,
        move |d: &mut [f32], _: &_| cb1(d),
        err_cb.clone(),
        None,
    ) {
        Ok(stream) => stream,
        Err(_) if requested_hw_frames.is_some() => {
            config.buffer_size = cpal::BufferSize::Default;
            let mut cb2 = make_pcm_cb();
            out_dev
                .build_output_stream(
                    config,
                    move |d: &mut [f32], _: &_| cb2(d),
                    err_cb,
                    None,
                )
                .map_err(|e| format!("Failed to build output stream: {}", e))?
        }
        Err(e) => return Err(format!("Failed to build output stream: {}", e)),
    };

    stream
        .play()
        .map_err(|e| format!("Failed to play output stream: {}", e))?;

    Ok(stream)
}

impl AudioStreamer {
    /// Internal builder for legacy CoreAudio / PipeWire / Windows WASAPI virtual-device input stream.
    pub(super) fn build_input_stream_internal(&mut self) -> Option<Stream> {
        let (in_dev, _) = self.find_devices();
        let in_d = in_dev?;
        let writer_for_in = self
            .writer_handle
            .as_ref()
            .cloned()
            .or_else(|| self.ipc_server.as_ref().map(|s| s.writer()))?;
        let servo_ctrl = self.servo_control.as_ref()?.clone();

        let in_dev_name = in_d.name().unwrap_or_default();
        let needs_rebuild_in = Arc::clone(&self.needs_rebuild);
        let err_fn = move |_err| {
            needs_rebuild_in.store(true, Ordering::SeqCst);
        };

        let out_rate = self.active_sample_rate() as u32;
        let in_config = in_d
            .default_input_config()
            .map(|c| StreamConfig {
                channels: 2,
                sample_rate: c.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            })
            .unwrap_or_else(|_| StreamConfig {
                channels: 2,
                sample_rate: cpal::SampleRate(out_rate),
                buffer_size: cpal::BufferSize::Default,
            });

        let in_rate = in_config.sample_rate.0;
        servo_ctrl.set_nominal_ratio(in_rate as f64 / out_rate as f64);

        let is_paused_in = Arc::clone(&self.is_paused);
        let sys_vol_in = Arc::clone(&self.system_volume_bits);
        let captured_counter_in = Arc::clone(&self.captured_frames_total);
        let in_is_orchestria = in_dev_name.to_lowercase().contains("orchestria");
        let mut rt_promoted_in = false;
        let mut scratch = vec![[0.0f32, 0.0f32]; 2048];

        match in_d.build_input_stream(
            &in_config,
            move |data: &[f32], _: &_| {
                if !rt_promoted_in {
                    crate::dsp::rt_priority::promote_audio_thread_realtime(10.0);
                    rt_promoted_in = true;
                }

                if is_paused_in.load(Ordering::SeqCst) {
                    return;
                }

                let in_vol = f32::from_bits(sys_vol_in.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                let norm_factor = if in_is_orchestria && in_vol < 0.999 {
                    if in_vol > 0.001 {
                        1.0f32 / in_vol
                    } else {
                        0.0f32
                    }
                } else {
                    1.0f32
                };

                let total_frames = data.len() / 2;
                let mut offset = 0usize;
                while offset < total_frames {
                    let chunk = (total_frames - offset).min(2048);
                    let in_base = offset * 2;
                    for i in 0..chunk {
                        scratch[i] = [
                            data[in_base + i * 2] * norm_factor,
                            data[in_base + i * 2 + 1] * norm_factor,
                        ];
                    }

                    captured_counter_in.fetch_add(chunk as u64, Ordering::Relaxed);
                    if let Ok(mut w) = writer_for_in.try_lock() {
                        w.write(&scratch[..chunk]);
                    }
                    offset += chunk;
                }
            },
            err_fn,
            None,
        ) {
            Ok(stream) => {
                let _ = stream.play();
                Some(stream)
            }
            Err(_e) => None,
        }
    }
}
