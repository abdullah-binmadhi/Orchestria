use super::super::events::DownloadEventReporter;
use super::super::policy::select_failover_candidate;
use super::super::tagging::{clean_display_title_from_filename, enrich_and_tag_single_track};
use super::super::verification::{
    format_spectral_verdict, verify_downloaded_file_size, FileIntegrityVerdict,
};
use super::atomic_stage_and_commit;
use crate::harvest::soulseek::{RemediationAction, SoulseekOrchestrator};
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{find_file_recursive, AcquisitionPolicy, JobPhase, Mp3Quality};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

impl DownloaderState {
    pub(super) fn confirm_single_selection(
        &mut self,
        job_id: Option<usize>,
        reporter: DownloadEventReporter,
    ) {
        let matching = self.filtered_lossless_indices();
        if matching.is_empty() {
            self.picker.is_open = false;
            return;
        }

        let chosen_actual_idx = matching
            .get(self.picker.selected_idx)
            .copied()
            .unwrap_or(matching[0]);
        let chosen = self.picker.candidates[chosen_actual_idx].clone();

        let auth = chosen.evaluate_authenticity();
        if auth.is_suspect_or_fake() && !self.picker.bypass_fake_warning {
            self.picker.bypass_fake_warning = true;
            self.status_message = format!(
                "WARNING: {}! Press [Enter] again to force queue, or [Esc] to select another.",
                auth.explanation()
            );
            return;
        }
        self.picker.bypass_fake_warning = false;

        let candidates = self.picker.candidates.clone();
        self.picker.is_open = false;

        let display_title = clean_display_title_from_filename(&chosen.filename);
        if let Some(id) = job_id {
            if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                j.display_name = display_title;
                j.quality = Mp3Quality::FlacLossless;
                j.policy = AcquisitionPolicy::LosslessOnly;
            }
        }

