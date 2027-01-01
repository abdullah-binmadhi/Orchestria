//! Unified Settings popup snapshot builder, live action dispatcher, and persistence wiring.

use crate::dsp::servo::ResamplingMode;
use crate::dsp::streamer::buffering::{scaled_ladder, BufferingMode, BufferingPreference};
use crate::harvest::library_sync::{
    DividerPlatformPriority, LinkedAccountsConfig, PlatformColorMode, TrackSortMode,
};
use crate::harvest::soulseek::EnginePreference;
use crate::harvest::updater::AutoUpdateMode;
use crate::queue::LoopMode;
use crate::ui::context_menu::open_folder_in_file_manager;
use crate::ui::downloader::DownloaderState;
use crate::ui::mode_modal::WorkstationMode;
use crate::ui::settings_modal::{SettingsAction, SettingsModal, SettingsSnapshot};
use crate::ui::streaming_hub::NowPlayingVizMode;

use super::actions::AppAction;
use super::render_header::friendly_device_name;
use super::App;

const ALL_SORT_MODES: [TrackSortMode; 9] = [
    TrackSortMode::LatestAdded,
    TrackSortMode::OldestAdded,
    TrackSortMode::TitleAZ,
    TrackSortMode::TitleZA,
    TrackSortMode::ArtistAZ,
    TrackSortMode::ArtistZA,
    TrackSortMode::DurationShortest,
    TrackSortMode::DurationLongest,
    TrackSortMode::PlatformDividers,
];

const ALL_LEAD_PLATFORMS: [DividerPlatformPriority; 3] = [
    DividerPlatformPriority::SpotifyFirst,
    DividerPlatformPriority::AppleMusicFirst,
    DividerPlatformPriority::YouTubeFirst,
];

const ALL_COLOR_MODES: [PlatformColorMode; 3] = [
    PlatformColorMode::None,
    PlatformColorMode::Accent,
    PlatformColorMode::Full,
];

const ALL_VIZ_MODES: [NowPlayingVizMode; 3] = [
    NowPlayingVizMode::Wave,
    NowPlayingVizMode::Bars,
    NowPlayingVizMode::Mirror,
];

const ALL_LOOP_MODES: [LoopMode; 3] = [LoopMode::Off, LoopMode::All, LoopMode::Single];

const ALL_UPDATE_MODES: [AutoUpdateMode; 3] = [
    AutoUpdateMode::AutoInstall,
    AutoUpdateMode::Notify,
    AutoUpdateMode::Disabled,
];

const ALL_SLSK_ENGINES: [EnginePreference; 3] = [
    EnginePreference::Auto,
    EnginePreference::Native,
    EnginePreference::Slskd,
];

fn step_slice<T: Copy + PartialEq>(items: &[T], current: T, forward: bool) -> T {
    let idx = items.iter().position(|&x| x == current).unwrap_or(0);
    if forward {
        items[(idx + 1) % items.len()]
    } else {
        items[(idx + items.len() - 1) % items.len()]
    }
}

impl App {
    /// Opens (or toggles closed) the unified Settings popup on the current workstation's subtab.
    pub fn open_settings(&mut self) {
        if self.settings_modal.is_some() {
            self.settings_modal = None;
            return;
        }
        self.clear_workspace_text_edit_flags();
        self.mode_modal.is_open = false;
        self.settings_modal = Some(SettingsModal::open_for_workstation(self.active_mode));
    }

    /// Synchronizes app-level settings into `self.app_settings` and writes atomically to disk.
    pub(super) fn persist_app_settings(&mut self) {
        let data = self.app_settings.data_mut();
        data.theme = self.theme.kind;
        data.download_policy = self.downloader.selected_policy;
        data.mp3_quality = self.downloader.selected_quality;
        data.download_lyrics = self.downloader.download_lyrics;
        data.stream_viz_mode = self.streaming_hub.viz_mode;
        if let Err(err) = self.app_settings.save() {
            self.set_status(&err);
        }
    }

