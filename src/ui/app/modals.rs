//! Single source of truth for modal z-order precedence and text-input capture.

use crate::ui::audio_diagnostics_modal::AudioDiagnosticsAction;
use crate::ui::audio_settings_modal::{AudioSettingsAction, AudioSettingsModal};
use crate::ui::context_menu::copy_to_clipboard;
use crate::ui::keybinds_modal::KeybindsCategory;
use crate::ui::layout_modal::{LayoutAction, LayoutModal};
use crate::ui::mode_modal::WorkstationMode;

use super::App;

/// Highest-priority currently open overlay, ordered from top (blocking) to bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveModal {
    ExitConfirm,
    ContextMenu,
    Keybinds,
    CommandBar,
    Preset,
    GearWizard,
    SetupWizard,
    Update,
    VisualPicker,
    AudioDiagnostics,
    AudioSettings,
    HearingSafety,
    Layout,
    DownloaderOverlay,
    StreamingOverlay,
    Nicotine,
    Settings,
    ModeSelector,
}

impl App {
    /// Returns the single highest-priority active modal overlay, matching both
    /// render z-order and keyboard/mouse capture precedence.
    pub fn active_modal(&self) -> Option<ActiveModal> {
        if self.exit_confirm.is_open {
            Some(ActiveModal::ExitConfirm)
        } else if self.context_menu.is_some() {
            Some(ActiveModal::ContextMenu)
        } else if self.keybinds_modal.is_open {
            Some(ActiveModal::Keybinds)
        } else if self.command_bar.is_open {
            Some(ActiveModal::CommandBar)
        } else if self.preset_modal.is_active() {
            Some(ActiveModal::Preset)
        } else if self.gear_modal.is_open {
            Some(ActiveModal::GearWizard)
        } else if self.setup_modal.is_open {
            Some(ActiveModal::SetupWizard)
        } else if self.update_modal.is_visible() {
            Some(ActiveModal::Update)
        } else if self.active_mode == WorkstationMode::SystemEq
            && self.active_tab == 4
            && self.visuals.picker.is_open
        {
            Some(ActiveModal::VisualPicker)
        } else if self.audio_diagnostics_modal.is_open {
            Some(ActiveModal::AudioDiagnostics)
        } else if self.audio_settings_modal.is_some() {
            Some(ActiveModal::AudioSettings)
        } else if self.hearing_modal.is_open {
            Some(ActiveModal::HearingSafety)
        } else if self.layout_modal.is_some() {
            Some(ActiveModal::Layout)
        } else if self.active_mode == WorkstationMode::Downloader
            && self.downloader.is_capturing_input()
        {
            Some(ActiveModal::DownloaderOverlay)
        } else if self.active_mode == WorkstationMode::StreamingHub
            && self.streaming_hub.is_capturing_input()
        {
            Some(ActiveModal::StreamingOverlay)
        } else if self.nicotine_modal.is_open {
            Some(ActiveModal::Nicotine)
        } else if self.settings_modal.is_some() {
            Some(ActiveModal::Settings)
        } else if self.mode_modal.is_open {
            Some(ActiveModal::ModeSelector)
        } else {
            None
        }
    }

    pub fn active_keybinds_category(&self) -> KeybindsCategory {
        if self.active_mode == WorkstationMode::Downloader && self.downloader.picker.is_open {
            return KeybindsCategory::ReleasePicker;
        }
        match self.active_mode {
            WorkstationMode::Downloader => KeybindsCategory::Downloads,
            WorkstationMode::SystemEq => KeybindsCategory::SoundEq,
            WorkstationMode::StreamingHub => KeybindsCategory::Streaming,
        }
    }

    pub fn is_capturing_text_input(&self) -> bool {
        matches!(self.active_modal(), Some(modal) if modal != ActiveModal::ModeSelector)
    }

    pub(super) fn open_audio_settings(&mut self) {
        self.audio_settings_dialog_seq = self.audio_settings_dialog_seq.wrapping_add(1);
        let snap = self.streamer.engine_snapshot();
        self.audio_settings_modal = Some(AudioSettingsModal::new(
            self.audio_settings_dialog_seq,
            &snap,
        ));
    }

