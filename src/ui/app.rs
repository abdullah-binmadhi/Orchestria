//! Main Interactive Terminal User Interface in pure Rust using `ratatui` and `crossterm`.
//! Integrates the interactive MP3 Downloader, Startup Mode Selection popup,
//! Multi-Palette Theme Engine (7 themes), and Real-Time Visual Graph Dashboard.

use crate::autoeq::{get_bundled_profiles, parse_parametric_eq, ParametricProfile};
use crate::autoeq::storage::{
    download_raw_preset, load_all_user_mastering_presets, load_all_user_presets,
    save_mastering_preset_to_disk, save_preset_to_disk, OrchestriaPreset,
};
use crate::dsp::biquad::{BiquadFilter, BiquadFilterType};
use crate::dsp::enhancer::{AcousticGearProfile, CrossfeedMode, MasteringPreset};
use crate::dsp::streamer::{AudioStreamer, SyncMode};
use crate::dsp::AudioPipeline;
use crate::ui::context_menu::{
    copy_to_clipboard, open_folder_in_file_manager, render_context_menu, ContextAction,
    ContextMenuState, ContextTarget,
};
use crate::ui::downloader::{DownloaderState, DownloaderTab, JobPhase};
use crate::ui::gear_modal::GearWizardModal;
use crate::ui::keybinds_modal::{
    rect_contains, render_keybinds_modal, KeybindsCategory, KeybindsHit, KeybindsModalState,
};
use crate::ui::mode_modal::{ModeModal, WorkstationMode};
use crate::ui::nicotine_modal::{NicotineModal, NicotineModalAction};
use crate::ui::preset_modal::{render_preset_modal, ModalKeyAction, PresetModalState};
use crate::ui::theme::ThemePalette;
use crate::ui::visuals::VisualsDashboard;
use crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    Event, KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, List, ListItem, ListState, Paragraph};
use ratatui::Terminal;
use std::collections::VecDeque;
use std::io::stdout;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const FREQS_10_BAND: [f32; 10] = [
    31.25, 62.5, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

#[derive(Debug, Clone, Default)]
pub struct CommandBarState {
    pub is_open: bool,
    pub input: String,
    pub cursor_pos: usize,
}

impl CommandBarState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn open(&mut self) {
        self.is_open = true;
        self.input.clear();
        self.cursor_pos = 0;
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.input.clear();
        self.cursor_pos = 0;
    }

    fn char_to_byte_idx(&self, char_idx: usize) -> usize {
        self.input
            .char_indices()
            .nth(char_idx)
            .map(|(b, _)| b)
            .unwrap_or(self.input.len())
    }

    pub fn handle_key(&mut self, code: KeyCode) -> Option<String> {
        let char_len = self.input.chars().count();
        self.cursor_pos = self.cursor_pos.min(char_len);
        match code {
            KeyCode::Esc => {
                self.close();
                None
            }
            KeyCode::Enter => {
                let cmd = self.input.trim().to_string();
                self.close();
                if cmd.is_empty() {
                    None
                } else {
                    Some(cmd)
                }
            }
            KeyCode::Char(c) => {
                let byte_idx = self.char_to_byte_idx(self.cursor_pos);
                self.input.insert(byte_idx, c);
                self.cursor_pos += 1;
                None
            }
            KeyCode::Backspace => {
                if self.cursor_pos > 0 {
                    self.cursor_pos -= 1;
                    let byte_idx = self.char_to_byte_idx(self.cursor_pos);
                    self.input.remove(byte_idx);
                }
                None
            }
            KeyCode::Left => {
                if self.cursor_pos > 0 {
                    self.cursor_pos -= 1;
                }
                None
            }
            KeyCode::Right => {
                if self.cursor_pos < char_len {
                    self.cursor_pos += 1;
                }
                None
            }
            _ => None,
        }
    }
}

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
    pub routing_sync_btns: [Rect; 4],
    pub routing_resync_btn: Rect,
    pub routing_pause_btn: Rect,
    // [4] Presets & Gear + [5] Visuals
    pub autoeq_gear_btn: Rect,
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
    profile_list_state: ListState,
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
    pub autoeq_view_mode: usize,
    pub command_bar: CommandBarState,
    pub setup_modal: crate::ui::setup_modal::SetupModalState,
    pub update_modal: crate::ui::update_modal::UpdateModalState,
    pub last_update_check: Instant,
    pub restart_requested_after_exit: bool,
    pub quit_requested: bool,
    pub routing_peak_history: VecDeque<f32>,
    pub routing_cushion_history: VecDeque<f32>,
    pub routing_drift_history: VecDeque<f32>,
    pub last_routing_sample: Instant,
    routing_device_cache: Option<(Instant, String, String, Vec<String>)>,
    pub keybinds_modal: KeybindsModalState,
    pub exit_confirm: crate::ui::exit_modal::ExitConfirmState,
    pub context_menu: Option<ContextMenuState>,
    pub keybinds_btn_rect: Rect,
    pub header_mode_hitboxes: Vec<(Rect, WorkstationMode)>,
    pub header_hitboxes: HeaderHitboxes,
    pub system_eq_hitboxes: SystemEqHitboxes,
    pub last_click: Option<(Instant, u16, u16)>,
}

/// Puts the terminal into TUI mode and restores it on drop, so every exit path (including early `?`
/// returns from the event loop) leaves the shell usable.
///
/// On Unix, also redirects OS stderr (fd 2) to `<app_data_dir>/tui-stderr.log` while the alternate
/// screen is active so third-party libraries (Soulseek peer logs, ALSA/PipeWire/cpal drivers) can
/// never corrupt the rendered TUI canvas, and cleanly restores the original stderr on drop.
struct TerminalGuard {
    #[cfg(unix)]
    saved_stderr_fd: Option<i32>,
}

#[cfg(unix)]
extern "C" {
    fn dup(oldfd: i32) -> i32;
    fn dup2(oldfd: i32, newfd: i32) -> i32;
    fn close(fd: i32) -> i32;
}

impl TerminalGuard {
    fn enter() -> std::io::Result<Self> {
        // Silence Soulseek's built-in logger onto disk before entering raw TUI mode.
        let _ = crate::harvest::soulseek::native::init_quiet_soulseek_logger();

        enable_raw_mode()?;
        if let Err(e) = execute!(
            stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        ) {
            let _ = disable_raw_mode();
            return Err(e);
        }

        #[cfg(unix)]
        let saved_stderr_fd = {
            use std::os::unix::io::AsRawFd;
            let log_dir = crate::harvest::slskd::SlskdClient::app_data_dir();
            let _ = std::fs::create_dir_all(&log_dir);
            let log_path = log_dir.join("tui-stderr.log");
            match std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&log_path)
            {
                Ok(file) => unsafe {
                    let saved = dup(2);
                    if saved >= 0 {
                        if dup2(file.as_raw_fd(), 2) >= 0 {
                            Some(saved)
                        } else {
                            let _ = close(saved);
                            None
                        }
                    } else {
                        None
                    }
                },
                Err(_) => None,
            }
        };