        let chosen_clone = chosen.clone();
        tokio::spawn(async move {
            let mut chosen = chosen_clone;
            let slsk = SoulseekOrchestrator::global();
            let mut attempted_peers: Vec<String> = vec![chosen.username.clone()];
            let mut failover_count: usize = 0;

            let _ = slsk
                .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                .await;

            reporter
                .report(
                    job_id,
                    JobPhase::Queued,
                    1.0,
                    "Queuing",
                    "--:--",
                    Some(format!(
                        "Queued with peer '{}'. Waiting in upload queue...",
                        chosen.username
                    )),
                )
                .await;

            let mut clean_chosen = chosen.filename.replace('\\', "/");
            let mut leaf_name = clean_chosen
                .rsplit_once('/')
                .map(|(_, l)| l)
                .unwrap_or(&clean_chosen)
                .to_string();

            let mut completed = false;
            let mut failed_msg = None;
            let start_time = std::time::Instant::now();

            while start_time.elapsed().as_secs() < 3600 {
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

                if let Ok(transfers) = slsk.get_active_transfers().await {
                    let target = transfers.iter().find(|t| {
                        t.username == chosen.username
                            && (t.filename == chosen.filename
                                || t.filename.replace('\\', "/").ends_with(&leaf_name))
                    });

                    if let Some(t) = target {
                        let state_lower = t.state.to_lowercase();
                        let is_success = state_lower.contains("succeeded")
                            || (state_lower.contains("completed")
                                && !state_lower.contains("rejected")
                                && !state_lower.contains("cancelled")
                                && !state_lower.contains("errored")
                                && !state_lower.contains("timedout"));

                        if is_success {
                            completed = true;
                            break;
                        }

                        let has_q0_alt =
                            select_failover_candidate(&candidates, &attempted_peers, true, |u| {
                                slsk.guard().is_peer_blacklisted(u)
                            })
                            .is_some();

                        let action = slsk.guard().inspect_transfer(
                            slsk.active_backend_kind(),
                            t,
                            has_q0_alt,
                            &slsk.share_policy(),
                        );

                        match action {
                            RemediationAction::PromoteToSlskdFallback { reason } => {
                                if slsk.promote_to_slskd_fallback(&reason).await.is_ok() {
                                    let _ = slsk
                                        .queue_download(
                                            &chosen.username,
                                            &chosen.filename,
                                            chosen.size_bytes,
                                        )
                                        .await;
                                    continue;
                                }
                            }
                            RemediationAction::ResumeTransfer { peer, filename } => {
                                let _ = slsk
                                    .queue_download(&peer, &filename, chosen.size_bytes)
                                    .await;
                                reporter
                                    .report(
                                        job_id,
                                        JobPhase::Downloading,
                                        t.percent_complete.clamp(1.0, 99.0),
                                        "Resuming",
                                        "--:--",
                                        Some(format!(
                                            "Transfer stalled at 0 B/s with '{}'. Resuming from partial offset...",
                                            peer
                                        )),
                                    )
                                    .await;
                                continue;
                            }
                            RemediationAction::BlacklistAndFailover { peer, reason, hint } => {
                                let _ = slsk
                                    .cancel_download(&chosen.username, &chosen.filename)
                                    .await;
                                if failover_count
                                    < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK
                                {
                                    if let Some(alt) = select_failover_candidate(
                                        &candidates,
                                        &attempted_peers,
                                        false,
                                        |u| slsk.guard().is_peer_blacklisted(u),
                                    ) {
                                        failover_count += 1;
                                        chosen = alt.clone();
                                        attempted_peers.push(chosen.username.clone());
                                        clean_chosen = chosen.filename.replace('\\', "/");
                                        leaf_name = clean_chosen
                                            .rsplit_once('/')
                                            .map(|(_, l)| l)
                                            .unwrap_or(&clean_chosen)
                                            .to_string();
                                        let _ = slsk
                                            .queue_download(
                                                &chosen.username,
                                                &chosen.filename,
                                                chosen.size_bytes,
                                            )
                                            .await;

                                        let mut msg = format!(
                                            "Peer '{}' skipped ({}). Auto-failing over to '{}'...",
                                            peer, reason, chosen.username
                                        );
                                        if let Some(h) = hint {
                                            msg.push_str(&format!(" {}", h));
                                        }
                                        reporter
                                            .report(
                                                job_id,
                                                JobPhase::Queued,
                                                1.0,
                                                "Failover",
                                                "--:--",
                                                Some(msg),
                                            )
                                            .await;
                                        continue;
                                    }
                                }
                                failed_msg = Some(match hint {
                                    Some(h) => {
                                        format!("Soulseek transfer failed ({}). {}", reason, h)
                                    }
                                    None => format!("Soulseek transfer failed ({})", reason),
                                });
                                break;
                            }
                            RemediationAction::PivotToFasterPeer {
                                peer,
                                filename,
                                reason,
                            } => {
                                if failover_count
                                    < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK
                                {
                                    if let Some(alt) = select_failover_candidate(
                                        &candidates,
                                        &attempted_peers,
                                        true,
                                        |u| slsk.guard().is_peer_blacklisted(u),
                                    ) {
                                        let _ = slsk.cancel_download(&peer, &filename).await;
                                        failover_count += 1;
                                        chosen = alt.clone();
                                        attempted_peers.push(chosen.username.clone());
                                        clean_chosen = chosen.filename.replace('\\', "/");
                                        leaf_name = clean_chosen
                                            .rsplit_once('/')
                                            .map(|(_, l)| l)
                                            .unwrap_or(&clean_chosen)
                                            .to_string();
                                        let _ = slsk
                                            .queue_download(
                                                &chosen.username,
                                                &chosen.filename,
                                                chosen.size_bytes,
                                            )
                                            .await;

                                        reporter
                                            .report(
                                                job_id,
                                                JobPhase::Queued,
                                                1.0,
                                                "Pivot Q:0",
                                                "--:--",
                                                Some(format!(
                                                    "Peer '{}' ({}). Pivoting to instant Q:0 peer '{}'...",
                                                    peer, reason, chosen.username
                                                )),
                                            )
                                            .await;
                                        continue;
                                    }
                                }
                            }
                            _ => {}
                        }

                        if state_lower.contains("cancelled")
                            || state_lower.contains("errored")
                            || state_lower.contains("timedout")
                            || state_lower.contains("rejected")
                        {
                            if failover_count
                                < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK
                            {
                                if let Some(alt) = select_failover_candidate(
                                    &candidates,
                                    &attempted_peers,
                                    false,
                                    |u| slsk.guard().is_peer_blacklisted(u),
                                ) {
                                    let prev_peer = chosen.username.clone();
                                    slsk.guard().blacklist_peer(&prev_peer, &t.state);
                                    failover_count += 1;
                                    chosen = alt.clone();
                                    attempted_peers.push(chosen.username.clone());
                                    clean_chosen = chosen.filename.replace('\\', "/");
                                    leaf_name = clean_chosen
                                        .rsplit_once('/')
                                        .map(|(_, l)| l)
                                        .unwrap_or(&clean_chosen)
                                        .to_string();
                                    let _ = slsk
                                        .queue_download(
                                            &chosen.username,
                                            &chosen.filename,
                                            chosen.size_bytes,
                                        )
                                        .await;

                                    reporter
                                        .report(
                                            job_id,
                                            JobPhase::Queued,
                                            1.0,
                                            "Failover",
                                            "--:--",
                                            Some(format!(
                                                "Transfer failed with peer '{}'. Auto-failing over to peer '{}'...",
                                                prev_peer, chosen.username
                                            )),
                                        )
                                        .await;
                                    continue;
                                }
                            }
                            failed_msg =
                                Some(format!("Soulseek transfer failed (State: {})", t.state));
                            break;
                        } else if state_lower.contains("inprogress")
                            || state_lower.contains("running")
                            || state_lower.contains("transferring")
                        {
                            let speed_str = if t.average_speed >= 1024.0 * 1024.0 {
                                format!("{:.1} MB/s", t.average_speed / (1024.0 * 1024.0))
                            } else if t.average_speed > 0.0 {
                                format!("{:.0} KB/s", t.average_speed / 1024.0)
                            } else {
                                "Starting".to_string()
                            };
                            let eta_str = t
                                .remaining_time
                                .clone()
                                .unwrap_or_else(|| "--:--".to_string());
                            let prog = t.percent_complete.clamp(1.0, 99.0);

                            reporter
                                .report(
                                    job_id,
                                    JobPhase::Downloading,
                                    prog,
                                    speed_str,
                                    eta_str,
                                    Some(format!(
                                        "Downloading from peer '{}': {:.1}% ({})",
                                        chosen.username, prog, leaf_name
                                    )),
                                )
                                .await;
                        } else {
                            reporter
                                .report(
                                    job_id,
                                    JobPhase::Queued,
                                    1.0,
                                    "Queuing",
                                    "--:--",
                                    Some(format!(
                                        "Waiting in peer '{}' upload queue (State: {})...",
                                        chosen.username, t.state
                                    )),
                                )
                                .await;
                        }
                    } else {
                        let downloads_dir = slsk
                            .get_downloads_dir()
                            .await
                            .map(PathBuf::from)
                            .unwrap_or_else(|_| PathBuf::from("."));
                        if find_file_recursive(&downloads_dir, &leaf_name).is_some() {
                            completed = true;
                            break;
                        }
                    }
                }
            }

            if completed {
                reporter
                    .report(
                        job_id,
                        JobPhase::Auditing,
                        95.0,
                        "Auditing",
                        "--:--",
                        Some("Download complete. Ingesting into Music library and running Spectral v2 audit...".into()),
                    )
                    .await;

                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let music_dir = PathBuf::from(&home).join("Music");
                let _ = std::fs::create_dir_all(&music_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| music_dir.clone());
                let found_src = find_file_recursive(&slsk_downloads, &leaf_name);

                let target_dest = if let Some(src) = found_src {
                    if let Ok(FileIntegrityVerdict::Truncated {
                        expected_bytes,
                        actual_bytes,
                    }) = verify_downloaded_file_size(&src, chosen.size_bytes)
                    {
                        slsk.guard().record_anomaly(
                            slsk.active_backend_kind(),
                            crate::harvest::soulseek::SoulseekAnomaly::CorruptOrTruncatedFile,
                            "QuarantineAndWarn",
                            format!("expected={} actual={}", expected_bytes, actual_bytes),
                        );
                    }
                    let dest = music_dir.join(&leaf_name);
                    let never_cancel = AtomicBool::new(false);
                    let _ = atomic_stage_and_commit(
                        &src,
                        &dest,
                        0,
                        &never_cancel,
                        job_id.unwrap_or(0) as u64,
                    );
                    dest
                } else {
                    music_dir.join(&leaf_name)
                };

                enrich_and_tag_single_track(&target_dest, &leaf_name, true).await;
                let _ = slsk.trigger_shares_scan().await;

                let verdict_str = format_spectral_verdict(&target_dest, &chosen);
                reporter
                    .report(
                        job_id,
                        JobPhase::Completed,
                        100.0,
                        "Complete",
                        "00:00",
                        Some(verdict_str),
                    )
                    .await;
            } else if let Some(err) = failed_msg {
                reporter
                    .report(
                        job_id,
                        JobPhase::Failed(err.clone()),
                        0.0,
                        "Failed",
                        "--:--",
                        Some(err),
                    )
                    .await;
            }
        });

        self.status_message = format!(
            "Queued lossless {} from peer '{}' via Soulseek",
            chosen.formatted_resolution(),
            chosen.username
        );
    }
}
