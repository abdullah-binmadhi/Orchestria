//! Orchestria TUI module.

pub mod account_modal;
pub mod app;
pub mod app_settings;
pub mod audio_diagnostics_modal;
pub mod audio_settings_modal;
pub mod context_menu;
pub mod downloader;
pub mod exit_modal;
pub mod gear_modal;
pub mod hearing_modal;
pub mod keybinds_modal;
mod layout_modal;
mod layout_settings;
pub mod link_bank_modal;
pub mod mode_modal;
pub mod nicotine_modal;
#[cfg(test)]
mod phase1_baseline;
pub mod preset_modal;
pub mod saved_playlists_modal;
pub mod settings_modal;
pub mod setup_modal;
pub mod streaming_hub;
pub mod theme;
pub mod update_modal;
pub mod visuals;

pub use account_modal::{AccountModalAction, AccountSyncModal};

pub use app::App;
pub use context_menu::{
    copy_to_clipboard, open_folder_in_file_manager, render_context_menu, ContextAction,
    ContextMenuState, ContextTarget,
};
pub use downloader::{AcquisitionPolicy, DownloaderState, Mp3Quality};
pub use exit_modal::{ExitConfirmAction, ExitConfirmContext, ExitConfirmState};
pub use gear_modal::GearWizardModal;
pub use keybinds_modal::{
    render_keybinds_modal, KeybindsCategory, KeybindsHit, KeybindsModalState,
};
pub use link_bank_modal::{LinkBankInputMode, LinkBankModal};
pub use mode_modal::{ModeModal, WorkstationMode};
pub use nicotine_modal::{NicotineModal, NicotineModalAction};
pub use preset_modal::{render_preset_modal, ModalKeyAction, PresetModalState};
pub use setup_modal::{SetupModalAction, SetupModalState};
pub use streaming_hub::StreamingHubState;
pub use theme::{ThemeKind, ThemePalette};
pub use update_modal::{UpdateModalAction, UpdateModalMode, UpdateModalState};
pub use visuals::{VisualGraphMode, VisualsDashboard};
