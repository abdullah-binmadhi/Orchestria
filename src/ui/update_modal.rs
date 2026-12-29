//! Dedicated In-App Auto-Update & Plain-English "What's New & Fixed" Popup Modal.
//!
//! Inspired by Phaenna's update architecture and custom-built for Orchestria:
//! 1. **Available**: Shows version diff + plain-English "What's New & Fixed" highlights.
//! 2. **Downloading**: Live progress gauge, transfer speed/ETA, and release highlights.
//! 3. **ReadyToRestart**: Confirms verified upgrade + instant/auto relaunch when idle.
//! 4. **PostUpdateWelcome**: One-time "Orchestria Just Got Better!" popup after any update.
//! 5. **Idle / Update Info**: Always-accessible `Ctrl+U` / clickable header view with install
//!    channel, Auto-Update Mode toggle (`Auto-Install` / `Notify Me` / `Off`), Check Now, & Rollback.
//!
//! Strictly uses Orchestria's transparent colored-text style (zero colored background fills).

mod input;
mod render;
mod worker;

use crate::harvest::updater::{
    self, AutoUpdateMode, UpdateInfo, UpdatePhase, UpdateStateMachine, UPDATE_REPO,
};
use crate::ui::theme::ThemePalette;
use crossterm::event::{KeyCode, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
use ratatui::{
    layout::{Alignment, Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Clear, Gauge, Paragraph, Wrap},
    Frame,
};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

/// Current visual state of the Auto-Update & "What's New" popup modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateModalMode {
    Hidden,
    /// Manual "Updates & What's New" view when up-to-date or checking.
    Idle {
        checking: bool,
        status_note: Option<String>,
    },
    Available(UpdateInfo),
    Downloading {
        info: UpdateInfo,
        pct: u16,
        status: String,
        background: bool,
    },
    ReadyToRestart {
        info: UpdateInfo,
        auto_relaunching: bool,
    },
    PostUpdateWelcome {
        version_label: String,
        notes: Vec<String>,
    },
    Failed {
        info: Option<UpdateInfo>,
        error: String,
    },
}

/// Events sent from background update check/download worker tasks to the TUI thread.
#[derive(Debug, Clone)]
pub enum UpdateWorkerEvent {
    CheckComplete(Result<Option<UpdateInfo>, String>),
    DownloadProgress {
        pct: u16,
        status: String,
    },
    DownloadComplete(UpdateInfo),
    DownloadFailed {
        info: Option<UpdateInfo>,
        error: String,
    },
}

/// Actions returned by `UpdateModalState` to `App`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateModalAction {
    None,
    Close,
    StatusUpdate(String),
    RestartIntoNewBinary,
}

/// Clickable hitboxes recorded during `render()` for full mouse interaction.
#[derive(Debug, Clone, Copy, Default)]
pub struct UpdateModalHitboxes {
    pub modal_area: Rect,
    pub tab_whats_new: Rect,
    pub tab_controls: Rect,
    pub btn_primary: Rect,
    pub btn_secondary: Rect,
    pub btn_tertiary: Rect,
    pub btn_mode_cycle: Rect,
    pub btn_rollback: Rect,
    pub btn_check_now: Rect,
}

/// State machine for background rolling update checks, auto-install, downloads, and popups.
pub struct UpdateModalState {
    pub mode: UpdateModalMode,
    /// Active tab inside the modal: 0 = What's New, 1 = Update Info & Controls.
    pub active_tab: usize,
    /// Vertical scroll offset for release notes.
    pub scroll: u16,
    /// User's persisted preference (`AutoInstall` by default, or `Notify` / `Disabled`).
    pub auto_update_mode: AutoUpdateMode,
    /// Queued update waiting for the user to finish typing or close another modal.
    pub pending_update: Option<UpdateInfo>,
    /// Queued post-update welcome waiting for the Startup Mode modal to close.
    pub pending_welcome: Option<(String, Vec<String>)>,
    /// Build identifier dismissed with `[Esc] Remind Me Later` during the current session.
    pub dismissed_version: Option<String>,
    /// True when the user explicitly pressed `Ctrl+U`, clicked Updates, or ran `:update`.
    pub manual_check_in_flight: bool,
    /// Armed countdown for hands-free relaunch once an Auto-Install finishes while idle.
    pub auto_relaunch_at: Option<Instant>,
    /// True when an Auto-Install completed while audio/downloads/typing were active.
    pub deferred_auto_relaunch: bool,
    /// Shared CLI/TUI update & rollback state machine.
    pub machine: UpdateStateMachine,
    pub cancel_signal: Arc<AtomicBool>,
    pub hitboxes: UpdateModalHitboxes,
    worker_rx: Option<mpsc::Receiver<UpdateWorkerEvent>>,
}

