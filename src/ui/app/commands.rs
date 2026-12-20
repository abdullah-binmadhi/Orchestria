//! Slash command bar execution and right-click context menu action dispatch.

use crossterm::event::KeyCode;

use crate::ui::context_menu::{copy_to_clipboard, open_folder_in_file_manager, ContextAction};
use crate::ui::downloader::{DownloaderState, DownloaderTab};
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::preset_modal::PresetModalState;

use super::App;

impl App {
    pub fn execute_command(&mut self, cmd: &str) {
        let trimmed = cmd.trim().trim_start_matches(':');
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        if parts.is_empty() {
            return;
        }
        let command = parts[0].to_lowercase();
        match command.as_str() {
            "mic" | "syseq" | "soundengine" => {
                let sub = parts.get(1).map(|s| *s).unwrap_or("toggle");
                match sub {
                    "on" | "enable" | "1" => {
                        let (_, msg) = self.streamer.set_input_capture_user(true);
                        self.set_status(&msg);
                    }
                    "off" | "disable" | "0" => {
                        let (_, msg) = self.streamer.set_input_capture_user(false);
                        self.set_status(&msg);
                    }
                    "status" => {
                        let st = if self.streamer.is_input_capture_enabled() { "ON" } else { "OFF" };
                        self.set_status(&format!("Microphone isolation: [{}] (Loopback sound engine always active)", st));
                    }
                    _ => {
                        let (_, msg) = self.streamer.toggle_input_capture();
                        self.set_status(&msg);
                    }
                }
            }
            "game" | "gaming" => {
                let sub = parts.get(1).map(|s| *s).unwrap_or("toggle");
                match sub {
                    "on" | "enable" | "1" => {
                        let (_, msg) = self.streamer.set_game_mode(true);
                        self.set_status(&msg);
                    }
                    "off" | "disable" | "0" => {
                        let (_, msg) = self.streamer.set_game_mode(false);
                        self.set_status(&msg);
                    }
                    "status" => {
                        let st = if self.streamer.is_game_mode_enabled() { "ON (512 frames / 10.6ms cushion)" } else { "OFF (Audiophile Sinc)" };
                        self.set_status(&format!("Low-Latency Game Mode: [{}]", st));
                    }
                    _ => {
                        let (_, msg) = self.streamer.toggle_game_mode();
                        self.set_status(&msg);
                    }
                }
            }
            "dac" | "mimic" | "flavor" => {
                let sub = parts.get(1).map(|s| *s).unwrap_or("cycle");
                match sub {
                    "cycle" | "next" => {
                        let new_flavor = self.streamer.cycle_dac_flavor();
                        self.set_status(&format!("DAC Mimicker switched to: {}", new_flavor.label()));
                    }
                    "prev" | "back" => {
                        let new_flavor = self.streamer.cycle_dac_flavor_reverse();
                        self.set_status(&format!("DAC Mimicker switched to: {}", new_flavor.label()));
                    }
                    "status" | "current" => {
                        let cur = self.streamer.current_dac_flavor();
                        self.set_status(&format!("Active DAC Mimicker: {} - {}", cur.label(), cur.description()));
                    }
                    "list" | "all" => {
                        self.set_status("Flavors: :dac oem | :dac ifi | :dac ibasso | :dac chord | :dac schiit | :dac cycle");
                    }
                    flavor_str => {
                        if let Some(flavor) = crate::dsp::enhancer::DacHardwareFlavor::from_str_loose(flavor_str) {
                            self.streamer.set_dac_flavor(flavor);
                            self.set_status(&format!("DAC Mimicker: {} ({})", flavor.label(), flavor.short_label()));
                        } else {
                            self.set_status(&format!("Unknown DAC flavor: '{}'. Use :dac list for available models.", flavor_str));
                        }
                    }
                }
            }
            "slsk-diag" | "slskdiag" => {
                let summary = crate::harvest::soulseek::SoulseekOrchestrator::global()
                    .diagnostic_summary();
                self.set_status(&summary);
            }
            "slsk-engine" | "slskengine" => {
                let orch = crate::harvest::soulseek::SoulseekOrchestrator::global();
                if let Some(arg) = parts.get(1) {
                    if let Some(pref) = crate::harvest::soulseek::EnginePreference::parse(arg) {
                        orch.set_engine_preference(pref);
                        self.set_status(&format!(
                            "Soulseek engine preference set to '{}' (active: {}). Reconnect via [A] or [F5] to apply.",
                            pref,
                            orch.active_backend_kind()
                        ));
                    } else {
                        self.set_status(
                            "Usage: :slsk-engine auto|native|slskd",
                        );
                    }
                } else {
                    self.set_status(&format!(
                        "Soulseek engine preference: {} | Active: {} | Sharing: {}",
                        orch.engine_preference(),
                        orch.active_backend_kind(),
                        orch.share_policy().ui_label()
                    ));
                }
            }
            "chip" | "hardware" | "codec" => {
                let sub = parts.get(1).map(|s| *s).unwrap_or("status");
                match sub {
                    "rescan" | "reload" | "detect" => {
                        let active_dev = self.streamer.selected_output_name.as_deref();
                        let updated = crate::dsp::hardware_detect::HardwareChipProfile::detect(active_dev);
                        self.streamer.update_chip_profile(updated.clone());
                        self.set_status(&format!("Hardware Rescanned: {}", updated.summary_line()));
                    }
                    _ => {
                        let prof = self.streamer.hardware_chip_profile();
                        self.set_status(&format!("Audio Hardware: {}", prof.summary_line()));
                    }
                }
            }
            "gear" | "transducer" => {
                let sub = parts.get(1).map(|s| *s).unwrap_or("status");
                match sub {
                    "speaker" | "speakers" | "laptop" | "builtin" => {
                        let prof = crate::autoeq::storage::load_gear_for_transducer(
                            crate::dsp::hardware_detect::TransducerType::BuiltinSpeakers,
                            false,
                        ).unwrap_or_else(|| crate::dsp::enhancer::AcousticGearProfile::default_builtin_speakers("MacBook Air"));
                        self.gear_profile = prof;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                        self.set_status(&format!("Acoustic Gear Profile set to: [{}]", self.gear_profile.name));
                    }
                    "bookshelf" | "monitor" | "monitors" | "desktop" => {
                        let prof = crate::autoeq::storage::load_gear_for_transducer(
                            crate::dsp::hardware_detect::TransducerType::UsbDacLineOut,
                            true,
                        ).unwrap_or_else(crate::dsp::enhancer::AcousticGearProfile::default_bookshelf_speakers);
                        self.gear_profile = prof;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                        self.set_status(&format!("Acoustic Gear Profile set to: [{}]", self.gear_profile.name));
                    }
                    "headphone" | "headphones" | "iem" | "kato" => {
                        let prof = crate::autoeq::storage::load_gear_for_transducer(
                            crate::dsp::hardware_detect::TransducerType::HeadphoneJack3_5mm,
                            false,
                        ).unwrap_or_default();
                        self.gear_profile = prof;
                        self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                        self.set_status(&format!("Acoustic Gear Profile set to: [{}]", self.gear_profile.name));
                    }
                    "sync" | "detect" | "auto" => {
                        self.sync_active_transducer_gear();
                        self.set_status(&format!("Acoustic Gear auto-synced to active transducer: [{}]", self.gear_profile.name));
                    }
                    _ => {
                        self.set_status(&format!(
                            "Active Gear: \"{}\" [Form: {}] [Amp: {}]. Options: :gear [speaker|headphone|bookshelf|sync]",
                            self.gear_profile.name,
                            self.gear_profile.form_factor_label(),
                            self.gear_profile.source_amp_label()
                        ));
                    }
                }
            }
            "q" | "quit" | "exit" => {
                self.quit_requested = true;
            }
            "help" => {
                self.set_status("Commands: :save <name>  :gear [speaker|headphone|bookshelf|sync]  :dac [oem|ifi|ibasso|chord|schiit|cycle]  :chip [status|rescan]  :mic [on|off|toggle]  :bypass  :resync  :q");
            }
            "save" => {
                if let Some(name) = parts.get(1) {
                    self.save_active_settings_as_preset(name);
                } else {
                    self.set_status("Usage: :save <preset_name>");
                }
            }
            "bypass" => {
                let new_st = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                    pipe.bypass = !pipe.bypass;
                    Some(pipe.bypass)
                } else {
                    None
                };
                if let Some(bp) = new_st {
                    self.streamer.publish_pipeline_params();
                    let st = if bp { "ON" } else { "OFF" };
                    self.set_status(&format!("Bypass mode: {}", st));
                }
            }
            "resync" => {
                self.streamer.force_resync();
                self.set_status("Pure Rust Master Clock PLL forced re-sync");
            }
            "setup" | "doctor" | "install" | "wizard" => {
                self.setup_modal.open();
                self.set_status("Opened System Setup & Dependency Health Wizard.");
            }
            "update" | "upgrade" => {
                self.setup_modal.open();
                self.setup_modal.start_self_update();
                let _ = self.update_modal.open_or_check_now();
                self.set_status("Checking for latest release and initiating self-update...");
            }
            "rollback" => {
                match crate::harvest::updater::apply_rollback() {
                    Ok(path) => {
                        self.set_status(&format!(
                            "Restored previous Orchestria build at {}. Restart Orchestria to use it.",
                            path.display()
                        ));
                    }
                    Err(e) => {
                        self.set_status(&format!("Rollback notice: {}", e));
                    }
                }
            }
            unknown => {
                self.set_status(&format!("Unknown command: :{}. Type :help for commands.", unknown));
            }
        }
    }


    pub fn execute_context_action(&mut self, action: ContextAction) -> bool {
        match action {
            // Release Picker (Picture 1)
            ContextAction::ReleaseDownloadTrack => {
                self.downloader.picker.download_entire_album = false;
                self.downloader.confirm_lossless_selection();
            }
            ContextAction::ReleaseDownloadAlbum => {
                self.downloader.picker.download_entire_album = true;
                self.downloader.confirm_lossless_selection();
            }
            ContextAction::ReleaseCheckQuality => {
                self.downloader.handle_key(KeyCode::Char('v'));
            }
            ContextAction::ReleaseFastWebDownload => {
                self.downloader.trigger_direct_cdn_ingest();
            }
            ContextAction::ReleaseCopyFileName => {
                if let Some((filename, _)) = self.downloader.selected_lossless_info() {
                    let clean = filename.replace('\\', "/");
                    let leaf = clean.rsplit_once('/').map(|(_, f)| f).unwrap_or(&clean);
                    match copy_to_clipboard(leaf) {
                        Ok(()) => self.set_status(&format!("Copied file name: {}", leaf)),
                        Err(e) => self.set_status(&e),
                    }
                }
            }
            ContextAction::ReleaseCopyFullPath => {
                if let Some((filename, _)) = self.downloader.selected_lossless_info() {
                    match copy_to_clipboard(&filename) {
                        Ok(()) => self.set_status("Copied full file path to clipboard."),
                        Err(e) => self.set_status(&e),
                    }
                }
            }
            ContextAction::ReleaseCopyPeerUsername => {
                if let Some((_, username)) = self.downloader.selected_lossless_info() {
                    match copy_to_clipboard(&username) {
                        Ok(()) => self.set_status(&format!("Copied peer username: @{}", username)),
                        Err(e) => self.set_status(&e),
                    }
                }
            }
            ContextAction::ReleaseBlockPeer => {
                if let Some(peer) = self.downloader.block_selected_lossless_peer() {
                    self.set_status(&format!("Blocked peer @{} and hid their files.", peer));
                }
            }
            ContextAction::ReleaseCycleSort => {
                self.downloader.handle_key(KeyCode::Char('s'));
            }
            ContextAction::ReleaseFilter => {
                self.downloader.picker.is_filtering = true;
            }
            ContextAction::ReleaseEditSearch => {
                self.downloader.handle_key(KeyCode::F(2));
            }

            // Download Queue (Picture 2)
            ContextAction::JobPlayTrack(idx) => {
                if idx < self.downloader.queue.jobs.len() {
                    self.downloader.queue.selected_idx = idx;
                    self.downloader.queue.list_state.select(Some(idx));
                    self.downloader.active_tab = DownloaderTab::Visuals;
                    self.downloader.load_selected_track_into_player();
                }
            }
            ContextAction::JobOpenReleasePicker(idx) => {
                if !self.downloader.open_picker_for_job(idx) {
                    if let Some(job) = self.downloader.queue.jobs.get(idx) {
                        let name = job.display_name.clone();
                        self.downloader.open_search_modal_with_text(&name);
                        self.set_status("No cached picker list — opened Search & Download for this track.");
                    }
                }
            }
            ContextAction::JobEnhanceQuality(idx) => {
                if idx < self.downloader.queue.jobs.len() {
                    self.downloader.queue.selected_idx = idx;
                    self.downloader.queue.list_state.select(Some(idx));
                    self.downloader.trigger_enhancement();
                }
            }
            ContextAction::JobSearchSameTrackAgain(idx) => {
                if let Some(job) = self.downloader.queue.jobs.get(idx) {
                    let query = job.display_name.clone();
                    self.downloader.open_search_modal_with_text(&query);
                }
            }
            ContextAction::JobCopyTrackTitle(idx) => {
                if let Some(job) = self.downloader.queue.jobs.get(idx) {
                    let name = job.display_name.clone();
                    match copy_to_clipboard(&name) {
                        Ok(()) => self.set_status(&format!("Copied: {}", name)),
                        Err(e) => self.set_status(&e),
                    }
                }
            }
            ContextAction::JobOpenDownloadsFolder | ContextAction::OpenDownloadsFolder => {
                let dir = DownloaderState::downloads_directory();
                match open_folder_in_file_manager(&dir) {
                    Ok(()) => self.set_status(&format!("Opened {}", dir.display())),
                    Err(e) => self.set_status(&e),
                }
            }
            ContextAction::JobRemoveFromQueue(idx) => {
                self.downloader.delete_job_at(idx);
                self.set_status("Removed track from queue.");
            }

            // Downloader Canvas
            ContextAction::OpenSearchModal => {
                self.active_mode = WorkstationMode::Downloader;
                self.downloader.open_search_modal();
            }
            ContextAction::OpenSoulseekAccount => {
                self.nicotine_modal.open_accounts();
                self.set_status("Opened Soulseek Account & Sharing settings.");
            }
            ContextAction::ReconnectSoulseek => {
                self.downloader.trigger_soulseek_reconnect();
                self.set_status("Reconnecting to Soulseek...");
            }

            // System EQ & Sound
            ContextAction::ToggleSystemEq => {
                let (_, msg) = self.streamer.toggle_input_capture();
                self.set_status(&msg);
            }
            ContextAction::SwitchDac => {
                let new_flavor = self.streamer.cycle_dac_flavor();
                self.set_status(&format!("DAC Sound: {}", new_flavor.label()));
            }
            ContextAction::ToggleGameMode => {
                let (_, msg) = self.streamer.toggle_game_mode();
                self.set_status(&msg);
            }
            ContextAction::ToggleTestSound => {
                let active = self.streamer.toggle_test_tone();
                self.set_status(if active { "Test sound ON." } else { "Test sound OFF." });
            }
            ContextAction::SavePreset => {
                self.preset_modal = PresetModalState::new_save_current();
            }
            ContextAction::ResetEq => {
                self.reset_all_settings();
            }

            // Hearing Safety
            ContextAction::OpenHearingSafety => {
                self.hearing_modal.open();
                self.set_status("Opened Hearing Safety & Gear Calibration.");
            }
            ContextAction::LowerVolumeToSafe => {
                let msg = self.lower_volume_to_safe_limit();
                self.set_status(&msg);
            }
            ContextAction::ToggleHearingDigitalView => {
                let digital = self.hearing_safety.toggle_digital_view();
                self.set_status(if digital {
                    "Switched Live Sound Level to Digital dB view."
                } else {
                    "Switched Live Sound Level to Hearing Safety view."
                });
            }

            // Visuals Studio
            ContextAction::VisualsOpenPicker(idx) => {
                self.visuals.open_picker_visuals(idx);
            }
            ContextAction::VisualsNextMode(idx) => {
                self.visuals.focus_tile(idx);
                self.visuals.cycle_mode();
                self.set_status(&format!(
                    "Tile {}: {}",
                    idx + 1,
                    self.visuals.tiles[idx].visual.short_label()
                ));
            }
            ContextAction::VisualsPrevMode(idx) => {
                self.visuals.focus_tile(idx);
                self.visuals.cycle_mode_prev();
                self.set_status(&format!(
                    "Tile {}: {}",
                    idx + 1,
                    self.visuals.tiles[idx].visual.short_label()
                ));
            }
            ContextAction::VisualsOpenLayoutPicker => {
                self.visuals.open_picker_layouts();
            }
            ContextAction::VisualsCycleLayout => {
                self.visuals.cycle_layout();
                self.set_status(&format!("Layout: {}", self.visuals.layout.label()));
            }
            ContextAction::VisualsToggleZoom(idx) => {
                self.visuals.focus_tile(idx);
                self.visuals.toggle_zoom();
            }
            ContextAction::VisualsResetDefaults => {
                self.visuals.reset_defaults();
                self.set_status("Reset Visuals Studio to Neon Stage showcase.");
            }

            // Streaming Hub
            ContextAction::StreamingPlayTrack(idx) => {
                if idx < self.streaming_hub.queue.len() {
                    self.streaming_hub.selected_idx = idx;
                    self.streaming_hub.handle_key(KeyCode::Enter);
                }
            }
            ContextAction::StreamingTogglePause => {
                self.streaming_hub.handle_key(KeyCode::Char(' '));
            }
            ContextAction::StreamingNextTrack => {
                self.streaming_hub.handle_key(KeyCode::Char('n'));
            }
            ContextAction::StreamingPrevTrack => {
                self.streaming_hub.handle_key(KeyCode::Char('p'));
            }
            ContextAction::StreamingToggleShuffle => {
                self.streaming_hub.handle_key(KeyCode::Char('z'));
            }
            ContextAction::StreamingToggleLoop => {
                self.streaming_hub.handle_key(KeyCode::Char('r'));
            }
            ContextAction::StreamingOpenSearch => {
                self.streaming_hub.handle_key(KeyCode::Char('s'));
            }
            ContextAction::StreamingOpenAccounts => {
                self.streaming_hub.handle_key(KeyCode::Char('l'));
            }
            ContextAction::StreamingRemoveTrack(idx) => {
                if idx < self.streaming_hub.queue.len() {
                    self.streaming_hub.selected_idx = idx;
                    self.streaming_hub.handle_key(KeyCode::Char('d'));
                }
            }

            // Shared / Global
            ContextAction::SwitchWorkspace => {
                self.mode_modal.toggle();
            }
            ContextAction::CycleTheme => {
                self.theme.cycle();
                self.set_status(&format!("Theme: {}", self.theme.name));
            }
            ContextAction::OpenKeybinds => {
                let cat = self.active_keybinds_category();
                self.keybinds_modal.open(cat);
            }
        }
        false
    }
}
