//! Shared update & rollback state machine used by both the CLI (`orchestria update` /
//! `orchestria --rollback`) and the TUI update modal (`src/ui/update_modal.rs`).
//!
//! Having a single transition engine guarantees that check errors, externally-managed
//! package channels, download failures, cancellation, and rollback produce identical
//! states and diagnostics across both interfaces.

use super::{current_display_version_label, UpdateInfo};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// High-level classification of an update workflow failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateFailureKind {
    CheckFailed,
    InstallFailed,
    Cancelled,
    ExternallyManaged,
    RollbackFailed,
}

/// Canonical lifecycle phase shared between CLI and TUI update workflows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate {
        version: String,
        note: String,
    },
    Available(UpdateInfo),
    ExternallyManaged {
        info: UpdateInfo,
        hint: String,
    },
    Downloading {
        info: UpdateInfo,
        pct: u16,
        status: String,
        background: bool,
    },
    Cancelled {
        info: Option<UpdateInfo>,
        message: String,
    },
    ReadyToRestart {
        info: UpdateInfo,
        installed_path: Option<PathBuf>,
    },
    RolledBack {
        restored_path: PathBuf,
    },
    Failed {
        info: Option<UpdateInfo>,
        kind: UpdateFailureKind,
        message: String,
    },
}

/// Summary of a transition produced by [`UpdateStateMachine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateTransition {
    pub phase: UpdatePhase,
    pub user_message: String,
}

/// Shared, UI-independent state machine governing check, install, cancellation, and rollback.
#[derive(Debug, Clone)]
pub struct UpdateStateMachine {
    pub phase: UpdatePhase,
    pub cancel_signal: Arc<AtomicBool>,
}