        Ok(TerminalGuard {
            #[cfg(unix)]
            saved_stderr_fd,
        })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            stdout(),
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture,
            crossterm::cursor::Show
        );
        #[cfg(unix)]
        if let Some(saved) = self.saved_stderr_fd.take() {
            unsafe {
                let _ = dup2(saved, 2);
                let _ = close(saved);
            }
        }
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

        let detected = streamer.hardware_chip_profile().transducer;
        let gear_profile = crate::autoeq::storage::load_gear_for_transducer(detected, false)
            .unwrap_or_default();

        let mut app = Self {
            active_tab: 0,
            selected_band: 5, // default to 1 kHz
            band_gains,
            selected_mastering_idx: 0,
            mastering_category: 0,
            selected_profile_idx: 0,
            profiles,
            streamer,
            status_message: status,
            status_time: Instant::now(),
            profile_list_state: list_state,
            theme: ThemePalette::default(),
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
            autoeq_view_mode: 1,
            command_bar: CommandBarState::new(),
            setup_modal,
            update_modal,
            last_update_check: Instant::now(),
            restart_requested_after_exit: false,
            quit_requested: false,
            routing_peak_history: VecDeque::from(vec![-60.0; 60]),
            routing_cushion_history: VecDeque::from(vec![0.0; 60]),
            routing_drift_history: VecDeque::from(vec![0.0; 60]),
            last_routing_sample: Instant::now(),
            routing_device_cache: None,
            keybinds_modal: KeybindsModalState::new(),
            exit_confirm: crate::ui::exit_modal::ExitConfirmState::new(),
            context_menu: None,
            keybinds_btn_rect: Rect::default(),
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
            autoeq_view_mode: 1,
            command_bar: CommandBarState::new(),
            setup_modal: crate::ui::setup_modal::SetupModalState::new(),
            update_modal: crate::ui::update_modal::UpdateModalState::new(),
            last_update_check: Instant::now(),
            restart_requested_after_exit: false,
            quit_requested: false,
            routing_peak_history: VecDeque::from(vec![-60.0; 60]),
            routing_cushion_history: VecDeque::from(vec![0.0; 60]),
            routing_drift_history: VecDeque::from(vec![0.0; 60]),
            last_routing_sample: Instant::now(),
            routing_device_cache: None,
            keybinds_modal: KeybindsModalState::new(),
            exit_confirm: crate::ui::exit_modal::ExitConfirmState::new(),
            context_menu: None,
            keybinds_btn_rect: Rect::default(),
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

    pub fn active_keybinds_category(&self) -> KeybindsCategory {
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_lossless_selector {
            return KeybindsCategory::ReleasePicker;
        }
        match self.active_mode {
            WorkstationMode::Downloader => KeybindsCategory::Downloads,
            WorkstationMode::SystemEq => KeybindsCategory::SoundEq,
            WorkstationMode::StreamingHub => KeybindsCategory::Streaming,
        }
    }

    pub fn is_capturing_text_input(&self) -> bool {
        let workspace_capturing = match self.active_mode {
            WorkstationMode::Downloader => self.downloader.is_capturing_input(),
            WorkstationMode::StreamingHub => {
                self.streaming_hub.is_editing_search
                    || self.streaming_hub.account_modal.is_open
                    || self.streaming_hub.sort_modal_open
            }
            WorkstationMode::SystemEq => false,
        };
        workspace_capturing
            || self.command_bar.is_open
            || self.gear_modal.is_open
            || self.preset_modal.is_active()
            || self.nicotine_modal.is_open
            || self.setup_modal.is_open
            || self.update_modal.is_visible()
            || self.keybinds_modal.is_open
            || self.exit_confirm.is_open
            || self.context_menu.is_some()
    }

    fn clear_workspace_text_edit_flags(&mut self) {
        self.downloader.is_editing_url = false;
        self.downloader.is_filtering_lossless = false;
        self.downloader.seed_expansion_editing_time = false;
        self.streaming_hub.is_editing_search = false;
    }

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

    /// Automatically synchronizes the active acoustic gear profile to match the detected physical output transducer.
    pub fn sync_active_transducer_gear(&mut self) {
        let detected = self.streamer.hardware_chip_profile().transducer;
        if let Some(matching_gear) = crate::autoeq::storage::load_gear_for_transducer(detected, false) {
            self.gear_profile = matching_gear;
            self.apply_mastering_preset_index(self.active_mastering_preset_idx);
            self.sync_dsp_telemetry();
        }
    }

    pub fn apply_mastering_preset_index(&mut self, idx: usize) {
        if idx >= self.mastering_presets.len() {
            return;
        }
        self.active_mastering_preset_idx = idx;
        self.selected_mastering_preset_idx = idx;
        let preset = self.mastering_presets[idx].clone();
        self.band_gains = preset.eq_10_band;
        self.sync_graphic_eq();
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.apply_mastering_preset_with_gear(&preset, &self.gear_profile);
        }
        self.streamer.publish_pipeline_params();
        self.sync_dsp_telemetry();
        self.set_status(&format!("Audiophile Preset Applied: {} (10-Band EQ & Gear Modulated)", preset.name));
    }

    pub fn cycle_mastering_preset(&mut self, forward: bool) {
        if self.mastering_presets.is_empty() {
            return;
        }
        let next_idx = if forward {
            (self.active_mastering_preset_idx + 1) % self.mastering_presets.len()
        } else if self.active_mastering_preset_idx == 0 {
            self.mastering_presets.len() - 1
        } else {
            self.active_mastering_preset_idx - 1
        };
        self.apply_mastering_preset_index(next_idx);
    }

    /// Immediately synchronizes active preset name, recipe parameters, target curve, and gear model
    /// into StreamingHub's universal DSP telemetry panel.
    pub fn sync_dsp_telemetry(&mut self) {
        let (active_preset_name, target_curve, filter_count, preamp_db) = if let Some(preset) = self.mastering_presets.get(self.active_mastering_preset_idx) {
            let clean_name = preset.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ').trim();
            let active_filters = preset.eq_10_band.iter().filter(|&&g| g.abs() > 0.01).count().max(10);
            let target = if !preset.target.is_empty() {
                preset.target.to_string()
            } else {
                format!("{:?} Target [{:?}]", self.gear_profile.tonal_balance, self.gear_profile.form_factor)
            };
            (clean_name.to_string(), target, active_filters, 0.0)
        } else if let Some(prof) = self.profiles.get(self.selected_profile_idx) {
            (prof.name.clone(), format!("{:?} Target [{:?}]", self.gear_profile.tonal_balance, self.gear_profile.form_factor), prof.filters.len(), prof.preamp_db)
        } else {
            ("Flat Studio Reference".to_string(), "Harman Target Curve".to_string(), 0, 0.0)
        };

        let (warmth, width, ceiling, pipe_preamp, is_bypassed, active_effects_summary) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                let mut traits: Vec<&'static str> = Vec::new();
                if pipe.enhancer.tube_warmth > 0.05 || pipe.enhancer.tape_emulation {
                    traits.push("Warm");
                }
                if pipe.enhancer.spatial_width > 1.05 {
                    traits.push("Wide");
                } else if pipe.enhancer.crossfeed != crate::dsp::enhancer::CrossfeedMode::Off {
                    traits.push("Headphone Blend");
                }
                if pipe.enhancer.bass_punch_db > 0.2 || (pipe.enhancer.pultec_enabled && pipe.enhancer.pultec_low_boost > 0.2) {
                    traits.push("Deep Bass");
                }
                if pipe.enhancer.air_clarity_db > 0.2 || (pipe.enhancer.pultec_enabled && pipe.enhancer.pultec_air_boost > 0.2) {
                    traits.push("Crisp Air");
                }
                if pipe.enhancer.game_mode {
                    traits.push("Game Mode");
                }
                let summary = if pipe.bypass {
                    "Original Sound".to_string()
                } else if !traits.is_empty() {
                    traits.into_iter().take(2).collect::<Vec<_>>().join(" & ")
                } else if self.band_gains.iter().any(|&g| g.abs() > 0.2) {
                    "Custom EQ".to_string()
                } else {
                    "Clean Direct".to_string()
                };
                (
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                    pipe.preamp_db,
                    pipe.bypass,
                    summary,
                )
            } else {
                (0.0, 1.0, -0.2, 0.0, false, "Clean Direct".to_string())
            };

        let effective_preamp = if preamp_db.abs() > 0.01 { preamp_db } else { pipe_preamp };

        self.streaming_hub.dsp_telemetry = crate::ui::streaming_hub::DspTelemetryInfo {
            active_preset_name,
            target_curve,
            preamp_db: effective_preamp,
            tube_warmth: warmth,
            spatial_width: width,
            limiter_ceiling_db: ceiling,
            filter_count,
            active_gear_model: if self.gear_profile.name.is_empty() { "Universal Reference Gear".to_string() } else { self.gear_profile.name.clone() },
            is_bypassed,
            active_effects_summary,
        };
    }

    fn sync_graphic_eq(&mut self) {
        let sr = self.streamer.active_sample_rate();
        let mut filters = Vec::with_capacity(10);
        for (i, &freq) in FREQS_10_BAND.iter().enumerate() {
            let gain = self.band_gains[i];
            filters.push(BiquadFilter::new(
                BiquadFilterType::Peaking,
                freq,
                gain,
                1.414,
                sr,
            ));
        }
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.crossfader.update_filters(&filters, sr);
        }
        self.streamer.publish_pipeline_params();
    }

    /// Synchronizes DownloaderState EQ rails, HPF, Air Boost, and bypass directly into the live audio pipeline.
    pub fn sync_downloader_eq(&mut self) {
        let sr = self.streamer.active_sample_rate();
        let mut filters = Vec::with_capacity(12);

        // Keep App's band_gains aligned with DownloaderState's band_gains
        self.band_gains = self.downloader.band_gains;

        if !self.downloader.eq_bypass {
            // High-Pass Filter (30Hz Sub-cut)
            if self.downloader.hpf_30hz {
                filters.push(BiquadFilter::new(
                    BiquadFilterType::HighPass,
                    30.0,
                    0.0,
                    1.414,
                    sr,
                ));
            }

            // 10-Band Graphic EQ Bands
            for (i, &freq) in FREQS_10_BAND.iter().enumerate() {
                let gain = self.downloader.band_gains[i];
                filters.push(BiquadFilter::new(
                    BiquadFilterType::Peaking,
                    freq,
                    gain,
                    1.414,
                    sr,
                ));
            }

            // Air Boost (+3.0dB @ 16kHz High-Shelf)
            if self.downloader.air_boost {
                filters.push(BiquadFilter::new(
                    BiquadFilterType::HighShelf,
                    16000.0,
                    3.0,
                    0.707,
                    sr,
                ));
            }
        }

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.crossfader.update_filters(&filters, sr);
            if !self.downloader.eq_bypass {
                let max_boost = self.downloader.band_gains.iter().copied().fold(0.0f32, f32::max);
                let air_boost = if self.downloader.air_boost { 3.0 } else { 0.0 };
                let total_boost = max_boost.max(air_boost);
                if total_boost > 0.1 {
                    pipe.preamp_db = -total_boost;
                }
            }
        }
        self.streamer.publish_pipeline_params();
    }

    /// Master Factory Reset: completely restores EQ, mastering suite, enhancer,
    /// volume/preamp, balance, AutoEQ profile, and sync cushion to pristine defaults.
    pub fn reset_all_settings(&mut self) {
        // 1. Reset 10-band graphic EQ
        self.band_gains = [0.0; 10];
        self.sync_graphic_eq();

        // 2. Reset Audio Pipeline mastering suite & enhancer
        let sr = self.streamer.active_sample_rate();
        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = 0.0;
            pipe.volume_boost_db = 0.0;
            pipe.balance = 0.0;
            pipe.bypass = false;
            pipe.enhancer = crate::dsp::enhancer::AudiophileEnhancer::new(sr);
            pipe.limiter = crate::dsp::limiter::BrickwallLimiter::new(sr);
        }
        self.streamer.publish_pipeline_params();

        // 3. Reset AutoEQ profiles and selection
        self.selected_profile_idx = 0;
        self.profile_list_state.select(Some(0));

        // 4. Reset Sync cushion mode to default
        self.streamer.set_sync_mode(SyncMode::Balanced);
        self.streamer.force_resync();

        // 5. Heal CoreAudio routing & unpause
        self.streamer.heal_routing();

        self.set_status("MASTER FACTORY RESET: All settings restored & CoreAudio routing healed.");
    }

    /// Save current active settings across all tabs as a named preset.
    pub fn save_active_settings_as_preset(&mut self, name: &str) {
        let (preamp_db, volume_boost_db, balance, tube_warmth, spatial_width, limiter_ceiling_db) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                (
                    pipe.preamp_db,
                    pipe.volume_boost_db,
                    pipe.balance,
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                )
            } else {
                (0.0, 0.0, 0.0, 0.0, 1.0, -0.2)
            };

        let preset = OrchestriaPreset::from_active_state(
            name.to_string(),
            preamp_db,
            volume_boost_db,
            balance,
            tube_warmth,
            spatial_width,
            limiter_ceiling_db,
            self.band_gains,
            None,
        );

        let sr = self.streamer.active_sample_rate();
        let profile = preset.to_profile(sr);
        self.profiles.push(profile.clone());
        self.selected_profile_idx = self.profiles.len() - 1;
        self.profile_list_state.select(Some(self.selected_profile_idx));

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = profile.preamp_db;
            pipe.crossfader.update_filters(&profile.filters, sr);
        }
        self.streamer.publish_pipeline_params();

        // Construct and persist full MasteringPreset into PRESET LIBRARY
        let new_mastering = if let Ok(pipe) = self.streamer.pipeline.lock() {
            let enh = &pipe.enhancer;
            let ceil_db = 20.0 * pipe.limiter.threshold.log10();
            MasteringPreset {
                name: Box::leak(name.to_string().into_boxed_str()),
                description: Box::leak(format!("User custom preset: {}", name).into_boxed_str()),
                target: Box::leak("User Customized".to_string().into_boxed_str()),
                spatial_width: enh.spatial_width,
                tube_warmth: enh.tube_warmth,
                air_clarity_db: enh.air_clarity_db,
                bass_punch_db: enh.bass_punch_db,
                mono_bass: enh.mono_bass,
                mono_bass_freq: enh.mono_bass_freq,
                loudness_contour: enh.loudness_contour,
                crossfeed: enh.crossfeed,
                subsonic_filter: enh.subsonic_filter,
                ultrasonic_filter: enh.ultrasonic_filter,
                deesser_enabled: enh.deesser_enabled,
                deesser_amount: enh.deesser_amount,
                deesser_freq: enh.deesser_freq,
                tape_emulation: enh.tape_emulation,
                tape_drive: enh.tape_drive,
                transient_shaper: enh.transient_shaper,
                transient_attack_db: enh.transient_attack_db,
                transient_sustain_db: enh.transient_sustain_db,
                ms_matrix_enabled: enh.ms_matrix_enabled,
                mid_gain_db: enh.mid_gain_db,
                side_gain_db: enh.side_gain_db,
                side_air_db: enh.side_air_db,
                deharsh_enabled: enh.deharsh_enabled,
                deharsh_amount: enh.deharsh_amount,
                deharsh_freq: enh.deharsh_freq,
                comp_enabled: enh.comp_enabled,
                comp_opto_drive: enh.comp_opto_drive,
                comp_vca_drive: enh.comp_vca_drive,
                pultec_enabled: enh.pultec_enabled,
                pultec_low_boost: enh.pultec_low_boost,
                pultec_air_boost: enh.pultec_air_boost,
                pultec_air_freq: enh.pultec_air_freq,
                limiter_ceiling_dbfs: ceil_db,
                eq_10_band: self.band_gains,
                game_mode: enh.game_mode,
                radar_eq: enh.radar_eq,
                spike_shield: enh.spike_shield,
            }
        } else {
            let mut p = MasteringPreset::all()[0].clone();
            p.name = Box::leak(name.to_string().into_boxed_str());
            p.description = Box::leak(format!("User custom preset: {}", name).into_boxed_str());
            p.target = Box::leak("User Customized".to_string().into_boxed_str());
            p.eq_10_band = self.band_gains;
            p
        };

        let res_mastering = save_mastering_preset_to_disk(&new_mastering);
        let res_preset = save_preset_to_disk(&preset);

        if let Some(pos) = self.mastering_presets.iter().position(|p| p.name == new_mastering.name) {
            self.mastering_presets[pos] = new_mastering;
            self.selected_mastering_preset_idx = pos;
            self.active_mastering_preset_idx = pos;
        } else {
            self.mastering_presets.push(new_mastering);
            self.selected_mastering_preset_idx = self.mastering_presets.len() - 1;
            self.active_mastering_preset_idx = self.mastering_presets.len() - 1;
        }
        self.sync_dsp_telemetry();

        match (res_mastering, res_preset) {
            (Ok(_), Ok(_)) => {
                self.set_status(&format!("Saved preset '{}' into PRESET LIBRARY ({} total presets)", name, self.mastering_presets.len()));
            }
            (Ok(_), Err(e)) | (Err(e), Ok(_)) => {
                self.set_status(&format!("Saved preset '{}' into PRESET LIBRARY ({}) (Disk note: {})", name, self.mastering_presets.len(), e));
            }
            (Err(e1), Err(e2)) => {
                self.set_status(&format!("Saved preset '{}' in session only (Disk errors: {}, {})", name, e1, e2));
            }
        }
    }

    /// Import raw EqualizerAPO / Squiglink parametric EQ text directly into AutoEQ profiles.
    pub fn import_squiglink_preset(&mut self, name: &str, text: &str) {
        let sr = self.streamer.active_sample_rate();
        let profile = parse_parametric_eq(name, text, sr);

        let (volume_boost_db, balance, tube_warmth, spatial_width, limiter_ceiling_db) =
            if let Ok(pipe) = self.streamer.pipeline.lock() {
                (
                    pipe.volume_boost_db,
                    pipe.balance,
                    pipe.enhancer.tube_warmth,
                    pipe.enhancer.spatial_width,
                    20.0 * pipe.limiter.threshold.log10(),
                )
            } else {
                (0.0, 0.0, 0.0, 1.0, -0.2)
            };

        let preset = OrchestriaPreset::from_active_state(
            name.to_string(),
            profile.preamp_db,
            volume_boost_db,
            balance,
            tube_warmth,
            spatial_width,
            limiter_ceiling_db,
            self.band_gains,
            Some(text.to_string()),
        );

        let _ = save_preset_to_disk(&preset);
        let new_mastering = preset.to_mastering_preset();
        let _ = save_mastering_preset_to_disk(&new_mastering);
        if let Some(pos) = self.mastering_presets.iter().position(|p| p.name == new_mastering.name) {
            self.mastering_presets[pos] = new_mastering;
            self.selected_mastering_preset_idx = pos;
            self.active_mastering_preset_idx = pos;
        } else {
            self.mastering_presets.push(new_mastering);
            self.selected_mastering_preset_idx = self.mastering_presets.len() - 1;
            self.active_mastering_preset_idx = self.mastering_presets.len() - 1;
        }
        self.sync_dsp_telemetry();

        self.profiles.push(profile.clone());
        self.selected_profile_idx = self.profiles.len() - 1;
        self.profile_list_state.select(Some(self.selected_profile_idx));

        if let Ok(mut pipe) = self.streamer.pipeline.lock() {
            pipe.preamp_db = profile.preamp_db;
            pipe.crossfader.update_filters(&profile.filters, sr);
        }
        self.streamer.publish_pipeline_params();

        self.set_status(&format!("Imported Squiglink preset: '{}' ({} filters)", name, profile.filters.len()));
    }

    /// Download and parse parametric preset from a remote URL.
    pub async fn download_preset_from_url(&mut self, name: &str, url: &str) {
        if let PresetModalState::DownloadUrl { ref mut is_loading, .. } = self.preset_modal {
            *is_loading = true;
        }
        self.set_status(&format!("Fetching preset '{}' from {}...", name, url));
        match download_raw_preset(url).await {
            Ok(text) => {
                self.import_squiglink_preset(name, &text);
                self.preset_modal = PresetModalState::Hidden;
                self.set_status(&format!("Downloaded & applied preset '{}'!", name));
            }
            Err(e) => {
                if let PresetModalState::DownloadUrl { ref mut status_msg, ref mut is_loading, .. } = self.preset_modal {
                    *status_msg = Some(format!("Error: {}", e));
                    *is_loading = false;
                } else {
                    self.set_status(&format!("Preset download error: {}", e));
                }
            }
        }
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
            .jobs
            .iter()
            .filter(|j| {
                matches!(
                    j.phase,
                    crate::ui::downloader::JobPhase::Queued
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
            self.downloader.poll_updates();

            // Poll background streaming hub worker updates
            self.streaming_hub.poll_stream_worker();

            // Poll Soulseek live login worker (Native primary + silent slskd fallback)
            if let Some(NicotineModalAction::SelectAccount(acc)) = self.nicotine_modal.poll_connect_worker() {
                self.downloader.active_soulseek_user = Some(acc.username.clone());
                self.set_status(&format!(
                    "Verified & connected to Soulseek as '@{}'.",
                    acc.username
                ));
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
                            self.set_status(&format!("Sound Engine installed (activation notice: {})", e));
                        }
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
                    self.set_status("OS restart canceled or unavailable; restart manually when ready.");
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
                || self.nicotine_modal.is_open;
            let busy_for_auto_relaunch = self.streamer.player.is_playing()
                || self.downloader.jobs.iter().any(|j| {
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
                || self.downloader.deep_search_running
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
                        if matches!(next, Event::Mouse(m) if matches!(m.kind, MouseEventKind::Moved)) {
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
                    Event::Paste(text) => {
                        if self.nicotine_modal.is_open && !self.nicotine_modal.is_connecting {
                            let clean = text.trim();
                            if self.nicotine_modal.view_mode == crate::ui::nicotine_modal::NicotineModalView::ManualEntry {
                                if self.nicotine_modal.manual_field == 0 {
                                    self.nicotine_modal.manual_username.push_str(clean);
                                } else {
                                    self.nicotine_modal.manual_password.push_str(clean);
                                }
                            } else if self.nicotine_modal.view_mode == crate::ui::nicotine_modal::NicotineModalView::Candidates {
                                self.nicotine_modal.query_input.push_str(clean);
                            }
                        } else if self.preset_modal.is_active() {
                            self.preset_modal.paste_text(&text);
                        } else if self.active_mode == WorkstationMode::Downloader {
                            self.downloader.paste(&text);
                        } else if self.active_mode == WorkstationMode::StreamingHub {
                            self.streaming_hub.paste(&text);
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
                        if key.kind != KeyEventKind::Press {
                            continue;
                        }

                        // Instant full-screen repaint on Ctrl+L
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && matches!(key.code, KeyCode::Char('l') | KeyCode::Char('L'))
                        {
                            let _ = terminal.clear();
                            self.set_status("Screen refreshed.");
                            continue;
                        }

                        // -2. If Exit Confirmation Modal is open, intercept all keys
                        if self.exit_confirm.is_open {
                            match self.exit_confirm.handle_key(key.code, key.modifiers) {
                                crate::ui::exit_modal::ExitConfirmAction::ConfirmExit => {
                                    self.streamer.terminate();
                                    break;
                                }
                                crate::ui::exit_modal::ExitConfirmAction::Cancel
                                | crate::ui::exit_modal::ExitConfirmAction::None => {}
                            }
                            continue;
                        }

                        // -1. If Right-Click Context Menu is open, intercept navigation & selection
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
                                            break;
                                        }
                                    }
                                }
                                _ => {
                                    self.context_menu = None;
                                }
                            }
                            continue;
                        }

                        // -0.5. If Keybinds Popup is open, intercept navigation & quick actions
                        if self.keybinds_modal.is_open {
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
                            continue;
                        }

                        // 0. If Command Bar is open, intercept command line keys
                        if self.command_bar.is_open {
                            if let Some(cmd) = self.command_bar.handle_key(key.code) {
                                self.execute_command(&cmd);
                                if self.quit_requested {
                                    self.streamer.terminate();
                                    break;
                                }
                            }
                            continue;
                        }

                        // 1. If Preset Modal is active, intercept all modal keys
                        if self.preset_modal.is_active() {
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
                            continue;
                        }

                        // 1b. If Acoustic Gear Profiling Wizard modal is open, intercept wizard keys
                        if self.gear_modal.is_open {
                            if let Some(profile) = self.gear_modal.handle_key(key.code) {
                                let _ = crate::autoeq::storage::save_gear_for_transducer(&profile);
                                self.gear_profile = profile;
                                self.apply_mastering_preset_index(self.active_mastering_preset_idx);
                                self.set_status(&format!(
                                    "Acoustic Gear Calibrated: \"{}\" ({})",
                                    self.gear_profile.name, self.gear_profile.driver_summary()
                                ));
                            }
                            continue;
                        }

                        // 1c. If Setup & Dependency Health Wizard is open, intercept wizard keys
                        if self.setup_modal.is_open {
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
                                crate::ui::setup_modal::SetupModalAction::RequestAppQuit => {
                                    self.streamer.terminate();
                                    break;
                                }
                                crate::ui::setup_modal::SetupModalAction::TriggerOsReboot => {
                                    if crate::driver::trigger_system_reboot().is_ok() {
                                        self.streamer.terminate();
                                        break;
                                    }
                                    self.set_status("OS restart canceled or unavailable; restart manually when ready.");
                                }
                            }
                            continue;
                        }

                        // 1d. If Auto-Update / What's New Popup is visible, intercept its keys
                        if self.update_modal.is_visible() {
                            match self.update_modal.handle_key(key) {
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
                            continue;
                        }

                        // Global Ctrl+U hotkey: open pending update popup or check for updates now
                        if key.modifiers.contains(KeyModifiers::CONTROL)
                            && (key.code == KeyCode::Char('u') || key.code == KeyCode::Char('U'))
                        {
                            if let crate::ui::update_modal::UpdateModalAction::StatusUpdate(msg) =
                                self.update_modal.open_or_check_now()
                            {
                                self.set_status(&msg);
                            }
                            continue;
                        }

                        // 2. If Downloader is actively capturing input or has an interactive modal open, DO NOT intercept global character hotkeys
                        if self.active_mode == WorkstationMode::Downloader
                            && self.downloader.is_capturing_input()
                        {
                            if key.modifiers.contains(KeyModifiers::CONTROL) && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C')) {
                                self.streamer.terminate();
                                break;
                            }
                            // Allow `?` to open Keybinds modal from Release Picker when not typing filter/manual search
                            if key.code == KeyCode::Char('?')
                                && self.downloader.show_lossless_selector
                                && !self.downloader.is_filtering_lossless
                                && !self.downloader.show_manual_entry_modal
                            {
                                self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                                continue;
                            }
                            self.downloader.handle_key(key.code);
                            self.sync_downloader_eq();
                            continue;
                        }

                        // 2c. If StreamingHub is active and user presses Ctrl+V, paste directly from clipboard
                        if self.active_mode == WorkstationMode::StreamingHub
                            && key.modifiers.contains(KeyModifiers::CONTROL)
                            && (key.code == KeyCode::Char('v') || key.code == KeyCode::Char('V'))
                        {
                            self.streaming_hub.paste_from_clipboard();
                            continue;
                        }

                        // 2d. If StreamingHub is capturing search input, route directly
                        if self.active_mode == WorkstationMode::StreamingHub
                            && self.streaming_hub.is_capturing_input()
                        {
                            if key.modifiers.contains(KeyModifiers::CONTROL) && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C')) {
                                self.streamer.terminate();
                                break;
                            }
                            self.streaming_hub.handle_key(key.code);
                            continue;
                        }

                        // 2d. If Nicotine Modal is open, intercept candidate browser keys
                        if self.nicotine_modal.is_open {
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
                                        self.set_status(&format!("Verified Soulseek account: {} ({})", acc.username, acc.source));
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
                                        if let Some(acc) = self.nicotine_modal.accounts.get(self.nicotine_modal.selected_account_idx).cloned() {
                                            self.set_status(&format!("Reconnecting to Soulseek as '{}'...", acc.username));
                                            self.nicotine_modal.start_connect(acc);
                                        } else {
                                            self.set_status("No Soulseek account configured. Press [M] to sign in.");
                                            self.nicotine_modal.rescan();
                                        }
                                    }
                                }
                            }
                            continue;
                        }

                        // 3. If Startup Mode Modal is open, intercept selection keys
                        if self.mode_modal.is_open {
                            match key.code {
                                KeyCode::Char('1') => {
                                    self.active_mode = WorkstationMode::Downloader;
                                    self.mode_modal.is_open = false;
                                    self.set_status("Workspace: Downloads");
                                }
                                KeyCode::Char('2') => {
                                    self.active_mode = WorkstationMode::SystemEq;
                                    self.mode_modal.is_open = false;
                                    self.set_status("Workspace: EQ & Sound");
                                }
                                KeyCode::Char('3') => {
                                    self.active_mode = WorkstationMode::StreamingHub;
                                    self.mode_modal.is_open = false;
                                    self.set_status("Workspace: Stream");
                                }
                                KeyCode::Up => {
                                    self.mode_modal.selected_index = if self.mode_modal.selected_index == 0 { 2 } else { self.mode_modal.selected_index - 1 };
                                }
                                KeyCode::Down => {
                                    self.mode_modal.selected_index = (self.mode_modal.selected_index + 1) % 3;
                                }
                                KeyCode::Enter => {
                                    self.active_mode = self.mode_modal.current_mode();
                                    self.mode_modal.is_open = false;
                                    self.set_status(&format!("Workspace: {:?}", self.active_mode));
                                }
                                KeyCode::Esc => {
                                    self.mode_modal.is_open = false;
                                }
                                KeyCode::Char('q') | KeyCode::Char('Q') => {
                                    self.open_exit_confirm();
                                }
                                KeyCode::Char('c') | KeyCode::Char('C') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                                _ => {}
                            }
                            continue;
                        }

                        // 4. Global Hotkeys
                        if key.modifiers.contains(KeyModifiers::CONTROL) && (key.code == KeyCode::Char('c') || key.code == KeyCode::Char('C')) {
                            break;
                        }

                        // Global DAC Mimicker Hotkey: Ctrl+D / F6 (Forward), Ctrl+Shift+D / Shift+F6 (Reverse)
                        // Note: bare 'D' / Shift+D is intentionally NOT intercepted here so deleting items works reliably.
                        let is_dac_hotkey = match key.code {
                            KeyCode::F(6) => true,
                            KeyCode::Char('d') | KeyCode::Char('D') if key.modifiers.contains(KeyModifiers::CONTROL) => true,
                            _ => false,
                        };

                        if is_dac_hotkey && !self.is_capturing_text_input() {
                            let reverse = (key.modifiers.contains(KeyModifiers::SHIFT) && key.modifiers.contains(KeyModifiers::CONTROL))
                                || (key.code == KeyCode::F(6) && key.modifiers.contains(KeyModifiers::SHIFT));
                            let new_flavor = if reverse {
                                self.streamer.cycle_dac_flavor_reverse()
                            } else {
                                self.streamer.cycle_dac_flavor()
                            };
                            self.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
                            continue;
                        }

                        // Preset Management Hotkeys (Shift+S, Shift+I, Shift+U, Shift+R)
                        // Active only in SystemEq mode to prevent overriding Downloader keys (such as 'S' for Advanced Search)
                        if self.active_mode == WorkstationMode::SystemEq {
                            if (key.modifiers.contains(KeyModifiers::SHIFT) && (key.code == KeyCode::Char('S') || key.code == KeyCode::Char('s')))
                                || key.code == KeyCode::Char('S')
                            {
                                self.preset_modal = PresetModalState::new_save_current();
                                continue;
                            }
                            if (key.modifiers.contains(KeyModifiers::SHIFT) && (key.code == KeyCode::Char('I') || key.code == KeyCode::Char('i')))
                                || key.code == KeyCode::Char('I')
                            {
                                self.preset_modal = PresetModalState::new_import_squiglink();
                                continue;
                            }
                            if (key.modifiers.contains(KeyModifiers::SHIFT) && (key.code == KeyCode::Char('U') || key.code == KeyCode::Char('u')))
                                || key.code == KeyCode::Char('U')
                            {
                                self.preset_modal = PresetModalState::new_download_url();
                                continue;
                            }

                            if (key.modifiers.contains(KeyModifiers::SHIFT) && (key.code == KeyCode::Char('R') || key.code == KeyCode::Char('r')))
                                || key.code == KeyCode::Char('R')
                            {
                                self.reset_all_settings();
                                continue;
                            }
                        }
                        match key.code {
                            KeyCode::Char('q') | KeyCode::Char('Q') => {
                                self.open_exit_confirm();
                                continue;
                            }
                            KeyCode::Char('x') | KeyCode::Char('X') if !self.is_capturing_text_input() => {
                                let (_, msg) = self.streamer.toggle_input_capture();
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('G') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                                let (_, msg) = self.streamer.toggle_game_mode();
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('M') => {
                                let (_, msg) = self.streamer.toggle_input_capture();
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('m') if key.modifiers.contains(KeyModifiers::SHIFT) => {
                                let (_, msg) = self.streamer.toggle_input_capture();
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('m') if !key.modifiers.contains(KeyModifiers::SHIFT) => {
                                self.mode_modal.toggle();
                                continue;
                            }
                            KeyCode::Char('?')
                                if !self.is_capturing_text_input()
                                    || (self.active_mode == WorkstationMode::Downloader
                                        && self.downloader.show_lossless_selector
                                        && !self.downloader.is_filtering_lossless
                                        && !self.downloader.show_manual_entry_modal) =>
                            {
                                let cat = self.active_keybinds_category();
                                self.keybinds_modal.toggle(cat);
                                continue;
                            }
                            KeyCode::Char(':') if !self.is_capturing_text_input() => {
                                self.command_bar.open();
                                continue;
                            }
                            KeyCode::F(4) => {
                                self.nicotine_modal.is_open = !self.nicotine_modal.is_open;
                                self.set_status("Toggled Nicotine+ Lossless Candidate Browser.");
                                continue;
                            }
                            KeyCode::F(12) if !self.is_capturing_text_input() => {
                                self.setup_modal.open();
                                self.set_status("Opened System Setup & Dependency Health Wizard.");
                                continue;
                            }
                            KeyCode::F(5) if !self.is_capturing_text_input() => {
                                self.nicotine_modal.rescan();
                                if let Some(acc) = self
                                    .nicotine_modal
                                    .accounts
                                    .get(self.nicotine_modal.selected_account_idx)
                                    .cloned()
                                {
                                    self.set_status(&format!("Reconnecting to Soulseek as '{}'...", acc.username));
                                    self.nicotine_modal.start_connect(acc);
                                } else {
                                    self.set_status("No saved Soulseek account found. Press [A] -> [M] to sign in.");
                                }
                                continue;
                            }
                            KeyCode::Char('n') | KeyCode::Char('N')
                                if self.active_mode == WorkstationMode::SystemEq
                                    || (self.active_mode == WorkstationMode::Downloader && !self.downloader.is_capturing_input() && self.downloader.focused_field != 0) =>
                            {
                                self.nicotine_modal.is_open = true;
                                self.set_status("Opened Nicotine+ Lossless Candidate Browser.");
                                continue;
                            }
                            KeyCode::Char('a') | KeyCode::Char('A')
                                if (self.active_mode == WorkstationMode::SystemEq && self.active_tab != 2)
                                    || (self.active_mode == WorkstationMode::Downloader && !self.downloader.is_capturing_input()) =>
                            {
                                self.nicotine_modal.open_accounts();
                                self.set_status("Opened Soulseek Account Discovery & Manager.");
                                continue;
                            }
                            KeyCode::Char('t') | KeyCode::Char('T') => {
                                self.theme.cycle();
                                self.set_status(&format!("Theme: {}", self.theme.name));
                                continue;
                            }
                            KeyCode::Char('v') | KeyCode::Char('V')
                                if !(self.active_mode == WorkstationMode::SystemEq && self.active_tab == 3) =>
                            {
                                self.visuals.cycle_mode();
                                self.set_status(&format!("Visual Graph: {}", self.visuals.mode.label()));
                                continue;
                            }
                            KeyCode::Char('s') if self.active_mode == WorkstationMode::SystemEq && self.active_tab != 3 && !key.modifiers.contains(KeyModifiers::SHIFT) => {
                                let (_, msg) = self.streamer.cycle_sync_mode(true);
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('b') | KeyCode::Char('B') if self.active_mode == WorkstationMode::SystemEq => {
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
                                continue;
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
                                continue;
                            }
                            KeyCode::Char('e') | KeyCode::Char('E') if self.active_mode == WorkstationMode::SystemEq => {
                                let (_, msg) = self.streamer.cycle_engine_mode();
                                self.sync_active_transducer_gear();
                                self.set_status(&msg);
                                continue;
                            }
                            KeyCode::Char('i') if self.active_mode == WorkstationMode::SystemEq && !key.modifiers.contains(KeyModifiers::SHIFT) => {
                                let dev = self.streamer.cycle_input_device();
                                self.set_status(&format!("Input Capture Device switched to: [{}]", dev));
                                continue;
                            }
                            KeyCode::Char('d') if self.active_mode == WorkstationMode::SystemEq && !key.modifiers.contains(KeyModifiers::SHIFT) => {
                                let dev = self.streamer.cycle_output_device();
                                self.sync_active_transducer_gear();
                                self.set_status(&format!("Output Playback Device switched to: [{}] (Acoustic Gear: {})", dev, self.gear_profile.name));
                                continue;
                            }
                            KeyCode::Char('f') | KeyCode::Char('F')
                                if self.active_mode == WorkstationMode::SystemEq && self.active_tab == 2 =>
                            {
                                let (dev, changed) = self.streamer.rescan_output_devices(true);
                                self.sync_active_transducer_gear();
                                if changed {
                                    self.set_status(&format!("Rescanned hardware bus -> Active Output switched to [{}]", dev));
                                } else {
                                    self.set_status(&format!("Hardware bus rescanned: [{}] active ({} outputs detected)", dev, AudioStreamer::available_output_names().len()));
                                }
                                continue;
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
                                continue;
                            }
                            KeyCode::Char('r')
                                if self.active_mode == WorkstationMode::SystemEq
                                    && self.active_tab == 2
                                    && !key.modifiers.contains(KeyModifiers::SHIFT) =>
                            {
                                self.streamer.force_resync();
                                self.set_status("Pure Rust Master Clock PLL forced re-sync (Phase & Cushion reset)");
                                continue;
                            }
                            _ => {}
                        }

                        // 3. Mode-Specific Key Handlers
                        match self.active_mode {
                            WorkstationMode::Downloader => {
                                self.downloader.handle_key(key.code);
                                self.sync_downloader_eq();
                            }
                            WorkstationMode::SystemEq => {
                                match key.code {
                                    KeyCode::Char('1') => self.active_tab = 0,
                                    KeyCode::Char('2') => self.active_tab = 1,
                                    KeyCode::Char('3') => self.active_tab = 2,
                                    KeyCode::Char('4') => self.active_tab = 3,
                                    KeyCode::Char('5') => self.active_tab = 4,
                                    KeyCode::Tab if self.active_tab != 1 && self.active_tab != 3 => {
                                        self.active_tab = (self.active_tab + 1) % 5;
                                    }
                                    _ => self.handle_tab_key(key.code),
                                }
                            }
                            WorkstationMode::StreamingHub => {
                                match key.code {
                                    KeyCode::Char('e') | KeyCode::Char('E') if !self.streaming_hub.is_editing_search => {
                                        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
                                        self.cycle_mastering_preset(!shift);
                                        if let Some(p) = self.mastering_presets.get(self.active_mastering_preset_idx) {
                                            self.streaming_hub.status_message = format!("Live System EQ Preset [E]: [{:02}/{:02}] {} ({})",
                                                self.active_mastering_preset_idx + 1, self.mastering_presets.len(), p.name, p.target);
                                        }
                                    }
                                    _ => {
                                        self.streaming_hub.handle_key(key.code);
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if last_tick.elapsed() >= tick_rate {
                last_tick = Instant::now();
            }
        }

        // Clean teardown
        crate::harvest::soulseek::SoulseekOrchestrator::global()
            .disconnect_with_timeout(Duration::from_secs(2))
            .await;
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

        if self.restart_requested_after_exit {
            crate::harvest::updater::restart_into_updated_binary()?;
        }

        Ok(())
    }

    fn handle_tab_key(&mut self, code: KeyCode) {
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
            3 => match code {
                KeyCode::Char('g') | KeyCode::Char('G') => {
                    self.gear_modal.open(&self.gear_profile);
                }
                KeyCode::Left | KeyCode::PageUp => {
                    self.selected_mastering_preset_idx = self.selected_mastering_preset_idx.saturating_sub(1);
                }
                KeyCode::Right | KeyCode::PageDown => {
                    if self.selected_mastering_preset_idx + 1 < self.mastering_presets.len() {
                        self.selected_mastering_preset_idx += 1;
                    }
                }
                KeyCode::Up => {
                    self.selected_mastering_preset_idx = self.selected_mastering_preset_idx.saturating_sub(1);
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
                KeyCode::Char('v') | KeyCode::Char('V') | KeyCode::Char('f') | KeyCode::Char('F') => {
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
            },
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
            }
            _ => {}
        }
    }

    fn cycle_mastering_control(&mut self, forward: bool) {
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
                    pipe.enhancer.air_clarity_db = (pipe.enhancer.air_clarity_db + step).clamp(0.0, 6.0);
                    pipe.enhancer.rebuild_filters();
                }
                3 => {
                    // Sub-Bass Punch: 0.0 to +6.0 dB
                    let step = if forward { 0.5 } else { -0.5 };
                    pipe.enhancer.bass_punch_db = (pipe.enhancer.bass_punch_db + step).clamp(0.0, 6.0);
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
                    // True-Peak Brickwall Limiter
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
                        pipe.enhancer.pultec_low_boost = (pipe.enhancer.pultec_low_boost + step).clamp(0.0, 5.0);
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
    fn set_mastering_slider_ratio(&mut self, ctrl_idx: usize, ratio: f32) -> bool {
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

    fn render(&mut self, f: &mut ratatui::Frame) {
        let snap = self.streamer.telemetry_snapshot();
        let (spectrum, peak_l, peak_r, phase) = (
            snap.spectrum_32,
            snap.peak_left_db,
            snap.peak_right_db,
            snap.phase_correlation,
        );

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Top Header with clickable workspace tabs
                Constraint::Min(12),   // Workspace body (maximum space!)
                Constraint::Length(1), // Minimal 1-line status bar + [ Keybinds ] button
            ])
            .split(f.area());

        self.render_header(f, chunks[0]);

        match self.active_mode {
            WorkstationMode::Downloader => {
                self.downloader.live_spectrum = spectrum;
                self.downloader.render(f, chunks[1], &self.theme);
            }
            WorkstationMode::StreamingHub => {
                self.streaming_hub.live_spectrum = spectrum;
                self.sync_dsp_telemetry();
                self.streaming_hub.render(f, chunks[1], &self.theme);
            }
            WorkstationMode::SystemEq => {
                let eq_chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3), // Tabs
                        Constraint::Min(9),    // Tab contents
                    ])
                    .split(chunks[1]);

                self.render_tabs(f, eq_chunks[0]);

                match self.active_tab {
                    0 => self.render_graphic_eq(f, eq_chunks[1]),
                    1 => self.render_mastering(f, eq_chunks[1]),
                    2 => self.render_routing(f, eq_chunks[1]),
                    3 => self.render_autoeq_browser(f, eq_chunks[1]),
                    4 => {
                        self.system_eq_hitboxes.visuals_area = eq_chunks[1];
                        let gains = self.band_gains;
                        self.visuals.render(f, eq_chunks[1], &self.theme, &spectrum, peak_l, peak_r, phase, &gains);
                    }
                    _ => {}
                }
            }
        }

        self.render_bottom_bar(f, chunks[2]);

        // Render Mode Modal on top if open
        if self.mode_modal.is_open {
            self.mode_modal.render(f, f.area(), &self.theme);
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

    fn render_header(&mut self, f: &mut ratatui::Frame, area: Rect) {
        self.header_mode_hitboxes.clear();
        self.header_hitboxes = HeaderHitboxes::default();

        let snap = self.streamer.telemetry_snapshot();
        let clipping = snap.peak_left_db >= -0.01 || snap.peak_right_db >= -0.01;
        let bypass = self
            .streamer
            .pipeline
            .lock()
            .map(|pipe| pipe.bypass)
            .unwrap_or(false);

        // Top border: ORCHESTRIA + clickable workspace pills (transparent colored text only)
        let mut title_spans: Vec<Span> = Vec::new();
        title_spans.push(Span::styled(
            " ORCHESTRIA ",
            Style::default()
                .fg(self.theme.primary)
                .add_modifier(Modifier::BOLD),
        ));
        title_spans.push(Span::styled("── ", Style::default().fg(self.theme.border)));

        let mut tx = area.x + 1 + " ORCHESTRIA ── ".chars().count() as u16;
        let modes = [
            (WorkstationMode::Downloader, "Downloads"),
            (WorkstationMode::SystemEq, "EQ & Sound"),
            (WorkstationMode::StreamingHub, "Stream"),
        ];
        for (mode, label) in modes {
            let active = self.active_mode == mode;
            let pill = if active {
                format!("[▸ {}]", label)
            } else {
                format!(" {} ", label)
            };
            let w = pill.chars().count() as u16;
            if tx + w < area.x + area.width.saturating_sub(1) {
                self.header_mode_hitboxes.push((Rect::new(tx, area.y, w, 1), mode));
                let style = if active {
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.theme.text_dim)
                };
                title_spans.push(Span::styled(pill, style));
                title_spans.push(Span::raw("  "));
                tx = tx.saturating_add(w + 2);
            }
        }

        // Inside line: clickable status controls (transparent colored text only, exact hitbox tracking)
        let row_y = area.y.saturating_add(1);
        let max_x = area.x.saturating_add(area.width.saturating_sub(1));
        let mut cx = area.x.saturating_add(2); // left border + leading space

        let health = self.streamer.health_state();
        let (sound_text, sound_style) = if self.streamer.is_input_capture_enabled() {
            match health {
                crate::dsp::AudioHealthState::Smooth => (
                    "[● Sound: Smooth]".to_string(),
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::SmoothExtraCushion => (
                    "[● Sound: Smooth (Extra Cushion)]".to_string(),
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::Connecting => (
                    "[◌ Sound: Connecting...]".to_string(),
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::Reconnecting => (
                    "[◌ Sound: Reconnecting...]".to_string(),
                    Style::default()
                        .fg(self.theme.warning)
                        .add_modifier(Modifier::BOLD),
                ),
                crate::dsp::AudioHealthState::AppOnlyFallback(_) => (
                    "[○ Sound: App-Only EQ]".to_string(),
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
            }
        } else {
            (
                "[○ Sound: App-Only EQ]".to_string(),
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )
        };
        let sound_w = sound_text.chars().count() as u16;
        if cx + sound_w <= max_x {
            self.header_hitboxes.btn_sound_engine = Rect::new(cx, row_y, sound_w, 1);
        }
        cx = cx.saturating_add(sound_w);

        let sep = "  ·  ";
        let sep_w = sep.chars().count() as u16;
        cx = cx.saturating_add(sep_w);

        let cur_dac = self.streamer.current_dac_flavor();
        let dac_text = format!("[DAC: {}]", cur_dac.short_label());
        let dac_w = dac_text.chars().count() as u16;
        if cx + dac_w <= max_x {
            self.header_hitboxes.btn_dac = Rect::new(cx, row_y, dac_w, 1);
        }
        cx = cx.saturating_add(dac_w + sep_w);

        let theme_text = format!("[Theme: {}]", self.theme.name);
        let theme_w = theme_text.chars().count() as u16;
        if cx + theme_w <= max_x {
            self.header_hitboxes.btn_theme = Rect::new(cx, row_y, theme_w, 1);
        }
        cx = cx.saturating_add(theme_w + sep_w);

        let (dsp_text, dsp_style) = if bypass {
            (
                "[Bypass]".to_string(),
                Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD),
            )
        } else if clipping {
            (
                "[Clipping!]".to_string(),
                Style::default().fg(self.theme.error).add_modifier(Modifier::BOLD),
            )
        } else {
            (
                "[Clean]".to_string(),
                Style::default().fg(self.theme.success).add_modifier(Modifier::BOLD),
            )
        };
        let dsp_w = dsp_text.chars().count() as u16;
        if cx + dsp_w <= max_x {
            self.header_hitboxes.btn_dsp_status = Rect::new(cx, row_y, dsp_w, 1);
        }
        cx = cx.saturating_add(dsp_w);

        let mut spans = vec![
            Span::raw(" "),
            Span::styled(sound_text, sound_style),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(dac_text, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(theme_text, Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)),
            Span::styled(sep, Style::default().fg(self.theme.text_dim)),
            Span::styled(dsp_text, dsp_style),
        ];

        {
            let has_pending = self.update_modal.has_pending_badge();
            let upd_text = self.update_modal.header_badge_label();
            let upd_w = upd_text.chars().count() as u16;
            let right_end = max_x.saturating_sub(1);
            let style = if has_pending {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            if cx.saturating_add(2 + upd_w) <= right_end {
                let pad = right_end.saturating_sub(cx).saturating_sub(upd_w);
                spans.push(Span::raw(" ".repeat(pad as usize)));
                let upd_x = cx.saturating_add(pad);
                self.header_hitboxes.btn_update = Rect::new(upd_x, row_y, upd_w, 1);
                spans.push(Span::styled(upd_text, style));
            } else if has_pending || cx.saturating_add(1 + upd_w) <= max_x {
                spans.push(Span::raw(" "));
                let upd_x = cx.saturating_add(1);
                if upd_x + upd_w <= max_x {
                    self.header_hitboxes.btn_update = Rect::new(upd_x, row_y, upd_w, 1);
                }
                spans.push(Span::styled(upd_text, style));
            }
        }

        let block = Block::default()
            .title(Line::from(title_spans))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let p = Paragraph::new(Line::from(spans))
            .block(block)
            .alignment(Alignment::Left);
        f.render_widget(p, area);
    }

    fn render_tabs(&mut self, f: &mut ratatui::Frame, area: Rect) {
        self.system_eq_hitboxes = SystemEqHitboxes::default();
        let compact = area.width < 102;
        let labels = if compact {
            [
                "[1] EQ",
                "[2] Enhancer",
                "[3] Output",
                "[4] Presets",
                "[5] Visuals",
            ]
        } else {
            [
                "[1] 10-Band EQ",
                "[2] Sound Enhancer",
                "[3] Audio Output",
                "[4] Presets & Gear",
                "[5] Visuals",
            ]
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let mut spans: Vec<Span> = Vec::new();
        spans.push(Span::raw(" "));
        let mut x = inner.x.saturating_add(1);
        let max_x = inner.x.saturating_add(inner.width);
        let sep = if compact { " │ " } else { "  │  " };
        let sep_w = sep.chars().count() as u16;

        for (i, label) in labels.iter().enumerate() {
            let active = i == self.active_tab;
            let text = if active {
                format!("▸ {}", label)
            } else {
                format!("  {}", label)
            };
            let w = text.chars().count() as u16;
            if x + w <= max_x {
                self.system_eq_hitboxes.tabs[i] = Rect::new(x, inner.y, w, 1);
            }
            let style = if active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            spans.push(Span::styled(text, style));
            x = x.saturating_add(w);
            if i + 1 < labels.len() {
                spans.push(Span::styled(sep, Style::default().fg(self.theme.border)));
                x = x.saturating_add(sep_w);
            }
        }

        f.render_widget(Paragraph::new(Line::from(spans)), inner);
    }

    fn render_graphic_eq(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .title(" 10-BAND ISO GRAPHIC EQUALIZER RAILS (-12.0 dB to +12.0 dB) ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let labels = [
            "31Hz", "62Hz", "125Hz", "250Hz", "500Hz", "1kHz", "2kHz", "4kHz", "8kHz", "16kHz",
        ];

        let col_constraints = vec![Constraint::Ratio(1, 10); 10];
        let cols = Layout::default()
            .direction(Direction::Horizontal)
            .constraints(col_constraints)
            .split(inner);

        for i in 0..10 {
            self.system_eq_hitboxes.eq_band_cols[i] = cols[i];
            let is_sel = i == self.selected_band;
            let gain = self.band_gains[i];
            let label = labels[i];

            let border_color = if is_sel {
                self.theme.accent
            } else {
                self.theme.border
            };

            let gain_str = if gain > 0.0 {
                format!("+{:>4.1}dB", gain)
            } else if gain < 0.0 {
                format!("{:>5.1}dB", gain)
            } else {
                "  0.0dB".to_string()
            };

            let gain_color = if gain > 0.0 {
                self.theme.accent
            } else if gain < 0.0 {
                self.theme.secondary
            } else {
                self.theme.text
            };

            let height = cols[i].height.saturating_sub(4) as usize;
            let mut rail_lines = Vec::new();

            let norm_gain = ((gain + 12.0) / 24.0).clamp(0.0, 1.0);
            let knob_pos = if height > 0 {
                ((1.0 - norm_gain) * (height.saturating_sub(1) as f32)).round() as usize
            } else {
                0
            };

            for row in 0..height {
                let track_char = if row == knob_pos {
                    "[#]"
                } else if row == height / 2 {
                    "---"
                } else {
                    " | "
                };

                let style = if row == knob_pos {
                    Style::default()
                        .fg(if is_sel { self.theme.accent } else { self.theme.primary })
                        .add_modifier(Modifier::BOLD)
                } else if row == height / 2 {
                    Style::default().fg(self.theme.border)
                } else {
                    Style::default().fg(self.theme.text_dim)
                };

                rail_lines.push(Line::from(vec![Span::styled(track_char, style)]));
            }

            let col_block = Block::default()
                .title(label)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color));
            let col_inner = col_block.inner(cols[i]);
            f.render_widget(col_block, cols[i]);

            let col_chunks = Layout::default()
                .direction(Direction::Vertical)
                .constraints([
                    Constraint::Length(1), // Gain readout
                    Constraint::Min(1),    // Slider track
                ])
                .split(col_inner);

            let p_gain = Paragraph::new(gain_str)
                .alignment(Alignment::Center)
                .style(
                    Style::default()
                        .fg(gain_color)
                        .add_modifier(if is_sel { Modifier::BOLD } else { Modifier::empty() }),
                );
            f.render_widget(p_gain, col_chunks[0]);

            let p_rail = Paragraph::new(rail_lines).alignment(Alignment::Center);
            f.render_widget(p_rail, col_chunks[1]);
        }
    }

    fn render_mastering(&mut self, f: &mut ratatui::Frame, area: Rect) {
        // Keep category synced with selected_mastering_idx if changed externally
        if !mastering_controls_for_category(self.mastering_category)
            .contains(&self.selected_mastering_idx)
        {
            self.mastering_category = mastering_category_for_control(self.selected_mastering_idx);
        }

        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Top Sound Style & Character bar
                Constraint::Min(10),   // Main 2-column Sound Controls + Live Visuals
            ])
            .split(area);

        // =========================================================================
        // 1. TOP BAR: Sound Style & Character + Reset All (clickable ◀/▶ & pills)
        // =========================================================================
        let top_block = Block::default()
            .title(" Sound Style & Character ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let top_inner = top_block.inner(v_chunks[0]);
        f.render_widget(top_block, v_chunks[0]);

        let raw_preset_name = self
            .mastering_presets
            .get(self.active_mastering_preset_idx)
            .map(|p| p.name)
            .unwrap_or("Audiophile Reference");
        let clean_preset_name = raw_preset_name
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
        let preset_budget = if top_inner.width < 92 { 16 } else { 24 };
        let preset_display = truncate_text(clean_preset_name, preset_budget);

        let cur_dac = self.streamer.current_dac_flavor();
        let dac_display = truncate_text(cur_dac.short_label(), 18);

        let mut top_spans: Vec<Span> = Vec::new();
        let mut tx = top_inner.x;
        let top_max_x = top_inner.x.saturating_add(top_inner.width);
        let ty = top_inner.y;

        let push_text = |spans: &mut Vec<Span>, x: &mut u16, txt: String, style: Style| -> Rect {
            let w = txt.chars().count() as u16;
            let rect = if *x + w <= top_max_x {
                Rect::new(*x, ty, w, 1)
            } else {
                Rect::default()
            };
            spans.push(Span::styled(txt, style));
            *x = x.saturating_add(w);
            rect
        };

        push_text(
            &mut top_spans,
            &mut tx,
            " Style: ".to_string(),
            Style::default().fg(self.theme.text_dim),
        );
        self.system_eq_hitboxes.mastering_preset_prev = push_text(
            &mut top_spans,
            &mut tx,
            "◀ ".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_preset_label = push_text(
            &mut top_spans,
            &mut tx,
            preset_display,
            Style::default()
                .fg(self.theme.primary)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_preset_next = push_text(
            &mut top_spans,
            &mut tx,
            " ▶".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );

        push_text(
            &mut top_spans,
            &mut tx,
            "   ·   Sound Flavor: ".to_string(),
            Style::default().fg(self.theme.text_dim),
        );
        self.system_eq_hitboxes.mastering_dac_prev = push_text(
            &mut top_spans,
            &mut tx,
            "◀ ".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_dac_label = push_text(
            &mut top_spans,
            &mut tx,
            dac_display,
            Style::default()
                .fg(self.theme.secondary)
                .add_modifier(Modifier::BOLD),
        );
        self.system_eq_hitboxes.mastering_dac_next = push_text(
            &mut top_spans,
            &mut tx,
            " ▶".to_string(),
            Style::default()
                .fg(self.theme.accent)
                .add_modifier(Modifier::BOLD),
        );

        let reset_label = "[ Reset All ]";
        let reset_w = reset_label.chars().count() as u16;
        if tx.saturating_add(reset_w + 3) <= top_max_x {
            let gap = top_max_x.saturating_sub(tx + reset_w + 1);
            top_spans.push(Span::raw(" ".repeat(gap as usize)));
            tx = tx.saturating_add(gap);
            self.system_eq_hitboxes.mastering_reset_btn = push_text(
                &mut top_spans,
                &mut tx,
                reset_label.to_string(),
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            );
        }
        f.render_widget(Paragraph::new(Line::from(top_spans)), top_inner);

        // =========================================================================
        // 2. SNAPSHOT LIVE DSP & ENHANCER STATE
        // =========================================================================
        let snap = self.streamer.telemetry_snapshot();
        let (peak_l, peak_r, phase_corr) = (
            snap.peak_left_db,
            snap.peak_right_db,
            snap.phase_correlation,
        );
        let (
            w,
            t,
            a,
            b,
            mono_bass,
            cf,
            tape,
            tape_drive,
            pultec,
            pultec_air,
            pultec_low,
            trans,
            trans_atk,
            de,
            comp,
            bf,
            lim,
            loudness_contour,
            ms_matrix,
            radar_eq,
            spike_shield,
        ) = if let Ok(pipe) = self.streamer.pipeline.lock() {
            (
                pipe.enhancer.spatial_width,
                pipe.enhancer.tube_warmth,
                pipe.enhancer.air_clarity_db,
                pipe.enhancer.bass_punch_db,
                pipe.enhancer.mono_bass,
                pipe.enhancer.crossfeed,
                pipe.enhancer.tape_emulation,
                pipe.enhancer.tape_drive,
                pipe.enhancer.pultec_enabled,
                pipe.enhancer.pultec_air_boost,
                pipe.enhancer.pultec_low_boost,
                pipe.enhancer.transient_shaper,
                pipe.enhancer.transient_attack_db,
                pipe.enhancer.deharsh_enabled || pipe.enhancer.deesser_enabled,
                pipe.enhancer.comp_enabled,
                pipe.enhancer.subsonic_filter,
                pipe.limiter.enabled,
                pipe.enhancer.loudness_contour,
                pipe.enhancer.ms_matrix_enabled,
                pipe.enhancer.radar_eq,
                pipe.enhancer.spike_shield,
            )
        } else {
            (
                1.0,
                0.0,
                0.0,
                0.0,
                false,
                CrossfeedMode::Off,
                false,
                0.0,
                false,
                0.0,
                0.0,
                false,
                0.0,
                false,
                false,
                true,
                true,
                false,
                false,
                false,
                false,
            )
        };
        let game_mode = self.streamer.is_game_mode_enabled();
        let sys_wide = self.streamer.is_input_capture_enabled();

        // =========================================================================
        // 3. MAIN BODY: Left 52% Controls & Explainer / Right 48% Live Visuals
        // =========================================================================
        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(v_chunks[1]);

        // --- LEFT PANE: Categorized Sound Controls + 2-Line Friendly Explainer ---
        let left_block = Block::default()
            .title(" Sound Controls ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let left_inner = left_block.inner(h_chunks[0]);
        f.render_widget(left_block, h_chunks[0]);

        let about_h = if left_inner.height >= 13 { 4 } else { 3 };
        let left_parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),       // 4 category tabs
                Constraint::Length(1),       // Subtle divider
                Constraint::Min(5),          // Spacious control rows
                Constraint::Length(about_h), // Plain-English explainer card
            ])
            .split(left_inner);

        // Category tabs bar
        let cat_labels = if left_parts[0].width >= 58 {
            ["Tone & Space", "Polish & Clarity", "Analog & Depth", "Gaming"]
        } else {
            ["Tone", "Polish", "Analog", "Gaming"]
        };
        let mut cat_spans: Vec<Span> = Vec::new();
        cat_spans.push(Span::raw(" "));
        let mut cx = left_parts[0].x.saturating_add(1);
        let c_max_x = left_parts[0].x.saturating_add(left_parts[0].width);
        for (i, lbl) in cat_labels.iter().enumerate() {
            let active = i == self.mastering_category;
            let text = if active {
                format!("▸ {}", lbl)
            } else {
                format!("  {}", lbl)
            };
            let w_chars = text.chars().count() as u16;
            if cx + w_chars <= c_max_x {
                self.system_eq_hitboxes.mastering_cat_tabs[i] =
                    Rect::new(cx, left_parts[0].y, w_chars, 1);
            } else {
                self.system_eq_hitboxes.mastering_cat_tabs[i] = Rect::default();
            }
            let style = if active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            cat_spans.push(Span::styled(text, style));
            cx = cx.saturating_add(w_chars);
            if i + 1 < cat_labels.len() {
                let sep = " │ ";
                cat_spans.push(Span::styled(sep, Style::default().fg(self.theme.border)));
                cx = cx.saturating_add(sep.chars().count() as u16);
            }
        }
        f.render_widget(Paragraph::new(Line::from(cat_spans)), left_parts[0]);

        // Divider
        let div_rule = "─".repeat(left_parts[1].width.saturating_sub(2) as usize);
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(" {}", div_rule),
                Style::default().fg(self.theme.border),
            ))),
            left_parts[1],
        );

        // Control rows for the active category
        self.system_eq_hitboxes.mastering_rows.clear();
        let controls = mastering_controls_for_category(self.mastering_category);
        let rows_area = left_parts[2];
        let row_step: u16 = if rows_area.height >= (controls.len() as u16 * 2 + 2) {
            2
        } else {
            1
        };
        let label_w: usize = if rows_area.width >= 52 { 19 } else { 15 };
        let slider_w: usize = if rows_area.width >= 54 { 14 } else { 10 };

        let make_sleek_slider = |val: f32, min: f32, max: f32, width: usize| -> String {
            let ratio = ((val - min) / (max - min)).clamp(0.0, 1.0);
            let knob = (ratio * (width.saturating_sub(1)) as f32).round() as usize;
            let mut s = String::with_capacity(width * 3);
            for pos in 0..width {
                if pos < knob {
                    s.push('━');
                } else if pos == knob {
                    s.push('●');
                } else {
                    s.push('─');
                }
            }
            s
        };

        let mut row_lines: Vec<Line> = Vec::new();
        for (row_idx, &ctrl_idx) in controls.iter().enumerate() {
            let y = rows_area.y.saturating_add((row_idx as u16) * row_step);
            if y >= rows_area.y.saturating_add(rows_area.height) {
                break;
            }
            let is_sel = ctrl_idx == self.selected_mastering_idx;
            let prefix = if is_sel { " ▸ " } else { "   " };
            let name = mastering_friendly_name(ctrl_idx);
            let padded_name = format!(
                "{:<width$}",
                truncate_text(name, label_w),
                width = label_w
            );

            let (control_widget_str, value_str, is_active_fx, is_slider) = match ctrl_idx {
                0 => (
                    make_sleek_slider(w, 0.5, 2.0, slider_w),
                    format!("{:>3.0}%", w * 100.0),
                    (w - 1.0).abs() > 0.04,
                    true,
                ),
                1 => {
                    let lbl = if t > 0.35 {
                        "Rich"
                    } else if t > 0.15 {
                        "Warm"
                    } else if t > 0.02 {
                        "Subtle"
                    } else {
                        "Off"
                    };
                    (
                        make_sleek_slider(t, 0.0, 0.6, slider_w),
                        lbl.to_string(),
                        t > 0.02,
                        true,
                    )
                }
                2 => (
                    make_sleek_slider(a, 0.0, 6.0, slider_w),
                    if a > 0.05 {
                        format!("+{:.1} dB", a)
                    } else {
                        "Off".to_string()
                    },
                    a > 0.05,
                    true,
                ),
                3 => (
                    make_sleek_slider(b, 0.0, 6.0, slider_w),
                    if b > 0.05 {
                        format!("+{:.1} dB", b)
                    } else {
                        "Off".to_string()
                    },
                    b > 0.05,
                    true,
                ),
                5 => {
                    let pill = match cf {
                        CrossfeedMode::Off => "[ ○ Off ]",
                        CrossfeedMode::Subtle => "[ ● Gentle ]",
                        CrossfeedMode::Standard => "[ ● Natural ]",
                    };
                    (pill.to_string(), String::new(), cf != CrossfeedMode::Off, false)
                }
                9 => (
                    if de { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    de,
                    false,
                ),
                8 => {
                    let val = if trans { trans_atk } else { 0.0 };
                    (
                        make_sleek_slider(val, 0.0, 3.5, slider_w),
                        if trans && trans_atk > 0.05 {
                            format!("+{:.1} dB", trans_atk)
                        } else {
                            "Off".to_string()
                        },
                        trans && trans_atk > 0.05,
                        true,
                    )
                }
                13 => (
                    if loudness_contour { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    loudness_contour,
                    false,
                ),
                10 => (
                    if comp { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    comp,
                    false,
                ),
                12 => (
                    if lim { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    lim,
                    false,
                ),
                4 => (
                    if mono_bass { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    mono_bass,
                    false,
                ),
                6 => {
                    let pill = if !tape {
                        "[ ○ Off ]"
                    } else if tape_drive >= 1.4 {
                        "[ ● Warm ]"
                    } else {
                        "[ ● Soft ]"
                    };
                    (pill.to_string(), String::new(), tape, false)
                }
                7 => {
                    let pill = if !pultec || pultec_air <= 0.05 {
                        "[ ○ Off ]"
                    } else if pultec_air >= 2.5 {
                        "[ ● Bright ]"
                    } else {
                        "[ ● Gentle ]"
                    };
                    (
                        pill.to_string(),
                        if pultec && pultec_air > 0.05 {
                            format!("+{:.1} dB", pultec_air)
                        } else {
                            String::new()
                        },
                        pultec && pultec_air > 0.05,
                        false,
                    )
                }
                15 => (
                    make_sleek_slider(pultec_low, 0.0, 5.0, slider_w),
                    if pultec_low > 0.05 {
                        format!("+{:.1} dB", pultec_low)
                    } else {
                        "Off".to_string()
                    },
                    pultec_low > 0.05,
                    true,
                ),
                14 => (
                    if ms_matrix { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    ms_matrix,
                    false,
                ),
                11 => (
                    if bf { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    bf,
                    false,
                ),
                16 => (
                    if sys_wide { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    sys_wide,
                    false,
                ),
                17 => (
                    if game_mode { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    game_mode,
                    false,
                ),
                18 => (
                    if radar_eq { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    radar_eq,
                    false,
                ),
                19 => (
                    if spike_shield { "[ ● ON ]" } else { "[ ○ OFF ]" }.to_string(),
                    String::new(),
                    spike_shield,
                    false,
                ),
                _ => ("[ ○ OFF ]".to_string(), String::new(), false, false),
            };

            let name_style = if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            let widget_style = if is_slider {
                if is_sel {
                    Style::default()
                        .fg(self.theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else if is_active_fx {
                    Style::default().fg(self.theme.primary)
                } else {
                    Style::default().fg(self.theme.text_dim)
                }
            } else if is_active_fx {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else if is_sel {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            let val_style = if is_active_fx || is_sel {
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };

            let widget_x = rows_area.x.saturating_add((3 + label_w + 1) as u16);
            let widget_w = control_widget_str.chars().count() as u16;
            let full_row_rect = Rect::new(rows_area.x, y, rows_area.width, 1);
            let ctrl_rect = Rect::new(
                widget_x,
                y,
                widget_w.min(rows_area.x + rows_area.width - widget_x.min(rows_area.x + rows_area.width)),
                1,
            );
            self.system_eq_hitboxes
                .mastering_rows
                .push((ctrl_idx, full_row_rect, ctrl_rect));

            let mut spans = vec![
                Span::styled(prefix, name_style),
                Span::styled(padded_name, name_style),
                Span::raw(" "),
                Span::styled(control_widget_str, widget_style),
            ];
            if !value_str.is_empty() {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(value_str, val_style));
            }
            row_lines.push(Line::from(spans));
            if row_step == 2 {
                row_lines.push(Line::from(""));
            }
        }
        // Gentle interaction hint below controls if space permits
        if (row_lines.len() as u16) < rows_area.height {
            row_lines.push(Line::from(Span::styled(
                "   Click any slider or toggle · Scroll wheel to tune · Tab for categories",
                Style::default().fg(self.theme.text_dim),
            )));
        }
        f.render_widget(Paragraph::new(row_lines), rows_area);

        // Plain-English 2-Line Explainer Card
        let sel_name = mastering_friendly_name(self.selected_mastering_idx);
        let (what_it_does, best_for) = mastering_friendly_guide(self.selected_mastering_idx);
        let about_block = Block::default()
            .title(format!(" About: {} ", sel_name))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.secondary));
        let about_inner = about_block.inner(left_parts[3]);
        f.render_widget(about_block, left_parts[3]);
        let about_w = about_inner.width.saturating_sub(2) as usize;
        let about_lines = vec![
            Line::from(Span::styled(
                format!(" {}", truncate_text(what_it_does, about_w)),
                Style::default().fg(self.theme.text),
            )),
            Line::from(vec![
                Span::styled(" Best for: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(best_for, about_w.saturating_sub(10)),
                    Style::default().fg(self.theme.success),
                ),
            ]),
        ];
        f.render_widget(Paragraph::new(about_lines), about_inner);

        // =========================================================================
        // 4. RIGHT PANE: Live Sound Shape + Volume & Stereo Stage + Active Effects
        // =========================================================================
        let right_parts = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Min(7),    // Live Sound Shape (Braille Tone Curve)
                Constraint::Length(7), // Volume & Stereo Stage
                Constraint::Length(5), // Active Effects summary pills
            ])
            .split(h_chunks[1]);

        // --- CARD 1: Live Sound Shape (Smooth Braille Tone Curve) ---
        let shape_block = Block::default()
            .title(" Live Sound Shape ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let shape_inner = shape_block.inner(right_parts[0]);
        f.render_widget(shape_block, right_parts[0]);

        let curve_h = shape_inner.height.saturating_sub(2).max(2) as usize;
        let curve_w = shape_inner.width.saturating_sub(8).max(12) as usize;
        let mut tone_samples = VecDeque::with_capacity(curve_w);
        for i in 0..curve_w {
            let norm = i as f32 / (curve_w.saturating_sub(1).max(1)) as f32;
            // Smoothly sample effective 10-band EQ curve + enhancer bass/warmth/crispness/air
            let band_pos = norm * 9.0;
            let b0 = (band_pos.floor() as usize).min(9);
            let b1 = (b0 + 1).min(9);
            let frac = band_pos - b0 as f32;
            let eq_db = self.band_gains[b0] * (1.0 - frac) + self.band_gains[b1] * frac;

            let bass_env = (-((norm - 0.12) / 0.16).powi(2)).exp();
            let warm_env = (-((norm - 0.30) / 0.22).powi(2)).exp();
            let vocal_env = (-((norm - 0.56) / 0.16).powi(2)).exp();
            let air_env = (-((norm - 0.88) / 0.18).powi(2)).exp();

            let enhancer_db = bass_env * (b * 0.75 + pultec_low * 0.65)
                + warm_env * (t * 4.5 + if tape { tape_drive * 0.8 } else { 0.0 })
                + vocal_env * (if radar_eq { 3.5 } else { 0.0 })
                + air_env * (a * 0.75 + if pultec { pultec_air * 0.7 } else { 0.0 });
            tone_samples.push_back((eq_db * 0.5 + enhancer_db).clamp(-6.0, 6.0));
        }

        let mut shape_lines = render_braille_curve(
            &tone_samples,
            -6.0,
            6.0,
            curve_w,
            curve_h,
            [" +6 ", "  0 ", " -6 "],
            self.theme.primary,
            self.theme.accent,
            self.theme.text_dim,
            false,
            Some(0.0),
        );

        // Clean plain-English X-axis labels (Bass · Vocals · Sparkle)
        let axis_pad = curve_w.saturating_sub(20);
        let left_pad = axis_pad / 2;
        let right_pad = axis_pad.saturating_sub(left_pad);
        shape_lines.push(Line::from(Span::styled(
            format!(
                "       Bass{}Vocals{}Sparkle",
                " ".repeat(left_pad.max(1)),
                " ".repeat(right_pad.max(1))
            ),
            Style::default().fg(self.theme.text_dim),
        )));

        // Friendly tonal signature summary
        let bass_boost = b + pultec_low + self.band_gains[0].max(0.0) * 0.5;
        let high_boost = a + if pultec { pultec_air } else { 0.0 } + self.band_gains[9].max(0.0) * 0.5;
        let signature_label = if bass_boost > 2.5 && high_boost > 2.0 {
            "Fun & Lively (Full Bass + Sparkle)"
        } else if bass_boost > 2.5 {
            "Deep & Punchy Bass"
        } else if t > 0.15 || tape {
            "Warm & Smooth Analog"
        } else if high_boost > 2.0 || radar_eq {
            "Crisp & Detailed"
        } else if w > 1.15 || ms_matrix {
            "Wide & Open Soundstage"
        } else {
            "Balanced & Natural"
        };
        shape_lines.push(Line::from(vec![
            Span::styled("  Signature: ", Style::default().fg(self.theme.text_dim)),
            Span::styled(
                format!("● {}", signature_label),
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(shape_lines), shape_inner);

        // --- CARD 2: Volume & Stereo Stage ---
        let stage_block = Block::default()
            .title(" Volume & Stereo Stage ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let stage_inner = stage_block.inner(right_parts[1]);
        f.render_widget(stage_block, right_parts[1]);

        let bar_w = stage_inner.width.saturating_sub(24).clamp(10, 26) as usize;
        let make_level_bar = |db: f32| -> (String, &'static str, Color) {
            let ratio = ((db.clamp(-54.0, 0.0) + 54.0) / 54.0).clamp(0.0, 1.0);
            let filled = (ratio * bar_w as f32).round() as usize;
            let bar = format!(
                "{}{}",
                "▰".repeat(filled),
                "▱".repeat(bar_w.saturating_sub(filled))
            );
            if db >= -0.3 {
                (bar, "Too Loud!", self.theme.error)
            } else if db >= -8.0 {
                (bar, "Loud", self.theme.warning)
            } else if db > -48.0 {
                (bar, "Ideal", self.theme.success)
            } else {
                (bar, "Quiet", self.theme.text_dim)
            }
        };
        let (l_bar, l_word, l_col) = make_level_bar(peak_l);
        let (r_bar, r_word, r_col) = make_level_bar(peak_r);

        // Visual Stereo Stage Width Arc
        let half_arms = ((w - 0.5) / 1.5 * 8.0).round().clamp(2.0, 9.0) as usize;
        let stage_visual = format!(
            "◀{} ● {}▶",
            "━".repeat(half_arms),
            "━".repeat(half_arms)
        );
        let stage_word = if w >= 1.35 {
            format!("Extra Wide ({:.0}%)", w * 100.0)
        } else if w >= 1.1 {
            format!("Wide ({:.0}%)", w * 100.0)
        } else if w >= 0.9 {
            format!("Natural ({:.0}%)", w * 100.0)
        } else {
            format!("Focused ({:.0}%)", w * 100.0)
        };
        let balance_word = if phase_corr >= 0.7 {
            "Centered & Clean"
        } else if phase_corr >= 0.25 {
            "Spacious Stereo"
        } else if phase_corr >= 0.0 {
            "Very Wide Ambience"
        } else {
            "Check Stereo Balance"
        };

        let stage_lines = vec![
            Line::from(vec![
                Span::styled("  Left   ", Style::default().fg(self.theme.text_dim)),
                Span::styled(l_bar, Style::default().fg(l_col)),
                Span::styled(
                    format!("  {}", l_word),
                    Style::default().fg(l_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Right  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(r_bar, Style::default().fg(r_col)),
                Span::styled(
                    format!("  {}", r_word),
                    Style::default().fg(r_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled("  Stage  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    stage_visual,
                    Style::default()
                        .fg(self.theme.secondary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!("  {}", stage_word), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  Focus  ", Style::default().fg(self.theme.text_dim)),
                Span::styled(balance_word, Style::default().fg(self.theme.accent)),
            ]),
        ];
        f.render_widget(Paragraph::new(stage_lines), stage_inner);

        // --- CARD 3: Active Effects Summary Strip ---
        let mut active_tags: Vec<String> = Vec::new();
        if (w - 1.0).abs() > 0.04 {
            active_tags.push(format!("Room Width {:.0}%", w * 100.0));
        }
        if t > 0.02 {
            active_tags.push("Warmth".to_string());
        }
        if a > 0.05 {
            active_tags.push(format!("Crispness +{:.1}dB", a));
        }
        if b > 0.05 {
            active_tags.push(format!("Deep Bass +{:.1}dB", b));
        }
        if cf != CrossfeedMode::Off {
            active_tags.push("Headphone Relief".to_string());
        }
        if de {
            active_tags.push("Smooth Harshness".to_string());
        }
        if trans && trans_atk > 0.05 {
            active_tags.push("Punch".to_string());
        }
        if loudness_contour {
            active_tags.push("Evening Balance".to_string());
        }
        if comp {
            active_tags.push("Volume Glue".to_string());
        }
        if lim {
            active_tags.push("Clipping Shield".to_string());
        }
        if mono_bass {
            active_tags.push("Tight Bass".to_string());
        }
        if tape {
            active_tags.push("Tape Glow".to_string());
        }
        if pultec && pultec_air > 0.05 {
            active_tags.push("Silky Highs".to_string());
        }
        if pultec_low > 0.05 {
            active_tags.push(format!("Bass Body +{:.1}dB", pultec_low));
        }
        if ms_matrix {
            active_tags.push("3D Ambience".to_string());
        }
        if bf {
            active_tags.push("Clean Edges".to_string());
        }
        if game_mode {
            active_tags.push("Game Mode".to_string());
        }
        if radar_eq {
            active_tags.push("Footstep Clarity".to_string());
        }
        if spike_shield {
            active_tags.push("Loud-Sound Shield".to_string());
        }

        let fx_block = Block::default()
            .title(format!(" Active Effects ({} On) ", active_tags.len()))
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let fx_inner = fx_block.inner(right_parts[2]);
        f.render_widget(fx_block, right_parts[2]);

        let max_line_w = fx_inner.width.saturating_sub(2) as usize;
        let mut fx_lines: Vec<Line> = Vec::new();
        if active_tags.is_empty() {
            fx_lines.push(Line::from(Span::styled(
                "  ● Pure Direct Sound (No extra effects active)",
                Style::default().fg(self.theme.text_dim),
            )));
        } else {
            let mut cur_spans: Vec<Span> = vec![Span::raw("  ")];
            let mut cur_w: usize = 2;
            for tag in active_tags {
                let chip = format!("● {}   ", tag);
                let chip_w = chip.chars().count();
                if cur_w + chip_w > max_line_w && cur_w > 2 {
                    fx_lines.push(Line::from(std::mem::take(&mut cur_spans)));
                    if fx_lines.len() >= fx_inner.height as usize {
                        break;
                    }
                    cur_spans = vec![Span::raw("  ")];
                    cur_w = 2;
                }
                cur_spans.push(Span::styled(
                    chip,
                    Style::default()
                        .fg(self.theme.success)
                        .add_modifier(Modifier::BOLD),
                ));
                cur_w += chip_w;
            }
            if !cur_spans.is_empty() && fx_lines.len() < fx_inner.height as usize {
                fx_lines.push(Line::from(cur_spans));
            }
        }
        f.render_widget(Paragraph::new(fx_lines), fx_inner);
    }

    /// Samples instantaneous stereo peak, buffer cushion %, and PLL drift into 60-point rolling history rings.
    pub fn record_routing_telemetry_sample(&mut self) {
        let snap = self.streamer.telemetry_snapshot();
        let peak_db = snap
            .peak_left_db
            .max(snap.peak_right_db)
            .clamp(-60.0, 0.0);
        let (_, pll_opt) = self.streamer.telemetry();
        let target_frames = self.streamer.sync_mode.target_frames();
        let (avail, target, drift) = pll_opt.unwrap_or((0, target_frames, 0.0));
        let cushion_pct = if target > 0 {
            ((avail as f32 / target as f32) * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        };

        if self.routing_peak_history.len() >= 60 {
            self.routing_peak_history.pop_front();
        }
        self.routing_peak_history.push_back(peak_db);

        if self.routing_cushion_history.len() >= 60 {
            self.routing_cushion_history.pop_front();
        }
        self.routing_cushion_history.push_back(cushion_pct);

        if self.routing_drift_history.len() >= 60 {
            self.routing_drift_history.pop_front();
        }
        self.routing_drift_history.push_back(drift);
    }

    fn render_routing(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let mid_h = if area.height >= 26 { 12 } else { 10 };
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(4),     // Tier 1: Audio Path (mode pills + flow + live status)
                Constraint::Length(mid_h), // Tier 2: Speakers & Headphones | Responsiveness & Health
                Constraint::Min(6),        // Tier 3: Live Sound Level | Playback Smoothness (Braille)
            ])
            .split(area);

        // Live telemetry snapshot
        let sample_rate_hz = self.streamer.active_sample_rate().max(8000.0);
        let (_, pll_opt) = self.streamer.telemetry();
        let target_frames = self.streamer.sync_mode.target_frames();
        let (avail_frames, target_pll, _drift_ppm) = pll_opt.unwrap_or((0, target_frames, 0.0));
        let (_, _, total_ms, _, underruns) = self.streamer.effective_latency_breakdown();
        let system_wide_active = self.streamer.is_input_capture_enabled();
        let is_running = self.streamer.is_running.load(Ordering::SeqCst);
        let is_paused = self.streamer.is_paused();
        let dsp_load_pct = self.streamer.dsp_load_percent();
        let chip_prof = self.streamer.hardware_chip_profile();

        let snap = self.streamer.telemetry_snapshot();
        let (peak_l, peak_r, phase_corr) = (
            snap.peak_left_db,
            snap.peak_right_db,
            snap.phase_correlation,
        );

        let needs_refresh = self
            .routing_device_cache
            .as_ref()
            .map(|(t, _, _, _)| t.elapsed() >= Duration::from_secs(3))
            .unwrap_or(true);
        if needs_refresh {
            let out_n = self.streamer.active_output_name();
            let os_def = self.streamer.live_os_default_output_name();
            let avail = AudioStreamer::available_output_names();
            self.routing_device_cache = Some((Instant::now(), out_n, os_def, avail));
        }
        let (out_name, _os_default_out, avail_outputs) = self
            .routing_device_cache
            .as_ref()
            .map(|(_, o, d, a)| (o.clone(), d.clone(), a.clone()))
            .unwrap_or_default();

        // =========================================================================
        // 1. TOP CARD: Audio Path (Clickable Mode Pills + Visual Flow + Status)
        // =========================================================================
        let path_block = Block::default()
            .title(" Audio Path ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let path_inner = path_block.inner(v_chunks[0]);
        f.render_widget(path_block, v_chunks[0]);

        let sys_pill = if system_wide_active {
            "▸ [● All System Audio]"
        } else {
            "  [○ All System Audio]"
        };
        let app_pill = if !system_wide_active {
            "▸ [● App Only]"
        } else {
            "  [○ App Only]"
        };
        let (status_pill, status_col) = if !is_running {
            ("[ ◌ Reconnecting ]", self.theme.warning)
        } else if is_paused {
            ("[ ○ Paused ]", self.theme.warning)
        } else if avail_frames > 64 || self.streamer.player.is_playing() {
            ("[ ● Playing Smoothly ]", self.theme.success)
        } else {
            ("[ ● Ready ]", self.theme.success)
        };

        let row0_y = path_inner.y;
        let max_x = path_inner.x.saturating_add(path_inner.width);
        let mut rx = path_inner.x;
        let mut row0_spans: Vec<Span> = Vec::new();

        let mode_lbl = "  Mode:  ";
        row0_spans.push(Span::styled(mode_lbl, Style::default().fg(self.theme.text_dim)));
        rx = rx.saturating_add(mode_lbl.chars().count() as u16);

        let sys_w = sys_pill.chars().count() as u16;
        if rx + sys_w <= max_x {
            self.system_eq_hitboxes.routing_mode_sys = Rect::new(rx, row0_y, sys_w, 1);
        }
        row0_spans.push(Span::styled(
            sys_pill,
            if system_wide_active {
                Style::default()
                    .fg(self.theme.success)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            },
        ));
        rx = rx.saturating_add(sys_w);

        row0_spans.push(Span::raw("   "));
        rx = rx.saturating_add(3);

        let app_w = app_pill.chars().count() as u16;
        if rx + app_w <= max_x {
            self.system_eq_hitboxes.routing_mode_app = Rect::new(rx, row0_y, app_w, 1);
        }
        row0_spans.push(Span::styled(
            app_pill,
            if !system_wide_active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            },
        ));
        rx = rx.saturating_add(app_w);

        let st_w = status_pill.chars().count() as u16;
        if rx.saturating_add(st_w + 2) <= max_x {
            let gap = max_x.saturating_sub(rx + st_w + 1);
            row0_spans.push(Span::raw(" ".repeat(gap as usize)));
            rx = rx.saturating_add(gap);
            self.system_eq_hitboxes.routing_status_btn = Rect::new(rx, row0_y, st_w, 1);
            row0_spans.push(Span::styled(
                status_pill,
                Style::default().fg(status_col).add_modifier(Modifier::BOLD),
            ));
        }

        let source_label = if system_wide_active {
            "All Apps & Browser"
        } else {
            "Orchestria Player"
        };
        let friendly_out = friendly_device_name(&out_name);
        let row1_spans = vec![
            Span::styled("  Flow:  ", Style::default().fg(self.theme.text_dim)),
            Span::styled(
                source_label,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ──►  ", Style::default().fg(self.theme.border)),
            Span::styled(
                "Orchestria EQ & Sound",
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("  ──►  ", Style::default().fg(self.theme.border)),
            Span::styled(
                truncate_text(&friendly_out, path_inner.width.saturating_sub(54).max(12) as usize),
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD),
            ),
        ];

        f.render_widget(
            Paragraph::new(vec![Line::from(row0_spans), Line::from(row1_spans)]),
            path_inner,
        );

        // =========================================================================
        // 2. MIDDLE ROW: Speakers & Headphones (52%) | Responsiveness & Health (48%)
        // =========================================================================
        let mid_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(v_chunks[1]);

        // --- LEFT CARD: Speakers & Headphones (Individually Clickable Rows) ---
        let dev_block = Block::default()
            .title(" Speakers & Headphones ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let dev_inner = dev_block.inner(mid_chunks[0]);
        f.render_widget(dev_block, mid_chunks[0]);

        self.system_eq_hitboxes.routing_device_rows.clear();
        let mut dev_lines: Vec<Line> = Vec::new();
        dev_lines.push(Line::from(Span::styled(
            "  Click any device to switch sound output:",
            Style::default().fg(self.theme.text_dim),
        )));

        let max_dev_rows = dev_inner.height.saturating_sub(4).clamp(1, 5) as usize;
        let devices_to_show: Vec<String> = if avail_outputs.is_empty() {
            vec![out_name.clone()]
        } else {
            avail_outputs.iter().take(max_dev_rows).cloned().collect()
        };

        let dev_name_w = dev_inner.width.saturating_sub(26).clamp(14, 30) as usize;
        for (idx, raw_dev) in devices_to_show.iter().enumerate() {
            let is_active = raw_dev == &out_name || (avail_outputs.is_empty() && idx == 0);
            let y = dev_inner.y.saturating_add(1 + idx as u16);
            if y < dev_inner.y.saturating_add(dev_inner.height.saturating_sub(2)) {
                self.system_eq_hitboxes.routing_device_rows.push((
                    raw_dev.clone(),
                    Rect::new(dev_inner.x, y, dev_inner.width, 1),
                ));
            }
            let dev_type =
                crate::dsp::hardware_detect::HardwareChipProfile::classify_transducer(Some(raw_dev));
            let nice_name = friendly_device_name(raw_dev);
            let marker = if is_active { "  ▸ ● " } else { "    ○ " };
            let row_style = if is_active {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text)
            };
            dev_lines.push(Line::from(vec![
                Span::styled(marker, row_style),
                Span::styled(
                    format!("{:<width$}", truncate_text(&nice_name, dev_name_w), width = dev_name_w),
                    row_style,
                ),
                Span::styled(
                    format!("  {}", dev_type.label()),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]));
        }

        // Pad to place Hardware line + Action buttons neatly at the bottom of the card
        let target_before_footer = dev_inner.height.saturating_sub(2) as usize;
        while dev_lines.len() < target_before_footer {
            dev_lines.push(Line::from(""));
        }

        // Clean hardware summary line
        let hw_line = format!(
            "  Active Hardware: {} · {} kHz {}-bit",
            truncate_text(&chip_prof.vendor, 22),
            chip_prof.max_sample_rate_khz,
            chip_prof.bit_depth
        );
        dev_lines.push(Line::from(Span::styled(
            truncate_text(&hw_line, dev_inner.width as usize),
            Style::default().fg(self.theme.text_dim),
        )));

        // Action pills: [ Auto-Pick Best: ON/OFF ]  [ Refresh Devices ]
        let btn_y = dev_inner.y.saturating_add(dev_lines.len() as u16);
        let auto_on = !self.streamer.user_pinned_output;
        let auto_lbl = if auto_on {
            "[ Auto-Pick Best: ON ]"
        } else {
            "[ Auto-Pick Best: OFF ]"
        };
        let refresh_lbl = "[ Refresh Devices ]";
        let mut bx = dev_inner.x.saturating_add(2);
        let b_max_x = dev_inner.x.saturating_add(dev_inner.width);
        let auto_w = auto_lbl.chars().count() as u16;
        if btn_y < dev_inner.y.saturating_add(dev_inner.height) && bx + auto_w <= b_max_x {
            self.system_eq_hitboxes.routing_auto_btn = Rect::new(bx, btn_y, auto_w, 1);
        }
        bx = bx.saturating_add(auto_w + 3);
        let ref_w = refresh_lbl.chars().count() as u16;
        if btn_y < dev_inner.y.saturating_add(dev_inner.height) && bx + ref_w <= b_max_x {
            self.system_eq_hitboxes.routing_refresh_btn = Rect::new(bx, btn_y, ref_w, 1);
        }
        dev_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                auto_lbl,
                Style::default()
                    .fg(if auto_on { self.theme.success } else { self.theme.text_dim })
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                refresh_lbl,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(dev_lines), dev_inner);

        // --- RIGHT CARD: Responsiveness & Health (4 Plain-English Delay Presets) ---
        let health_block = Block::default()
            .title(" Responsiveness & Health ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let health_inner = health_block.inner(mid_chunks[1]);
        f.render_widget(health_block, mid_chunks[1]);

        let speed_presets: [(SyncMode, &str, &str, &str); 4] = [
            (SyncMode::Extreme, "Instant", "5 ms", "Best for fast competitive gaming"),
            (SyncMode::Ultra, "Fast", "11 ms", "Great for gaming & watching videos"),
            (SyncMode::Balanced, "Balanced", "21 ms", "Recommended for everyday music & apps"),
            (SyncMode::Stable, "Extra Smooth", "43 ms", "Best for Bluetooth & zero crackles"),
        ];
        let compact_pills = health_inner.width < 56;
        let pill_y = health_inner.y.saturating_add(1);
        let mut px = health_inner.x.saturating_add(2);
        let p_max_x = health_inner.x.saturating_add(health_inner.width);
        let mut preset_spans: Vec<Span> = vec![Span::raw("  ")];
        let mut active_desc = ("21 ms", "Recommended for everyday music & apps");

        for (idx, (mode, full_lbl, ms_lbl, desc)) in speed_presets.iter().enumerate() {
            let is_act = self.streamer.sync_mode == *mode;
            if is_act {
                active_desc = (ms_lbl, desc);
            }
            let short = if compact_pills && *full_lbl == "Extra Smooth" {
                "Smooth"
            } else {
                full_lbl
            };
            let pill = if is_act {
                format!("▸[{}]", short)
            } else {
                format!("[{}]", short)
            };
            let pw = pill.chars().count() as u16;
            if pill_y < health_inner.y.saturating_add(health_inner.height) && px + pw <= p_max_x {
                self.system_eq_hitboxes.routing_sync_btns[idx] = Rect::new(px, pill_y, pw, 1);
            } else {
                self.system_eq_hitboxes.routing_sync_btns[idx] = Rect::default();
            }
            let style = if is_act {
                Style::default()
                    .fg(self.theme.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(self.theme.text_dim)
            };
            preset_spans.push(Span::styled(pill, style));
            px = px.saturating_add(pw);
            if idx < 3 {
                preset_spans.push(Span::raw(" "));
                px = px.saturating_add(1);
            }
        }

        let (health_word, health_col) = if !is_running {
            ("◌ Reconnecting audio...", self.theme.warning)
        } else if is_paused {
            ("○ Paused (Click Resume to play)", self.theme.warning)
        } else if underruns > 25 && avail_frames > 0 {
            ("▲ Occasional hiccups — try Extra Smooth", self.theme.warning)
        } else {
            ("● Smooth & Stable", self.theme.success)
        };

        let khz_str = format!("{:.1}", sample_rate_hz / 1000.0);
        let khz_clean = khz_str.trim_end_matches(".0");
        let quality_word = if self.streamer.is_game_mode_enabled() {
            format!("{} kHz · Fast Low-Delay Mode", khz_clean)
        } else {
            format!("{} kHz · High-Precision Sound", khz_clean)
        };

        let cpu_bars = ((dsp_load_pct / 10.0).round() as usize)
            .clamp(usize::from(is_running && !is_paused), 10);
        let cpu_bar_str = format!("{}{}", "▰".repeat(cpu_bars), "▱".repeat(10 - cpu_bars));
        let cpu_word = if dsp_load_pct < 3.0 {
            "Very Light"
        } else if dsp_load_pct < 12.0 {
            "Light"
        } else {
            "Moderate"
        };

        let mut health_lines: Vec<Line> = vec![
            Line::from(Span::styled(
                "  Audio Delay Preset (Click to choose):",
                Style::default().fg(self.theme.text_dim),
            )),
            Line::from(preset_spans),
            Line::from(Span::styled(
                format!(
                    "  {} · {}",
                    active_desc.0,
                    truncate_text(active_desc.1, health_inner.width.saturating_sub(12) as usize)
                ),
                Style::default().fg(self.theme.secondary),
            )),
            Line::from(""),
            Line::from(vec![
                Span::styled("  Health  : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(
                    truncate_text(health_word, health_inner.width.saturating_sub(13) as usize),
                    Style::default().fg(health_col).add_modifier(Modifier::BOLD),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Quality : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(quality_word, Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("  CPU Use : ", Style::default().fg(self.theme.text_dim)),
                Span::styled(cpu_bar_str, Style::default().fg(self.theme.success)),
                Span::styled(
                    format!("  {:.1}% ({})", dsp_load_pct, cpu_word),
                    Style::default().fg(self.theme.text_dim),
                ),
            ]),
        ];

        let target_h_footer = health_inner.height.saturating_sub(1) as usize;
        while health_lines.len() < target_h_footer {
            health_lines.push(Line::from(""));
        }

        // Action pills: [ Re-Sync Audio ]  [ Pause / Resume ]
        let act_y = health_inner.y.saturating_add(health_lines.len() as u16);
        let resync_lbl = "[ Re-Sync Audio ]";
        let pause_lbl = if is_paused { "[ Resume ]" } else { "[ Pause ]" };
        let mut ax = health_inner.x.saturating_add(2);
        let a_max_x = health_inner.x.saturating_add(health_inner.width);
        let rsw = resync_lbl.chars().count() as u16;
        if act_y < health_inner.y.saturating_add(health_inner.height) && ax + rsw <= a_max_x {
            self.system_eq_hitboxes.routing_resync_btn = Rect::new(ax, act_y, rsw, 1);
        }
        ax = ax.saturating_add(rsw + 3);
        let paw = pause_lbl.chars().count() as u16;
        if act_y < health_inner.y.saturating_add(health_inner.height) && ax + paw <= a_max_x {
            self.system_eq_hitboxes.routing_pause_btn = Rect::new(ax, act_y, paw, 1);
        }
        health_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                resync_lbl,
                Style::default()
                    .fg(self.theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("   "),
            Span::styled(
                pause_lbl,
                Style::default()
                    .fg(if is_paused { self.theme.success } else { self.theme.accent })
                    .add_modifier(Modifier::BOLD),
            ),
        ]));
        f.render_widget(Paragraph::new(health_lines), health_inner);

        // =========================================================================
        // 3. BOTTOM ROW: Dual Smooth Braille Charts (Zero Bottom Keybind Clutter!)
        // =========================================================================
        let chart_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(v_chunks[2]);

        // Left Chart: Live Sound Level (Filled smooth Braille area curve)
        let lvl_block = Block::default()
            .title(" Live Sound Level ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let lvl_inner = lvl_block.inner(chart_chunks[0]);
        f.render_widget(lvl_block, chart_chunks[0]);

        let lvl_h = lvl_inner.height.saturating_sub(1).max(2) as usize;
        let lvl_w = lvl_inner.width.saturating_sub(9).clamp(12, 64) as usize;
        let mut lvl_lines = render_braille_curve(
            &self.routing_peak_history,
            -48.0,
            0.0,
            lvl_w,
            lvl_h,
            ["Loud ", "Mid  ", "Quiet"],
            self.theme.success,
            self.theme.primary,
            self.theme.text_dim,
            true,
            None,
        );

        let stereo_summary = if peak_l <= -54.0 && peak_r <= -54.0 {
            "Silent · Play music or video to see live sound".to_string()
        } else {
            let bal = if phase_corr >= 0.65 {
                "Centered"
            } else if phase_corr >= 0.2 {
                "Wide Stereo"
            } else {
                "Spacious"
            };
            format!("Left / Right: {:>4.1} / {:>4.1} dB · {}", peak_l, peak_r, bal)
        };
        lvl_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                truncate_text(&stereo_summary, lvl_inner.width.saturating_sub(3) as usize),
                Style::default().fg(self.theme.text_dim),
            ),
        ]));
        f.render_widget(Paragraph::new(lvl_lines), lvl_inner);

        // Right Chart: Playback Smoothness (Smooth Braille stability curve)
        let smooth_block = Block::default()
            .title(" Playback Smoothness ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(self.theme.border));
        let smooth_inner = smooth_block.inner(chart_chunks[1]);
        f.render_widget(smooth_block, chart_chunks[1]);

        let smooth_h = smooth_inner.height.saturating_sub(1).max(2) as usize;
        let smooth_w = smooth_inner.width.saturating_sub(9).clamp(12, 64) as usize;
        // Convert cushion history into a smooth, non-spiky playback stability percentage (0..100%)
        let mut smooth_samples: VecDeque<f32> = VecDeque::with_capacity(60);
        let raw_has_audio = self.routing_cushion_history.iter().any(|&v| v > 1.0);
        let mut ema = if is_running && !is_paused { 98.0f32 } else { 0.0f32 };
        for &c in &self.routing_cushion_history {
            let instant_score = if !is_running || is_paused {
                0.0
            } else if !raw_has_audio {
                100.0
            } else {
                (65.0 + c.clamp(0.0, 100.0) * 0.35).clamp(0.0, 100.0)
            };
            ema = ema * 0.72 + instant_score * 0.28;
            smooth_samples.push_back(ema);
        }
        let mut smooth_lines = render_braille_curve(
            &smooth_samples,
            0.0,
            100.0,
            smooth_w,
            smooth_h,
            ["100% ", " 50% ", "  0% "],
            self.theme.secondary,
            self.theme.success,
            self.theme.text_dim,
            false,
            Some(50.0),
        );

        let avg_smooth = if smooth_samples.is_empty() {
            if is_running && !is_paused { 100.0 } else { 0.0 }
        } else {
            smooth_samples.iter().sum::<f32>() / smooth_samples.len() as f32
        };
        let smooth_note = if !is_running || is_paused {
            format!("Paused · Target Delay: {:.0} ms", total_ms)
        } else {
            format!(
                "Stability: {:.0}% Smooth · Delay: {:.0} ms ({})",
                avg_smooth.clamp(0.0, 100.0),
                total_ms.max(target_pll as f32 * 1000.0 / sample_rate_hz),
                active_desc.0
            )
        };
        smooth_lines.push(Line::from(vec![
            Span::raw("  "),
            Span::styled(
                truncate_text(&smooth_note, smooth_inner.width.saturating_sub(3) as usize),
                Style::default().fg(self.theme.text_dim),
            ),
        ]));
        f.render_widget(Paragraph::new(smooth_lines), smooth_inner);
    }

    fn render_autoeq_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let v_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Length(3), Constraint::Min(0)])
            .split(area);

        // Top Banner: Active Gear Acoustic Calibration & Custom Profile Header
        let gear_badge = self.gear_profile.summary_badge();
        let gear_p = Paragraph::new(vec![
            Line::from(vec![
                Span::styled(" CALIBRATED GEAR: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(format!(" {} ", gear_badge), Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled("   [Click or G: Calibrate / Rename Gear]", Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD)),
            ]),
        ])
        .block(
            Block::default()
                .borders(Borders::ALL)
                .title(" [4] AUDIOPHILE MOOD PRESETS & GEAR-AGNOSTIC ACOUSTIC WORKBENCH ")
                .border_style(Style::default().fg(self.theme.primary)),
        );
        self.system_eq_hitboxes.autoeq_gear_btn = v_chunks[0];
        f.render_widget(gear_p, v_chunks[0]);

        // Unified Presets Browser
        self.render_autoeq_presets_browser(f, v_chunks[1]);
    }

    fn render_autoeq_presets_browser(&mut self, f: &mut ratatui::Frame, area: Rect) {
        let block = Block::default()
            .title(format!(" AUDIOPHILE MOOD & MASTERING PRESETS ({}) [Tab: Headphone DB | G: Acoustic Gear Wizard] ", self.mastering_presets.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let inner = block.inner(area);
        f.render_widget(block, area);

        let h_chunks = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(42), Constraint::Percentage(58)])
            .split(inner);

        // LEFT PANE: 20 Presets List
        let list_block = Block::default()
            .title(format!(" PRESET LIBRARY ({}) [Up/Down: Select | Enter: Apply] ", self.mastering_presets.len()))
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let list_inner = list_block.inner(h_chunks[0]);
        self.system_eq_hitboxes.autoeq_preset_list = list_inner;
        f.render_widget(list_block, h_chunks[0]);

        let col_w = h_chunks[0].width as usize;
        let items: Vec<ListItem> = self
            .mastering_presets
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let is_sel = i == self.selected_mastering_preset_idx;
                let is_act = i == self.active_mastering_preset_idx;
                let sel_marker = if is_sel { "▸" } else { " " };
                let act_marker = if is_act { "[●]" } else { "   " };
                let clean_name = p.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
                let clean_chars: Vec<char> = clean_name.chars().collect();
                let max_name_len = col_w.saturating_sub(10);
                let display_name = if clean_chars.len() > max_name_len && max_name_len > 3 {
                    let prefix: String = clean_chars.into_iter().take(max_name_len - 2).collect();
                    format!("{}..", prefix)
                } else {
                    clean_name.to_string()
                };
                let text = format!("{} {} {:>2}. {}", sel_marker, act_marker, i + 1, display_name);
                let style = if is_sel {
                    Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)
                } else if is_act {
                    Style::default().fg(self.theme.success).add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(self.theme.text)
                };
                ListItem::new(text).style(style)
            })
            .collect();

        let list = List::new(items)
            .highlight_style(Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD))
            .highlight_symbol("");

        self.mastering_preset_list_state.select(Some(self.selected_mastering_preset_idx));
        f.render_stateful_widget(list, list_inner, &mut self.mastering_preset_list_state);

        // RIGHT COLUMN: Traditional Frequency Response Plot (Top) and DSP Rack + Gear Profiling (Bottom)
        let right_chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
            .split(h_chunks[1]);

        let sel_preset = &self.mastering_presets[self.selected_mastering_preset_idx];

        // TOP RIGHT: Traditional 2D Frequency Response Cartesian Plot
        let eq_block = Block::default()
            .title(" EQ Frequency Curve ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        self.system_eq_hitboxes.autoeq_graph_area = right_chunks[0];
        let eq_inner = eq_block.inner(right_chunks[0]);
        f.render_widget(eq_block, right_chunks[0]);

        // Evaluate 10-band peaking filters across 20Hz - 20kHz
        let eval_10_band = |freq: f32| -> f32 {
            let mut sum_db = 0.0f32;
            for (band_idx, &f0) in FREQS_10_BAND.iter().enumerate() {
                let g = sel_preset.eq_10_band[band_idx];
                if g.abs() > 0.01 {
                    let octaves = (freq / f0).log2().abs();
                    let bw = 1.0 / 1.414;
                    if octaves < bw * 2.5 {
                        sum_db += g * (-(octaves * octaves) / (2.0 * (bw * 0.5) * (bw * 0.5))).exp();
                    }
                }
            }
            sum_db
        };

        let total_w = eq_inner.width as usize;
        let total_h = eq_inner.height as usize;
        let axis_w = 7;
        let graph_w = total_w.saturating_sub(axis_w).max(10);
        let graph_h = total_h.saturating_sub(4).max(4);

        let mut freqs: Vec<f32> = Vec::with_capacity(graph_w);
        for col in 0..graph_w {
            let ratio = if graph_w > 1 { col as f32 / (graph_w - 1) as f32 } else { 0.5 };
            freqs.push(20.0 * (1000.0_f32).powf(ratio));
        }
        let sub_w = graph_w * 2;
        let sub_h = graph_h * 4;
        let min_db = -12.0f32;
        let max_db = 12.0f32;

        let mut sub_ys = Vec::with_capacity(sub_w);
        let mut sub_gains = Vec::with_capacity(sub_w);
        for sx in 0..sub_w {
            let ratio = if sub_w > 1 { sx as f32 / (sub_w - 1) as f32 } else { 0.5 };
            let f = 20.0 * (1000.0_f32).powf(ratio);
            let g = eval_10_band(f).clamp(min_db, max_db);
            let sy = ((max_db - g) / (max_db - min_db) * (sub_h - 1) as f32).round() as i32;
            let clamped_sy = sy.clamp(0, (sub_h - 1) as i32) as usize;
            sub_ys.push(clamped_sy);
            sub_gains.push(g);
        }

        // 2x4 Braille Dot Matrix Canvas
        let mut cell_masks = vec![vec![0u8; graph_w]; graph_h];
        let mut cell_gains = vec![vec![0.0f32; graph_w]; graph_h];

        let set_dot = |masks: &mut Vec<Vec<u8>>, gains: &mut Vec<Vec<f32>>, x: usize, y: usize, gain: f32| {
            let col = x / 2;
            let row = y / 4;
            let sub_col = x % 2;
            let sub_row = y % 4;
            if col < graph_w && row < graph_h {
                let bit = match (sub_col, sub_row) {
                    (0, 0) => 0x01,
                    (0, 1) => 0x02,
                    (0, 2) => 0x04,
                    (0, 3) => 0x40,
                    (1, 0) => 0x08,
                    (1, 1) => 0x10,
                    (1, 2) => 0x20,
                    (1, 3) => 0x80,
                    _ => 0,
                };
                masks[row][col] |= bit;
                gains[row][col] = gain;
            }
        };

        // Plot continuous vector line with vertical interpolation
        for sx in 0..sub_w {
            let curr_y = sub_ys[sx];
            let curr_g = sub_gains[sx];
            if sx == 0 {
                set_dot(&mut cell_masks, &mut cell_gains, sx, curr_y, curr_g);
            } else {
                let prev_y = sub_ys[sx - 1];
                let y_start = prev_y.min(curr_y);
                let y_end = prev_y.max(curr_y);
                for y in y_start..=y_end {
                    let col_idx = if (y as i32 - prev_y as i32).abs() < (y as i32 - curr_y as i32).abs() {
                        sx - 1
                    } else {
                        sx
                    };
                    set_dot(&mut cell_masks, &mut cell_gains, col_idx, y, curr_g);
                }
            }
        }

        let mut plot_lines = Vec::new();

        // 1. Header Line showing selected preset clean name and gain values
        let clean_preset_name = sel_preset.name.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c == ' ');
        let full_header_text = format!("Profile: {} | Target: {}", clean_preset_name, sel_preset.target);
        let avail_w = eq_inner.width.saturating_sub(2) as usize;

        if full_header_text.chars().count() + 2 <= avail_w {
            plot_lines.push(Line::from(vec![
                Span::styled(" Profile: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(clean_preset_name, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
                Span::styled(" | Target: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.target, Style::default().fg(self.theme.accent)),
            ]));
        } else {
            // Stock market running tape ticker
            let now_ms = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let tape_content = format!("Profile: {}   |   Target: {}    +++    ", clean_preset_name, sel_preset.target);
            let chars: Vec<char> = tape_content.chars().collect();
            let tape_len = chars.len();
            let window_w = avail_w.saturating_sub(10).max(10);
            let step = (now_ms / 200) as usize;
            let offset = step % tape_len;
            let mut window = String::with_capacity(window_w);
            for i in 0..window_w {
                window.push(chars[(offset + i) % tape_len]);
            }
            plot_lines.push(Line::from(vec![
                Span::styled(" [TAPE] ", Style::default().fg(self.theme.warning).add_modifier(Modifier::BOLD)),
                Span::styled(window, Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]));
        }

        let zero_r = ((max_db - 0.0) / (max_db - min_db) * (graph_h - 1) as f32).round() as usize;

        // 2. Multi-Row Cartesian Graph with Braille Vector Line
        for r in 0..graph_h {
            let db_val = max_db - (r as f32 / (graph_h - 1) as f32) * (max_db - min_db);
            let label = if (db_val - 12.0).abs() < 1.0 {
                "+12dB|"
            } else if (db_val - 6.0).abs() < 1.0 {
                " +6dB|"
            } else if db_val.abs() < 1.0 {
                "  0dB|"
            } else if (db_val - (-6.0)).abs() < 1.0 {
                " -6dB|"
            } else if (db_val - (-12.0)).abs() < 1.0 {
                "-12dB|"
            } else {
                "     |"
            };

            let mut spans = vec![Span::styled(label, Style::default().fg(self.theme.text_dim))];

            for c in 0..graph_w {
                let mask = cell_masks[r][c];
                if mask > 0 {
                    let ch = char::from_u32(0x2800 + mask as u32).unwrap_or('·');
                    let g = cell_gains[r][c];
                    let style = if g > 0.05 {
                        Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)
                    } else if g < -0.05 {
                        Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(self.theme.secondary)
                    };
                    spans.push(Span::styled(ch.to_string(), style));
                } else if r == zero_r {
                    spans.push(Span::styled("·", Style::default().fg(self.theme.surface)));
                } else {
                    spans.push(Span::styled(" ", Style::default()));
                }
            }
            plot_lines.push(Line::from(spans));
        }

        // 3. Frequency X-axis line: +──────────────
        let axis_chars = vec!['─'; graph_w];
        let mut spans_axis = vec![Span::styled("     +", Style::default().fg(self.theme.text_dim))];
        let axis_str: String = axis_chars.into_iter().collect();
        spans_axis.push(Span::styled(axis_str, Style::default().fg(self.theme.text_dim)));
        plot_lines.push(Line::from(spans_axis));

        // 4. Logarithmic frequency text markers
        let markers: [(f32, &str); 10] = [
            (20.0, "20Hz"),
            (50.0, "50"),
            (100.0, "100"),
            (250.0, "250"),
            (500.0, "500"),
            (1000.0, "1kHz"),
            (2000.0, "2k"),
            (4000.0, "4k"),
            (8000.0, "8k"),
            (20000.0, "20kHz"),
        ];

        let mut label_chars = vec![' '; graph_w];
        let mut last_end = 0;
        for (target_f, text) in markers {
            let best_col = freqs
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| {
                    ((*a - target_f).abs())
                        .partial_cmp(&((*b - target_f).abs()))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i)
                .unwrap_or(0);

            let pos = best_col.saturating_sub(text.len() / 2);
            if pos >= last_end && pos + text.len() <= graph_w {
                for (j, c) in text.chars().enumerate() {
                    label_chars[pos + j] = c;
                }
                last_end = pos + text.len() + 1;
            }
        }
        let f_label_str: String = label_chars.into_iter().collect();
        plot_lines.push(Line::from(vec![
            Span::styled("      ", Style::default().fg(self.theme.text_dim)),
            Span::styled(f_label_str, Style::default().fg(self.theme.accent)),
        ]));

        let p_plot = Paragraph::new(plot_lines);
        f.render_widget(p_plot, eq_inner);

        // BOTTOM RIGHT: DSP Enhancer Modules & Acoustic Gear Profile
        let dsp_block = Block::default()
            .title(" DSP MODULES & ACOUSTIC GEAR PROFILE ")
            .borders(Borders::ALL)
            .border_style(Style::default().fg(self.theme.border));
        let dsp_inner = dsp_block.inner(right_chunks[1]);
        f.render_widget(dsp_block, right_chunks[1]);

        let dsp_lines = vec![
            Line::from(vec![
                Span::styled(" Profile Intent: ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.description, Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled(" Target Gear:    ", Style::default().fg(self.theme.secondary).add_modifier(Modifier::BOLD)),
                Span::styled(sel_preset.target, Style::default().fg(self.theme.accent)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [DSP Rack Configuration]", Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("   * Soundstage Aperture: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:.2}x width", sel_preset.spatial_width), Style::default().fg(self.theme.text)),
                Span::styled("   * Class-A Tube Warmth: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:.2} drive", sel_preset.tube_warmth), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * Bass Punch: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("+{}dB", sel_preset.bass_punch_db), Style::default().fg(self.theme.text)),
                Span::styled("   * Air Clarity: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("+{}dB", sel_preset.air_clarity_db), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * 1/2-Inch Master Tape: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(if sel_preset.tape_emulation { format!("Active ({:.1}x drive)", sel_preset.tape_drive) } else { "Bypassed".to_string() }, Style::default().fg(self.theme.text)),
                Span::styled("   * Mono Sub-Bass: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(if sel_preset.mono_bass { format!("Active (<{}Hz)", sel_preset.mono_bass_freq) } else { "Stereo Wide".to_string() }, Style::default().fg(self.theme.text)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [Active Gear Acoustic Calibration]", Style::default().fg(self.theme.accent).add_modifier(Modifier::BOLD)),
                Span::styled(format!("  \"{}\"", self.gear_profile.name), Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
            Line::from(vec![
                Span::styled("   * Transducer: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{} ({})", self.gear_profile.form_factor_label(), self.gear_profile.enclosure_label()), Style::default().fg(self.theme.text)),
                Span::styled("   * Drivers: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(self.gear_profile.driver_summary(), Style::default().fg(self.theme.text)),
            ]),
            Line::from(vec![
                Span::styled("   * Coupling: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:?}", self.gear_profile.coupling), Style::default().fg(self.theme.text)),
                Span::styled("   * Innate Balance: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(self.gear_profile.tonal_label(), Style::default().fg(self.theme.text)),
                Span::styled("   * Source Amp: ", Style::default().fg(self.theme.text_dim)),
                Span::styled(format!("{:?}", self.gear_profile.source_amp), Style::default().fg(self.theme.text)),
            ]),
            Line::from(""),
            Line::from(vec![
                Span::styled(" [Enter] Apply Preset & Retune DSP  [G] Calibrate & Rename Gear  [S] Save Preset", Style::default().fg(self.theme.primary).add_modifier(Modifier::BOLD)),
            ]),
        ];

        let p_dsp = Paragraph::new(dsp_lines).wrap(ratatui::widgets::Wrap { trim: true });
        f.render_widget(p_dsp, dsp_inner);
    }

    fn render_bottom_bar(&mut self, f: &mut ratatui::Frame, area: Rect) {
        self.keybinds_btn_rect = Rect::default();

        if self.command_bar.is_open {
            let cmd_text = format!(" :{}█   [Enter] Run · [Esc] Cancel", self.command_bar.input);
            let p = Paragraph::new(cmd_text).style(
                Style::default()
                    .fg(self.theme.warning)
                    .add_modifier(Modifier::BOLD),
            );
            f.render_widget(p, area);
            return;
        }

        // Show the most relevant live status message (workspace-specific or global)
        let status_src = match self.active_mode {
            WorkstationMode::Downloader if self.status_time.elapsed() > Duration::from_secs(6) => {
                self.downloader.status_message.as_str()
            }
            WorkstationMode::StreamingHub if self.status_time.elapsed() > Duration::from_secs(6) => {
                self.streaming_hub.status_message.as_str()
            }
            _ => self.status_message.as_str(),
        };

        let keybinds_btn = " [ Keybinds ] ";
        let kb_w = keybinds_btn.chars().count() as u16;
        let hint = " · Right-click for actions";

        let total_w = area.width as usize;
        let avail_left = total_w.saturating_sub(kb_w as usize + 2);
        let full_left = if avail_left > hint.len() + 18 {
            let status_budget = avail_left.saturating_sub(hint.len() + 1);
            format!(" {}{}", truncate_text(status_src, status_budget), hint)
        } else {
            format!(" {}", truncate_text(status_src, avail_left.saturating_sub(1)))
        };

        let left_chars = full_left.chars().count();
        let gap = total_w.saturating_sub(left_chars + kb_w as usize + 1);

        if area.width > kb_w + 1 {
            self.keybinds_btn_rect = Rect::new(
                area.x + area.width - kb_w - 1,
                area.y,
                kb_w,
                1,
            );
        }

        let line = Line::from(vec![
            Span::styled(full_left, Style::default().fg(self.theme.accent)),
            Span::raw(" ".repeat(gap)),
            Span::styled(
                keybinds_btn,
                Style::default()
                    .fg(self.theme.secondary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw(" "),
        ]);

        f.render_widget(Paragraph::new(line), area);
    }

    fn is_double_click(&mut self, col: u16, row: u16) -> bool {
        let now = Instant::now();
        let hit = if let Some((prev_time, prev_col, prev_row)) = self.last_click {
            now.duration_since(prev_time) <= Duration::from_millis(450)
                && prev_col.abs_diff(col) <= 2
                && prev_row == row
        } else {
            false
        };
        if hit {
            self.last_click = None;
        } else {
            self.last_click = Some((now, col, row));
        }
        hit
    }

    /// Handles all mouse interactions (Left-Click, Right-Click Context Menus, Hover, Scroll Wheel).
    /// Returns `true` if the user clicked Quit.
    pub fn handle_mouse_event(&mut self, mouse: MouseEvent) -> bool {
        let col = mouse.column;
        let row = mouse.row;

        // 0. Exit Confirmation Modal takes highest priority
        if self.exit_confirm.is_open {
            return matches!(
                self.exit_confirm.handle_mouse(col, row, mouse.kind),
                crate::ui::exit_modal::ExitConfirmAction::ConfirmExit
            );
        }

        // 1. Floating Right-Click Context Menu takes highest priority
        if let Some(ref mut menu) = self.context_menu {
            match mouse.kind {
                MouseEventKind::Moved => {
                    menu.update_hover(col, row);
                    return false;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(action) = menu.hit_test(col, row) {
                        self.context_menu = None;
                        self.clear_workspace_text_edit_flags();
                        return self.execute_context_action(action);
                    }
                    self.context_menu = None;
                    return false;
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    // Close current menu and reopen at the newly right-clicked spot below
                    self.context_menu = None;
                }
                MouseEventKind::ScrollUp => {
                    menu.move_up();
                    return false;
                }
                MouseEventKind::ScrollDown => {
                    menu.move_down();
                    return false;
                }
                _ => return false,
            }
        }

        // 1b. Command Bar open: any click dismisses command bar and is consumed
        if self.command_bar.is_open {
            if matches!(mouse.kind, MouseEventKind::Down(_)) {
                self.command_bar.close();
            }
            return false;
        }

        // 2. Keybinds Popup Modal
        if self.keybinds_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.keybinds_modal.scroll_up(3);
                }
                MouseEventKind::ScrollDown => {
                    self.keybinds_modal.scroll_down(3);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(hit) = self.keybinds_modal.hit_test(col, row) {
                        match hit {
                            KeybindsHit::SelectCategory(cat) => {
                                self.keybinds_modal.select_category(cat);
                            }
                            KeybindsHit::Close => {
                                self.keybinds_modal.close();
                            }
                            KeybindsHit::QuickSearch => {
                                self.keybinds_modal.close();
                                self.active_mode = WorkstationMode::Downloader;
                                self.downloader.open_search_modal();
                            }
                            KeybindsHit::QuickSoulseek => {
                                self.keybinds_modal.close();
                                self.nicotine_modal.open_accounts();
                            }
                            KeybindsHit::QuickTheme => {
                                self.theme.cycle();
                                self.set_status(&format!("Theme: {}", self.theme.name));
                            }
                            KeybindsHit::QuickQuit => {
                                self.keybinds_modal.close();
                                return true;
                            }
                        }
                    } else if !self.keybinds_modal.contains(col, row) {
                        self.keybinds_modal.close();
                    }
                }
                _ => {}
            }
            return false;
        }

        // 3. Global bottom `[ Keybinds ]` button click
        if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
            && rect_contains(self.keybinds_btn_rect, col, row)
        {
            let cat = self.active_keybinds_category();
            self.keybinds_modal.toggle(cat);
            return false;
        }

        // 3b. Startup Mode Modal: hover highlights, single left-click immediately launches workspace!
        if self.mode_modal.is_open {
            match mouse.kind {
                MouseEventKind::Moved => {
                    if let Some(idx) = self.mode_modal.option_at(col, row) {
                        self.mode_modal.selected_index = idx;
                    }
                }
                MouseEventKind::ScrollUp => {
                    self.mode_modal.selected_index = if self.mode_modal.selected_index == 0 {
                        2
                    } else {
                        self.mode_modal.selected_index - 1
                    };
                }
                MouseEventKind::ScrollDown => {
                    self.mode_modal.selected_index = (self.mode_modal.selected_index + 1) % 3;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if let Some(idx) = self.mode_modal.option_at(col, row) {
                        self.mode_modal.selected_index = idx;
                        self.active_mode = self.mode_modal.current_mode();
                        self.mode_modal.is_open = false;
                        self.set_status(&format!("Workspace: {:?}", self.active_mode));
                    } else if !rect_contains(self.mode_modal.modal_rect, col, row) {
                        self.mode_modal.is_open = false;
                    }
                }
                _ => {}
            }
            return false;
        }

        // 3c. Soulseek Account / Nicotine Modal: full mouse support for accounts, manual login & buttons
        if self.nicotine_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.nicotine_modal.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.nicotine_modal.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    let dbl = self.is_double_click(col, row);
                    if let Some(action) = self.nicotine_modal.handle_click(col, row, dbl) {
                        match action {
                            NicotineModalAction::Close => {}
                            NicotineModalAction::SubmitSearch(q) => {
                                self.set_status(&format!("Soulseek query dispatched: {}", q));
                            }
                            NicotineModalAction::SelectCandidate(c) => {
                                self.set_status(&format!("Selected lossless candidate: {}", c.filename));
                            }
                            NicotineModalAction::SelectAccount(acc) => {
                                self.downloader.active_soulseek_user = Some(acc.username.clone());
                                self.set_status(&format!("Verified Soulseek account: {} ({})", acc.username, acc.source));
                            }
                            NicotineModalAction::Logout => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global().logout_blocking();
                                self.downloader.active_soulseek_user = None;
                                let msg = "Logged out of Soulseek (session disconnected).".to_string();
                                self.nicotine_modal.status_msg = msg.clone();
                                self.set_status(&msg);
                            }
                            NicotineModalAction::RemoveAccount(acc) => {
                                crate::harvest::soulseek::SoulseekOrchestrator::global().logout_blocking();
                                self.downloader.active_soulseek_user = None;
                                let msg = match crate::harvest::nicotine::NicotineConfig::remove_account_from_orchestria(&acc.username, &acc.source) {
                                    Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedCompletely) => {
                                        format!("Removed Soulseek account '{}' from Orchestria.", acc.username)
                                    }
                                    Ok(crate::harvest::nicotine::RemoveAccountResult::RemovedFromOrchestriaExternalRemains(ext)) => {
                                        format!("Removed '{}' from Orchestria (still saved in external {}).", acc.username, ext)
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
                                if let Some(acc) = self.nicotine_modal.accounts.get(self.nicotine_modal.selected_account_idx).cloned() {
                                    self.set_status(&format!("Reconnecting to Soulseek as '{}'...", acc.username));
                                    self.nicotine_modal.start_connect(acc);
                                } else {
                                    self.set_status("No Soulseek account configured. Click [M] Manual to sign in.");
                                    self.nicotine_modal.rescan();
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            return false;
        }

        // 3d. Other blocking modals (Preset / Gear / Setup / Update): scroll & right-click dismiss
        if self.preset_modal.is_active() {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.preset_modal.handle_key(KeyCode::Up.into());
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.preset_modal.handle_key(KeyCode::Down.into());
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    let _ = self.preset_modal.handle_key(KeyCode::Esc.into());
                }
                _ => {}
            }
            return false;
        }
        if self.gear_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.gear_modal.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.gear_modal.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    let _ = self.gear_modal.handle_key(KeyCode::Esc);
                }
                _ => {}
            }
            return false;
        }
        if self.setup_modal.is_open {
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    let _ = self.setup_modal.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    let _ = self.setup_modal.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    let _ = self.setup_modal.handle_key(KeyCode::Esc);
                }
                _ => {}
            }
            return false;
        }
        if self.update_modal.is_visible() {
            match self.update_modal.handle_mouse(mouse) {
                crate::ui::update_modal::UpdateModalAction::None
                | crate::ui::update_modal::UpdateModalAction::Close => {}
                crate::ui::update_modal::UpdateModalAction::StatusUpdate(msg) => {
                    self.set_status(&msg);
                }
                crate::ui::update_modal::UpdateModalAction::RestartIntoNewBinary => {
                    self.restart_requested_after_exit = true;
                    self.streamer.terminate();
                    return true;
                }
            }
            return false;
        }

        // 4. Unified Search & Download Modal (Picture 4)
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_advanced_search_modal {
            match mouse.kind {
                MouseEventKind::Down(MouseButton::Left) => {
                    let hb = self.downloader.hitboxes.clone();
                    if rect_contains(hb.search_keybinds_btn, col, row) {
                        self.keybinds_modal.open(KeybindsCategory::Downloads);
                    } else if rect_contains(hb.search_field_link, col, row) {
                        self.downloader.adv_search_focused_field = 0;
                    } else if rect_contains(hb.search_field_artist, col, row) {
                        self.downloader.adv_search_focused_field = 1;
                    } else if rect_contains(hb.search_field_track, col, row) {
                        self.downloader.adv_search_focused_field = 2;
                    } else if rect_contains(hb.search_field_album, col, row) {
                        self.downloader.adv_search_focused_field = 3;
                    } else if rect_contains(hb.search_mode_lossless, col, row) {
                        self.downloader.adv_search_focused_field = 4;
                        self.downloader.adv_search_target_engine = crate::ui::AcquisitionPolicy::LosslessOnly;
                    } else if rect_contains(hb.search_mode_fallback, col, row) {
                        self.downloader.adv_search_focused_field = 4;
                        self.downloader.adv_search_target_engine = crate::ui::AcquisitionPolicy::Fallback;
                    } else if rect_contains(hb.search_mode_mp3, col, row) {
                        self.downloader.adv_search_focused_field = 4;
                        self.downloader.adv_search_target_engine = crate::ui::AcquisitionPolicy::StandardMp3;
                    } else if rect_contains(hb.search_format_prev, col, row) {
                        self.downloader.adv_search_focused_field = 5;
                        self.downloader.selected_quality = self.downloader.selected_quality.prev();
                    } else if rect_contains(hb.search_format_next, col, row) {
                        self.downloader.adv_search_focused_field = 5;
                        self.downloader.selected_quality = self.downloader.selected_quality.next();
                    } else if rect_contains(hb.search_lyrics_toggle, col, row) {
                        self.downloader.adv_search_focused_field = 5;
                        self.downloader.download_lyrics = !self.downloader.download_lyrics;
                    } else if rect_contains(hb.search_submit_btn, col, row) {
                        self.downloader.submit_unified_search_modal();
                    } else if rect_contains(hb.search_cancel_btn, col, row)
                        || !rect_contains(hb.search_modal_rect, col, row)
                    {
                        self.downloader.show_advanced_search_modal = false;
                        self.set_status("Closed Search & Download.");
                    }
                }
                _ => {}
            }
            return false;
        }

        // 5. Release Picker Modal (Picture 1 -> Pick a Download) & Manual Entry overlay
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_lossless_selector {
            let hb = self.downloader.hitboxes.clone();
            if self.downloader.show_swarm_dropdown {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    if rect_contains(hb.picker_swarm_dropdown_btn, col, row) {
                        self.downloader.show_swarm_dropdown = false;
                        return false;
                    }
                    let presets = crate::ui::downloader::SwarmDepthPreset::all();
                    for (idx, opt_rect) in hb.picker_swarm_option_rects.iter().enumerate() {
                        if rect_contains(*opt_rect, col, row) {
                            let chosen = presets[idx];
                            self.downloader.deep_search_swarm_count = chosen.count();
                            self.downloader.show_swarm_dropdown = false;
                            self.downloader.status_message = format!(
                                "Swarm depth set to {} — click [ + Search More ] to scan deeper.",
                                chosen.short_label()
                            );
                            return false;
                        }
                    }
                    if !rect_contains(hb.picker_swarm_dropdown_rect, col, row) {
                        self.downloader.show_swarm_dropdown = false;
                    }
                } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                    self.downloader.show_swarm_dropdown = false;
                }
                return false;
            }
            if self.downloader.show_manual_entry_modal {
                if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                    for (idx, field_rect) in hb.manual_fields.iter().enumerate() {
                        if rect_contains(*field_rect, col, row) {
                            self.downloader.manual_entry_focused_field = idx;
                            return false;
                        }
                    }
                    if !rect_contains(hb.manual_modal_rect, col, row) {
                        self.downloader.show_manual_entry_modal = false;
                    }
                } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                    self.downloader.show_manual_entry_modal = false;
                }
                return false;
            }
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    self.downloader.scroll_lossless_picker(-3);
                }
                MouseEventKind::ScrollDown => {
                    self.downloader.scroll_lossless_picker(3);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if rect_contains(hb.picker_keybinds_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.keybinds_modal.open(KeybindsCategory::ReleasePicker);
                    } else if rect_contains(hb.picker_scope_single, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.download_entire_album = false;
                        self.downloader.selected_lossless_idx = 0;
                        self.downloader.lossless_list_state.select(Some(0));
                    } else if rect_contains(hb.picker_scope_album, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.download_entire_album = true;
                        self.downloader.selected_lossless_idx = 0;
                        self.downloader.lossless_list_state.select(Some(0));
                    } else if rect_contains(hb.picker_sort_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.handle_key(KeyCode::Char('s'));
                    } else if rect_contains(hb.picker_filter_btn, col, row) {
                        self.downloader.is_filtering_lossless = true;
                    } else if rect_contains(hb.picker_swarm_dropdown_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.show_swarm_dropdown = !self.downloader.show_swarm_dropdown;
                    } else if rect_contains(hb.picker_search_more_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        if !self.downloader.deep_search_running {
                            self.downloader.start_deep_swarm_search();
                        }
                    } else if rect_contains(hb.picker_stop_search_btn, col, row) {
                        self.downloader.stop_deep_swarm_search();
                    } else if rect_contains(hb.picker_download_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.stop_deep_swarm_search();
                        self.downloader.confirm_lossless_selection();
                    } else if rect_contains(hb.picker_fast_web_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.trigger_direct_cdn_ingest();
                    } else if rect_contains(hb.picker_check_quality_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.probe_selected_candidate_authenticity();
                    } else if rect_contains(hb.picker_view_album_btn, col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.jump_to_matching_album_for_selected_track();
                    } else if let Some(track_idx) = self.downloader.picker_album_track_at(col, row) {
                        self.downloader.is_filtering_lossless = false;
                        if self.is_double_click(col, row) {
                            self.downloader.download_single_track_from_selected_album(track_idx);
                        }
                    } else if let Some(idx) = self.downloader.picker_row_at(col, row) {
                        self.downloader.is_filtering_lossless = false;
                        self.downloader.bypass_fake_warning = false;
                        self.downloader.selected_lossless_idx = idx;
                        self.downloader.lossless_list_state.select(Some(idx));
                        if self.is_double_click(col, row) {
                            self.downloader.confirm_lossless_selection();
                        }
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.downloader.is_filtering_lossless = false;
                    if let Some(idx) = self.downloader.picker_row_at(col, row) {
                        self.downloader.selected_lossless_idx = idx;
                        self.downloader.lossless_list_state.select(Some(idx));
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::ReleaseCandidate(idx),
                            col,
                            row,
                        ));
                    } else {
                        let idx = self.downloader.selected_lossless_idx;
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::ReleaseCandidate(idx),
                            col,
                            row,
                        ));
                    }
                }
                _ => {}
            }
            return false;
        }

        // 5b. Intercept Workspace Secondary Modals BEFORE Top Header so clicks never leak or strand modals
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_seed_expansion_modal {
            let hb = self.downloader.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.downloader.seed_expansion_editing_time = false;
                if rect_contains(hb.seed_btn_expand, col, row) {
                    self.downloader.handle_key(KeyCode::Char('p'));
                } else if rect_contains(hb.seed_btn_use, col, row) {
                    self.downloader.handle_key(KeyCode::Char('u'));
                } else if rect_contains(hb.seed_btn_cancel, col, row)
                    || !rect_contains(hb.seed_modal_rect, col, row)
                {
                    self.downloader.handle_key(KeyCode::Esc);
                }
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                self.downloader.seed_expansion_editing_time = false;
                self.downloader.handle_key(KeyCode::Esc);
            }
            return false;
        }
        if self.active_mode == WorkstationMode::Downloader && self.downloader.show_query_override_modal {
            let hb = self.downloader.hitboxes.clone();
            if (matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                && !rect_contains(hb.query_override_rect, col, row))
                || matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right))
            {
                self.downloader.handle_key(KeyCode::Esc);
            }
            return false;
        }
        if self.active_mode == WorkstationMode::StreamingHub && self.streaming_hub.account_modal.is_open {
            if self.streaming_hub.account_modal.link_bank_modal.is_open {
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Up);
                    }
                    MouseEventKind::ScrollDown => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Down);
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.streaming_hub.account_modal.link_bank_modal.handle_key(KeyCode::Esc);
                    }
                    _ => {}
                }
                return false;
            }
            let ahb = self.streaming_hub.account_modal.hitboxes.clone();
            match mouse.kind {
                MouseEventKind::ScrollUp => {
                    if rect_contains(ahb.track_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 7;
                    } else if rect_contains(ahb.playlist_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 6;
                    }
                    self.streaming_hub.handle_key(KeyCode::Up);
                }
                MouseEventKind::ScrollDown => {
                    if rect_contains(ahb.track_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 7;
                    } else if rect_contains(ahb.playlist_list_area, col, row) {
                        self.streaming_hub.account_modal.focused_field = 6;
                    }
                    self.streaming_hub.handle_key(KeyCode::Down);
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if rect_contains(ahb.btn_close, col, row)
                        || (ahb.modal_rect.width > 0 && !rect_contains(ahb.modal_rect, col, row))
                    {
                        self.streaming_hub.account_modal.pending_auto_action = None;
                        self.streaming_hub.account_modal.pending_wait_ids.clear();
                        self.streaming_hub.account_modal.is_open = false;
                        self.set_status("Closed Saved Playlists.");
                    } else if rect_contains(ahb.btn_add_scrape, col, row) {
                        self.streaming_hub.account_modal.submit_paste_url();
                    } else if rect_contains(ahb.url_input, col, row) {
                        self.streaming_hub.account_modal.focused_field = 8;
                    } else if rect_contains(ahb.btn_paste_mode, col, row) {
                        let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                        self.set_status(&format!(
                            "Playlist paste mode: {} ({})",
                            mode.short_label(),
                            mode.description()
                        ));
                    } else if rect_contains(ahb.btn_sync_all, col, row) {
                        self.streaming_hub.account_modal.sync_all_saved_playlists();
                    } else if rect_contains(ahb.btn_browser_sync, col, row) {
                        self.streaming_hub.account_modal.auto_detect();
                    } else if rect_contains(ahb.btn_playlists_all, col, row) {
                        self.streaming_hub.account_modal.set_all_collections_checked(true);
                    } else if rect_contains(ahb.btn_playlists_none, col, row) {
                        self.streaming_hub.account_modal.set_all_collections_checked(false);
                    } else if rect_contains(ahb.btn_resync, col, row) {
                        self.streaming_hub.account_modal.resync_selected_playlist();
                    } else if rect_contains(ahb.btn_remove, col, row) {
                        self.streaming_hub.account_modal.remove_selected_playlist();
                    } else if rect_contains(ahb.btn_select_all, col, row) {
                        self.streaming_hub.account_modal.select_all_current_tracks(true);
                    } else if rect_contains(ahb.btn_clear_sel, col, row) {
                        self.streaming_hub.account_modal.select_all_current_tracks(false);
                    } else if rect_contains(ahb.btn_sort, col, row) {
                        self.streaming_hub.account_modal.focused_field = 5;
                        self.streaming_hub.account_modal.handle_key(KeyCode::Char('o'));
                    } else if rect_contains(ahb.btn_play_selected, col, row) {
                        if let Some(action) = self.streaming_hub.account_modal.trigger_play_selected() {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if rect_contains(ahb.btn_add_queue, col, row) {
                        if let Some(action) = self.streaming_hub.account_modal.trigger_add_to_queue() {
                            self.streaming_hub.apply_account_modal_action(action);
                        }
                    } else if let Some((_, idx)) = ahb.playlist_checkbox_rects.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        self.streaming_hub.account_modal.toggle_collection_checked(*idx);
                    } else if let Some((_, idx)) = ahb.playlist_rows.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        let idx = *idx;
                        if self.is_double_click(col, row) {
                            if let Some(action) = self.streaming_hub.account_modal.trigger_play_single_collection(idx) {
                                self.streaming_hub.apply_account_modal_action(action);
                            }
                        } else {
                            self.streaming_hub.account_modal.select_collection(idx);
                        }
                    } else if let Some((_, idx)) = ahb.track_rows.iter().find(|(r, _)| rect_contains(*r, col, row)) {
                        self.streaming_hub.account_modal.toggle_track_selection(*idx);
                    }
                }
                MouseEventKind::Down(MouseButton::Right) => {
                    self.streaming_hub.account_modal.pending_auto_action = None;
                    self.streaming_hub.account_modal.pending_wait_ids.clear();
                    self.streaming_hub.account_modal.is_open = false;
                }
                _ => {}
            }
            return false;
        }
        if self.active_mode == WorkstationMode::StreamingHub && self.streaming_hub.sort_modal_open {
            let shb = self.streaming_hub.hitboxes.clone();
            if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                if rect_contains(shb.btn_queue_sort, col, row) {
                    self.streaming_hub.sort_modal_open = false;
                    return false;
                }
                for (idx, r) in shb.sort_mode_rows.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.sort_modal_selected_idx = idx;
                        self.streaming_hub.handle_key(KeyCode::Enter);
                        return false;
                    }
                }
                let priorities = [
                    crate::harvest::library_sync::DividerPlatformPriority::SpotifyFirst,
                    crate::harvest::library_sync::DividerPlatformPriority::AppleMusicFirst,
                    crate::harvest::library_sync::DividerPlatformPriority::YouTubeFirst,
                ];
                for (idx, r) in shb.sort_platform_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.set_divider_platform_priority(priorities[idx]);
                        return false;
                    }
                }
                let subsorts = [
                    crate::harvest::library_sync::DividerSubSort::LatestAdded,
                    crate::harvest::library_sync::DividerSubSort::OldestAdded,
                    crate::harvest::library_sync::DividerSubSort::ArtistAZ,
                    crate::harvest::library_sync::DividerSubSort::TitleAZ,
                    crate::harvest::library_sync::DividerSubSort::DurationShortest,
                    crate::harvest::library_sync::DividerSubSort::DurationLongest,
                ];
                for (idx, r) in shb.sort_subsort_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.set_divider_sub_sort(subsorts[idx]);
                        return false;
                    }
                }
                let colors = [
                    crate::harvest::library_sync::PlatformColorMode::None,
                    crate::harvest::library_sync::PlatformColorMode::Accent,
                    crate::harvest::library_sync::PlatformColorMode::Full,
                ];
                for (idx, r) in shb.sort_color_pills.iter().enumerate() {
                    if rect_contains(*r, col, row) {
                        self.streaming_hub.set_platform_color_mode(colors[idx]);
                        return false;
                    }
                }
                if !rect_contains(shb.sort_modal_rect, col, row) {
                    self.streaming_hub.sort_modal_open = false;
                }
            } else if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Right)) {
                self.streaming_hub.sort_modal_open = false;
            }
            return false;
        }

        // 6. Top Header Workspace Pills & Interactive Status Controls (Sound / DAC / Theme / DSP / Update)
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                for &(rect, mode) in &self.header_mode_hitboxes {
                    if rect_contains(rect, col, row) {
                        self.clear_workspace_text_edit_flags();
                        self.active_mode = mode;
                        self.set_status(&format!("Switched to {:?}", mode));
                        return false;
                    }
                }
                if rect_contains(self.header_hitboxes.btn_sound_engine, col, row) {
                    let (_, msg) = self.streamer.toggle_input_capture();
                    self.set_status(&msg);
                    return false;
                }
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    let new_flavor = self.streamer.cycle_dac_flavor();
                    self.set_status(&format!("DAC: {}", new_flavor.label()));
                    return false;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.theme.cycle();
                    self.set_status(&format!("Theme: {}", self.theme.name));
                    return false;
                }
                if rect_contains(self.header_hitboxes.btn_dsp_status, col, row) {
                    let toggled = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                        pipe.bypass = !pipe.bypass;
                        Some(pipe.bypass)
                    } else {
                        None
                    };
                    if let Some(bypassed) = toggled {
                        self.streamer.publish_pipeline_params();
                        self.set_status(if bypassed {
                            "DSP Bypass: ON (Clean Pass-Through)"
                        } else {
                            "DSP Bypass: OFF (Active)"
                        });
                    }
                    return false;
                }
                if rect_contains(self.header_hitboxes.btn_update, col, row) {
                    let _ = self.update_modal.open_or_check_now();
                    return false;
                }
            }
            MouseEventKind::Down(MouseButton::Right) => {
                if rect_contains(self.header_hitboxes.btn_dac, col, row) {
                    let new_flavor = self.streamer.cycle_dac_flavor_reverse();
                    self.set_status(&format!("DAC: {}", new_flavor.label()));
                    return false;
                }
                if rect_contains(self.header_hitboxes.btn_theme, col, row) {
                    self.theme.cycle_reverse();
                    self.set_status(&format!("Theme: {}", self.theme.name));
                    return false;
                }
            }
            _ => {}
        }

        // 7. Workspace-Specific Mouse Interactions & Right-Click Context Menus
        match self.active_mode {
            WorkstationMode::Downloader => {
                let hb = self.downloader.hitboxes.clone();
                // Secondary Downloader Modals (Seed Expansion & Query Override)
                if self.downloader.show_seed_expansion_modal {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left)) {
                        if rect_contains(hb.seed_btn_expand, col, row) {
                            self.downloader.handle_key(KeyCode::Char('p'));
                        } else if rect_contains(hb.seed_btn_use, col, row) {
                            self.downloader.handle_key(KeyCode::Char('u'));
                        } else if rect_contains(hb.seed_btn_cancel, col, row)
                            || !rect_contains(hb.seed_modal_rect, col, row)
                        {
                            self.downloader.handle_key(KeyCode::Esc);
                        }
                    }
                    return false;
                }
                if self.downloader.show_query_override_modal {
                    if matches!(mouse.kind, MouseEventKind::Down(MouseButton::Left))
                        && !rect_contains(hb.query_override_rect, col, row)
                    {
                        self.downloader.handle_key(KeyCode::Esc);
                    }
                    return false;
                }

                match mouse.kind {
                    MouseEventKind::ScrollUp => match self.downloader.active_tab {
                        DownloaderTab::Queue => {
                            self.downloader.scroll_queue(-2);
                        }
                        DownloaderTab::Eq => {
                            for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.downloader.selected_band = i;
                                    break;
                                }
                            }
                            self.downloader.handle_key(KeyCode::Up);
                            self.sync_downloader_eq();
                        }
                        DownloaderTab::Visuals => {
                            self.downloader.handle_key(KeyCode::Up);
                        }
                    },
                    MouseEventKind::ScrollDown => match self.downloader.active_tab {
                        DownloaderTab::Queue => {
                            self.downloader.scroll_queue(2);
                        }
                        DownloaderTab::Eq => {
                            for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.downloader.selected_band = i;
                                    break;
                                }
                            }
                            self.downloader.handle_key(KeyCode::Down);
                            self.sync_downloader_eq();
                        }
                        DownloaderTab::Visuals => {
                            self.downloader.handle_key(KeyCode::Down);
                        }
                    },
                    MouseEventKind::Down(MouseButton::Left) => {
                        if rect_contains(hb.tab_queue, col, row) {
                            self.downloader.active_tab = DownloaderTab::Queue;
                        } else if rect_contains(hb.tab_eq, col, row) {
                            self.downloader.active_tab = DownloaderTab::Eq;
                        } else if rect_contains(hb.tab_visuals, col, row) {
                            self.downloader.active_tab = DownloaderTab::Visuals;
                            self.downloader.load_selected_track_into_player();
                        } else if rect_contains(hb.btn_search_download, col, row) {
                            self.downloader.open_search_modal();
                        } else if rect_contains(hb.btn_soulseek_account, col, row) {
                            self.nicotine_modal.open_accounts();
                            self.set_status("Opened Soulseek Account & Sharing settings.");
                        } else {
                            match self.downloader.active_tab {
                                DownloaderTab::Queue => {
                                    if let Some(idx) = self.downloader.queue_row_at(col, row) {
                                        self.downloader.selected_job_idx = idx;
                                        self.downloader.job_list_state.select(Some(idx));
                                        if self.is_double_click(col, row) {
                                            if let Some(job) = self.downloader.jobs.get(idx) {
                                                match &job.phase {
                                                    JobPhase::AwaitingSelection(_, _) => {
                                                        self.downloader.open_picker_for_job(idx);
                                                    }
                                                    JobPhase::Completed => {
                                                        self.downloader.active_tab = DownloaderTab::Visuals;
                                                        self.downloader.load_selected_track_into_player();
                                                    }
                                                    _ => {}
                                                }
                                            }
                                        }
                                    }
                                }
                                DownloaderTab::Eq => {
                                    if rect_contains(hb.eq_bypass_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('b'));
                                        self.sync_downloader_eq();
                                    } else if rect_contains(hb.eq_hpf_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('h'));
                                        self.sync_downloader_eq();
                                    } else if rect_contains(hb.eq_air_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('a'));
                                        self.sync_downloader_eq();
                                    } else {
                                        for (i, band_rect) in hb.eq_band_cols.iter().enumerate() {
                                            if rect_contains(*band_rect, col, row) {
                                                self.downloader.selected_band = i;
                                                let track_top = band_rect.y.saturating_add(2);
                                                let track_bottom = band_rect.y.saturating_add(band_rect.height.saturating_sub(2));
                                                if row >= track_top && track_bottom > track_top {
                                                    let norm = 1.0 - ((row - track_top) as f32 / (track_bottom - track_top) as f32).clamp(0.0, 1.0);
                                                    let raw_db = -12.0 + norm * 24.0;
                                                    let snapped = (raw_db * 2.0).round() / 2.0;
                                                    self.downloader.band_gains[i] = snapped.clamp(-12.0, 12.0);
                                                    self.sync_downloader_eq();
                                                }
                                                break;
                                            }
                                        }
                                    }
                                }
                                DownloaderTab::Visuals => {
                                    if rect_contains(hb.player_state_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char(' '));
                                    } else if rect_contains(hb.player_vol_btn, col, row) {
                                        self.downloader.handle_key(KeyCode::Char('m'));
                                    } else if rect_contains(hb.player_seek_bar, col, row) && hb.player_seek_bar.width > 2 {
                                        let rel = col.saturating_sub(hb.player_seek_bar.x + 1) as f32
                                            / (hb.player_seek_bar.width - 2).max(1) as f32;
                                        let (cur, total) = self.downloader.player.position();
                                        if total > 0.0 {
                                            let target = rel.clamp(0.0, 1.0) * total;
                                            self.downloader.player.seek_by(target - cur);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        if let Some(idx) = self.downloader.queue_row_at(col, row) {
                            self.downloader.selected_job_idx = idx;
                            self.downloader.job_list_state.select(Some(idx));
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::DownloadJob(idx),
                                col,
                                row,
                            ));
                        } else {
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::DownloaderCanvas,
                                col,
                                row,
                            ));
                        }
                    }
                    _ => {}
                }
            }
            WorkstationMode::SystemEq => {
                let eq_hb = self.system_eq_hitboxes.clone();
                match mouse.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        // Sub-tabs [1]..[5]
                        for (i, tab_rect) in eq_hb.tabs.iter().enumerate() {
                            if rect_contains(*tab_rect, col, row) {
                                self.active_tab = i;
                                return false;
                            }
                        }

                        match self.active_tab {
                            0 => {
                                // 10-Band EQ: click a band column to select & set gain from vertical position
                                for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                                    if rect_contains(*band_rect, col, row) {
                                        self.selected_band = i;
                                        let track_top = band_rect.y.saturating_add(2);
                                        let track_bottom = band_rect.y.saturating_add(band_rect.height.saturating_sub(2));
                                        if row >= track_top && track_bottom > track_top {
                                            let norm = 1.0 - ((row - track_top) as f32 / (track_bottom - track_top) as f32).clamp(0.0, 1.0);
                                            let raw_db = -12.0 + norm * 24.0;
                                            let snapped = (raw_db * 2.0).round() / 2.0;
                                            self.band_gains[i] = snapped.clamp(-12.0, 12.0);
                                            self.sync_graphic_eq();
                                        }
                                        return false;
                                    }
                                }
                            }
                            1 => {
                                // Redesigned [2] Sound Enhancer: top bar, 4 category tabs, direct slider & toggle clicks
                                if rect_contains(eq_hb.mastering_preset_prev, col, row) {
                                    self.cycle_mastering_preset(false);
                                } else if rect_contains(eq_hb.mastering_preset_next, col, row)
                                    || rect_contains(eq_hb.mastering_preset_label, col, row)
                                {
                                    self.cycle_mastering_preset(true);
                                } else if rect_contains(eq_hb.mastering_dac_prev, col, row) {
                                    let flavor = self.streamer.cycle_dac_flavor_reverse();
                                    self.set_status(&format!("Sound Flavor: {}", flavor.label()));
                                } else if rect_contains(eq_hb.mastering_dac_next, col, row)
                                    || rect_contains(eq_hb.mastering_dac_label, col, row)
                                {
                                    let flavor = self.streamer.cycle_dac_flavor();
                                    self.set_status(&format!("Sound Flavor: {}", flavor.label()));
                                } else if rect_contains(eq_hb.mastering_reset_btn, col, row) {
                                    self.reset_all_settings();
                                } else {
                                    // Check 4 category tabs
                                    for (cat_idx, cat_rect) in eq_hb.mastering_cat_tabs.iter().enumerate() {
                                        if rect_contains(*cat_rect, col, row) {
                                            self.mastering_category = cat_idx;
                                            let ctrls = mastering_controls_for_category(cat_idx);
                                            self.selected_mastering_idx = ctrls[0];
                                            return false;
                                        }
                                    }
                                    // Check individual control rows & sliders/toggles
                                    for &(ctrl_idx, full_row, ctrl_rect) in &eq_hb.mastering_rows {
                                        if rect_contains(full_row, col, row) {
                                            let already = self.selected_mastering_idx == ctrl_idx;
                                            self.selected_mastering_idx = ctrl_idx;
                                            if rect_contains(ctrl_rect, col, row) && ctrl_rect.width > 1 {
                                                let ratio = col.saturating_sub(ctrl_rect.x) as f32
                                                    / ctrl_rect.width.saturating_sub(1).max(1) as f32;
                                                if !self.set_mastering_slider_ratio(ctrl_idx, ratio) {
                                                    self.cycle_mastering_control(true);
                                                }
                                            } else if already || self.is_double_click(col, row) {
                                                self.cycle_mastering_control(true);
                                            }
                                            return false;
                                        }
                                    }
                                }
                            }
                            2 => {
                                // Redesigned [3] Audio Output: mode pills, status pill, individual devices, actions, 4 speed presets
                                if rect_contains(eq_hb.routing_mode_sys, col, row) {
                                    let (_, msg) = self.streamer.set_input_capture_user(true);
                                    self.routing_device_cache = None;
                                    self.set_status(&msg);
                                } else if rect_contains(eq_hb.routing_mode_app, col, row) {
                                    let (_, msg) = self.streamer.set_input_capture_user(false);
                                    self.routing_device_cache = None;
                                    self.set_status(&msg);
                                } else if rect_contains(eq_hb.routing_status_btn, col, row)
                                    || rect_contains(eq_hb.routing_pause_btn, col, row)
                                {
                                    let paused = self.streamer.toggle_pause();
                                    self.set_status(if paused {
                                        "Audio playback paused."
                                    } else {
                                        "Audio playback resumed."
                                    });
                                } else if rect_contains(eq_hb.routing_auto_btn, col, row) {
                                    if self.streamer.user_pinned_output {
                                        let (dev, _) = self.streamer.rescan_output_devices(true);
                                        self.routing_device_cache = None;
                                        self.sync_active_transducer_gear();
                                        self.set_status(&format!("Auto-Pick Best ON -> {}", dev));
                                    } else {
                                        self.streamer.user_pinned_output = true;
                                        self.set_status("Auto-Pick Best OFF (Current speaker pinned).");
                                    }
                                } else if rect_contains(eq_hb.routing_refresh_btn, col, row) {
                                    let (dev, _) = self.streamer.rescan_output_devices(false);
                                    self.routing_device_cache = None;
                                    self.sync_active_transducer_gear();
                                    self.set_status(&format!("Refreshed audio devices (Active: {}).", dev));
                                } else if rect_contains(eq_hb.routing_resync_btn, col, row) {
                                    self.streamer.force_resync();
                                    self.set_status("Audio engine re-synced cleanly.");
                                } else {
                                    // 4 plain-English delay presets
                                    let target_modes = [
                                        SyncMode::Extreme,
                                        SyncMode::Ultra,
                                        SyncMode::Balanced,
                                        SyncMode::Stable,
                                    ];
                                    for (idx, btn) in eq_hb.routing_sync_btns.iter().enumerate() {
                                        if rect_contains(*btn, col, row) {
                                            let target = target_modes[idx];
                                            self.streamer.set_sync_mode(target);
                                            self.set_status(&format!("Audio Delay Preset: {}", target.label()));
                                            return false;
                                        }
                                    }
                                    // Individually clickable speaker / headphone rows
                                    for (dev_name, dev_rect) in &eq_hb.routing_device_rows {
                                        if rect_contains(*dev_rect, col, row) {
                                            let chosen = self.streamer.select_output_device_by_name(dev_name);
                                            self.routing_device_cache = None;
                                            self.sync_active_transducer_gear();
                                            self.set_status(&format!("Sound output switched to: {}", chosen));
                                            return false;
                                        }
                                    }
                                }
                            }
                            3 => {
                                // AutoEQ & Presets Library
                                if rect_contains(eq_hb.autoeq_gear_btn, col, row) {
                                    self.gear_modal.open(&self.gear_profile);
                                } else if rect_contains(eq_hb.autoeq_preset_list, col, row) {
                                    let rel_y = row.saturating_sub(eq_hb.autoeq_preset_list.y) as usize;
                                    let idx = self.mastering_preset_list_state.offset() + rel_y;
                                    if idx < self.mastering_presets.len() {
                                        self.selected_mastering_preset_idx = idx;
                                        self.mastering_preset_list_state.select(Some(idx));
                                        if self.is_double_click(col, row) {
                                            self.apply_mastering_preset_index(idx);
                                        }
                                    }
                                } else if rect_contains(eq_hb.autoeq_graph_area, col, row) {
                                    self.handle_tab_key(KeyCode::Char('v'));
                                }
                            }
                            4 => {
                                if rect_contains(eq_hb.visuals_area, col, row) {
                                    self.visuals.handle_key(KeyCode::Tab);
                                }
                            }
                            _ => {}
                        }
                    }
                    MouseEventKind::ScrollUp => match self.active_tab {
                        0 => {
                            for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.selected_band = i;
                                    break;
                                }
                            }
                            self.band_gains[self.selected_band] =
                                (self.band_gains[self.selected_band] + 0.5).min(12.0);
                            self.sync_graphic_eq();
                        }
                        1 => {
                            let mut hit_row = false;
                            for &(ctrl_idx, full_row, _) in &eq_hb.mastering_rows {
                                if rect_contains(full_row, col, row) {
                                    self.selected_mastering_idx = ctrl_idx;
                                    self.cycle_mastering_control(true);
                                    hit_row = true;
                                    break;
                                }
                            }
                            if !hit_row {
                                self.handle_tab_key(KeyCode::Up);
                            }
                        }
                        2 => {
                            let dev = self.streamer.step_output_device(-1);
                            self.routing_device_cache = None;
                            self.sync_active_transducer_gear();
                            self.set_status(&format!("Sound output switched to: {}", dev));
                        }
                        3 => {
                            self.selected_mastering_preset_idx =
                                self.selected_mastering_preset_idx.saturating_sub(2);
                            self.mastering_preset_list_state
                                .select(Some(self.selected_mastering_preset_idx));
                        }
                        4 => {
                            self.visuals.handle_key(KeyCode::Left);
                        }
                        _ => {}
                    },
                    MouseEventKind::ScrollDown => match self.active_tab {
                        0 => {
                            for (i, band_rect) in eq_hb.eq_band_cols.iter().enumerate() {
                                if rect_contains(*band_rect, col, row) {
                                    self.selected_band = i;
                                    break;
                                }
                            }
                            self.band_gains[self.selected_band] =
                                (self.band_gains[self.selected_band] - 0.5).max(-12.0);
                            self.sync_graphic_eq();
                        }
                        1 => {
                            let mut hit_row = false;
                            for &(ctrl_idx, full_row, _) in &eq_hb.mastering_rows {
                                if rect_contains(full_row, col, row) {
                                    self.selected_mastering_idx = ctrl_idx;
                                    self.cycle_mastering_control(false);
                                    hit_row = true;
                                    break;
                                }
                            }
                            if !hit_row {
                                self.handle_tab_key(KeyCode::Down);
                            }
                        }
                        2 => {
                            let dev = self.streamer.step_output_device(1);
                            self.routing_device_cache = None;
                            self.sync_active_transducer_gear();
                            self.set_status(&format!("Sound output switched to: {}", dev));
                        }
                        3 => {
                            if !self.mastering_presets.is_empty() {
                                self.selected_mastering_preset_idx =
                                    (self.selected_mastering_preset_idx + 2)
                                        .min(self.mastering_presets.len() - 1);
                                self.mastering_preset_list_state
                                    .select(Some(self.selected_mastering_preset_idx));
                            }
                        }
                        4 => {
                            self.visuals.handle_key(KeyCode::Right);
                        }
                        _ => {}
                    },
                    MouseEventKind::Down(MouseButton::Right) => {
                        self.context_menu = Some(ContextMenuState::open(
                            ContextTarget::SystemEqCanvas,
                            col,
                            row,
                        ));
                    }
                    _ => {}
                }
            }
            WorkstationMode::StreamingHub => {
                let shb = self.streaming_hub.hitboxes.clone();
                match mouse.kind {
                    MouseEventKind::ScrollUp => {
                        if rect_contains(shb.vol_bar, col, row)
                            || rect_contains(shb.btn_vol_down, col, row)
                            || rect_contains(shb.btn_vol_up, col, row)
                        {
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else {
                            self.streaming_hub.scroll_queue(-3);
                        }
                    }
                    MouseEventKind::ScrollDown => {
                        if rect_contains(shb.vol_bar, col, row)
                            || rect_contains(shb.btn_vol_down, col, row)
                            || rect_contains(shb.btn_vol_up, col, row)
                        {
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(-5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else {
                            self.streaming_hub.scroll_queue(3);
                        }
                    }
                    MouseEventKind::Down(MouseButton::Left) => {
                        if rect_contains(shb.btn_paste_mode, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            let mode = self.streaming_hub.account_modal.toggle_paste_mode();
                            self.set_status(&format!(
                                "Playlist paste mode: {} ({})",
                                mode.short_label(),
                                mode.description()
                            ));
                        } else if rect_contains(shb.btn_import_playlist, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.account_modal.open_for_import();
                        } else if rect_contains(shb.btn_saved_playlists, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.account_modal.open_saved_playlists();
                        } else if rect_contains(shb.btn_queue_sort, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.toggle_sort_modal();
                        } else if rect_contains(shb.search_bar, col, row) {
                            self.streaming_hub.is_editing_search = true;
                        } else if rect_contains(shb.viz_area, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.cycle_viz_mode();
                            self.set_status(&format!(
                                "Visualizer switched to {}",
                                self.streaming_hub.viz_mode.label()
                            ));
                        } else if rect_contains(shb.btn_prev, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.play_previous();
                        } else if rect_contains(shb.btn_play_pause, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char(' '));
                        } else if rect_contains(shb.btn_next, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.play_next();
                        } else if rect_contains(shb.btn_shuffle, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char('z'));
                        } else if rect_contains(shb.btn_loop, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.handle_key(KeyCode::Char('r'));
                        } else if rect_contains(shb.btn_vol_down, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(-5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else if rect_contains(shb.btn_vol_up, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            if let Some(ref p) = self.streaming_hub.player {
                                let v = p.adjust_volume_pct(5);
                                self.set_status(&format!("Stream Volume: {}%", v));
                            }
                        } else if rect_contains(shb.vol_bar, col, row) && shb.vol_bar.width > 1 {
                            self.streaming_hub.is_editing_search = false;
                            let rel = col.saturating_sub(shb.vol_bar.x) as f32
                                / shb.vol_bar.width.saturating_sub(1).max(1) as f32;
                            let pct = (rel.clamp(0.0, 1.0) * 100.0).round() as usize;
                            if let Some(ref p) = self.streaming_hub.player {
                                p.set_volume_pct(pct.min(100));
                                self.set_status(&format!("Stream Volume: {}%", pct.min(100)));
                            }
                        } else if rect_contains(shb.progress_bar, col, row) && shb.progress_bar.width > 1 {
                            self.streaming_hub.is_editing_search = false;
                            let rel = col.saturating_sub(shb.progress_bar.x) as f32
                                / shb.progress_bar.width.saturating_sub(1).max(1) as f32;
                            if let Some(ref p) = self.streaming_hub.player {
                                let (cur, total) = p.position();
                                if total > 0.0 {
                                    let target = rel.clamp(0.0, 1.0) * total;
                                    p.seek_by(target - cur);
                                }
                            }
                        } else if rect_contains(shb.btn_preset_prev, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.cycle_mastering_preset(false);
                            self.sync_dsp_telemetry();
                        } else if rect_contains(shb.btn_preset_next, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.cycle_mastering_preset(true);
                            self.sync_dsp_telemetry();
                        } else if rect_contains(shb.btn_tune_eq, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.active_mode = WorkstationMode::SystemEq;
                            self.active_tab = 1; // Sound Enhancer
                            self.set_status("Opened Sound Enhancer.");
                        } else if rect_contains(shb.btn_toggle_bypass, col, row) {
                            self.streaming_hub.is_editing_search = false;
                            let toggled = if let Ok(mut pipe) = self.streamer.pipeline.lock() {
                                pipe.bypass = !pipe.bypass;
                                Some(pipe.bypass)
                            } else {
                                None
                            };
                            if let Some(bypassed) = toggled {
                                self.streamer.publish_pipeline_params();
                                self.sync_dsp_telemetry();
                                self.set_status(if bypassed {
                                    "Sound Engine: Bypassed (Original Sound)"
                                } else {
                                    "Sound Engine: Active"
                                });
                            }
                        } else if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                            self.streaming_hub.is_editing_search = false;
                            self.streaming_hub.selected_idx = idx;
                            self.streaming_hub.queue_list_state.select(Some(idx));
                            if self.is_double_click(col, row) {
                                self.streaming_hub.handle_key(KeyCode::Enter);
                            }
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        if let Some(idx) = self.streaming_hub.queue_row_at(col, row) {
                            self.streaming_hub.selected_idx = idx;
                            self.streaming_hub.queue_list_state.select(Some(idx));
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::StreamingTrack(idx),
                                col,
                                row,
                            ));
                        } else {
                            self.context_menu = Some(ContextMenuState::open(
                                ContextTarget::StreamingCanvas,
                                col,
                                row,
                            ));
                        }
                    }
                    _ => {}
                }
            }
        }

        false
    }

    /// Executes a chosen right-click context menu action. Returns `true` if Quit requested.
    pub fn execute_context_action(&mut self, action: ContextAction) -> bool {
        match action {
            // Release Picker (Picture 1)
            ContextAction::ReleaseDownloadTrack => {
                self.downloader.download_entire_album = false;
                self.downloader.confirm_lossless_selection();
            }
            ContextAction::ReleaseDownloadAlbum => {
                self.downloader.download_entire_album = true;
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
                self.downloader.is_filtering_lossless = true;
            }
            ContextAction::ReleaseEditSearch => {
                self.downloader.handle_key(KeyCode::F(2));
            }

            // Download Queue (Picture 2)
            ContextAction::JobPlayTrack(idx) => {
                if idx < self.downloader.jobs.len() {
                    self.downloader.selected_job_idx = idx;
                    self.downloader.job_list_state.select(Some(idx));
                    self.downloader.active_tab = DownloaderTab::Visuals;
                    self.downloader.load_selected_track_into_player();
                }
            }
            ContextAction::JobOpenReleasePicker(idx) => {
                if !self.downloader.open_picker_for_job(idx) {
                    if let Some(job) = self.downloader.jobs.get(idx) {
                        let name = job.display_name.clone();
                        self.downloader.open_search_modal_with_text(&name);
                        self.set_status("No cached picker list — opened Search & Download for this track.");
                    }
                }
            }
            ContextAction::JobEnhanceQuality(idx) => {
                if idx < self.downloader.jobs.len() {
                    self.downloader.selected_job_idx = idx;
                    self.downloader.job_list_state.select(Some(idx));
                    self.downloader.trigger_enhancement();
                }
            }
            ContextAction::JobSearchSameTrackAgain(idx) => {
                if let Some(job) = self.downloader.jobs.get(idx) {
                    let query = job.display_name.clone();
                    self.downloader.open_search_modal_with_text(&query);
                }
            }
            ContextAction::JobCopyTrackTitle(idx) => {
                if let Some(job) = self.downloader.jobs.get(idx) {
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

fn truncate_text(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else if max_chars > 1 {
        let mut out: String = s.chars().take(max_chars - 1).collect();
        out.push('…');
        out
    } else {
        "…".to_string()
    }
}

/// Controls grouped into 4 intuitive plain-English categories for `[2] Sound Enhancer`.
fn mastering_controls_for_category(category: usize) -> &'static [usize] {
    match category {
        0 => &[0, 1, 2, 3, 5],          // Tone & Space
        1 => &[9, 8, 13, 10, 12, 4],    // Polish & Clarity
        2 => &[6, 7, 15, 14, 11],       // Analog & Depth
        3 => &[16, 17, 18, 19],         // Gaming & Focus
        _ => &[0, 1, 2, 3, 5],
    }
}

fn mastering_category_for_control(ctrl_idx: usize) -> usize {
    for cat in 0..4 {
        if mastering_controls_for_category(cat).contains(&ctrl_idx) {
            return cat;
        }
    }
    0
}

fn mastering_friendly_name(ctrl_idx: usize) -> &'static str {
    match ctrl_idx {
        0 => "Room Width",
        1 => "Warmth",
        2 => "Crispness",
        3 => "Deep Bass",
        4 => "Tight Bass Center",
        5 => "Headphone Relief",
        6 => "Vintage Tape Glow",
        7 => "Silky Highs",
        8 => "Punch & Impact",
        9 => "Smooth Harshness",
        10 => "Volume Glue",
        11 => "Clean Audio Edges",
        12 => "Clipping Shield",
        13 => "Evening Balance",
        14 => "3D Room Ambience",
        15 => "Full Bass Body",
        16 => "System-Wide Sound",
        17 => "Low-Delay Game Mode",
        18 => "Footstep Clarity",
        19 => "Loud-Sound Shield",
        _ => "Sound Control",
    }
}

fn mastering_friendly_guide(ctrl_idx: usize) -> (&'static str, &'static str) {
    match ctrl_idx {
        0 => (
            "Makes music feel wider, more open, and more spacious.",
            "Headphones, live concerts, orchestral & movies.",
        ),
        1 => (
            "Adds cozy, smooth warmth and takes the sharp edge off vocals.",
            "Acoustic music, jazz, vinyl feel & relaxed listening.",
        ),
        2 => (
            "Adds gentle sparkle and fine detail to cymbals, strings & voices.",
            "Darker headphones, older recordings & acoustic guitars.",
        ),
        3 => (
            "Boosts deep, felt bass rumble without muddying vocals.",
            "Hip-hop, electronic, pop & movie soundtracks.",
        ),
        4 => (
            "Keeps deep bass centered and punchy instead of scattered.",
            "Earbuds, headphones & bass-heavy electronic tracks.",
        ),
        5 => (
            "Gently blends left and right channels so headphones feel like speakers.",
            "Long listening sessions & reducing ear fatigue.",
        ),
        6 => (
            "Adds subtle classic analog warmth that blends instruments smoothly.",
            "Rock, indie, R&B & classic albums.",
        ),
        7 => (
            "Adds airy, silky brightness to the very top of the music.",
            "Vocals, strings, acoustic instruments & airy mixes.",
        ),
        8 => (
            "Makes drums, snares, and guitar plucks feel snappier and livelier.",
            "Rock, funk, drums & energetic playlists.",
        ),
        9 => (
            "Softens sharp 'S' sounds and piercing treble automatically.",
            "Bright earbuds/headphones & loud modern pop tracks.",
        ),
        10 => (
            "Gently evens out quiet and loud parts so songs feel cohesive.",
            "Everyday listening, podcasts & mixed playlists.",
        ),
        11 => (
            "Trims inaudible rumble and hiss to keep sound clean and clear.",
            "All music, older recordings & protecting speakers.",
        ),
        12 => (
            "Prevents harsh distortion or crackling when music gets loud.",
            "Always-on protection for every song and video.",
        ),
        13 => (
            "Keeps bass and treble rich and full even at quiet volume levels.",
            "Late-night listening & low-volume background music.",
        ),
        14 => (
            "Expands background ambience while keeping lead vocals centered.",
            "Live albums, movie scores & atmospheric tracks.",
        ),
        15 => (
            "Adds rich, full-bodied low-end weight to kick drums and basslines.",
            "Jazz bass, soul, electronic & thin laptop speakers.",
        ),
        16 => (
            "Routes sound from all apps and browsers through Orchestria EQ.",
            "YouTube, Spotify, movies, games & desktop audio.",
        ),
        17 => (
            "Switches to ultra-fast audio response for zero noticeable delay.",
            "Competitive games, rhythm games & fast action.",
        ),
        18 => (
            "Highlights footsteps and important in-game sound cues clearly.",
            "Shooters, battle royales & tactical multiplayer games.",
        ),
        19 => (
            "Softens sudden loud explosions and screams to protect your ears.",
            "Shooters, voice chat & late-night gaming sessions.",
        ),
        _ => (
            "Fine-tunes your sound playback in real time.",
            "Music, videos & everyday listening.",
        ),
    }
}

fn friendly_device_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "Default Output".to_string();
    }
    match trimmed.to_lowercase().as_str() {
        "pipewire" => "PipeWire System Output".to_string(),
        "pulse" => "PulseAudio System Output".to_string(),
        "default" => "System Default Output".to_string(),
        _ => trimmed.to_string(),
    }
}

