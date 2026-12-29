use super::*;

impl UpdateModalState {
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
    pub(super) fn trigger_rollback(&mut self) -> UpdateModalAction {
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
}
