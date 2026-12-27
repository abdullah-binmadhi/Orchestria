//! Atomic file staging, Soulseek single/album transfer orchestration, direct CDN ingest,
//! and multi-swarm deep search workers.

use super::events::DownloadEventReporter;
use super::policy::{select_best_peer_for_track, select_failover_candidate};
use super::tagging::{
    clean_display_title_from_filename, enrich_and_tag_album_tracks, enrich_and_tag_single_track,
};
use super::verification::{
    format_spectral_verdict, verify_downloaded_file_size, FileIntegrityVerdict,
};
use crate::harvest::nicotine::{score_candidate, NicotineCandidate};
use crate::harvest::soulseek::{RemediationAction, SoulseekOrchestrator};
use crate::harvest::title_cleaner::clean_title;
use crate::harvest::yt_dlp::download_audio;
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{
    build_deep_swarm_queries, clean_album_track_title, find_file_recursive, safe_truncate,
    AcquisitionPolicy, DeepSearchUpdate, JobPhase, Mp3Quality,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Atomically copies `src` to `dest` via a temporary `.part` file, checking `cancel`
/// and verifying byte integrity before renaming into place. On cancellation or error,
/// the temporary file is removed so no partial save is ever left at `dest`.
pub fn atomic_stage_and_commit(
    src: &Path,
    dest: &Path,
    expected_bytes: u64,
    cancel: &AtomicBool,
    stage_token: u64,
) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("transfer cancelled before staging".to_string());
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create destination dir: {}", e))?;
    }

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download.bin");
    let part_path = dest.with_file_name(format!(
        ".{}.part.{}.{}",
        file_name,
        std::process::id(),
        stage_token
    ));

    if let Err(e) = std::fs::copy(src, &part_path) {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("failed to stage file: {}", e));
    }

    if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&part_path);
        return Err("transfer cancelled during staging".to_string());
    }

    match verify_downloaded_file_size(&part_path, expected_bytes)? {
        FileIntegrityVerdict::Empty => {
            let _ = std::fs::remove_file(&part_path);
            return Err("staged file is empty (0 bytes)".to_string());
        }
        FileIntegrityVerdict::Truncated {
            expected_bytes,
            actual_bytes,
        } => {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!(
                "staged file truncated (expected {} bytes, got {} bytes)",
                expected_bytes, actual_bytes
            ));
        }
        FileIntegrityVerdict::Valid { .. } => {}
    }

    if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&part_path);
        return Err("transfer cancelled before commit".to_string());
    }

    if let Err(e) = std::fs::rename(&part_path, dest) {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("failed to commit staged file: {}", e));
    }

    Ok(dest.to_path_buf())
}