impl Default for UpdateModalState {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateModalState {
    pub fn new() -> Self {
        let machine = UpdateStateMachine::new();
        let cancel_signal = Arc::clone(&machine.cancel_signal);
        Self {
            mode: UpdateModalMode::Hidden,
            active_tab: 0,
            scroll: 0,
            auto_update_mode: updater::load_auto_update_mode(),
            pending_update: None,
            pending_welcome: None,
            dismissed_version: None,
            manual_check_in_flight: false,
            auto_relaunch_at: None,
            deferred_auto_relaunch: false,
            machine,
            cancel_signal,
            hitboxes: UpdateModalHitboxes::default(),
            worker_rx: None,
        }
    }

    /// True when the modal should be drawn on screen and intercept input.
    pub fn is_visible(&self) -> bool {
        match &self.mode {
            UpdateModalMode::Hidden => false,
            UpdateModalMode::Downloading { background, .. } => !*background,
            _ => true,
        }
    }

    /// True when an update is available, downloading in background, or ready to restart.
    pub fn has_pending_badge(&self) -> bool {
        self.pending_update.is_some()
            || self.deferred_auto_relaunch
            || matches!(
                self.mode,
                UpdateModalMode::Available(_)
                    | UpdateModalMode::ReadyToRestart { .. }
                    | UpdateModalMode::Downloading {
                        background: true,
                        ..
                    }
            )
    }

    /// Header badge label reflecting current update state.
    pub fn header_badge_label(&self) -> String {
        match &self.mode {
            UpdateModalMode::Downloading {
                pct,
                background: true,
                ..
            } => format!("[↓ Updating {}%]", pct),
            UpdateModalMode::ReadyToRestart { .. } => "[↑ Restart Ready]".to_string(),
            _ if self.deferred_auto_relaunch => "[↑ Restart Ready]".to_string(),
            _ if self.has_pending_badge() => "[↑ Update Ready]".to_string(),
            _ => "[Updates]".to_string(),
        }
    }

    /// Queues the Post-Update "What's New & Fixed" welcome popup so it opens cleanly once
    /// the Startup Mode modal closes (no overlapping modals).
    pub fn queue_post_update_welcome(&mut self, version_label: String, notes: Vec<String>) {
        self.pending_welcome = Some((version_label, notes));
    }

    /// Opens the Post-Update "What's New & Fixed" welcome popup immediately.
    pub fn open_post_update_welcome(&mut self, version_label: String, notes: Vec<String>) {
        self.active_tab = 0;
        self.scroll = 0;
        self.mode = UpdateModalMode::PostUpdateWelcome {
            version_label,
            notes,
        };
    }

    /// Opens any queued update, brings a background download to foreground, or opens the
    /// interactive Updates & What's New modal and triggers an immediate GitHub check.
    pub fn open_or_check_now(&mut self) -> UpdateModalAction {
        self.scroll = 0;
        if let Some(info) = self.pending_update.take() {
            self.active_tab = 0;
            self.mode = UpdateModalMode::Available(info);
            return UpdateModalAction::None;
        }
        if let UpdateModalMode::Downloading {
            info,
            pct,
            status,
            background: true,
        } = &self.mode
        {
            self.mode = UpdateModalMode::Downloading {
                info: info.clone(),
                pct: *pct,
                status: status.clone(),
                background: false,
            };
            return UpdateModalAction::None;
        }
        if matches!(self.mode, UpdateModalMode::ReadyToRestart { .. }) {
            return UpdateModalAction::None;
        }
        self.manual_check_in_flight = true;
        let tr = self.machine.begin_check();
        self.mode = UpdateModalMode::Idle {
            checking: true,
            status_note: Some(tr.user_message),
        };
        self.spawn_update_check(0);
        UpdateModalAction::StatusUpdate(
            "Checking GitHub for the latest Orchestria update...".to_string(),
        )
    }

