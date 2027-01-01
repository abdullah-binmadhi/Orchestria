//! Health monitoring, bounded recovery execution, adaptive buffering observation,
//! non-destructive Game Mode overlay, and immutable `EngineSnapshot` assembly.

use std::sync::atomic::Ordering;

use crate::dsp::buffering_storage::{save_buffering_policy, BufferingLoadSource};
use crate::dsp::servo::ResamplingMode;

use super::buffering::{
    AdaptationAction, BufferingMode, BufferingPolicy, ResolvedTarget, WindowSample,
    TRANSITION_GRACE_MS,
};
use super::platform;
use super::recovery::{CaptureStatus, EnginePhase, ErrorStage, RecoveryAction, StageError};
use super::snapshot::EngineSnapshot;
use super::types::{monotonic_ms, now_epoch_ms, AudioHealthState, CaptureBackendKind, SyncMode};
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
        let out_name = self.cached_active_output_name();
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

    /// Explicit user `Recover Audio`: starts a fresh bounded recovery incident without
    /// altering user mute state or saved buffering preferences.
    pub fn recover_audio(&mut self) -> Result<String, String> {
        let now_mono = monotonic_ms();
        self.want_running.store(true, Ordering::SeqCst);
        let avail = self.probe_worker.snapshot().outputs;
        let action = self.recovery.request_recover(
            now_mono,
            self.selected_output_name.clone(),
            self.user_pinned_output,
            &avail,
        );
        self.execute_recovery_action(now_mono, action)
    }

    /// Explicit user `Retry Capture`: re-attempts system-wide capture on a running output
    /// without restarting the physical output stream.
    pub fn retry_capture(&mut self) -> Result<String, String> {
        let (ok, msg) = self.set_input_capture(true);
        if ok {
            Ok(msg)
        } else {
            Err(msg)
        }
    }

    /// Applies a validated [`BufferingPolicy`] live in-place with ZERO hardware stream restarts.
    /// Validates and updates the live servo BEFORE persisting to `audio-buffering.json`.
    pub fn apply_buffering_policy(
        &mut self,
        policy: BufferingPolicy,
        persist: bool,
    ) -> Result<(ResolvedTarget, String), String> {
        let now_mono = monotonic_ms();
        let prev_resampling = self.buffering.effective_resampling();
        let (new_target, should_trim, resolved) = self.buffering.apply_policy(policy, now_mono)?;

        if let Some(ctrl) = &self.servo_control {
            if should_trim {
                ctrl.set_target_frames(new_target);
            } else {
                ctrl.set_target_frames_smooth(new_target);
            }
            ctrl.set_auto_cushion_bumped(false);
            ctrl.start_grace_window(now_mono, TRANSITION_GRACE_MS);
            if resolved.effective_resampling != prev_resampling {
                ctrl.set_resampling_mode(resolved.effective_resampling);
            }
        }

        self.sync_mode = policy.approx_sync_mode();
        self.reset_underrun_window();
        if self.is_running.load(Ordering::SeqCst)
            && !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_))
        {
            self.health_state = AudioHealthState::Smooth;
        }
        self.recovery.events.record(
            now_mono,
            self.route_generation,
            "policy_applied_live",
            format!(
                "mode={} target={}f eff={}f resampler={:?}",
                policy.mode.label(),
                resolved.requested_frames,
                resolved.effective_frames,
                resolved.effective_resampling
            ),
        );

        if persist {
            save_buffering_policy(&policy)?;
            self.buffering_load_source = BufferingLoadSource::ConfigFile;
            self.buffering_storage_warning = None;
        }

        let sr = self.buffering.constraints().input_sample_rate.max(8_000) as f32;
        let ms = new_target as f32 * 1000.0 / sr;
        let summary = match policy.mode {
            BufferingMode::Automatic => format!(
                "Buffering: Automatic · {} ({:.1} ms · {}f live, zero restart)",
                policy.preference.label(),
                ms,
                new_target
            ),
            BufferingMode::Manual => format!(
                "Buffering: Manual · {}f ({:.1} ms live, zero restart)",
                new_target, ms
            ),
        };
        Ok((resolved, summary))
    }

    /// Restores buffering defaults (`Automatic / Balanced / AudiophileSinc`), clears volatile
    /// per-device session hints, and applies live with zero hardware restarts.
    pub fn restore_buffering_defaults(
        &mut self,
        persist: bool,
    ) -> Result<(ResolvedTarget, String), String> {
        let now_mono = monotonic_ms();
        let prev_resampling = self.buffering.effective_resampling();
        let (new_target, resolved) = self.buffering.restore_defaults(now_mono)?;
        if let Some(ctrl) = &self.servo_control {
            ctrl.set_target_frames_smooth(new_target);
            ctrl.set_auto_cushion_bumped(false);
            ctrl.start_grace_window(now_mono, TRANSITION_GRACE_MS);
            if resolved.effective_resampling != prev_resampling {
                ctrl.set_resampling_mode(resolved.effective_resampling);
            }
        }
        self.sync_mode = BufferingPolicy::default().approx_sync_mode();
        self.reset_underrun_window();
        if persist {
            save_buffering_policy(&BufferingPolicy::default())?;
            self.buffering_load_source = BufferingLoadSource::ConfigFile;
            self.buffering_storage_warning = None;
        }
        Ok((
            resolved,
            "Audio buffering restored to Automatic · Balanced (High Precision Sinc).".to_string(),
        ))
    }

    /// One-click switch for migrated Manual users to adopt Automatic · Balanced.
    pub fn use_automatic_buffering(&mut self) -> Result<String, String> {
        let (_, msg) = self.apply_buffering_policy(BufferingPolicy::default(), true)?;
        Ok(msg)
    }

    /// Returns the cached active output name without issuing blocking CPAL enumeration.
    pub fn cached_active_output_name(&self) -> String {
        if let Some(ref sel) = self.selected_output_name {
            let low = sel.trim().to_ascii_lowercase();
            if !low.is_empty() && low != "pipewire" && low != "default" && low != "pulse" {
                return sel.clone();
            }
        }
        if let Some(resolved) = platform::resolved_output_name(self) {
            return resolved;
        }
        if !self.active_output_label.trim().is_empty() {
            return self.active_output_label.clone();
        }
        self.known_output_devices
            .first()
            .cloned()
            .unwrap_or_else(|| "Default Output".to_string())
    }

    /// Assembles a complete immutable [`EngineSnapshot`] for the UI with zero blocking OS calls.
    pub fn engine_snapshot(&self) -> EngineSnapshot {
        let now_mono = monotonic_ms();
        let inv = self.probe_worker.snapshot();
        let available_outputs = if !inv.outputs.is_empty() {
            inv.outputs
        } else {
            self.known_output_devices.clone()
        };
        let active_output_name = self.cached_active_output_name();
        let os_default_output_name = inv
            .os_default_output
            .unwrap_or_else(|| active_output_name.clone());

        let constraints = self.buffering.constraints();
        let resolved = self.buffering.resolved();
        let effective_frames = self.buffering.current_target_frames();
        let input_sr = if self.negotiated_format.input_sample_rate > 0 {
            self.negotiated_format.input_sample_rate
        } else {
            constraints.input_sample_rate
        };
        let output_sr = if self.negotiated_format.output_sample_rate > 0 {
            self.negotiated_format.output_sample_rate
        } else {
            self.active_sample_rate().round().max(8000.0) as u32
        };
        let effective_ms = effective_frames as f32 * 1000.0 / input_sr.max(8_000) as f32;
        let observed_hw_frames = self.active_hw_buffer_frames.load(Ordering::Relaxed);
        let observed_hw_ms = if observed_hw_frames > 0 && self.is_running.load(Ordering::SeqCst) {
            Some(observed_hw_frames as f32 * 1000.0 / output_sr.max(8_000) as f32)
        } else {
            None
        };

        let (callback_seq, last_callback_age_ms) = if let Some(ref live) = self.active_liveness {
            let seq = live.seq();
            let last_ms = live.last_mono_ms();
            let age = if seq > 0 && last_ms > 0 {
                Some(now_mono.saturating_sub(last_ms))
            } else {
                None
            };
            (seq, age)
        } else {
            (0, None)
        };

        let cb_snap = self.callback_metrics.snapshot();
        let acct = self
            .servo_control
            .as_ref()
            .map(|c| c.frame_accounting())
            .unwrap_or_default();

        EngineSnapshot {
            phase: self.recovery.phase().clone(),
            health_state: self.health_state.clone(),
            generation: self.route_generation,
            is_running: self.is_running.load(Ordering::SeqCst),
            is_paused: self.is_paused.load(Ordering::SeqCst),
            want_running: self.want_running.load(Ordering::SeqCst),
            system_capture_enabled: self.is_input_capture_enabled(),
            capture_backend: self.active_capture_backend,
            capture_status: self.recovery.capture_status().clone(),
            active_output_name,
            os_default_output_name,
            available_outputs,
            user_pinned_output: self.user_pinned_output,
            input_sample_rate: input_sr,
            output_sample_rate: output_sr,
            channels: self.negotiated_format.channels.max(2),
            observed_hw_frames,
            observed_hw_ms,
            policy: self.buffering.policy(),
            load_source: self.buffering_load_source.clone(),
            storage_warning: self.buffering_storage_warning.clone(),
            requested_frames: resolved.requested_frames,
            effective_frames,
            effective_ms,
            min_frames: resolved.min_frames,
            max_frames: resolved.max_frames,
            adapted_delta_frames: self.buffering.adapted_delta_frames(),
            at_ceiling_jitter: self.buffering.is_at_ceiling_jitter(),
            clamped_reason: resolved.clamped_reason.clone(),
            effective_resampling: self.buffering.effective_resampling(),
            game_mode_active: self.is_game_mode_enabled(),
            game_mode_cap_frames: constraints.game_mode_cap_frames(),
            direct_player_bypass: self.player.is_playing(),
            last_callback_age_ms,
            callback_seq,
            callback_misses: cb_snap.missed_deadlines,
            callback_p99_us: cb_snap.p99_us as f64,
            dsp_load_percent: self.dsp_load_percent(),
            underruns_total: acct.underrun_events,
            underruns_10s: self.recent_underruns_10s,
            overflows_total: acct.overflow_events,
            overflows_4s: self.recent_overflow_events(),
            dropped_frames: acct.dropped_frames,
            ipc_ok: self.ipc_listener_status.is_ok(),
            recovery_attempts_used: self.recovery.attempts_used(),
            recovery_max_attempts: self.recovery.max_attempts(),
            recovery_remaining_ms: self.recovery.remaining_deadline_ms(now_mono),
            is_quarantined: self.recovery.is_quarantined(),
            actionable_error: self.recovery.actionable_error().cloned(),
            recent_events: self.recovery.events.recent(),
        }
    }

    fn execute_recovery_action(
        &mut self,
        now_mono: u64,
        action: RecoveryAction,
    ) -> Result<String, String> {
        match action {
            RecoveryAction::None => Ok("Recovery idle.".to_string()),
            RecoveryAction::OpenCandidate {
                generation,
                request_id,
                candidate,
                ..
            } => {
                if let Some(ref dev) = candidate.device_name {
                    self.selected_output_name = Some(dev.clone());
                }
                self.stop_internal();
                self.want_running.store(true, Ordering::SeqCst);
                self.health_state = AudioHealthState::Reconnecting;
                match self.open_candidate_and_commit(now_mono, generation, request_id) {
                    Ok(()) => Ok(format!(
                        "Audio recovered on [{}].",
                        self.cached_active_output_name()
                    )),
                    Err(stage_err) => {
                        let avail = self.probe_worker.snapshot().outputs;
                        let next = self.recovery.on_open_failed(
                            monotonic_ms(),
                            generation,
                            request_id,
                            stage_err.clone(),
                            &avail,
                        );
                        if let RecoveryAction::EnterUnavailable { ref error }
                        | RecoveryAction::QuarantineHungOpen { ref error, .. } = next
                        {
                            self.health_state = AudioHealthState::Unavailable(error.summary());
                        }
                        Err(stage_err.summary())
                    }
                }
            }
            RecoveryAction::FallbackAppOnly { reason } => {
                self.health_state = AudioHealthState::AppOnlyFallback(reason.clone());
                Ok(format!("Switched to App Only playback ({}).", reason))
            }
            RecoveryAction::EnterUnavailable { error }
            | RecoveryAction::QuarantineHungOpen { error, .. } => {
                self.health_state = AudioHealthState::Unavailable(error.summary());
                Err(error.summary())
            }
        }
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

    /// Polls audio stream health using monotonic clocks, bounded recovery incidents,
    /// background non-blocking hotplug probes, and zero-drop adaptive buffering.
    pub fn poll_health(&mut self) -> bool {
        let now_mono = monotonic_ms();
        let elapsed_mono = now_mono.saturating_sub(self.last_health_tick_mono_ms);
        self.last_health_tick_mono_ms = now_mono;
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

        // Consume any freshly completed off-thread device probe results (zero UI blocking).
        let inv = self.probe_worker.snapshot();
        let avail_outputs = if !inv.outputs.is_empty() {
            inv.outputs
        } else {
            self.known_output_devices.clone()
        };
        if inv.revision != self.last_probe_revision {
            self.last_probe_revision = inv.revision;
            for dev in &avail_outputs {
                if !self.known_output_devices.contains(dev) {
                    self.recovery
                        .on_hotplug_device_returned(now_mono, dev.clone());
                }
            }
            let selected_missing = self
                .selected_output_name
                .as_ref()
                .map(|sel| !avail_outputs.is_empty() && !avail_outputs.iter().any(|o| o == sel))
                .unwrap_or(false);
            let newly_added = avail_outputs
                .iter()
                .find(|dev| !self.known_output_devices.iter().any(|prev| prev == *dev))
                .cloned();
            self.known_output_devices = avail_outputs.clone();

            if self.is_running.load(Ordering::SeqCst)
                && (selected_missing || (!self.user_pinned_output && newly_added.is_some()))
            {
                if selected_missing && self.user_pinned_output {
                    // Pinned device disappeared: let recovery report Unavailable rather than
                    // silently switching headphones/DAC to speakers.
                    let err = StageError::new(
                        ErrorStage::Enumerate,
                        "Pinned output device disconnected.",
                        false,
                    );
                    let act = self.recovery.on_stream_error_signal(
                        now_mono,
                        self.route_generation,
                        err,
                        &avail_outputs,
                    );
                    let _ = self.execute_recovery_action(now_mono, act);
                    return true;
                } else if let Some(best) = avail_outputs.first().cloned() {
                    if best != self.cached_active_output_name() || selected_missing {
                        self.selected_output_name = Some(best.clone());
                        self.active_output_label = best.clone();
                        let detected =
                            crate::dsp::hardware_detect::HardwareChipProfile::detect(Some(&best));
                        self.update_chip_profile(detected);
                        self.health_state = AudioHealthState::Reconnecting;
                        let _ = self.restart();
                        return true;
                    }
                }
            }
        }

        // Schedule off-thread device probe every 2.5s (non-blocking), including when
        // Unavailable on Linux so reconnected outputs can trigger debounced recovery.
        let allow_probe = platform::should_probe_hotplug()
            || matches!(self.recovery.phase(), EnginePhase::Unavailable);
        if allow_probe && now_mono.saturating_sub(self.last_hotplug_probe_ms) >= 2_500 {
            self.last_hotplug_probe_ms = now_mono;
            self.probe_worker.request_probe();
        }

        let is_running = self.is_running.load(Ordering::SeqCst);
        let want_running = self.want_running.load(Ordering::SeqCst);
        let is_paused = self.is_paused.load(Ordering::SeqCst);

        // 1. If the recovery state machine is active (Opening / Running / Paused / Recovering / Unavailable),
        //    tick it with generation-scoped CallbackLiveness.
        let liveness_snap = self.active_liveness.as_ref().map(|l| l.snapshot());
        if self.needs_rebuild.swap(false, Ordering::SeqCst) {
            if is_running || want_running {
                let err = StageError::new(
                    ErrorStage::CallbackStall,
                    "Audio driver signaled stream reset.",
                    true,
                );
                self.health_state = AudioHealthState::Reconnecting;
                let act = if self.recovery.generation() > 0 && self.recovery.want_running() {
                    self.recovery.on_stream_error_signal(
                        now_mono,
                        self.route_generation,
                        err,
                        &avail_outputs,
                    )
                } else {
                    // Legacy test path where is_running was flipped without start().
                    self.heal_routing();
                    let _ = self.restart();
                    return true;
                };
                let _ = self.execute_recovery_action(now_mono, act);
                return true;
            }
        }

        if self.recovery.want_running() {
            let act = self
                .recovery
                .tick(now_mono, liveness_snap, is_paused, &avail_outputs);
            match act {
                RecoveryAction::None => {}
                other => {
                    let _ = self.execute_recovery_action(now_mono, other);
                    return true;
                }
            }
            if matches!(self.recovery.phase(), EnginePhase::Unavailable) {
                if let Some(err) = self.recovery.actionable_error() {
                    self.health_state = AudioHealthState::Unavailable(err.summary());
                }
                return false;
            }
            if matches!(self.recovery.phase(), EnginePhase::Recovering { .. }) {
                self.health_state = AudioHealthState::Reconnecting;
                return false;
            }
        }

        // Legacy unit-test compatibility path: if a test toggled `is_running` / `last_callback_epoch_ms`
        // directly without going through `start()` (so `active_liveness` is None), keep stall detection working.
        if !is_running {
            return false;
        }
        if self.active_liveness.is_none() {
            let last_cb = self.last_callback_epoch_ms.load(Ordering::SeqCst);
            let now_wall = now_epoch_ms();
            let is_never_started = want_running
                && !is_paused
                && last_cb == 0
                && self.started_at_epoch_ms > 0
                && now_wall.saturating_sub(self.started_at_epoch_ms) >= 1_500
                && now_wall.saturating_sub(self.last_retry_ms) >= 300;
            let is_wall_stall = !is_paused
                && last_cb > 0
                && now_wall.saturating_sub(last_cb) > 2_500
                && now_wall.saturating_sub(self.last_retry_ms) >= self.retry_backoff_ms;
            if is_never_started || is_wall_stall {
                self.last_callback_epoch_ms.store(0, Ordering::SeqCst);
                self.last_retry_ms = now_wall;
                self.health_state = AudioHealthState::Reconnecting;
                self.heal_routing();
                let _ = self.restart();
                return true;
            }
        }

        // 2. Re-attach system-wide capture if SHM heartbeat stopped (bounded by retry_backoff_ms).
        let now_wall = now_epoch_ms();
        let shm_unhealthy = self.active_capture_backend == CaptureBackendKind::MacOsShmV2
            && self
                .shm_capture
                .as_ref()
                .map(|h| !h.is_healthy(now_wall))
                .unwrap_or(true);
        if self.is_input_capture_enabled()
            && (self.active_capture_backend == CaptureBackendKind::None || shm_unhealthy)
            && now_mono.saturating_sub(self.last_capture_retry_mono_ms) >= self.retry_backoff_ms
        {
            self.last_capture_retry_mono_ms = now_mono;
            self.health_state = AudioHealthState::Reconnecting;
            if let Some(ctrl) = &self.servo_control {
                ctrl.request_reset();
            }
            match self.activate_system_capture_streams() {
                Ok(kind) => {
                    self.retry_backoff_ms = 2_000;
                    self.recovery
                        .set_capture_status(CaptureStatus::Active(kind), now_mono);
                    return true;
                }
                Err(reason) => {
                    self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
                    let _ = self.recovery.on_capture_failed(now_mono, reason.clone());
                    self.health_state = AudioHealthState::AppOnlyFallback(reason);
                }
            }
        }

        // 3. Adaptive buffering controller & sliding window health diagnostics.
        let has_live_cb = self
            .active_liveness
            .as_ref()
            .map(|l| l.has_started())
            .unwrap_or_else(|| self.last_callback_epoch_ms.load(Ordering::SeqCst) > 0);

        if has_live_cb && !is_paused {
            if let Some(ctrl) = self.servo_control.clone() {
                let acct = ctrl.frame_accounting();
                let cb_snap = self.callback_metrics.snapshot();
                let (avail_frames, eff_target, _) = ctrl.pll_telemetry();
                let streamed_now = self.total_streamed_frames();
                let direct_player_active = self.player.is_playing();
                let playback_active = !direct_player_active
                    && (avail_frames > 0 || streamed_now > self.last_streamed_frames_sample);

                let underrun_delta = acct.underrun_events.saturating_sub(self.last_obs_underruns);
                let overflow_delta = acct.overflow_events.saturating_sub(self.last_obs_overflows);
                let miss_delta = cb_snap
                    .missed_deadlines
                    .saturating_sub(self.last_obs_deadline_misses);
                self.last_obs_underruns = acct.underrun_events;
                self.last_obs_overflows = acct.overflow_events;
                self.last_obs_deadline_misses = cb_snap.missed_deadlines;

                let adequate_fill = avail_frames >= eff_target / 2;
                let action = self.buffering.observe(WindowSample {
                    now_ms: now_mono,
                    elapsed_ms: elapsed_mono,
                    active_buffered_playback: playback_active,
                    underrun_delta,
                    overflow_delta,
                    deadline_miss_delta: miss_delta,
                    adequate_fill,
                });

                match action {
                    AdaptationAction::StepUp {
                        from_frames,
                        to_frames,
                        underruns,
                    } => {
                        ctrl.set_target_frames_smooth(to_frames);
                        ctrl.set_auto_cushion_bumped(self.buffering.is_adapted_above_base());
                        self.recovery.events.record(
                            now_mono,
                            self.route_generation,
                            "auto_step_up",
                            format!("{}f -> {}f ({} underruns / 2s)", from_frames, to_frames, underruns),
                        );
                        self.health_state = AudioHealthState::SmoothExtraCushion;
                        self.push_health_notice(format!(
                            "Automatic buffering stepped up to {}f to keep playback smooth.",
                            to_frames
                        ));
                    }
                    AdaptationAction::TrialStepDownPll {
                        from_frames,
                        to_frames,
                    } => {
                        // Zero-drop PLL convergence (never sets pending_trim).
                        ctrl.set_target_frames_smooth(to_frames);
                        ctrl.set_auto_cushion_bumped(self.buffering.is_adapted_above_base());
                        self.recovery.events.record(
                            now_mono,
                            self.route_generation,
                            "auto_pll_step_down",
                            format!("{}f -> {}f (120s clean)", from_frames, to_frames),
                        );
                    }
                    AdaptationAction::RevertTrialUp {
                        from_frames,
                        to_frames,
                    } => {
                        ctrl.set_target_frames_smooth(to_frames);
                        ctrl.set_auto_cushion_bumped(self.buffering.is_adapted_above_base());
                        self.recovery.events.record(
                            now_mono,
                            self.route_generation,
                            "auto_trial_revert",
                            format!("{}f -> {}f (5m backoff)", from_frames, to_frames),
                        );
                    }
                    AdaptationAction::AtCeilingJitter { frames, underruns } => {
                        self.recovery.events.record(
                            now_mono,
                            self.route_generation,
                            "jitter_at_ceiling",
                            format!("{}f ({} underruns / 2s)", frames, underruns),
                        );
                        if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                            self.health_state = AudioHealthState::JitterAtCeiling;
                        }
                    }
                    AdaptationAction::DiagnosticNotice(msg) => {
                        self.recovery.events.record(
                            now_mono,
                            self.route_generation,
                            "diag_notice",
                            msg,
                        );
                    }
                    AdaptationAction::None => {}
                }

                // Update friendly health state when not in AppOnlyFallback.
                if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                    self.health_state = if self.buffering.is_at_ceiling_jitter() {
                        AudioHealthState::JitterAtCeiling
                    } else if self.buffering.is_adapted_above_base() || ctrl.is_auto_cushion_bumped()
                    {
                        AudioHealthState::SmoothExtraCushion
                    } else {
                        AudioHealthState::Smooth
                    };
                }

                // Keep sliding 10s underrun & 4s overflow UI counters updated.
                let (prev_ms, prev_count) = self.last_underrun_sample;
                let current_count = ctrl.underrun_count();
                let (prev_ov_ms, prev_ov_count) = self.last_overflow_sample;
                let in_grace = ctrl.is_in_grace_window(now_mono)
                    || self.buffering.is_in_grace(now_mono);
                let mut window_delta: Option<u64> = None;
                if in_grace || prev_ms == 0 {
                    self.last_underrun_sample = (now_mono, current_count);
                    self.last_overflow_sample = (now_mono, acct.overflow_events);
                    self.recent_overflows_4s = 0;
                    self.last_streamed_frames_sample = streamed_now;
                } else {
                    if prev_ov_ms == 0 || now_mono.saturating_sub(prev_ov_ms) >= 4_000 {
                        let ov_delta = if playback_active {
                            acct.overflow_events.saturating_sub(prev_ov_count)
                        } else {
                            0
                        };
                        self.last_overflow_sample = (now_mono, acct.overflow_events);
                        self.recent_overflows_4s = ov_delta;
                    } else if acct.overflow_events > prev_ov_count && playback_active {
                        self.recent_overflows_4s =
                            acct.overflow_events.saturating_sub(prev_ov_count);
                    }
                    if now_mono.saturating_sub(prev_ms) >= 2_000 {
                        let delta = if playback_active {
                            current_count.saturating_sub(prev_count)
                        } else {
                            0
                        };
                        self.last_underrun_sample = (now_mono, current_count);
                        self.last_streamed_frames_sample = streamed_now;
                        window_delta = Some(delta);
                    }
                }
                if let Some(delta) = window_delta {
                    self.record_underrun_window(now_mono, delta);
                }
            } else if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                self.health_state = AudioHealthState::Smooth;
            }
        }

        platform::poll_platform_health(self, now_mono);
        false
    }

    pub fn recent_underruns_10s(&self) -> u64 {
        self.recent_underruns_10s
    }

    pub fn recent_overflow_events(&self) -> u64 {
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

    /// Legacy compatibility setter: updates buffering policy live in-place with ZERO hardware restarts.
    pub fn set_sync_mode(&mut self, mode: SyncMode) {
        let policy = match mode {
            SyncMode::Balanced => BufferingPolicy::default(),
            other => BufferingPolicy::from_legacy_sync_mode(Some(other)),
        };
        let _ = self.apply_buffering_policy(policy, false);
        self.sync_mode = mode;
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
            ResamplingMode::FastHermite => "Fast Hermite",
            ResamplingMode::AudiophileSinc => "16-Pt Sinc",
        };
        format!(
            "Buffering: {} ({:.1}ms total = HW {:.1}ms + Ring {:.1}ms, requested {:.1}ms • {})",
            self.buffering.policy().mode.label(),
            latency.total_buffer_target_ms,
            latency.hw_buffer_target_ms,
            latency.ring_buffer_target_ms,
            latency.ring_buffer_requested_ms,
            kernel
        )
    }

    pub fn effective_resampling_mode(&self) -> ResamplingMode {
        if let Some(ctrl) = &self.servo_control {
            return ctrl.resampling_mode();
        }
        self.buffering.effective_resampling()
    }

    /// The ring counts input frames, while the hardware callback counts output frames.
    fn buffer_targets_ms(&self) -> (f32, f32, f32) {
        let sr = self.active_sample_rate().max(8000.0);
        let hw_frames = self.active_hw_buffer_frames.load(Ordering::Relaxed).max(64);
        let hw_ms = hw_frames as f32 * 1000.0 / sr;
        let Some(ctrl) = &self.servo_control else {
            let ring_ms = self.buffering.current_target_frames() as f32 * 1000.0 / sr;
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

    /// Applies Game Mode as a non-destructive runtime overlay (never overwrites saved policy).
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

        let now_mono = monotonic_ms();
        let prev_resampling = self.buffering.effective_resampling();
        let resolved = self.buffering.set_game_mode(enabled, now_mono);
        let target = self.buffering.current_target_frames();

        if let Some(ctrl) = &self.servo_control {
            ctrl.set_target_frames_smooth(target);
            ctrl.set_auto_cushion_bumped(self.buffering.is_adapted_above_base());
            ctrl.start_grace_window(now_mono, TRANSITION_GRACE_MS);
            if resolved.effective_resampling != prev_resampling {
                ctrl.set_resampling_mode(resolved.effective_resampling);
            }
        }
        self.reset_underrun_window();

        let msg = if enabled {
            format!(
                "Low-Latency Game Mode: [ON] (cap {}f, Fast Hermite overlay; saved buffering preserved)",
                resolved.max_frames
            )
        } else {
            format!(
                "Low-Latency Game Mode: [OFF] (Resumed {} · {}f)",
                self.buffering.policy().mode.label(),
                target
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

    /// Resets software servo phase & ring timing ONLY (never tears down hardware streams).
    pub fn force_resync(&mut self) {
        let now_mono = monotonic_ms();
        self.reset_underrun_window();
        self.buffering.start_grace(now_mono, TRANSITION_GRACE_MS);
        if let Some(ctrl) = &self.servo_control {
            ctrl.start_grace_window(now_mono, TRANSITION_GRACE_MS);
            ctrl.request_reset();
        }
        self.recovery.events.record(
            now_mono,
            self.route_generation,
            "software_resync",
            "servo reset".to_string(),
        );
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
