//! Keyboard event routing, modal dispatch, and EQ/enhancer key controls.

use std::sync::atomic::Ordering;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::dsp::enhancer::CrossfeedMode;
use crate::dsp::streamer::AudioStreamer;
use crate::ui::keybinds_modal::KeybindsCategory;
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::nicotine_modal::NicotineModalAction;
use crate::ui::preset_modal::{ModalKeyAction, PresetModalState};

use super::actions::AppAction;
use super::modals::ActiveModal;
use super::render_eq::mastering_controls_for_category;
use super::App;

pub(super) enum KeyOutcome {
    Continue,
    Quit,
    RefreshScreen,
}

impl App {
    pub(super) async fn handle_key_event(&mut self, key: KeyEvent) -> KeyOutcome {
        if key.kind != KeyEventKind::Press {
            return KeyOutcome::Continue;
        }

        // Instant full-screen repaint on Ctrl+L
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('l') | KeyCode::Char('L'))
        {
            return KeyOutcome::RefreshScreen;
        }

        // -2. If Exit Confirmation Modal is open, intercept all keys
        if self.active_modal() == Some(ActiveModal::ExitConfirm) {
            match self.exit_confirm.handle_key(key.code, key.modifiers) {
                crate::ui::exit_modal::ExitConfirmAction::ConfirmExit => {
                    return KeyOutcome::Quit;
                }
                crate::ui::exit_modal::ExitConfirmAction::Cancel
                | crate::ui::exit_modal::ExitConfirmAction::None => {}
            }
            return KeyOutcome::Continue;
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
                                return KeyOutcome::Quit;
                            }
                        }
                    }
                    _ => {
                        self.context_menu = None;
                    }
                }
            }
            return KeyOutcome::Continue;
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
            return KeyOutcome::Continue;
        }

        // 0. If Command Bar is open, intercept command line keys
        if self.active_modal() == Some(ActiveModal::CommandBar) {
            if let Some(cmd) = self.command_bar.handle_key(key.code) {
                self.execute_command(&cmd);
                if self.quit_requested {
                    return KeyOutcome::Quit;
                }
            }
            return KeyOutcome::Continue;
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
            return KeyOutcome::Continue;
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
            return KeyOutcome::Continue;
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
                    return KeyOutcome::Quit;
                }
                crate::ui::setup_modal::SetupModalAction::TriggerOsReboot => {
                    if crate::driver::trigger_system_reboot().is_ok() {
                        return KeyOutcome::Quit;
                    }
                    self.set_status(
                        "OS restart canceled or unavailable; restart manually when ready.",
                    );
                }
            }
            return KeyOutcome::Continue;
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
                    return KeyOutcome::Quit;
                }
            }
            return KeyOutcome::Continue;
        }

        // 1e. If Visuals Studio Picker Popup is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::VisualPicker) {
            let act = self.visuals.picker.handle_key(key.code);
            if let Some(msg) = self.visuals.apply_picker_action(act) {
                self.set_status(&msg);
            }
            return KeyOutcome::Continue;
        }

        // 1f. If Hearing Safety & Listening Comfort Popup is open, intercept its keys
        if self.active_modal() == Some(ActiveModal::HearingSafety) {
            let act = self.hearing_modal.handle_key(key.code);
            self.apply_hearing_modal_action(act);
            return KeyOutcome::Continue;
        }

        // Global Ctrl+U hotkey: open pending update popup or check for updates now
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && (key.code == KeyCode::Char('u') || key.code == KeyCode::Char('U'))
        {
            self.dispatch_action(AppAction::OpenUpdateModal);
            return KeyOutcome::Continue;
        }

        // 2. If Downloader is actively capturing input or has an interactive modal open, DO NOT intercept global character hotkeys
        if self.active_modal() == Some(ActiveModal::DownloaderOverlay) {
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
            {
                return KeyOutcome::Quit;
            }
            // Allow `?` to open Keybinds modal from Release Picker when not typing filter/manual search
            if key.code == KeyCode::Char('?')
                && self.downloader.picker.is_open
                && !self.downloader.picker.is_filtering
                && !self.downloader.picker.show_manual_entry_modal
            {
                self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                return KeyOutcome::Continue;
            }
            self.downloader.handle_key(key.code);
            self.sync_downloader_eq();
            return KeyOutcome::Continue;
        }

        // 2c. If StreamingHub is active and user presses Ctrl+V, paste directly from clipboard
        if self.active_mode == WorkstationMode::StreamingHub
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V'))
        {
            self.streaming_hub.paste_from_clipboard();
            return KeyOutcome::Continue;
        }

        // 2d. If StreamingHub is capturing search input, route directly
        if self.active_modal() == Some(ActiveModal::StreamingOverlay) {
            if key.modifiers.contains(KeyModifiers::CONTROL)
                && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
            {
                return KeyOutcome::Quit;
            }
            self.streaming_hub.handle_key(key.code);
            return KeyOutcome::Continue;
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
            return KeyOutcome::Continue;
        }

        // 3. If Startup Mode Modal is open, intercept selection keys
        if self.active_modal() == Some(ActiveModal::ModeSelector) {
            match key.code {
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
                    return KeyOutcome::Quit
                }
                _ => {}
            }
            return KeyOutcome::Continue;
        }

        // 4. Global Hotkeys
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C'))
        {
            return KeyOutcome::Quit;
        }

        // Global DAC Mimicker Hotkey: Ctrl+D / F6 (Forward), Ctrl+Shift+D / Shift+F6 (Reverse)
        // Note: bare 'D' / Shift+D is intentionally NOT intercepted here so deleting items works reliably.
        let is_dac_hotkey = match key.code {
            KeyCode::F(6) => true,
            KeyCode::Char('d') | KeyCode::Char('D')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                true
            }
            _ => false,
        };

        if is_dac_hotkey && !self.is_capturing_text_input() {
            let reverse = (key.modifiers.contains(KeyModifiers::SHIFT)
                && key.modifiers.contains(KeyModifiers::CONTROL))
                || (key.code == KeyCode::F(6) && key.modifiers.contains(KeyModifiers::SHIFT));
            self.dispatch_action(AppAction::CycleDacFlavor { forward: !reverse });
            return KeyOutcome::Continue;
        }

        // Preset Management Hotkeys (Shift+S, Shift+I, Shift+U, Shift+R)
        // Active only in SystemEq mode to prevent overriding Downloader keys (such as 'S' for Advanced Search)
        if self.active_mode == WorkstationMode::SystemEq {
            if (key.modifiers.contains(KeyModifiers::SHIFT)
                && (key.code == KeyCode::Char('S') || key.code == KeyCode::Char('s')))
                || key.code == KeyCode::Char('S')
            {
                self.preset_modal = PresetModalState::new_save_current();
                return KeyOutcome::Continue;
            }
            if (key.modifiers.contains(KeyModifiers::SHIFT)
                && (key.code == KeyCode::Char('I') || key.code == KeyCode::Char('i')))
                || key.code == KeyCode::Char('I')
            {
                self.preset_modal = PresetModalState::new_import_squiglink();
                return KeyOutcome::Continue;
            }
            if (key.modifiers.contains(KeyModifiers::SHIFT)
                && (key.code == KeyCode::Char('U') || key.code == KeyCode::Char('u')))
                || key.code == KeyCode::Char('U')
            {
                self.preset_modal = PresetModalState::new_download_url();
                return KeyOutcome::Continue;
            }

            if (key.modifiers.contains(KeyModifiers::SHIFT)
                && (key.code == KeyCode::Char('R') || key.code == KeyCode::Char('r')))
                || key.code == KeyCode::Char('R')
            {
                self.dispatch_action(AppAction::ResetAllSettings);
                return KeyOutcome::Continue;
            }
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('Q') => {
                self.dispatch_action(AppAction::OpenExitConfirm);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('x') | KeyCode::Char('X')
                if !self.is_capturing_text_input()
                    && !(self.active_mode == WorkstationMode::Downloader
                        && matches!(
                            self.downloader.active_tab,
                            crate::ui::downloader::DownloaderTab::Library
                                | crate::ui::downloader::DownloaderTab::Eq
                                | crate::ui::downloader::DownloaderTab::Editor
                                | crate::ui::downloader::DownloaderTab::Visuals
                        )) =>
            {
                self.dispatch_action(AppAction::ToggleInputCapture);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('G') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                let (_, msg) = self.streamer.toggle_game_mode();
                self.set_status(&msg);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('M')
                if !(self.active_mode == WorkstationMode::Downloader
                    && self.downloader.active_tab
                        == crate::ui::downloader::DownloaderTab::Editor) =>
            {
                let (_, msg) = self.streamer.toggle_input_capture();
                self.set_status(&msg);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('m') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                let (_, msg) = self.streamer.toggle_input_capture();
                self.set_status(&msg);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('m')
                if !key.modifiers.contains(KeyModifiers::SHIFT)
                    && !self.is_capturing_text_input()
                    && !(self.active_mode == WorkstationMode::Downloader
                        && self.downloader.active_tab
                            == crate::ui::downloader::DownloaderTab::Editor)
                    && !(self.active_mode == WorkstationMode::StreamingHub
                        && !self.streaming_hub.jump_input.is_empty()) =>
            {
                self.mode_modal.toggle();
                return KeyOutcome::Continue;
            }
            KeyCode::Char('?')
                if !self.is_capturing_text_input()
                    || (self.active_mode == WorkstationMode::Downloader
                        && self.downloader.picker.is_open
                        && !self.downloader.picker.is_filtering
                        && !self.downloader.picker.show_manual_entry_modal) =>
            {
                self.dispatch_action(AppAction::ToggleKeybindsModal);
                return KeyOutcome::Continue;
            }
            KeyCode::Char(':') if !self.is_capturing_text_input() => {
                self.command_bar.open();
                return KeyOutcome::Continue;
            }
            KeyCode::F(4) if self.active_mode != WorkstationMode::Downloader => {
                self.nicotine_modal.is_open = !self.nicotine_modal.is_open;
                self.set_status("Toggled Nicotine+ Lossless Candidate Browser.");
                return KeyOutcome::Continue;
            }
            KeyCode::F(12) if !self.is_capturing_text_input() => {
                self.dispatch_action(AppAction::OpenSetupModal);
                return KeyOutcome::Continue;
            }
            KeyCode::F(5) if !self.is_capturing_text_input() => {
                self.nicotine_modal.rescan();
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
                        "No saved Soulseek account found. Press [A] -> [M] to sign in.",
                    );
                }
                return KeyOutcome::Continue;
            }
            KeyCode::Char('n') | KeyCode::Char('N')
                if self.active_mode == WorkstationMode::SystemEq
                    || (self.active_mode == WorkstationMode::Downloader
                        && !self.downloader.is_capturing_input()
                        && self.downloader.active_tab
                            != crate::ui::downloader::DownloaderTab::Editor
                        && self.downloader.focused_field != 0) =>
            {
                self.nicotine_modal.is_open = true;
                self.set_status("Opened Nicotine+ Lossless Candidate Browser.");
                return KeyOutcome::Continue;
            }
            KeyCode::Char('a') | KeyCode::Char('A')
                if (self.active_mode == WorkstationMode::SystemEq && self.active_tab != 2)
                    || (self.active_mode == WorkstationMode::Downloader
                        && !self.downloader.is_capturing_input()
                        && !matches!(
                            self.downloader.active_tab,
                            crate::ui::downloader::DownloaderTab::Eq
                                | crate::ui::downloader::DownloaderTab::Editor
                        )) =>
            {
                self.nicotine_modal.open_accounts();
                self.set_status("Opened Soulseek Account Discovery & Manager.");
                return KeyOutcome::Continue;
            }
            KeyCode::Char('t') | KeyCode::Char('T')
                if !(self.active_mode == WorkstationMode::Downloader
                    && self.downloader.active_tab
                        == crate::ui::downloader::DownloaderTab::Editor) =>
            {
                self.dispatch_action(AppAction::CycleTheme { forward: true });
                return KeyOutcome::Continue;
            }
            KeyCode::Char('v') | KeyCode::Char('V')
                if !(self.active_mode == WorkstationMode::SystemEq && self.active_tab == 3)
                    && !(self.active_mode == WorkstationMode::Downloader
                        && self.downloader.active_tab
                            == crate::ui::downloader::DownloaderTab::Editor) =>
            {
                self.dispatch_action(AppAction::CycleVisualMode);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('s')
                if self.active_mode == WorkstationMode::SystemEq
                    && self.active_tab != 3
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.dispatch_action(AppAction::CycleSyncMode);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('b') | KeyCode::Char('B')
                if self.active_mode == WorkstationMode::SystemEq && self.active_tab != 4 =>
            {
                self.dispatch_action(AppAction::ToggleDspBypass);
                return KeyOutcome::Continue;
            }
            KeyCode::Char(' ') if self.active_mode == WorkstationMode::SystemEq => {
                if !self.streamer.is_running.load(Ordering::SeqCst) {
                    match self.streamer.start() {
                        Ok(()) => {
                            self.set_status(&format!(
                                "Audio Engine started -> [{}]",
                                self.streamer.active_output_name()
                            ));
                        }
                        Err(e) => {
                            self.set_status(&format!("Engine start error: {}", e));
                        }
                    }
                } else {
                    let paused = self.streamer.toggle_pause();
                    if paused {
                        self.set_status("Audio stream paused [Muted]. Press [Space] to resume.");
                    } else {
                        self.set_status("Audio stream playing [Active].");
                    }
                }
                return KeyOutcome::Continue;
            }
            KeyCode::Char('e') | KeyCode::Char('E')
                if self.active_mode == WorkstationMode::SystemEq =>
            {
                let (_, msg) = self.streamer.cycle_engine_mode();
                self.sync_active_transducer_gear();
                self.set_status(&msg);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('i')
                if self.active_mode == WorkstationMode::SystemEq
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                let dev = self.streamer.cycle_input_device();
                self.set_status(&format!("Input Capture Device switched to: [{}]", dev));
                return KeyOutcome::Continue;
            }
            KeyCode::Char('d')
                if self.active_mode == WorkstationMode::SystemEq
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                let dev = self.streamer.cycle_output_device();
                self.sync_active_transducer_gear();
                self.set_status(&format!(
                    "Output Playback Device switched to: [{}] (Acoustic Gear: {})",
                    dev, self.gear_profile.name
                ));
                return KeyOutcome::Continue;
            }
            KeyCode::Char('f') | KeyCode::Char('F')
                if self.active_mode == WorkstationMode::SystemEq && self.active_tab == 2 =>
            {
                let (dev, changed) = self.streamer.rescan_output_devices(true);
                self.sync_active_transducer_gear();
                if changed {
                    self.set_status(&format!(
                        "Rescanned hardware bus -> Active Output switched to [{}]",
                        dev
                    ));
                } else {
                    self.set_status(&format!(
                        "Hardware bus rescanned: [{}] active ({} outputs detected)",
                        dev,
                        AudioStreamer::available_output_names().len()
                    ));
                }
                return KeyOutcome::Continue;
            }
            KeyCode::Char('h') | KeyCode::Char('H')
                if self.active_mode == WorkstationMode::SystemEq && self.active_tab == 2 =>
            {
                self.hearing_modal.open();
                self.set_status("Opened Hearing Safety & Gear Calibration.");
                return KeyOutcome::Continue;
            }
            KeyCode::Char('a') | KeyCode::Char('A')
                if self.active_mode == WorkstationMode::SystemEq && self.active_tab == 2 =>
            {
                match self.streamer.set_iem_exclusive_mode() {
                    Ok(msg) => {
                        self.sync_active_transducer_gear();
                        self.set_status(&msg);
                    }
                    Err(e) => self.set_status(&format!("Auto-DAC error: {}", e)),
                }
                return KeyOutcome::Continue;
            }
            KeyCode::Char('r')
                if self.active_mode == WorkstationMode::SystemEq
                    && self.active_tab == 2
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.streamer.force_resync();
                self.set_status(
                    "Pure Rust Master Clock PLL forced re-sync (Phase & Cushion reset)",
                );
                return KeyOutcome::Continue;
            }
            _ => {}
        }

        // 3. Mode-Specific Key Handlers
        match self.active_mode {
            WorkstationMode::Downloader => {
                if self.downloader.active_tab == crate::ui::downloader::DownloaderTab::Editor
                    && key.modifiers.contains(KeyModifiers::CONTROL)
                {
                    match key.code {
                        KeyCode::Char('z') | KeyCode::Char('Z') => {
                            self.downloader.handle_key(KeyCode::Char('u'));
                            return KeyOutcome::Continue;
                        }
                        KeyCode::Char('y') | KeyCode::Char('Y') => {
                            self.downloader.handle_key(KeyCode::Char('y'));
                            return KeyOutcome::Continue;
                        }
                        _ => {}
                    }
                }
                if self.downloader.active_tab == crate::ui::downloader::DownloaderTab::Editor
                    && key.modifiers.contains(KeyModifiers::SHIFT)
                {
                    match key.code {
                        KeyCode::Up => {
                            self.downloader.editor.move_merge_entry(-1);
                            return KeyOutcome::Continue;
                        }
                        KeyCode::Down => {
                            self.downloader.editor.move_merge_entry(1);
                            return KeyOutcome::Continue;
                        }
                        _ => {}
                    }
                }
                self.downloader.handle_key(key.code);
                self.sync_downloader_eq();
            }
            WorkstationMode::SystemEq => match key.code {
                KeyCode::Char('1') => self.active_tab = 0,
                KeyCode::Char('2') => self.active_tab = 1,
                KeyCode::Char('3') => self.active_tab = 2,
                KeyCode::Char('4') => self.active_tab = 3,
                KeyCode::Char('5') => self.active_tab = 4,
                KeyCode::Tab if self.active_tab != 1 && self.active_tab != 3 => {
                    self.active_tab = (self.active_tab + 1) % 5;
                }
                _ => self.handle_tab_key(key.code),
            },
            WorkstationMode::StreamingHub => match key.code {
                KeyCode::Char('e') | KeyCode::Char('E')
                    if !self.streaming_hub.is_editing_search =>
                {
                    let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                    self.cycle_mastering_preset(!shift);
                    if let Some(p) = self.mastering_presets.get(self.active_mastering_preset_idx) {
                        self.streaming_hub.status_message = format!(
                            "Live System EQ Preset [E]: [{:02}/{:02}] {} ({})",
                            self.active_mastering_preset_idx + 1,
                            self.mastering_presets.len(),
                            p.name,
                            p.target
                        );
                    }
                }
                _ => {
                    self.streaming_hub.handle_key(key.code);
                }
            },
        }
        KeyOutcome::Continue
    }

    pub(super) fn handle_tab_key(&mut self, code: KeyCode) {
        match self.active_tab {
            0 => match code {
                KeyCode::Left => {
                    self.selected_band = self.selected_band.saturating_sub(1);
                }
                KeyCode::Right => {
                    if self.selected_band < 9 {
                        self.selected_band += 1;
                    }
                }
                KeyCode::Up => {
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] + 0.5).min(12.0);
                    self.sync_graphic_eq();
                }
                KeyCode::Down => {
                    self.band_gains[self.selected_band] =
                        (self.band_gains[self.selected_band] - 0.5).max(-12.0);
                    self.sync_graphic_eq();
                }
                KeyCode::Char('0') => {
                    self.band_gains[self.selected_band] = 0.0;
                    self.sync_graphic_eq();
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.band_gains = [0.0; 10];
                    self.sync_graphic_eq();
                    self.set_status("All 10 EQ bands reset to 0.0 dB.");
                }
                _ => {}
            },
            1 => {
                let controls = mastering_controls_for_category(self.mastering_category);
                let cur_pos = controls
                    .iter()
                    .position(|&c| c == self.selected_mastering_idx)
                    .unwrap_or(0);
                match code {
                    KeyCode::Up | KeyCode::Char('k') => {
                        let next_pos = if cur_pos == 0 {
                            controls.len().saturating_sub(1)
                        } else {
                            cur_pos - 1
                        };
                        self.selected_mastering_idx = controls[next_pos];
                    }
                    KeyCode::Down | KeyCode::Char('j') => {
                        let next_pos = (cur_pos + 1) % controls.len();
                        self.selected_mastering_idx = controls[next_pos];
                    }
                    KeyCode::Tab => {
                        self.mastering_category = (self.mastering_category + 1) % 4;
                        let next_ctrls = mastering_controls_for_category(self.mastering_category);
                        self.selected_mastering_idx = next_ctrls[0];
                    }
                    KeyCode::BackTab => {
                        self.mastering_category = if self.mastering_category == 0 {
                            3
                        } else {
                            self.mastering_category - 1
                        };
                        let next_ctrls = mastering_controls_for_category(self.mastering_category);
                        self.selected_mastering_idx = next_ctrls[0];
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Enter | KeyCode::Char(' ') => {
                        self.cycle_mastering_control(true);
                    }
                    KeyCode::Left | KeyCode::Char('h') => {
                        self.cycle_mastering_control(false);
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.reset_all_settings();
                    }
                    _ => {}
                }
            }
            3 => {
                if self.gear_dropdown_open {
                    match code {
                        KeyCode::Esc => {
                            self.gear_dropdown_open = false;
                        }
                        KeyCode::Up => {
                            self.gear_dropdown_idx = self.gear_dropdown_idx.saturating_sub(1);
                        }
                        KeyCode::Down => {
                            if self.gear_dropdown_idx + 1 < self.gear_library.gears.len() {
                                self.gear_dropdown_idx += 1;
                            }
                        }
                        KeyCode::Enter => {
                            if let Some(gear) =
                                self.gear_library.gears.get(self.gear_dropdown_idx).cloned()
                            {
                                self.activate_gear_profile(gear, true);
                                self.gear_dropdown_open = false;
                            }
                        }
                        KeyCode::Char('e') | KeyCode::Char('E') => {
                            if let Some(gear) =
                                self.gear_library.gears.get(self.gear_dropdown_idx).cloned()
                            {
                                self.open_edit_gear_wizard(&gear);
                            }
                        }
                        KeyCode::Char('d') | KeyCode::Char('D') | KeyCode::Delete => {
                            if let Some(id) = self
                                .gear_library
                                .gears
                                .get(self.gear_dropdown_idx)
                                .map(|g| g.id.clone())
                            {
                                self.delete_gear_from_library(&id);
                            }
                        }
                        KeyCode::Char('n') | KeyCode::Char('N') => {
                            self.open_new_gear_wizard();
                        }
                        _ => {}
                    }
                    return;
                }
                match code {
                    KeyCode::Char('g') | KeyCode::Char('G') => {
                        self.open_new_gear_wizard();
                    }
                    KeyCode::Left | KeyCode::PageUp => {
                        self.selected_mastering_preset_idx =
                            self.selected_mastering_preset_idx.saturating_sub(1);
                    }
                    KeyCode::Right | KeyCode::PageDown => {
                        if self.selected_mastering_preset_idx + 1 < self.mastering_presets.len() {
                            self.selected_mastering_preset_idx += 1;
                        }
                    }
                    KeyCode::Up => {
                        self.selected_mastering_preset_idx =
                            self.selected_mastering_preset_idx.saturating_sub(1);
                    }
                    KeyCode::Down => {
                        if self.selected_mastering_preset_idx + 1 < self.mastering_presets.len() {
                            self.selected_mastering_preset_idx += 1;
                        }
                    }
                    KeyCode::Enter => {
                        self.apply_mastering_preset_index(self.selected_mastering_preset_idx);
                    }
                    KeyCode::Char('s') | KeyCode::Char('S') => {
                        self.preset_modal = PresetModalState::new_save_current();
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.apply_mastering_preset_index(0);
                        self.set_status("Reset Mastering Preset to 01. Studio Reference Baseline.");
                    }
                    KeyCode::Char('v')
                    | KeyCode::Char('V')
                    | KeyCode::Char('f')
                    | KeyCode::Char('F') => {
                        self.autoeq_visual_mode = (self.autoeq_visual_mode + 1) % 5;
                        let mode_name = match self.autoeq_visual_mode {
                            0 => "High-Resolution Braille Curve",
                            1 => "Solid Frequency Response Bars",
                            2 => "Multi-Trace Overlay (Raw / Target / Corrected / Delta)",
                            3 => "Shaded Acoustic Tolerance Corridor (+/-1.5dB)",
                            4 => "Phase & Group Delay Acoustic Curve",
                            _ => "Acoustic Plot",
                        };
                        self.set_status(&format!("AutoEQ Visualizer: {}", mode_name));
                    }
                    _ => {}
                }
            }
            2 => match code {
                KeyCode::Up => {
                    let dev = self.streamer.step_output_device(-1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                KeyCode::Down => {
                    let dev = self.streamer.step_output_device(1);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    self.set_status(&format!("Sound output switched to: {}", dev));
                }
                KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Right | KeyCode::Enter => {
                    let (_, msg) = self.streamer.cycle_sync_mode(true);
                    self.set_status(&msg);
                }
                KeyCode::Left => {
                    let (_, msg) = self.streamer.cycle_sync_mode(false);
                    self.set_status(&msg);
                }
                _ => {}
            },
            4 => {
                self.visuals.handle_key(code);
                match code {
                    KeyCode::Char('b')
                    | KeyCode::Char('B')
                    | KeyCode::Char('v')
                    | KeyCode::Char('V')
                    | KeyCode::Enter => {
                        self.set_status(&format!(
                            "Tile {}: {}",
                            self.visuals.focused_tile + 1,
                            self.visuals.mode.short_label()
                        ));
                    }
                    KeyCode::Char('l') | KeyCode::Char('L') => {
                        self.set_status(&format!("Layout: {}", self.visuals.layout.label()));
                    }
                    KeyCode::Char('r') | KeyCode::Char('R') => {
                        self.set_status("Reset Visuals Studio to Neon Stage showcase.");
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(super) fn cycle_mastering_control(&mut self, forward: bool) {
        if self.selected_mastering_idx == 16 {
            let (_, msg) = self.streamer.toggle_input_capture();
            self.set_status(&msg);
            return;
        }
        if self.selected_mastering_idx == 17 {
            let (_, msg) = self.streamer.toggle_game_mode();
            self.set_status(&msg);
            return;
        }
        let mut status_msg: Option<&str> = None;
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            match self.selected_mastering_idx {
                0 => {
                    // 3D Soundstage Width: 50% to 200%
                    let delta = if forward { 0.10 } else { -0.10 };
                    let new_w = ((pipe.enhancer.spatial_width + delta) * 100.0).round() / 100.0;
                    pipe.enhancer.spatial_width = new_w.clamp(0.5, 2.0);
                }
                1 => {
                    // Class-A Tube Warmth: 0.0 to 0.60
                    let step = if forward { 0.05 } else { -0.05 };
                    let new_t = ((pipe.enhancer.tube_warmth + step) * 100.0).round() / 100.0;
                    pipe.enhancer.tube_warmth = new_t.clamp(0.0, 0.6);
                }
                2 => {
                    // Aural Air: 0.0 to +6.0 dB
                    let step = if forward { 0.5 } else { -0.5 };
                    pipe.enhancer.air_clarity_db =
                        (pipe.enhancer.air_clarity_db + step).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                }
                3 => {
                    // Sub-Bass Punch: 0.0 to +6.0 dB
                    let step = if forward { 0.5 } else { -0.5 };
                    pipe.enhancer.bass_punch_db =
                        (pipe.enhancer.bass_punch_db + step).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                }
                4 => {
                    // Sub-Bass Mono Consolidation
                    if !pipe.enhancer.mono_bass {
                        pipe.enhancer.mono_bass = true;
                        pipe.enhancer.mono_bass_freq = 85.0;
                    } else if pipe.enhancer.mono_bass_freq < 110.0 {
                        pipe.enhancer.mono_bass_freq += 10.0;
                    } else {
                        pipe.enhancer.mono_bass = false;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                5 => {
                    // Headphone Crossfeed
                    pipe.enhancer.crossfeed = match pipe.enhancer.crossfeed {
                        CrossfeedMode::Off => CrossfeedMode::Subtle,
                        CrossfeedMode::Subtle => CrossfeedMode::Standard,
                        CrossfeedMode::Standard => CrossfeedMode::Off,
                    };
                    pipe.enhancer.rebuild_filters();
                }
                6 => {
                    // 1/2-Inch Master Tape Emulation
                    if !pipe.enhancer.tape_emulation {
                        pipe.enhancer.tape_emulation = true;
                        pipe.enhancer.tape_drive = 1.0;
                    } else if pipe.enhancer.tape_drive < 2.0 {
                        pipe.enhancer.tape_drive += 0.4;
                    } else {
                        pipe.enhancer.tape_emulation = false;
                        pipe.enhancer.tape_drive = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                7 => {
                    // Pultec EQP-1A Velvet Air
                    if !pipe.enhancer.pultec_enabled {
                        pipe.enhancer.pultec_enabled = true;
                        pipe.enhancer.pultec_air_boost = 1.5;
                        pipe.enhancer.pultec_air_freq = 16000.0;
                        pipe.enhancer.pultec_low_boost = 1.0;
                    } else if pipe.enhancer.pultec_air_boost < 3.0 {
                        pipe.enhancer.pultec_air_boost += 0.5;
                    } else {
                        pipe.enhancer.pultec_enabled = false;
                        pipe.enhancer.pultec_air_boost = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                8 => {
                    // Transient Attack & Punch
                    if !pipe.enhancer.transient_shaper {
                        pipe.enhancer.transient_shaper = true;
                        pipe.enhancer.transient_attack_db = 1.5;
                    } else if pipe.enhancer.transient_attack_db < 3.5 {
                        pipe.enhancer.transient_attack_db += 1.0;
                    } else {
                        pipe.enhancer.transient_shaper = false;
                        pipe.enhancer.transient_attack_db = 0.0;
                    }
                }
                9 => {
                    // Dynamic De-Harshing & De-Esser
                    pipe.enhancer.deharsh_enabled = !pipe.enhancer.deharsh_enabled;
                    pipe.enhancer.deesser_enabled = pipe.enhancer.deharsh_enabled;
                    pipe.enhancer.rebuild_filters();
                }
                10 => {
                    // Dual-Stage Bus Compressor
                    if !pipe.enhancer.comp_enabled {
                        pipe.enhancer.comp_enabled = true;
                        pipe.enhancer.comp_opto_drive = 0.35;
                        pipe.enhancer.comp_vca_drive = 0.0;
                    } else if pipe.enhancer.comp_vca_drive < 0.01 {
                        pipe.enhancer.comp_vca_drive = 0.40;
                    } else {
                        pipe.enhancer.comp_enabled = false;
                        pipe.enhancer.comp_opto_drive = 0.0;
                        pipe.enhancer.comp_vca_drive = 0.0;
                    }
                }
                11 => {
                    // Boundary Guard Filters
                    pipe.enhancer.subsonic_filter = !pipe.enhancer.subsonic_filter;
                    pipe.enhancer.ultrasonic_filter = pipe.enhancer.subsonic_filter;
                    pipe.enhancer.rebuild_filters();
                }
                12 => {
                    // Sample-Peak Brickwall Limiter
                    pipe.limiter.enabled = !pipe.limiter.enabled;
                }
                13 => {
                    // Fletcher-Munson Dynamic Loudness Contour (ISO 226)
                    pipe.enhancer.loudness_contour = !pipe.enhancer.loudness_contour;
                    pipe.enhancer.rebuild_filters();
                }
                14 => {
                    // Mid/Side Spatial Matrix & Air
                    pipe.enhancer.ms_matrix_enabled = !pipe.enhancer.ms_matrix_enabled;
                    if pipe.enhancer.ms_matrix_enabled && pipe.enhancer.side_air_db < 0.1 {
                        pipe.enhancer.side_air_db = 1.5;
                    }
                }
                15 => {
                    // Pultec Low-End Transformer Boost
                    if !pipe.enhancer.pultec_enabled {
                        pipe.enhancer.pultec_enabled = true;
                        pipe.enhancer.pultec_low_boost = 1.5;
                    } else if pipe.enhancer.pultec_low_boost < 4.0 {
                        let step = if forward { 1.0 } else { -1.0 };
                        pipe.enhancer.pultec_low_boost =
                            (pipe.enhancer.pultec_low_boost + step).clamp(0.0, 5.0);
                    } else {
                        pipe.enhancer.pultec_low_boost = 0.0;
                    }
                    pipe.enhancer.rebuild_filters();
                }
                18 => {
                    // Footstep & Ability Radar EQ
                    pipe.enhancer.radar_eq = !pipe.enhancer.radar_eq;
                    pipe.enhancer.rebuild_filters();
                    status_msg = Some(if pipe.enhancer.radar_eq {
                        "Esports Radar EQ: ON (+4.5dB footsteps/reloads/spells, 45Hz sub rumble cut)."
                    } else {
                        "Esports Radar EQ: OFF."
                    });
                }
                19 => {
                    // Explosive Spike Ear Shield
                    pipe.enhancer.spike_shield = !pipe.enhancer.spike_shield;
                    status_msg = Some(if pipe.enhancer.spike_shield {
                        "Explosive Spike Ear Shield: ON (-6dB instantaneous soft-knee burst clamp)."
                    } else {
                        "Explosive Spike Ear Shield: OFF."
                    });
                }
                _ => {}
            }
        }
        self.streamer.publish_pipeline_params();
        if let Some(msg) = status_msg {
            self.set_status(msg);
        }
    }

    /// Sets a continuous Sound Enhancer slider directly from a 0.0..=1.0 click ratio.
    /// Returns `true` if the control is a continuous slider (and was updated), `false` for toggles/pills.
    pub(super) fn set_mastering_slider_ratio(&mut self, ctrl_idx: usize, ratio: f32) -> bool {
        let r = ratio.clamp(0.0, 1.0);
        let updated = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            match ctrl_idx {
                0 => {
                    // Room Width: 50%..200% snapped to 10%
                    let raw = 0.5 + r * 1.5;
                    pipe.enhancer.spatial_width = ((raw * 10.0).round() / 10.0).clamp(0.5, 2.0);
                    true
                }
                1 => {
                    // Warmth: 0.0..0.6 snapped to 0.05
                    let raw = r * 0.6;
                    pipe.enhancer.tube_warmth = ((raw * 20.0).round() / 20.0).clamp(0.0, 0.6);
                    true
                }
                2 => {
                    // Crispness: 0.0..6.0 dB snapped to 0.5 dB
                    let raw = r * 6.0;
                    pipe.enhancer.air_clarity_db = ((raw * 2.0).round() / 2.0).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                    true
                }
                3 => {
                    // Deep Bass: 0.0..6.0 dB snapped to 0.5 dB
                    let raw = r * 6.0;
                    pipe.enhancer.bass_punch_db = ((raw * 2.0).round() / 2.0).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                    true
                }
                8 => {
                    // Punch & Impact: 0.0..3.5 dB snapped to 0.5 dB
                    let raw = r * 3.5;
                    let val = ((raw * 2.0).round() / 2.0).clamp(0.0, 3.5);
                    pipe.enhancer.transient_shaper = val > 0.05;
                    pipe.enhancer.transient_attack_db = val;
                    true
                }
                15 => {
                    // Full Bass Body: 0.0..5.0 dB snapped to 0.5 dB
                    let raw = r * 5.0;
                    let val = ((raw * 2.0).round() / 2.0).clamp(0.0, 5.0);
                    pipe.enhancer.pultec_low_boost = val;
                    if val > 0.05 {
                        pipe.enhancer.pultec_enabled = true;
                    }
                    pipe.enhancer.rebuild_filters();
                    true
                }
                _ => false,
            }
        } else {
            false
        };
        if updated {
            self.streamer.publish_pipeline_params();
        }
        updated
    }
}
