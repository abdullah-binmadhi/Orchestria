use super::{
    platform,
    recovery::CaptureStatus,
    types::{monotonic_ms, now_epoch_ms},
    AudioEngineType, AudioHealthState, AudioStreamer, CaptureBackendKind,
};
use crate::dsp::hardware_detect::HardwareChipProfile;
use cpal::traits::StreamTrait;
use std::sync::atomic::Ordering;

impl AudioStreamer {
    pub fn is_input_capture_enabled(&self) -> bool {
        self.input_capture_enabled.load(Ordering::SeqCst)
    }

    pub(in crate::dsp) fn activate_system_capture_streams(
        &mut self,
    ) -> Result<CaptureBackendKind, String> {
        let now_ms = now_epoch_ms();
        if let Some(ref h) = self.shm_capture {
            if h.is_healthy(now_ms) {
                return Ok(self.active_capture_backend);
            }
            if let Some(mut stale) = self.shm_capture.take() {
                stale.stop();
            }
            self.active_capture_backend = CaptureBackendKind::None;
        }
        if self.input_stream.is_some() || platform::has_active_platform_capture(self) {
            return Ok(self.active_capture_backend);
        }

        let Some(writer_arc) = self.writer_handle.as_ref().cloned() else {
            return Err("Audio servo writer not initialized".to_string());
        };
        let Some(servo_ctrl) = self.servo_control.as_ref().cloned() else {
            return Err("Audio servo control not initialized".to_string());
        };

        platform::activate_capture(self, writer_arc, servo_ctrl)
    }

    pub(super) fn deactivate_system_capture_streams(&mut self) {
        if let Some(mut shm) = self.shm_capture.take() {
            shm.stop();
        }
        if let Some(s) = self.input_stream.take() {
            let _ = s.pause();
            drop(s);
        }
        self.active_capture_backend = CaptureBackendKind::None;
        platform::deactivate_capture(self);
    }

    /// Toggles System-Wide EQ capture (`X` key / `:mic` / `:syseq`).
    /// On macOS HAL v2, turning ON uses Zero-Dot POSIX SHM without opening any mic stream.
    /// Turning OFF safely restores the physical hardware endpoint so desktop sound never mutes,
    /// while Orchestria's internal Workstation 4 player keeps full 64-bit DSP & EQ.
    pub fn set_input_capture(&mut self, enable: bool) -> (bool, String) {
        if !enable {
            self.input_capture_enabled.store(false, Ordering::SeqCst);
            self.engine_type = AudioEngineType::DirectHardware;
            self.deactivate_system_capture_streams();
            let out_name = self.active_output_name();
            self.health_state = AudioHealthState::AppOnlyFallback(
                "App-Only EQ active; normal speakers untouched.".to_string(),
            );
            self.recovery
                .set_capture_status(CaptureStatus::Inactive, monotonic_ms());
            return (
                false,
                format!(
                    "System-Wide EQ: [OFF] (Direct Hardware -> [{}] • App EQ active)",
                    out_name
                ),
            );
        }

        // Before switching OS Default Output to Orchestria Audio, refresh active physical DAC
        // if the user has not pinned a specific output or if the pinned output was unplugged.
        if !self.user_pinned_output {
            if let Some(best_hw) = Self::available_output_names().into_iter().next() {
                self.selected_output_name = Some(best_hw);
            }
        }
        let best_out = self.active_output_name();
        if !best_out.is_empty() && !crate::driver::is_virtual_audio_device_name(&best_out) {
            let detected = HardwareChipProfile::detect(Some(&best_out));
            self.update_chip_profile(detected);
        }

        self.input_capture_enabled.store(true, Ordering::SeqCst);
        self.engine_type = AudioEngineType::PureRustIpc;
        if self.is_running.load(Ordering::SeqCst) {
            match self.activate_system_capture_streams() {
                Ok(kind) => {
                    self.recovery
                        .set_capture_status(CaptureStatus::Active(kind), monotonic_ms());
                    self.health_state = if self.buffering.is_adapted_above_base()
                        || self
                            .servo_control
                            .as_ref()
                            .map(|c| c.is_auto_cushion_bumped())
                            .unwrap_or(false)
                    {
                        AudioHealthState::SmoothExtraCushion
                    } else if self
                        .active_liveness
                        .as_ref()
                        .map(|l| l.has_started())
                        .unwrap_or_else(|| self.last_callback_epoch_ms.load(Ordering::SeqCst) > 0)
                    {
                        AudioHealthState::Smooth
                    } else {
                        AudioHealthState::Connecting
                    };
                    if kind == CaptureBackendKind::MacOsShmV2 {
                        (
                            true,
                            format!(
                                "System-Wide EQ: [ON] (Zero-Dot SHM -> 64-Bit DSP -> [{}])",
                                self.active_output_name()
                            ),
                        )
                    } else {
                        (
                            true,
                            format!(
                                "System-Wide EQ: [ON] ({} -> [{}])",
                                kind.label(),
                                self.active_output_name()
                            ),
                        )
                    }
                }
                Err(reason) => {
                    self.input_capture_enabled.store(false, Ordering::SeqCst);
                    self.engine_type = AudioEngineType::DirectHardware;
                    self.deactivate_system_capture_streams();
                    self.health_state = AudioHealthState::AppOnlyFallback(reason.clone());
                    let _ = self.recovery.on_capture_failed(monotonic_ms(), reason.clone());
                    self.pending_health_notice = Some(
                        "System-wide sound needs setup. Press F12 to finish, or keep listening with App-Only EQ."
                            .to_string(),
                    );
                    (false, format!("System-Wide EQ: [OFF] ({})", reason))
                }
            }
        } else {
            self.health_state = AudioHealthState::Connecting;
            (
                true,
                "System-Wide EQ: [ON] (Armed for Zero-Dot Sound Engine)".to_string(),
            )
        }
    }

    /// Explicit user toggle that persists the user's `X` preference across launches.
    /// Automatic fallback/error paths must use `set_input_capture(false)` instead so they
    /// never overwrite the saved preference.
    pub fn set_input_capture_user(&mut self, enable: bool) -> (bool, String) {
        crate::dsp::volume_storage::save_system_capture_setting(enable);
        self.set_input_capture(enable)
    }

    pub fn toggle_input_capture(&mut self) -> (bool, String) {
        let current = self.is_input_capture_enabled();
        self.set_input_capture_user(!current)
    }
}
