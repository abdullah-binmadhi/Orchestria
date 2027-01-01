use super::super::actions::AppAction;
use super::super::modals::ActiveModal;
use super::super::App;
use super::KeyOutcome;
use crate::ui::keybinds_modal::KeybindsCategory;
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::nicotine_modal::NicotineModalAction;
use crate::ui::preset_modal::{ModalKeyAction, PresetModalState};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::time::Duration;

impl App {
    pub(super) async fn handle_dialog_key(&mut self, key: KeyEvent) -> Option<KeyOutcome> {
        // -2. If Exit Confirmation Modal is open, intercept all keys
        if self.active_modal() == Some(ActiveModal::ExitConfirm) {
            match self.exit_confirm.handle_key(key.code, key.modifiers) {
                crate::ui::exit_modal::ExitConfirmAction::ConfirmExit => {
                    return Some(KeyOutcome::Quit);
                }
                crate::ui::exit_modal::ExitConfirmAction::Cancel
                | crate::ui::exit_modal::ExitConfirmAction::None => {}
            }
            return Some(KeyOutcome::Continue);
        }

        // -1. If Right-Click Context Menu is open, intercept navigation & selection
        if self.active_modal() == Some(ActiveModal::ContextMenu) {
            if let Some(ref mut menu) = self.context_menu {
                match key.code {
                    KeyCode::Esc => {
                        self.context_menu = None;
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        menu.move_up();
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        menu.move_down();
                    }
                    KeyCode::Enter => {
                        let act = menu.selected_action();
                        self.context_menu = None;
                        if let Some(action) = act {
                            if self.execute_context_action(action) {
                                self.streamer.terminate();
                                return Some(KeyOutcome::Quit);
                            }
                        }
                    }
                    _ => {
                        self.context_menu = None;
                    }
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // -0.5. If Keybinds Popup is open, intercept navigation & quick actions
        if self.active_modal() == Some(ActiveModal::Keybinds) {
            match key.code {
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.keybinds_modal.close();
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.keybinds_modal.scroll_up(1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.keybinds_modal.scroll_down(1);
                }
                KeyCode::PageUp => {
                    self.keybinds_modal.scroll_up(8);
                }
                KeyCode::PageDown => {
                    self.keybinds_modal.scroll_down(8);
                }
                KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                    self.keybinds_modal.next_category();
                }
                KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                    self.keybinds_modal.prev_category();
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.keybinds_modal.close();
                    self.active_mode = WorkstationMode::Downloader;
                    self.downloader.open_search_modal();
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.keybinds_modal.close();
                    self.nicotine_modal.open_accounts();
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    self.theme.cycle();
                    self.set_status(&format!("Theme: {}", self.theme.name));
                }
                _ => {}
            }
            return Some(KeyOutcome::Continue);
        }

        // 0. If Command Bar is open, intercept command line keys
        if self.active_modal() == Some(ActiveModal::CommandBar) {
            if let Some(cmd) = self.command_bar.handle_key(key.code) {
                self.execute_command(&cmd);
                if self.quit_requested {
                    return Some(KeyOutcome::Quit);
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 1. If Preset Modal is active, intercept all modal keys
        if self.active_modal() == Some(ActiveModal::Preset) {
            let action = self.preset_modal.handle_key(key);
            match action {
                ModalKeyAction::None => {}
                ModalKeyAction::Close => {
                    self.preset_modal = PresetModalState::Hidden;
                }
                ModalKeyAction::SubmitSaveCurrent { name } => {
                    self.save_active_settings_as_preset(&name);
                    self.preset_modal = PresetModalState::Hidden;
                }
                ModalKeyAction::SubmitImportSquiglink { name, text } => {
                    self.import_squiglink_preset(&name, &text);
                    self.preset_modal = PresetModalState::Hidden;
                }
                ModalKeyAction::SubmitDownloadUrl { name, url } => {
                    self.download_preset_from_url(&name, &url).await;
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 1b. If Acoustic Gear Profiling Wizard modal is open, intercept wizard keys
        if self.active_modal() == Some(ActiveModal::GearWizard) {
            match self.gear_modal.handle_key_action(key.code) {
                crate::ui::gear_modal::GearModalAction::None => {}
                crate::ui::gear_modal::GearModalAction::PreviewChanged(preview) => {
                    self.gear_profile = preview;
                    self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                }
                crate::ui::gear_modal::GearModalAction::Saved(profile) => {
                    self.save_gear_profile_to_library(profile);
                }
                crate::ui::gear_modal::GearModalAction::Cancelled(original) => {
                    self.gear_profile = original;
                    self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                    self.set_status("Gear setup cancelled — restored previous sound.");
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 1c. If Setup & Dependency Health Wizard is open, intercept wizard keys
        if self.active_modal() == Some(ActiveModal::SetupWizard) {
            match self.setup_modal.handle_key(key.code) {
                crate::ui::setup_modal::SetupModalAction::None
                | crate::ui::setup_modal::SetupModalAction::Close => {}
                crate::ui::setup_modal::SetupModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::setup_modal::SetupModalAction::HotActivateSoundEngine => {
                    if let Ok(msg) = self.streamer.hot_activate_system_capture() {
                        self.setup_modal.mark_ready(msg.clone());
                        self.set_status(&msg);
                    }
                }
                crate::ui::setup_modal::SetupModalAction::RestoreOriginalRoute => {
                    if self.streamer.is_input_capture_enabled() {
                        let (_, msg) = self.streamer.toggle_input_capture();
                        self.set_status(&format!("Original output restored ({})", msg));
                    } else {
                        crate::dsp::streamer::restore_system_output();
                        self.set_status("Original system audio output route restored.");
                    }
                }
                crate::ui::setup_modal::SetupModalAction::RequestAppQuit => {
                    return Some(KeyOutcome::Quit);
                }
                crate::ui::setup_modal::SetupModalAction::TriggerOsReboot => {
                    if crate::driver::trigger_system_reboot().is_ok() {
                        return Some(KeyOutcome::Quit);
                    }
                    self.set_status(
                        "OS restart canceled or unavailable; restart manually when ready.",
                    );
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 1d. If Auto-Update / What's New Popup is visible, intercept its keys
        if self.active_modal() == Some(ActiveModal::Update) {
            match self.update_modal.handle_key(key) {
                crate::ui::update_modal::UpdateModalAction::None
                | crate::ui::update_modal::UpdateModalAction::Close => {}
                crate::ui::update_modal::UpdateModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::update_modal::UpdateModalAction::RestartIntoNewBinary => {
                    self.restart_requested_after_exit = true;
                    return Some(KeyOutcome::Quit);
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 1e. If Visuals Studio Picker Popup is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::VisualPicker) {
            let act = self.visuals.picker.handle_key(key.code);
            if let Some(msg) = self.visuals.apply_picker_action(act) {
                self.set_status(&msg);
            }
            return Some(KeyOutcome::Continue);
        }

        // 1e2. If Audio Diagnostics & Recovery Details modal is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::AudioDiagnostics) {
            let act = self.audio_diagnostics_modal.handle_key(key);
            self.handle_audio_diagnostics_action(act);
            return Some(KeyOutcome::Continue);
        }

        // 1e3. If Advanced Audio Settings modal is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::AudioSettings) {
            let snap = self.streamer.engine_snapshot();
            if let Some(ref mut modal) = self.audio_settings_modal {
                let act = modal.handle_key(key, &snap);
                self.handle_audio_settings_action(act);
            }
            return Some(KeyOutcome::Continue);
        }

        // 1f. If Hearing Safety & Listening Comfort Popup is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::HearingSafety) {
            let act = self.hearing_modal.handle_key(key.code);
            self.apply_hearing_modal_action(act);
            return Some(KeyOutcome::Continue);
        }

        if let Some(modal) = &mut self.layout_modal {
            let action = modal.handle_key(key);
            self.handle_layout_action(action);
            return Some(KeyOutcome::Continue);
        }

        None
    }

    pub(super) fn handle_downloader_overlay_key(&mut self, key: KeyEvent) -> Option<KeyOutcome> {
        // 2. If Downloader is actively capturing input or has an interactive modal open, DO NOT intercept global character hotkeys
        if self.active_modal() == Some(ActiveModal::DownloaderOverlay) {
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
            {
                return Some(KeyOutcome::Quit);
            }
            // Allow `?` to open Keybinds modal from Release Picker when not typing filter/manual search
            if key.code == KeyCode::Char('?')
                && self.downloader.picker.is_open
                && !self.downloader.picker.is_filtering
                && !self.downloader.picker.show_manual_entry_modal
            {
                self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                return Some(KeyOutcome::Continue);
            }
            self.downloader.handle_key(key.code);
            self.sync_downloader_eq();
            return Some(KeyOutcome::Continue);
        }

        None
    }

    pub(super) async fn handle_workspace_dialog_key(
        &mut self,
        key: KeyEvent,
    ) -> Option<KeyOutcome> {
        // 2d. If StreamingHub is capturing search input, route directly
        if self.active_modal() == Some(ActiveModal::StreamingOverlay) {
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
            {
                return Some(KeyOutcome::Quit);
            }
            self.streaming_hub.handle_key(key.code);
            return Some(KeyOutcome::Continue);
        }

        // 2d. If Nicotine Modal is open, intercept candidate browser keys
        if self.active_modal() == Some(ActiveModal::Nicotine) {
            if let Some(action) = self.nicotine_modal.handle_key(key.code) {
                match action {
                    NicotineModalAction::Close => {}
                    NicotineModalAction::SubmitSearch(q) => {
                        self.set_status(&format!("Nicotine+ query dispatched: {}", q));
                    }
                    NicotineModalAction::SelectCandidate(c) => {
                        self.set_status(&format!("Selected lossless candidate: {}", c.filename));
                    }
                    NicotineModalAction::SelectAccount(acc) => {
                        self.downloader.active_soulseek_user = Some(acc.username.clone());
                        self.set_status(&format!(
                            "Verified Soulseek account: {} ({})",
                            acc.username, acc.source
                        ));
                    }
                    NicotineModalAction::Logout => {
                        crate::harvest::soulseek::SoulseekOrchestrator::global()
                            .logout_with_timeout(Duration::from_secs(2))
                            .await;
                        self.downloader.active_soulseek_user = None;
                        let msg = "Logged out of Soulseek (session disconnected).".to_string();
                        self.nicotine_modal.status_msg = msg.clone();
                        self.set_status(&msg);
                    }
                    NicotineModalAction::RemoveAccount(acc) => {
                        crate::harvest::soulseek::SoulseekOrchestrator::global()
                            .logout_with_timeout(Duration::from_secs(2))
                            .await;
                        self.downloader.active_soulseek_user = None;
                        let msg = match crate::harvest::nicotine::NicotineConfig::remove_account_from_orchestria(&acc.username, &acc.source) {
                            Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedCompletely) => {
                                format!("Removed Soulseek account '{}' from Orchestria.", acc.username)
                            }
                            Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedFromOrchestriaExternalRemains(ext)) => {
                                format!("Removed '{}' from Orchestria (note: still saved in external {}).", acc.username, ext)
                            }
                            Err(e) => {
                                format!("Failed to remove account '{}': {}", acc.username, e)
                            }
                        };
                        self.nicotine_modal.rescan();
                        self.nicotine_modal.status_msg = msg.clone();
                        self.set_status(&msg);
                    }
                    NicotineModalAction::RestartDaemon => {
                        if let Some(acc) = self
                            .nicotine_modal
                            .accounts
                            .get(self.nicotine_modal.selected_account_idx)
                            .cloned()
                        {
                            self.set_status(&format!(
                                "Reconnecting to Soulseek as '{}'...",
                                acc.username
                            ));
                            self.nicotine_modal.start_connect(acc);
                        } else {
                            self.set_status(
                                "No Soulseek account configured. Press [M] to sign in.",
                            );
                            self.nicotine_modal.rescan();
                        }
                    }
                }
            }
            return Some(KeyOutcome::Continue);
        }

        // 2e. If Unified Settings Popup is open, intercept keys below specialized wizards
        if self.active_modal() == Some(ActiveModal::Settings) {
            let snap = self.build_settings_snapshot();
            let action = if let Some(ref mut modal) = self.settings_modal {
                modal.handle_key(key, &snap)
            } else {
                crate::ui::settings_modal::SettingsAction::None
            };
            self.handle_settings_action(action);
            return Some(KeyOutcome::Continue);
        }

        // 3. If Startup Mode Modal is open, intercept selection keys
        if self.active_modal() == Some(ActiveModal::ModeSelector) {
            match key.code {
                KeyCode::Char('\\') => {
                    self.dispatch_action(AppAction::OpenSettings);
                }
                KeyCode::Char('1') => {
                    self.dispatch_action(AppAction::SwitchWorkspace(WorkstationMode::Downloader));
                }
                KeyCode::Char('2') => {
                    self.dispatch_action(AppAction::SwitchWorkspace(WorkstationMode::SystemEq));
                }
                KeyCode::Char('3') => {
                    self.dispatch_action(AppAction::SwitchWorkspace(WorkstationMode::StreamingHub));
                }
                KeyCode::Up => {
                    self.mode_modal.selected_index = if self.mode_modal.selected_index == 0 {
                        2
                    } else {
                        self.mode_modal.selected_index - 1
                    };
                }
                KeyCode::Down => {
                    self.mode_modal.selected_index = (self.mode_modal.selected_index + 1) % 3;
                }
                KeyCode::Enter => {
                    let chosen = self.mode_modal.current_mode();
                    self.dispatch_action(AppAction::SwitchWorkspace(chosen));
                }
                KeyCode::Esc => {
                    self.mode_modal.is_open = false;
                }
                KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.dispatch_action(AppAction::OpenExitConfirm);
                }
                KeyCode::Char('c') | KeyCode::Char('C')
                    if key.modifiers.contains(KeyModifiers::CONTROL) =>
                {
                    return Some(KeyOutcome::Quit)
                }
                _ => {}
            }
            return Some(KeyOutcome::Continue);
        }

        None
    }
}