    /// Builds a zero-blocking immutable snapshot of current settings for rendering/input.
    pub(super) fn build_settings_snapshot(&self) -> SettingsSnapshot {
        let eng = self.streamer.engine_snapshot();
        let target = self.live_target();
        let layout_pref = self.layout_settings.resolve(target);
        let active_layout_summary = format!("{}: {:?}", target.label(), layout_pref.preset);

        let setup_summary = if self.setup_modal.ytdlp_info.is_installed
            && self.setup_modal.ffmpeg_info.is_installed
        {
            "Sound & Helpers Ready".to_string()
        } else {
            "Setup Check Available".to_string()
        };

        let orch = crate::harvest::soulseek::SoulseekOrchestrator::global();
        let soulseek_engine = orch.engine_preference();
        let share_label = orch.share_policy().ui_label();
        let soulseek_status = match &self.downloader.active_soulseek_user {
            Some(user) => format!("@{} · {}", user, share_label),
            None => format!("Not signed in · {}", share_label),
        };

        let downloads_dir_display = abbreviate_home_path(&DownloaderState::downloads_directory());

        SettingsSnapshot {
            theme_name: self.theme.name,
            active_layout_summary,
            auto_update_mode: self.update_modal.auto_update_mode,
            current_version: env!("CARGO_PKG_VERSION"),
            setup_summary,
            system_capture_enabled: self.streamer.is_input_capture_enabled(),
            output_auto_pick: !self.streamer.user_pinned_output,
            active_output_name: friendly_device_name(&self.active_routing_device_name()),
            buffering_mode: eng.policy.mode,
            buffering_preference: eng.policy.preference,
            manual_frames: eng.policy.manual_frames,
            input_sample_rate: eng.input_sample_rate,
            resampling_mode: eng.policy.resampling,
            effective_latency_ms: eng.effective_ms,
            game_mode_enabled: self.streamer.is_game_mode_enabled(),
            dac_flavor_label: self.streamer.current_dac_flavor().label(),
            hearing_safe_limit_db: self.hearing_safety.config.safe_limit_db,
            gear_profile_name: self.gear_profile.name.clone(),
            download_policy: self.downloader.selected_policy,
            mp3_quality: self.downloader.selected_quality,
            download_lyrics: self.downloader.download_lyrics,
            soulseek_engine,
            soulseek_status,
            timeline_style: self.downloader.editor.timeline_style,
            downloads_dir_display,
            stream_sort_mode: self.streaming_hub.sort_mode,
            stream_lead_platform: self.streaming_hub.divider_platform_priority,
            stream_color_mode: self.streaming_hub.platform_color_mode,
            stream_viz_mode: self.streaming_hub.viz_mode,
            stream_shuffle: self.streaming_hub.shuffle,
            stream_loop_mode: self.streaming_hub.loop_mode,
            stream_paste_mode: self.streaming_hub.account_modal.playlist_paste_mode,
        }
    }

