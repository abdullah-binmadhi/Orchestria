//! Main Interactive Terminal User Interface in pure Rust using `ratatui` and `crossterm`.
//! Integrates the interactive MP3 Downloader, Startup Mode Selection popup,
//! Multi-Palette Theme Engine (7 themes), and Real-Time Visual Graph Dashboard.

use crate::autoeq::get_bundled_profiles;
use crate::autoeq::storage::{load_all_user_mastering_presets, load_all_user_presets};
use crate::autoeq::ParametricProfile;
use crate::dsp::biquad::{BiquadFilter, BiquadFilterType};
use crate::dsp::enhancer::{AcousticGearProfile, MasteringPreset};
use crate::dsp::streamer::AudioStreamer;
use crate::dsp::AudioPipeline;
use crate::ui::app_settings::AppSettingsStore;
use crate::ui::context_menu::{render_context_menu, ContextMenuState};
use crate::ui::downloader::DownloaderState;
use crate::ui::gear_modal::GearWizardModal;
use crate::ui::keybinds_modal::{render_keybinds_modal, KeybindsModalState};
use crate::ui::layout_modal::LayoutModal;
use crate::ui::layout_settings::{LayoutSettings, LayoutTarget, Preset};
use crate::ui::mode_modal::{ModeModal, WorkstationMode};
use crate::ui::nicotine_modal::{NicotineModal, NicotineModalAction};
use crate::ui::preset_modal::{render_preset_modal, PresetModalState};
use crate::ui::settings_modal::SettingsModal;
use crate::ui::theme::ThemePalette;
use crate::ui::visuals::VisualsDashboard;
use crossterm::event::{self, DisableBracketedPaste, DisableMouseCapture, Event, MouseEventKind};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::widgets::ListState;
use ratatui::Terminal;
use std::collections::VecDeque;
use std::io::stdout;
use std::time::{Duration, Instant};

mod command_bar;
mod hearing;
mod terminal;

pub use command_bar::CommandBarState;
use terminal::TerminalGuard;
mod actions;
mod commands;
mod input_keys;
mod input_mouse;
mod modals;
mod presets;
mod render_eq;
mod render_header;
pub(crate) use render_header::friendly_device_name;
mod render_routing;
mod settings;
use render_routing::layout;

#[cfg(test)]
mod tests;

pub use actions::AppAction;
use input_keys::KeyOutcome;
pub use modals::ActiveModal;

