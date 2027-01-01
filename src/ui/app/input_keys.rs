//! Keyboard event routing, modal dispatch, and EQ/enhancer key controls.

use super::actions::AppAction;
use super::App;
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::preset_modal::PresetModalState;
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::sync::atomic::Ordering;

mod controls;
mod dialogs;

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

        if self.layout_modal.is_none() {
            self.downloader.cancel_auto_open();
        }
        if let Some(outcome) = self.handle_dialog_key(key).await {
            return outcome;
        }

        // Global Ctrl+U hotkey: open pending update popup or check for updates now
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && (key.code == KeyCode::Char('u') || key.code == KeyCode::Char('U'))
        {
            self.dispatch_action(AppAction::OpenUpdateModal);
            return KeyOutcome::Continue;
        }

        if let Some(outcome) = self.handle_downloader_overlay_key(key) {
            return outcome;
        }

        // 2c. If StreamingHub is active and user presses Ctrl+V, paste directly from clipboard
        if self.active_mode == WorkstationMode::StreamingHub
            && key.modifiers.contains(KeyModifiers::CONTROL)
            && (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V'))
        {
            self.streaming_hub.paste_from_clipboard();
            return KeyOutcome::Continue;
        }

        if let Some(outcome) = self.handle_workspace_dialog_key(key).await {
            return outcome;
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
            KeyCode::Char('\\') if !self.is_capturing_text_input() => {
                self.dispatch_action(AppAction::OpenSettings);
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
                    && self.active_tab == 2
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.dispatch_action(AppAction::OpenAudioSettings);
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
                    && self.active_tab == 2
                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.dispatch_action(AppAction::OpenAudioDiagnostics);
                return KeyOutcome::Continue;
            }
            KeyCode::Char('d')
                if self.active_mode == WorkstationMode::SystemEq
                    && self.active_tab != 2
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
                let count = self.streamer.engine_snapshot().available_outputs.len();
                if changed {
                    self.set_status(&format!(
                        "Rescanned hardware bus -> Active Output switched to [{}]",
                        dev
                    ));
                } else {
                    self.set_status(&format!(
                        "Hardware bus rescanned: [{}] active ({} outputs detected)",
                        dev, count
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
                let snap = self.streamer.engine_snapshot();
                if matches!(snap.phase, crate::dsp::streamer::EnginePhase::Unavailable) {
                    self.dispatch_action(AppAction::RecoverAudio);
                } else if snap.is_capture_fallback() {
                    self.dispatch_action(AppAction::RetryCapture);
                } else {
                    self.streamer.force_resync();
                    self.set_status(
                        "Software buffer re-synced cleanly (hardware stream untouched).",
                    );
                }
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
}