    /// Cycles Auto-Update Mode (`Auto-Install` -> `Notify Me` -> `Off`) and persists it.
    pub fn cycle_auto_update_mode(&mut self) -> UpdateModalAction {
        self.auto_update_mode = self.auto_update_mode.next();
        updater::save_auto_update_mode(self.auto_update_mode);
        UpdateModalAction::StatusUpdate(format!(
            "Auto-Update Mode set to: {} ({})",
            self.auto_update_mode.label(),
            self.auto_update_mode.description()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harvest::updater::InstallChannel;
    use crossterm::event::KeyModifiers;

    fn sample_info() -> UpdateInfo {
        UpdateInfo {
            current_version: "0.2.0".to_string(),
            latest_version: "v0.2.0-rolling".to_string(),
            has_update: true,
            download_url: "https://example.com/orchestria.tar.gz".to_string(),
            release_name: "Rolling".to_string(),
            release_notes: String::new(),
            remote_sha: Some("abcdef1234567890".to_string()),
            simple_notes: vec!["[NEW] Cleaner sound.".to_string()],
            is_homebrew: false,
            install_channel: InstallChannel::Standalone,
            driver_version: Some(2),
        }
    }

    #[test]
    fn test_update_modal_available_and_snooze() {
        let mut modal = UpdateModalState::new();
        let info = sample_info();

        modal.mode = UpdateModalMode::Available(info.clone());
        assert!(modal.is_visible());
        assert!(modal.has_pending_badge());

        // Snooze with Esc hides modal while keeping pending_update badge alive
        let act = modal.handle_key(KeyCode::Esc.into());
        assert!(!modal.is_visible());
        assert!(modal.has_pending_badge());
        assert!(matches!(act, UpdateModalAction::StatusUpdate(_)));

        // Re-opening via Ctrl+U restores Available modal immediately
        let act2 = modal.open_or_check_now();
        assert_eq!(act2, UpdateModalAction::None);
        assert_eq!(modal.mode, UpdateModalMode::Available(info));
    }

    #[test]
    fn test_post_update_welcome_queued_until_blocking_modal_closes() {
        let mut modal = UpdateModalState::new();
        modal.queue_post_update_welcome(
            "0.2.0 (43d0389)".to_string(),
            vec!["[NEW] Faster sound engine.".to_string()],
        );
        // While Startup Mode modal is open, welcome stays queued
        let _ = modal.poll_worker(false, true, false);
        assert!(!modal.is_visible());

        // Once blocking modal closes, welcome pops cleanly
        let _ = modal.poll_worker(false, false, false);
        assert!(matches!(
            modal.mode,
            UpdateModalMode::PostUpdateWelcome { .. }
        ));
        assert!(modal.is_visible());

        let act = modal.handle_key(KeyCode::Enter.into());
        assert_eq!(act, UpdateModalAction::Close);
        assert!(!modal.is_visible());
    }

    #[test]
    fn test_tab_switch_and_mouse_scroll() {
        let mut modal = UpdateModalState::new();
        modal.mode = UpdateModalMode::Idle {
            checking: false,
            status_note: None,
        };
        assert_eq!(modal.active_tab, 0);
        modal.handle_key(KeyCode::Tab.into());
        assert_eq!(modal.active_tab, 1);

        modal.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 10,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(modal.scroll, 2);
        modal.handle_mouse(MouseEvent {
            kind: MouseEventKind::ScrollUp,
            column: 10,
            row: 10,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(modal.scroll, 0);
    }

    #[test]
    fn test_busy_deferral_promotes_when_idle() {
        let mut modal = UpdateModalState::new();
        modal.deferred_auto_relaunch = true;
        modal.mode = UpdateModalMode::ReadyToRestart {
            info: sample_info(),
            auto_relaunching: false,
        };
        // Still busy -> stays deferred
        let _ = modal.poll_worker(false, false, true);
        assert!(modal.deferred_auto_relaunch);
        assert!(modal.auto_relaunch_at.is_none());

        // Idle -> arms auto-relaunch countdown
        let _ = modal.poll_worker(false, false, false);
        assert!(!modal.deferred_auto_relaunch);
        assert!(modal.auto_relaunch_at.is_some());
    }

    #[test]
    fn test_cli_and_modal_share_failure_cancellation_and_rollback_behavior() {
        // 1. Cancellation parity
        let mut modal = UpdateModalState::new();
        let mut cli = UpdateStateMachine::new();
        let info = sample_info();

        let _ = modal.start_update_install(info.clone(), false);
        let _ = cli.begin_install(info.clone(), false).unwrap();

        let modal_cancel_act = modal.handle_key(KeyCode::Esc.into());
        let cli_cancel_tr = cli.cancel();
        assert!(modal
            .cancel_signal
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(cli.is_cancelled());
        assert_eq!(modal.machine.phase, cli.phase);
        assert_eq!(
            modal_cancel_act,
            UpdateModalAction::StatusUpdate(cli_cancel_tr.user_message)
        );

        // 2. Rollback failure parity
        let rb_err = Err("No previous Orchestria backup found".to_string());
        let modal_rb_err = modal.apply_rollback_result(rb_err.clone());
        let cli_rb_err = cli.on_rollback_result(rb_err);
        assert_eq!(modal.machine.phase, cli.phase);
        assert_eq!(
            modal_rb_err,
            UpdateModalAction::StatusUpdate(cli_rb_err.user_message)
        );

        // 3. Rollback success parity
        let rb_ok = Ok(std::path::PathBuf::from("/usr/local/bin/orchestria"));
        let modal_rb_ok = modal.apply_rollback_result(rb_ok.clone());
        let cli_rb_ok = cli.on_rollback_result(rb_ok);
        assert_eq!(modal.machine.phase, cli.phase);
        assert_eq!(modal_rb_ok, UpdateModalAction::RestartIntoNewBinary);
        assert!(matches!(cli_rb_ok.phase, UpdatePhase::RolledBack { .. }));
    }
}
