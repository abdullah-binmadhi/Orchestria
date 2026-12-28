//! Health monitoring, backoff recovery, adaptive cushion, sync modes, and telemetry.

use std::sync::atomic::Ordering;

use super::platform;
use super::types::{now_epoch_ms, AudioHealthState, CaptureBackendKind, SyncMode};
use super::AudioStreamer;

impl AudioStreamer {
    /// Hot-activates System-Wide EQ immediately (e.g. right after first-run driver installation).
    pub fn hot_activate_system_capture(&mut self) -> Result<String, String> {
        self.input_capture_enabled.store(true, Ordering::SeqCst);
        self.restart()?;
        if !self.is_input_capture_enabled() {
            return Err(
                "System-Wide EQ capture could not activate after driver install.".to_string(),
            );
        }
        let out_name = self.active_output_name();
        Ok(format!(
            "Sound Engine ACTIVE ({}) -> DSP -> [{}]",
            self.active_capture_backend.label(),
            out_name
        ))
    }

    pub fn heal_routing(&mut self) {
        self.force_resync();
        platform::heal_routing_platform(self);
    }

    fn push_health_notice(&mut self, msg: String) {
        const MAX_NOTICE_BYTES: usize = 512;
        match self.pending_health_notice {
            Some(ref mut existing) => {
                if existing.split(" | ").any(|part| part == msg) {
                    return;
                }
                if existing.len() + 3 + msg.len() <= MAX_NOTICE_BYTES {
                    existing.push_str(" | ");
                    existing.push_str(&msg);
                } else {
                    *existing = msg;
                }
            }
            None => self.pending_health_notice = Some(msg),
        }
    }