const FREQS_10_BAND: [f32; 10] = [
    31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

#[derive(Debug, Clone, Default)]
pub struct HeaderHitboxes {
    pub btn_sound_engine: Rect,
    pub btn_dac: Rect,
    pub btn_theme: Rect,
    pub btn_dsp_status: Rect,
    pub btn_update: Rect,
}

#[derive(Debug, Clone, Default)]
pub struct SystemEqHitboxes {
    pub tabs: [Rect; 5],
    pub eq_band_cols: [Rect; 10],
    // Redesigned [2] Sound Enhancer hitboxes
    pub mastering_preset_prev: Rect,
    pub mastering_preset_next: Rect,
    pub mastering_preset_label: Rect,
    pub mastering_dac_prev: Rect,
    pub mastering_dac_next: Rect,
    pub mastering_dac_label: Rect,
    pub mastering_reset_btn: Rect,
    pub mastering_cat_tabs: [Rect; 4],
    /// `(control_idx, full_row_rect, slider_or_pill_rect)`
    pub mastering_rows: Vec<(usize, Rect, Rect)>,
    // Redesigned [3] Audio Output hitboxes
    pub routing_mode_sys: Rect,
    pub routing_mode_app: Rect,
    pub routing_status_btn: Rect,
    pub routing_device_rows: Vec<(String, Rect)>,
    pub routing_auto_btn: Rect,
    pub routing_refresh_btn: Rect,
    pub routing_advanced_btn: Rect,
    pub routing_details_btn: Rect,
    pub routing_recover_btn: Rect,
    pub routing_choose_output_btn: Rect,
    pub routing_retry_capture_btn: Rect,
    pub routing_use_auto_btn: Rect,
    pub routing_resync_btn: Rect,
    pub routing_pause_btn: Rect,
    pub routing_hearing_limit_btn: Rect,
    pub routing_hearing_adjust_btn: Rect,
    pub routing_hearing_lower_btn: Rect,
    pub routing_hearing_card: Rect,
    pub routing_group: Rect,
    pub routing_actions_btn: Rect,
    // [4] Presets & Gear + [5] Visuals
    pub autoeq_gear_btn: Rect,
    pub autoeq_gear_new_btn: Rect,
    pub gear_dropdown_area: Rect,
    /// `(gear_id, select_row_rect, edit_btn_rect, delete_btn_rect)`
    pub gear_dropdown_rows: Vec<(String, Rect, Rect, Rect)>,
    pub gear_dropdown_new_row: Rect,
    pub autoeq_preset_list: Rect,
    pub autoeq_graph_area: Rect,
    pub visuals_area: Rect,
}

pub struct App {
    pub active_tab: usize,
    pub selected_band: usize,
    pub band_gains: [f32; 10],
    pub selected_mastering_idx: usize,
    pub mastering_category: usize,
    pub selected_profile_idx: usize,
    pub profiles: Vec<ParametricProfile>,
    pub streamer: AudioStreamer,
    pub status_message: String,
    pub status_time: Instant,
    pub(super) profile_list_state: ListState,
    pub theme: ThemePalette,
    pub mode_modal: ModeModal,
    pub nicotine_modal: NicotineModal,
    pub preset_modal: PresetModalState,
    pub downloader: DownloaderState,
    pub visuals: VisualsDashboard,
    pub autoeq_visual_mode: usize,
    pub active_mode: WorkstationMode,
    pub streaming_hub: crate::ui::StreamingHubState,
    pub mastering_presets: Vec<MasteringPreset>,
    pub mastering_preset_list_state: ListState,
    pub active_mastering_preset_idx: usize,
    pub selected_mastering_preset_idx: usize,
    pub gear_modal: GearWizardModal,
    pub gear_profile: AcousticGearProfile,
    pub gear_library: crate::autoeq::storage::GearLibrary,
    pub gear_dropdown_open: bool,
    pub gear_dropdown_idx: usize,
    pub autoeq_view_mode: usize,
    pub command_bar: CommandBarState,
    pub setup_modal: crate::ui::setup_modal::SetupModalState,
    pub update_modal: crate::ui::update_modal::UpdateModalState,
    pub last_update_check: Instant,
    pub restart_requested_after_exit: bool,
    pub quit_requested: bool,
    pub routing_peak_history: VecDeque<f32>,
    pub routing_spl_history: VecDeque<f32>,
    pub routing_cushion_history: VecDeque<f32>,
    pub routing_drift_history: VecDeque<f32>,
    pub last_routing_sample: Instant,
    pub(super) routing_device_cache: Option<(Instant, String, String, Vec<String>)>,
    layout_settings: LayoutSettings,
    layout_modal: Option<LayoutModal>,
    pub app_settings: AppSettingsStore,
    pub settings_modal: Option<SettingsModal>,
    scaled_workspace: Option<(Rect, Rect)>,
    awaiting_live_frame: bool,
    routing_cell_aspect: f32,
    pub hearing_safety: crate::dsp::hearing_safety::HearingSafetyTracker,
    pub hearing_modal: crate::ui::hearing_modal::HearingSafetyModal,
    pub audio_settings_modal: Option<crate::ui::audio_settings_modal::AudioSettingsModal>,
    pub audio_diagnostics_modal: crate::ui::audio_diagnostics_modal::AudioDiagnosticsModal,
    pub(super) audio_settings_dialog_seq: u64,
    pub(super) cached_os_volume: (Option<Instant>, f32),
    #[cfg(all(target_os = "linux", not(test)))]
    pub(super) os_vol_rx: Option<std::sync::mpsc::Receiver<f32>>,
    pub keybinds_modal: KeybindsModalState,
    pub exit_confirm: crate::ui::exit_modal::ExitConfirmState,
    pub context_menu: Option<ContextMenuState>,
    pub keybinds_btn_rect: Rect,
    pub settings_btn_rect: Rect,
    pub header_mode_hitboxes: Vec<(Rect, WorkstationMode)>,
    pub header_hitboxes: HeaderHitboxes,
    pub system_eq_hitboxes: SystemEqHitboxes,
    pub last_click: Option<(Instant, u16, u16)>,
}

/// Single authoritative dispatch point for end-of-track completions across workspaces.
///
/// Consumes at most one verified completion from the shared `TrackPlayer` and delivers it
/// exclusively to the session owner captured when playback began, independent of UI focus
/// or stale album context.
pub(crate) fn dispatch_playback_completion(
    downloader: &mut DownloaderState,
    streaming_hub: &mut crate::ui::StreamingHubState,
) {
    let Some(completion) = downloader.player.consume_completion() else {
        return;
    };
    match completion.session.owner {
        crate::dsp::PlaybackOwner::Library => {
            if !downloader.editor.loop_preview && downloader.active_album_context.is_some() {
                let _ = downloader.play_adjacent_library_track(1);
            }
        }
        crate::dsp::PlaybackOwner::StreamingHub => {
            streaming_hub.handle_track_completion(completion);
        }
        crate::dsp::PlaybackOwner::Editor | crate::dsp::PlaybackOwner::None => {}
    }
}

impl App {
    pub fn new() -> Self {
        let sample_rate = 48000.0;
        let mut pipeline = AudioPipeline::new(sample_rate);
        let band_gains = [0.0; 10];

        // Initialize 10-band graphic EQ
        let mut filters = Vec::with_capacity(10);
        for &freq in &FREQS_10_BAND {
            filters.push(BiquadFilter::new(
                BiquadFilterType::Peaking,
                freq,
                0.0,
                1.414,
                sample_rate,
            ));
        }
        pipeline.crossfader.update_filters(&filters, sample_rate);

        let mut profiles = get_bundled_profiles(sample_rate);
        for (_preset, prof) in load_all_user_presets(sample_rate) {
            profiles.push(prof);
        }
        let mut list_state = ListState::default();
        list_state.select(Some(0));

        let mut setup_modal = crate::ui::setup_modal::SetupModalState::new();
        let mut update_modal = crate::ui::update_modal::UpdateModalState::new();
        let mut streamer = AudioStreamer::new(pipeline);
        let is_live_session = !cfg!(test) && std::env::var_os("CI").is_none();
        let should_auto_capture = if is_live_session {
            setup_modal.prepare_on_launch()
        } else {
            false
        };
        if is_live_session {
            if let Some((ver_label, notes)) =
                crate::harvest::updater::check_or_take_post_update_welcome()
            {
                update_modal.queue_post_update_welcome(ver_label, notes);
            }
            update_modal.spawn_update_check(2000);

            // When the OS audio driver is already ready (e.g. Linux or macOS after install.sh),
            // the first-run modal is skipped — silently auto-bootstrap any missing media helpers
            // (`yt-dlp` / `ffmpeg`) in the background so first-launch behavior matches `orchestria doctor`.
            if !setup_modal.is_open
                && (!setup_modal.ytdlp_info.is_installed || !setup_modal.ffmpeg_info.is_installed)
            {
                let need_ytdlp = !setup_modal.ytdlp_info.is_installed;
                let need_ffmpeg = !setup_modal.ffmpeg_info.is_installed;
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
                        if need_ytdlp {
                            let _ = crate::harvest::bootstrap::ToolBootstrapper::bootstrap_yt_dlp(
                                |_, _| {},
                                std::sync::Arc::clone(&cancel),
                            )
                            .await;
                        }
                        if need_ffmpeg {
                            let _ = crate::harvest::bootstrap::ToolBootstrapper::bootstrap_ffmpeg_if_missing(
                                cancel,
                            )
                            .await;
                        }
                    });
                }
            }
        }
        let saved_capture_pref =
            crate::dsp::volume_storage::load_system_capture_setting().unwrap_or(true);
        let want_system_capture = should_auto_capture && saved_capture_pref;

        // Start physical speaker output FIRST so capture attaches to a live engine.
        let status = match streamer.start() {
            Ok(()) => {
                let out_name = streamer.active_output_name();
                if want_system_capture {
                    let (cap_ok, _cap_msg) = streamer.set_input_capture(true);
                    if cap_ok {
                        format!(
                            "Sound smooth -> [{}] ({})",
                            out_name,
                            streamer.active_capture_backend().label()
                        )
                    } else {
                        format!(
                            "App-Only EQ active -> [{}]. Press F12 to finish system-wide setup.",
                            out_name
                        )
                    }
                } else {
                    format!(
                        "App-Only EQ active -> [{}] (Press X for system-wide sound)",
                        out_name
                    )
                }
            }
            Err(e) => {
                if want_system_capture {
                    // Arm capture without overwriting saved preference so the fast-boot
                    // retry in poll_health() activates system-wide sound once output starts.
                    let _ = streamer.set_input_capture(true);
                }
                format!("Engine notice: {}", e)
            }
        };

        let mut downloader = DownloaderState::new();
        downloader.player = std::sync::Arc::clone(&streamer.player);

        let mut streaming_hub = crate::ui::StreamingHubState::new();
        streaming_hub.player = Some(std::sync::Arc::clone(&streamer.player));

        let mut gear_library = crate::autoeq::storage::load_gear_library();
        let active_out_name = streamer.active_output_name();
        let gear_profile = if let Some(linked) = gear_library.find_gear_for_device(&active_out_name)
        {
            gear_library.active_gear_id = Some(linked.id.clone());
            linked
        } else if let Some(active) = gear_library.active_gear().cloned() {
            active
        } else {
            let detected = streamer.hardware_chip_profile().transducer;
            let fallback = crate::autoeq::storage::load_gear_for_transducer(detected, false)
                .unwrap_or_default();
            gear_library.upsert(fallback.clone());
            fallback
        };

        let layout_settings = LayoutSettings::load();
        let app_settings = AppSettingsStore::load();
        let saved_app_data = *app_settings.data();
        downloader.selected_policy = saved_app_data.download_policy;
        downloader.selected_quality = saved_app_data.mp3_quality;
        downloader.download_lyrics = saved_app_data.download_lyrics;
        streaming_hub.viz_mode = saved_app_data.stream_viz_mode;
        let startup_theme = ThemePalette::for_kind(saved_app_data.theme);
        let startup_notice = layout_settings
            .warning()
            .or_else(|| app_settings.warning())
            .map(str::to_owned)
            .unwrap_or(status);
        let mut app = Self {
            active_tab: 0,
            selected_band: 5, // default to 1 kHz
            band_gains,
            selected_mastering_idx: 0,
            mastering_category: 0,
            selected_profile_idx: 0,
            profiles,
            streamer,
            status_message: startup_notice,
            status_time: Instant::now(),
            profile_list_state: list_state,
            theme: startup_theme,
            mode_modal: ModeModal::new(), // Starts open with startup popup question
            nicotine_modal: NicotineModal::new(),
            preset_modal: PresetModalState::Hidden,
            downloader,
            visuals: VisualsDashboard::new(),
            autoeq_visual_mode: 0,
            active_mode: WorkstationMode::Downloader,
            streaming_hub,
            mastering_presets: {
                let mut presets = MasteringPreset::all();
                for up in load_all_user_mastering_presets() {
                    if let Some(pos) = presets.iter().position(|p| p.name == up.name) {
                        presets[pos] = up;
                    } else {
                        presets.push(up);
                    }
                }
                presets
            },
            mastering_preset_list_state: {
                let mut ls = ListState::default();
                ls.select(Some(0));
                ls
            },
            active_mastering_preset_idx: 0,
            selected_mastering_preset_idx: 0,
            gear_modal: GearWizardModal::new(),
            gear_profile,
            gear_library,
            gear_dropdown_open: false,
            gear_dropdown_idx: 0,
            autoeq_view_mode: 1,
            command_bar: CommandBarState::new(),
            setup_modal,
            update_modal,
            last_update_check: Instant::now(),
            restart_requested_after_exit: false,
            quit_requested: false,
            routing_peak_history: VecDeque::from(vec![-60.0; 60]),
            routing_spl_history: VecDeque::from(vec![35.0; 60]),
            routing_cushion_history: VecDeque::from(vec![0.0; 60]),
            routing_drift_history: VecDeque::from(vec![0.0; 60]),
            last_routing_sample: Instant::now(),
            routing_device_cache: None,
            layout_settings,
            layout_modal: None,
            app_settings,
            settings_modal: None,
            scaled_workspace: None,
            awaiting_live_frame: false,
            routing_cell_aspect: layout::FALLBACK_ASPECT,
            hearing_safety: crate::dsp::hearing_safety::HearingSafetyTracker::load(),
            hearing_modal: crate::ui::hearing_modal::HearingSafetyModal::new(),
            audio_settings_modal: None,
            audio_diagnostics_modal: crate::ui::audio_diagnostics_modal::AudioDiagnosticsModal::default(),
            audio_settings_dialog_seq: 0,
            cached_os_volume: (None, 0.70),
            #[cfg(all(target_os = "linux", not(test)))]
            os_vol_rx: None,
            keybinds_modal: KeybindsModalState::new(),
            exit_confirm: crate::ui::exit_modal::ExitConfirmState::new(),
            context_menu: None,
            keybinds_btn_rect: Rect::default(),
            settings_btn_rect: Rect::default(),
            header_mode_hitboxes: Vec::new(),
            header_hitboxes: HeaderHitboxes::default(),
            system_eq_hitboxes: SystemEqHitboxes::default(),
            last_click: None,
        };
        app.sync_downloader_eq();
        app.sync_dsp_telemetry();
        app
    }

    #[cfg(test)]
    pub fn new_test() -> Self {
        let sample_rate = 48000.0;
        let mut pipeline = AudioPipeline::new(sample_rate);
        let band_gains = [0.0; 10];

        let mut filters = Vec::with_capacity(10);
        for &freq in &FREQS_10_BAND {
            filters.push(BiquadFilter::new(
                BiquadFilterType::Peaking,
                freq,
                0.0,
                1.414,
                sample_rate,
            ));
        }
        pipeline.crossfader.update_filters(&filters, sample_rate);

        let mut profiles = get_bundled_profiles(sample_rate);
        for (_preset, prof) in load_all_user_presets(sample_rate) {
            profiles.push(prof);
        }
        let mut list_state = ListState::default();
        list_state.select(Some(0));

        let mut streamer = AudioStreamer::new(pipeline);
        let _ = streamer.set_input_capture(false);
        let mut downloader = DownloaderState::new();
        downloader.player = std::sync::Arc::clone(&streamer.player);

        let mut streaming_hub = crate::ui::StreamingHubState::new();
        streaming_hub.player = Some(std::sync::Arc::clone(&streamer.player));

        let mut app = Self {
            active_tab: 0,
            selected_band: 5,
            band_gains,
            selected_mastering_idx: 0,
            mastering_category: 0,
            selected_profile_idx: 0,
            profiles,
            streamer,
            status_message: "Test instance".to_string(),
            status_time: Instant::now(),
            profile_list_state: list_state,
            theme: ThemePalette::default(),
            mode_modal: ModeModal::new(),
            nicotine_modal: NicotineModal::new(),
            preset_modal: PresetModalState::Hidden,
            downloader,
            visuals: VisualsDashboard::new(),
            autoeq_visual_mode: 0,
            active_mode: WorkstationMode::Downloader,
            streaming_hub,
            mastering_presets: MasteringPreset::all(),
            mastering_preset_list_state: {
                let mut ls = ListState::default();
                ls.select(Some(0));
                ls
            },
            active_mastering_preset_idx: 0,
            selected_mastering_preset_idx: 0,
            gear_modal: GearWizardModal::new(),
            gear_profile: AcousticGearProfile::default(),
            gear_library: {
                let mut lib = crate::autoeq::storage::GearLibrary::default();
                lib.ensure_non_empty();
                lib
            },
            gear_dropdown_open: false,
            gear_dropdown_idx: 0,
            autoeq_view_mode: 1,
            command_bar: CommandBarState::new(),
            setup_modal: crate::ui::setup_modal::SetupModalState::new(),
            update_modal: crate::ui::update_modal::UpdateModalState::new(),
            last_update_check: Instant::now(),
            restart_requested_after_exit: false,
            quit_requested: false,
            routing_peak_history: VecDeque::from(vec![-60.0; 60]),
            routing_spl_history: VecDeque::from(vec![35.0; 60]),
            routing_cushion_history: VecDeque::from(vec![0.0; 60]),
            routing_drift_history: VecDeque::from(vec![0.0; 60]),
            last_routing_sample: Instant::now(),
            routing_device_cache: None,
            layout_settings: LayoutSettings::load(),
            layout_modal: None,
            app_settings: AppSettingsStore::new_isolated(),
            settings_modal: None,
            scaled_workspace: None,
            awaiting_live_frame: false,
            routing_cell_aspect: layout::FALLBACK_ASPECT,
            hearing_safety: crate::dsp::hearing_safety::HearingSafetyTracker::default(),
            hearing_modal: crate::ui::hearing_modal::HearingSafetyModal::new(),
            audio_settings_modal: None,
            audio_diagnostics_modal: crate::ui::audio_diagnostics_modal::AudioDiagnosticsModal::default(),
            audio_settings_dialog_seq: 0,
            cached_os_volume: (None, 0.70),
            #[cfg(all(target_os = "linux", not(test)))]
            os_vol_rx: None,
            keybinds_modal: KeybindsModalState::new(),
            exit_confirm: crate::ui::exit_modal::ExitConfirmState::new(),
            context_menu: None,
            keybinds_btn_rect: Rect::default(),
            settings_btn_rect: Rect::default(),
            header_mode_hitboxes: Vec::new(),
            header_hitboxes: HeaderHitboxes::default(),
            system_eq_hitboxes: SystemEqHitboxes::default(),
            last_click: None,
        };
        app.sync_downloader_eq();
        app.sync_dsp_telemetry();
        app
    }

    pub fn set_status(&mut self, msg: &str) {
        self.status_message = msg.to_string();
        self.status_time = Instant::now();
    }

    pub fn open_exit_confirm(&mut self) {
        let audio_playing = self.downloader.player.is_playing()
            || self
                .streaming_hub
                .player
                .as_ref()
                .map(|p| p.is_playing())
                .unwrap_or(false);
        let active_downloads = self
            .downloader
            .queue
            .jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.phase,
                    crate::ui::downloader::JobPhase::Queued
                        | crate::ui::downloader::JobPhase::Searching(_)
                        | crate::ui::downloader::JobPhase::Downloading
                        | crate::ui::downloader::JobPhase::Auditing
                )
            })
            .count();
        let system_eq_active = self
            .streamer
            .pipeline
            .lock()
            .map(|p| !p.bypass)
            .unwrap_or(false);
        self.exit_confirm
            .open(crate::ui::exit_modal::ExitConfirmContext {
                audio_playing,
                active_downloads,
                system_eq_active,
            });
        if self.downloader.soulseek.can_keep_sharing() {
            let _ = self.nicotine_modal.poll_with_sharing(true);
            self.exit_confirm.sharing = Some(self.nicotine_modal.exit_activity());
        }
    }

    /// Returns `true` only when an overlay that highlights items on pointer hover is open.
    /// When `false`, idle `MouseEventKind::Moved` events are drained without forcing extra redraws.
    pub fn has_mouse_hover_target(&self) -> bool {
        self.context_menu.is_some() || self.mode_modal.is_open || self.exit_confirm.is_open
    }

    pub async fn run(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        // Restores the terminal on every exit path, including early `?` returns from the loop below.
        let _terminal_guard = TerminalGuard::enter()?;
        let stdout = stdout();
        let backend = CrosstermBackend::new(stdout);
        let mut terminal = Terminal::new(backend)?;
        self.routing_cell_aspect = layout::cell_aspect();

        match self.downloader.soulseek.resume_sharing().await {
            Ok(Some(user)) => {
                self.downloader.active_soulseek_user = Some(user.clone());
                self.set_status(&format!("Resumed Soulseek sharing as '@{user}'."));
            }
            Ok(None) => {}
            Err(e) => self.set_status(&e.to_string()),
        }

        let active_tick_rate = Duration::from_millis(33); // 30 FPS when audio/workers are active
        let idle_tick_rate = Duration::from_millis(200); // 5 FPS when silent & idle (keypresses still wake immediately)
        let mut last_tick = Instant::now();
        let mut last_daemon_watchdog = Instant::now();

        loop {
            // 1. Detect OS kernel sleep/wake time jump (e.g. laptop lid closed and reopened).
            // Measured strictly across event::poll() sleep (never across poll_health/restart)
            // with a 5s threshold so slow audio backend calls can never self-trigger a restart loop.
            let elapsed_since_last_tick = last_tick.elapsed();
            if elapsed_since_last_tick > Duration::from_secs(5) {
                self.streamer.heal_routing();
                let _ = self.streamer.restart();
                self.set_status("System wake detected: Audio pipeline automatically healed.");
            }

            // 2. Poll CoreAudio / WASAPI / PipeWire stream health, hot-plugs & self-healing retry
            if self.streamer.poll_health() {
                self.sync_active_transducer_gear();
                let active_out = self.streamer.active_output_name();
                self.set_status(&format!(
                    "Audio route updated automatically -> [{}]",
                    active_out
                ));
            }
            if let Some(notice) = self.streamer.take_health_notice() {
                self.set_status(&notice);
            }

            // Sample routing telemetry charts every 250ms (60-point rolling history)
            if self.last_routing_sample.elapsed() >= Duration::from_millis(250) {
                self.last_routing_sample = Instant::now();
                self.record_routing_telemetry_sample();
            }

            // 3. Poll Soulseek session status every 15s (respecting Relogged halt & single-session rule)
            if last_daemon_watchdog.elapsed() >= Duration::from_secs(15) {
                last_daemon_watchdog = Instant::now();
                let orch = crate::harvest::soulseek::SoulseekOrchestrator::global();
                if orch.is_relogged_halted() {
                    self.set_status("Soulseek signed in elsewhere — auto-reconnect halted. Press [A] to reconnect.");
                }
            }

            // Poll any background downloader worker updates
            if self.active_mode != WorkstationMode::Downloader || self.active_modal().is_some() {
                self.downloader.cancel_auto_open();
            }
            self.downloader.poll_updates();

            // Single authoritative dispatch point for end-of-track completions.
            dispatch_playback_completion(&mut self.downloader, &mut self.streaming_hub);

            // Poll background streaming hub worker updates
            self.streaming_hub.poll_stream_worker();

            // Poll non-blocking Settings popup cache scan / clear background worker
            if let Some(ref mut modal) = self.settings_modal {
                if let Some(msg) = modal.poll_background() {
                    self.set_status(&msg);
                }
            }

            // Poll Soulseek live login worker (Native primary + silent slskd fallback)
            if let Some(NicotineModalAction::SelectAccount(acc)) = self
                .nicotine_modal
                .poll_with_sharing(self.exit_confirm.is_open && self.exit_confirm.sharing.is_some())
            {
                self.downloader.active_soulseek_user = Some(acc.username.clone());
                self.set_status(&format!(
                    "Verified & connected to Soulseek as '@{}'.",
                    acc.username
                ));
            }

            if self.exit_confirm.is_open && self.exit_confirm.sharing.is_some() {
                self.exit_confirm.sharing = Some(self.nicotine_modal.exit_activity());
            }

            // Poll guided Setup & Sound Engine background worker
            match self.setup_modal.poll_worker() {
                crate::ui::setup_modal::SetupModalAction::None
                | crate::ui::setup_modal::SetupModalAction::Close => {}
                crate::ui::setup_modal::SetupModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::setup_modal::SetupModalAction::HotActivateSoundEngine => {
                    match self.streamer.hot_activate_system_capture() {
                        Ok(msg) => {
                            self.setup_modal.mark_ready(msg.clone());
                            self.set_status(&msg);
                        }
                        Err(e) => {
                            self.set_status(&format!(
                                "Sound Engine installed (activation notice: {})",
                                e
                            ));
                        }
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
                    self.streamer.terminate();
                    break;
                }
                crate::ui::setup_modal::SetupModalAction::TriggerOsReboot => {
                    if crate::driver::trigger_system_reboot().is_ok() {
                        self.streamer.terminate();
                        break;
                    }
                    self.set_status(
                        "OS restart canceled or unavailable; restart manually when ready.",
                    );
                }
            }

            // Periodic 30-minute background rolling update check + worker polling
            if self.last_update_check.elapsed() >= Duration::from_secs(1800) {
                self.last_update_check = Instant::now();
                self.update_modal.spawn_update_check(0);
            }
            let user_typing = self.downloader.is_capturing_input()
                || self.streaming_hub.is_editing_search
                || self.command_bar.is_open;
            let blocking_modal = self.setup_modal.is_open
                || self.mode_modal.is_open
                || self.gear_modal.is_open
                || self.preset_modal.is_active()
                || self.nicotine_modal.is_open
                || self.audio_settings_modal.is_some()
                || self.audio_diagnostics_modal.is_open
                || self.layout_modal.is_some()
                || self.settings_modal.is_some();
            let busy_for_auto_relaunch = self.streamer.player.is_playing()
                || self.downloader.queue.jobs.iter().any(|j| {
                    !matches!(
                        j.phase,
                        crate::ui::downloader::JobPhase::Completed
                            | crate::ui::downloader::JobPhase::Failed(_)
                    )
                });
            match self
                .update_modal
                .poll_worker(user_typing, blocking_modal, busy_for_auto_relaunch)
            {
                crate::ui::update_modal::UpdateModalAction::None
                | crate::ui::update_modal::UpdateModalAction::Close => {}
                crate::ui::update_modal::UpdateModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::update_modal::UpdateModalAction::RestartIntoNewBinary => {
                    self.restart_requested_after_exit = true;
                    self.streamer.terminate();
                    break;
                }
            }

            terminal.draw(|f| self.render(f))?;

            let audio_idle = (self.streamer.is_paused()
                || self.streamer.telemetry_snapshot().is_idle_silent)
                && !self.streamer.player.is_playing()
                && !self.streaming_hub.is_actively_playing();
            let worker_busy = self.nicotine_modal.is_connecting
                || self.downloader.picker.deep_search_running
                || self.streaming_hub.account_modal.is_syncing
                || !self.streaming_hub.account_modal.active_fetches.is_empty();
            let tick_rate = if audio_idle && !worker_busy {
                idle_tick_rate
            } else {
                active_tick_rate
            };
            last_tick = Instant::now();
            let poll_deadline = last_tick + tick_rate;
            let mut next_event: Option<Event> = None;
            while let Some(remaining) = poll_deadline.checked_duration_since(Instant::now()) {
                if !event::poll(remaining)? {
                    break;
                }
                let mut ev = event::read()?;
                // Coalesce bursty mouse-move events so left/right clicks and scrolls never lag,
                // and drop idle pointer moves when no hover overlay is open so moving the mouse
                // never forces extra redraws or speeds up animations.
                if matches!(ev, Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved)) {
                    for _ in 0..128 {
                        if !event::poll(Duration::ZERO)? {
                            break;
                        }
                        let next = event::read()?;
                        if matches!(next, Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved))
                        {
                            ev = next;
                        } else {
                            if self.has_mouse_hover_target() {
                                if let Event::Mouse(hover_m) = ev {
                                    let _ = self.handle_mouse_event(hover_m);
                                }
                            }
                            ev = next;
                            break;
                        }
                    }
                    if matches!(ev, Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved))
                        && !self.has_mouse_hover_target()
                    {
                        continue;
                    }
                }
                next_event = Some(ev);
                break;
            }
            if let Some(ev) = next_event {
                match ev {
                    Event::Resize(_, _) => self.routing_cell_aspect = layout::cell_aspect(),
                    Event::Paste(text) => {
                        match self.active_modal() {
                            Some(
                                ActiveModal::Layout
                                | ActiveModal::AudioSettings
                                | ActiveModal::AudioDiagnostics,
                            ) => {}
                            Some(ActiveModal::Settings) => {
                                if let Some(ref mut modal) = self.settings_modal {
                                    modal.paste_filter(&text);
                                }
                            }
                            _ => {
                                if self.nicotine_modal.is_open && !self.nicotine_modal.is_connecting
                                {
                                    let clean = text.trim();
                                    if self.nicotine_modal.view_mode
                                        == crate::ui::nicotine_modal::NicotineModalView::ManualEntry
                                    {
                                        if self.nicotine_modal.manual_field == 0 {
                                            self.nicotine_modal.manual_username.push_str(clean);
                                        } else {
                                            self.nicotine_modal.manual_password.push_str(clean);
                                        }
                                    } else if self.nicotine_modal.view_mode
                                        == crate::ui::nicotine_modal::NicotineModalView::Candidates
                                    {
                                        self.nicotine_modal.query_input.push_str(clean);
                                    }
                                } else if self.preset_modal.is_active() {
                                    self.preset_modal.paste_text(&text);
                                } else if self.active_mode == WorkstationMode::Downloader {
                                    self.downloader.paste(&text);
                                } else if self.active_mode == WorkstationMode::StreamingHub {
                                    self.streaming_hub.paste(&text);
                                }
                            }
                        }
                        continue;
                    }
                    Event::Mouse(mouse) => {
                        if self.handle_mouse_event(mouse) {
                            self.streamer.terminate();
                            break;
                        }
                        continue;
                    }
                    Event::Key(key) => {
                        match self.handle_key_event(key).await {
                            KeyOutcome::Continue => {}
                            KeyOutcome::RefreshScreen => {
                                let _ = terminal.clear();
                                self.set_status("Screen refreshed.");
                            }
                            KeyOutcome::Quit => {
                                self.streamer.terminate();
                                break;
                            }
                        }
                        continue;
                    }
                    _ => {}
                }
            }

            if last_tick.elapsed() >= tick_rate {
                last_tick = Instant::now();
            }
        }

        // Clean teardown
        let orch = &self.downloader.soulseek;
        let background = if self.exit_confirm.keep_sharing {
            Some(orch.keep_sharing().await)
        } else {
            None
        };
        if !matches!(background, Some(Ok(()))) {
            orch.disconnect_with_timeout(Duration::from_secs(2)).await;
        }
        self.streamer.stop();
        disable_raw_mode()?;
        execute!(
            terminal.backend_mut(),
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        )?;
        terminal.show_cursor()?;
        drop(_terminal_guard);
        if let Some(result) = background {
            result?;
            println!("Soulseek sharing continues. Run `orchestria sharing stop` to stop.");
        }

        if self.restart_requested_after_exit {
            crate::harvest::updater::restart_into_updated_binary()?;
        }

        Ok(())
    }

    fn live_target(&self) -> LayoutTarget {
        match self.active_mode {
            WorkstationMode::SystemEq => LayoutTarget::EQ
                .get(self.active_tab)
                .copied()
                .unwrap_or(LayoutTarget::GraphicEq),
            WorkstationMode::Downloader => self.downloader.active_tab.into(),
            WorkstationMode::StreamingHub => LayoutTarget::StreamMain,
        }
    }

    fn render_workspace(&mut self, f: &mut ratatui::Frame, header: Rect, area: Rect) {
        let preview = self
            .layout_modal
            .as_ref()
            .and_then(|modal| modal.preview().map(|draft| (modal.target, draft)));
        let (target, pref) = preview.unwrap_or_else(|| {
            let target = self.live_target();
            (target, self.layout_settings.resolve(target))
        });
        let workstation = target.workstation();
        let (navigation, available) = target.split(area);
        let routing =
            (target == LayoutTarget::AudioOutput).then(|| self.routing_layout(available, pref));
        let body = match &routing {
            Some(layout) => layout.group,
            None => target.body(available, pref),
        };
        self.scaled_workspace = (pref.preset != Preset::Original).then_some((navigation, body));
        self.awaiting_live_frame = false;

        if let Some(modal) = &self.layout_modal {
            let (space, effective) = if preview.is_some() {
                (available, body)
            } else {
                let (_, space) = modal.target.split(area);
                let effective = if modal.target == LayoutTarget::AudioOutput {
                    self.routing_layout(space, modal.draft).group
                } else {
                    modal.target.body(space, modal.draft)
                };
                (space, effective)
            };
            self.layout_modal
                .as_mut()
                .unwrap()
                .update_size(space, effective);
        }

        self.render_header(f, header, workstation);
        let diag = self.streamer.diagnostic_snapshot();
        let spectrum = diag.audio.spectrum_32;
        match workstation {
            WorkstationMode::Downloader => {
                self.downloader.live_spectrum = spectrum;
                // Stateful lists scroll to the selected row and the editor follows the playhead.
                let saved = preview.map(|_| {
                    (
                        self.downloader.queue.list_state.clone(),
                        self.downloader.library.list_state.clone(),
                        self.downloader.editor.view_start,
                    )
                });
                self.downloader.render_with_layout(
                    f,
                    area,
                    &self.theme,
                    target,
                    (navigation, body),
                );
                if let Some((queue, library, pan)) = saved {
                    self.downloader.queue.list_state = queue;
                    self.downloader.library.list_state = library;
                    self.downloader.editor.view_start = pan;
                }
            }
            WorkstationMode::StreamingHub => {
                self.streaming_hub.live_spectrum = spectrum;
                let saved = preview.map(|_| self.streaming_hub.queue_list_state.clone());
                if preview.is_none() {
                    self.sync_dsp_telemetry();
                }
                self.streaming_hub
                    .render_with_layout(f, area, &self.theme, (navigation, body));
                if let Some(state) = saved {
                    self.streaming_hub.queue_list_state = state;
                }
            }
            WorkstationMode::SystemEq => {
                self.render_tabs(f, navigation, target.tab_index());
                match target {
                    LayoutTarget::GraphicEq => self.render_graphic_eq(f, body),
                    LayoutTarget::SoundEnhancer => {
                        let category = self.mastering_category;
                        self.render_mastering(f, body);
                        if preview.is_some() {
                            self.mastering_category = category;
                        }
                    }
                    LayoutTarget::AudioOutput => self.render_routing(f, routing.unwrap()),
                    LayoutTarget::PresetsGear => {
                        let saved = preview.map(|_| self.mastering_preset_list_state.clone());
                        self.render_autoeq_browser(f, body, available);
                        if let Some(state) = saved {
                            self.mastering_preset_list_state = state;
                        }
                    }
                    LayoutTarget::Visuals => {
                        self.system_eq_hitboxes.visuals_area = body;
                        let gains = self.band_gains;
                        self.visuals
                            .render_with_diagnostic(f, body, &self.theme, &diag, &gains);
                    }
                    _ => unreachable!("Expected an EQ & Sound tab"),
                }
            }
        }
    }

    fn render(&mut self, f: &mut ratatui::Frame) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Top Header with clickable workspace tabs
                Constraint::Min(12),   // Workspace body (maximum space!)
                Constraint::Length(1), // Minimal 1-line status bar + [ Keybinds ] button
            ])
            .split(f.area());

        self.render_workspace(f, chunks[0], chunks[1]);
        self.render_bottom_bar(f, chunks[2]);

        if let Some(modal) = &mut self.layout_modal {
            self.keybinds_btn_rect = Rect::default();
            self.settings_btn_rect = Rect::default();
            modal.render(f, chunks[2], &self.theme, self.hearing_safety.zone);
        }

        // Render Mode Modal on top if open
        if self.mode_modal.is_open {
            self.mode_modal.render(f, f.area(), &self.theme);
        }

        // Render Unified Settings Popup below specialized wizards (and temporarily hidden
        // while Layout live preview or workspace overlays like Stream Accounts are open).
        let hide_settings_for_workspace_overlay = self.layout_modal.is_some()
            || (self.active_mode == WorkstationMode::StreamingHub
                && self.streaming_hub.is_capturing_input())
            || (self.active_mode == WorkstationMode::Downloader
                && self.downloader.is_capturing_input());
        if self.settings_modal.is_some() && !hide_settings_for_workspace_overlay {
            let notice = self
                .settings_modal
                .as_mut()
                .and_then(|m| m.poll_background());
            if let Some(msg) = notice {
                self.set_status(&msg);
            }
            let snap = self.build_settings_snapshot();
            if let Some(ref mut modal) = self.settings_modal {
                modal.render(f, f.area(), &self.theme, &snap);
            }
        }

        // Render Nicotine Modal on top if open
        if self.nicotine_modal.is_open {
            self.nicotine_modal.render(f, f.area(), &self.theme);
        }

        // Render Preset Management Modal on top if active
        if self.preset_modal.is_active() {
            render_preset_modal(f, f.area(), &self.preset_modal);
        }

        // Render Acoustic Gear Profiling Wizard on top if open
        if self.gear_modal.is_open {
            self.gear_modal.render(f, f.area(), &self.theme);
        }

        // Render System Setup & Dependency Health Wizard on top if open
        if self.setup_modal.is_open {
            self.setup_modal.render(f, f.area());
        }

        // Render Auto-Update & Plain-English "What's New" Popup on top if visible
        if self.update_modal.is_visible() {
            self.update_modal.render(f, f.area(), &self.theme);
        }

        // Render Visuals Studio Picker Popup on top if open
        if self.active_mode == WorkstationMode::SystemEq
            && self.active_tab == 4
            && self.visuals.picker.is_open
        {
            self.visuals.render_picker(f, f.area(), &self.theme);
        }

        // Render Hearing Safety Popup on top if open
        if self.hearing_modal.is_open {
            let dev_name = self.active_routing_device_name();
            let os_vol = self.current_os_output_volume_scalar();
            let gear = self.gear_profile.clone();
            self.hearing_modal.render(
                f,
                f.area(),
                &self.theme,
                &self.hearing_safety,
                &dev_name,
                &gear,
                os_vol,
            );
        }

        // Render Advanced Audio Settings modal (below Details so Details can open on top)
        if let Some(ref mut modal) = self.audio_settings_modal {
            let snap = self.streamer.engine_snapshot();
            modal.sync_snapshot(&snap);
            modal.render(f, f.area(), &self.theme, &snap);
        }

        // Render Audio Diagnostics & Recovery Details modal on top of Audio Settings
        if self.audio_diagnostics_modal.is_open {
            let snap = self.streamer.engine_snapshot();
            self.audio_diagnostics_modal
                .render(f, f.area(), &self.theme, &snap);
        }

        // Render Keybinds Popup above all modals if open
        if self.keybinds_modal.is_open {
            render_keybinds_modal(f, f.area(), &mut self.keybinds_modal, &self.theme);
        }

        // Render Floating Right-Click Context Menu
        if let Some(ref mut menu) = self.context_menu {
            render_context_menu(f, f.area(), menu, &self.theme);
        }

        // Render Exit Confirmation Modal on the very top layer
        if self.exit_confirm.is_open {
            self.exit_confirm.render(f, f.area(), &self.theme);
        }
    }
}
