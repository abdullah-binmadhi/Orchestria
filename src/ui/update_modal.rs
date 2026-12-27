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

    /// Spawns an asynchronous GitHub release check after `delay_ms`.
    pub fn spawn_update_check(&mut self, delay_ms: u64) {
        if matches!(self.mode, UpdateModalMode::Downloading { .. }) {
            return;
        }
        if !self.manual_check_in_flight && self.auto_update_mode == AutoUpdateMode::Disabled {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if delay_ms > 0 {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                }
                let res = updater::check_latest_release(UPDATE_REPO).await;
                let _ = tx.send(UpdateWorkerEvent::CheckComplete(res));
            });
        }
    }

    /// Starts downloading & installing `info` (either foreground modal or quiet background)
    /// through the shared [`UpdateStateMachine`].
    pub fn start_update_install(
        &mut self,
        info: UpdateInfo,
        background: bool,
    ) -> UpdateModalAction {
        self.auto_relaunch_at = None;
        self.deferred_auto_relaunch = false;
        let (cancel, tr) = match self.machine.begin_install(info.clone(), background) {
            Ok(started) => started,
            Err(rejected) => {
                return UpdateModalAction::StatusUpdate(rejected.user_message);
            }
        };
        let (tx, rx) = mpsc::channel();
        self.worker_rx = Some(rx);

        let initial_status = tr.user_message;

        self.mode = UpdateModalMode::Downloading {
            info: info.clone(),
            pct: 5,
            status: initial_status.clone(),
            background,
        };

        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if info.is_homebrew {
                    let _ = tx.send(UpdateWorkerEvent::DownloadProgress {
                        pct: 35,
                        status: "Running `brew upgrade orchestria`...".to_string(),
                    });
                    let out = Command::new("brew")
                        .args(["upgrade", "orchestria"])
                        .output();
                    match out {
                        Ok(o) if o.status.success() => {
                            updater::record_pending_post_update_welcome(&info);
                            let _ = tx.send(UpdateWorkerEvent::DownloadComplete(info));
                        }
                        Ok(o) => {
                            let stderr = String::from_utf8_lossy(&o.stderr).trim().to_string();
                            let _ = tx.send(UpdateWorkerEvent::DownloadFailed {
                                info: Some(info),
                                error: if stderr.is_empty() {
                                    "Homebrew upgrade returned non-zero status.".to_string()
                                } else {
                                    stderr
                                },
                            });
                        }
                        Err(e) => {
                            let _ = tx.send(UpdateWorkerEvent::DownloadFailed {
                                info: Some(info),
                                error: format!("Failed to invoke brew: {}", e),
                            });
                        }
                    }
                    return;
                }

                let tx_prog = tx.clone();
                let info_for_install = info.clone();
                let started_at = Instant::now();
                let res = updater::apply_self_update_with_info(
                    &info_for_install,
                    move |downloaded, total| {
                        let pct = match total {
                            Some(t) if t > 0 => {
                                ((downloaded.saturating_mul(100)) / t).min(99) as u16
                            }
                            _ => 50,
                        };
                        let mb = downloaded as f64 / (1024.0 * 1024.0);
                        let elapsed = started_at.elapsed().as_secs_f64().max(0.05);
                        let speed_mb_s = mb / elapsed;
                        let status = match total {
                            Some(t) if t > 0 => {
                                let tot_mb = t as f64 / (1024.0 * 1024.0);
                                let rem_mb = (tot_mb - mb).max(0.0);
                                let eta_s = if speed_mb_s > 0.01 {
                                    (rem_mb / speed_mb_s).ceil() as u64
                                } else {
                                    0
                                };
                                if eta_s > 0 {
                                    format!(
                                        "{:.1} / {:.1} MB · {:.1} MB/s · ~{}s left",
                                        mb, tot_mb, speed_mb_s, eta_s
                                    )
                                } else {
                                    format!("{:.1} / {:.1} MB · {:.1} MB/s", mb, tot_mb, speed_mb_s)
                                }
                            }
                            _ => format!("{:.1} MB · {:.1} MB/s", mb, speed_mb_s),
                        };
                        let _ = tx_prog.send(UpdateWorkerEvent::DownloadProgress { pct, status });
                    },
                    cancel,
                )
                .await;

                match res {
                    Ok(_) => {
                        let _ = tx.send(UpdateWorkerEvent::DownloadComplete(info));
                    }
                    Err(e) => {
                        let _ = tx.send(UpdateWorkerEvent::DownloadFailed {
                            info: Some(info),
                            error: e,
                        });
                    }
                }
            });
        }

        if background {
            UpdateModalAction::StatusUpdate(initial_status)
        } else {
            UpdateModalAction::None
        }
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

    /// Applies a rollback result through the shared [`UpdateStateMachine`] so CLI and UI
    /// report identical outcomes and errors.
    pub fn apply_rollback_result(
        &mut self,
        result: Result<std::path::PathBuf, String>,
    ) -> UpdateModalAction {
        let tr = self.machine.on_rollback_result(result);
        match tr.phase {
            UpdatePhase::RolledBack { .. } => {
                self.mode = UpdateModalMode::Hidden;
                UpdateModalAction::RestartIntoNewBinary
            }
            UpdatePhase::Failed { .. } => {
                self.mode = UpdateModalMode::Idle {
                    checking: false,
                    status_note: Some(tr.user_message.clone()),
                };
                UpdateModalAction::StatusUpdate(tr.user_message)
            }
            _ => UpdateModalAction::None,
        }
    }

    /// Triggers a single-generation rollback from the Update Info & Controls tab.
    fn trigger_rollback(&mut self) -> UpdateModalAction {
        self.apply_rollback_result(updater::apply_rollback())
    }

    /// Polls background worker events, handles Auto-Install + busy deferral, and opens queued popups.
    pub fn poll_worker(
        &mut self,
        user_busy_typing: bool,
        blocking_modal_open: bool,
        busy_for_auto_relaunch: bool,
    ) -> UpdateModalAction {
        let mut action = UpdateModalAction::None;

        if let Some(rx) = &self.worker_rx {
            let mut events = Vec::new();
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
            for ev in events {
                match ev {
                    UpdateWorkerEvent::CheckComplete(Ok(Some(info))) => {
                        let was_manual = self.manual_check_in_flight;
                        self.manual_check_in_flight = false;

                        if info.has_update {
                            let id = info.display_version();
                            let already_dismissed =
                                self.dismissed_version.as_deref() == Some(id.as_str());

                            // Hands-free Auto-Install (Phaenna v2.8.0 behavior) for Standalone builds
                            if self.auto_update_mode == AutoUpdateMode::AutoInstall
                                && !was_manual
                                && !already_dismissed
                                && !info.is_externally_managed()
                                && !updater::was_just_auto_relaunched()
                            {
                                action = self.start_update_install(info, true);
                                continue;
                            }

                            if already_dismissed && !was_manual {
                                self.pending_update = Some(info);
                            } else if (user_busy_typing || blocking_modal_open) && !was_manual {
                                self.pending_update = Some(info.clone());
                                action = UpdateModalAction::StatusUpdate(format!(
                                    "↑ Orchestria {} update available! Press Ctrl+U or click [↑ Update Ready].",
                                    info.display_version()
                                ));
                            } else {
                                self.pending_update = None;
                                self.active_tab = 0;
                                self.scroll = 0;
                                self.mode = UpdateModalMode::Available(info);
                            }
                        } else if was_manual {
                            let msg = format!(
                                "✓ Orchestria is already up to date ({}).",
                                info.current_display_version()
                            );
                            if matches!(self.mode, UpdateModalMode::Idle { .. }) {
                                self.mode = UpdateModalMode::Idle {
                                    checking: false,
                                    status_note: Some(msg.clone()),
                                };
                            }
                            action = UpdateModalAction::StatusUpdate(msg);
                        }
                    }
                    UpdateWorkerEvent::CheckComplete(Ok(None)) => {
                        if self.manual_check_in_flight {
                            self.manual_check_in_flight = false;
                            let msg = "✓ Orchestria is up to date (no published releases found)."
                                .to_string();
                            if matches!(self.mode, UpdateModalMode::Idle { .. }) {
                                self.mode = UpdateModalMode::Idle {
                                    checking: false,
                                    status_note: Some(msg.clone()),
                                };
                            }
                            action = UpdateModalAction::StatusUpdate(msg);
                        }
                    }
                    UpdateWorkerEvent::CheckComplete(Err(e)) => {
                        if self.manual_check_in_flight {
                            self.manual_check_in_flight = false;
                            let msg = format!("Update check notice: {}", e);
                            if matches!(self.mode, UpdateModalMode::Idle { .. }) {
                                self.mode = UpdateModalMode::Idle {
                                    checking: false,
                                    status_note: Some(msg.clone()),
                                };
                            }
                            action = UpdateModalAction::StatusUpdate(msg);
                        }
                    }
                    UpdateWorkerEvent::DownloadProgress { pct, status } => {
                        self.machine.on_progress(pct, status.clone());
                        if let UpdateModalMode::Downloading {
                            pct: cur_pct,
                            status: cur_status,
                            ..
                        } = &mut self.mode
                        {
                            *cur_pct = pct;
                            *cur_status = status;
                        }
                    }
                    UpdateWorkerEvent::DownloadComplete(info) => {
                        let _ = self.machine.on_install_result(info.clone(), Ok(None));
                        let was_background = matches!(
                            self.mode,
                            UpdateModalMode::Downloading {
                                background: true,
                                ..
                            }
                        );
                        if was_background {
                            if self.auto_update_mode == AutoUpdateMode::AutoInstall {
                                if busy_for_auto_relaunch || user_busy_typing || blocking_modal_open
                                {
                                    self.deferred_auto_relaunch = true;
                                    self.mode = UpdateModalMode::ReadyToRestart {
                                        info: info.clone(),
                                        auto_relaunching: false,
                                    };
                                    action = UpdateModalAction::StatusUpdate(format!(
                                        "Orchestria {} ready — will relaunch once audio/downloads are idle (or press Ctrl+U).",
                                        info.display_version()
                                    ));
                                } else {
                                    self.auto_relaunch_at =
                                        Some(Instant::now() + Duration::from_secs(3));
                                    self.mode = UpdateModalMode::ReadyToRestart {
                                        info: info.clone(),
                                        auto_relaunching: true,
                                    };
                                    action = UpdateModalAction::StatusUpdate(format!(
                                        "Orchestria {} installed — relaunching in 3s (Esc to cancel).",
                                        info.display_version()
                                    ));
                                }
                            } else {
                                self.mode = UpdateModalMode::ReadyToRestart {
                                    info: info.clone(),
                                    auto_relaunching: false,
                                };
                                action = UpdateModalAction::StatusUpdate(format!(
                                    "Orchestria {} installed! Press Enter to restart into the new version.",
                                    info.display_version()
                                ));
                            }
                        } else {
                            self.mode = UpdateModalMode::ReadyToRestart {
                                info,
                                auto_relaunching: false,
                            };
                            return UpdateModalAction::RestartIntoNewBinary;
                        }
                    }
                    UpdateWorkerEvent::DownloadFailed { info, error } => {
                        self.auto_relaunch_at = None;
                        self.deferred_auto_relaunch = false;
                        if let Some(ref info_ref) = info {
                            let tr = self
                                .machine
                                .on_install_result(info_ref.clone(), Err(error.clone()));
                            if matches!(tr.phase, UpdatePhase::Cancelled { .. }) {
                                self.mode = UpdateModalMode::Hidden;
                                action = UpdateModalAction::StatusUpdate(tr.user_message);
                                continue;
                            }
                        }
                        self.mode = UpdateModalMode::Failed { info, error };
                    }
                }
            }
        }

        // Fire armed auto-relaunch countdown once elapsed (unless user became busy)
        if let Some(deadline) = self.auto_relaunch_at {
            if busy_for_auto_relaunch || user_busy_typing {
                self.auto_relaunch_at = None;
                self.deferred_auto_relaunch = true;
                if let UpdateModalMode::ReadyToRestart {
                    auto_relaunching, ..
                } = &mut self.mode
                {
                    *auto_relaunching = false;
                }
            } else if Instant::now() >= deadline {
                self.auto_relaunch_at = None;
                self.deferred_auto_relaunch = false;
                return UpdateModalAction::RestartIntoNewBinary;
            }
        }

        // Promote a deferred auto-relaunch once audio/downloads/modals become idle
        if self.deferred_auto_relaunch
            && !busy_for_auto_relaunch
            && !user_busy_typing
            && !blocking_modal_open
        {
            if let UpdateModalMode::ReadyToRestart {
                auto_relaunching, ..
            } = &mut self.mode
            {
                self.deferred_auto_relaunch = false;
                *auto_relaunching = true;
                self.auto_relaunch_at = Some(Instant::now() + Duration::from_secs(3));
            }
        }

        // Present queued Post-Update Welcome once Startup Mode / blocking modals close
        if matches!(self.mode, UpdateModalMode::Hidden) && !user_busy_typing && !blocking_modal_open
        {
            if let Some((ver_label, notes)) = self.pending_welcome.take() {
                self.open_post_update_welcome(ver_label, notes);
                return action;
            }

            if let Some(info) = self.pending_update.take() {
                let id = info.display_version();
                if self.dismissed_version.as_deref() != Some(id.as_str()) {
                    self.active_tab = 0;
                    self.scroll = 0;
                    self.mode = UpdateModalMode::Available(info);
                } else {
                    self.pending_update = Some(info);
                }
            }
        }

        action
    }

    /// Handles keyboard input when `self.is_visible()` is true.
    pub fn handle_key(&mut self, key: KeyEvent) -> UpdateModalAction {
        // Shared scrolling & tab switching across scrollable modes
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.scroll = self.scroll.saturating_sub(1);
                return UpdateModalAction::None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.scroll = self.scroll.saturating_add(1);
                return UpdateModalAction::None;
            }
            KeyCode::PageUp => {
                self.scroll = self.scroll.saturating_sub(6);
                return UpdateModalAction::None;
            }
            KeyCode::PageDown => {
                self.scroll = self.scroll.saturating_add(6);
                return UpdateModalAction::None;
            }
            KeyCode::Tab | KeyCode::Left | KeyCode::Right
                if matches!(
                    self.mode,
                    UpdateModalMode::Available(_)
                        | UpdateModalMode::PostUpdateWelcome { .. }
                        | UpdateModalMode::Idle { .. }
                ) =>
            {
                self.active_tab = (self.active_tab + 1) % 2;
                self.scroll = 0;
                return UpdateModalAction::None;
            }
            KeyCode::Char('m') | KeyCode::Char('M')
                if matches!(
                    self.mode,
                    UpdateModalMode::Idle { .. }
                        | UpdateModalMode::Available(_)
                        | UpdateModalMode::PostUpdateWelcome { .. }
                ) =>
            {
                return self.cycle_auto_update_mode();
            }
            _ => {}
        }

        match &self.mode {
            UpdateModalMode::Hidden => UpdateModalAction::None,
            UpdateModalMode::Idle { .. } => match key.code {
                KeyCode::Char('c') | KeyCode::Char('C') | KeyCode::Enter => {
                    self.open_or_check_now()
                }
                KeyCode::Char('r') | KeyCode::Char('R') => self.trigger_rollback(),
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::Available(info) => {
                let info_clone = info.clone();
                match key.code {
                    KeyCode::Enter | KeyCode::Char('u') | KeyCode::Char('U') => {
                        if info_clone.is_externally_managed() && !info_clone.is_homebrew {
                            let hint = info_clone.external_upgrade_hint().unwrap_or_else(|| {
                                "Update via your system package manager.".to_string()
                            });
                            UpdateModalAction::StatusUpdate(hint)
                        } else {
                            self.start_update_install(info_clone, false)
                        }
                    }
                    KeyCode::Char('b') | KeyCode::Char('B')
                        if !info_clone.is_externally_managed() =>
                    {
                        self.start_update_install(info_clone, true)
                    }
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                        let id = info_clone.display_version();
                        self.dismissed_version = Some(id.clone());
                        self.pending_update = Some(info_clone);
                        self.mode = UpdateModalMode::Hidden;
                        UpdateModalAction::StatusUpdate(format!(
                            "Update {} snoozed. Press Ctrl+U or click [↑ Update Ready] anytime.",
                            id
                        ))
                    }
                    _ => UpdateModalAction::None,
                }
            }
            UpdateModalMode::Downloading {
                info, background, ..
            } => match key.code {
                KeyCode::Char('b') | KeyCode::Char('B') if !*background => {
                    let info_clone = info.clone();
                    if let UpdateModalMode::Downloading { background: bg, .. } = &mut self.mode {
                        *bg = true;
                    }
                    UpdateModalAction::StatusUpdate(format!(
                        "Downloading Orchestria {} in the background...",
                        info_clone.display_version()
                    ))
                }
                KeyCode::Esc => {
                    let tr = self.machine.cancel();
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::StatusUpdate(tr.user_message)
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::ReadyToRestart { .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.auto_relaunch_at = None;
                    self.deferred_auto_relaunch = false;
                    UpdateModalAction::RestartIntoNewBinary
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.auto_relaunch_at = None;
                    self.deferred_auto_relaunch = false;
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::StatusUpdate(
                        "Update installed! Restart Orchestria anytime to use the new version."
                            .to_string(),
                    )
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::PostUpdateWelcome { .. } => match key.code {
                KeyCode::Enter | KeyCode::Esc | KeyCode::Char(' ') | KeyCode::Char('q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
            UpdateModalMode::Failed { info, .. } => match key.code {
                KeyCode::Enter | KeyCode::Char('r') | KeyCode::Char('R') => {
                    if let Some(info_clone) = info.clone() {
                        self.start_update_install(info_clone, false)
                    } else {
                        self.mode = UpdateModalMode::Hidden;
                        self.open_or_check_now()
                    }
                }
                KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
                    self.mode = UpdateModalMode::Hidden;
                    UpdateModalAction::Close
                }
                _ => UpdateModalAction::None,
            },
        }
    }

    /// Handles full mouse interaction (left-click tabs/buttons, wheel scroll, right-click close).
    pub fn handle_mouse(&mut self, mouse: MouseEvent) -> UpdateModalAction {
        if !self.is_visible() {
            return UpdateModalAction::None;
        }
        let col = mouse.column;
        let row = mouse.row;
        let hb = self.hitboxes;

        match mouse.kind {
            MouseEventKind::ScrollUp => {
                self.scroll = self.scroll.saturating_sub(2);
                UpdateModalAction::None
            }
            MouseEventKind::ScrollDown => {
                self.scroll = self.scroll.saturating_add(2);
                UpdateModalAction::None
            }
            MouseEventKind::Down(MouseButton::Right) => self.handle_key(KeyCode::Esc.into()),
            MouseEventKind::Down(MouseButton::Left) => {
                // Click outside modal closes it (except during foreground download)
                if hb.modal_area.width > 0
                    && !rect_contains(hb.modal_area, col, row)
                    && !matches!(self.mode, UpdateModalMode::Downloading { .. })
                {
                    return self.handle_key(KeyCode::Esc.into());
                }

                if rect_contains(hb.tab_whats_new, col, row) {
                    self.active_tab = 0;
                    self.scroll = 0;
                    return UpdateModalAction::None;
                }
                if rect_contains(hb.tab_controls, col, row) {
                    self.active_tab = 1;
                    self.scroll = 0;
                    return UpdateModalAction::None;
                }
                if rect_contains(hb.btn_mode_cycle, col, row) {
                    return self.cycle_auto_update_mode();
                }
                if rect_contains(hb.btn_check_now, col, row) {
                    return self.open_or_check_now();
                }
                if rect_contains(hb.btn_rollback, col, row) {
                    return self.trigger_rollback();
                }

                if rect_contains(hb.btn_primary, col, row) {
                    return match &self.mode {
                        UpdateModalMode::Available(_) => self.handle_key(KeyCode::Enter.into()),
                        UpdateModalMode::Downloading { .. } => {
                            self.handle_key(KeyCode::Char('b').into())
                        }
                        UpdateModalMode::ReadyToRestart { .. } => {
                            self.handle_key(KeyCode::Enter.into())
                        }
                        UpdateModalMode::PostUpdateWelcome { .. } => {
                            self.handle_key(KeyCode::Enter.into())
                        }
                        UpdateModalMode::Failed { .. } => self.handle_key(KeyCode::Enter.into()),
                        UpdateModalMode::Idle { .. } => self.open_or_check_now(),
                        UpdateModalMode::Hidden => UpdateModalAction::None,
                    };
                }
                if rect_contains(hb.btn_secondary, col, row) {
                    return match &self.mode {
                        UpdateModalMode::Available(info) => {
                            if info.is_externally_managed() {
                                self.handle_key(KeyCode::Esc.into())
                            } else {
                                self.handle_key(KeyCode::Char('b').into())
                            }
                        }
                        UpdateModalMode::Downloading { .. }
                        | UpdateModalMode::ReadyToRestart { .. }
                        | UpdateModalMode::Failed { .. } => self.handle_key(KeyCode::Esc.into()),
                        UpdateModalMode::Idle { .. } => self.trigger_rollback(),
                        _ => UpdateModalAction::None,
                    };
                }
                if rect_contains(hb.btn_tertiary, col, row) {
                    return self.handle_key(KeyCode::Esc.into());
                }

                UpdateModalAction::None
            }
            _ => UpdateModalAction::None,
        }
    }

    /// Renders the custom Orchestria Update Modal using transparent colored text (zero background fills).
    pub fn render(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette) {
        self.hitboxes = UpdateModalHitboxes::default();
        if !self.is_visible() {
            return;
        }

        let popup_area = centered_rect(74, 72, area);
        self.hitboxes.modal_area = popup_area;
        f.render_widget(Clear, popup_area);

        let (title, border_color) = match &self.mode {
            UpdateModalMode::Hidden => return,
            UpdateModalMode::Idle { .. } => (
                " ◈ ORCHESTRIA — UPDATES & WHAT'S NEW ◈ ".to_string(),
                theme.primary,
            ),
            UpdateModalMode::Available(_) => (
                " ◈ ORCHESTRIA UPDATE AVAILABLE ◈ ".to_string(),
                theme.primary,
            ),
            UpdateModalMode::Downloading { .. } => (
                " ◈ DOWNLOADING ORCHESTRIA UPDATE ◈ ".to_string(),
                theme.secondary,
            ),
            UpdateModalMode::ReadyToRestart { .. } => {
                (" ◈ ORCHESTRIA UPDATE READY ◈ ".to_string(), theme.success)
            }
            UpdateModalMode::PostUpdateWelcome { version_label, .. } => (
                format!(
                    " ◈ Orchestria Just Got Better! (v{}) ◈ ",
                    version_label.trim_start_matches(['v', 'V'])
                ),
                theme.success,
            ),
            UpdateModalMode::Failed { .. } => {
                (" ⚠ ORCHESTRIA UPDATE NOTICE ".to_string(), theme.warning)
            }
        };

        let outer = Block::default()
            .title(Span::styled(
                title,
                Style::default()
                    .fg(border_color)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center)
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(Style::default().fg(border_color));
        let inner = outer.inner(popup_area).inner(Margin {
            horizontal: 1,
            vertical: 0,
        });
        f.render_widget(outer, popup_area);

        match self.mode.clone() {
            UpdateModalMode::Hidden => {}
            UpdateModalMode::Available(info) => {
                self.render_available(f, inner, &info, theme);
            }
            UpdateModalMode::Downloading {
                info, pct, status, ..
            } => {
                self.render_downloading(f, inner, &info, pct, &status, theme);
            }
            UpdateModalMode::ReadyToRestart {
                info,
                auto_relaunching,
            } => {
                self.render_ready_to_restart(f, inner, &info, auto_relaunching, theme);
            }
            UpdateModalMode::PostUpdateWelcome {
                version_label,
                notes,
            } => {
                self.render_post_update_welcome(f, inner, &version_label, &notes, theme);
            }
            UpdateModalMode::Failed { error, .. } => {
                self.render_failed(f, inner, &error, theme);
            }
            UpdateModalMode::Idle {
                checking,
                status_note,
            } => {
                self.render_idle(f, inner, checking, status_note.as_deref(), theme);
            }
        }
    }

    fn render_tab_bar(&mut self, f: &mut Frame, area: Rect, theme: &ThemePalette) {
        let t0 = if self.active_tab == 0 {
            "▸ [ What's New ]"
        } else {
            "  [ What's New ]"
        };
        let t1 = if self.active_tab == 1 {
            "▸ [ Update Info & Controls ]"
        } else {
            "  [ Update Info & Controls ]"
        };
        let t0_style = if self.active_tab == 0 {
            Style::default()
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };
        let t1_style = if self.active_tab == 1 {
            Style::default()
                .fg(theme.secondary)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.text_dim)
        };

        let w0 = t0.chars().count() as u16;
        let w1 = t1.chars().count() as u16;
        let gap = 4u16;
        let total = w0 + gap + w1;
        let start_x = area.x + area.width.saturating_sub(total) / 2;

        self.hitboxes.tab_whats_new = Rect::new(
            start_x,
            area.y,
            w0.min(area.right().saturating_sub(start_x)),
            1,
        );
        let x1 = start_x.saturating_add(w0 + gap);
        self.hitboxes.tab_controls =
            Rect::new(x1, area.y, w1.min(area.right().saturating_sub(x1)), 1);

        let bar_rect = Rect::new(
            start_x,
            area.y,
            total.min(area.right().saturating_sub(start_x)),
            1,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(t0, t0_style),
                Span::raw("    "),
                Span::styled(t1, t1_style),
            ])),
            bar_rect,
        );
    }

    fn render_controls_body(
        &mut self,
        f: &mut Frame,
        area: Rect,
        status_text: &str,
        theme: &ThemePalette,
    ) {
        let channel = updater::detect_install_channel();
        let exe_path = updater::current_executable_display_path();
        let mode_pill = format!("▸ [ {} ]", self.auto_update_mode.label());

        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Length(1),
                Constraint::Min(1),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Installed Version :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    updater::current_display_version_label(),
                    Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
                ),
            ])),
            chunks[0],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Install Method    :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    format!("{} ({})", channel.label(), exe_path),
                    Style::default().fg(theme.text),
                ),
            ])),
            chunks[1],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "  Update Status     :  ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    status_text.to_string(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ])),
            chunks[2],
        );

        // Clickable Auto-Update Mode row
        let prefix = "  Auto-Update Mode  :  ";
        let prefix_w = prefix.chars().count() as u16;
        let pill_w = mode_pill.chars().count() as u16;
        let pill_x = chunks[4].x.saturating_add(prefix_w);
        self.hitboxes.btn_mode_cycle = Rect::new(
            pill_x,
            chunks[4].y,
            pill_w.min(chunks[4].right().saturating_sub(pill_x)),
            1,
        );
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(prefix, Style::default().fg(theme.text_dim)),
                Span::styled(
                    mode_pill,
                    Style::default()
                        .fg(theme.primary)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "   (Click or press M to cycle)",
                    Style::default().fg(theme.text_dim),
                ),
            ])),
            chunks[4],
        );

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    "                       ",
                    Style::default().fg(theme.text_dim),
                ),
                Span::styled(
                    self.auto_update_mode.description(),
                    Style::default().fg(theme.text_dim),
                ),
            ])),
            chunks[5],
        );

        let mut extra = vec![Line::from("")];
        if let Some(banner) = channel.upgrade_banner() {
            extra.push(Line::from(Span::styled(
                format!("  {}", banner),
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )));
        } else {
            extra.push(Line::from(Span::styled(
                "  CLI Tip: Run `orchestria update` or `orchestria --rollback` from any terminal.",
                Style::default().fg(theme.text_dim),
            )));
        }
        f.render_widget(Paragraph::new(extra).wrap(Wrap { trim: false }), chunks[6]);
    }

    fn render_available(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        let ver_line = Line::from(vec![
            Span::styled("Current: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                info.current_display_version(),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "   ──►   ",
                Style::default()
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled("New: ", Style::default().fg(theme.text_dim)),
            Span::styled(
                info.display_version(),
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            ),
        ]);
        f.render_widget(
            Paragraph::new(ver_line).alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            let status = format!("Update {} available", info.display_version());
            self.render_controls_body(f, chunks[2], &status, theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    "  What's New & Fixed for You:",
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let notes = if info.simple_notes.is_empty() {
                updater::default_current_release_notes()
            } else {
                info.simple_notes.clone()
            };
            for (i, note) in notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < notes.len() {
                    lines.push(Line::from(""));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  Your presets, EQ curves, library, and Soulseek settings stay untouched.",
                Style::default().fg(theme.text_dim),
            )));
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        if info.is_externally_managed() && !info.is_homebrew {
            let hint = info
                .external_upgrade_hint()
                .unwrap_or_else(|| "Update via your system package manager.".to_string());
            let close_lbl = "[ Close (Esc) ]";
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    (&hint, theme.warning, false),
                    (close_lbl, theme.text_dim, false),
                ],
                &mut [None, Some(&mut self.hitboxes.btn_tertiary)],
            );
        } else if info.is_homebrew {
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    ("[ Upgrade via Homebrew (Enter) ]", theme.success, true),
                    ("[ Remind Later (Esc) ]", theme.text_dim, false),
                ],
                &mut [
                    Some(&mut self.hitboxes.btn_primary),
                    Some(&mut self.hitboxes.btn_secondary),
                ],
            );
        } else {
            render_centered_buttons(
                f,
                chunks[3],
                &[
                    ("[ Update & Restart (Enter) ]", theme.success, true),
                    ("[ Background (B) ]", theme.secondary, true),
                    ("[ Remind Later (Esc) ]", theme.text_dim, false),
                ],
                &mut [
                    Some(&mut self.hitboxes.btn_primary),
                    Some(&mut self.hitboxes.btn_secondary),
                    Some(&mut self.hitboxes.btn_tertiary),
                ],
            );
        }
    }

    fn render_downloading(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        pct: u16,
        status: &str,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Length(3),
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Updating Orchestria: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    info.current_display_version(),
                    Style::default().fg(theme.text),
                ),
                Span::styled("  ──►  ", Style::default().fg(theme.primary)),
                Span::styled(
                    info.display_version(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
            ]))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let gauge = Gauge::default()
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .border_type(BorderType::Rounded)
                    .border_style(Style::default().fg(theme.secondary))
                    .title(" Download Progress "),
            )
            .gauge_style(
                Style::default()
                    .fg(theme.secondary)
                    .add_modifier(Modifier::BOLD),
            )
            .percent(pct.min(100));
        f.render_widget(gauge, chunks[1]);

        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("Status: ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    status.to_string(),
                    Style::default()
                        .fg(theme.success)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled("   ·   ", Style::default().fg(theme.text_dim)),
                Span::styled(
                    "EQ presets & settings stay safe",
                    Style::default().fg(theme.text_dim),
                ),
            ]))
            .alignment(Alignment::Center),
            chunks[2],
        );

        let mut notes_lines = vec![
            Line::from(Span::styled(
                "  What's New & Fixed in This Update:",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        for (i, note) in info.simple_notes.iter().enumerate() {
            notes_lines.push(format_plain_english_bullet(note, theme));
            if i + 1 < info.simple_notes.len() {
                notes_lines.push(Line::from(""));
            }
        }
        f.render_widget(
            Paragraph::new(notes_lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            chunks[3],
        );

        render_centered_buttons(
            f,
            chunks[4],
            &[
                ("[ Finish in Background (B) ]", theme.secondary, true),
                ("[ Cancel (Esc) ]", theme.warning, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_ready_to_restart(
        &mut self,
        f: &mut Frame,
        area: Rect,
        info: &UpdateInfo,
        auto_relaunching: bool,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        let header = if auto_relaunching {
            format!(
                "◈ Orchestria {} is verified & installed — relaunching automatically...",
                info.display_version()
            )
        } else {
            format!(
                "◈ Orchestria {} is verified and ready to launch!",
                info.display_version()
            )
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                header,
                Style::default()
                    .fg(theme.success)
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let mut lines = vec![
            Line::from(Span::styled(
                "  What's Included:",
                Style::default()
                    .fg(theme.warning)
                    .add_modifier(Modifier::BOLD),
            )),
            Line::from(""),
        ];
        for (i, note) in info.simple_notes.iter().enumerate() {
            lines.push(format_plain_english_bullet(note, theme));
            if i + 1 < info.simple_notes.len() {
                lines.push(Line::from(""));
            }
        }
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((self.scroll, 0)),
            chunks[1],
        );

        let secondary_lbl = if auto_relaunching {
            "[ Cancel Auto-Relaunch (Esc) ]"
        } else {
            "[ Continue Session (Esc) ]"
        };
        render_centered_buttons(
            f,
            chunks[2],
            &[
                ("[ Relaunch Now (Enter) ]", theme.success, true),
                (secondary_lbl, theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_post_update_welcome(
        &mut self,
        f: &mut Frame,
        area: Rect,
        _version_label: &str,
        notes: &[String],
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "You are running the latest Orchestria! Here is what changed:",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            self.render_controls_body(f, chunks[2], "✓ Updated & up to date", theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    "  What's New & Fixed:",
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let display_notes = if notes.is_empty() {
                updater::default_current_release_notes()
            } else {
                notes.to_vec()
            };
            for (i, note) in display_notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < display_notes.len() {
                    lines.push(Line::from(""));
                }
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "  Tip: Need to revert? Open [ Update Info & Controls ] or run `orchestria --rollback`.",
                Style::default().fg(theme.text_dim),
            )));
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        render_centered_buttons(
            f,
            chunks[3],
            &[("[ Start Listening (Enter) ]", theme.success, true)],
            &mut [Some(&mut self.hitboxes.btn_primary)],
        );
    }

    fn render_failed(&mut self, f: &mut Frame, area: Rect, error: &str, theme: &ThemePalette) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2),
                Constraint::Min(5),
                Constraint::Length(2),
            ])
            .split(area);

        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Orchestria could not complete the update right now:",
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[0],
        );

        let lines = vec![
            Line::from(""),
            Line::from(Span::styled(
                format!("  {}", error),
                Style::default().fg(theme.error),
            )),
            Line::from(""),
            Line::from(Span::styled(
                "  Your current Orchestria installation was not modified.",
                Style::default().fg(theme.text_dim),
            )),
            Line::from(Span::styled(
                "  You can also retry anytime from your terminal with `orchestria update`.",
                Style::default().fg(theme.text_dim),
            )),
        ];
        f.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[1]);

        render_centered_buttons(
            f,
            chunks[2],
            &[
                ("[ Retry Update (Enter) ]", theme.primary, true),
                ("[ Close (Esc) ]", theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_primary),
                Some(&mut self.hitboxes.btn_secondary),
            ],
        );
    }

    fn render_idle(
        &mut self,
        f: &mut Frame,
        area: Rect,
        checking: bool,
        status_note: Option<&str>,
        theme: &ThemePalette,
    ) {
        let chunks = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(1),
                Constraint::Length(2),
                Constraint::Min(6),
                Constraint::Length(2),
            ])
            .split(area);

        self.render_tab_bar(f, chunks[0], theme);

        let banner = if checking {
            "Checking GitHub for the latest Orchestria release..."
        } else {
            status_note.unwrap_or("✓ Orchestria is up to date.")
        };
        f.render_widget(
            Paragraph::new(Line::from(Span::styled(
                banner,
                Style::default()
                    .fg(if checking {
                        theme.secondary
                    } else {
                        theme.success
                    })
                    .add_modifier(Modifier::BOLD),
            )))
            .alignment(Alignment::Center),
            chunks[1],
        );

        if self.active_tab == 1 {
            self.render_controls_body(f, chunks[2], banner, theme);
        } else {
            let mut lines = vec![
                Line::from(Span::styled(
                    format!(
                        "  What's New in Orchestria {}:",
                        updater::current_display_version_label()
                    ),
                    Style::default()
                        .fg(theme.warning)
                        .add_modifier(Modifier::BOLD),
                )),
                Line::from(""),
            ];
            let notes = updater::default_current_release_notes();
            for (i, note) in notes.iter().enumerate() {
                lines.push(format_plain_english_bullet(note, theme));
                if i + 1 < notes.len() {
                    lines.push(Line::from(""));
                }
            }
            f.render_widget(
                Paragraph::new(lines)
                    .wrap(Wrap { trim: false })
                    .scroll((self.scroll, 0)),
                chunks[2],
            );
        }

        render_centered_buttons(
            f,
            chunks[3],
            &[
                ("[ Check Now (C) ]", theme.primary, true),
                ("[ Rollback (R) ]", theme.warning, false),
                ("[ Close (Esc) ]", theme.text_dim, false),
            ],
            &mut [
                Some(&mut self.hitboxes.btn_check_now),
                Some(&mut self.hitboxes.btn_rollback),
                Some(&mut self.hitboxes.btn_tertiary),
            ],
        );
    }
}