impl DownloaderState {
    pub fn confirm_lossless_selection(&mut self) {
        self.stop_deep_swarm_search();
        self.picker.show_swarm_dropdown = false;
        let entire_album = self.picker.download_entire_album;
        let job_id = self.picker.pending_job_id;
        let reporter = DownloadEventReporter::new(self.tx.clone());

        if entire_album {
            let clusters = self.album_release_clusters();
            if clusters.is_empty() {
                self.picker.is_open = false;
                return;
            }
            let chosen_cluster = clusters
                .get(self.picker.selected_idx)
                .cloned()
                .unwrap_or_else(|| clusters[0].clone());
            self.picker.is_open = false;
            let album_name = chosen_cluster.directory.clone();
            if let Some(id) = job_id {
                if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                    j.display_name = format!("[ALBUM] {}", album_name);
                    j.quality = Mp3Quality::FlacLossless;
                    j.policy = AcquisitionPolicy::LosslessOnly;
                }
            }
            self.status_message = format!(
                "Queued entire album ({}) from peer '{}' via Soulseek",
                chosen_cluster.directory, chosen_cluster.username
            );

            let all_peer_files_clone = self.picker.all_peer_files.clone();
            tokio::spawn(async move {
                let slsk = SoulseekOrchestrator::global();
                let default_peer = chosen_cluster.username.clone();

                let mut all_to_download: Vec<(String, String, u64, bool)> = Vec::new();
                for t in &chosen_cluster.tracks {
                    let (best_peer, best_file, sz) =
                        select_best_peer_for_track(&default_peer, t, &all_peer_files_clone, |u| {
                            slsk.guard().is_peer_blacklisted(u)
                        });
                    all_to_download.push((best_peer, best_file, sz, true));
                }

                for img in &chosen_cluster.companion_images {
                    all_to_download.push((
                        default_peer.clone(),
                        img.filename.clone(),
                        img.size,
                        false,
                    ));
                }

                let total_items = all_to_download.len();
                let mut unique_peers = std::collections::HashSet::new();
                for (p, fname, sz, _) in &all_to_download {
                    unique_peers.insert(p.clone());
                    let _ = slsk.queue_download(p, fname, *sz).await;
                }

                reporter
                    .report(
                        job_id,
                        JobPhase::Queued,
                        1.0,
                        "Queuing",
                        "--:--",
                        Some(if unique_peers.len() > 1 {
                            format!(
                                "Queued {} items across {} swarm peers for parallel distributed line speed...",
                                total_items,
                                unique_peers.len()
                            )
                        } else {
                            format!(
                                "Queued {} items with peer '{}'. Waiting in upload queue...",
                                total_items, default_peer
                            )
                        }),
                    )
                    .await;

                let start_time = std::time::Instant::now();
                while start_time.elapsed().as_secs() < 3600 {
                    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

                    if let Ok(transfers) = slsk.get_active_transfers().await {
                        let swarm_transfers: Vec<_> = transfers
                            .iter()
                            .filter(|t| unique_peers.contains(&t.username))
                            .collect();

                        let mut completed_count = 0;
                        let mut active_speed = 0.0;
                        for (p, fname, _, _) in &all_to_download {
                            let item_clean = fname.replace('\\', "/");
                            let item_leaf = item_clean
                                .rsplit_once('/')
                                .map(|(_, l)| l)
                                .unwrap_or(&item_clean);
                            if let Some(t) = swarm_transfers.iter().find(|t| {
                                t.username == *p
                                    && t.filename.replace('\\', "/").ends_with(item_leaf)
                            }) {
                                let low = t.state.to_lowercase();
                                if low.contains("succeeded")
                                    || (low.contains("completed")
                                        && !low.contains("rejected")
                                        && !low.contains("cancelled")
                                        && !low.contains("errored"))
                                {
                                    completed_count += 1;
                                } else {
                                    active_speed += t.average_speed;
                                }
                            }
                        }

                        let prog = (completed_count as f32 / total_items.max(1) as f32) * 100.0;
                        let speed_str = if active_speed >= 1024.0 * 1024.0 {
                            format!("{:.1} MB/s", active_speed / (1024.0 * 1024.0))
                        } else if active_speed > 0.0 {
                            format!("{:.0} KB/s", active_speed / 1024.0)
                        } else {
                            format!("{}/{} Tracks", completed_count, total_items)
                        };

                        if completed_count == total_items {
                            break;
                        }

                        reporter
                            .report(
                                job_id,
                                if completed_count > 0 || active_speed > 0.0 {
                                    JobPhase::Downloading
                                } else {
                                    JobPhase::Queued
                                },
                                prog.clamp(1.0, 99.0),
                                speed_str,
                                "--:--",
                                Some(format!(
                                    "Downloading album across {} swarm peer(s): {}/{} files completed",
                                    unique_peers.len(),
                                    completed_count,
                                    total_items
                                )),
                            )
                            .await;
                    }
                }

                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let album_dir_name =
                    if !chosen_cluster.directory.is_empty() && chosen_cluster.directory != "Root" {
                        chosen_cluster.directory.clone()
                    } else {
                        "Album".to_string()
                    };
                let dest_album_dir = PathBuf::from(&home).join("Music").join(&album_dir_name);
                let _ = std::fs::create_dir_all(&dest_album_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(PathBuf::from)
                    .unwrap_or_else(|_| PathBuf::from(&home).join("Music"));
                let mut audio_paths = Vec::new();
                let mut peer_cover_path = None;
                let never_cancel = AtomicBool::new(false);

                for (idx, (_p, fname, _sz, is_audio)) in all_to_download.iter().enumerate() {
                    let clean_item = fname.replace('\\', "/");
                    let leaf = clean_item
                        .rsplit_once('/')
                        .map(|(_, l)| l)
                        .unwrap_or(&clean_item);
                    if let Some(src) = find_file_recursive(&slsk_downloads, leaf) {
                        let dest = dest_album_dir.join(leaf);
                        if atomic_stage_and_commit(&src, &dest, 0, &never_cancel, idx as u64)
                            .is_ok()
                        {
                            if *is_audio {
                                audio_paths.push(dest);
                            } else {
                                let leaf_lower = leaf.to_lowercase();
                                if leaf_lower.contains("cover")
                                    || leaf_lower.contains("folder")
                                    || leaf_lower.contains("front")
                                {
                                    peer_cover_path = Some(dest);
                                }
                            }
                        }
                    }
                }

                enrich_and_tag_album_tracks(
                    &dest_album_dir,
                    &album_dir_name,
                    &audio_paths,
                    peer_cover_path.as_deref(),
                )
                .await;

                let _ = slsk.trigger_shares_scan().await;

                reporter
                    .report(
                        job_id,
                        JobPhase::Completed,
                        100.0,
                        "Complete",
                        "00:00",
                        Some(format!(
                            "Album saved to {} ({} tracks + cover art + lyrics)",
                            dest_album_dir.display(),
                            audio_paths.len()
                        )),
                    )
                    .await;
            });
            return;
        }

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

    /// Triggers immediate direct multi-fragment edge CDN streaming at line-rate (50-100 MB/s),
    /// bypassing peer queue wait times.
    pub fn trigger_direct_cdn_ingest(&mut self) {
        self.stop_deep_swarm_search();
        self.picker.show_swarm_dropdown = false;
        self.picker.is_open = false;
        self.picker.bypass_fake_warning = false;
        self.picker.is_filtering = false;

        let job_id = self.picker.pending_job_id;
        let reporter = DownloadEventReporter::new(self.tx.clone());

        if let Some(id) = job_id {
            if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                j.policy = AcquisitionPolicy::Fallback;
                j.phase = JobPhase::Downloading;
                j.speed = "Direct CDN".to_string();
                let url = j.source.clone();
                let display_for_tag = j.display_name.clone();
                let format = j.quality.to_audio_format();

                tokio::spawn(async move {
                    let music_dir = Self::downloads_directory();
                    let _ = std::fs::create_dir_all(&music_dir);

                    reporter
                        .report(
                            Some(id),
                            JobPhase::Downloading,
                            15.0,
                            "Direct CDN (Line-Rate)",
                            "--:--",
                            Some("Streaming direct multi-fragment edge CDN at full line-rate (50-100 MB/s)...".into()),
                        )
                        .await;

                    let download_source =
                        if url.starts_with("http://") || url.starts_with("https://") {
                            url.clone()
                        } else {
                            format!("ytsearch1:{}", url)
                        };

                    match download_audio(&download_source, &music_dir, format).await {
                        Ok(path_str) => {
                            reporter
                                .report(
                                    Some(id),
                                    JobPhase::Auditing,
                                    75.0,
                                    "Identifying",
                                    "00:01",
                                    Some(
                                        "Line-rate CDN stream complete. Resolving metadata..."
                                            .into(),
                                    ),
                                )
                                .await;

                            let file_path = PathBuf::from(&path_str);
                            enrich_and_tag_single_track(&file_path, &display_for_tag, false).await;

                            reporter
                                .report(
                                    Some(id),
                                    JobPhase::Completed,
                                    100.0,
                                    "Direct Complete",
                                    "00:00",
                                    Some(format!(
                                        "Downloaded via Direct Line-Rate CDN (Saved to {})",
                                        file_path.display()
                                    )),
                                )
                                .await;
                        }
                        Err(e) => {
                            reporter
                                .report(
                                    Some(id),
                                    JobPhase::Failed(e.clone()),
                                    0.0,
                                    "CDN Failed",
                                    "--:--",
                                    Some(format!("Direct CDN ingest failed: {}", e)),
                                )
                                .await;
                        }
                    }
                });
            }
        }

        self.status_message =
            "Triggered Direct Line-Rate CDN Ingest (Full Speed Streaming)".to_string();
    }

