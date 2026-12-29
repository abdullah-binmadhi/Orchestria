use super::*;

use super::preview::play_gentle_verification_chime;

impl SetupModalState {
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
}