fn render_centered_buttons(
    f: &mut Frame,
    area: Rect,
    buttons: &[(&str, Color, bool)],
    out_hitboxes: &mut [Option<&mut Rect>],
) {
    let gap = 3u16;
    let total_w: u16 = buttons
        .iter()
        .map(|(lbl, _, _)| lbl.chars().count() as u16)
        .sum::<u16>()
        + gap * buttons.len().saturating_sub(1) as u16;
    let start_x = area.x + area.width.saturating_sub(total_w) / 2;
    let mut cx = start_x;
    let mut spans = Vec::with_capacity(buttons.len() * 2);

    for (i, (lbl, color, bold)) in buttons.iter().enumerate() {
        let w = lbl.chars().count() as u16;
        let clamped_w = w.min(area.right().saturating_sub(cx));
        if let Some(Some(slot)) = out_hitboxes.get_mut(i) {
            **slot = Rect::new(cx, area.y, clamped_w, 1);
        }
        let mut style = Style::default().fg(*color);
        if *bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        spans.push(Span::styled((*lbl).to_string(), style));
        cx = cx.saturating_add(w);
        if i + 1 < buttons.len() {
            spans.push(Span::raw("   "));
            cx = cx.saturating_add(gap);
        }
    }

    let row_rect = Rect::new(
        start_x,
        area.y,
        total_w.min(area.right().saturating_sub(start_x)),
        1,
    );
    f.render_widget(Paragraph::new(Line::from(spans)), row_rect);
}

