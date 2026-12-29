use super::super::events::DownloadEventReporter;
use super::super::policy::select_best_peer_for_track;
use super::super::tagging::enrich_and_tag_album_tracks;
use super::atomic_stage_and_commit;
use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{find_file_recursive, AcquisitionPolicy, JobPhase, Mp3Quality};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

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
                            t.username == *p && t.filename.replace('\\', "/").ends_with(item_leaf)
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
                    if atomic_stage_and_commit(&src, &dest, 0, &never_cancel, idx as u64).is_ok() {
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
    }
}