    /// Executes an immediate live action emitted by [`SettingsModal`].
    pub(super) fn handle_settings_action(&mut self, action: SettingsAction) {
        let mut notice: Option<String> = None;

        match action {
            SettingsAction::None => return,
            SettingsAction::Close => {
                self.settings_modal = None;
                return;
            }

            // ── 1. General ──────────────────────────────────────────────────────
            SettingsAction::CycleTheme { forward } => {
                self.dispatch_action(AppAction::CycleTheme { forward });
                notice = Some(format!("Theme: {} (saved)", self.theme.name));
            }
            SettingsAction::OpenLayoutEditor => {
                self.open_layout();
            }
            SettingsAction::CycleAutoUpdateMode { forward } => {
                let next = step_slice(
                    &ALL_UPDATE_MODES,
                    self.update_modal.auto_update_mode,
                    forward,
                );
                self.update_modal.auto_update_mode = next;
                #[cfg(not(test))]
                crate::harvest::updater::save_auto_update_mode(next);
                let msg = format!(
                    "Automatic updates: {} ({})",
                    next.label(),
                    next.description()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::OpenUpdateModal => {
                self.dispatch_action(AppAction::OpenUpdateModal);
            }
            SettingsAction::OpenSetupWizard => {
                self.dispatch_action(AppAction::OpenSetupModal);
            }
            SettingsAction::OpenKeybinds => {
                let cat = self.active_keybinds_category();
                self.keybinds_modal.open(cat);
            }
            SettingsAction::ConfirmResetAllSettings => {
                self.reset_all_settings();
                notice = Some("Restored EQ, mastering suite, and buffering defaults.".to_string());
            }

            // ── 2. EQ & Sound ───────────────────────────────────────────────────
            SettingsAction::ToggleSystemAudioMode => {
                let (_, msg) = self.streamer.toggle_input_capture();
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::ToggleOutputAutoPick => {
                if self.streamer.user_pinned_output {
                    let (dev, _) = self.streamer.rescan_output_devices(true);
                    self.routing_device_cache = None;
                    self.sync_active_transducer_gear();
                    let msg = format!("Auto-Pick Best ON -> {}", dev);
                    self.set_status(&msg);
                    notice = Some(msg);
                } else {
                    self.streamer.user_pinned_output = true;
                    let msg = "Auto-Pick Best OFF (Current output pinned).".to_string();
                    self.set_status(&msg);
                    notice = Some(msg);
                }
            }
            SettingsAction::CycleOutputDevice => {
                let dev = self.streamer.cycle_output_device();
                self.routing_device_cache = None;
                self.sync_active_transducer_gear();
                let msg = format!("Output switched to: {}", friendly_device_name(&dev));
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::RefreshOutputs => {
                let (dev, _) = self.streamer.rescan_output_devices(false);
                self.routing_device_cache = None;
                self.sync_active_transducer_gear();
                let msg = format!(
                    "Refreshed audio outputs (Active: {}).",
                    friendly_device_name(&dev)
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::ToggleBufferingMode => {
                let mut policy = self.streamer.engine_snapshot().policy;
                policy.mode = match policy.mode {
                    BufferingMode::Automatic => BufferingMode::Manual,
                    BufferingMode::Manual => BufferingMode::Automatic,
                };
                match self.streamer.apply_buffering_policy(policy, true) {
                    Ok((_, msg)) => {
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                    Err(err) => {
                        let msg = format!("Buffering update error: {}", err);
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                }
            }
            SettingsAction::StepBufferingTarget { forward } => {
                let snap = self.streamer.engine_snapshot();
                let mut policy = snap.policy;
                match policy.mode {
                    BufferingMode::Automatic => {
                        policy.preference =
                            step_slice(&BufferingPreference::ALL, policy.preference, forward);
                    }
                    BufferingMode::Manual => {
                        let mut steps = scaled_ladder(snap.input_sample_rate, 32_768);
                        if steps.is_empty() {
                            steps = vec![256, 512, 1024, 2048, 4096];
                        }
                        let cur_idx = steps
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, &f)| f.abs_diff(policy.manual_frames))
                            .map(|(i, _)| i)
                            .unwrap_or(0);
                        let next_idx = if forward {
                            (cur_idx + 1).min(steps.len() - 1)
                        } else {
                            cur_idx.saturating_sub(1)
                        };
                        policy.manual_frames = steps[next_idx];
                    }
                }
                match self.streamer.apply_buffering_policy(policy, true) {
                    Ok((_, msg)) => {
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                    Err(err) => {
                        let msg = format!("Buffering update error: {}", err);
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                }
            }
            SettingsAction::ToggleResamplingMode => {
                let mut policy = self.streamer.engine_snapshot().policy;
                policy.resampling = match policy.resampling {
                    ResamplingMode::AudiophileSinc => ResamplingMode::FastHermite,
                    ResamplingMode::FastHermite => ResamplingMode::AudiophileSinc,
                };
                match self.streamer.apply_buffering_policy(policy, true) {
                    Ok((_, msg)) => {
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                    Err(err) => {
                        let msg = format!("Resampling update error: {}", err);
                        self.set_status(&msg);
                        notice = Some(msg);
                    }
                }
            }
            SettingsAction::OpenAudioSettings => {
                self.open_audio_settings();
            }
            SettingsAction::OpenAudioDiagnostics => {
                self.open_audio_diagnostics();
            }
            SettingsAction::ToggleGameMode => {
                let (_, msg) = self.streamer.toggle_game_mode();
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleDacFlavor { forward } => {
                self.dispatch_action(AppAction::CycleDacFlavor { forward });
                let cur = self.streamer.current_dac_flavor();
                notice = Some(format!("DAC Mimicker: {}", cur.label()));
            }
            SettingsAction::AdjustHearingSafeLimit(delta) => {
                self.hearing_safety.adjust_safe_limit(delta);
                let msg = format!(
                    "Hearing comfort target set to ~{} dB.",
                    self.hearing_safety.config.safe_limit_db
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::OpenHearingCalibration => {
                self.hearing_modal.open();
            }
            SettingsAction::OpenGearWizard => {
                self.open_new_gear_wizard();
            }
            SettingsAction::AutoSyncGear => {
                self.sync_active_transducer_gear();
                let msg = format!("Acoustic gear synced: {}", self.gear_profile.name);
                self.set_status(&msg);
                notice = Some(msg);
            }

            // ── 3. Downloads ────────────────────────────────────────────────────
            SettingsAction::CycleDownloadPolicy { forward } => {
                self.downloader.selected_policy = if forward {
                    self.downloader.selected_policy.next()
                } else {
                    self.downloader.selected_policy.prev()
                };
                self.persist_app_settings();
                let msg = format!(
                    "Download policy: {} ({})",
                    self.downloader.selected_policy.label(),
                    self.downloader.selected_policy.description()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleMp3Quality { forward } => {
                self.downloader.selected_quality = if forward {
                    self.downloader.selected_quality.next()
                } else {
                    self.downloader.selected_quality.prev()
                };
                self.persist_app_settings();
                let msg = format!(
                    "Web audio format: {}",
                    self.downloader.selected_quality.label()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::ToggleDownloadLyrics => {
                self.downloader.download_lyrics = !self.downloader.download_lyrics;
                self.persist_app_settings();
                let msg = if self.downloader.download_lyrics {
                    "Synced lyrics (.lrc): ON (saved)".to_string()
                } else {
                    "Synced lyrics (.lrc): OFF (saved)".to_string()
                };
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleSoulseekEngine { forward } => {
                let orch = crate::harvest::soulseek::SoulseekOrchestrator::global();
                let next = step_slice(&ALL_SLSK_ENGINES, orch.engine_preference(), forward);
                orch.set_engine_preference(next);
                let msg = format!(
                    "Soulseek engine preference: {} (active: {})",
                    next,
                    orch.active_backend_kind()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::OpenSoulseekAccount => {
                self.nicotine_modal.open_accounts();
            }
            SettingsAction::CycleTimelineStyle { forward } => {
                let style = if forward {
                    self.downloader.editor.next_timeline_style()
                } else {
                    self.downloader.editor.prev_timeline_style()
                };
                let msg = format!("Editor waveform style: {}", style.label());
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::OpenDownloadsFolder => {
                let dir = DownloaderState::downloads_directory();
                let msg = match open_folder_in_file_manager(&dir) {
                    Ok(()) => format!("Opened {}", dir.display()),
                    Err(err) => err,
                };
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::RefreshLibrary => {
                self.downloader
                    .library
                    .scan_directory(&DownloaderState::downloads_directory());
                let msg = format!(
                    "Library refreshed: {} albums, {} songs.",
                    self.downloader.library.albums.len(),
                    self.downloader.library.total_track_count()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }

            // ── 4. Stream ───────────────────────────────────────────────────────
            SettingsAction::CycleStreamSort { forward } => {
                let next = step_slice(&ALL_SORT_MODES, self.streaming_hub.sort_mode, forward);
                self.streaming_hub.apply_sort_mode(next);
                let msg = format!("Stream queue sort: {}", next.label());
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleStreamLeadPlatform { forward } => {
                let next = step_slice(
                    &ALL_LEAD_PLATFORMS,
                    self.streaming_hub.divider_platform_priority,
                    forward,
                );
                self.streaming_hub.divider_platform_priority = next;
                let mut cfg = LinkedAccountsConfig::load();
                cfg.divider_platform_priority = next;
                cfg.save();
                if self.streaming_hub.sort_mode == TrackSortMode::PlatformDividers {
                    self.streaming_hub
                        .apply_sort_mode(TrackSortMode::PlatformDividers);
                }
                let msg = format!("Stream lead platform: {}", next.short_label());
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleStreamColorMode { forward } => {
                let next = step_slice(
                    &ALL_COLOR_MODES,
                    self.streaming_hub.platform_color_mode,
                    forward,
                );
                self.streaming_hub.set_platform_color_mode(next);
                let msg = format!("Platform row colors: {}", next.label());
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleStreamVizMode { forward } => {
                let next = step_slice(&ALL_VIZ_MODES, self.streaming_hub.viz_mode, forward);
                self.streaming_hub.viz_mode = next;
                self.persist_app_settings();
                let msg = format!("Stream visualizer: {} (saved)", next.label());
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::ToggleStreamShuffle => {
                self.streaming_hub.shuffle = !self.streaming_hub.shuffle;
                let msg = if self.streaming_hub.shuffle {
                    "Stream shuffle: ON".to_string()
                } else {
                    "Stream shuffle: OFF".to_string()
                };
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::CycleStreamLoopMode { forward } => {
                let next = step_slice(&ALL_LOOP_MODES, self.streaming_hub.loop_mode, forward);
                self.streaming_hub.loop_mode = next;
                let msg = match next {
                    LoopMode::Off => "Stream repeat: OFF",
                    LoopMode::All => "Stream repeat: Queue",
                    LoopMode::Single => "Stream repeat: Single Track",
                }
                .to_string();
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::ToggleStreamPasteMode => {
                let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                let msg = format!(
                    "Playlist paste mode: {} ({})",
                    mode.short_label(),
                    mode.description()
                );
                self.set_status(&msg);
                notice = Some(msg);
            }
            SettingsAction::OpenStreamAccounts => {
                self.active_mode = WorkstationMode::StreamingHub;
                self.streaming_hub.account_modal.open_for_import();
            }
            SettingsAction::OpenSavedPlaylists => {
                self.active_mode = WorkstationMode::StreamingHub;
                self.streaming_hub.saved_playlists_modal.open();
            }
            SettingsAction::ClearStreamCache => {
                let active_path = self.streaming_hub.active_playback_path.clone();
                if let Some(ref mut modal) = self.settings_modal {
                    modal.spawn_clear_stream_cache(active_path);
                }
                self.set_status("Clearing stream audio cache…");
            }
        }

        if let (Some(msg), Some(ref mut modal)) = (notice, self.settings_modal.as_mut()) {
            modal.last_notice = Some(msg);
        }
    }
}

fn abbreviate_home_path(path: &std::path::Path) -> String {
    let home_opt = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    if let Some(home) = home_opt {
        if let Ok(rel) = path.strip_prefix(std::path::Path::new(&home)) {
            if rel.as_os_str().is_empty() {
                return "~".to_string();
            }
            return format!("~{}{}", std::path::MAIN_SEPARATOR, rel.display());
        }
    }
    path.to_string_lossy().to_string()
}
