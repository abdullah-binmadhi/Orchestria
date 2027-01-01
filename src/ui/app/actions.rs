//! Common UI actions shared between keyboard (`input_keys.rs`) and mouse (`input_mouse.rs`).
//!
//! Mapping equivalent keyboard shortcuts and mouse clicks to one [`AppAction`] enum
//! guarantees identical state transitions, status messages, and audio pipeline updates.

use crate::ui::mode_modal::WorkstationMode;
use crate::ui::update_modal::UpdateModalAction;

use super::render_eq::mastering_controls_for_category;
use super::App;

/// Canonical user-initiated UI actions shared by keyboard and mouse dispatchers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppAction {
    SwitchWorkspace(WorkstationMode),
    SelectSystemEqTab(usize),
    SelectMasteringCategory(usize),
    CycleMasteringPreset { forward: bool },
    CycleTheme { forward: bool },
    CycleDacFlavor { forward: bool },
    ToggleDspBypass,
    ToggleInputCapture,
    ToggleKeybindsModal,
    ToggleModeModal,
    OpenUpdateModal,
    OpenSetupModal,
    CycleVisualMode,
    OpenAudioSettings,
    OpenAudioDiagnostics,
    OpenSettings,
    RecoverAudio,
    RetryCapture,
    ResetAllSettings,
    OpenExitConfirm,
    TogglePause,
}

impl App {
    /// Executes a canonical [`AppAction`], ensuring keyboard and mouse inputs produce
    /// identical state mutations.
    pub fn dispatch_action(&mut self, action: AppAction) {
        match action {
            AppAction::SwitchWorkspace(mode) => {
                self.clear_workspace_text_edit_flags();
                self.active_mode = mode;
                self.mode_modal.is_open = false;
                let label = match mode {
                    WorkstationMode::Downloader => "Downloads",
                    WorkstationMode::SystemEq => "EQ & Sound",
                    WorkstationMode::StreamingHub => "Stream",
                };
                self.set_status(&format!("Workspace: {}", label));
            }
            AppAction::SelectSystemEqTab(tab) => {
                self.active_tab = tab.min(4);
            }
            AppAction::SelectMasteringCategory(cat_idx) => {
                let idx = cat_idx.min(3);
                self.mastering_category = idx;
                let ctrls = mastering_controls_for_category(idx);
                self.selected_mastering_idx = ctrls[0];
            }
            AppAction::CycleMasteringPreset { forward } => {
                self.cycle_mastering_preset(forward);
            }
            AppAction::CycleTheme { forward } => {
                if forward {
                    self.theme.cycle();
                } else {
                    self.theme.cycle_reverse();
                }
                self.persist_app_settings();
                self.set_status(&format!("Theme: {}", self.theme.name));
            }
            AppAction::CycleDacFlavor { forward } => {
                let new_flavor = if forward {
                    self.streamer.cycle_dac_flavor()
                } else {
                    self.streamer.cycle_dac_flavor_reverse()
                };
                self.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
            }
            AppAction::ToggleDspBypass => {
                let new_state = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                    pipe.bypass = !pipe.bypass;
                    Some(pipe.bypass)
                } else {
                    None
                };
                if let Some(bp) = new_state {
                    self.streamer.publish_pipeline_params();
                    let state = if bp { "ON" } else { "OFF" };
                    self.set_status(&format!("Bypass mode: {}", state));
                }
            }
            AppAction::ToggleInputCapture => {
                let (_, msg) = self.streamer.toggle_input_capture();
                self.set_status(&msg);
            }
            AppAction::ToggleKeybindsModal => {
                let cat = self.active_keybinds_category();
                self.keybinds_modal.toggle(cat);
            }
            AppAction::ToggleModeModal => {
                self.mode_modal.toggle();
            }
            AppAction::OpenUpdateModal => {
                if let UpdateModalAction::StatusUpdate(msg) = self.update_modal.open_or_check_now()
                {
                    self.set_status(&msg);
                }
            }
            AppAction::OpenSetupModal => {
                self.setup_modal.open();
                self.set_status("Opened System Setup & Dependency Health Wizard.");
            }
            AppAction::CycleVisualMode => {
                self.visuals.cycle_mode();
                self.set_status(&format!(
                    "Tile {}: {}",
                    self.visuals.focused_tile + 1,
                    self.visuals.mode.short_label()
                ));
            }
            AppAction::OpenAudioSettings => {
                self.open_audio_settings();
            }
            AppAction::OpenAudioDiagnostics => {
                self.open_audio_diagnostics();
            }
            AppAction::OpenSettings => {
                self.open_settings();
            }
            AppAction::RecoverAudio => match self.streamer.recover_audio() {
                Ok(msg) => {
                    self.sync_active_transducer_gear();
                    self.set_status(&msg);
                }
                Err(err) => self.set_status(&format!("Recover Audio failed: {}", err)),
            },
            AppAction::RetryCapture => match self.streamer.retry_capture() {
                Ok(msg) => self.set_status(&msg),
                Err(err) => self.set_status(&format!("Retry Capture failed: {}", err)),
            },
            AppAction::ResetAllSettings => {
                self.reset_all_settings();
            }
            AppAction::OpenExitConfirm => {
                self.open_exit_confirm();
            }
            AppAction::TogglePause => {
                let paused = self.streamer.toggle_pause();
                self.set_status(if paused {
                    "Audio playback paused."
                } else {
                    "Audio playback resumed."
                });
            }
        }
    }
}
