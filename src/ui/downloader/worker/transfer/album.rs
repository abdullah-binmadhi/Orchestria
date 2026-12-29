use super::super::events::DownloadEventReporter;
use super::super::policy::select_best_peer_for_track;
use super::super::tagging::enrich_and_tag_album_tracks;
use super::atomic_stage_and_commit;
use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{find_file_recursive, AcquisitionPolicy, JobPhase, Mp3Quality};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

// The library stores a flat album. Reject collisions before queuing any files.
pub(super) fn validate_album(
    name: &str,
    files: &[(String, String, u64, bool)],
) -> Result<(), String> {
    use crate::harvest::soulseek::native::safe_remote_leaf;
    if safe_remote_leaf(name).ok().as_deref() != Some(name)
        || name.trim_end_matches([' ', '.']).is_empty()
    {
        return Err("Invalid album directory".into());
    }
    if !files.iter().any(|file| file.3) {
        return Err("Album contains no audio tracks".into());
    }
    let mut names = std::collections::HashSet::new();
    for (_, path, _, _) in files {
        let leaf = safe_remote_leaf(path).map_err(|err| err.to_string())?;
        if !names.insert(leaf.to_lowercase()) {
            return Err(format!("Duplicate album filename: {leaf}"));
        }
    }
    Ok(())
}

impl DownloaderState {
    pub(super) fn confirm_album_selection(
        &mut self,
        job_id: Option<usize>,
        reporter: DownloadEventReporter,
    ) {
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
                all_to_download.push((default_peer.clone(), img.filename.clone(), img.size, false));
            }

            let album_dir_name = match chosen_cluster.directory.as_str() {
                "" | "Root" => "Album",
                name => name,
            };
            if let Err(err) = validate_album(album_dir_name, &all_to_download) {
                reporter.fail_transfer(job_id, err).await;
                return;
            }
            let total_items = all_to_download.len();
            let mut unique_peers = std::collections::HashSet::new();
            for (p, fname, sz, _) in &all_to_download {
                unique_peers.insert(p.clone());
                if let Err(err) = slsk.queue_download(p, fname, *sz).await {
                    reporter.fail_transfer(job_id, err).await;
                    return;
                }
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
            loop {
                if start_time.elapsed().as_secs() >= 3600 {
                    reporter
                        .fail_transfer(job_id, "Album download timed out")
                        .await;
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(1500)).await;

                if let Ok(transfers) = slsk.get_active_transfers().await {
                    let swarm_transfers: Vec<_> = transfers
                        .iter()
                        .filter(|t| unique_peers.contains(&t.username))
                        .collect();

                    let mut completed_count = 0;
                    let mut active_speed = 0.0;
                    for (p, fname, _, _) in &all_to_download {
                        if let Some(t) = swarm_transfers.iter().find(|t| {
                            t.username == *p && super::transfer_matches(&t.filename, fname)
                        }) {
                            if super::transfer_succeeded(&t.state) {
                                completed_count += 1;
                            } else if super::transfer_failed(&t.state) {
                                reporter
                                    .fail_transfer(
                                        job_id,
                                        format!("Album transfer failed for {fname}: {}", t.state),
                                    )
                                    .await;
                                return;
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
            let dest_album_dir = PathBuf::from(&home).join("Music").join(album_dir_name);
            if dest_album_dir.is_symlink() {
                reporter
                    .fail_transfer(job_id, "Album destination is a symbolic link")
                    .await;
                return;
            }
            let Ok(slsk_downloads) = slsk.get_downloads_dir().await else {
                reporter
                    .fail_transfer(job_id, "Cannot locate download directory")
                    .await;
                return;
            };
            let slsk_downloads = PathBuf::from(slsk_downloads);
            let mut audio_paths = Vec::new();
            let mut peer_cover_path = None;
            let never_cancel = AtomicBool::new(false);

            for (idx, (_, fname, size, is_audio)) in all_to_download.iter().enumerate() {
                let leaf = super::remote_leaf(fname);
                let Some(src) = find_file_recursive(&slsk_downloads, leaf) else {
                    reporter
                        .fail_transfer(
                            job_id,
                            format!("Missing or ambiguous downloaded file: {leaf}"),
                        )
                        .await;
                    return;
                };
                let dest = dest_album_dir.join(leaf);
                if let Err(err) =
                    atomic_stage_and_commit(&src, &dest, *size, &never_cancel, idx as u64)
                {
                    reporter
                        .fail_transfer(job_id, format!("Cannot save {leaf}: {err}"))
                        .await;
                    return;
                }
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

            enrich_and_tag_album_tracks(
                &dest_album_dir,
                album_dir_name,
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
    }
}
