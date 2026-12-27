//! Guided First-Run Onboarding Gate & System Setup / Dependency Health Wizard.
//!
//! Guides users through complete one-click setup across macOS (Touch ID / Password),
//! Windows (UAC / Windows Hello + 3010 reboot detection), and Linux (zero-prompt PipeWire/PulseAudio).

use crate::driver::bundle::EXPECTED_DRIVER_BUNDLE_VERSION;
use crate::driver::{check_system_audio_health, DriverInstallOutcome, SystemAudioHealth};
use crate::harvest::bootstrap::{ToolInfo, ToolResolver};
use crossterm::event::KeyCode;
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph},
    Frame,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};

/// Listening mode chosen during onboarding (App-Only Playback vs System-Wide Tuning).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
pub enum ListeningMode {
    AppOnly,
    #[default]
    SystemWide,
}

impl ListeningMode {
    pub fn label(self) -> &'static str {
        match self {
            ListeningMode::AppOnly => "App-Only Playback",
            ListeningMode::SystemWide => "System-Wide Tuning",
        }
    }
}

/// Persisted onboarding state so Orchestria remembers setup completion & post-reboot recovery.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SetupPersistence {
    pub completed_driver_version: u32,
    pub limited_mode_accepted: bool,
    pub pending_reboot_verification: bool,
    #[serde(default)]
    pub preferred_mode: Option<ListeningMode>,
}

impl SetupPersistence {
    pub fn default_path() -> PathBuf {
        crate::driver::bundle::user_driver_cache_dir().join("setup_state.json")
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::default_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = self.save_to_path(&Self::default_path());
    }

    pub fn save_to_path(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_string_pretty(self)?;
        std::fs::write(path, body)
    }
}

/// Active screen state inside the Setup & Onboarding modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupPhase {
    Overview,
    Running,
    Ready(String),
    RebootRequired(String),
    Failed(String),
}

/// Events pushed from background setup/driver worker threads to the TUI event loop.
#[derive(Debug, Clone)]
pub enum SetupWorkerEvent {
    Progress {
        pct: u16,
        tool: String,
        status: String,
    },
    RefreshHealth,
    DriverActivated(String),
    DriverRebootRequired(String),
    DriverUninstalled(String),
    InfoComplete(String),
    Error(String),
}

/// Actions returned by `SetupModalState` upon key handling or worker polling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupModalAction {
    None,
    Close,
    StatusUpdate(String),
    HotActivateSoundEngine,
    RestoreOriginalRoute,
    RequestAppQuit,
    TriggerOsReboot,
}

const SPINNER_FRAMES: [&str; 4] = ["|", "/", "-", "\\"];

/// Interactive Guided First-Run Onboarding Gate & Dependency Health Wizard.
pub struct SetupModalState {
    pub is_open: bool,
    pub first_run_gate: bool,
    pub phase: SetupPhase,
    pub selected_mode: ListeningMode,
    pub expert_expanded: bool,
    pub level_matched_eq_on: bool,
    pub last_compare_rms_delta_db: f32,
    pub ytdlp_info: ToolInfo,
    pub ffmpeg_info: ToolInfo,
    pub driver_installed: bool,
    pub audio_health: SystemAudioHealth,
    pub update_info: Option<crate::harvest::updater::UpdateInfo>,
    pub is_downloading: bool,
    pub download_tool: String,
    pub download_progress_pct: u16,
    pub download_status: String,
    pub cancel_signal: Arc<AtomicBool>,
    spinner_idx: usize,
    worker_rx: Option<mpsc::Receiver<SetupWorkerEvent>>,
}

impl SetupModalState {
    pub fn new() -> Self {
        let health = check_system_audio_health();
        let mut s = Self {
            is_open: false,
            first_run_gate: false,
            phase: SetupPhase::Overview,
            selected_mode: ListeningMode::SystemWide,
            expert_expanded: false,
            level_matched_eq_on: false,
            last_compare_rms_delta_db: 0.0,
            ytdlp_info: ToolResolver::probe_tool("yt-dlp"),
            ffmpeg_info: ToolResolver::probe_tool("ffmpeg"),
            driver_installed: health.driver_installed,
            audio_health: health,
            update_info: None,
            is_downloading: false,
            download_tool: String::new(),
            download_progress_pct: 0,
            download_status: String::new(),
            cancel_signal: Arc::new(AtomicBool::new(false)),
            spinner_idx: 0,
            worker_rx: None,
        };
        s.refresh();
        s
    }

    /// Check if the system audio driver is active / installed.
    pub fn check_driver_status() -> bool {
        check_system_audio_health().driver_installed
    }

    /// Evaluates whether the Guided First-Run Gate should run before entering the workstations.
    /// Returns `true` when System-Wide EQ is ready to auto-enable immediately; opens the gate and
    /// returns `false` when first-time setup or a driver upgrade is needed.
    pub fn prepare_on_launch(&mut self) -> bool {
        self.refresh();
        let mut persisted = SetupPersistence::load();
        let ready = Self::is_system_wide_ready(&self.audio_health);

        if ready {
            if persisted.pending_reboot_verification
                || persisted.completed_driver_version < self.audio_health.expected_version
            {
                persisted.pending_reboot_verification = false;
                persisted.limited_mode_accepted = false;
                persisted.completed_driver_version = self.audio_health.expected_version;
                persisted.save();
            }
            return true;
        }

        if persisted.limited_mode_accepted
            || persisted.preferred_mode == Some(ListeningMode::AppOnly)
        {
            self.selected_mode = ListeningMode::AppOnly;
            return false;
        }
        if let Some(mode) = persisted.preferred_mode {
            self.selected_mode = mode;
        }

        self.open_first_run_gate();
        false
    }

    pub fn is_system_wide_ready(health: &SystemAudioHealth) -> bool {
        #[cfg(target_os = "macos")]
        {
            health.driver_installed && health.driver_loaded && !health.needs_upgrade
        }
        #[cfg(target_os = "windows")]
        {
            if crate::driver::windows::is_headless_windows_ci() {
                return false;
            }
            health.driver_installed && health.driver_loaded
        }
        #[cfg(target_os = "linux")]
        {
            // Verify PipeWire/PulseAudio tools (pactl, parec) and daemon reachability instead of blindly returning true.
            health.driver_installed
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = health;
            false
        }
    }

    /// Refresh tool and driver detection status.
    pub fn refresh(&mut self) {
        ToolResolver::activate_user_tools_path();
        self.ytdlp_info = ToolResolver::probe_tool("yt-dlp");
        self.ffmpeg_info = ToolResolver::probe_tool("ffmpeg");
        self.audio_health = check_system_audio_health();
        self.driver_installed = self.audio_health.driver_installed;
    }

    /// Open the setup modal manually (`F12` or `:setup`).
    pub fn open(&mut self) {
        self.refresh();
        self.first_run_gate = false;
        self.phase = SetupPhase::Overview;
        self.is_open = true;
    }

    /// Open as the mandatory-feeling Guided First-Run Onboarding Gate.
    pub fn open_first_run_gate(&mut self) {
        self.refresh();
        self.first_run_gate = true;
        self.phase = SetupPhase::Overview;
        self.is_open = true;
    }

    pub fn mark_ready(&mut self, summary: String) {
        self.refresh();
        self.is_downloading = false;
        self.download_progress_pct = 100;
        self.download_status = summary.clone();
        self.phase = SetupPhase::Ready(summary);
    }

