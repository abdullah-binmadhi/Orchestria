//! Lock-free, zero-allocation real-time output callback, cpal output opener, and legacy input stream builder.
//!
//! ## Real-Time Callback Invariants
//! - Zero heap allocations and zero heap frees during rendering.
//! - Zero blocking locks (and zero `try_lock` calls) on the rendering path.
//! - Zero disk/network I/O on the rendering path.
//! - Timing begins at callback entry BEFORE parameter bank application so the complete callback
//!   duration is recorded into uncapped max, percentile histogram, and deadline-miss counters.
//! - Source arbitration follows explicit priority: `LocalTrackPlayer` > `SystemCaptureRing` > `Silence`,
//!   with optional calibrated `TestSignalGenerator` overlay.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{Device, Stream, StreamConfig};

use super::types::{monotonic_ms_from, now_epoch_ms, CallbackLiveness, TestToneMode};
use super::AudioStreamer;
use crate::dsp::analysis_worker::AnalysisProducer;
use crate::dsp::callback_metrics::{CallbackMetrics, SnapshotWriter};
use crate::dsp::player::TrackPlayer;
use crate::dsp::servo::{ServoControl, ServoReader};
use crate::dsp::{AudioPipeline, ParamSlotConsumer, TelemetrySnapshot};

/// Owned audio-thread resources moved into the callback closure BEFORE stream startup so
/// callback #0..N never lock any handoff mutex. If `open_cpal_output_stream` fails on a
/// `BufferSize::Fixed` attempt and drops the closure, `Drop` returns the resources to the
/// factory so the `BufferSize::Default` retry can reclaim them cleanly.
struct CallbackResources {
    reader: Option<ServoReader>,
    pipe: Option<AudioPipeline>,
    param_rx: Option<ParamSlotConsumer>,
    analysis_tx: Option<AnalysisProducer>,
    telemetry_tx: Option<SnapshotWriter<TelemetrySnapshot>>,
    reader_handoff: Arc<Mutex<Option<ServoReader>>>,
    pipe_handoff: Arc<Mutex<Option<AudioPipeline>>>,
    param_rx_handoff: Arc<Mutex<Option<ParamSlotConsumer>>>,
    analysis_tx_handoff: Arc<Mutex<Option<AnalysisProducer>>>,
    telemetry_tx_handoff: Arc<Mutex<Option<SnapshotWriter<TelemetrySnapshot>>>>,
    active: bool,
}

impl Drop for CallbackResources {
    fn drop(&mut self) {
        if !self.active {
            if let Some(r) = self.reader.take() {
                if let Ok(mut g) = self.reader_handoff.lock() {
                    *g = Some(r);
                }
            }
            if let Some(p) = self.pipe.take() {
                if let Ok(mut g) = self.pipe_handoff.lock() {
                    *g = Some(p);
                }
            }
            if let Some(rx) = self.param_rx.take() {
                if let Ok(mut g) = self.param_rx_handoff.lock() {
                    *g = Some(rx);
                }
            }
            if let Some(atx) = self.analysis_tx.take() {
                if let Ok(mut g) = self.analysis_tx_handoff.lock() {
                    *g = Some(atx);
                }
            }
            if let Some(ttx) = self.telemetry_tx.take() {
                if let Ok(mut g) = self.telemetry_tx_handoff.lock() {
                    *g = Some(ttx);
                }
            }
        }
    }
}

/// One-time handoff factory that lets output stream setup retry from `BufferSize::Fixed`
/// to `BufferSize::Default` while keeping EVERY steady-state callback (including callback #0)
/// completely lock-free, allocation-free, and free-free.
pub struct OutputCallbackFactory {
    pub reader_handoff: Arc<Mutex<Option<ServoReader>>>,
    pub pipe_handoff: Arc<Mutex<Option<AudioPipeline>>>,
    pub param_rx_handoff: Arc<Mutex<Option<ParamSlotConsumer>>>,
    pub analysis_tx_handoff: Arc<Mutex<Option<AnalysisProducer>>>,
    pub servo_control: Option<ServoControl>,
    pub telemetry_tx_handoff: Arc<Mutex<Option<SnapshotWriter<TelemetrySnapshot>>>>,
    pub callback_metrics: Arc<CallbackMetrics>,
    pub test_active: Arc<AtomicBool>,
    pub test_mode_atomic: Arc<AtomicU8>,
    pub is_paused_out: Arc<AtomicBool>,
    pub player_arc: Arc<TrackPlayer>,
    pub last_cb_arc: Arc<AtomicU64>,
    pub dsp_load_arc: Arc<AtomicU32>,
    pub hw_buf_arc: Arc<AtomicUsize>,
    pub rendered_frames_arc: Arc<AtomicU64>,
    pub sys_vol_arc: Arc<AtomicU32>,
    pub out_is_external_dac: bool,
    pub callback_sr: f64,
    pub promote_rt_thread: bool,
}

