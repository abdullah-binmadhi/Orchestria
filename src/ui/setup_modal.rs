//! Guided First-Run Onboarding Gate & System Setup / Dependency Health Wizard.
//!
//! Guides users through complete one-click setup across macOS (Touch ID / Password),
//! Windows (UAC / Windows Hello + 3010 reboot detection), and Linux (zero-prompt PipeWire/PulseAudio).

mod persistence;
mod preview;
mod render;
mod worker;

pub use persistence::SetupPersistence;
pub use preview::{build_level_matched_comparison_pair, compute_level_match_gain};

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
                KeyCode::Char('c') | KeyCode::Char('C') => self.toggle_level_matched_comparison(),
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