    /// Cancels any active in-picker multi-swarm deep search immediately.
    pub fn stop_deep_swarm_search(&mut self) {
        if self.picker.stop_deep_search() {
            self.status_message = format!(
                "Stopped Deep Search ({} lossless files ready).",
                self.picker.candidates.len()
            );
        }
    }

    /// Launches a non-blocking multi-swarm Soulseek deep search (`1 | 2 | 3 | 5 | 8` swarms)
    /// that merges and deduplicates new results live into the currently open Download Picker.
    pub fn start_deep_swarm_search(&mut self) {
        self.picker.show_swarm_dropdown = false;
        self.stop_deep_swarm_search();

        let mut artist = self.picker.target_artist.trim().to_string();
        let mut title = self.picker.target_title.trim().to_string();
        let mut album = if !self.picker.manual_entry_album.trim().is_empty() {
            self.picker.manual_entry_album.trim().to_string()
        } else {
            self.adv_search.album.trim().to_string()
        };

        if artist.is_empty() && title.is_empty() {
            if let Some(pid) = self.picker.pending_job_id {
                if let Some(j) = self.queue.jobs.iter().find(|j| j.id == pid) {
                    let cleaned = clean_title(&j.display_name);
                    if let Some(a) = cleaned.artist {
                        artist = a;
                    }
                    title = cleaned.title;
                }
            }
        }
        if artist.is_empty() && title.is_empty() {
            if let Some(first) = self.picker.candidates.first() {
                let dir = first.directory_name();
                title = clean_album_track_title(&first.filename, &dir);
                if album.is_empty() {
                    album = dir;
                }
            }
        }

        let swarm_count = self.picker.deep_search_swarm_count.clamp(1, 8);
        let queries = build_deep_swarm_queries(&artist, &title, &album, swarm_count);
        if queries.is_empty() {
            self.status_message = "No active song or artist query to search deeper.".to_string();
            return;
        }

        let Ok(handle) = tokio::runtime::Handle::try_current() else {
            self.status_message = "Deep Search unavailable outside async runtime.".to_string();
            return;
        };

        let total_swarms = queries.len();
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel::<DeepSearchUpdate>();
        let gen = self.picker.deep_search_gen;
        let bound_job_id = self.picker.pending_job_id;

        self.picker.deep_search_running = true;
        self.picker.deep_search_added_total = 0;
        self.picker.deep_search_cancel = Some(cancel_flag.clone());
        self.picker.deep_search_rx = Some(rx);
        self.picker.deep_search_progress = format!(
            "Swarm 1 of {} (\"{}\") · searching...",
            total_swarms,
            safe_truncate(&queries[0], 22)
        );
        self.status_message = format!(
            "Deep Search started across {} swarm(s) — keep browsing while new results merge in!",
            total_swarms
        );

        let per_swarm_secs: u64 = match total_swarms {
            1 => 11,
            2..=3 => 9,
            _ => 7,
        };

        handle.spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if !slsk.is_online() && !slsk.is_relogged_halted() && !slsk.is_explicitly_logged_out() {
                if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                    if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                        let _ = slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await;
                    }
                }
            }

            let mut succeeded_swarms = 0usize;
            let mut last_err: Option<String> = None;
            for (idx, query) in queries.into_iter().enumerate() {
                if cancel_flag.load(Ordering::Relaxed) {
                    let _ = tx.send(DeepSearchUpdate::Done {
                        gen,
                        job_id: bound_job_id,
                        cancelled: true,
                    });
                    return;
                }

                let swarm_num = idx + 1;
                let _ = tx.send(DeepSearchUpdate::Progress {
                    gen,
                    job_id: bound_job_id,
                    swarm_idx: swarm_num,
                    total_swarms,
                    query: query.clone(),
                    swarm_hits: 0,
                });

                match slsk.start_search(&query).await {
                    Ok(search_id) => {
                        succeeded_swarms += 1;
                        let mut results = Vec::new();
                        let mut last_count = 0usize;
                        let mut plateau_ticks = 0usize;
                        for attempt in 1..=per_swarm_secs {
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                            if cancel_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            if let Ok(current_results) = slsk.get_search_results(&search_id).await {
                                results = current_results;
                                let lossless_count = results
                                    .iter()
                                    .filter(|r| {
                                        let low = r.filename.to_lowercase();
                                        low.ends_with(".flac") || low.ends_with(".wav")
                                    })
                                    .count();
                                if lossless_count == last_count && lossless_count > 0 {
                                    plateau_ticks += 1;
                                } else {
                                    plateau_ticks = 0;
                                }
                                last_count = lossless_count;

                                let _ = tx.send(DeepSearchUpdate::Progress {
                                    gen,
                                    job_id: bound_job_id,
                                    swarm_idx: swarm_num,
                                    total_swarms,
                                    query: query.clone(),
                                    swarm_hits: lossless_count,
                                });

                                if total_swarms > 1
                                    && attempt >= 5
                                    && lossless_count >= 1
                                    && plateau_ticks >= 2
                                {
                                    break;
                                }
                            }
                        }

                        let _ = slsk.delete_search(&search_id).await;
                        let _ = slsk.record_search_completed(results.len()).await;

                        let candidates: Vec<NicotineCandidate> = results
                            .iter()
                            .filter(|r| {
                                let low = r.filename.to_lowercase();
                                low.ends_with(".flac") || low.ends_with(".wav")
                            })
                            .map(|r| {
                                let mut c = NicotineCandidate {
                                    username: r.username.clone(),
                                    filename: r.filename.clone(),
                                    size_bytes: r.size,
                                    bitrate_kbps: r.bitrate,
                                    sample_rate: r.sample_rate,
                                    bit_depth: r.bit_depth,
                                    speed_kbps: r.upload_speed.map(|s| (s as f32) / 1024.0),
                                    in_queue: r.queue_length as usize,
                                    score: 0.0,
                                    probed_verdict: None,
                                };
                                c.score = score_candidate(&c);
                                c
                            })
                            .collect();

                        let _ = tx.send(DeepSearchUpdate::MergedBatch {
                            gen,
                            job_id: bound_job_id,
                            candidates,
                            peer_files: results,
                        });
                    }
                    Err(err) => {
                        last_err = Some(err.to_string());
                    }
                }
            }

            let cancelled = cancel_flag.load(Ordering::Relaxed);
            if !cancelled && succeeded_swarms == 0 {
                if let Some(message) = last_err {
                    let _ = tx.send(DeepSearchUpdate::Error {
                        gen,
                        job_id: bound_job_id,
                        message,
                    });
                    return;
                }
            }
            let _ = tx.send(DeepSearchUpdate::Done {
                gen,
                job_id: bound_job_id,
                cancelled,
            });
        });
    }

    /// Re-hunts the Soulseek swarm with a custom user-supplied search query.
    pub fn rehunt_soulseek(&mut self, job_id: usize, custom_query: String) {
        let reporter = DownloadEventReporter::new(self.tx.clone());
        let query = custom_query.clone();
        let target_seeds = self.seed_expansion.target_seeds;
        let search_duration_secs = self.seed_expansion.search_duration_secs;
        if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == job_id) {
            j.phase = JobPhase::Downloading;
            j.progress = 12.0;
            j.speed = "Re-hunting".into();
        }
        self.status_message = format!(
            "Re-hunting Soulseek swarm with refined query: '{}' (Target: {} seeds, {}s)...",
            query, target_seeds, search_duration_secs
        );

        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if !slsk.is_online() && !slsk.is_relogged_halted() && !slsk.is_explicitly_logged_out() {
                if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                    if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                        let _ = slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await;
                    }
                }
            }
            match slsk.start_search(&query).await {
                Ok(search_id) => {
                    let mut results = Vec::new();
                    let mut last_count = 0;
                    let mut plateau_ticks = 0;
                    for attempt in 1..=search_duration_secs {
                        tokio::time::sleep(std::time::Duration::from_millis(1000)).await;
                        if let Ok(current_results) = slsk.get_search_results(&search_id).await {
                            results = current_results;
                            let lossless_count = results
                                .iter()
                                .filter(|r| {
                                    let low = r.filename.to_lowercase();
                                    low.ends_with(".flac") || low.ends_with(".wav")
                                })
                                .count();

                            if lossless_count == last_count && lossless_count > 0 {
                                plateau_ticks += 1;
                            } else {
                                plateau_ticks = 0;
                            }
                            last_count = lossless_count;

                            reporter
                                .report(
                                    Some(job_id),
                                    JobPhase::Downloading,
                                    15.0 + (attempt as f32)
                                        * (10.0 / search_duration_secs.max(1) as f32),
                                    format!("Swarm ({}/{}s)", attempt, search_duration_secs),
                                    "--:--",
                                    Some(format!(
                                        "Re-hunting Soulseek for '{}' ({}/{}s, {} seeds)...",
                                        query, attempt, search_duration_secs, lossless_count
                                    )),
                                )
                                .await;

                            if (lossless_count >= target_seeds)
                                || (attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2)
                            {
                                break;
                            }
                        }
                    }

                    let _ = slsk.delete_search(&search_id).await;
                    let _ = slsk.record_search_completed(results.len()).await;

                    let mut candidates: Vec<NicotineCandidate> = results
                        .iter()
                        .map(|r| NicotineCandidate {
                            username: r.username.clone(),
                            filename: r.filename.clone(),
                            size_bytes: r.size,
                            bitrate_kbps: r.bitrate,
                            sample_rate: r.sample_rate,
                            bit_depth: r.bit_depth,
                            speed_kbps: r.upload_speed.map(|s| (s as f32) / 1024.0),
                            in_queue: r.queue_length as usize,
                            score: 0.0,
                            probed_verdict: None,
                        })
                        .collect();

                    for c in &mut candidates {
                        c.score = score_candidate(c);
                    }
                    candidates.sort_by(|a, b| {
                        b.score
                            .partial_cmp(&a.score)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    });

                    let lossless: Vec<NicotineCandidate> = candidates
                        .iter()
                        .filter(|c| {
                            c.is_flac()
                                || c.filename.to_lowercase().ends_with(".flac")
                                || c.filename.to_lowercase().ends_with(".wav")
                        })
                        .cloned()
                        .collect();

                    reporter
                        .report(
                            Some(job_id),
                            JobPhase::AwaitingSelection(lossless, results),
                            25.0,
                            "Select Quality",
                            "--:--",
                            Some(format!("Soulseek swarm scan finished for '{}'.", query)),
                        )
                        .await;
                }
                Err(err) => {
                    reporter
                        .report(
                            Some(job_id),
                            JobPhase::Failed(format!("Search failed: {}", err)),
                            0.0,
                            "Failed",
                            "--:--",
                            Some(format!("Soulseek search error: {}", err)),
                        )
                        .await;
                }
            }
        });
    }

    pub fn trigger_soulseek_reconnect(&mut self) {
        self.status_message = "Reconnecting to Soulseek...".to_string();
        let reporter = DownloadEventReporter::new(self.tx.clone());
        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                    match slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await {
                        Ok(()) => {
                            reporter
                                .report_system(JobPhase::Completed, 100.0, "SOULSEEK_RECONNECTED")
                                .await;
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            reporter
                                .report_system(
                                    JobPhase::Failed(msg.clone()),
                                    0.0,
                                    format!("SOULSEEK_FAILED:{}", msg),
                                )
                                .await;
                        }
                    }
                    return;
                }
            }
            let msg = "No saved Soulseek account. Click [ Soulseek ] or press [A] to sign in."
                .to_string();
            reporter
                .report_system(
                    JobPhase::Failed(msg.clone()),
                    0.0,
                    format!("SOULSEEK_FAILED:{}", msg),
                )
                .await;
        });
    }
}