impl OutputCallbackFactory {
    /// Builds the production real-time output callback closure with a default generation-1 liveness tracker.
    pub fn build_cb(&self) -> impl FnMut(&mut [f32]) + Send + 'static {
        self.build_cb_with_liveness(Arc::new(CallbackLiveness::new(1)))
    }

    /// Builds the production real-time output callback closure bound to a generation-scoped
    /// [`CallbackLiveness`] tracker. Moves owned DSP/ring resources out of handoff slots BEFORE
    /// returning the closure so zero mutex locks occur inside the callback.
    pub fn build_cb_with_liveness(
        &self,
        liveness: Arc<CallbackLiveness>,
    ) -> impl FnMut(&mut [f32]) + Send + 'static {
        let reader = self.reader_handoff.lock().ok().and_then(|mut g| g.take());
        let pipe = self.pipe_handoff.lock().ok().and_then(|mut g| g.take());
        let param_rx = self.param_rx_handoff.lock().ok().and_then(|mut g| g.take());
        let analysis_tx = self
            .analysis_tx_handoff
            .lock()
            .ok()
            .and_then(|mut g| g.take());
        let telemetry_tx = self
            .telemetry_tx_handoff
            .lock()
            .ok()
            .and_then(|mut g| g.take());

        let mut res = CallbackResources {
            reader,
            pipe,
            param_rx,
            analysis_tx,
            telemetry_tx,
            reader_handoff: Arc::clone(&self.reader_handoff),
            pipe_handoff: Arc::clone(&self.pipe_handoff),
            param_rx_handoff: Arc::clone(&self.param_rx_handoff),
            analysis_tx_handoff: Arc::clone(&self.analysis_tx_handoff),
            telemetry_tx_handoff: Arc::clone(&self.telemetry_tx_handoff),
            active: false,
        };

        let servo_control = self.servo_control.clone();
        let callback_metrics = Arc::clone(&self.callback_metrics);
        let test_active = Arc::clone(&self.test_active);
        let test_mode_atomic = Arc::clone(&self.test_mode_atomic);
        let is_paused_out = Arc::clone(&self.is_paused_out);
        let player_arc = Arc::clone(&self.player_arc);
        let last_cb_arc = Arc::clone(&self.last_cb_arc);
        let dsp_load_arc = Arc::clone(&self.dsp_load_arc);
        let hw_buf_arc = Arc::clone(&self.hw_buf_arc);
        let rendered_frames_arc = Arc::clone(&self.rendered_frames_arc);
        let sys_vol_arc = Arc::clone(&self.sys_vol_arc);
        let out_is_external_dac = self.out_is_external_dac;
        let callback_sr = self.callback_sr;
        let callback_sr_u32 = callback_sr.round().max(8000.0) as u32;

        let mut scratch = vec![[0.0f32, 0.0f32]; 2048];
        let mut smoothed_gain = 1.0f32;
        let mut test_gen = crate::dsp::test_signals::TestSignalGenerator::new(callback_sr);
        let mut rt_promoted = !self.promote_rt_thread;
        let mut monotonic_seq: u64 = 0;

        move |data: &mut [f32]| {
            // Measure the COMPLETE callback starting BEFORE parameter bank application.
            let cb_t0 = std::time::Instant::now();
            let mono_now = monotonic_ms_from(cb_t0);
            res.active = true;
            // Tick generation-scoped liveness BEFORE pause early-return so both paused streams
            // and silent tracks prove real hardware clocking for this exact stream generation.
            liveness.record_callback(mono_now);
            last_cb_arc.store(mono_now, Ordering::Release);

            if !rt_promoted {
                crate::dsp::rt_priority::promote_audio_thread_realtime(10.0);
                rt_promoted = true;
            }

            let total_frames = data.len() / 2;
            if total_frames > 0 {
                hw_buf_arc.store(total_frames, Ordering::Relaxed);
            }

            // 1. Drain off-thread prepared parameter slots (zero alloc, zero free, zero trig;
            //    superseded slots are pushed back to control thread for reclamation).
            if let (Some(rx), Some(pipe)) = (res.param_rx.as_mut(), res.pipe.as_mut()) {
                if let Some(bank) = rx.drain_latest() {
                    pipe.apply_prepared_bank(bank);
                }
            }

            let budget_ns = if total_frames > 0 && callback_sr > 0.0 {
                ((total_frames as f64 / callback_sr) * 1_000_000_000.0) as u64
            } else {
                0
            };

            if is_paused_out.load(Ordering::Acquire) {
                data.fill(0.0);
                let elapsed_ns = cb_t0.elapsed().as_nanos().min(u64::MAX as u128) as u64;
                callback_metrics.record(elapsed_ns, budget_ns);
                return;
            }

            let v = f32::from_bits(sys_vol_arc.load(Ordering::Relaxed)).clamp(0.0, 1.0);
            let target_gain = if v <= 0.001 {
                0.0f32
            } else if out_is_external_dac {
                v * v * v
            } else {
                1.0f32
            };

            let test_on = test_active.load(Ordering::Acquire);
            let test_mode = TestToneMode::from_u8(test_mode_atomic.load(Ordering::Relaxed));
            let now_ms = now_epoch_ms();

            // 2. Process in 2,048-frame bounded chunks following explicit source priority:
            //    Priority 1: LocalTrackPlayer (streaming ring or lock-free whole-buffer slot)
            //    Priority 2: SystemCaptureRing (`ServoReader`) when player is inactive
            //    Priority 3: Digital silence when neither source is active
            //    Overlay: Calibrated `TestSignalGenerator` when armed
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
                    if let Some(r) = res.reader.as_mut() {
                        r.read(slice);
                    } else {
                        slice.fill([0.0, 0.0]);
                    }
                } else if player_frames < chunk {
                    // Zero-fill unwritten EOF tail before test-tone mixing & DSP so stale
                    // scratch frames are never replayed while DSP filter tails decay cleanly.
                    slice[player_frames..].fill([0.0, 0.0]);
                }

                if test_on {
                    for frame in slice.iter_mut() {
                        let [sig_l, sig_r] = test_gen.next_frame(test_mode);
                        frame[0] += sig_l;
                        frame[1] += sig_r;
                    }
                }

                if let Some(pipe) = res.pipe.as_mut() {
                    pipe.process(slice);
                }

                // Feed off-thread visualization analysis worker without blocking or dropping audio
                if let Some(atx) = res.analysis_tx.as_mut() {
                    atx.push_stereo(slice, callback_sr_u32, test_on, test_mode, now_ms);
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

            if total_frames * 2 < data.len() {
                data[total_frames * 2] = 0.0;
            }

            // 3. Account rendered frames & publish timestamped lock-free telemetry snapshot.
            if total_frames > 0 {
                let rendered = total_frames as u64;
                rendered_frames_arc.fetch_add(rendered, Ordering::Relaxed);
                if let Some(ref ctrl) = servo_control {
                    ctrl.record_rendered_frames(rendered);
                }
            }

            monotonic_seq = monotonic_seq.wrapping_add(1);
            if let (Some(pipe), Some(tx)) = (res.pipe.as_ref(), res.telemetry_tx.as_mut()) {
                let snap =
                    pipe.telemetry
                        .snapshot_stamped(pipe.is_idle_silent(), now_ms, monotonic_seq);
                tx.publish(snap);
            }

            // 4. Record complete uncapped callback duration, percentiles, and misses.
            let elapsed_ns = cb_t0.elapsed().as_nanos().min(u64::MAX as u128) as u64;
            callback_metrics.record(elapsed_ns, budget_ns);
            dsp_load_arc.store(callback_metrics.load_per_mille().max(1), Ordering::Relaxed);
        }
    }
}

/// Opens a cpal output stream trying the preset's `Fixed` hardware quantum first and
/// transparently falling back to OS `Default` if the driver rejects fixed buffer sizes.
/// Returns `(Stream, fell_back_to_default)`.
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
                .build_output_stream(config, move |d: &mut [f32], _: &_| cb2(d), err_cb, None)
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
        let servo_ctrl_in = servo_ctrl.clone();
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
                    } else {
                        servo_ctrl_in.record_external_drop(chunk as u64, chunk as u64);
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
