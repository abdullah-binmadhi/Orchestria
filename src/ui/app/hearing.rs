use super::*;

impl App {
    pub fn active_routing_device_name(&self) -> String {
        self.routing_device_cache
            .as_ref()
            .map(|(_, o, _, _)| o.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.streamer.active_output_name())
    }

    /// Reads the live OS output volume scalar non-blockingly (cached 1.5s on Linux).
    pub fn current_os_output_volume_scalar(&mut self) -> f32 {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            let v = f32::from_bits(
                self.streamer
                    .system_volume_bits
                    .load(std::sync::atomic::Ordering::Relaxed),
            )
            .clamp(0.0, 1.0);
            self.cached_os_volume = (Some(Instant::now()), v);
            return v;
        }
        #[cfg(all(target_os = "linux", not(test)))]
        {
            if let Some(rx) = &self.os_vol_rx {
                if let Ok(v) = rx.try_recv() {
                    self.cached_os_volume = (Some(Instant::now()), v.clamp(0.0, 1.5));
                    self.os_vol_rx = None;
                }
            }
            let stale = self
                .cached_os_volume
                .0
                .map(|t| t.elapsed() >= Duration::from_millis(1500))
                .unwrap_or(true);
            if stale && self.os_vol_rx.is_none() {
                let sink = self.active_routing_device_name();
                let (tx, rx) = std::sync::mpsc::channel();
                self.os_vol_rx = Some(rx);
                let _ = std::thread::Builder::new()
                    .name("orchestria-os-vol".to_string())
                    .spawn(move || {
                        if let Some(v) = crate::driver::linux::get_sink_volume_scalar(&sink) {
                            let _ = tx.send(v);
                        }
                    });
            }
            return self.cached_os_volume.1;
        }
        #[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
        {
            let v = f32::from_bits(
                self.streamer
                    .system_volume_bits
                    .load(std::sync::atomic::Ordering::Relaxed),
            )
            .clamp(0.0, 1.0);
            if v <= 0.001 && self.streamer.player.is_playing() {
                self.streamer.player.volume()
            } else {
                v
            }
        }
    }

    /// Explicitly lowers volume toward the user's estimated comfort target.
    /// ONLY invoked when the user clicks `[ Lower volume ]` or presses `[L]` in the popup.
    pub fn lower_volume_to_safe_limit(&mut self) -> String {
        let limit = self.hearing_safety.config.safe_limit_db;
        let Some(spl) = self.hearing_safety.smoothed_spl_db else {
            return "No active audio right now — volume unchanged.".to_string();
        };
        if spl <= limit as f32 {
            return format!("Already within your ~{} dB estimated target.", limit);
        }

        let cur_vol = self.current_os_output_volume_scalar().clamp(0.05, 1.0);
        let (new_scalar, reduction_db) =
            crate::dsp::hearing_safety::compute_safe_target_volume(spl, limit, cur_vol);

        #[cfg(all(target_os = "macos", not(test)))]
        {
            self.streamer.set_master_volume(new_scalar);
        }
        #[cfg(all(target_os = "linux", not(test)))]
        {
            let sink = self.active_routing_device_name();
            if crate::driver::linux::set_sink_volume_scalar(&sink, new_scalar).is_ok() {
                self.cached_os_volume = (Some(Instant::now()), new_scalar);
                self.streamer
                    .system_volume_bits
                    .store(new_scalar.to_bits(), std::sync::atomic::Ordering::Relaxed);
            } else if self.streamer.player.is_playing() {
                let ratio = 10.0_f32.powf(-reduction_db / 20.0);
                let next_pct = (self.streamer.player.volume_pct() as f32 * ratio)
                    .round()
                    .clamp(5.0, 100.0) as usize;
                self.streamer.player.set_volume_pct(next_pct);
            }
        }
        #[cfg(any(test, not(any(target_os = "macos", target_os = "linux"))))]
        {
            self.streamer.set_master_volume(new_scalar);
            self.cached_os_volume = (Some(Instant::now()), new_scalar);
        }

        self.hearing_safety.sustained_over_secs = 0.0;
        let pct = (new_scalar * 100.0).round() as usize;
        format!(
            "Lowered volume by ~{:.0} dB toward ~{} dB estimate ({}%).",
            reduction_db.round(),
            limit,
            pct
        )
    }

    pub(super) fn apply_hearing_modal_action(
        &mut self,
        action: crate::ui::hearing_modal::HearingModalAction,
    ) {
        use crate::ui::hearing_modal::HearingModalAction;
        let dev = self.active_routing_device_name();
        let gear = self.gear_profile.clone();
        match action {
            HearingModalAction::None | HearingModalAction::Close => {}
            HearingModalAction::SetSafeLimit(limit) => {
                self.hearing_safety.set_safe_limit(limit);
                let msg = format!(
                    "Estimated comfort target set to ~{} dB.",
                    self.hearing_safety.config.safe_limit_db
                );
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::AdjustSafeLimit(delta) => {
                self.hearing_safety.adjust_safe_limit(delta);
                let msg = format!(
                    "Estimated comfort target set to ~{} dB.",
                    self.hearing_safety.config.safe_limit_db
                );
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::SetGearDrive(prof) => {
                self.hearing_safety
                    .set_device_drive_profile(&dev, &gear, prof);
                let msg = format!("Gear power for this device set to: {}.", prof.label());
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::CalibrateNormal70Db => {
                let msg = match self.hearing_safety.calibrate_normal_70db(&dev, &gear) {
                    Ok(off) => format!(
                        "Matched your ears to ~70 dB (offset {:+.0} dB saved for this device).",
                        off
                    ),
                    Err(e) => e,
                };
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::AdjustOffset(delta) => {
                self.hearing_safety.adjust_device_offset(&dev, &gear, delta);
                let cal = self.hearing_safety.active_calibration(&dev, &gear);
                let msg = format!("Personal ear offset: {:+.0} dB.", cal.personal_offset_db);
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::ResetOffset => {
                self.hearing_safety.reset_device_offset(&dev, &gear);
                let msg = "Personal ear offset reset to 0 dB for this device.".to_string();
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::ToggleCrossTabWarn => {
                let on = self.hearing_safety.toggle_cross_tab_warn();
                let msg = if on {
                    "Bottom-bar hearing reminders enabled on other tabs."
                } else {
                    "Bottom-bar hearing reminders muted on other tabs."
                }
                .to_string();
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::ToggleDigitalView => {
                let digital = self.hearing_safety.toggle_digital_view();
                let msg = if digital {
                    "Switched Live Sound Level to Digital dB view."
                } else {
                    "Switched Live Sound Level to Listening Estimate view."
                }
                .to_string();
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
            HearingModalAction::LowerToSafe => {
                let msg = self.lower_volume_to_safe_limit();
                self.hearing_modal.feedback_msg = Some(msg.clone());
                self.set_status(&msg);
            }
        }
    }
}