fn append_title_and_desc(spans: &mut Vec<Span<'static>>, text: &str, theme: &ThemePalette) {
    if let Some((title, rest)) = text.split_once(": ") {
        if !title.is_empty() && title.chars().count() <= 72 {
            spans.push(Span::styled(
                format!("{}: ", title),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                rest.to_string(),
                Style::default().fg(theme.text),
            ));
            return;
        }
    }
    spans.push(Span::styled(
        text.to_string(),
        Style::default().fg(theme.text),
    ));
}

fn append_body_with_how_to_use(spans: &mut Vec<Span<'static>>, body: &str, theme: &ThemePalette) {
    if let Some((desc, guide)) = body.split_once("How to use:") {
        if !desc.is_empty() {
            append_title_and_desc(spans, desc, theme);
        }
        spans.push(Span::styled(
            "How to use:",
            Style::default()
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            guide.to_string(),
            Style::default().fg(theme.text),
        ));
    } else {
        append_title_and_desc(spans, body, theme);
    }
}

fn format_plain_english_bullet(note: &str, theme: &ThemePalette) -> Line<'static> {
    let trimmed = note.trim();
    for (badge, color) in [
        ("[NEW]", theme.success),
        ("[FIXED]", theme.secondary),
        ("[IMPROVED]", theme.warning),
    ] {
        if let Some(rest) = trimmed.strip_prefix(badge) {
            let mut spans = vec![
                Span::styled("  • ", Style::default().fg(color)),
                Span::styled(
                    format!("{} ", badge),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
            ];
            append_body_with_how_to_use(&mut spans, rest.trim(), theme);
            return Line::from(spans);
        }
    }
    let mut spans = vec![Span::styled("  • ", Style::default().fg(theme.primary))];
    append_body_with_how_to_use(&mut spans, trimmed, theme);
    Line::from(spans)
}

fn rect_contains(rect: Rect, col: u16, row: u16) -> bool {
    rect.width > 0
        && rect.height > 0
        && col >= rect.x
        && col < rect.x.saturating_add(rect.width)
        && row >= rect.y
        && row < rect.y.saturating_add(rect.height)
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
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
        assert!(modal.cancel_signal.load(std::sync::atomic::Ordering::SeqCst));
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
