//! Single source of truth for modal z-order precedence and text-input capture.

use crate::ui::keybinds_modal::KeybindsCategory;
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
    HearingSafety,
    DownloaderOverlay,
    StreamingOverlay,
    Nicotine,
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
        } else if self.hearing_modal.is_open {
            Some(ActiveModal::HearingSafety)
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

    pub(super) fn clear_workspace_text_edit_flags(&mut self) {
        self.downloader.cancel_auto_open();
        self.downloader.is_editing_url = false;
        self.downloader.picker.is_filtering = false;
        self.downloader.seed_expansion.editing_time = false;
        self.streaming_hub.is_editing_search = false;
    }
}