    pub(super) fn open_audio_diagnostics(&mut self) {
        self.audio_diagnostics_modal.open();
    }

    pub(super) fn handle_audio_settings_action(&mut self, action: AudioSettingsAction) {
        match action {
            AudioSettingsAction::None => {}
            AudioSettingsAction::Cancel => {
                self.audio_settings_modal = None;
            }
            AudioSettingsAction::OpenDetails => {
                self.open_audio_diagnostics();
            }
            AudioSettingsAction::Apply {
                dialog_id,
                policy,
                restore_defaults_cleared_hints,
            } => {
                // Guard against stale completions closing a newer dialog instance.
                let matches_current = self
                    .audio_settings_modal
                    .as_ref()
                    .map(|m| m.dialog_id == dialog_id)
                    .unwrap_or(false);
                if !matches_current {
                    return;
                }
                let result = if restore_defaults_cleared_hints {
                    self.streamer.restore_buffering_defaults(true)
                } else {
                    self.streamer.apply_buffering_policy(policy, true)
                };
                match result {
                    Ok((_, msg)) => {
                        self.audio_settings_modal = None;
                        self.set_status(&msg);
                    }
                    Err(err) => {
                        if let Some(ref mut modal) = self.audio_settings_modal {
                            modal.pending_submit = false;
                            modal.error = Some(format!(
                                "Could not apply/save ({}). Draft kept — press Apply to retry or Esc to cancel.",
                                err
                            ));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn handle_audio_diagnostics_action(&mut self, action: AudioDiagnosticsAction) {
        match action {
            AudioDiagnosticsAction::None | AudioDiagnosticsAction::Close => {}
            AudioDiagnosticsAction::CopySummary => {
                let summary = self.streamer.engine_snapshot().format_anonymized_summary();
                match copy_to_clipboard(&summary) {
                    Ok(()) => self.set_status("Copied anonymized audio diagnostics summary."),
                    Err(err) => self.set_status(&format!("Clipboard copy failed: {}", err)),
                }
            }
        }
    }

    pub(super) fn open_layout(&mut self) {
        let target = self.live_target();
        self.layout_modal = Some(LayoutModal::new(
            target,
            self.layout_settings.resolve(target),
            self.layout_settings.warning(),
        ));
    }

    pub(super) fn handle_layout_action(&mut self, action: LayoutAction) {
        let Some(modal) = &mut self.layout_modal else {
            return;
        };
        let next = match action {
            LayoutAction::None => return,
            LayoutAction::Hearing => {
                self.hearing_modal.open();
                return;
            }
            LayoutAction::Cancel => None,
            LayoutAction::Switch(target) => Some(target),
            LayoutAction::Apply(pref) => {
                let target = modal.target;
                if let Err(error) = self.layout_settings.apply(target, pref) {
                    modal.error = Some(error);
                    return;
                }
                let pending = modal.pending;
                let message = if pref.is_some() {
                    format!("{} layout saved.", target.label())
                } else {
                    format!("{} layout reset to Original.", target.label())
                };
                self.set_status(&message);
                pending
            }
        };
        if let Some(target) = next {
            self.layout_modal.as_mut().unwrap().switch(
                target,
                self.layout_settings.resolve(target),
                self.layout_settings.warning(),
            );
            return;
        }
        self.layout_modal = None;
        // Ignore workspace mouse events until the live frame has rebuilt every hitbox.
        self.awaiting_live_frame = true;
        self.system_eq_hitboxes = Default::default();
        self.downloader.hitboxes = Default::default();
        self.streaming_hub.hitboxes = Default::default();
        self.streaming_hub.queue_row_rects.clear();
        self.streaming_hub.queue_list_area = Default::default();
        self.visuals.last_tile_rects.clear();
        self.header_mode_hitboxes.clear();
        self.header_hitboxes = Default::default();
    }

    pub(super) fn clear_workspace_text_edit_flags(&mut self) {
        self.downloader.cancel_auto_open();
        self.downloader.is_editing_url = false;
        self.downloader.picker.is_filtering = false;
        self.downloader.seed_expansion.editing_time = false;
        self.streaming_hub.is_editing_search = false;
        self.streaming_hub.match_picker_editing_query = false;
    }
}