/// Renders a smooth, high-resolution 2×4 Unicode Braille curve (line or filled area)
/// with zero colored backgrounds and clean plain-English Y-axis labels.
#[allow(clippy::too_many_arguments)]
fn render_braille_curve(
    samples: &VecDeque<f32>,
    min_val: f32,
    max_val: f32,
    width: usize,
    height: usize,
    y_labels: [&str; 3],
    line_color: Color,
    peak_color: Color,
    dim_color: Color,
    filled: bool,
    ref_val: Option<f32>,
) -> Vec<Line<'static>> {
    let rows = height.max(2);
    let cols = width.max(8);
    let px_w = cols * 2;
    let px_h = rows * 4;
    let span = (max_val - min_val).max(0.001);

    // Resample input into `px_w` smooth sub-column points
    let mut pts = vec![min_val; px_w];
    if !samples.is_empty() {
        let n = samples.len();
        for x in 0..px_w {
            let pos = if px_w > 1 {
                (x as f32 / (px_w - 1) as f32) * (n.saturating_sub(1)) as f32
            } else {
                0.0
            };
            let i0 = (pos.floor() as usize).min(n - 1);
            let i1 = (i0 + 1).min(n - 1);
            let frac = pos - i0 as f32;
            let v = samples[i0] * (1.0 - frac) + samples[i1] * frac;
            pts[x] = v.clamp(min_val, max_val);
        }
    }

    // Braille dot bitmask lookup [dy 0..4][dx 0..2]
    const DOT_BITS: [[u8; 2]; 4] = [
        [0x01, 0x08],
        [0x02, 0x10],
        [0x04, 0x20],
        [0x40, 0x80],
    ];

    let mut mask_grid = vec![vec![0u8; cols]; rows];
    let mut ref_grid = vec![vec![0u8; cols]; rows];

    if let Some(rv) = ref_val {
        let rnorm = ((rv - min_val) / span).clamp(0.0, 1.0);
        let ry = ((1.0 - rnorm) * (px_h - 1) as f32).round() as usize;
        let row = (ry / 4).min(rows - 1);
        let dy = ry % 4;
        for c in 0..cols {
            ref_grid[row][c] |= DOT_BITS[dy][0];
        }
    }

    let mut prev_py: Option<usize> = None;
    for (x, &v) in pts.iter().enumerate() {
        let norm = ((v - min_val) / span).clamp(0.0, 1.0);
        let py = ((1.0 - norm) * (px_h - 1) as f32).round() as usize;
        let col = x / 2;
        let dx = x % 2;

        if filled {
            for y in py..px_h {
                mask_grid[y / 4][col] |= DOT_BITS[y % 4][dx];
            }
        } else {
            let y_start = prev_py.map(|p| p.min(py)).unwrap_or(py);
            let y_end = prev_py.map(|p| p.max(py)).unwrap_or(py);
            for y in y_start..=y_end {
                mask_grid[y / 4][col] |= DOT_BITS[y % 4][dx];
            }
        }
        prev_py = Some(py);
    }

    let mut lines = Vec::with_capacity(rows);
    let mid_row = rows / 2;
    for row in 0..rows {
        let lbl = if row == 0 {
            y_labels[0]
        } else if row == rows - 1 {
            y_labels[2]
        } else if rows >= 3 && row == mid_row {
            y_labels[1]
        } else {
            "     "
        };
        let axis_glyph = if row == rows - 1 { "└" } else { "┤" };
        let mut spans: Vec<Span<'static>> = vec![Span::styled(
            format!(" {:>5} {}", lbl, axis_glyph),
            Style::default().fg(dim_color),
        )];

        for col in 0..cols {
            let m = mask_grid[row][col];
            let r = ref_grid[row][col];
            if m != 0 {
                let ch = char::from_u32(0x2800 + (m | r) as u32).unwrap_or('⣿');
                let color = if row == 0 { peak_color } else { line_color };
                spans.push(Span::styled(ch.to_string(), Style::default().fg(color)));
            } else if r != 0 {
                let ch = char::from_u32(0x2800 + r as u32).unwrap_or('⠄');
                spans.push(Span::styled(ch.to_string(), Style::default().fg(dim_color)));
            } else if row == rows - 1 {
                spans.push(Span::styled("─", Style::default().fg(dim_color)));
            } else {
                spans.push(Span::raw(" "));
            }
        }
        lines.push(Line::from(spans));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_master_factory_reset() {
        let mut app = App::new_test();
        // Mutate various parameters
        app.band_gains[0] = 5.0;
        app.band_gains[5] = -3.5;
        if let Ok(mut pipe) = app.streamer.pipeline.lock() {
            pipe.preamp_db = -6.0;
            pipe.volume_boost_db = 3.0;
            pipe.enhancer.tube_warmth = 0.5;
            pipe.enhancer.spatial_width = 1.8;
        }

        // Perform master reset
        app.reset_all_settings();

        // Verify clean baseline defaults
        assert_eq!(app.band_gains, [0.0; 10]);
        if let Ok(pipe) = app.streamer.pipeline.lock() {
            assert_eq!(pipe.preamp_db, 0.0);
            assert_eq!(pipe.volume_boost_db, 0.0);
            assert_eq!(pipe.balance, 0.0);
            assert_eq!(pipe.enhancer.tube_warmth, 0.0);
            assert_eq!(pipe.enhancer.spatial_width, 1.0);
        }
        assert!(app.status_message.contains("MASTER FACTORY RESET"));
        assert!(!app.streamer.is_paused());
        assert_eq!(app.selected_profile_idx, 0);
    }

    #[test]
    fn test_save_and_import_preset() {
        let mut app = App::new_test();
        let initial_count = app.profiles.len();
        let initial_mastering_count = app.mastering_presets.len();

        // 1. Save active custom settings as preset
        app.band_gains[0] = 4.0;
        app.band_gains[5] = -2.0;
        app.save_active_settings_as_preset("Test Studio Custom");

        // Verify AutoEQ profiles
        assert_eq!(app.profiles.len(), initial_count + 1);
        assert_eq!(app.selected_profile_idx, app.profiles.len() - 1);
        let saved_prof = &app.profiles[app.selected_profile_idx];
        assert_eq!(saved_prof.name, "Test Studio Custom");
        assert_eq!(saved_prof.filters.len(), 10);
        assert_eq!(saved_prof.filters[0].gain_db, 4.0);

        // Verify PRESET LIBRARY (mastering presets)
        assert_eq!(app.mastering_presets.len(), initial_mastering_count + 1);
        assert_eq!(app.selected_mastering_preset_idx, app.mastering_presets.len() - 1);
        assert_eq!(app.active_mastering_preset_idx, app.mastering_presets.len() - 1);
        let saved_mastering = &app.mastering_presets[app.selected_mastering_preset_idx];
        assert_eq!(saved_mastering.name, "Test Studio Custom");
        assert_eq!(saved_mastering.eq_10_band[0], 4.0);
        assert_eq!(saved_mastering.eq_10_band[5], -2.0);

        // 2. Import raw Squiglink text
        let squig_text = "Preamp: -5.0 dB\nFilter 1: ON PK Fc 64 Hz Gain 3.5 dB Q 1.41\nFilter 2: ON HSC Fc 8000 Hz Gain -2.0 dB Q 0.71";
        app.import_squiglink_preset("Test Squiglink IEM", squig_text);

        assert_eq!(app.profiles.len(), initial_count + 2);
        assert_eq!(app.selected_profile_idx, app.profiles.len() - 1);
        let squig_prof = &app.profiles[app.selected_profile_idx];
        assert_eq!(squig_prof.name, "Test Squiglink IEM");
        assert_eq!(squig_prof.preamp_db, -5.0);
        assert_eq!(squig_prof.filters.len(), 2);

        // Verify that load_all_user_mastering_presets loads the saved preset from disk
        let reloaded = crate::autoeq::storage::load_all_user_mastering_presets();
        assert!(reloaded.iter().any(|p| p.name == "Test Studio Custom"));

        // Clean up disk files created during test
        let _ = std::fs::remove_file(crate::autoeq::storage::get_mastering_presets_dir().join("Test_Studio_Custom.json"));
        let _ = std::fs::remove_file(crate::autoeq::storage::get_presets_dir().join("Test_Studio_Custom.json"));
        let _ = std::fs::remove_file(crate::autoeq::storage::get_mastering_presets_dir().join("Test_Squiglink_IEM.json"));
        let _ = std::fs::remove_file(crate::autoeq::storage::get_presets_dir().join("Test_Squiglink_IEM.json"));
    }

    #[test]
    fn test_paste_in_downloader_does_not_open_mode_modal() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::Downloader;
        app.mode_modal.is_open = false;

        // Paste a YouTube link containing 'm' — opens unified Search & Download modal
        app.downloader.paste("https://music.youtube.com/watch?v=dQw4w9WgXcQ");
        assert!(app.downloader.show_advanced_search_modal);
        assert!(app.downloader.is_capturing_input());
        assert!(!app.mode_modal.is_open);

        // Typing 'm' while modal is open should type into link field, NOT open mode modal
        if app.downloader.is_capturing_input() {
            app.downloader.handle_key(KeyCode::Char('m'));
        }
        assert!(!app.mode_modal.is_open);
        assert!(app.downloader.input_text.ends_with('m'));
    }

    #[test]
    fn test_lossless_selector_modal_does_not_open_mode_modal_on_m() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::Downloader;
        app.mode_modal.is_open = false;
        app.downloader.show_lossless_selector = true;
        app.downloader.lossless_filter_text.clear();
        app.downloader.is_filtering_lossless = true;

        // When in filter mode inside lossless selector, typing 'm' must append 'm' to filter, NOT open mode modal
        let key_m = crossterm::event::KeyEvent::new(KeyCode::Char('m'), crossterm::event::KeyModifiers::NONE);
        // Dispatch key following app's event loop precedence
        if app.active_mode == WorkstationMode::Downloader
            && app.downloader.is_capturing_input()
        {
            app.downloader.handle_key(key_m.code);
        } else if key_m.code == KeyCode::Char('m') || key_m.code == KeyCode::Char('M') {
            app.mode_modal.toggle();
        }

        assert!(!app.mode_modal.is_open);
        assert_eq!(app.downloader.lossless_filter_text, "m");
    }

    #[test]
    fn test_advanced_search_modal_isolates_keys_and_prevents_popups() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::Downloader;
        app.downloader.show_advanced_search_modal = true;
        app.downloader.adv_search_focused_field = 1; // Artist field
        app.downloader.adv_search_artist.clear();
        app.nicotine_modal.is_open = false;
        app.mode_modal.is_open = false;
        app.preset_modal = PresetModalState::Hidden;

        assert!(app.downloader.is_capturing_input());

        // Helper closure simulating app event loop key routing
        let dispatch_key = |key: crossterm::event::KeyEvent, app: &mut App| {
            if app.active_mode == WorkstationMode::Downloader
                && app.downloader.is_capturing_input()
            {
                app.downloader.handle_key(key.code);
                return;
            }

            // Global handlers that must NEVER be reached while in modal
            if key.code == KeyCode::Char('a') || key.code == KeyCode::Char('A') {
                app.nicotine_modal.open_accounts();
            } else if key.code == KeyCode::Char('m') || key.code == KeyCode::Char('M') {
                app.mode_modal.toggle();
            } else if key.code == KeyCode::Char('S') {
                app.preset_modal = PresetModalState::new_save_current();
            }
        };

        // 1. Typing 'a' must append 'a' to artist and NOT open account discovery
        let key_a = crossterm::event::KeyEvent::new(KeyCode::Char('a'), crossterm::event::KeyModifiers::NONE);
        dispatch_key(key_a, &mut app);
        assert_eq!(app.downloader.adv_search_artist, "a");
        assert!(!app.nicotine_modal.is_open, "Account discovery must NOT open on 'a'");

        // 2. Typing 'm' must append 'm' to artist and NOT open mode modal
        let key_m = crossterm::event::KeyEvent::new(KeyCode::Char('m'), crossterm::event::KeyModifiers::NONE);
        dispatch_key(key_m, &mut app);
        assert_eq!(app.downloader.adv_search_artist, "am");
        assert!(!app.mode_modal.is_open, "Mode modal must NOT open on 'm'");

        // 3. Typing Shift+S must append 'S' to artist and NOT open preset modal
        let key_s = crossterm::event::KeyEvent::new(KeyCode::Char('S'), crossterm::event::KeyModifiers::SHIFT);
        dispatch_key(key_s, &mut app);
        assert_eq!(app.downloader.adv_search_artist, "amS");
        assert!(!app.preset_modal.is_active(), "Preset modal must NOT open on Shift+S");

        // 4. Typing 'q' must append 'q' to artist
        let key_q = crossterm::event::KeyEvent::new(KeyCode::Char('q'), crossterm::event::KeyModifiers::NONE);
        dispatch_key(key_q, &mut app);
        assert_eq!(app.downloader.adv_search_artist, "amSq");

        // 5. Esc closes the modal and restores navigation mode
        let key_esc = crossterm::event::KeyEvent::new(KeyCode::Esc, crossterm::event::KeyModifiers::NONE);
        dispatch_key(key_esc, &mut app);
        assert!(!app.downloader.show_advanced_search_modal);
        assert!(!app.downloader.is_capturing_input());

        // Now outside modal in navigation mode, typing 'a' opens accounts
        dispatch_key(key_a, &mut app);
        assert!(app.nicotine_modal.is_open);
    }

    #[test]
    fn test_mastering_suite_presets_and_module_controls() {
        let mut app = App::new_test();
        assert_eq!(app.mastering_presets.len(), 35);
        assert_eq!(app.active_mastering_preset_idx, 0);

        // Advance to Preset 2: HD600/650
        app.cycle_mastering_preset(true);
        assert_eq!(app.active_mastering_preset_idx, 1);
        assert!(app.status_message.contains("HD600/650"));

        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert_eq!(pipe.enhancer.spatial_width, 1.25);
            assert_eq!(pipe.enhancer.tube_warmth, 0.15);
            assert!(pipe.enhancer.mono_bass);
        }

        // Apply Genre Preset 22: Hip-Hop & Trap (Sub-Bass Precision)
        app.apply_mastering_preset_index(21);
        assert_eq!(app.active_mastering_preset_idx, 21);
        assert!(app.status_message.contains("Hip-Hop"));
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert_eq!(pipe.enhancer.spatial_width, 1.05);
            assert_eq!(pipe.enhancer.bass_punch_db, 2.5);
            assert!(pipe.enhancer.mono_bass);
        }

        // Apply Genre Preset 25: Electronic & Club (Subterranean & 3D M/S)
        app.apply_mastering_preset_index(24);
        assert_eq!(app.active_mastering_preset_idx, 24);
        assert!(app.status_message.contains("Electronic"));
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert_eq!(pipe.enhancer.spatial_width, 1.25);
            assert_eq!(pipe.enhancer.bass_punch_db, 2.8);
            assert!(pipe.enhancer.ms_matrix_enabled);
        }

        // Cycle backward to Preset 1: Reference Direct
        app.apply_mastering_preset_index(0);
        assert_eq!(app.active_mastering_preset_idx, 0);

        // Adjust module 0 (Soundstage Width)
        app.selected_mastering_idx = 0;
        app.cycle_mastering_control(true);
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert_eq!(pipe.enhancer.spatial_width, 1.1);
        }

        // Adjust module 1 (Class-A Tube Warmth)
        app.selected_mastering_idx = 1;
        app.cycle_mastering_control(true);
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert_eq!(pipe.enhancer.tube_warmth, 0.05);
        }

        // Adjust module 6 (1/2-Inch Master Tape)
        app.selected_mastering_idx = 6;
        app.cycle_mastering_control(true);
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            assert!(pipe.enhancer.tape_emulation);
            assert_eq!(pipe.enhancer.tape_drive, 1.0);
        }
    }

    #[test]
    fn test_autoeq_tab_preset_navigation_and_eq_sync() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 3; // Tab 4: AutoEQ
        assert_eq!(app.autoeq_view_mode, 1);
        assert_eq!(app.selected_mastering_preset_idx, 0);

        // 1. Toggle view mode to Database with Tab and back to Presets
        // 1. Navigate down to preset 3 (idx 2: planar magnetic master)
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_preset_idx, 1);
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_preset_idx, 2);

        // 2. Press Enter to apply preset 3
        app.handle_tab_key(KeyCode::Enter);
        assert_eq!(app.active_mastering_preset_idx, 2);
        let expected_eq = app.mastering_presets[2].eq_10_band;
        assert_eq!(app.band_gains, expected_eq);

        // 3. Switch to Tab 1 (10-Band EQ) and adjust band 0 (+0.5 dB)
        app.active_tab = 0;
        app.selected_band = 0;
        let original_gain = app.band_gains[0];
        app.handle_tab_key(KeyCode::Up);
        assert!((app.band_gains[0] - (original_gain + 0.5)).abs() < 1e-4);

        // 4. In Tab 2 (Mastering Suite), pressing 'p' does NOT cycle presets anymore
        app.active_tab = 1;
        let current_active_idx = app.active_mastering_preset_idx;
        app.handle_tab_key(KeyCode::Char('p'));
        assert_eq!(app.active_mastering_preset_idx, current_active_idx);
    }

    #[test]
    fn test_gear_wizard_modal_workflow_and_dsp_retuning() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 3; // Tab 4 AutoEQ

        // 1. Press 'g' to open Gear Wizard modal
        app.handle_tab_key(KeyCode::Char('g'));
        assert!(app.gear_modal.is_open);

        // Step 0: Form factor -> Select InEar (idx 2)
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 1);

        // Step 1: Enclosure -> Select Closed (idx 2)
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 2);

        // Step 2: Driver topology -> Multi-select BA + DD
        // idx 0 (Dynamic) is already true by default. Move to idx 2 (Balanced Armature) -> press Space
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Down);
        app.gear_modal.handle_key(KeyCode::Char(' '));
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 3);

        // Step 3: Coupling -> Silicone Eartips (idx 0)
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 4);

        // Step 4: Tonal balance -> AnalyticalBright (idx 0)
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 5);

        // Step 5: Source amp -> Portable Dongle DAC (idx 0)
        app.gear_modal.handle_key(KeyCode::Enter);
        assert_eq!(app.gear_modal.current_step, 6);

        // Step 6: Custom name -> Rename to "My Custom IEMs" and commit
        app.gear_modal.custom_name = "My Custom IEMs".to_string();
        let res = app.gear_modal.handle_key(KeyCode::Enter);
        assert!(res.is_some());
        let profile = res.unwrap();
        assert_eq!(profile.name, "My Custom IEMs");
        assert_eq!(profile.form_factor, crate::dsp::enhancer::GearFormFactor::InEar);
        assert_eq!(profile.enclosure, crate::dsp::enhancer::GearEnclosure::ClosedBack);
        assert!(profile.drivers[0]); // Dynamic
        assert!(profile.drivers[2]); // Balanced Armature
        assert_eq!(profile.tonal_balance, crate::dsp::enhancer::GearTonalBalance::AnalyticalBright);

        // Apply profile to app
        app.gear_profile = profile;
        app.apply_mastering_preset_index(1); // apply HD600/650 preset on IEM with bright signature
        {
            let pipe = app.streamer.pipeline.lock().unwrap();
            // Air clarity should be reduced to tame bright signature on InEar
            assert!(pipe.enhancer.air_clarity_db < app.mastering_presets[1].air_clarity_db);
            // Deharsh should be active to protect against fatigue
            assert!(pipe.enhancer.deharsh_enabled);
        }
    }

    #[test]
    fn test_workstation4_streaming_hub_mode_and_actions() {
        let mut app = App::new_test();
        assert_eq!(app.active_mode, WorkstationMode::Downloader);

        // Open mode modal and select Workstation 4 (index 3)
        app.mode_modal.is_open = true;
        app.mode_modal.selected_index = 3;
        assert_eq!(app.mode_modal.current_mode(), WorkstationMode::StreamingHub);
        app.active_mode = app.mode_modal.current_mode();
        app.mode_modal.toggle();
        assert!(!app.mode_modal.is_open);
        assert_eq!(app.active_mode, WorkstationMode::StreamingHub);

        // Add item to queue
        app.streaming_hub.queue.push(crate::ui::streaming_hub::StreamQueueItem {
            title: "Test Track 1".to_string(),
            artist: "Test Artist".to_string(),
            album: "Test Album".to_string(),
            duration_secs: Some(180),
            quality_tier: crate::harvest::stream_resolver::AudioQualityTier::CloudOpus160,
            service: crate::harvest::StreamingService::YouTubeMusic,
            source_query: "Test Track 1".to_string(),
            status: crate::ui::streaming_hub::StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Test Library".to_string(),
            added_order: 1,
        });
        assert_eq!(app.streaming_hub.queue.len(), 1);

        // Search edit toggle
        app.streaming_hub.handle_key(KeyCode::Char('/'));
        assert!(app.streaming_hub.is_editing_search);
        app.streaming_hub.handle_key(KeyCode::Esc);
        assert!(!app.streaming_hub.is_editing_search);

        // Paste support
        app.streaming_hub.paste("https://open.spotify.com/track/12345");
        assert!(app.streaming_hub.is_editing_search);
        assert_eq!(app.streaming_hub.search_input, "https://open.spotify.com/track/12345");
    }

    #[test]
    fn test_volume_persistence_roundtrip() {
        use crate::dsp::volume_storage::VolumeConfig;

        let mut cfg = VolumeConfig::default();
        assert_eq!(cfg.player_volume_pct, 50);
        assert!((cfg.system_volume_scalar - 0.50).abs() < 1e-4);

        // Modify values
        cfg.player_volume_pct = 72;
        cfg.system_volume_scalar = 0.72;

        let json = serde_json::to_string_pretty(&cfg).unwrap();
        let loaded: VolumeConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded.player_volume_pct, 72);
        assert!((loaded.system_volume_scalar - 0.72).abs() < 1e-4);
    }

    #[test]
    fn test_instant_dsp_telemetry_sync_on_preset_selection() {
        let mut app = App::new_test();
        assert_eq!(app.streaming_hub.dsp_telemetry.active_preset_name, "Audiophile Reference (Pure Direct)");

        // 1. Select Preset 2: HD600/650 Soundstage & Veil Lifter
        app.apply_mastering_preset_index(1);
        assert_eq!(app.active_mastering_preset_idx, 1);
        assert_eq!(app.streaming_hub.dsp_telemetry.active_preset_name, "HD600/650 Soundstage & Veil Lifter");
        assert_eq!(app.streaming_hub.dsp_telemetry.target_curve, "Sennheiser HD 600 / HD 650 / HD 660S");
        assert!((app.streaming_hub.dsp_telemetry.spatial_width - 1.25).abs() < 1e-3);

        // 2. Select Preset 3: DT 770/990 Mount Beyer Treble Tamer
        app.apply_mastering_preset_index(2);
        assert_eq!(app.active_mastering_preset_idx, 2);
        assert_eq!(app.streaming_hub.dsp_telemetry.active_preset_name, "DT 770/990 Mount Beyer Treble Tamer");
        assert_eq!(app.streaming_hub.dsp_telemetry.target_curve, "Beyerdynamic DT 770 / DT 880 / DT 990 / DT 1990 Pro");

        // 3. Cycle preset forward with cycle_mastering_preset
        app.cycle_mastering_preset(true);
        assert_eq!(app.active_mastering_preset_idx, 3);
        assert_eq!(app.streaming_hub.dsp_telemetry.active_preset_name, "Planar Magnetic Fast Slam & Tactile Impact");
    }

    #[test]
    fn test_command_bar_execution_and_mic_commands() {
        let mut app = App::new_test();
        app.streamer.set_input_capture(false);
        assert!(!app.streamer.is_input_capture_enabled());

        // Test :mic on command
        app.execute_command(":mic on");
        assert!(app.streamer.is_input_capture_enabled());
        assert!(app.status_message.contains("[ON]"));

        // Test :mic off command
        app.execute_command(":mic off");
        assert!(!app.streamer.is_input_capture_enabled());
        assert!(app.status_message.contains("[OFF]"));

        // Test :mic toggle command
        app.execute_command(":mic toggle");
        assert!(app.streamer.is_input_capture_enabled());
        app.execute_command(":mic");
        assert!(!app.streamer.is_input_capture_enabled());

        // Test CommandBarState typing and handling
        let mut bar = CommandBarState::new();
        bar.open();
        assert!(bar.is_open);
        bar.handle_key(KeyCode::Char('m'));
        bar.handle_key(KeyCode::Char('i'));
        bar.handle_key(KeyCode::Char('c'));
        bar.handle_key(KeyCode::Char(' '));
        bar.handle_key(KeyCode::Char('o'));
        bar.handle_key(KeyCode::Char('n'));
        assert_eq!(bar.input, "mic on");

        let res = bar.handle_key(KeyCode::Enter);
        assert_eq!(res, Some("mic on".to_string()));
        assert!(!bar.is_open);
    }

    #[test]
    fn test_unassigned_key_x_and_mastering_rack_item17_mic_toggle() {
        let mut app = App::new_test();
        app.streamer.set_input_capture(false);
        assert!(!app.streamer.is_input_capture_enabled());

        // 1. Direct toggle to ON
        let (enabled1, msg1) = app.streamer.toggle_input_capture();
        assert!(enabled1);
        assert!(app.streamer.is_input_capture_enabled());
        assert!(msg1.contains("[ON]"));

        let (enabled2, msg2) = app.streamer.toggle_input_capture();
        assert!(!enabled2);
        assert!(!app.streamer.is_input_capture_enabled());
        assert!(msg2.contains("[OFF]"));

        // 2. Workstation 2 (EQ & Sound), Tab 1 (Sound Enhancer) Category 3 (Gaming & Focus)
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 1;
        app.mastering_category = 3;
        app.selected_mastering_idx = 16;

        // Enter key on System-Wide Sound (idx 16) toggles system-wide capture on
        app.handle_tab_key(KeyCode::Enter);
        assert!(app.streamer.is_input_capture_enabled());
        assert!(app.status_message.contains("[ON]"));

        // Enter key on System-Wide Sound toggles back off
        app.handle_tab_key(KeyCode::Enter);
        assert!(!app.streamer.is_input_capture_enabled());
        assert!(app.status_message.contains("[OFF]"));

        // Down cycles cleanly through Gaming & Focus items (16 -> 17 -> 18 -> 19 -> wraps to 16)
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_idx, 17); // Low-Delay Game Mode
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_idx, 18); // Footstep Clarity
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_idx, 19); // Loud-Sound Shield
        app.handle_tab_key(KeyCode::Down);
        assert_eq!(app.selected_mastering_idx, 16);

        // Tab switches categories (3 -> 0 -> 1)
        app.handle_tab_key(KeyCode::Tab);
        assert_eq!(app.mastering_category, 0);
        assert_eq!(app.selected_mastering_idx, 0);
        app.handle_tab_key(KeyCode::Tab);
        assert_eq!(app.mastering_category, 1);
        assert_eq!(app.selected_mastering_idx, 9);
    }

    #[test]
    fn test_game_mode_command_and_dsp_toggle() {
        let mut app = App::new_test();
        assert!(!app.streamer.is_game_mode_enabled());

        // Test :game on command
        app.execute_command(":game on");
        assert!(app.streamer.is_game_mode_enabled());
        assert!(app.status_message.contains("[ON]"));

        // Test :game off command
        app.execute_command(":game off");
        assert!(!app.streamer.is_game_mode_enabled());
        assert!(app.status_message.contains("[OFF]"));

        // Test :game toggle command
        app.execute_command(":game");
        assert!(app.streamer.is_game_mode_enabled());

        // Test Workstation 2 mastering rack item 18 (Game mode, idx 17)
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 1;
        app.selected_mastering_idx = 17;
        app.handle_tab_key(KeyCode::Enter);
        assert!(!app.streamer.is_game_mode_enabled());

        // Test item 19 (Radar EQ, idx 18)
        app.selected_mastering_idx = 18;
        app.handle_tab_key(KeyCode::Enter);
        let is_radar = app.streamer.pipeline.lock().unwrap().enhancer.radar_eq;
        assert!(is_radar);

        // Test item 20 (Spike Shield, idx 19)
        app.selected_mastering_idx = 19;
        app.handle_tab_key(KeyCode::Enter);
        let is_spike = app.streamer.pipeline.lock().unwrap().enhancer.spike_shield;
        assert!(is_spike);
    }

    #[test]
    fn test_dac_mimicker_commands_and_shortcuts() {
        let mut app = App::new_test();
        app.streamer.set_dac_flavor(crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus);
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus);

        // Test :dac ifi command
        app.execute_command(":dac ifi");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac);
        assert!(app.status_message.contains("iFi Zen DAC V2"));

        // Test :dac ibasso command
        app.execute_command(":dac ibasso");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro);

        // Test :dac chord command
        app.execute_command(":dac chord");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2);

        // Test :dac schiit command
        app.execute_command(":dac schiit");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::SchiitMultibit);

        // Test :dac oem command
        app.execute_command(":dac oem");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus);

        // Test :dac cycle command
        app.execute_command(":dac cycle");
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac);

        // Test :dac status command
        app.execute_command(":dac status");
        assert!(app.status_message.contains("Active DAC Mimicker"));

        // Test :dac list command
        app.execute_command(":dac list");
        assert!(app.status_message.contains("Flavors:"));

        // Test global shortcut simulation: Ctrl+D cycles forward
        let key_ctrl_d = crossterm::event::KeyEvent::new(KeyCode::Char('d'), crossterm::event::KeyModifiers::CONTROL);
        if key_ctrl_d.modifiers.contains(crossterm::event::KeyModifiers::CONTROL)
            && (key_ctrl_d.code == KeyCode::Char('d') || key_ctrl_d.code == KeyCode::Char('D'))
        {
            let new_flavor = if key_ctrl_d.modifiers.contains(crossterm::event::KeyModifiers::SHIFT) {
                app.streamer.cycle_dac_flavor_reverse()
            } else {
                app.streamer.cycle_dac_flavor()
            };
            app.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
        }
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro);

        // Test global shortcut simulation: Ctrl+Shift+D cycles reverse
        let key_ctrl_shift_d = crossterm::event::KeyEvent::new(
            KeyCode::Char('D'),
            crossterm::event::KeyModifiers::CONTROL | crossterm::event::KeyModifiers::SHIFT,
        );
        if key_ctrl_shift_d.modifiers.contains(crossterm::event::KeyModifiers::CONTROL)
            && (key_ctrl_shift_d.code == KeyCode::Char('d') || key_ctrl_shift_d.code == KeyCode::Char('D'))
        {
            let new_flavor = if key_ctrl_shift_d.modifiers.contains(crossterm::event::KeyModifiers::SHIFT) {
                app.streamer.cycle_dac_flavor_reverse()
            } else {
                app.streamer.cycle_dac_flavor()
            };
            app.set_status(&format!("DAC Mimicker: {}", new_flavor.label()));
        }
        assert_eq!(app.streamer.current_dac_flavor(), crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac);

        // Test F6 cycles forward
        let key_f6 = crossterm::event::KeyEvent::new(KeyCode::F(6), crossterm::event::KeyModifiers::NONE);
        let is_dac_f6 = match key_f6.code {
            KeyCode::F(6) => true,
            KeyCode::Char('d') | KeyCode::Char('D') if key_f6.modifiers.contains(crossterm::event::KeyModifiers::CONTROL) => true,
            KeyCode::Char('D') | KeyCode::Char('d') if key_f6.modifiers.contains(crossterm::event::KeyModifiers::SHIFT) => true,
            KeyCode::Char('D') => true,
            _ => false,
        };
        assert!(is_dac_f6);
        let new_flavor_f6 = app.streamer.cycle_dac_flavor();
        assert_eq!(new_flavor_f6, crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro);

        // Test Shift+D (KeyCode::Char('D')) cycles forward
        let key_shift_d = crossterm::event::KeyEvent::new(KeyCode::Char('D'), crossterm::event::KeyModifiers::NONE);
        let is_dac_shift_d = match key_shift_d.code {
            KeyCode::F(6) => true,
            KeyCode::Char('d') | KeyCode::Char('D') if key_shift_d.modifiers.contains(crossterm::event::KeyModifiers::CONTROL) => true,
            KeyCode::Char('D') | KeyCode::Char('d') if key_shift_d.modifiers.contains(crossterm::event::KeyModifiers::SHIFT) => true,
            KeyCode::Char('D') => true,
            _ => false,
        };
        assert!(is_dac_shift_d);
        let new_flavor_d = app.streamer.cycle_dac_flavor();
        assert_eq!(new_flavor_d, crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2);
    }

    #[test]
    fn test_chip_detection_command_and_profile() {
        let mut app = App::new_test();
        let prof = app.streamer.hardware_chip_profile();
        assert!(!prof.chip_name.is_empty());
        assert!(!prof.hardware_model.is_empty());

        // Test :chip status command
        app.execute_command(":chip");
        assert!(app.status_message.contains("Audio Hardware:"));
        assert!(app.status_message.contains(&prof.hardware_model));

        // Test :chip rescan command
        app.streamer.selected_output_name = Some("iBasso DC03 Pro".to_string());
        app.execute_command(":chip rescan");
        assert!(app.status_message.contains("Hardware Rescanned:"));
        assert!(app.status_message.contains("iBasso Audio"));
        assert_eq!(app.streamer.hardware_chip_profile().recommended_flavor, crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro);
    }

    #[test]
    fn test_setup_wizard_command_and_modal() {
        let mut app = App::new_test();
        assert!(!app.setup_modal.is_open);

        app.execute_command(":setup");
        assert!(app.setup_modal.is_open);
        assert!(app.status_message.contains("System Setup"));

        app.setup_modal.handle_key(KeyCode::Esc);
        assert!(!app.setup_modal.is_open);

        // Test :update command
        app.execute_command(":update");
        assert!(app.setup_modal.is_open);
        assert!(app.status_message.contains("self-update"));
    }

    #[test]
    fn test_mastering_suite_dac_card_rendering() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 1; // Mastering Suite

        // Test rendering across different terminal heights (standard, compact, tall)
        for (w, h) in [(140, 36), (100, 22), (180, 50)] {
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            for flavor in crate::dsp::enhancer::DacHardwareFlavor::all() {
                app.streamer.set_dac_flavor(*flavor);
                let draw_res = terminal.draw(|f| {
                    app.render(f);
                });
                assert!(draw_res.is_ok(), "Rendering failed for flavor {:?} at {}x{}", flavor, w, h);
            }
        }
    }

    #[test]
    fn test_transducer_aware_gear_commands_and_switching() {
        let mut app = App::new_test();

        // 1. Switch to laptop speakers via command
        app.execute_command(":gear speaker");
        assert_eq!(app.gear_profile.form_factor, crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers);
        assert!(app.status_message.contains(&app.gear_profile.name));

        // 2. Switch to desktop bookshelf monitors via command
        app.execute_command(":gear bookshelf");
        assert_eq!(app.gear_profile.form_factor, crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers);
        assert!(app.status_message.contains(&app.gear_profile.name));

        // 3. Switch back to headphones / IEMs
        app.execute_command(":gear headphone");
        assert!(app.gear_profile.form_factor != crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers);
        assert!(app.gear_profile.form_factor != crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers);

        // 4. Test :gear status command
        app.execute_command(":gear");
        assert!(app.status_message.contains("Active Gear:"));

        // 5. Test Step 0 wizard options include 7 choices
        let mut wizard = crate::ui::gear_modal::GearWizardModal::new();
        wizard.open(&app.gear_profile);
        assert_eq!(wizard.current_step, 0);

        // Select option 5 (Built-in Laptop Speakers)
        wizard.selected_option = 5;
        let _ = wizard.handle_key(ratatui::crossterm::event::KeyCode::Enter);
        assert_eq!(wizard.form_factor, crate::dsp::enhancer::GearFormFactor::BuiltinLaptopSpeakers);

        // Reset and select option 6 (Desktop Bookshelf Speakers)
        wizard.current_step = 0;
        wizard.selected_option = 6;
        let _ = wizard.handle_key(ratatui::crossterm::event::KeyCode::Enter);
        assert_eq!(wizard.form_factor, crate::dsp::enhancer::GearFormFactor::DesktopBookshelfSpeakers);
    }

    #[test]
    fn test_routing_tab_redesign_rendering_and_engine_switch() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 2; // [3] Routing tab

        for (w, h) in [(140, 36), (100, 24), (180, 50)] {
            let backend = ratatui::backend::TestBackend::new(w, h);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();

            for system_wide in [false, true] {
                let _ = app.streamer.set_input_capture(system_wide);
                let draw_res = terminal.draw(|f| {
                    app.render(f);
                });
                assert!(
                    draw_res.is_ok(),
                    "Routing tab render failed for system_wide={} at {}x{}",
                    system_wide,
                    w,
                    h
                );
            }
        }
    }

    #[test]
    fn test_ui_redesign_all_workspaces_render_with_keybinds_button_and_workspace_pills() {
        let mut app = App::new_test();
        app.mode_modal.is_open = false;

        for mode in [
            WorkstationMode::Downloader,
            WorkstationMode::SystemEq,
            WorkstationMode::StreamingHub,
        ] {
            app.active_mode = mode;
            for (w, h) in [(140u16, 40u16), (90u16, 26u16)] {
                let backend = ratatui::backend::TestBackend::new(w, h);
                let mut terminal = ratatui::Terminal::new(backend).unwrap();
                terminal.draw(|f| app.render(f)).unwrap();

                assert!(
                    app.keybinds_btn_rect.width > 0,
                    "[ Keybinds ] button hitbox missing for {:?} at {}x{}",
                    mode,
                    w,
                    h
                );
                assert!(
                    app.header_mode_hitboxes.len() == 3,
                    "Expected 3 clickable workspace pills for {:?} at {}x{}",
                    mode,
                    w,
                    h
                );
            }
        }
    }

    #[test]
    fn test_ui_redesign_mouse_click_keybinds_and_search_modal_controls() {
        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;

        let backend = ratatui::backend::TestBackend::new(140, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // 1. Left-click bottom `[ Keybinds ]` button opens Keybinds popup on Downloads tab
        let kb_rect = app.keybinds_btn_rect;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: kb_rect.x + 1,
            row: kb_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.keybinds_modal.is_open);
        assert_eq!(app.keybinds_modal.category, KeybindsCategory::Downloads);

        // Render modal to populate Close button hitbox, then click Close
        terminal.draw(|f| app.render(f)).unwrap();
        let close_rect = app
            .keybinds_modal
            .hitboxes
            .iter()
            .find(|(_, h)| *h == KeybindsHit::Close)
            .map(|(r, _)| *r)
            .expect("Close button hitbox must exist");
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: close_rect.x + 1,
            row: close_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.keybinds_modal.is_open);

        // 2. Click `[ + Search & Download (S) ]` button opens unified modal
        let search_btn = app.downloader.hitboxes.btn_search_download;
        assert!(search_btn.width > 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: search_btn.x + 1,
            row: search_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.downloader.show_advanced_search_modal);

        // Render unified modal and click Format Next, Source Mode Lossless, Lyrics Toggle
        terminal.draw(|f| app.render(f)).unwrap();
        let initial_quality = app.downloader.selected_quality;
        let initial_lyrics = app.downloader.download_lyrics;
        let fmt_next = app.downloader.hitboxes.search_format_next;
        let mode_lossless = app.downloader.hitboxes.search_mode_lossless;
        let lyr_btn = app.downloader.hitboxes.search_lyrics_toggle;

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: fmt_next.x + 1,
            row: fmt_next.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.downloader.selected_quality, initial_quality.next());

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: mode_lossless.x + 1,
            row: mode_lossless.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            app.downloader.adv_search_target_engine,
            crate::ui::AcquisitionPolicy::LosslessOnly
        );

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: lyr_btn.x + 1,
            row: lyr_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.downloader.download_lyrics, !initial_lyrics);
    }

    #[test]
    fn test_ui_redesign_right_click_context_menus_on_downloader_and_release_picker() {
        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;

        let backend = ratatui::backend::TestBackend::new(140, 40);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // 1. Right-click empty Downloader canvas -> opens DownloaderCanvas menu
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: 30,
            row: 12,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.context_menu.is_some());

        // Render context menu and left-click "New Search & Download"
        terminal.draw(|f| app.render(f)).unwrap();
        let search_item_rect = app
            .context_menu
            .as_ref()
            .unwrap()
            .hitboxes
            .iter()
            .find(|(_, _, act)| *act == ContextAction::OpenSearchModal)
            .map(|(r, _, _)| *r)
            .expect("OpenSearchModal context action must exist");
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: search_item_rect.x + 1,
            row: search_item_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.context_menu.is_none());
        assert!(app.downloader.show_advanced_search_modal);

        // 2. Open Release Picker with 2 peers, right-click row 0, click "Block This Peer"
        app.downloader.show_advanced_search_modal = false;
        app.downloader.lossless_candidates = vec![
            crate::harvest::nicotine::NicotineCandidate {
                username: "bad_fake_peer".to_string(),
                filename: "Music/Album/01 Track.flac".to_string(),
                size_bytes: 35_000_000,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: Some(2500.0),
                in_queue: 0,
                score: 95.0,
                probed_verdict: None,
            },
            crate::harvest::nicotine::NicotineCandidate {
                username: "good_peer".to_string(),
                filename: "Music/Album/01 Track.flac".to_string(),
                size_bytes: 38_000_000,
                bitrate_kbps: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                speed_kbps: Some(1500.0),
                in_queue: 0,
                score: 90.0,
                probed_verdict: None,
            },
        ];
        app.downloader.show_lossless_selector = true;
        app.downloader.selected_lossless_idx = 0;

        terminal.draw(|f| app.render(f)).unwrap();
        assert!(app.downloader.hitboxes.picker_keybinds_btn.width > 0);
        let list_area = app.downloader.hitboxes.picker_list_area;

        // Right-click first row of Release Picker
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: list_area.x + 2,
            row: list_area.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.context_menu.is_some());

        terminal.draw(|f| app.render(f)).unwrap();
        let block_rect = app
            .context_menu
            .as_ref()
            .unwrap()
            .hitboxes
            .iter()
            .find(|(_, _, act)| *act == ContextAction::ReleaseBlockPeer)
            .map(|(r, _, _)| *r)
            .expect("Block This Peer context action must exist");
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: block_rect.x + 1,
            row: block_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.context_menu.is_none());
        assert_eq!(app.downloader.lossless_candidates.len(), 1);
        assert_eq!(app.downloader.lossless_candidates[0].username, "good_peer");
    }

    fn read_buffer_rect(buf: &ratatui::buffer::Buffer, rect: Rect) -> String {
        let mut s = String::new();
        for x in rect.x..rect.x.saturating_add(rect.width) {
            if let Some(cell) = buf.cell((x, rect.y)) {
                s.push_str(cell.symbol());
            }
        }
        s
    }

    #[test]
    fn test_buffer_cell_hitbox_alignment_across_header_and_workspaces() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;

        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let buf = terminal.backend().buffer();
        let sound_txt = read_buffer_rect(buf, app.header_hitboxes.btn_sound_engine);
        let dac_txt = read_buffer_rect(buf, app.header_hitboxes.btn_dac);
        let theme_txt = read_buffer_rect(buf, app.header_hitboxes.btn_theme);
        let dsp_txt = read_buffer_rect(buf, app.header_hitboxes.btn_dsp_status);
        let kb_txt = read_buffer_rect(buf, app.keybinds_btn_rect);
        let search_txt = read_buffer_rect(buf, app.downloader.hitboxes.btn_search_download);

        assert!(sound_txt.contains("Sound:"), "Expected Sound hitbox text, got {:?}", sound_txt);
        assert!(dac_txt.contains("DAC:"), "Expected DAC hitbox text, got {:?}", dac_txt);
        assert!(theme_txt.contains("Theme:"), "Expected Theme hitbox text, got {:?}", theme_txt);
        assert!(dsp_txt.contains("Clean") || dsp_txt.contains("Bypass"), "Expected DSP hitbox text, got {:?}", dsp_txt);
        assert!(kb_txt.contains("Keybinds"), "Expected Keybinds hitbox text, got {:?}", kb_txt);
        assert!(search_txt.contains("Search & Download"), "Expected Search button text, got {:?}", search_txt);

        // Verify SystemEq sub-tab hitboxes match their exact rendered text
        app.active_mode = WorkstationMode::SystemEq;
        terminal.draw(|f| app.render(f)).unwrap();
        let buf = terminal.backend().buffer();
        assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[0]).contains("[1] 10-Band EQ"));
        assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[1]).contains("[2] Sound Enhancer"));
        assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[2]).contains("[3] Audio Output"));
        assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[3]).contains("[4] Presets & Gear"));
        assert!(read_buffer_rect(buf, app.system_eq_hitboxes.tabs[4]).contains("[5] Visuals"));
    }

    #[test]
    fn test_header_mouse_clicks_dac_theme_sound_and_dsp() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // 1. Click DAC left (forward) and right (reverse)
        let dac_before = app.streamer.current_dac_flavor();
        let dac_rect = app.header_hitboxes.btn_dac;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: dac_rect.x + 2,
            row: dac_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_ne!(app.streamer.current_dac_flavor(), dac_before);

        terminal.draw(|f| app.render(f)).unwrap();
        let dac_rect = app.header_hitboxes.btn_dac;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: dac_rect.x + 2,
            row: dac_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streamer.current_dac_flavor(), dac_before);

        // 2. Click Theme left (forward) and right (reverse)
        let theme_before = app.theme.kind;
        let theme_rect = app.header_hitboxes.btn_theme;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: theme_rect.x + 2,
            row: theme_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_ne!(app.theme.kind, theme_before);

        terminal.draw(|f| app.render(f)).unwrap();
        let theme_rect = app.header_hitboxes.btn_theme;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Right),
            column: theme_rect.x + 2,
            row: theme_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.theme.kind, theme_before);

        // 3. Click DSP Clean/Bypass
        let dsp_rect = app.header_hitboxes.btn_dsp_status;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: dsp_rect.x + 1,
            row: dsp_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streamer.pipeline.lock().unwrap().bypass);
    }

    #[test]
    fn test_mode_modal_single_click_and_nicotine_modal_mouse_support() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        assert!(app.mode_modal.is_open);

        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        // Single left-click on option #2 (EQ & Sound) launches it immediately
        let eq_opt = app.mode_modal.option_rects[1];
        assert!(eq_opt.width > 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: eq_opt.x + 3,
            row: eq_opt.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.mode_modal.is_open);
        assert_eq!(app.active_mode, WorkstationMode::SystemEq);

        // NicotineModal mouse interaction: open, click [M] Manual, click Password field, click Back
        app.nicotine_modal.open_accounts();
        terminal.draw(|f| app.render(f)).unwrap();
        let manual_btn = app.nicotine_modal.hitboxes.btn_manual;
        assert!(manual_btn.width > 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: manual_btn.x + 1,
            row: manual_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(
            app.nicotine_modal.view_mode,
            crate::ui::nicotine_modal::NicotineModalView::ManualEntry
        );

        terminal.draw(|f| app.render(f)).unwrap();
        let pass_rect = app.nicotine_modal.hitboxes.manual_pass_rect;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: pass_rect.x + 2,
            row: pass_rect.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.nicotine_modal.manual_field, 1);
    }

    #[test]
    fn test_full_mouse_support_on_all_four_workspaces_and_delete_job_cleanup() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();

        // 1. SystemEq: click sub-tabs & EQ slider
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 0;
        terminal.draw(|f| app.render(f)).unwrap();
        let band3 = app.system_eq_hitboxes.eq_band_cols[3];
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: band3.x + 2,
            row: band3.y + 2,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.selected_band, 3);
        assert!(app.band_gains[3] > 0.0);

        let tab3 = app.system_eq_hitboxes.tabs[3];
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: tab3.x + 2,
            row: tab3.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.active_tab, 3);

        // 2. Sound Enhancer & Audio Output mouse interactions
        app.active_mode = WorkstationMode::SystemEq;
        app.active_tab = 1; // [2] Sound Enhancer
        terminal.draw(|f| app.render(f)).unwrap();

        // Click category 1 (Polish & Clarity)
        let cat1 = app.system_eq_hitboxes.mastering_cat_tabs[1];
        assert!(cat1.width > 0, "Category tab 1 hitbox should be populated");
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: cat1.x + 1,
            row: cat1.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.mastering_category, 1);

        // Click back to category 0 and directly click the Room Width slider near its right end
        let cat0 = app.system_eq_hitboxes.mastering_cat_tabs[0];
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: cat0.x + 1,
            row: cat0.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.mastering_category, 0);
        terminal.draw(|f| app.render(f)).unwrap();
        let (ctrl_idx, _, slider_rect) = app.system_eq_hitboxes.mastering_rows[0];
        assert_eq!(ctrl_idx, 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: slider_rect.x + slider_rect.width.saturating_sub(1),
            row: slider_rect.y,
            modifiers: KeyModifiers::NONE,
        });
        let width_after = app.streamer.pipeline.lock().unwrap().enhancer.spatial_width;
        assert!(width_after >= 1.8, "Direct slider click should set Room Width near 200%, got {}", width_after);

        // Click [ Reset All ] button
        let reset_r = app.system_eq_hitboxes.mastering_reset_btn;
        assert!(reset_r.width > 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: reset_r.x + 2,
            row: reset_r.y,
            modifiers: KeyModifiers::NONE,
        });
        let width_reset = app.streamer.pipeline.lock().unwrap().enhancer.spatial_width;
        assert!((width_reset - 1.0).abs() < 0.05, "Reset All should restore Room Width to 100%");

        // Switch to [3] Audio Output and click Extra Smooth (index 3) delay preset & App Only pill
        app.active_tab = 2;
        terminal.draw(|f| app.render(f)).unwrap();
        let smooth_btn = app.system_eq_hitboxes.routing_sync_btns[3];
        assert!(smooth_btn.width > 0, "Extra Smooth button hitbox must exist");
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: smooth_btn.x + 2,
            row: smooth_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streamer.sync_mode, SyncMode::Stable);
        assert!(!app.system_eq_hitboxes.routing_device_rows.is_empty());

        // 3. StreamingHub: click Search bar, Shuffle & Loop
        app.active_mode = WorkstationMode::StreamingHub;
        terminal.draw(|f| app.render(f)).unwrap();
        let search_r = app.streaming_hub.hitboxes.search_bar;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: search_r.x + 4,
            row: search_r.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streaming_hub.is_editing_search);

        let shuf_r = app.streaming_hub.hitboxes.btn_shuffle;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shuf_r.x + 2,
            row: shuf_r.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streaming_hub.shuffle);

        // 4. Downloader: deleting job after closing Release Picker cleans stale candidates cleanly
        app.active_mode = WorkstationMode::Downloader;
        app.downloader.jobs.push(crate::ui::downloader::DownloadJob {
            id: 42,
            source: "soulseek://test".to_string(),
            display_name: "Test Track".to_string(),
            quality: crate::ui::Mp3Quality::FlacLossless,
            policy: crate::ui::AcquisitionPolicy::LosslessOnly,
            phase: crate::ui::downloader::JobPhase::AwaitingSelection(Vec::new(), Vec::new()),
            progress: 0.0,
            speed: "-".to_string(),
            eta: "-".to_string(),
            output_path: None,
            spectral_verdict: None,
        });
        app.downloader.selected_job_idx = 0;
        app.downloader.pending_job_id = Some(42);
        app.downloader.lossless_candidates.push(crate::harvest::nicotine::NicotineCandidate {
            username: "peer1".to_string(),
            filename: "01.flac".to_string(),
            size_bytes: 30_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(1200.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        });
        app.downloader.delete_selected_job();
        assert!(app.downloader.jobs.is_empty());
        assert!(app.downloader.pending_job_id.is_none());
        assert!(app.downloader.lossless_candidates.is_empty());
    }

    #[test]
    fn test_zero_colored_backgrounds_across_all_screens_and_popups() {
        use ratatui::backend::TestBackend;
        use ratatui::style::Color;
        use ratatui::Terminal;

        let mut app = App::new_test();
        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        let assert_transparent = |term: &Terminal<TestBackend>, label: &str| {
            let buf = term.backend().buffer();
            for y in 0..buf.area.height {
                for x in 0..buf.area.width {
                    if let Some(cell) = buf.cell((x, y)) {
                        assert_eq!(
                            cell.bg,
                            Color::Reset,
                            "Found non-transparent background {:?} at ({},{}) symbol {:?} in {}",
                            cell.bg,
                            x,
                            y,
                            cell.symbol(),
                            label
                        );
                        assert!(
                            !cell.modifier.contains(Modifier::UNDERLINED),
                            "Found forbidden UNDERLINED modifier at ({},{}) symbol {:?} in {}",
                            x,
                            y,
                            cell.symbol(),
                            label
                        );
                    }
                }
            }
        };

        // Startup ModeModal
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "ModeModal");
        app.mode_modal.is_open = false;

        // Downloader + Search & Download modal + Keybinds + Context Menu
        app.active_mode = WorkstationMode::Downloader;
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "Downloader");

        app.downloader.open_search_modal();
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "Search & Download Modal");
        app.downloader.show_advanced_search_modal = false;

        app.keybinds_modal.open(KeybindsCategory::Downloads);
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "KeybindsModal");
        app.keybinds_modal.close();

        app.context_menu = Some(ContextMenuState::open(ContextTarget::DownloaderCanvas, 10, 10));
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "ContextMenu");
        app.context_menu = None;

        // NicotineModal
        app.nicotine_modal.open_accounts();
        terminal.draw(|f| app.render(f)).unwrap();
        assert_transparent(&terminal, "NicotineModal");
        app.nicotine_modal.is_open = false;

        // SystemEq all 5 tabs
        app.active_mode = WorkstationMode::SystemEq;
        for tab in 0..5 {
            app.active_tab = tab;
            terminal.draw(|f| app.render(f)).unwrap();
            assert_transparent(&terminal, &format!("SystemEq Tab {}", tab));
        }

        // StreamingHub across all 3 visualizer styles with active spectrum data
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.live_spectrum = [-18.0; 32];
        for viz in [
            crate::ui::streaming_hub::NowPlayingVizMode::Wave,
            crate::ui::streaming_hub::NowPlayingVizMode::Bars,
            crate::ui::streaming_hub::NowPlayingVizMode::Mirror,
        ] {
            app.streaming_hub.viz_mode = viz;
            terminal.draw(|f| app.render(f)).unwrap();
            assert_transparent(&terminal, &format!("StreamingHub ({:?})", viz));
        }
    }

    #[test]
    fn test_v1_clean_header_removes_grey_telemetry_and_aligns_updates() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;

        for (w, h) in [(140u16, 36u16), (100u16, 28u16)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let buf = terminal.backend().buffer();
            let header_row: String = (0..w)
                .map(|x| buf[(x, 1)].symbol())
                .collect();
            assert!(
                !header_row.contains("Level:") && !header_row.contains("Phase") && !header_row.contains("LUFS"),
                "Header at {}x{} must not render grey telemetry text: {}",
                w,
                h,
                header_row
            );
            assert!(
                app.header_hitboxes.btn_update.width > 0,
                "Header [Updates] hitbox must be populated at {}x{}",
                w,
                h
            );
            if w >= 120 {
                assert!(
                    app.header_hitboxes.btn_update.x > w / 2,
                    "Header [Updates] pill should be right-aligned at {}x{}, got x={}",
                    w,
                    h,
                    app.header_hitboxes.btn_update.x
                );
            }
        }
    }

    #[test]
    fn test_v1_stream_now_playing_redesign_visualizers_and_mouse() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.live_spectrum = [-20.0; 32];

        for (w, h) in [(140u16, 36u16), (100u16, 28u16)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let buf = terminal.backend().buffer();
            let mut screen = String::new();
            for y in 0..h {
                for x in 0..w {
                    screen.push_str(buf[(x, y)].symbol());
                }
                screen.push('\n');
            }
            assert!(screen.contains("♫ Now Playing"), "Missing Now Playing header at {}x{}", w, h);
            assert!(screen.contains("Sound Profile"), "Missing Sound Profile card at {}x{}", w, h);
            assert!(!screen.contains("UNIVERSAL PLAYBACK"), "Legacy jargon leaked at {}x{}", w, h);
            assert!(!screen.contains("DSP Nodes"), "Legacy jargon leaked at {}x{}", w, h);
            assert!(!screen.contains("Bit-Perfect"), "Legacy jargon leaked at {}x{}", w, h);
            assert!(!screen.contains("Format 251"), "Legacy jargon leaked at {}x{}", w, h);
        }

        // Interactive mouse click checks at standard 140x36 size
        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let click = |app: &mut App, r: Rect| {
            assert!(r.width > 0 && r.height > 0, "Expected non-empty hitbox, got {:?}", r);
            app.handle_mouse_event(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: r.x + r.width / 2,
                row: r.y + r.height / 2,
                modifiers: KeyModifiers::NONE,
            });
        };

        let hb = app.streaming_hub.hitboxes.clone();

        // 1. Clicking Live Visualizer cycles Wave -> Bars -> Mirror -> Wave
        assert_eq!(app.streaming_hub.viz_mode, crate::ui::streaming_hub::NowPlayingVizMode::Wave);
        click(&mut app, hb.viz_area);
        assert_eq!(app.streaming_hub.viz_mode, crate::ui::streaming_hub::NowPlayingVizMode::Bars);
        click(&mut app, hb.viz_area);
        assert_eq!(app.streaming_hub.viz_mode, crate::ui::streaming_hub::NowPlayingVizMode::Mirror);
        click(&mut app, hb.viz_area);
        assert_eq!(app.streaming_hub.viz_mode, crate::ui::streaming_hub::NowPlayingVizMode::Wave);

        // 2. Clicking Shuffle & Repeat pills updates playback state
        let shuf_before = app.streaming_hub.shuffle;
        click(&mut app, hb.btn_shuffle);
        assert_ne!(app.streaming_hub.shuffle, shuf_before);
        let loop_before = app.streaming_hub.loop_mode;
        click(&mut app, hb.btn_loop);
        assert_ne!(app.streaming_hub.loop_mode, loop_before);

        // 3. Clicking Style ▶ / ◀ cycles live mastering presets
        let preset_before = app.active_mastering_preset_idx;
        click(&mut app, hb.btn_preset_next);
        assert_ne!(app.active_mastering_preset_idx, preset_before);
        click(&mut app, hb.btn_preset_prev);
        assert_eq!(app.active_mastering_preset_idx, preset_before);

        // 4. Clicking Engine toggle flips pipeline bypass
        let bypass_before = app.streamer.pipeline.lock().unwrap().bypass;
        click(&mut app, hb.btn_toggle_bypass);
        assert_ne!(app.streamer.pipeline.lock().unwrap().bypass, bypass_before);

        // 5. Clicking [ Tune EQ ▸ ] jumps to EQ & Sound -> Sound Enhancer (Tab 1)
        click(&mut app, hb.btn_tune_eq);
        assert_eq!(app.active_mode, WorkstationMode::SystemEq);
        assert_eq!(app.active_tab, 1);
    }

    #[test]
    fn test_audit_regressions_utf8_command_bar_clean_quit_and_modal_isolation() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        // 1. UTF-8 multi-byte editing in CommandBar must never panic
        let mut bar = CommandBarState::new();
        bar.open();
        bar.handle_key(KeyCode::Char('é'));
        bar.handle_key(KeyCode::Char('🎵'));
        bar.handle_key(KeyCode::Left);
        bar.handle_key(KeyCode::Char('a'));
        bar.handle_key(KeyCode::Backspace);
        assert_eq!(bar.input, "é🎵");
        let submitted = bar.handle_key(KeyCode::Enter);
        assert_eq!(submitted.as_deref(), Some("é🎵"));

        // 2. `:q` must request clean exit instead of calling process::exit(0)
        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        assert!(!app.quit_requested);
        app.execute_command("q");
        assert!(app.quit_requested);

        // 3. UTF-8 wrap_text_to_chunks must never panic on long non-ASCII words
        let wrapped = crate::ui::downloader::wrap_text_to_chunks("あいうえおかきくけこさしすせそ", 10);
        assert_eq!(wrapped.len(), 2);

        // 4. Open StreamingHub account_modal must block clicks to Top Header pills
        app.quit_requested = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.account_modal.is_open = true;
        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let dl_pill = app.header_mode_hitboxes[0].0;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: dl_pill.x + 1,
            row: dl_pill.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.active_mode, WorkstationMode::StreamingHub);
    }

    #[test]
    fn test_v1_1_release_pickers_song_first_instant_queue_donor_and_zero_jargon() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        use crate::harvest::nicotine::NicotineCandidate;
        use crate::harvest::slskd::SlskdFileResult;
        use crate::ui::downloader::clean_album_track_title;

        // 1. Smart album track title cleaning strips prefixes, extensions, and redundant album prefixes
        assert_eq!(
            clean_album_track_title(
                r"music\Jane Remover\(2023) Census Designated [FLAC]\0105. Jane Remover - Backseat Girl.flac",
                "(2023) Census Designated [FLAC]"
            ),
            "Backseat Girl"
        );
        assert_eq!(
            clean_album_track_title(
                "01. Jane Remover - Census Designated - Cage Girl.flac",
                "Jane Remover - Census Designated"
            ),
            "Cage Girl"
        );

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;
        app.downloader.show_lossless_selector = true;
        app.downloader.download_entire_album = false;

        app.downloader.lossless_candidates = vec![
            NicotineCandidate {
                username: "ccrackkk".to_string(),
                filename: r"music\Jane Remover\(2023) Census Designated\01. Jane Remover - Backseat Girl.flac".to_string(),
                size_bytes: 41_400_000,
                bitrate_kbps: Some(1411),
                bit_depth: Some(16),
                sample_rate: Some(44100),
                speed_kbps: Some(22_600.0),
                in_queue: 0,
                score: 100.0,
                probed_verdict: None,
            },
            NicotineCandidate {
                username: "larue".to_string(),
                filename: r"music\Jane Remover\(2023) Census Designated\02. Jane Remover - Lips.flac".to_string(),
                size_bytes: 34_000_000,
                bitrate_kbps: Some(1411),
                bit_depth: Some(16),
                sample_rate: Some(44100),
                speed_kbps: Some(15_300.0),
                in_queue: 2,
                score: 90.0,
                probed_verdict: None,
            },
            NicotineCandidate {
                username: "hayleox".to_string(),
                filename: r"music\Jane Remover\(2023) Census Designated\03. Jane Remover - Fling.flac".to_string(),
                size_bytes: 70_200_000,
                bitrate_kbps: Some(2400),
                bit_depth: Some(24),
                sample_rate: Some(44100),
                speed_kbps: Some(13_600.0),
                in_queue: 9,
                score: 85.0,
                probed_verdict: None,
            },
        ];

        app.downloader.all_peer_files = vec![
            SlskdFileResult {
                username: "ccrackkk".to_string(),
                filename: r"music\Jane Remover\(2023) Census Designated\01. Jane Remover - Backseat Girl.flac".to_string(),
                size: 41_400_000,
                bitrate: Some(1411),
                bit_depth: Some(16),
                sample_rate: Some(44100),
                upload_speed: Some(22_600_000),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "ccrackkk".to_string(),
                filename: r"music\Jane Remover\(2023) Census Designated\02. Jane Remover - Lips.flac".to_string(),
                size: 27_400_000,
                bitrate: Some(1411),
                bit_depth: Some(16),
                sample_rate: Some(44100),
                upload_speed: Some(22_600_000),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "hayleox".to_string(),
                filename: r"music\Jane Remover\Census Designated\01. Jane Remover - Backseat Girl.flac".to_string(),
                size: 70_200_000,
                bitrate: Some(2400),
                bit_depth: Some(24),
                sample_rate: Some(44100),
                upload_speed: Some(13_600_000),
                queue_length: 9,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "hayleox".to_string(),
                filename: r"music\Jane Remover\Census Designated\02. Jane Remover - Fling.flac".to_string(),
                size: 68_100_000,
                bitrate: Some(2400),
                bit_depth: Some(24),
                sample_rate: Some(44100),
                upload_speed: Some(13_600_000),
                queue_length: 9,
                probed_verdict: None,
            },
        ];

        let read_full = |buf: &ratatui::buffer::Buffer, w: u16, h: u16| -> String {
            let mut out = String::new();
            for y in 0..h {
                for x in 0..w {
                    out.push_str(buf[(x, y)].symbol());
                }
                out.push('\n');
            }
            out
        };

        // Render Single Track picker at 140x36 and 100x28
        for (w, h) in [(140, 36), (100, 28)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let full = read_full(terminal.backend().buffer(), w, h);

            assert!(full.contains("Backseat Girl"), "Single Track must show song title prominently at {}x{}", w, h);
            assert!(full.contains("Instant"), "Single Track must show Instant status at {}x{}", w, h);
            assert!(full.contains("Queue: 2"), "Single Track must show Queue status at {}x{}", w, h);
            assert!(full.contains("Donor (9)"), "Single Track must show Donor status at {}x{}", w, h);
            assert!(full.contains("Track Details"), "Single Track must show Track Details pane");
            assert!(!full.contains("Red Book"), "Zero Red Book jargon");
            assert!(app.downloader.hitboxes.picker_check_quality_btn.width > 0);
            assert!(app.downloader.hitboxes.picker_view_album_btn.width > 0);
        }

        // Clicking [ View Full Album ▸ ] switches cleanly to Full Album view!
        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        let view_alb = app.downloader.hitboxes.picker_view_album_btn;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: view_alb.x + 1,
            row: view_alb.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.downloader.download_entire_album, "Clicking [ View Full Album ▸ ] must switch to Full Album scope");

        // Render Full Album picker and verify Instant/Donor badges, cleaned track names, zero legacy jargon
        for (w, h) in [(140, 36), (100, 28)] {
            let backend = TestBackend::new(w, h);
            let mut terminal = Terminal::new(backend).unwrap();
            terminal.draw(|f| app.render(f)).unwrap();
            let full = read_full(terminal.backend().buffer(), w, h);

            assert!(full.contains("Instant"), "Full Album must show Instant status at {}x{}", w, h);
            assert!(full.contains("Donor (9)"), "Full Album must show Donor status at {}x{}", w, h);
            assert!(full.contains("Backseat Girl"), "Full Album right pane must show clean song titles at {}x{}", w, h);
            assert!(full.contains("Album Info & What's Included"), "Full Album must show plain-English Album Info box");
            assert!(!full.contains("COMPANION ASSETS"), "Zero COMPANION ASSETS jargon");
            assert!(!full.contains("Swarm Dispersion"), "Zero Swarm Dispersion jargon");
            assert!(!full.contains("[SWARM 20M]"), "Zero [SWARM 20M] jargon");
            assert!(!full.contains("VBR Lossless"), "Zero VBR Lossless jargon");
            assert!(!app.downloader.hitboxes.picker_album_track_rows.is_empty());
        }
    }

    #[test]
    fn test_v1_1_stream_hybrid_preview_autoplay_and_mouse_modal() {
        use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        use crate::harvest::library_sync::{DiscoveredCollection, DiscoveredTrackItem, PlaylistPasteMode};
        use crate::harvest::StreamingService;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.account_modal.playlist_paste_mode = PlaylistPasteMode::PreviewFirst;

        let backend = TestBackend::new(140, 36);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let shb = app.streaming_hub.hitboxes.clone();
        assert!(shb.btn_paste_mode.width > 0, "[ Paste: Preview ▾ ] hitbox must be recorded");
        assert!(shb.btn_import_playlist.width > 0, "[ + Import Playlist ] hitbox must be recorded");
        assert!(shb.btn_saved_playlists.width > 0, "[ Saved (N) ] hitbox must be recorded");

        // 1. Click [ Paste: Preview ▾ ] -> toggles to Auto-Play and back to Preview
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb.btn_paste_mode.x + 1,
            row: shb.btn_paste_mode.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.account_modal.playlist_paste_mode, PlaylistPasteMode::AutoPlay);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb.btn_paste_mode.x + 1,
            row: shb.btn_paste_mode.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.account_modal.playlist_paste_mode, PlaylistPasteMode::PreviewFirst);

        // 2. Click [ + Import Playlist ] -> opens modal focused on universal Paste Link input (field 8)
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb.btn_import_playlist.x + 1,
            row: shb.btn_import_playlist.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streaming_hub.account_modal.is_open);
        assert_eq!(app.streaming_hub.account_modal.focused_field, 8);

        // 3. Populate two scraped playlists and render the redesigned Saved Playlists modal
        app.streaming_hub.account_modal.discovered_collections = vec![
            DiscoveredCollection {
                id: "pl_1".to_string(),
                title: "Late Night Drive".to_string(),
                service: StreamingService::Spotify,
                track_count: 2,
                url: "https://open.spotify.com/playlist/test1".to_string(),
                is_selected: true,
            },
            DiscoveredCollection {
                id: "pl_2".to_string(),
                title: "Gym Energy Mix".to_string(),
                service: StreamingService::AppleMusic,
                track_count: 1,
                url: "https://music.apple.com/us/playlist/gym/pl.u-123".to_string(),
                is_selected: false,
            },
        ];
        let pl1_tracks = vec![
            DiscoveredTrackItem {
                id: "t1".to_string(),
                title: "Backseat Girl".to_string(),
                artist: "Jane Remover".to_string(),
                album: "Census Designated".to_string(),
                duration_secs: Some(252),
                is_selected: true,
                library_name: "Late Night Drive".to_string(),
                service: StreamingService::Spotify,
                added_order: 1,
            },
            DiscoveredTrackItem {
                id: "t2".to_string(),
                title: "Lips".to_string(),
                artist: "Jane Remover".to_string(),
                album: "Census Designated".to_string(),
                duration_secs: Some(195),
                is_selected: true,
                library_name: "Late Night Drive".to_string(),
                service: StreamingService::Spotify,
                added_order: 2,
            },
        ];
        app.streaming_hub.account_modal.tracks_cache.insert("pl_1".to_string(), pl1_tracks.clone());
        app.streaming_hub.account_modal.current_tracks = pl1_tracks;
        app.streaming_hub.account_modal.selected_collection_idx = 0;

        terminal.draw(|f| app.render(f)).unwrap();
        let mut full = String::new();
        for y in 0..36 {
            for x in 0..140 {
                full.push_str(terminal.backend().buffer()[(x, y)].symbol());
            }
            full.push('\n');
        }
        assert!(full.contains("Import & Saved Playlists"));
        assert!(full.contains("Late Night Drive"));
        assert!(full.contains("Gym Energy Mix"));
        assert!(full.contains("Backseat Girl"));
        assert!(full.contains("[ ▶ Play Playlist (2 songs) ]"));
        assert!(full.contains("[ + Add to Queue ]"));

        // Verify zero colored backgrounds & zero underlines on the modal
        let buf = terminal.backend().buffer();
        for y in 0..36 {
            for x in 0..140 {
                let cell = &buf[(x, y)];
                assert_eq!(cell.bg, ratatui::style::Color::Reset, "No colored backgrounds allowed");
                assert!(!cell.modifier.contains(ratatui::style::Modifier::UNDERLINED), "No underlines allowed");
            }
        }

        // 4. Click track row 1 to uncheck "Lips", then click Play -> loads only "Backseat Girl"!
        let ahb = app.streaming_hub.account_modal.hitboxes.clone();
        assert_eq!(ahb.track_rows.len(), 2);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb.track_rows[1].0.x + 2,
            row: ahb.track_rows[1].0.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.streaming_hub.account_modal.current_tracks[1].is_selected);

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb.btn_play_selected.x + 2,
            row: ahb.btn_play_selected.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.streaming_hub.account_modal.is_open);
        assert_eq!(app.streaming_hub.queue.len(), 1);
        assert_eq!(app.streaming_hub.queue[0].title, "Backseat Girl");
    }

    #[test]
    fn test_v1_2_multi_swarm_search_more_queries_merge_and_dropdown() {
        use crate::harvest::nicotine::NicotineCandidate;
        use crate::harvest::slskd::SlskdFileResult;
        use crate::ui::downloader::{build_deep_swarm_queries, JobPhase};

        // 1. Query generator builds up to 8 distinct normalized queries
        let q8 = build_deep_swarm_queries("Jane Remover", "Cage Girl", "Census Designated", 8);
        assert_eq!(q8.len(), 8);
        let uniq: std::collections::HashSet<String> = q8.iter().map(|s| s.to_lowercase()).collect();
        assert_eq!(uniq.len(), 8, "All 8 swarm queries must be unique: {:?}", q8);
        assert!(q8.iter().any(|q| q.contains("flac")));
        assert!(q8.iter().any(|q| q.contains("24bit")));
        assert!(q8.iter().any(|q| q.contains("Census Designated")));

        // 2. Render Pick a Download, click [ Swarms: 3 ▾ ], pick 5 Swarms, verify zero bg / underline
        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;
        app.downloader.show_lossless_selector = true;
        app.downloader.target_search_artist = "Jane Remover".to_string();
        app.downloader.target_search_title = "Cage Girl".to_string();
        let c1 = NicotineCandidate {
            username: "peer_a".to_string(),
            filename: "/Music/Census Designated/01 Cage Girl.flac".to_string(),
            size_bytes: 45_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(5000.0),
            in_queue: 0,
            score: 100.0,
            probed_verdict: None,
        };
        app.downloader.lossless_candidates = vec![c1.clone()];
        app.downloader.all_peer_files = vec![SlskdFileResult {
            username: "peer_a".to_string(),
            filename: c1.filename.clone(),
            size: c1.size_bytes,
            bitrate: c1.bitrate_kbps,
            sample_rate: c1.sample_rate,
            bit_depth: c1.bit_depth,
            upload_speed: Some(5000 * 1024),
            queue_length: 0,
            probed_verdict: None,
        }];
        app.downloader.pending_job_id = Some(42);
        app.downloader.jobs.push(crate::ui::downloader::DownloadJob {
            id: 42,
            display_name: "Jane Remover - Cage Girl".to_string(),
            source: "Jane Remover - Cage Girl".to_string(),
            quality: crate::ui::downloader::Mp3Quality::FlacLossless,
            policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(
                app.downloader.lossless_candidates.clone(),
                app.downloader.all_peer_files.clone(),
            ),
            progress: 25.0,
            speed: "Select".to_string(),
            eta: "--:--".to_string(),
            output_path: None,
            spectral_verdict: None,
        });

        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let hb = app.downloader.hitboxes.clone();
        assert!(hb.picker_swarm_dropdown_btn.width > 0);
        assert!(hb.picker_search_more_btn.width > 0);
        assert_eq!(app.downloader.deep_search_swarm_count, 3);

        // Click [ Swarms: 3 ▾ ] -> opens Swarm Depth dropdown
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hb.picker_swarm_dropdown_btn.x + 1,
            row: hb.picker_swarm_dropdown_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.downloader.show_swarm_dropdown);
        terminal.draw(|f| app.render(f)).unwrap();

        let buf = terminal.backend().buffer();
        let mut screen = String::new();
        for y in 0..36 {
            for x in 0..140 {
                let cell = &buf[(x, y)];
                assert_eq!(cell.bg, ratatui::style::Color::Reset);
                assert!(!cell.modifier.contains(ratatui::style::Modifier::UNDERLINED));
                screen.push_str(cell.symbol());
            }
            screen.push('\n');
        }
        assert!(screen.contains("Swarm Depth"));
        assert!(screen.contains("5 Swarms"));

        // Click option 3 ("5 Swarms") -> updates deep_search_swarm_count and closes dropdown
        let hb2 = app.downloader.hitboxes.clone();
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hb2.picker_swarm_option_rects[3].x + 2,
            row: hb2.picker_swarm_option_rects[3].y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.downloader.show_swarm_dropdown);
        assert_eq!(app.downloader.deep_search_swarm_count, 5);

        // 3. Merge new candidates with 1 duplicate + 1 new Hi-Res file -> deduplicates cleanly
        let c_dup = c1.clone();
        let c_new = NicotineCandidate {
            username: "peer_b".to_string(),
            filename: "/HiRes/Census Designated/01 Cage Girl (24bit).flac".to_string(),
            size_bytes: 82_000_000,
            bitrate_kbps: Some(2800),
            sample_rate: Some(96000),
            bit_depth: Some(24),
            speed_kbps: Some(9000.0),
            in_queue: 0,
            score: 0.0,
            probed_verdict: None,
        };
        let added = app.downloader.merge_deep_search_results(
            vec![c_dup, c_new.clone()],
            vec![SlskdFileResult {
                username: "peer_b".to_string(),
                filename: c_new.filename.clone(),
                size: c_new.size_bytes,
                bitrate: c_new.bitrate_kbps,
                sample_rate: c_new.sample_rate,
                bit_depth: c_new.bit_depth,
                upload_speed: Some(9000 * 1024),
                queue_length: 0,
                probed_verdict: None,
            }],
        );
        assert_eq!(added, 1);
        assert_eq!(app.downloader.lossless_candidates.len(), 2);
        assert_eq!(app.downloader.all_peer_files.len(), 2);
        assert!(app.downloader.show_lossless_selector);

        // 4. Test active Deep Search banner & clickable [ Stop ] button
        app.downloader.deep_search_running = true;
        app.downloader.deep_search_progress = "Swarm 2 of 5 · +12 new".to_string();
        terminal.draw(|f| app.render(f)).unwrap();
        let hb3 = app.downloader.hitboxes.clone();
        assert!(hb3.picker_stop_search_btn.width > 0);
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hb3.picker_stop_search_btn.x + 1,
            row: hb3.picker_stop_search_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.downloader.deep_search_running);
    }

    #[test]
    fn test_v1_2_multi_playlist_checkboxes_combined_queue_and_all_none() {
        use crate::harvest::library_sync::{DiscoveredCollection, DiscoveredTrackItem};
        use crate::harvest::playlist_parser::StreamingService;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.account_modal.is_open = true;
        app.streaming_hub.account_modal.discovered_collections = vec![
            DiscoveredCollection {
                id: "pl_sp".to_string(),
                title: "My Spotify Mix".to_string(),
                service: StreamingService::Spotify,
                track_count: 2,
                url: "https://open.spotify.com/playlist/sp1".to_string(),
                is_selected: true,
            },
            DiscoveredCollection {
                id: "pl_am".to_string(),
                title: "Apple Chill".to_string(),
                service: StreamingService::AppleMusic,
                track_count: 1,
                url: "https://music.apple.com/us/playlist/am1/pl.u-1".to_string(),
                is_selected: true,
            },
            DiscoveredCollection {
                id: "pl_yt".to_string(),
                title: "YouTube OSTs".to_string(),
                service: StreamingService::YouTubeMusic,
                track_count: 1,
                url: "https://www.youtube.com/playlist?list=PL123".to_string(),
                is_selected: true,
            },
        ];

        let sp_tracks = vec![
            DiscoveredTrackItem {
                id: "sp1".to_string(),
                title: "Song Alpha".to_string(),
                artist: "Artist One".to_string(),
                album: "Album A".to_string(),
                duration_secs: Some(200),
                is_selected: true,
                library_name: "My Spotify Mix".to_string(),
                service: StreamingService::Spotify,
                added_order: 1,
            },
            DiscoveredTrackItem {
                id: "sp2".to_string(),
                title: "Song Skip Me".to_string(),
                artist: "Artist One".to_string(),
                album: "Album A".to_string(),
                duration_secs: Some(180),
                is_selected: false, // Unchecked song must stay excluded!
                library_name: "My Spotify Mix".to_string(),
                service: StreamingService::Spotify,
                added_order: 2,
            },
        ];
        let am_tracks = vec![DiscoveredTrackItem {
            id: "am1".to_string(),
            title: "Apple Anthem".to_string(),
            artist: "Apple Artist".to_string(),
            album: "Album B".to_string(),
            duration_secs: Some(210),
            is_selected: true,
            library_name: "Apple Chill".to_string(),
            service: StreamingService::AppleMusic,
            added_order: 1,
        }];
        let yt_tracks = vec![DiscoveredTrackItem {
            id: "yt1".to_string(),
            title: "YouTube Theme".to_string(),
            artist: "YT Composer".to_string(),
            album: "OST".to_string(),
            duration_secs: Some(240),
            is_selected: true,
            library_name: "YouTube OSTs".to_string(),
            service: StreamingService::YouTubeMusic,
            added_order: 1,
        }];
        app.streaming_hub.account_modal.tracks_cache.insert("pl_sp".to_string(), sp_tracks.clone());
        app.streaming_hub.account_modal.tracks_cache.insert("pl_am".to_string(), am_tracks);
        app.streaming_hub.account_modal.tracks_cache.insert("pl_yt".to_string(), yt_tracks);
        app.streaming_hub.account_modal.current_tracks = sp_tracks;
        app.streaming_hub.account_modal.selected_collection_idx = 0;

        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let mut screen = String::new();
        for y in 0..36 {
            for x in 0..140 {
                screen.push_str(terminal.backend().buffer()[(x, y)].symbol());
            }
            screen.push('\n');
        }
        assert!(screen.contains("Saved Playlists (3 of 3 selected)"));
        assert!(screen.contains("[ ▶ Play 3 Playlists (3 songs) ]"));
        assert!(screen.contains("[ + Add 3 Playlists ]"));

        let ahb = app.streaming_hub.account_modal.hitboxes.clone();
        assert_eq!(ahb.playlist_checkbox_rects.len(), 3);

        // 1. Click [None] -> unchecks all 3 playlists
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb.btn_playlists_none.x + 1,
            row: ahb.btn_playlists_none.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.account_modal.checked_collections_summary().0, 0);

        // 2. Click [All] -> checks all 3 playlists back on
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb.btn_playlists_all.x + 1,
            row: ahb.btn_playlists_all.y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.account_modal.checked_collections_summary().0, 3);

        // 3. Click [✓] on playlist #1 (Apple Chill) to uncheck it without changing preview (still #0)
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb.playlist_checkbox_rects[1].0.x + 2,
            row: ahb.playlist_checkbox_rects[1].0.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.streaming_hub.account_modal.discovered_collections[1].is_selected);
        assert_eq!(app.streaming_hub.account_modal.selected_collection_idx, 0);
        assert_eq!(app.streaming_hub.account_modal.checked_collections_summary(), (2, 2));

        // 4. Click Play -> combines Spotify (Song Alpha only) + YouTube (YouTube Theme), preserving platforms!
        terminal.draw(|f| app.render(f)).unwrap();
        let ahb2 = app.streaming_hub.account_modal.hitboxes.clone();
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: ahb2.btn_play_selected.x + 2,
            row: ahb2.btn_play_selected.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.streaming_hub.account_modal.is_open);
        assert_eq!(app.streaming_hub.queue.len(), 2);
        assert!(app.streaming_hub.queue.iter().any(|t| t.title == "Song Alpha" && t.service == StreamingService::Spotify && t.library_name == "My Spotify Mix"));
        assert!(app.streaming_hub.queue.iter().any(|t| t.title == "YouTube Theme" && t.service == StreamingService::YouTubeMusic && t.library_name == "YouTube OSTs"));
        assert!(!app.streaming_hub.queue.iter().any(|t| t.title == "Song Skip Me"));
        assert!(!app.streaming_hub.queue.iter().any(|t| t.title == "Apple Anthem"));
    }

    #[test]
    fn test_v1_2_play_queue_sort_and_partition_dropdown_mouse() {
        use crate::harvest::library_sync::{
            DividerPlatformPriority, DividerSubSort, PlatformColorMode, TrackSortMode,
        };
        use crate::harvest::playlist_parser::StreamingService;
        use crate::harvest::stream_resolver::AudioQualityTier;
        use crate::ui::streaming_hub::{StreamItemStatus, StreamQueueItem};

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.queue = vec![
            StreamQueueItem {
                title: "YT Song".to_string(),
                artist: "Zed".to_string(),
                album: "OST".to_string(),
                duration_secs: Some(210),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::YouTubeMusic,
                source_query: "yt".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "YT Mix".to_string(),
                added_order: 1,
            },
            StreamQueueItem {
                title: "Apple Song".to_string(),
                artist: "Alpha".to_string(),
                album: "EP".to_string(),
                duration_secs: Some(180),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::AppleMusic,
                source_query: "am".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Apple Favs".to_string(),
                added_order: 2,
            },
            StreamQueueItem {
                title: "Spotify Song".to_string(),
                artist: "Beta".to_string(),
                album: "LP".to_string(),
                duration_secs: Some(200),
                quality_tier: AudioQualityTier::CloudOpus160,
                service: StreamingService::Spotify,
                source_query: "sp".to_string(),
                status: StreamItemStatus::Queued,
                audio_file_path: None,
                library_name: "Spotify Top".to_string(),
                added_order: 3,
            },
        ];

        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let shb = app.streaming_hub.hitboxes.clone();
        assert!(shb.btn_queue_sort.width > 0, "[ Sort: ... ▾ ] hitbox must be populated");

        // 1. Click [ Sort: ... ▾ ] on Play Queue top border -> opens anchored Sort & Partition dropdown
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb.btn_queue_sort.x + 2,
            row: shb.btn_queue_sort.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streaming_hub.sort_modal_open);
        terminal.draw(|f| app.render(f)).unwrap();

        let buf = terminal.backend().buffer();
        let mut screen = String::new();
        for y in 0..36 {
            for x in 0..140 {
                let cell = &buf[(x, y)];
                assert_eq!(cell.bg, ratatui::style::Color::Reset);
                assert!(!cell.modifier.contains(ratatui::style::Modifier::UNDERLINED));
                screen.push_str(cell.symbol());
            }
            screen.push('\n');
        }
        assert!(screen.contains("Sort & Partition Queue"));
        assert!(screen.contains("Partition by Platform & Playlist"));

        // 2. Click Partition by Platform & Playlist (canonical row index 8)
        let shb2 = app.streaming_hub.hitboxes.clone();
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb2.sort_mode_rows[8].x + 2,
            row: shb2.sort_mode_rows[8].y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(!app.streaming_hub.sort_modal_open);
        assert_eq!(app.streaming_hub.sort_mode, TrackSortMode::PlatformDividers);

        // 3. Re-open dropdown, click [Apple] platform pill, [Artist] inside pill, and [Accent] color pill!
        terminal.draw(|f| app.render(f)).unwrap();
        let shb3 = app.streaming_hub.hitboxes.clone();
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb3.btn_queue_sort.x + 2,
            row: shb3.btn_queue_sort.y,
            modifiers: KeyModifiers::NONE,
        });
        terminal.draw(|f| app.render(f)).unwrap();
        let shb4 = app.streaming_hub.hitboxes.clone();

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb4.sort_platform_pills[1].x + 1,
            row: shb4.sort_platform_pills[1].y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.divider_platform_priority, DividerPlatformPriority::AppleMusicFirst);
        assert_eq!(app.streaming_hub.queue[0].service, StreamingService::AppleMusic);

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb4.sort_subsort_pills[2].x + 1,
            row: shb4.sort_subsort_pills[2].y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.divider_sub_sort, DividerSubSort::ArtistAZ);

        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: shb4.sort_color_pills[1].x + 1,
            row: shb4.sort_color_pills[1].y,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(app.streaming_hub.platform_color_mode, PlatformColorMode::Accent);
    }

    #[test]
    fn test_v1_2_stream_visualizer_wall_clock_invariance_and_hover_guard() {
        let mut app = App::new_test();
        app.active_mode = WorkstationMode::StreamingHub;
        app.mode_modal.is_open = false;
        app.context_menu = None;
        assert!(
            !app.has_mouse_hover_target(),
            "Normal Stream view must not trigger extra redraws on idle MouseEventKind::Moved"
        );
        app.mode_modal.is_open = true;
        assert!(app.has_mouse_hover_target());
        app.mode_modal.is_open = false;

        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();

        // Render once to sync viz_last_tick, then burst-render 300 times rapidly (simulating frantic mouse motion)
        terminal.draw(|f| app.render(f)).unwrap();
        let phase_start = app.streaming_hub.viz_phase_rad;
        let t0 = std::time::Instant::now();
        for _ in 0..300 {
            terminal.draw(|f| app.render(f)).unwrap();
        }
        let elapsed_secs = t0.elapsed().as_secs_f32();
        let phase_delta = app.streaming_hub.viz_phase_rad - phase_start;

        // Under the old frame-counted bug, 300 renders advanced phase by 300 * 0.14 = 42.0 rad!
        // With wall-clock timing (0.9 rad/s idle, 2.8 rad/s playing), delta must stay tightly bounded by real elapsed time.
        let max_allowed = (elapsed_secs * 3.0) + 0.35;
        assert!(
            phase_delta <= max_allowed,
            "Visualizer phase accelerated with render count! delta={:.3}, elapsed={:.3}s, max_allowed={:.3}",
            phase_delta,
            elapsed_secs,
            max_allowed
        );
    }

    #[test]
    fn test_v1_2_audit_deep_search_stale_gen_disconnect_and_cjk_stop_alignment() {
        use crate::harvest::nicotine::NicotineCandidate;
        use crate::harvest::slskd::SlskdFileResult;
        use crate::ui::downloader::{DeepSearchUpdate, DownloadJob, JobPhase};

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::Downloader;

        let c_job1 = NicotineCandidate {
            username: "peer_a".to_string(),
            filename: "/Music/AlbumA/01 TrackA.flac".to_string(),
            size_bytes: 40_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(2000.0),
            in_queue: 0,
            score: 100.0,
            probed_verdict: None,
        };
        let c_job2 = NicotineCandidate {
            username: "peer_b".to_string(),
            filename: "/Music/AlbumB/01 Time.flac".to_string(),
            size_bytes: 45_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(3000.0),
            in_queue: 0,
            score: 100.0,
            probed_verdict: None,
        };
        app.downloader.jobs.push(DownloadJob {
            id: 1,
            display_name: "Radiohead - Creep".to_string(),
            source: "Radiohead - Creep".to_string(),
            quality: crate::ui::downloader::Mp3Quality::FlacLossless,
            policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(vec![c_job1.clone()], vec![]),
            progress: 25.0,
            speed: "Select".to_string(),
            eta: "--:--".to_string(),
            output_path: None,
            spectral_verdict: None,
        });
        app.downloader.jobs.push(DownloadJob {
            id: 2,
            display_name: "Pink Floyd - Time".to_string(),
            source: "Pink Floyd - Time".to_string(),
            quality: crate::ui::downloader::Mp3Quality::FlacLossless,
            policy: crate::ui::downloader::AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(vec![c_job2.clone()], vec![]),
            progress: 25.0,
            speed: "Select".to_string(),
            eta: "--:--".to_string(),
            output_path: None,
            spectral_verdict: None,
        });

        // 1. Opening job 1 then switching to job 2 refreshes target_search_artist/title!
        assert!(app.downloader.open_picker_for_job(0));
        assert_eq!(app.downloader.target_search_artist, "Radiohead");
        assert_eq!(app.downloader.target_search_title, "Creep");

        assert!(app.downloader.open_picker_for_job(1));
        assert_eq!(app.downloader.target_search_artist, "Pink Floyd");
        assert_eq!(app.downloader.target_search_title, "Time");
        assert_eq!(app.downloader.pending_job_id, Some(2));

        // 2. Stale gen / wrong job_id batches are strictly rejected; dropped sender resets deep_search_running!
        let (tx, rx) = std::sync::mpsc::channel();
        app.downloader.deep_search_running = true;
        app.downloader.deep_search_rx = Some(rx);
        let cur_gen = app.downloader.deep_search_gen;
        let _ = tx.send(DeepSearchUpdate::MergedBatch {
            gen: cur_gen.wrapping_sub(1),
            job_id: Some(2),
            candidates: vec![c_job1.clone()],
            peer_files: vec![],
        });
        let _ = tx.send(DeepSearchUpdate::MergedBatch {
            gen: cur_gen,
            job_id: Some(1), // wrong job!
            candidates: vec![c_job1.clone()],
            peer_files: vec![],
        });
        drop(tx);
        app.downloader.poll_updates();
        assert_eq!(app.downloader.lossless_candidates.len(), 1, "Stale updates must not merge into Job 2");
        assert!(!app.downloader.deep_search_running, "Disconnected sender must reset deep_search_running");

        // 3. Duplicate-only Done reports 0 new (never inflated by raw swarm hits)
        let (tx2, rx2) = std::sync::mpsc::channel();
        app.downloader.deep_search_running = true;
        app.downloader.deep_search_added_total = 0;
        app.downloader.deep_search_rx = Some(rx2);
        let _ = tx2.send(DeepSearchUpdate::MergedBatch {
            gen: cur_gen,
            job_id: Some(2),
            candidates: vec![c_job2.clone()], // exact duplicate
            peer_files: vec![],
        });
        let _ = tx2.send(DeepSearchUpdate::Done {
            gen: cur_gen,
            job_id: Some(2),
            cancelled: false,
        });
        app.downloader.poll_updates();
        assert!(app.downloader.status_message.contains("No additional unique lossless files"));

        // 4. Wide CJK query in Deep Search banner keeps `[ Stop ]` hitbox aligned 1:1 with rendered cells!
        app.downloader.deep_search_running = true;
        app.downloader.deep_search_progress = "Swarm 2 of 3 (\"澤野弘之 アルバム名テスト\") · 12 hits · +3 new".to_string();
        let backend = ratatui::backend::TestBackend::new(120, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();

        let stop_rect = app.downloader.hitboxes.picker_stop_search_btn;
        assert_eq!(stop_rect.width, 8);
        let mut rendered_stop = String::new();
        for x in stop_rect.x..(stop_rect.x + stop_rect.width) {
            rendered_stop.push_str(terminal.backend().buffer()[(x, stop_rect.y)].symbol());
        }
        assert_eq!(rendered_stop, "[ Stop ]", "Stop button hitbox must match exact rendered cells even with wide CJK query");

        // 5. Full Album mode cursor preservation during live deep-search merge
        app.downloader.selected_policy = crate::ui::downloader::AcquisitionPolicy::LosslessOnly;
        app.downloader.download_entire_album = true;
        app.downloader.all_peer_files = vec![
            SlskdFileResult {
                username: "peer_slow".to_string(),
                filename: "/Music/TargetAlbum/01 Song.flac".to_string(),
                size: 30_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(100 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "peer_slow".to_string(),
                filename: "/Music/TargetAlbum/02 Song.flac".to_string(),
                size: 30_000_000,
                bitrate: Some(1411),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(100 * 1024),
                queue_length: 0,
                probed_verdict: None,
            },
        ];
        app.downloader.selected_lossless_idx = 0;
        app.downloader.merge_deep_search_results(
            vec![],
            vec![
                SlskdFileResult {
                    username: "peer_fast".to_string(),
                    filename: "/Music/FasterAlbum/01 Faster.flac".to_string(),
                    size: 30_000_000,
                    bitrate: Some(1411),
                    sample_rate: Some(44100),
                    bit_depth: Some(16),
                    upload_speed: Some(9000 * 1024),
                    queue_length: 0,
                    probed_verdict: None,
                },
                SlskdFileResult {
                    username: "peer_fast".to_string(),
                    filename: "/Music/FasterAlbum/02 Faster.flac".to_string(),
                    size: 30_000_000,
                    bitrate: Some(1411),
                    sample_rate: Some(44100),
                    bit_depth: Some(16),
                    upload_speed: Some(9000 * 1024),
                    queue_length: 0,
                    probed_verdict: None,
                },
            ],
        );
        let clusters = app.downloader.album_release_clusters();
        assert_eq!(clusters.len(), 2);
        assert_eq!(
            clusters[app.downloader.selected_lossless_idx].directory,
            "TargetAlbum",
            "Full Album mode cursor must stay on the album user was viewing after live merge"
        );
    }

    #[test]
    fn test_v1_2_audit_nonblocking_multi_playlist_deferred_auto_play_and_no_cache_poison() {
        use crate::harvest::library_sync::{DiscoveredCollection, DiscoveredTrackItem, TrackSortMode};
        use crate::harvest::StreamingService;
        use crate::ui::account_modal::PendingPlaylistAction;

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;

        // Enable Partition mode on queue -> must stay synced into account_modal.sort_mode!
        app.streaming_hub.apply_sort_mode(TrackSortMode::PlatformDividers);
        assert_eq!(app.streaming_hub.account_modal.sort_mode, TrackSortMode::PlatformDividers);

        app.streaming_hub.account_modal.is_open = true;
        app.streaming_hub.account_modal.focused_field = 6;
        app.streaming_hub.account_modal.discovered_collections = vec![
            DiscoveredCollection {
                id: "pl_cached".to_string(),
                title: "Spotify Cached".to_string(),
                service: StreamingService::Spotify,
                track_count: 1,
                url: "https://open.spotify.com/playlist/cached1".to_string(),
                is_selected: true,
            },
            DiscoveredCollection {
                id: "pl_loading".to_string(),
                title: "Apple Loading".to_string(),
                service: StreamingService::AppleMusic,
                track_count: 1,
                url: "https://music.apple.com/us/playlist/loading/pl.u-999".to_string(),
                is_selected: true,
            },
        ];

        // 1. Pressing Down while current_tracks is empty must NOT poison tracks_cache with empty Vec!
        app.streaming_hub.account_modal.selected_collection_idx = 0;
        app.streaming_hub.account_modal.current_tracks.clear();
        app.streaming_hub.account_modal.active_fetches.insert("pl_loading".to_string());
        app.streaming_hub.account_modal.handle_key(KeyCode::Down);
        assert!(!app.streaming_hub.account_modal.tracks_cache.contains_key("pl_cached"));

        // 2. Cache playlist #1, leave #2 in active_fetches -> trigger_play_selected must NOT block!
        app.streaming_hub.account_modal.tracks_cache.insert(
            "pl_cached".to_string(),
            vec![DiscoveredTrackItem {
                id: "t_sp".to_string(),
                title: "Spotify Track".to_string(),
                artist: "SP Artist".to_string(),
                album: "SP Album".to_string(),
                duration_secs: Some(180),
                is_selected: true,
                library_name: "Spotify Cached".to_string(),
                service: StreamingService::Spotify,
                added_order: 1,
            }],
        );
        let immediate = app.streaming_hub.account_modal.trigger_play_selected();
        assert!(immediate.is_none(), "Must defer asynchronously instead of blocking TUI thread");
        assert_eq!(app.streaming_hub.account_modal.pending_auto_action, Some(PendingPlaylistAction::PlayNow));
        assert!(app.streaming_hub.account_modal.pending_wait_ids.contains("pl_loading"));

        // 3. Simulate background scraper finishing pl_loading -> poll_stream_worker auto-plays BOTH & preserves Partition mode!
        if let Some(ref tx) = app.streaming_hub.account_modal.track_loader_tx {
            let _ = tx.send((
                "pl_loading".to_string(),
                vec![DiscoveredTrackItem {
                    id: "t_am".to_string(),
                    title: "Apple Track".to_string(),
                    artist: "AM Artist".to_string(),
                    album: "AM Album".to_string(),
                    duration_secs: Some(200),
                    is_selected: true,
                    library_name: "Apple Loading".to_string(),
                    service: StreamingService::AppleMusic,
                    added_order: 1,
                }],
            ));
        }
        app.streaming_hub.poll_stream_worker();
        assert!(!app.streaming_hub.account_modal.is_open);
        assert_eq!(app.streaming_hub.queue.len(), 2);
        assert_eq!(app.streaming_hub.sort_mode, TrackSortMode::PlatformDividers, "Deferred play must preserve Partition sort mode!");
    }

    #[test]
    fn test_v1_2_audit_empty_queue_clears_ghost_row_hitboxes_and_sort_idx_sync() {
        use crate::harvest::library_sync::TrackSortMode;
        use crate::harvest::StreamingService;
        use crate::harvest::stream_resolver::AudioQualityTier;
        use crate::ui::streaming_hub::{StreamItemStatus, StreamQueueItem};

        let mut app = App::new_test();
        app.mode_modal.is_open = false;
        app.active_mode = WorkstationMode::StreamingHub;
        app.streaming_hub.queue.push(StreamQueueItem {
            title: "Ghost Track".to_string(),
            artist: "Ghost Artist".to_string(),
            album: "Ghost Album".to_string(),
            duration_secs: Some(180),
            quality_tier: AudioQualityTier::CloudOpus160,
            service: StreamingService::Spotify,
            source_query: "ghost".to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Mix".to_string(),
            added_order: 1,
        });

        let backend = ratatui::backend::TestBackend::new(140, 36);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| app.render(f)).unwrap();
        assert!(!app.streaming_hub.queue_row_rects.is_empty());
        let first_rect = app.streaming_hub.queue_row_rects[0].0;
        assert_eq!(app.streaming_hub.queue_row_at(first_rect.x + 2, first_rect.y), Some(0));

        // Clear queue & re-render -> ghost row hitboxes must be cleared!
        app.streaming_hub.queue.clear();
        terminal.draw(|f| app.render(f)).unwrap();
        assert!(app.streaming_hub.queue_row_rects.is_empty());
        assert_eq!(app.streaming_hub.queue_row_at(first_rect.x + 2, first_rect.y), None);

        // Clicking [ Sort: Partitioned ▾ ] must sync sort_modal_selected_idx to active sort_mode (8)!
        app.streaming_hub.apply_sort_mode(TrackSortMode::PlatformDividers);
        app.streaming_hub.sort_modal_selected_idx = 0; // stale
        terminal.draw(|f| app.render(f)).unwrap();
        let sort_btn = app.streaming_hub.hitboxes.btn_queue_sort;
        app.handle_mouse_event(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: sort_btn.x + 2,
            row: sort_btn.y,
            modifiers: KeyModifiers::NONE,
        });
        assert!(app.streaming_hub.sort_modal_open);
        assert_eq!(app.streaming_hub.sort_modal_selected_idx, 8);
    }
}