    /// Polls audio stream health, retries transient OS audio resets, reclaims retired slots,
    /// and watches for USB/Bluetooth hot-plugs.
    pub fn poll_health(&mut self) -> bool {
        let now_ms = now_epoch_ms();
        self.reclaim_retired_resources();

        if let Some(err) = self
            .servo_control
            .as_ref()
            .and_then(|ctrl| ctrl.take_resampler_error())
        {
            self.push_health_notice(format!("Resampler configuration error: {}", err));
        }

        if self.param_sync_dirty.swap(false, Ordering::AcqRel) {
            self.publish_pipeline_params();
        }

        // 1. Self-heal retry if a transient OS device-reset stopped the engine while it should be running.
        // Uses fast boot retries (300ms -> 700ms -> 1500ms) then exponential backoff (2s -> 15s).
        if !self.is_running.load(Ordering::SeqCst) {
            if self.want_running.load(Ordering::SeqCst) {
                let effective_backoff = match self.fast_boot_retries {
                    0 => 300,
                    1 => 700,
                    2 => 1500,
                    _ => self.retry_backoff_ms,
                };
                if now_ms.saturating_sub(self.last_retry_ms) >= effective_backoff {
                    self.last_retry_ms = now_ms;
                    self.health_state = AudioHealthState::Reconnecting;
                    if platform::should_probe_hotplug() {
                        let _ = self.rescan_output_devices(false);
                    }
                    if self.start().is_ok() {
                        self.retry_backoff_ms = 2000;
                        self.fast_boot_retries = 0;
                        return true;
                    } else {
                        self.fast_boot_retries = self.fast_boot_retries.saturating_add(1);
                        if self.fast_boot_retries >= 3 {
                            self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
                        }
                    }
                }
            }
            return false;
        }

        // 2. Poll for newly plugged or unplugged DACs / headphones every 2.5s without restarting the app.
        // Skipped on Linux because cpal ALSA enumeration opens every PCM device and hammers PipeWire/WirePlumber.
        if platform::should_probe_hotplug()
            && now_ms.saturating_sub(self.last_hotplug_probe_ms) >= 2500
        {
            self.last_hotplug_probe_ms = now_ms;
            let (_, changed) = self.rescan_output_devices(false);
            if changed {
                self.health_state = AudioHealthState::Reconnecting;
                return true;
            }
        }

        // 3. Re-attach system-wide capture if OS audio topology reset left CaptureBackendKind::None
        //    or if the macOS SHM reader thread stopped pulsing its heartbeat.
        let shm_unhealthy = self.active_capture_backend == CaptureBackendKind::MacOsShmV2
            && self
                .shm_capture
                .as_ref()
                .map(|h| !h.is_healthy(now_ms))
                .unwrap_or(true);
        if self.is_input_capture_enabled()
            && (self.active_capture_backend == CaptureBackendKind::None || shm_unhealthy)
            && now_ms.saturating_sub(self.last_retry_ms) >= self.retry_backoff_ms
        {
            self.last_retry_ms = now_ms;
            self.health_state = AudioHealthState::Reconnecting;
            if let Some(ctrl) = &self.servo_control {
                ctrl.request_reset();
            }
            if self.activate_system_capture_streams().is_ok() {
                self.retry_backoff_ms = 2000;
                return true;
            } else {
                self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
            }
        }

        let last_cb = self.last_callback_epoch_ms.load(Ordering::SeqCst);
        let is_paused = self.is_paused.load(Ordering::SeqCst);
        let boot_retry_backoff = match self.fast_boot_retries {
            0 => 300,
            1 => 700,
            2 => 1500,
            _ => self.retry_backoff_ms,
        };
        let is_never_started_stall = self.want_running.load(Ordering::SeqCst)
            && !is_paused
            && last_cb == 0
            && self.started_at_epoch_ms > 0
            && now_ms.saturating_sub(self.started_at_epoch_ms) >= 1500
            && now_ms.saturating_sub(self.last_retry_ms) >= boot_retry_backoff;
        let is_stalled = (!is_paused
            && last_cb > 0
            && now_ms.saturating_sub(last_cb) > 2500
            && now_ms.saturating_sub(self.last_retry_ms) >= self.retry_backoff_ms)
            || is_never_started_stall;

        if self.needs_rebuild.load(Ordering::SeqCst) || is_stalled {
            self.needs_rebuild.store(false, Ordering::SeqCst);
            self.health_state = AudioHealthState::Reconnecting;
            if is_stalled {
                self.last_callback_epoch_ms.store(0, Ordering::SeqCst);
                self.last_retry_ms = now_ms;
                if is_never_started_stall {
                    self.fast_boot_retries = self.fast_boot_retries.saturating_add(1);
                    if self.fast_boot_retries >= 3 {
                        self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
                    }
                }
            }
            if platform::should_probe_hotplug() {
                let _ = self.rescan_output_devices(false);
            }
            self.heal_routing();
            if self.output_stream.is_some()
                || self.input_stream.is_some()
                || self.shm_capture.is_some()
                || platform::has_active_platform_capture(self)
                || self.want_running.load(Ordering::SeqCst)
            {
                let _ = self.restart();
            }
            return true;
        }

        // 4. Update friendly status badge & quietly step cushion up after repeated underruns.
        if last_cb > 0 && !is_paused {
            self.fast_boot_retries = 0;
            self.retry_backoff_ms = 2000;
            if let Some(ctrl) = &self.servo_control {
                if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                    self.health_state = if ctrl.is_auto_cushion_bumped() {
                        AudioHealthState::SmoothExtraCushion
                    } else {
                        AudioHealthState::Smooth
                    };
                }
                let (prev_ms, prev_count) = self.last_underrun_sample;
                let current_count = ctrl.underrun_count();
                let acct = ctrl.frame_accounting();
                let (prev_ov_ms, prev_ov_count) = self.last_overflow_sample;
                let avail_frames = ctrl.pll_telemetry().0;
                let streamed_now = self.total_streamed_frames();
                let playback_active =
                    avail_frames > 0 || streamed_now > self.last_streamed_frames_sample;
                let in_grace = ctrl.is_in_grace_window(now_ms);
                let mut window_delta: Option<u64> = None;
                if in_grace {
                    // Advance baseline silently during startup, preset-switch, or Re-Sync grace
                    // windows so transient re-priming never triggers false hiccup banners.
                    self.last_underrun_sample = (now_ms, current_count);
                    self.last_overflow_sample = (now_ms, acct.overflow_events);
                    self.recent_overflows_4s = 0;
                    self.last_streamed_frames_sample = streamed_now;
                } else if prev_ms == 0 {
                    self.last_underrun_sample = (now_ms, current_count);
                    self.last_overflow_sample = (now_ms, acct.overflow_events);
                    self.recent_overflows_4s = 0;
                    self.last_streamed_frames_sample = streamed_now;
                } else {
                    if prev_ov_ms == 0 || now_ms.saturating_sub(prev_ov_ms) >= 4_000 {
                        let ov_delta = if playback_active {
                            acct.overflow_events.saturating_sub(prev_ov_count)
                        } else {
                            0
                        };
                        self.last_overflow_sample = (now_ms, acct.overflow_events);
                        self.recent_overflows_4s = ov_delta;
                    } else if acct.overflow_events > prev_ov_count && playback_active {
                        self.recent_overflows_4s =
                            acct.overflow_events.saturating_sub(prev_ov_count);
                    }
                    if now_ms.saturating_sub(prev_ms) >= 2000 {
                        let delta = if playback_active {
                            current_count.saturating_sub(prev_count)
                        } else {
                            0
                        };
                        self.last_underrun_sample = (now_ms, current_count);
                        self.last_streamed_frames_sample = streamed_now;
                        window_delta = Some(delta);
                        if delta >= 3 {
                            if let Some(_next_frames) = ctrl.maybe_step_up_cushion(now_ms, delta) {
                                self.health_state = AudioHealthState::SmoothExtraCushion;
                                self.push_health_notice(
                                "Added a tiny extra cushion to keep audio crackle-free on this device. (Press R or D to change.)"
                                    .to_string(),
                            );
                            }
                        }
                    }
                }
                if let Some(delta) = window_delta {
                    self.record_underrun_window(now_ms, delta);
                }
            } else if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                self.health_state = AudioHealthState::Smooth;
            }
        }

        platform::poll_platform_health(self, now_ms);

        false
    }

    pub fn recent_underruns_10s(&self) -> u64 {
        self.recent_underruns_10s
    }

    pub fn recent_overflow_events(&self) -> u64 {
        // Before `poll_health()` establishes a sliding-window baseline, surface any live
        // overflow count directly so immediate drops (and direct render tests) are visible.
        if self.last_overflow_sample.0 == 0 {
            return self
                .servo_control
                .as_ref()
                .map(|c| {
                    let acct = c.frame_accounting();
                    if acct.overflow_events > 0 {
                        acct.overflow_events
                    } else if acct.dropped_frames > 0 {
                        1
                    } else {
                        0
                    }
                })
                .unwrap_or(0);
        }
        self.recent_overflows_4s
    }

    pub fn record_underrun_window(&mut self, now_ms: u64, delta: u64) {
        let len = self.recent_underrun_buckets.len();
        let prev_idx = (self.recent_underrun_cursor + len - 1) % len;
        let prev_was_clean = self.recent_underrun_buckets[prev_idx].0 > 0
            && self.recent_underrun_buckets[prev_idx].1 == 0;

        let idx = self.recent_underrun_cursor % len;
        self.recent_underrun_buckets[idx] = (now_ms, delta);
        self.recent_underrun_cursor = (idx + 1) % len;

        // If the last two consecutive 2-second windows (4s total) had zero underruns,
        // clear stale transient spikes promptly so the Health badge recovers cleanly.
        if delta == 0 && prev_was_clean {
            self.recent_underrun_buckets = [(0, 0); 5];
            self.recent_underrun_buckets[idx] = (now_ms, 0);
            self.recent_underruns_10s = 0;
            return;
        }

        self.recent_underruns_10s = self
            .recent_underrun_buckets
            .iter()
            .filter(|(ts, _)| *ts > 0 && now_ms.saturating_sub(*ts) <= 10_000)
            .map(|(_, count)| *count)
            .sum();
    }

    pub fn reset_underrun_window(&mut self) {
        self.last_underrun_sample = (0, 0);
        self.recent_underrun_buckets = [(0, 0); 5];
        self.recent_underrun_cursor = 0;
        self.recent_underruns_10s = 0;
        self.last_overflow_sample = (0, 0);
        self.recent_overflows_4s = 0;
        self.last_streamed_frames_sample = self.total_streamed_frames();
        if let Some(ctrl) = &self.servo_control {
            ctrl.reset_underrun_counter();
        }
    }

    pub fn set_sync_mode(&mut self, mode: SyncMode) {
        let prev_mode = self.sync_mode;
        self.sync_mode = mode;
        crate::dsp::volume_storage::save_sync_mode_setting(mode);
        let resampler = if self.is_game_mode_enabled() {
            crate::dsp::servo::ResamplingMode::FastHermite
        } else {
            mode.recommended_resampler()
        };

        let effective_target = mode.target_frames().max(platform::min_safe_target_frames());
        let max_auto = if self.is_game_mode_enabled() {
            512.max(effective_target)
        } else {
            2048
        };
        let now_ms = now_epoch_ms();
        if let Some(ctrl) = &self.servo_control {
            ctrl.set_user_target_frames(effective_target, max_auto, now_ms);
            ctrl.start_grace_window(now_ms, 3_500);
            ctrl.set_resampling_mode(resampler);
        }
        self.reset_underrun_window();
        if self.is_running.load(Ordering::SeqCst)
            && !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_))
        {
            self.health_state = AudioHealthState::Smooth;
        }

        // Only rebuild OS audio streams on platforms where the hardware callback quantum
        // actually changes (macOS CoreAudio / Windows WASAPI). On Linux PipeWire/PulseAudio,
        // pacat/parec stay running continuously so preset changes are 100% glitch-free in place.
        if prev_mode != mode
            && self.is_running.load(Ordering::SeqCst)
            && platform::requires_restart_on_sync_mode_change(prev_mode, mode)
        {
            let _ = self.restart();
        }
    }

    pub fn cycle_sync_mode(&mut self, forward: bool) -> (SyncMode, String) {
        let target = if forward {
            self.sync_mode.next()
        } else {
            self.sync_mode.prev()
        };
        self.set_sync_mode(target);
        let msg = self.sync_mode_status_line();
        (target, msg)
    }

    pub fn sync_mode_status_line(&self) -> String {
        let latency = self.latency_breakdown();
        let kernel = match self.effective_resampling_mode() {
            crate::dsp::servo::ResamplingMode::FastHermite => "Fast Hermite",
            crate::dsp::servo::ResamplingMode::AudiophileSinc => "16-Pt Sinc",
        };
        format!(
            "Sync Preset: {} ({:.1}ms total = HW {:.1}ms + Ring {:.1}ms, requested {:.1}ms • {})",
            self.sync_mode.label(),
            latency.total_buffer_target_ms,
            latency.hw_buffer_target_ms,
            latency.ring_buffer_target_ms,
            latency.ring_buffer_requested_ms,
            kernel
        )
    }

    pub fn effective_resampling_mode(&self) -> crate::dsp::servo::ResamplingMode {
        if let Some(ctrl) = &self.servo_control {
            return ctrl.resampling_mode();
        }
        if self.is_game_mode_enabled() {
            crate::dsp::servo::ResamplingMode::FastHermite
        } else {
            self.sync_mode.recommended_resampler()
        }
    }

    /// The ring counts input frames, while the hardware callback counts output frames.
    fn buffer_targets_ms(&self) -> (f32, f32, f32) {
        let sr = self.active_sample_rate().max(8000.0);
        let hw_frames = self.active_hw_buffer_frames.load(Ordering::Relaxed).max(64);
        let hw_ms = hw_frames as f32 * 1000.0 / sr;
        let Some(ctrl) = &self.servo_control else {
            let ring_ms = self.sync_mode.target_frames() as f32 * 1000.0 / sr;
            return (hw_ms, ring_ms, ring_ms);
        };
        let input_rate = sr * ctrl.applied_nominal_ratio() as f32;
        let requested_ms = ctrl.target_frames() as f32 * 1000.0 / input_rate;
        let effective_ms = ctrl.effective_target_frames() as f32 * 1000.0 / input_rate;
        (hw_ms, requested_ms, effective_ms)
    }

    /// Returns `(hw_ms, ring_ms, total_ms, hw_frames, underruns)` for live Routing UI telemetry.
    pub fn effective_latency_breakdown(&self) -> (f32, f32, f32, usize, u64) {
        let (hw_ms, _, ring_ms) = self.buffer_targets_ms();
        let hw_frames = self.active_hw_buffer_frames.load(Ordering::Relaxed).max(64);
        let underruns = self
            .servo_control
            .as_ref()
            .map_or(0, |c| c.underrun_count());
        (hw_ms, ring_ms, hw_ms + ring_ms, hw_frames, underruns)
    }

    pub fn set_game_mode(&mut self, enabled: bool) -> (bool, String) {
        if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.enhancer.game_mode = enabled;
            if enabled {
                pipe.enhancer.radar_eq = true;
                pipe.enhancer.spike_shield = true;
                pipe.enhancer.tube_warmth = 0.0;
                pipe.enhancer.tape_emulation = false;
                pipe.enhancer.spatial_width = 1.20;
            } else {
                pipe.enhancer.radar_eq = false;
                pipe.enhancer.spike_shield = false;
            }
            pipe.enhancer.rebuild_filters();
        }
        self.publish_pipeline_params();
        if let Some(ctrl) = &self.servo_control {
            let now_ms = now_epoch_ms();
            let min_floor = platform::min_safe_target_frames();
            if enabled {
                let target = 256usize.max(min_floor);
                ctrl.set_user_target_frames(target, 512usize.max(target), now_ms);
                ctrl.start_grace_window(now_ms, 3_500);
                ctrl.set_resampling_mode(crate::dsp::servo::ResamplingMode::FastHermite);
            } else {
                let target = self.sync_mode.target_frames().max(min_floor);
                ctrl.set_user_target_frames(target, 2048, now_ms);
                ctrl.start_grace_window(now_ms, 3_500);
                ctrl.set_resampling_mode(self.sync_mode.recommended_resampler());
            }
        }
        self.reset_underrun_window();
        let msg = if enabled {
            "Low-Latency Esports Gaming Mode: [ON] (256f cushion, Fast Hermite resampler active)"
                .to_string()
        } else {
            format!(
                "Low-Latency Esports Gaming Mode: [OFF] (Restored {} preset)",
                self.sync_mode.label()
            )
        };
        (enabled, msg)
    }

    pub fn toggle_game_mode(&mut self) -> (bool, String) {
        let current = self.is_game_mode_enabled();
        self.set_game_mode(!current)
    }

    pub fn is_game_mode_enabled(&self) -> bool {
        if let Ok(pipe) = self.pipeline.lock() {
            pipe.enhancer.game_mode
        } else {
            false
        }
    }

    pub fn telemetry(
        &self,
    ) -> (
        crate::dsp::transport::IpcServerTelemetry,
        Option<(usize, usize, f32)>,
    ) {
        let ipc = self
            .ipc_server
            .as_ref()
            .map(|s| s.telemetry())
            .unwrap_or_default();
        let pll = self.servo_control.as_ref().map(|c| c.pll_telemetry());
        (ipc, pll)
    }

    pub fn force_resync(&mut self) {
        self.reset_underrun_window();
        if let Some(ctrl) = &self.servo_control {
            ctrl.start_grace_window(now_epoch_ms(), 3_500);
            ctrl.request_reset();
        }
        if self.is_running.load(Ordering::SeqCst)
            && !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_))
        {
            self.health_state = AudioHealthState::Smooth;
        }
    }

    pub fn callback_metrics_snapshot(&self) -> crate::dsp::CallbackMetricsSnapshot {
        self.callback_metrics.snapshot()
    }

    /// Explicitly distinguishes measured callback compute time, configured buffer targets,
    /// and measured physical DAC/OS latency (`None` until hardware loopback calibrated).
    pub fn latency_breakdown(&self) -> crate::dsp::LatencyBreakdown {
        let (hw_ms, requested_ms, ring_ms) = self.buffer_targets_ms();
        let cb = self.callback_metrics.snapshot();
        crate::dsp::LatencyBreakdown {
            compute_last_ms: cb.last_us / 1000.0,
            compute_p99_ms: cb.p99_us / 1000.0,
            compute_max_ms: cb.max_us / 1000.0,
            hw_buffer_target_ms: hw_ms,
            ring_buffer_requested_ms: requested_ms,
            ring_buffer_target_ms: ring_ms,
            total_buffer_target_ms: hw_ms + ring_ms,
            measured_physical_latency_ms: None,
        }
    }

    pub fn dsp_load_percent(&self) -> f32 {
        if !self.is_running.load(Ordering::SeqCst) || self.is_paused.load(Ordering::SeqCst) {
            return 0.0;
        }
        let raw = self.dsp_load_per_mille.load(Ordering::Relaxed) as f32 / 10.0;
        raw.max(0.1)
    }

    pub fn total_streamed_frames(&self) -> u64 {
        let ipc_frames = self
            .ipc_server
            .as_ref()
            .map(|s| s.telemetry().total_frames)
            .unwrap_or(0);
        ipc_frames.saturating_add(self.captured_frames_total.load(Ordering::Relaxed))
    }
}