impl Default for UpdateStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl UpdateStateMachine {
    pub fn new() -> Self {
        Self {
            phase: UpdatePhase::Idle,
            cancel_signal: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel_signal.load(Ordering::SeqCst)
    }

    pub fn classify_error(err: &str, was_cancelled: bool) -> UpdateFailureKind {
        let low = err.to_lowercase();
        if was_cancelled || low.contains("cancel") {
            UpdateFailureKind::Cancelled
        } else {
            UpdateFailureKind::InstallFailed
        }
    }

    pub fn begin_check(&mut self) -> UpdateTransition {
        self.cancel_signal.store(false, Ordering::SeqCst);
        self.phase = UpdatePhase::Checking;
        UpdateTransition {
            phase: self.phase.clone(),
            user_message: "Checking GitHub for the latest Orchestria release...".to_string(),
        }
    }

    pub fn on_check_result(
        &mut self,
        result: Result<Option<UpdateInfo>, String>,
    ) -> UpdateTransition {
        match result {
            Ok(Some(info)) if info.has_update => {
                if info.is_externally_managed() && !info.is_homebrew {
                    let hint = info
                        .external_upgrade_hint()
                        .unwrap_or_else(|| "Update via your system package manager.".to_string());
                    self.phase = UpdatePhase::ExternallyManaged {
                        info,
                        hint: hint.clone(),
                    };
                    UpdateTransition {
                        phase: self.phase.clone(),
                        user_message: hint,
                    }
                } else {
                    let ver = info.display_version();
                    self.phase = UpdatePhase::Available(info);
                    UpdateTransition {
                        phase: self.phase.clone(),
                        user_message: format!("Orchestria {} update available.", ver),
                    }
                }
            }
            Ok(Some(info)) => {
                let ver = info.current_display_version();
                let note = format!("✓ Orchestria is already up to date ({}).", ver);
                self.phase = UpdatePhase::UpToDate {
                    version: ver,
                    note: note.clone(),
                };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: note,
                }
            }
            Ok(None) => {
                let ver = current_display_version_label();
                let note = "✓ Orchestria is up to date (no published releases found).".to_string();
                self.phase = UpdatePhase::UpToDate {
                    version: ver,
                    note: note.clone(),
                };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: note,
                }
            }
            Err(err) => {
                let msg = format!("Update check notice: {}", err);
                self.phase = UpdatePhase::Failed {
                    info: None,
                    kind: UpdateFailureKind::CheckFailed,
                    message: err,
                };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: msg,
                }
            }
        }
    }

    /// Starts an install transition. Returns the shared cancel signal if allowed, or a
    /// rejected transition if the channel is externally managed (non-Homebrew).
    pub fn begin_install(
        &mut self,
        info: UpdateInfo,
        background: bool,
    ) -> Result<(Arc<AtomicBool>, UpdateTransition), Box<UpdateTransition>> {
        if info.is_externally_managed() && !info.is_homebrew {
            let hint = info
                .external_upgrade_hint()
                .unwrap_or_else(|| "Update via your system package manager.".to_string());
            self.phase = UpdatePhase::ExternallyManaged {
                info,
                hint: hint.clone(),
            };
            return Err(Box::new(UpdateTransition {
                phase: self.phase.clone(),
                user_message: hint,
            }));
        }

        self.cancel_signal.store(false, Ordering::SeqCst);
        let initial_status = if info.is_homebrew {
            "Upgrading Orchestria via Homebrew (`brew upgrade orchestria`)...".to_string()
        } else {
            format!(
                "Downloading & verifying Orchestria {}...",
                info.display_version()
            )
        };
        self.phase = UpdatePhase::Downloading {
            info,
            pct: 5,
            status: initial_status.clone(),
            background,
        };
        Ok((
            Arc::clone(&self.cancel_signal),
            UpdateTransition {
                phase: self.phase.clone(),
                user_message: initial_status,
            },
        ))
    }

    pub fn on_progress(&mut self, pct: u16, status: String) {
        if let UpdatePhase::Downloading {
            pct: cur_pct,
            status: cur_status,
            ..
        } = &mut self.phase
        {
            *cur_pct = pct;
            *cur_status = status;
        }
    }

    /// Signals cancellation to any in-flight download and transitions consistently to `Cancelled`.
    pub fn cancel(&mut self) -> UpdateTransition {
        self.cancel_signal.store(true, Ordering::SeqCst);
        let info = match &self.phase {
            UpdatePhase::Downloading { info, .. }
            | UpdatePhase::Available(info)
            | UpdatePhase::ReadyToRestart { info, .. } => Some(info.clone()),
            UpdatePhase::Failed { info, .. } | UpdatePhase::Cancelled { info, .. } => info.clone(),
            _ => None,
        };
        let message = "Update download canceled.".to_string();
        self.phase = UpdatePhase::Cancelled {
            info,
            message: message.clone(),
        };
        UpdateTransition {
            phase: self.phase.clone(),
            user_message: message,
        }
    }

    pub fn on_install_result(
        &mut self,
        info: UpdateInfo,
        result: Result<Option<PathBuf>, String>,
    ) -> UpdateTransition {
        match result {
            Ok(installed_path) => {
                let ver = info.display_version();
                self.phase = UpdatePhase::ReadyToRestart {
                    info,
                    installed_path,
                };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: format!("Orchestria {} installed and verified.", ver),
                }
            }
            Err(err) => {
                let kind = Self::classify_error(&err, self.is_cancelled());
                if kind == UpdateFailureKind::Cancelled {
                    let message = "Update download canceled.".to_string();
                    self.phase = UpdatePhase::Cancelled {
                        info: Some(info),
                        message: message.clone(),
                    };
                    UpdateTransition {
                        phase: self.phase.clone(),
                        user_message: message,
                    }
                } else {
                    self.phase = UpdatePhase::Failed {
                        info: Some(info),
                        kind,
                        message: err.clone(),
                    };
                    UpdateTransition {
                        phase: self.phase.clone(),
                        user_message: err,
                    }
                }
            }
        }
    }

    pub fn on_rollback_result(&mut self, result: Result<PathBuf, String>) -> UpdateTransition {
        match result {
            Ok(restored_path) => {
                let msg = format!(
                    "Restored previous Orchestria binary at {}.",
                    restored_path.display()
                );
                self.phase = UpdatePhase::RolledBack { restored_path };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: msg,
                }
            }
            Err(err) => {
                let msg = format!("Rollback notice: {}", err);
                self.phase = UpdatePhase::Failed {
                    info: None,
                    kind: UpdateFailureKind::RollbackFailed,
                    message: err,
                };
                UpdateTransition {
                    phase: self.phase.clone(),
                    user_message: msg,
                }
            }
        }
    }
}

/// Abstract backend allowing deterministic CLI/UI parity tests without hitting GitHub or disk.
pub trait UpdateBackend {
    fn check(&self) -> Result<Option<UpdateInfo>, String>;
    fn install(&self, info: &UpdateInfo, cancel: Arc<AtomicBool>) -> Result<PathBuf, String>;
    fn rollback(&self) -> Result<PathBuf, String>;
}

/// Drives the full check -> install workflow through [`UpdateStateMachine`] using `backend`.
pub fn drive_update_workflow(
    machine: &mut UpdateStateMachine,
    backend: &dyn UpdateBackend,
) -> UpdateTransition {
    machine.begin_check();
    let check_tr = machine.on_check_result(backend.check());
    let info = match check_tr.phase {
        UpdatePhase::Available(info) => info,
        _ => return check_tr,
    };

    let (cancel, _) = match machine.begin_install(info.clone(), false) {
        Ok(started) => started,
        Err(rejected) => return *rejected,
    };

    let install_res = backend.install(&info, cancel).map(Some);
    machine.on_install_result(info, install_res)
}

/// Drives rollback through [`UpdateStateMachine`] using `backend`.
pub fn drive_rollback_workflow(
    machine: &mut UpdateStateMachine,
    backend: &dyn UpdateBackend,
) -> UpdateTransition {
    machine.on_rollback_result(backend.rollback())
}