    /// Close the setup modal.
    pub fn close(&mut self) {
        self.is_open = false;
        if self.is_downloading {
            self.cancel_signal.store(true, Ordering::Relaxed);
            self.is_downloading = false;
        }
    }

    fn setup_needs_action(&self) -> bool {
        !self.ytdlp_info.is_installed
            || !self.ffmpeg_info.is_installed
            || !self.audio_health.driver_installed
            || !self.audio_health.driver_loaded
            || self.audio_health.needs_upgrade
    }

    /// Polls background setup worker events on each UI tick without ever blocking the terminal.
    pub fn poll_worker(&mut self) -> SetupModalAction {
        if self.is_downloading {
            self.spinner_idx = (self.spinner_idx + 1) % SPINNER_FRAMES.len();
        }

        let mut drained = Vec::new();
        let mut disconnected = false;
        if let Some(ref rx) = self.worker_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => drained.push(ev),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.worker_rx = None;
        }

        let mut action = SetupModalAction::None;
        for ev in drained {
            match ev {
                SetupWorkerEvent::Progress { pct, tool, status } => {
                    self.is_downloading = true;
                    self.download_progress_pct = pct;
                    self.download_tool = tool;
                    self.download_status = status;
                }
                SetupWorkerEvent::RefreshHealth => {
                    self.refresh();
                }
                SetupWorkerEvent::DriverActivated(msg) => {
                    let mut p = SetupPersistence::load();
                    p.completed_driver_version = EXPECTED_DRIVER_BUNDLE_VERSION;
                    p.limited_mode_accepted = false;
                    p.pending_reboot_verification = false;
                    p.save();
                    self.refresh();
                    self.is_downloading = false;
                    self.download_progress_pct = 100;
                    self.download_status = msg.clone();
                    self.phase = SetupPhase::Ready(msg);
                    action = SetupModalAction::HotActivateSoundEngine;
                }
                SetupWorkerEvent::DriverRebootRequired(msg) => {
                    let mut p = SetupPersistence::load();
                    p.pending_reboot_verification = true;
                    p.limited_mode_accepted = false;
                    p.save();
                    self.refresh();
                    self.is_downloading = false;
                    self.download_progress_pct = 100;
                    self.download_status = msg.clone();
                    self.phase = SetupPhase::RebootRequired(msg.clone());
                    action = SetupModalAction::StatusUpdate(msg);
                }
                SetupWorkerEvent::DriverUninstalled(msg) => {
                    let mut p = SetupPersistence::load();
                    p.completed_driver_version = 0;
                    p.pending_reboot_verification = false;
                    p.save();
                    self.refresh();
                    self.is_downloading = false;
                    self.phase = SetupPhase::Overview;
                    self.download_status = msg.clone();
                    action = SetupModalAction::StatusUpdate(msg);
                }
                SetupWorkerEvent::InfoComplete(msg) => {
                    self.refresh();
                    self.is_downloading = false;
                    self.download_progress_pct = 100;
                    self.phase = SetupPhase::Overview;
                    self.download_status = msg.clone();
                    action = SetupModalAction::StatusUpdate(msg);
                }
                SetupWorkerEvent::Error(err) => {
                    self.refresh();
                    self.is_downloading = false;
                    self.phase = SetupPhase::Failed(err.clone());
                    self.download_status = err.clone();
                    action = SetupModalAction::StatusUpdate(err);
                }
            }
        }
        action
    }

    /// Handle key events for the setup wizard modal.
    pub fn handle_key(&mut self, key: KeyCode) -> SetupModalAction {
        match &self.phase {
            SetupPhase::RebootRequired(_) => match key {
                KeyCode::Char('r') | KeyCode::Char('R') | KeyCode::Enter => {
                    let mut p = SetupPersistence::load();
                    p.pending_reboot_verification = true;
                    p.save();
                    SetupModalAction::TriggerOsReboot
                }
                KeyCode::Char('q') | KeyCode::Char('Q') | KeyCode::Esc => {
                    let mut p = SetupPersistence::load();
                    p.pending_reboot_verification = true;
                    p.save();
                    self.close();
                    SetupModalAction::RequestAppQuit
                }
                _ => SetupModalAction::None,
            },
            SetupPhase::Ready(_) => match key {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.close();
                    SetupModalAction::Close
                }
                _ => SetupModalAction::None,
            },
            SetupPhase::Running => match key {
                KeyCode::Esc => {
                    self.close();
                    SetupModalAction::Close
                }
                _ => SetupModalAction::None,
            },
            SetupPhase::Overview | SetupPhase::Failed(_) => match key {
                KeyCode::Esc => {
                    self.close();
                    SetupModalAction::Close
                }
                KeyCode::Char('q') | KeyCode::Char('Q') if !self.is_downloading => {
                    self.close();
                    SetupModalAction::Close
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.refresh();
                    SetupModalAction::StatusUpdate(
                        "Refreshed dependency and driver health checks.".to_string(),
                    )
                }
                KeyCode::Char('t') | KeyCode::Char('T') => {
                    if !self.is_downloading {
                        self.start_audio_self_test();
                        SetupModalAction::StatusUpdate(
                            "Running Sound Engine & physical output self-test...".to_string(),
                        )
                    } else {
                        SetupModalAction::None
                    }
                }
                KeyCode::Char('u') | KeyCode::Char('U') => {
                    if !self.is_downloading {
                        self.start_self_update();
                        SetupModalAction::StatusUpdate(
                            "Checking for latest release and initiating self-update...".to_string(),
                        )
                    } else {
                        SetupModalAction::None
                    }
                }
                KeyCode::Char('d') | KeyCode::Char('D') => {
                    if !self.ytdlp_info.is_installed && !self.is_downloading {
                        self.start_yt_dlp_download();
                        SetupModalAction::StatusUpdate(
                            "Started official yt-dlp standalone download...".to_string(),
                        )
                    } else {
                        self.close();
                        SetupModalAction::Close
                    }
                }
                KeyCode::Enter => {
                    if self.is_downloading {
                        SetupModalAction::None
                    } else if self.selected_mode == ListeningMode::AppOnly {
                        let mut p = SetupPersistence::load();
                        p.limited_mode_accepted = true;
                        p.preferred_mode = Some(ListeningMode::AppOnly);
                        p.save();
                        self.close();
                        SetupModalAction::StatusUpdate(
                            "App-Only Playback active (no OS driver or routing changes). Press F12 anytime to switch."
                                .to_string(),
                        )
                    } else if self.setup_needs_action() {
                        self.start_full_guided_setup();
                        SetupModalAction::StatusUpdate(
                            "Starting guided System-Wide Sound Engine & tool setup...".to_string(),
                        )
                    } else {
                        self.close();
                        SetupModalAction::Close
                    }
                }
                KeyCode::Char('1') => {
                    self.selected_mode = ListeningMode::AppOnly;
                    let mut p = SetupPersistence::load();
                    p.preferred_mode = Some(ListeningMode::AppOnly);
                    p.limited_mode_accepted = true;
                    p.save();
                    SetupModalAction::StatusUpdate(
                        "Selected App-Only Playback (no system routing changes). Press [Enter] to start."
                            .to_string(),
                    )
                }
                KeyCode::Char('2') => {
                    self.selected_mode = ListeningMode::SystemWide;
                    let mut p = SetupPersistence::load();
                    p.preferred_mode = Some(ListeningMode::SystemWide);
                    p.limited_mode_accepted = false;
                    p.save();
                    SetupModalAction::StatusUpdate(
                        "Selected System-Wide Tuning (routes all apps through Orchestria EQ). Press [Enter] to set up."
                            .to_string(),
                    )
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.toggle_level_matched_comparison()
                }
                KeyCode::Char('o') | KeyCode::Char('O') => SetupModalAction::RestoreOriginalRoute,
                KeyCode::Char('e') | KeyCode::Char('E') => {
                    self.expert_expanded = !self.expert_expanded;
                    SetupModalAction::StatusUpdate(if self.expert_expanded {
                        "Expert setup controls shown ([I] Install, [X] Uninstall, [U] Update, [R] Rescan, [T] Test)."
                            .to_string()
                    } else {
                        "Expert setup controls collapsed.".to_string()
                    })
                }
                KeyCode::Char('i') | KeyCode::Char('I') => {
                    if !self.is_downloading {
                        self.start_driver_install_async();
                        SetupModalAction::StatusUpdate(
                            "Opening native OS permission prompt for Sound Engine...".to_string(),
                        )
                    } else {
                        SetupModalAction::None
                    }
                }
                KeyCode::Char('x') | KeyCode::Char('X') => {
                    if !self.is_downloading {
                        self.start_driver_uninstall_async();
                        SetupModalAction::StatusUpdate(
                            "Removing Sound Engine driver via OS authorization...".to_string(),
                        )
                    } else {
                        SetupModalAction::None
                    }
                }
                KeyCode::Char('l') | KeyCode::Char('L') => {
                    self.selected_mode = ListeningMode::AppOnly;
                    let mut p = SetupPersistence::load();
                    p.limited_mode_accepted = true;
                    p.preferred_mode = Some(ListeningMode::AppOnly);
                    p.save();
                    self.close();
                    SetupModalAction::StatusUpdate(
                        "App-Only Playback active (press F12 anytime to enable System-Wide Tuning).".to_string(),
                    )
                }
                _ => SetupModalAction::None,
            },
        }
    }

    /// Toggles the RMS level-matched A/B comparison (Flat Reference vs gentle Warm EQ)
    /// so loudness differences never bias first-time tuning impressions.
    pub fn toggle_level_matched_comparison(&mut self) -> SetupModalAction {
        self.level_matched_eq_on = !self.level_matched_eq_on;
        let (flat, eq_matched, delta_db) = build_level_matched_comparison_pair(48_000, 0.30);
        self.last_compare_rms_delta_db = delta_db;
        let samples = if self.level_matched_eq_on {
            &eq_matched
        } else {
            &flat
        };
        let play_note = if play_mono_preview_buffer(samples, 48_000).is_ok() {
            ""
        } else {
            " (audio preview unavailable)"
        };
        let msg = if self.level_matched_eq_on {
            format!(
                "Level-matched A/B: Warm EQ ON (+3 dB bass / +2 dB presence, RMS Δ {:.2} dB){}.",
                delta_db, play_note
            )
        } else {
            format!(
                "Level-matched A/B: Flat Reference (RMS Δ {:.2} dB){}.",
                delta_db, play_note
            )
        };
        self.download_status = msg.clone();
        SetupModalAction::StatusUpdate(msg)
    }

    /// Runs the complete guided pre-flight setup (yt-dlp + ffmpeg + Sound Engine driver + Touch ID / UAC)
    /// asynchronously in a background thread so the TUI spinner never freezes.
    pub fn start_full_guided_setup(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "Full Sound Engine Setup".to_string();
        self.download_progress_pct = 5;
        self.download_status = "Checking media harvesting tools (yt-dlp & ffmpeg)...".to_string();
        self.cancel_signal = Arc::new(AtomicBool::new(false));

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);
        let cancel_signal = Arc::clone(&self.cancel_signal);
        let need_ytdlp = !self.ytdlp_info.is_installed;
        let need_driver = !self.audio_health.driver_installed
            || !self.audio_health.driver_loaded
            || self.audio_health.needs_upgrade;

        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                if need_ytdlp {
                    let _ = tx.send(SetupWorkerEvent::Progress {
                        pct: 15,
                        tool: "yt-dlp".to_string(),
                        status: "Downloading official yt-dlp standalone binary...".to_string(),
                    });
                    let tx_prog = tx.clone();
                    let res = rt.block_on(
                        crate::harvest::bootstrap::ToolBootstrapper::bootstrap_yt_dlp(
                            move |dl, tot| {
                                if let Some(t) = tot {
                                    if t > 0 {
                                        let p = (15 + ((dl * 30) / t)).min(45) as u16;
                                        let _ = tx_prog.send(SetupWorkerEvent::Progress {
                                            pct: p,
                                            tool: "yt-dlp".to_string(),
                                            status: format!(
                                                "Downloading yt-dlp ({} KB)...",
                                                dl / 1024
                                            ),
                                        });
                                    }
                                }
                            },
                            Arc::clone(&cancel_signal),
                        ),
                    );
                    if let Err(e) = res {
                        let _ = tx.send(SetupWorkerEvent::Error(format!(
                            "Failed to bootstrap yt-dlp: {}",
                            e
                        )));
                        return;
                    }
                    let _ = tx.send(SetupWorkerEvent::RefreshHealth);
                }

                let _ = tx.send(SetupWorkerEvent::Progress {
                    pct: 50,
                    tool: "ffmpeg".to_string(),
                    status: "Checking audio decoder/muxer (ffmpeg)...".to_string(),
                });
                let _ = rt.block_on(
                    crate::harvest::bootstrap::ToolBootstrapper::bootstrap_ffmpeg_if_missing(
                        Arc::clone(&cancel_signal),
                    ),
                );
                let _ = tx.send(SetupWorkerEvent::RefreshHealth);
            }

            if cancel_signal.load(Ordering::Relaxed) {
                let _ = tx.send(SetupWorkerEvent::Error("Setup canceled.".to_string()));
                return;
            }

            if need_driver {
                let _ = tx.send(SetupWorkerEvent::Progress {
                    pct: 65,
                    tool: "Sound Engine Driver".to_string(),
                    status: "Waiting for native OS permission (Touch ID / UAC / Password)..."
                        .to_string(),
                });
                match crate::driver::install_driver_gui() {
                    Ok(DriverInstallOutcome::ActivatedImmediate(msg)) => {
                        let _ = tx.send(SetupWorkerEvent::Progress {
                            pct: 95,
                            tool: "Sound Engine Driver".to_string(),
                            status: "Activating Zero-Dot / Zero-Echo audio pipeline...".to_string(),
                        });
                        let _ = tx.send(SetupWorkerEvent::DriverActivated(msg));
                    }
                    Ok(DriverInstallOutcome::RebootRequired(msg)) => {
                        let _ = tx.send(SetupWorkerEvent::DriverRebootRequired(msg));
                    }
                    Err(e) => {
                        let _ = tx.send(SetupWorkerEvent::Error(e));
                    }
                }
            } else {
                let _ = tx.send(SetupWorkerEvent::DriverActivated(
                    "Orchestria Sound Engine & media tools verified ready.".to_string(),
                ));
            }
        });
    }

    /// Runs only the Sound Engine driver installer/upgrader asynchronously via `mpsc`.
    pub fn start_driver_install_async(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "Sound Engine Driver".to_string();
        self.download_progress_pct = 35;
        self.download_status =
            "Waiting for native OS authorization (Touch ID / UAC / Password)...".to_string();

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);

        std::thread::spawn(move || match crate::driver::install_driver_gui() {
            Ok(DriverInstallOutcome::ActivatedImmediate(msg)) => {
                let _ = tx.send(SetupWorkerEvent::DriverActivated(msg));
            }
            Ok(DriverInstallOutcome::RebootRequired(msg)) => {
                let _ = tx.send(SetupWorkerEvent::DriverRebootRequired(msg));
            }
            Err(e) => {
                let _ = tx.send(SetupWorkerEvent::Error(e));
            }
        });
    }

    /// Runs the native GUI driver uninstaller asynchronously.
    pub fn start_driver_uninstall_async(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "Driver Removal".to_string();
        self.download_progress_pct = 50;
        self.download_status = "Waiting for OS authorization to uninstall driver...".to_string();

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);

        std::thread::spawn(move || match crate::driver::uninstall_driver_gui() {
            Ok(msg) => {
                let _ = tx.send(SetupWorkerEvent::DriverUninstalled(msg));
            }
            Err(e) => {
                let _ = tx.send(SetupWorkerEvent::Error(e));
            }
        });
    }

    /// Start asynchronous download of `yt-dlp`.
    pub fn start_yt_dlp_download(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "yt-dlp".to_string();
        self.download_progress_pct = 0;
        self.download_status = "Connecting to official GitHub release...".to_string();
        self.cancel_signal = Arc::new(AtomicBool::new(false));

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);
        let cancel_signal = Arc::clone(&self.cancel_signal);

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let tx_prog = tx.clone();
                let res = crate::harvest::bootstrap::ToolBootstrapper::bootstrap_yt_dlp(
                    move |dl, tot| {
                        if let Some(t) = tot {
                            if t > 0 {
                                let pct = ((dl * 100) / t).min(100) as u16;
                                let _ = tx_prog.send(SetupWorkerEvent::Progress {
                                    pct,
                                    tool: "yt-dlp".to_string(),
                                    status: format!("Downloading yt-dlp ({} KB)...", dl / 1024),
                                });
                            }
                        }
                    },
                    cancel_signal,
                )
                .await;

                match res {
                    Ok(_) => {
                        let _ = tx.send(SetupWorkerEvent::RefreshHealth);
                        let _ = tx.send(SetupWorkerEvent::InfoComplete(
                            "yt-dlp installed and verified.".to_string(),
                        ));
                    }
                    Err(e) => {
                        let _ = tx.send(SetupWorkerEvent::Error(format!(
                            "Failed to download yt-dlp: {}",
                            e
                        )));
                    }
                }
            });
        }
    }

    /// Start asynchronous self-update of Orchestria (reports progress and results cleanly over
    /// `worker_rx` without printing raw stdout/stderr over the raw-mode TUI).
    pub fn start_self_update(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "Orchestria Update".to_string();
        self.download_progress_pct = 10;
        self.download_status = "Checking latest release on GitHub...".to_string();
        self.cancel_signal = Arc::new(AtomicBool::new(false));

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);
        let cancel_signal = Arc::clone(&self.cancel_signal);

        std::thread::spawn(move || {
            if cfg!(test) {
                let _ = tx.send(SetupWorkerEvent::InfoComplete(
                    "Update check simulated in test mode.".to_string(),
                ));
                return;
            }
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                let _ = tx.send(SetupWorkerEvent::Error(
                    "Could not initialize async runtime for update check.".to_string(),
                ));
                return;
            };

            let release_res = rt.block_on(crate::harvest::updater::check_latest_release(
                crate::harvest::updater::UPDATE_REPO,
            ));

            match release_res {
                Ok(Some(info)) if !info.has_update => {
                    let _ = tx.send(SetupWorkerEvent::InfoComplete(format!(
                        "Orchestria is already up to date ({}).",
                        info.current_display_version()
                    )));
                }
                Ok(Some(info)) if info.is_externally_managed() => {
                    let hint = info
                        .external_upgrade_hint()
                        .unwrap_or_else(|| "Update via your system package manager.".to_string());
                    let _ = tx.send(SetupWorkerEvent::InfoComplete(format!(
                        "Update {} available — {}",
                        info.display_version(),
                        hint
                    )));
                }
                Ok(Some(info)) => {
                    let _ = tx.send(SetupWorkerEvent::Progress {
                        pct: 20,
                        tool: "Orchestria Update".to_string(),
                        status: format!("Downloading {}...", info.display_version()),
                    });
                    let tx_prog = tx.clone();
                    let label = info.display_version();
                    let apply_res =
                        rt.block_on(crate::harvest::updater::apply_self_update_with_info(
                            &info,
                            move |dl, tot| {
                                if let Some(t) = tot {
                                    if t > 0 {
                                        let pct = (20 + ((dl * 75) / t)).min(95) as u16;
                                        let _ = tx_prog.send(SetupWorkerEvent::Progress {
                                            pct,
                                            tool: "Orchestria Update".to_string(),
                                            status: format!(
                                                "Downloading {} ({} KB)...",
                                                label,
                                                dl / 1024
                                            ),
                                        });
                                    }
                                }
                            },
                            cancel_signal,
                        ));

                    match apply_res {
                        Ok(_) => {
                            crate::harvest::updater::record_pending_post_update_welcome(&info);
                            let _ = tx.send(SetupWorkerEvent::InfoComplete(format!(
                                "Updated to {}. Restart `orchestria` to launch the new version.",
                                info.display_version()
                            )));
                        }
                        Err(e) => {
                            let _ = tx.send(SetupWorkerEvent::Error(format!(
                                "Self-update failed: {}",
                                e
                            )));
                        }
                    }
                }
                Ok(None) => {
                    let _ = tx.send(SetupWorkerEvent::InfoComplete(
                        "Orchestria is already at the latest version.".to_string(),
                    ));
                }
                Err(e) => {
                    let _ = tx.send(SetupWorkerEvent::Error(format!(
                        "Failed to query GitHub releases: {}",
                        e
                    )));
                }
            }
        });
    }

    /// Runs a quick non-blocking Sound Engine & physical output verification check, playing a soft
    /// verification chime (when audio hardware is present) to confirm speakers/headphones are live.
    pub fn start_audio_self_test(&mut self) {
        self.phase = SetupPhase::Running;
        self.is_downloading = true;
        self.download_tool = "Audio Self-Test".to_string();
        self.download_progress_pct = 25;
        self.download_status = "Probing audio backend & physical output device...".to_string();

        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);

        std::thread::spawn(move || {
            let health = check_system_audio_health();
            let _ = tx.send(SetupWorkerEvent::Progress {
                pct: 55,
                tool: "Audio Self-Test".to_string(),
                status: format!(
                    "Checking output: {}",
                    health
                        .physical_output_name
                        .as_deref()
                        .unwrap_or("system default")
                ),
            });

            let chime_result = play_gentle_verification_chime();
            let out_name = health
                .physical_output_name
                .as_deref()
                .unwrap_or("Default Output");

            match (health.driver_installed, chime_result) {
                (true, Ok(())) => {
                    let _ = tx.send(SetupWorkerEvent::InfoComplete(format!(
                        "Audio Self-Test PASSED — chime verified on '{}' & system-wide bridge ready.",
                        out_name
                    )));
                }
                (false, Ok(())) => {
                    let extra = health
                        .fix_hint
                        .as_deref()
                        .unwrap_or("press [Enter] to finish System-Wide EQ setup");
                    let _ = tx.send(SetupWorkerEvent::InfoComplete(format!(
                        "Physical output '{}' works! For System-Wide EQ: {}",
                        out_name, extra
                    )));
                }
                (_, Err(e)) => {
                    let _ = tx.send(SetupWorkerEvent::Error(format!(
                        "Audio output test could not open playback stream: {}",
                        e
                    )));
                }
            }
        });
    }

    /// Render the setup modal interface.
    pub fn render(&self, f: &mut Frame, area: Rect) {
        if !self.is_open {
            return;
        }

        let modal_w = 84.min(area.width.saturating_sub(4));
        let modal_h = 26.min(area.height.saturating_sub(2));

        let popup_area = Rect {
            x: area.x + (area.width.saturating_sub(modal_w)) / 2,
            y: area.y + (area.height.saturating_sub(modal_h)) / 2,
            width: modal_w,
            height: modal_h,
        };

        f.render_widget(Clear, popup_area);

        let title = if self.first_run_gate {
            " ORCHESTRIA FIRST-RUN SETUP & PRE-FLIGHT CHECK "
        } else {
            " SYSTEM SETUP & SOUND ENGINE HEALTH WIZARD "
        };

        let border_color = match self.phase {
            SetupPhase::Ready(_) => Color::Green,
            SetupPhase::RebootRequired(_) => Color::Yellow,
            SetupPhase::Failed(_) => Color::Red,
            _ => Color::Cyan,
        };

        let block = Block::default()
            .title(title)
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Double)
            .border_style(
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            );
        f.render_widget(block, popup_area);

        let inner = popup_area.inner(ratatui::layout::Margin {
            horizontal: 2,
            vertical: 1,
        });

        match &self.phase {
            SetupPhase::RebootRequired(msg) => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(8),
                        Constraint::Length(3),
                    ])
                    .split(inner);

                let hdr =
                    Paragraph::new(vec![
                    Line::from(Span::styled(
                        "SETUP COMPLETE — ONE-TIME RESTART REQUIRED",
                        Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "Your OS needs one quick restart to finish activating the audio device.",
                        Style::default().fg(Color::White),
                    )),
                ]);
                f.render_widget(hdr, chunks[0]);

                let body = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(format!("Details: {}", msg), Style::default().fg(Color::Cyan))),
                    Line::from(""),
                    Line::from(Span::styled(
                        "After restarting your computer, just launch `orchestria` and System-Wide EQ",
                        Style::default().fg(Color::Gray),
                    )),
                    Line::from(Span::styled(
                        "will activate automatically with nothing else to configure.",
                        Style::default().fg(Color::Gray),
                    )),
                ]);
                f.render_widget(body, chunks[1]);

                let footer = Paragraph::new(Line::from(vec![
                    Span::styled(
                        "[R / Enter] Restart Computer Now   ",
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        "[Q / Esc] Save & I'll Restart Later",
                        Style::default().fg(Color::White),
                    ),
                ]));
                f.render_widget(footer, chunks[2]);
                return;
            }
            SetupPhase::Ready(msg) => {
                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(3),
                        Constraint::Min(8),
                        Constraint::Length(3),
                    ])
                    .split(inner);

                let hdr = Paragraph::new(vec![
                    Line::from(Span::styled(
                        "ORCHESTRIA READY — ALL SYSTEMS GREEN",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    )),
                    Line::from(Span::styled(
                        "No restart required. System-Wide EQ is active across all apps.",
                        Style::default().fg(Color::White),
                    )),
                ]);
                f.render_widget(hdr, chunks[0]);

                let out_lbl = self
                    .audio_health
                    .physical_output_name
                    .as_deref()
                    .unwrap_or("Detected Hardware Output");
                let body = Paragraph::new(vec![
                    Line::from(""),
                    Line::from(Span::styled(
                        format!("  [x] Sound Engine    : {}", msg),
                        Style::default().fg(Color::Green),
                    )),
                    Line::from(Span::styled(
                        format!("  [x] Physical Output : {}", out_lbl),
                        Style::default().fg(Color::Green),
                    )),
                    Line::from(Span::styled(
                        format!(
                            "  [x] Media Tools     : yt-dlp={} • ffmpeg={}",
                            if self.ytdlp_info.is_installed {
                                "Ready"
                            } else {
                                "Optional"
                            },
                            if self.ffmpeg_info.is_installed {
                                "Ready"
                            } else {
                                "Optional"
                            }
                        ),
                        Style::default().fg(Color::Green),
                    )),
                ]);
                f.render_widget(body, chunks[1]);

                let footer = Paragraph::new(Line::from(vec![Span::styled(
                    "[Enter / Esc] Launch Orchestria Now",
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )]));
                f.render_widget(footer, chunks[2]);
                return;
            }
            _ => {}
        }

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Header tagline
                Constraint::Length(9), // Listening mode choice + output + helpers + restore
                Constraint::Length(4), // Progress / Status / A-B compare
                Constraint::Min(3),    // Action footer (calm by default; expert via [E])
            ])
            .split(inner);

        let header = Paragraph::new(vec![
            Line::from(Span::styled(
                "Tune your headphones across apps. Play and organize your music from the terminal.",
                Style::default().fg(Color::White).add_modifier(Modifier::BOLD),
            )),
            Line::from(Span::styled(
                "Pick how you want to start — switch modes or open [E] Expert controls anytime.",
                Style::default().fg(Color::DarkGray),
            )),
        ]);
        f.render_widget(header, chunks[0]);

        let ytdlp_status = if self.ytdlp_info.is_installed {
            Span::styled(
                format!(
                    "[INSTALLED] {}",
                    self.ytdlp_info.version.as_deref().unwrap_or("Active")
                ),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                "[OPTIONAL] Downloaded on setup/stream",
                Style::default().fg(Color::Yellow),
            )
        };

        let ffmpeg_status = if self.ffmpeg_info.is_installed {
            Span::styled(
                format!(
                    "[INSTALLED] {}",
                    self.ffmpeg_info.version.as_deref().unwrap_or("Active")
                ),
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                "[OPTIONAL] Checked on setup",
                Style::default().fg(Color::Cyan),
            )
        };

        let driver_status = if self.audio_health.needs_upgrade {
            Span::styled(
                format!(
                    "[UPGRADE] v{} -> v{} (Zero-Dot SHM)",
                    self.audio_health.driver_version.unwrap_or(1),
                    self.audio_health.expected_version
                ),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else if self.audio_health.driver_installed && self.audio_health.driver_loaded {
            #[cfg(target_os = "macos")]
            let msg = "[ACTIVE] Zero-Dot CoreAudio HAL v2";
            #[cfg(target_os = "windows")]
            let msg = "[ACTIVE] Windows Virtual Endpoint";
            #[cfg(target_os = "linux")]
            let msg = "[ACTIVE] PipeWire/PulseAudio User Sink";
            #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
            let msg = "[ACTIVE] Sound Engine Ready";
            Span::styled(
                msg,
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else if self.audio_health.driver_installed {
            Span::styled(
                "[PENDING] Installed — Waiting for OS Audio Refresh",
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            #[cfg(target_os = "linux")]
            let msg = if !self.audio_health.missing_system_packages.is_empty() {
                "[NEEDED FOR SYSTEM-WIDE] Missing pactl/parec tools"
            } else {
                "[NEEDED FOR SYSTEM-WIDE] Audio daemon unreachable"
            };
            #[cfg(target_os = "windows")]
            let msg = "[NEEDED FOR SYSTEM-WIDE] Guided VB-Cable Setup";
            #[cfg(not(any(target_os = "linux", target_os = "windows")))]
            let msg = "[NEEDED FOR SYSTEM-WIDE] 1-Click OS Bridge Install";
            Span::styled(
                msg,
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let tools_dir_str = ToolResolver::user_tools_dir().to_string_lossy().to_string();
        let app_only_sel = self.selected_mode == ListeningMode::AppOnly;
        let sys_wide_sel = self.selected_mode == ListeningMode::SystemWide;
        let compare_label = if self.level_matched_eq_on {
            format!(
                "Warm EQ ON (RMS-matched, Δ {:.2} dB)",
                self.last_compare_rms_delta_db
            )
        } else {
            "Flat Reference (press [C] to compare)".to_string()
        };

        let mut health_lines = vec![
            Line::from(vec![
                Span::styled(
                    if app_only_sel {
                        "▸ [1] App-Only Playback : "
                    } else {
                        "  [1] App-Only Playback : "
                    },
                    Style::default()
                        .fg(if app_only_sel {
                            Color::Cyan
                        } else {
                            Color::White
                        })
                        .add_modifier(if app_only_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                Span::styled(
                    "Player + EQ inside Orchestria (no driver/route changes)",
                    Style::default().fg(Color::Gray),
                ),
            ]),
            Line::from(vec![
                Span::styled(
                    if sys_wide_sel {
                        "▸ [2] System-Wide Tuning: "
                    } else {
                        "  [2] System-Wide Tuning: "
                    },
                    Style::default()
                        .fg(if sys_wide_sel {
                            Color::Green
                        } else {
                            Color::White
                        })
                        .add_modifier(if sys_wide_sel {
                            Modifier::BOLD
                        } else {
                            Modifier::empty()
                        }),
                ),
                driver_status,
            ]),
            Line::from(vec![
                Span::styled("  Output   : ", Style::default().fg(Color::White)),
                Span::styled(
                    self.audio_health
                        .physical_output_name
                        .as_deref()
                        .unwrap_or("Auto-Detected Output"),
                    Style::default().fg(Color::Cyan),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Helpers  : ", Style::default().fg(Color::White)),
                Span::raw("yt-dlp "),
                ytdlp_status,
                Span::raw(" · ffmpeg "),
                ffmpeg_status,
            ]),
            Line::from(vec![
                Span::styled("  Compare  : ", Style::default().fg(Color::White)),
                Span::styled(
                    compare_label,
                    Style::default().fg(if self.level_matched_eq_on {
                        Color::Green
                    } else {
                        Color::Gray
                    }),
                ),
            ]),
            Line::from(vec![
                Span::styled("  Restore  : ", Style::default().fg(Color::White)),
                Span::styled(
                    "[O] Restore original output · [X] / [Q] in app · `orchestria doctor --fix`",
                    Style::default().fg(Color::Yellow),
                ),
            ]),
        ];
        if self.expert_expanded {
            health_lines.push(Line::from(vec![
                Span::styled("  ToolsDir : ", Style::default().fg(Color::DarkGray)),
                Span::styled(tools_dir_str, Style::default().fg(Color::DarkGray)),
            ]));
        } else if !self.audio_health.driver_installed {
            if let Some(ref hint) = self.audio_health.fix_hint {
                health_lines.push(Line::from(vec![
                    Span::styled("  Fix Hint : ", Style::default().fg(Color::Yellow)),
                    Span::styled(hint.as_str(), Style::default().fg(Color::Yellow)),
                ]));
            }
        }
        let health_p = Paragraph::new(health_lines);
        f.render_widget(health_p, chunks[1]);

        if self.is_downloading {
            let spin = SPINNER_FRAMES[self.spinner_idx % SPINNER_FRAMES.len()];
            let gauge = Gauge::default()
                .block(
                    Block::default()
                        .borders(Borders::ALL)
                        .title(format!(" {} {} ", spin, self.download_tool)),
                )
                .gauge_style(Style::default().fg(Color::Magenta))
                .percent(self.download_progress_pct)
                .label(format!(
                    "{}% - {}",
                    self.download_progress_pct, self.download_status
                ));
            f.render_widget(gauge, chunks[2]);
        } else if let SetupPhase::Failed(err) = &self.phase {
            let err_p = Paragraph::new(vec![
                Line::from(Span::styled(
                    format!("Error: {}", err),
                    Style::default().fg(Color::Red),
                )),
                Line::from(Span::styled(
                    "Press [Enter] to retry, [1] for App-Only Playback, or [O] to restore sound.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(err_p, chunks[2]);
        } else if !self.download_status.is_empty() {
            let note = Paragraph::new(vec![
                Line::from(Span::styled(
                    self.download_status.as_str(),
                    Style::default().fg(Color::Green),
                )),
                Line::from(Span::styled(
                    "In EQ workspace press [B] to bypass/compare processing anytime.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(note, chunks[2]);
        } else {
            let next_step = if app_only_sel {
                "Press [Enter] to start App-Only Playback (no system routing changes)."
            } else {
                "Press [Enter] to configure System-Wide Tuning & helpers, or [1] for App-Only."
            };
            let note = Paragraph::new(vec![
                Line::from(Span::styled(next_step, Style::default().fg(Color::Gray))),
                Line::from(Span::styled(
                    "A/B comparison is RMS level-matched so louder volume never skews your choice.",
                    Style::default().fg(Color::DarkGray),
                )),
            ]);
            f.render_widget(note, chunks[2]);
        }

        let footer_lines = if self.expert_expanded {
            vec![
                Line::from(vec![
                    Span::styled("[1] App-Only  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[2] System-Wide  ", Style::default().fg(Color::Green)),
                    Span::styled("[Enter] Continue  ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                    Span::styled("[C] Compare  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[O] Restore  ", Style::default().fg(Color::Yellow)),
                    Span::styled("[E] Hide Expert", Style::default().fg(Color::White)),
                ]),
                Line::from(vec![
                    Span::styled("[I] Install Driver  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[X] Uninstall  ", Style::default().fg(Color::Red)),
                    Span::styled("[T] Test Audio  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[U] Update  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[R] Rescan  ", Style::default().fg(Color::White)),
                    Span::styled("[Esc] Close", Style::default().fg(Color::DarkGray)),
                ]),
            ]
        } else {
            vec![
                Line::from(""),
                Line::from(vec![
                    Span::styled("[1] App-Only  ", Style::default().fg(Color::Cyan)),
                    Span::styled("[2] System-Wide  ", Style::default().fg(Color::Green)),
                    Span::styled("[Enter] Continue  ", Style::default().fg(Color::Green).add_modifier(Modifier::BOLD)),
                    Span::styled("[C] Compare  ", Style::default().fg(Color::Magenta)),
                    Span::styled("[O] Restore  ", Style::default().fg(Color::Yellow)),
                    Span::styled("[E] Expert  ", Style::default().fg(Color::White)),
                    Span::styled("[Esc] Close", Style::default().fg(Color::DarkGray)),
                ]),
            ]
        };
        let footer = Paragraph::new(footer_lines);
        f.render_widget(footer, chunks[3]);
    }
}

/// Computes a safe linear gain multiplier that matches `processed_rms` to `reference_rms`.
/// Clamped to `±12 dB` (`[0.25, 4.0]`) and returns `1.0` for silent or non-finite inputs.
pub fn compute_level_match_gain(reference_rms: f32, processed_rms: f32) -> f32 {
    if !reference_rms.is_finite()
        || !processed_rms.is_finite()
        || reference_rms <= 1e-6
        || processed_rms <= 1e-6
    {
        return 1.0;
    }
    (reference_rms / processed_rms).clamp(0.25, 4.0)
}

fn buffer_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| (s as f64) * (s as f64)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Builds a gentle flat reference tone and an RMS level-matched warm EQ variant
/// (+3.0 dB low shelf @ 120 Hz, +2.0 dB peaking @ 3.5 kHz) for unbiased onboarding A/B comparison.
/// Returns `(flat_reference, eq_matched, residual_rms_delta_db)`.
pub fn build_level_matched_comparison_pair(
    sample_rate: u32,
    duration_secs: f32,
) -> (Vec<f32>, Vec<f32>, f32) {
    use crate::dsp::biquad::{BiquadFilter, BiquadFilterType, FastSosFilter};

    let sr = sample_rate.max(8_000) as f32;
    let total = (sr * duration_secs.max(0.05)) as usize;
    let mut flat = Vec::with_capacity(total);
    let mut stereo = Vec::with_capacity(total);

    let bass = BiquadFilter::new(BiquadFilterType::LowShelf, 120.0, 3.0, 0.707, sr);
    let pres = BiquadFilter::new(BiquadFilterType::Peaking, 3_500.0, 2.0, 1.2, sr);
    let mut sos = FastSosFilter::new();
    sos.update_filters(&[bass, pres]);

    let fade_len = (sr * 0.02).max(1.0);
    for i in 0..total {
        let t = i as f32 / sr;
        let env_in = (i as f32 / fade_len).min(1.0);
        let env_out = ((total.saturating_sub(i)) as f32 / fade_len).min(1.0);
        // Gentle chord-like harmonic mix (-18 dBFS nominal) exercising bass, mids & presence.
        let s = (0.45 * (std::f32::consts::TAU * 110.0 * t).sin()
            + 0.30 * (std::f32::consts::TAU * 440.0 * t).sin()
            + 0.25 * (std::f32::consts::TAU * 3_500.0 * t).sin())
            * 0.14
            * env_in
            * env_out;
        flat.push(s);
        stereo.push([s, s]);
    }

    sos.process(&mut stereo);
    let mut eq: Vec<f32> = stereo.into_iter().map(|f| f[0]).collect();

    let flat_rms = buffer_rms(&flat);
    let eq_rms = buffer_rms(&eq);
    let gain = compute_level_match_gain(flat_rms, eq_rms);
    for sample in &mut eq {
        *sample = (*sample * gain).clamp(-0.98, 0.98);
    }
    let matched_rms = buffer_rms(&eq);
    let delta_db = if flat_rms > 1e-6 && matched_rms > 1e-6 {
        20.0 * (matched_rms / flat_rms).log10()
    } else {
        0.0
    };
    (flat, eq, delta_db)
}

fn play_mono_preview_buffer(samples: &[f32], sample_rate: u32) -> Result<(), String> {
    if cfg!(test)
        || std::env::var_os("CI").is_some()
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        return Ok(());
    }
    let buf = samples.to_vec();
    std::thread::spawn(move || {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
        let host = cpal::default_host();
        let Some(device) = host.default_output_device() else {
            return;
        };
        let Ok(supported) = device.default_output_config() else {
            return;
        };
        let format = supported.sample_format();
        let out_sr = supported.sample_rate().0 as f32;
        let channels = (supported.channels() as usize).max(1);
        let config: cpal::StreamConfig = supported.into();
        let src_sr = sample_rate.max(8_000) as f32;
        let ratio = src_sr / out_sr.max(1.0);
        let mut pos = 0.0f32;
        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _| {
                    for frame in data.chunks_mut(channels) {
                        let idx = pos as usize;
                        let s = buf.get(idx).copied().unwrap_or(0.0);
                        pos += ratio;
                        for out in frame.iter_mut() {
                            *out = s;
                        }
                    }
                },
                |_err| {},
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    for frame in data.chunks_mut(channels) {
                        let idx = pos as usize;
                        let s = (buf.get(idx).copied().unwrap_or(0.0) * i16::MAX as f32) as i16;
                        pos += ratio;
                        for out in frame.iter_mut() {
                            *out = s;
                        }
                    }
                },
                |_err| {},
                None,
            ),
            _ => return,
        };
        if let Ok(s) = stream {
            if s.play().is_ok() {
                std::thread::sleep(std::time::Duration::from_millis(340));
            }
        }
    });
    Ok(())
}

/// Plays a brief, gentle two-note chime (440 Hz -> 660 Hz at -18 dBFS) on a physical output device
/// to verify audio hardware is unmuted and live. Handles F32, I16, and U16 sample formats cleanly
/// and skips actual playback in tests/CI.
fn play_gentle_verification_chime() -> Result<(), String> {
    if cfg!(test)
        || std::env::var_os("CI").is_some()
        || std::env::var_os("GITHUB_ACTIONS").is_some()
    {
        return Ok(());
    }
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();

    #[cfg(target_os = "linux")]
    let device = {
        crate::driver::linux::ensure_valid_default_sink_before_open();
        host.default_output_device()
            .ok_or_else(|| "No default audio output device found.".to_string())?
    };

    #[cfg(not(target_os = "linux"))]
    let device = {
        let default_dev = host.default_output_device();
        let default_is_virtual = default_dev
            .as_ref()
            .and_then(|d| d.name().ok())
            .map(|n| crate::driver::is_virtual_audio_device_name(&n))
            .unwrap_or(false);
        if default_is_virtual {
            host.output_devices()
                .ok()
                .and_then(|mut iter| {
                    iter.find(|d| {
                        d.name()
                            .map(|n| !crate::driver::is_virtual_audio_device_name(&n))
                            .unwrap_or(false)
                    })
                })
                .or(default_dev)
                .ok_or_else(|| "No physical audio output device found.".to_string())?
        } else {
            default_dev.ok_or_else(|| "No default audio output device found.".to_string())?
        }
    };

    let supported = device
        .default_output_config()
        .map_err(|e| format!("Could not query default output config: {}", e))?;
    let sample_format = supported.sample_format();
    let sample_rate = supported.sample_rate().0 as f32;
    let channels = (supported.channels() as usize).max(1);
    let config: cpal::StreamConfig = supported.into();

    let total_frames = (sample_rate * 0.36) as usize;
    let half_frames = total_frames / 2;

    let synth_sample = move |frame_idx: usize| -> f32 {
        if frame_idx < total_frames {
            let freq = if frame_idx < half_frames {
                440.0
            } else {
                660.0
            };
            let local = if frame_idx < half_frames {
                frame_idx
            } else {
                frame_idx - half_frames
            };
            let env_in = (local as f32 / (sample_rate * 0.015)).min(1.0);
            let env_out =
                ((half_frames.saturating_sub(local)) as f32 / (sample_rate * 0.03)).min(1.0);
            let phase = 2.0 * std::f32::consts::PI * freq * (frame_idx as f32) / sample_rate;
            phase.sin() * 0.12 * env_in * env_out
        } else {
            0.0
        }
    };

    let mut frame_idx = 0usize;
    let stream = match sample_format {
        cpal::SampleFormat::F32 => device.build_output_stream(
            &config,
            move |data: &mut [f32], _| {
                for frame in data.chunks_mut(channels) {
                    let s = synth_sample(frame_idx);
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        cpal::SampleFormat::I16 => device.build_output_stream(
            &config,
            move |data: &mut [i16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = (synth_sample(frame_idx) * i16::MAX as f32) as i16;
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        cpal::SampleFormat::U16 => device.build_output_stream(
            &config,
            move |data: &mut [u16], _| {
                for frame in data.chunks_mut(channels) {
                    let s = ((synth_sample(frame_idx) * 0.5 + 0.5) * u16::MAX as f32) as u16;
                    frame_idx = frame_idx.saturating_add(1);
                    for out in frame.iter_mut() {
                        *out = s;
                    }
                }
            },
            |_err| {},
            None,
        ),
        other => {
            return Err(format!(
                "Unsupported sample format {:?} on output device.",
                other
            ));
        }
    }
    .map_err(|e| format!("Failed to build verification output stream: {}", e))?;

    stream
        .play()
        .map_err(|e| format!("Failed to start verification audio stream: {}", e))?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    drop(stream);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_setup_modal_creation_and_toggle() {
        let mut modal = SetupModalState::new();
        assert!(!modal.is_open);

        modal.open();
        assert!(modal.is_open);

        modal.handle_key(KeyCode::Esc);
        assert!(!modal.is_open);
    }

    #[test]
    fn test_setup_modal_rescan_key() {
        let mut modal = SetupModalState::new();
        modal.open();
        let action = modal.handle_key(KeyCode::Char('r'));
        match action {
            SetupModalAction::StatusUpdate(msg) => {
                assert!(msg.contains("Refreshed"));
            }
            _ => panic!("Expected StatusUpdate"),
        }
    }

    #[test]
    fn test_setup_modal_update_key() {
        let mut modal = SetupModalState::new();
        modal.open();
        let action = modal.handle_key(KeyCode::Char('u'));
        match action {
            SetupModalAction::StatusUpdate(msg) => {
                assert!(msg.contains("self-update"));
            }
            _ => panic!("Expected StatusUpdate"),
        }
    }

    #[test]
    fn test_setup_persistence_roundtrip_and_reboot_phase() {
        let path =
            std::env::temp_dir().join(format!("orchestria-setup-test-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let p = SetupPersistence {
            completed_driver_version: 2,
            limited_mode_accepted: false,
            pending_reboot_verification: true,
            preferred_mode: Some(ListeningMode::SystemWide),
        };
        p.save_to_path(&path).expect("save setup_state");
        let loaded = SetupPersistence::load_from_path(&path);
        assert_eq!(loaded, p);
        let _ = std::fs::remove_file(&path);

        // Legacy JSON without `preferred_mode` must still deserialize cleanly.
        let legacy: SetupPersistence = serde_json::from_str(
            r#"{"completed_driver_version":2,"limited_mode_accepted":true,"pending_reboot_verification":false}"#,
        )
        .expect("legacy setup_state deserializes");
        assert_eq!(legacy.preferred_mode, None);
        assert!(legacy.limited_mode_accepted);

        let mut modal = SetupModalState::new();
        modal.open();
        modal.phase = SetupPhase::RebootRequired("Windows 3010".to_string());
        assert_eq!(
            modal.handle_key(KeyCode::Char('r')),
            SetupModalAction::TriggerOsReboot
        );
    }

    #[test]
    fn test_setup_modal_update_wires_worker_rx_and_audio_self_test_works() {
        let mut modal = SetupModalState::new();
        modal.open();
        let action = modal.handle_key(KeyCode::Char('u'));
        assert!(matches!(action, SetupModalAction::StatusUpdate(_)));
        assert!(
            modal.worker_rx.is_some(),
            "Self-update must wire worker_rx so the modal never hangs"
        );

        let mut modal2 = SetupModalState::new();
        modal2.open();
        let test_action = modal2.handle_key(KeyCode::Char('t'));
        assert!(matches!(test_action, SetupModalAction::StatusUpdate(_)));
        assert!(modal2.worker_rx.is_some());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_linux_readiness_checks_driver_installed_flag() {
        let missing = SystemAudioHealth {
            driver_installed: false,
            driver_loaded: false,
            driver_version: None,
            expected_version: 2,
            needs_upgrade: false,
            zero_dot_shm_ready: false,
            physical_output_name: None,
            default_output_name: None,
            missing_system_packages: vec!["pactl".to_string(), "parec".to_string()],
            fix_hint: Some("sudo apt install pipewire-pulse pulseaudio-utils".to_string()),
            audio_server_name: None,
        };
        assert!(!SetupModalState::is_system_wide_ready(&missing));

        let mut ready = missing;
        ready.driver_installed = true;
        assert!(SetupModalState::is_system_wide_ready(&ready));
    }

    #[test]
    fn setup_needs_action_detects_missing_ffmpeg() {
        let mut modal = SetupModalState::new();
        modal.audio_health.driver_installed = true;
        modal.audio_health.driver_loaded = true;
        modal.audio_health.needs_upgrade = false;
        modal.ytdlp_info.is_installed = true;
        modal.ffmpeg_info.is_installed = false;
        assert!(modal.setup_needs_action());

        modal.ffmpeg_info.is_installed = true;
        assert!(!modal.setup_needs_action());
    }

    #[test]
    fn onboarding_mode_choice_expert_toggle_and_restore_route() {
        let mut modal = SetupModalState::new();
        modal.open_first_run_gate();
        assert!(!modal.expert_expanded);
        assert_eq!(modal.selected_mode, ListeningMode::SystemWide);

        let _ = modal.handle_key(KeyCode::Char('1'));
        assert_eq!(modal.selected_mode, ListeningMode::AppOnly);

        let _ = modal.handle_key(KeyCode::Char('2'));
        assert_eq!(modal.selected_mode, ListeningMode::SystemWide);

        let _ = modal.handle_key(KeyCode::Char('e'));
        assert!(modal.expert_expanded);
        let _ = modal.handle_key(KeyCode::Char('e'));
        assert!(!modal.expert_expanded);

        assert_eq!(
            modal.handle_key(KeyCode::Char('o')),
            SetupModalAction::RestoreOriginalRoute
        );
    }

    #[test]
    fn onboarding_level_matched_comparison_matches_rms_within_0_1_db() {
        let (_flat, _eq, delta_db) = build_level_matched_comparison_pair(48_000, 0.30);
        assert!(
            delta_db.abs() < 0.1,
            "Expected RMS level match within 0.1 dB, got {:.4} dB",
            delta_db
        );
        assert_eq!(compute_level_match_gain(0.0, 0.5), 1.0);
        assert_eq!(compute_level_match_gain(f32::NAN, 0.5), 1.0);

        let mut modal = SetupModalState::new();
        modal.open();
        let action = modal.handle_key(KeyCode::Char('c'));
        assert!(matches!(action, SetupModalAction::StatusUpdate(_)));
        assert!(modal.level_matched_eq_on);
        assert!(modal.last_compare_rms_delta_db.abs() < 0.1);
    }
}