/// Runs `orchestria --rollback` through the shared [`UpdateStateMachine`].
pub fn run_rollback_cli() -> Result<PathBuf, String> {
    let mut machine = UpdateStateMachine::new();
    let tr = machine.on_rollback_result(super::apply_rollback());
    match tr.phase {
        UpdatePhase::RolledBack { restored_path } => Ok(restored_path),
        UpdatePhase::Failed { message, .. } => Err(message),
        _ => Err("Unexpected rollback state".to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harvest::updater::InstallChannel;

    fn sample_update(channel: InstallChannel) -> UpdateInfo {
        UpdateInfo {
            current_version: "1.3.9".to_string(),
            latest_version: "1.4.0".to_string(),
            has_update: true,
            download_url: "https://example.invalid/orchestria.tar.gz".to_string(),
            release_name: "v1.4.0".to_string(),
            release_notes: "Notes".to_string(),
            remote_sha: Some("abcdef1234567".to_string()),
            simple_notes: vec!["Improved architecture".to_string()],
            is_homebrew: channel == InstallChannel::Homebrew,
            install_channel: channel,
            driver_version: None,
        }
    }

    struct StubBackend {
        check_res: Result<Option<UpdateInfo>, String>,
        install_res: Result<PathBuf, String>,
        rollback_res: Result<PathBuf, String>,
        pre_cancel: bool,
    }

    impl UpdateBackend for StubBackend {
        fn check(&self) -> Result<Option<UpdateInfo>, String> {
            self.check_res.clone()
        }
        fn install(&self, _info: &UpdateInfo, cancel: Arc<AtomicBool>) -> Result<PathBuf, String> {
            if self.pre_cancel {
                cancel.store(true, Ordering::SeqCst);
            }
            self.install_res.clone()
        }
        fn rollback(&self) -> Result<PathBuf, String> {
            self.rollback_res.clone()
        }
    }

    #[test]
    fn shared_state_machine_handles_failures_cancellation_and_rollback_consistently() {
        // 1. Check failure
        let mut cli = UpdateStateMachine::new();
        let backend_err = StubBackend {
            check_res: Err("network unreachable".to_string()),
            install_res: Err("unused".to_string()),
            rollback_res: Err("no backup binary found".to_string()),
            pre_cancel: false,
        };
        let tr = drive_update_workflow(&mut cli, &backend_err);
        assert!(matches!(
            tr.phase,
            UpdatePhase::Failed {
                kind: UpdateFailureKind::CheckFailed,
                ..
            }
        ));

        // 2. Externally managed channel (Pacman) stops cleanly with package manager hint.
        let mut ext = UpdateStateMachine::new();
        let backend_ext = StubBackend {
            check_res: Ok(Some(sample_update(InstallChannel::Pacman))),
            install_res: Ok(PathBuf::from("/usr/bin/orchestria")),
            rollback_res: Ok(PathBuf::from("/usr/bin/orchestria")),
            pre_cancel: false,
        };
        let tr_ext = drive_update_workflow(&mut ext, &backend_ext);
        assert!(matches!(
            tr_ext.phase,
            UpdatePhase::ExternallyManaged { .. }
        ));
        assert!(tr_ext.user_message.contains("orchestria-bin"));

        // 3. Cancellation produces Cancelled (not generic InstallFailed).
        let mut cancelled = UpdateStateMachine::new();
        let backend_cancel = StubBackend {
            check_res: Ok(Some(sample_update(InstallChannel::Standalone))),
            install_res: Err("download canceled by user".to_string()),
            rollback_res: Ok(PathBuf::from("/tmp/orchestria")),
            pre_cancel: true,
        };
        let tr_cancel = drive_update_workflow(&mut cancelled, &backend_cancel);
        assert!(matches!(tr_cancel.phase, UpdatePhase::Cancelled { .. }));

        // 4. Verification failure produces InstallFailed with preserved UpdateInfo for retry.
        let mut failed = UpdateStateMachine::new();
        let backend_fail = StubBackend {
            check_res: Ok(Some(sample_update(InstallChannel::Standalone))),
            install_res: Err("SHA256 checksum mismatch".to_string()),
            rollback_res: Err("no backup binary found".to_string()),
            pre_cancel: false,
        };
        let tr_fail = drive_update_workflow(&mut failed, &backend_fail);
        assert!(matches!(
            tr_fail.phase,
            UpdatePhase::Failed {
                info: Some(_),
                kind: UpdateFailureKind::InstallFailed,
                ..
            }
        ));

        // 5. Rollback failure & success
        let tr_rb_err = drive_rollback_workflow(&mut failed, &backend_fail);
        assert!(matches!(
            tr_rb_err.phase,
            UpdatePhase::Failed {
                kind: UpdateFailureKind::RollbackFailed,
                ..
            }
        ));

        let mut ok_rb = UpdateStateMachine::new();
        let tr_rb_ok = drive_rollback_workflow(&mut ok_rb, &backend_cancel);
        assert_eq!(
            tr_rb_ok.phase,
            UpdatePhase::RolledBack {
                restored_path: PathBuf::from("/tmp/orchestria")
            }
        );
    }
}
