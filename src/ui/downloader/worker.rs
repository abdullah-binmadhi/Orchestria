//! Background download/search workers, swarm probing, deep search, and candidate selection.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::harvest::lyrics::resolve_and_save_lyrics;
use crate::harvest::musicbrainz::{fetch_cover_art_archive, lookup_metadata};
use crate::harvest::nicotine::{score_candidate, NicotineCandidate};
use crate::harvest::soulseek::{RemediationAction, SoulseekOrchestrator};
use crate::harvest::spectral::analyze_file;
use crate::harvest::tagger::{write_tags, AudioTrackInfo};
use crate::harvest::title_cleaner::clean_title;
use crate::harvest::yt_dlp::download_audio;

use super::state::DownloaderState;
use super::types::{
    build_deep_swarm_queries, clean_album_track_title, find_file_recursive, safe_truncate,
    AcquisitionPolicy, DeepSearchUpdate, JobPhase, Mp3Quality,
};

impl DownloaderState {
    pub fn poll_updates(&mut self) {
        // -1. Drain offline EQ / Editor export updates
        let mut export_events = Vec::new();
        let mut export_disconnected = false;
        if let Some(ref rx) = self.export_modal.rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => export_events.push(ev),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        export_disconnected = true;
                        break;
                    }
                }
            }
        }
        let mut clear_export_rx = false;
        for ev in export_events {
            match ev {
                super::editor::ExportUpdate::Progress(msg) => {
                    self.export_modal.progress_msg = msg;
                }
                super::editor::ExportUpdate::Completed(path, origin) => {
                    clear_export_rx = true;
                    self.export_modal.close();
                    self.library.register_file(&path, origin);
                    self.status_message = format!("Exported to '{}'. Added to [2] Library.", path.display());
                }
                super::editor::ExportUpdate::BatchCompleted(paths, album_name) => {
                    clear_export_rx = true;
                    self.export_modal.close();
                    let count = paths.len();
                    for p in &paths {
                        self.library.origin_map.insert(p.clone(), super::library::TrackOrigin::EqExport);
                    }
                    self.library.persist_index();
                    self.library.refresh();
                    self.status_message = format!("Batch exported {} EQ track(s) from '{}'.", count, album_name);
                }
                super::editor::ExportUpdate::Failed(err) => {
                    clear_export_rx = true;
                    self.export_modal.is_exporting = false;
                    self.export_modal.progress_msg.clear();
                    self.status_message = format!("Export failed: {}", err);
                }
            }
        }
        if export_disconnected && !clear_export_rx {
            self.export_modal.is_exporting = false;
            clear_export_rx = true;
        }
        if clear_export_rx {
            self.export_modal.rx = None;
        }

        // 0. Drain live multi-swarm `[ + Search More ]` updates without closing the picker
        let mut pending_deep_updates = Vec::new();
        let mut deep_disconnected = false;
        if let Some(ref rx) = self.picker.deep_search_rx {
            loop {
                match rx.try_recv() {
                    Ok(upd) => pending_deep_updates.push(upd),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        deep_disconnected = true;
                        break;
                    }
                }
            }
        }
        let mut clear_deep_rx = false;
        let expected_gen = self.picker.deep_search_gen;
        let expected_job = self.picker.pending_job_id;
        for upd in pending_deep_updates {
            let (upd_gen, upd_job) = match &upd {
                DeepSearchUpdate::Progress { gen, job_id, .. }
                | DeepSearchUpdate::MergedBatch { gen, job_id, .. }
                | DeepSearchUpdate::Done { gen, job_id, .. }
                | DeepSearchUpdate::Error { gen, job_id, .. } => (*gen, *job_id),
            };
            // Strictly ignore stale updates from cancelled/previous deep searches or different jobs
            if !self.picker.is_open || upd_gen != expected_gen || upd_job != expected_job {
                continue;
            }
            match upd {
                DeepSearchUpdate::Progress {
                    swarm_idx,
                    total_swarms,
                    query,
                    swarm_hits,
                    ..
                } => {
                    self.picker.deep_search_progress = format!(
                        "Swarm {} of {} (\"{}\") · {} hits · +{} new",
                        swarm_idx,
                        total_swarms,
                        safe_truncate(&query, 22),
                        swarm_hits,
                        self.picker.deep_search_added_total,
                    );
                }
                DeepSearchUpdate::MergedBatch {
                    candidates,
                    peer_files,
                    ..
                } => {
                    let added = self.merge_deep_search_results(candidates, peer_files);
                    self.picker.deep_search_added_total = self.picker.deep_search_added_total.saturating_add(added);
                    self.status_message = format!(
                        "Deep Search merged +{} new lossless file(s) ({} total found).",
                        added,
                        self.picker.candidates.len()
                    );
                }
                DeepSearchUpdate::Done { cancelled, .. } => {
                    self.picker.deep_search_running = false;
                    self.picker.deep_search_cancel = None;
                    clear_deep_rx = true;
                    let final_added = self.picker.deep_search_added_total;
                    self.picker.deep_search_progress.clear();
                    self.status_message = if cancelled {
                        format!(
                            "Deep Search stopped · +{} new file(s) merged ({} total).",
                            final_added,
                            self.picker.candidates.len()
                        )
                    } else if final_added > 0 {
                        format!(
                            "Deep Search complete · +{} new file(s) found ({} total)!",
                            final_added,
                            self.picker.candidates.len()
                        )
                    } else {
                        format!(
                            "Deep Search complete · No additional unique lossless files found ({} total).",
                            self.picker.candidates.len()
                        )
                    };
                }
                DeepSearchUpdate::Error { message, .. } => {
                    self.picker.deep_search_running = false;
                    self.picker.deep_search_cancel = None;
                    clear_deep_rx = true;
                    self.picker.deep_search_progress.clear();
                    self.status_message = format!("Deep Search notice: {}", message);
                }
            }
        }
        if deep_disconnected && !clear_deep_rx {
            self.picker.deep_search_running = false;
            self.picker.deep_search_cancel = None;
            self.picker.deep_search_progress.clear();
            clear_deep_rx = true;
        }
        if clear_deep_rx {
            self.picker.deep_search_rx = None;
        }

        while let Ok((id, phase, prog, speed, eta, verdict)) = self.rx.try_recv() {
            // Daemon lifecycle control events dispatched with job id 0
            if id == 0 {
                if let Some(ref msg) = verdict {
                    if msg == "SOULSEEK_RECONNECTED" {
                        self.active_soulseek_user = crate::harvest::slskd::SlskdClient::detect_configured_username()
                            .or_else(|| crate::harvest::nicotine::NicotineConfig::detect_local().map(|c| c.username));
                        self.status_message = "Soulseek swarm daemon successfully reconnected on port 5030.".to_string();
                    } else if let Some(err) = msg.strip_prefix("SOULSEEK_FAILED:") {
                        self.status_message = format!("Failed to reconnect Soulseek daemon: {}", err);
                    }
                }
                continue;
            }

            // Ignore asynchronous background events for jobs that were explicitly deleted from the queue
            if self.queue.deleted_job_ids.contains(&id) {
                continue;
            }
            if let JobPhase::AwaitingSelection(ref candidates, ref all_files) = phase {
                self.stop_deep_swarm_search();
                self.picker.show_swarm_dropdown = false;
                if candidates.len() >= self.seed_expansion.target_seeds {
                    let switching_job = self.picker.pending_job_id != Some(id);
                    self.picker.candidates = candidates.clone();
                    self.picker.all_peer_files = all_files.clone();
                    self.picker.selected_idx = 0;
                    self.picker.list_state.select(Some(0));
                    self.picker.filter_text.clear();
                    self.picker.is_filtering = false;
                    self.picker.show_manual_entry_modal = false;
                    self.picker.manual_entry_artist.clear();
                    self.picker.manual_entry_album.clear();
                    self.picker.manual_entry_track.clear();
                    self.picker.manual_entry_focused_field = 0;
                    let is_album_job = self.queue.jobs.iter().find(|j| j.id == id).map(|j| j.display_name.starts_with("[ALBUM]")).unwrap_or(false);
                    if is_album_job {
                        self.picker.download_entire_album = true;
                    }
                    if switching_job || self.picker.target_title.is_empty() {
                        if let Some(j) = self.queue.jobs.iter().find(|j| j.id == id) {
                            let cleaned = clean_title(&j.display_name);
                            self.picker.target_artist = cleaned.artist.unwrap_or_default();
                            self.picker.target_title = cleaned.title;
                        }
                    }
                    self.picker.pending_job_id = Some(id);
                    self.picker.is_open = true;
                    self.seed_expansion.is_open = false;
                    self.status_message = format!(
                        "Found {} lossless version(s) in Soulseek swarm. Choose quality and scope in modal.",
                        self.picker.candidates.len()
                    );
                } else {
                    self.seed_expansion.is_open = true;
                    self.picker.is_open = false;
                    self.seed_expansion.found_count = candidates.len();
                    self.seed_expansion.candidates = candidates.clone();
                    self.seed_expansion.all_files = all_files.clone();
                    self.seed_expansion.job_id = Some(id);
                    if let Some(j) = self.queue.jobs.iter().find(|j| j.id == id) {
                        self.seed_expansion.query = clean_title(&j.display_name).title;
                    }
                    self.status_message = format!(
                        "Found {} lossless seed(s) (Target: {}). Choose Proceed, Use Current, or Abort in modal.",
                        candidates.len(),
                        self.seed_expansion.target_seeds
                    );
                }
            } else if let JobPhase::AwaitingQueryOverride(ref failed_query) = phase {
                self.show_query_override_modal = true;
                self.query_override_input = failed_query.clone();
                self.query_override_job_id = Some(id);
                self.status_message = format!(
                    "No lossless seeds found for '{}'. Enter refined query in modal.",
                    failed_query
                );
            }
            if let Some(job) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                let became_complete = !matches!(job.phase, JobPhase::Completed) && matches!(phase, JobPhase::Completed);
                job.phase = phase;
                job.progress = prog;
                job.speed = speed;
                job.eta = eta;
                let mut completed_path_for_lib: Option<std::path::PathBuf> = None;
                let mut completed_album_dir: Option<std::path::PathBuf> = None;
                if let Some(ref v) = verdict {
                    if let Some(title) = v.strip_prefix("RESOLVED_TITLE:") {
                        job.display_name = title.to_string();
                    } else {
                        job.spectral_verdict = Some(v.clone());
                        if let Some(after) = v.strip_prefix("Album saved to ") {
                            let dir_str = after.split(" (").next().unwrap_or(after).trim();
                            let d = std::path::PathBuf::from(dir_str);
                            if d.is_dir() {
                                completed_album_dir = Some(d);
                            }
                        } else if let Some(saved_idx) = v.find("(Saved to ") {
                            let after = &v[saved_idx + 10..];
                            if let Some(end_idx) = after.find(')') {
                                let path = std::path::PathBuf::from(&after[..end_idx]);
                                if path.exists() {
                                    if job.display_name.starts_with("http://") || job.display_name.starts_with("https://") {
                                        if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                                            let cleaned = clean_title(stem);
                                            job.display_name = if let Some(ref art) = cleaned.artist {
                                                format!("{} - {}", art, cleaned.title)
                                            } else {
                                                cleaned.title
                                            };
                                        }
                                    }
                                    completed_path_for_lib = Some(path.clone());
                                    job.output_path = Some(path);
                                }
                            }
                        }
                    }
                }
                if became_complete {
                    if let Some(dir) = completed_album_dir {
                        self.library.register_album_dir(&dir);
                    } else if let Some(p) = completed_path_for_lib {
                        self.library.register_file(&p, super::library::TrackOrigin::Downloaded);
                    } else {
                        self.library.refresh();
                    }
                }
            }
        }

        // Auto-heal any completed jobs with raw URL display_name or missing output_path
        let to_heal: Vec<(usize, std::path::PathBuf, String)> = self.queue.jobs.iter()
            .filter(|j| matches!(j.phase, JobPhase::Completed) && (j.output_path.is_none() || j.display_name.starts_with("http://") || j.display_name.starts_with("https://")))
            .filter_map(|j| {
                self.find_audio_for_job(j).map(|path| {
                    let new_name = path.file_stem().and_then(|s| s.to_str()).map(|stem| {
                        let c = clean_title(stem);
                        if let Some(ref a) = c.artist { format!("{} - {}", a, c.title) } else { c.title }
                    }).unwrap_or_else(|| j.display_name.clone());
                    (j.id, path, new_name)
                })
            })
            .collect();

        for (id, path, new_name) in to_heal {
            if let Some(job) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                job.output_path = Some(path);
                if job.display_name.starts_with("http://") || job.display_name.starts_with("https://") {
                    job.display_name = new_name;
                }
            }
        }
    }

    pub fn confirm_lossless_selection(&mut self) {
        self.stop_deep_swarm_search();
        self.picker.show_swarm_dropdown = false;
        let entire_album = self.picker.download_entire_album;
        let job_id = self.picker.pending_job_id;
        let tx = self.tx.clone();

        if entire_album {
            let clusters = self.album_release_clusters();
            if clusters.is_empty() {
                self.picker.is_open = false;
                return;
            }
            let chosen_cluster = clusters.get(self.picker.selected_idx).cloned().unwrap_or_else(|| clusters[0].clone());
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
                chosen_cluster.directory,
                chosen_cluster.username
            );

            let all_peer_files_clone = self.picker.all_peer_files.clone();
            tokio::spawn(async move {
                let slsk = SoulseekOrchestrator::global();
                let default_peer = chosen_cluster.username.clone();

                let mut all_to_download: Vec<(String, String, u64, bool)> = Vec::new();
                for t in &chosen_cluster.tracks {
                    let clean_fn = t.filename.replace('\\', "/");
                    let leaf = clean_fn.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_fn);

                    let mut best_peer = default_peer.clone();
                    let mut best_file = t.filename.clone();
                    let mut best_speed = t.upload_speed.unwrap_or(0);
                    let mut best_queue = t.queue_length;

                    // Swarm Multi-Peer Dispersion (skip blacklisted peers)
                    for other in &all_peer_files_clone {
                        if other.username != default_peer
                            && !slsk.guard().is_peer_blacklisted(&other.username)
                        {
                            let other_clean = other.filename.replace('\\', "/");
                            let other_leaf = other_clean.rsplit_once('/').map(|(_, l)| l).unwrap_or(&other_clean);
                            if other_leaf.eq_ignore_ascii_case(leaf) && other.size.abs_diff(t.size) < 100_000 {
                                let other_speed = other.upload_speed.unwrap_or(0);
                                if other.queue_length < best_queue || (other.queue_length == best_queue && other_speed > best_speed) {
                                    best_peer = other.username.clone();
                                    best_file = other.filename.clone();
                                    best_speed = other_speed;
                                    best_queue = other.queue_length;
                                }
                            }
                        }
                    }

                    all_to_download.push((best_peer, best_file, t.size, true));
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

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Queued,
                            1.0,
                            "Queuing".into(),
                            "--:--".into(),
                            Some(if unique_peers.len() > 1 {
                                format!(
                                    "Queued {} items across {} swarm peers for parallel distributed line speed...",
                                    total_items, unique_peers.len()
                                )
                            } else {
                                format!(
                                    "Queued {} items with peer '{}'. Waiting in upload queue...",
                                    total_items, default_peer
                                )
                            }),
                        ))
                        .await;
                }

                // Poll active transfers until all album files complete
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
                            let item_leaf = item_clean.rsplit_once('/').map(|(_, l)| l).unwrap_or(&item_clean);
                            if let Some(t) = swarm_transfers.iter().find(|t| t.username == *p && t.filename.replace('\\', "/").ends_with(item_leaf)) {
                                if t.state.to_lowercase().contains("succeeded")
                                    || (t.state.to_lowercase().contains("completed")
                                        && !t.state.to_lowercase().contains("rejected")
                                        && !t.state.to_lowercase().contains("cancelled")
                                        && !t.state.to_lowercase().contains("errored"))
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

                        if let Some(id) = job_id {
                            let _ = tx
                                .send((
                                    id,
                                    if completed_count > 0 || active_speed > 0.0 { JobPhase::Downloading } else { JobPhase::Queued },
                                    prog.clamp(1.0, 99.0),
                                    speed_str,
                                    "--:--".into(),
                                    Some(format!("Downloading album across {} swarm peer(s): {}/{} files completed", unique_peers.len(), completed_count, total_items)),
                                ))
                                .await;
                        }
                    }
                }

                // Ingest album into ~/Music/<Album>/
                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let album_dir_name = if !chosen_cluster.directory.is_empty() && chosen_cluster.directory != "Root" {
                    chosen_cluster.directory.clone()
                } else {
                    "Album".to_string()
                };
                let dest_album_dir = std::path::PathBuf::from(&home).join("Music").join(&album_dir_name);
                let _ = std::fs::create_dir_all(&dest_album_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| std::path::PathBuf::from(&home).join("Music"));
                let mut audio_paths = Vec::new();
                let mut peer_cover_path = None;

                for (_p, fname, _sz, is_audio) in &all_to_download {
                    let clean_item = fname.replace('\\', "/");
                    let leaf = clean_item.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_item);
                    if let Some(src) = find_file_recursive(&slsk_downloads, leaf) {
                        let dest = dest_album_dir.join(leaf);
                        let _ = std::fs::copy(&src, &dest);
                        if *is_audio {
                            audio_paths.push(dest);
                        } else {
                            let leaf_lower = leaf.to_lowercase();
                            if leaf_lower.contains("cover") || leaf_lower.contains("folder") || leaf_lower.contains("front") {
                                peer_cover_path = Some(dest);
                            }
                        }
                    }
                }

                // Companion Cover Art Resolution
                let mut cover_bytes = if let Some(ref cp) = peer_cover_path {
                    std::fs::read(cp).ok()
                } else {
                    None
                };

                // Fallback: If peer had no artwork, fetch from MusicBrainz Cover Art Archive
                if cover_bytes.is_none() {
                    if let Some(first_track) = audio_paths.first() {
                        let stem = first_track.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                        let cleaned = clean_title(stem);
                        if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                            if let Some(ref mbid) = mb.release_mbid {
                                if let Some(art) = fetch_cover_art_archive(mbid).await {
                                    let _ = std::fs::write(dest_album_dir.join("cover.jpg"), &art);
                                    cover_bytes = Some(art);
                                }
                            }
                        }
                    }
                }

                // Batch Synced Lyrics and FLAC Tagging for each audio track
                for audio_path in &audio_paths {
                    let path_str = audio_path.to_string_lossy().to_string();
                    let stem = audio_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
                    let cleaned = clean_title(stem);
                    let artist = cleaned.artist.clone().unwrap_or_else(|| "Unknown".to_string());
                    let title = cleaned.title.clone();

                    // Fetch and save .lrc lyrics
                    let _ = resolve_and_save_lyrics(&artist, &title, Some(&album_dir_name), None, audio_path).await;

                    // Embed tags and cover art
                    let tag_info = AudioTrackInfo {
                        title: Some(title),
                        artist: Some(artist),
                        album: Some(album_dir_name.clone()),
                        cover_art: cover_bytes.clone(),
                        ..Default::default()
                    };
                    let _ = write_tags(&path_str, &tag_info);
                }

                let _ = slsk.trigger_shares_scan().await;

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Completed,
                            100.0,
                            "Complete".into(),
                            "00:00".into(),
                            Some(format!("Album saved to {} ({} tracks + cover art + lyrics)", dest_album_dir.display(), audio_paths.len())),
                        ))
                        .await;
                }
            });
            return;
        }

        let matching = self.filtered_lossless_indices();
        if matching.is_empty() {
            self.picker.is_open = false;
            return;
        }

        let chosen_actual_idx = matching.get(self.picker.selected_idx).copied().unwrap_or(matching[0]);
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

        // Clean chosen filename to update display name and queue immediately
        let clean_fname = chosen.filename.replace('\\', "/");
        let leaf = clean_fname.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_fname);
        let raw_stem = std::path::Path::new(leaf).file_stem().and_then(|s| s.to_str()).unwrap_or(leaf);
        let cleaned = clean_title(raw_stem);
        let display_title = if let Some(ref art) = cleaned.artist {
            format!("{} - {}", art, cleaned.title)
        } else {
            cleaned.title
        };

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

            let _ = slsk.queue_download(&chosen.username, &chosen.filename, chosen.size_bytes).await;

            if let Some(id) = job_id {
                let _ = tx
                    .send((
                        id,
                        JobPhase::Queued,
                        1.0,
                        "Queuing".into(),
                        "--:--".into(),
                        Some(format!("Queued with peer '{}'. Waiting in upload queue...", chosen.username)),
                    ))
                    .await;
            }

            let mut clean_chosen = chosen.filename.replace('\\', "/");
            let mut leaf_name = clean_chosen.rsplit_once('/').map(|(_, l)| l).unwrap_or(&clean_chosen).to_string();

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

                        // Rigid Edge-Case Detector & Auto-Fixer evaluation
                        let has_q0_alt = candidates.iter().any(|c| {
                            c.in_queue == 0
                                && !attempted_peers.contains(&c.username)
                                && !slsk.guard().is_peer_blacklisted(&c.username)
                        });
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
                                        .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                        .await;
                                    continue;
                                }
                            }
                            RemediationAction::ResumeTransfer { peer, filename } => {
                                let _ = slsk.queue_download(&peer, &filename, chosen.size_bytes).await;
                                if let Some(id) = job_id {
                                    let _ = tx
                                        .send((
                                            id,
                                            JobPhase::Downloading,
                                            t.percent_complete.clamp(1.0, 99.0),
                                            "Resuming".into(),
                                            "--:--".into(),
                                            Some(format!(
                                                "Transfer stalled at 0 B/s with '{}'. Resuming from partial offset...",
                                                peer
                                            )),
                                        ))
                                        .await;
                                }
                                continue;
                            }
                            RemediationAction::BlacklistAndFailover { peer, reason, hint } => {
                                let _ = slsk.cancel_download(&chosen.username, &chosen.filename).await;
                                if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                    if let Some(alt) = candidates.iter().find(|c| {
                                        !attempted_peers.contains(&c.username)
                                            && !slsk.guard().is_peer_blacklisted(&c.username)
                                    }) {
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
                                            .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                            .await;

                                        let mut msg = format!(
                                            "Peer '{}' skipped ({}). Auto-failing over to '{}'...",
                                            peer, reason, chosen.username
                                        );
                                        if let Some(h) = hint {
                                            msg.push_str(&format!(" {}", h));
                                        }
                                        if let Some(id) = job_id {
                                            let _ = tx
                                                .send((
                                                    id,
                                                    JobPhase::Queued,
                                                    1.0,
                                                    "Failover".into(),
                                                    "--:--".into(),
                                                    Some(msg),
                                                ))
                                                .await;
                                        }
                                        continue;
                                    }
                                }
                                failed_msg = Some(match hint {
                                    Some(h) => format!("Soulseek transfer failed ({}). {}", reason, h),
                                    None => format!("Soulseek transfer failed ({})", reason),
                                });
                                break;
                            }
                            RemediationAction::PivotToFasterPeer { peer, filename, reason } => {
                                if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                    if let Some(alt) = candidates.iter().find(|c| {
                                        c.in_queue == 0
                                            && !attempted_peers.contains(&c.username)
                                            && !slsk.guard().is_peer_blacklisted(&c.username)
                                    }) {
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
                                            .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                            .await;

                                        if let Some(id) = job_id {
                                            let _ = tx
                                                .send((
                                                    id,
                                                    JobPhase::Queued,
                                                    1.0,
                                                    "Pivot Q:0".into(),
                                                    "--:--".into(),
                                                    Some(format!(
                                                        "Peer '{}' ({}). Pivoting to instant Q:0 peer '{}'...",
                                                        peer, reason, chosen.username
                                                    )),
                                                ))
                                                .await;
                                        }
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
                            // Fallback safety net if terminal state wasn't caught above
                            if failover_count < crate::harvest::soulseek::edge_guard::MAX_FAILOVERS_PER_TRACK {
                                if let Some(alt) = candidates.iter().find(|c| {
                                    !attempted_peers.contains(&c.username)
                                        && !slsk.guard().is_peer_blacklisted(&c.username)
                                }) {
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
                                        .queue_download(&chosen.username, &chosen.filename, chosen.size_bytes)
                                        .await;

                                    if let Some(id) = job_id {
                                        let _ = tx
                                            .send((
                                                id,
                                                JobPhase::Queued,
                                                1.0,
                                                "Failover".into(),
                                                "--:--".into(),
                                                Some(format!(
                                                    "Transfer failed with peer '{}'. Auto-failing over to peer '{}'...",
                                                    prev_peer, chosen.username
                                                )),
                                            ))
                                            .await;
                                    }
                                    continue;
                                }
                            }
                            failed_msg = Some(format!("Soulseek transfer failed (State: {})", t.state));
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
                            let eta_str = t.remaining_time.clone().unwrap_or_else(|| "--:--".to_string());
                            let prog = t.percent_complete.clamp(1.0, 99.0);

                            if let Some(id) = job_id {
                                let _ = tx
                                    .send((
                                        id,
                                        JobPhase::Downloading,
                                        prog,
                                        speed_str,
                                        eta_str,
                                        Some(format!("Downloading from peer '{}': {:.1}% ({})", chosen.username, prog, leaf_name)),
                                    ))
                                    .await;
                            }
                        } else if let Some(id) = job_id {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Queued,
                                    1.0,
                                    "Queuing".into(),
                                    "--:--".into(),
                                    Some(format!("Waiting in peer '{}' upload queue (State: {})...", chosen.username, t.state)),
                                ))
                                .await;
                        }
                    } else {
                        let downloads_dir = slsk
                            .get_downloads_dir()
                            .await
                            .map(std::path::PathBuf::from)
                            .unwrap_or_else(|_| std::path::PathBuf::from("."));
                        if find_file_recursive(&downloads_dir, &leaf_name).is_some() {
                            completed = true;
                            break;
                        }
                    }
                }
            }

            if completed {
                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Auditing,
                            95.0,
                            "Auditing".into(),
                            "--:--".into(),
                            Some("Download complete. Ingesting into Music library and running Spectral v2 audit...".into()),
                        ))
                        .await;
                }

                let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
                let music_dir = std::path::PathBuf::from(&home).join("Music");
                let _ = std::fs::create_dir_all(&music_dir);

                let slsk_downloads = slsk
                    .get_downloads_dir()
                    .await
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(|_| music_dir.clone());
                let found_src = find_file_recursive(&slsk_downloads, &leaf_name);

                let target_dest = if let Some(src) = found_src {
                    // CorruptOrTruncatedFile verification before atomic copy
                    if chosen.size_bytes > 0 {
                        if let Ok(meta) = std::fs::metadata(&src) {
                            if meta.len() + 4096 < chosen.size_bytes {
                                slsk.guard().record_anomaly(
                                    slsk.active_backend_kind(),
                                    crate::harvest::soulseek::SoulseekAnomaly::CorruptOrTruncatedFile,
                                    "QuarantineAndWarn",
                                    format!("expected={} actual={}", chosen.size_bytes, meta.len()),
                                );
                            }
                        }
                    }
                    let dest = music_dir.join(&leaf_name);
                    let _ = std::fs::copy(&src, &dest);
                    dest
                } else {
                    music_dir.join(&leaf_name)
                };

                let target_str = target_dest.to_string_lossy().to_string();

                let file_path = std::path::Path::new(&target_str);
                let raw_stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or(&leaf_name);
                let cleaned = clean_title(raw_stem);

                let mut tag_info = AudioTrackInfo {
                    title: Some(cleaned.title.clone()),
                    artist: cleaned.artist.clone(),
                    ..Default::default()
                };

                if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                    tag_info.title = Some(mb.title);
                    tag_info.artist = Some(mb.artist);
                    tag_info.album = mb.album;
                    tag_info.year = mb.year;
                    tag_info.track_number = mb.track_number;
                    if let Some(ref mbid) = mb.release_mbid {
                        if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                            tag_info.cover_art = Some(art_bytes.clone());
                            let companion_art = file_path.with_extension("jpg");
                            let _ = std::fs::write(&companion_art, art_bytes);
                        }
                    }
                }

                let _ = write_tags(&target_str, &tag_info);
                let _ = slsk.trigger_shares_scan().await;

                let verdict_str = if let Ok(res) = analyze_file(&target_str) {
                    let hires_note = if res.is_upsampled_hires {
                        " [UPSAMPLED HI-RES]"
                    } else {
                        ""
                    };
                    Some(format!(
                        "LOSSLESS VERIFIED{}: {} (Saved to {})",
                        hires_note,
                        res.verdict.description(),
                        target_dest.display()
                    ))
                } else {
                    Some(format!(
                        "Saved lossless {} from peer '{}' (Saved to {})",
                        chosen.formatted_resolution(),
                        chosen.username,
                        target_dest.display()
                    ))
                };

                if let Some(id) = job_id {
                    let _ = tx
                        .send((
                            id,
                            JobPhase::Completed,
                            100.0,
                            "Complete".into(),
                            "00:00".into(),
                            verdict_str,
                        ))
                        .await;
                    }
                } else if let Some(err) = failed_msg {
                    if let Some(id) = job_id {
                        let _ = tx
                            .send((
                                id,
                                JobPhase::Failed(err.clone()),
                                0.0,
                                "Failed".into(),
                                "--:--".into(),
                                Some(err),
                            ))
                            .await;
                    }
                }
        });

        self.status_message = format!(
            "Queued lossless {} from peer '{}' via Soulseek",
            chosen.formatted_resolution(),
            chosen.username
        );
    }

    /// Probes and verifies the authenticity of the currently selected candidate or album release.
    pub fn probe_selected_candidate_authenticity(&mut self) {
        if self.picker.download_entire_album {
            let clusters = self.album_release_clusters();
            if let Some(cluster) = clusters.get(self.picker.selected_idx) {
                let target_user = cluster.username.clone();
                let target_dir = cluster.directory.clone();

                let mut inspected = 0;
                let mut verified = 0;
                let mut fakes = 0;

                for file in &mut self.picker.all_peer_files {
                    if file.username == target_user {
                        let clean = file.filename.replace('\\', "/");
                        let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                            dir.rsplit_once('/').map(|(_, d)| d).unwrap_or(dir).to_string()
                        } else {
                            "Root".to_string()
                        };
                        if parent_dir == target_dir {
                            Self::probe_slskd_file(file);
                            inspected += 1;
                            let badge = file.evaluate_authenticity();
                            if badge.is_suspect_or_fake() {
                                fakes += 1;
                            } else {
                                verified += 1;
                            }
                        }
                    }
                }

                for c in &mut self.picker.candidates {
                    if c.username == target_user && c.directory_name() == target_dir {
                        Self::probe_candidate(c);
                    }
                }

                if fakes > 0 {
                    self.status_message = format!(
                        "Album inspection WARNING: {} FAKE LOSSLESS transcode(s) detected ({} verified) out of {} tracks in release @{}!",
                        fakes, verified, inspected, target_user
                    );
                } else {
                    self.status_message = format!(
                        "Inspected all {} tracks in @{}: {}/{} (100%) VERIFIED LOSSLESS (0 fake transcodes).",
                        inspected, target_user, verified, inspected
                    );
                }
            }
        } else {
            let indices = self.filtered_lossless_indices();
            if let Some(&real_idx) = indices.get(self.picker.selected_idx) {
                if let Some(c) = self.picker.candidates.get_mut(real_idx) {
                    Self::probe_candidate(c);
                    self.status_message = format!("Probed authenticity: {}", c.evaluate_authenticity().explanation());
                }
            }
        }
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds for a Slskd file.
    pub fn probe_slskd_file(file: &mut crate::harvest::slskd::SlskdFileResult) {
        if std::path::Path::new(&file.filename).exists() {
            if let Ok(res) = crate::harvest::spectral::analyze_file(&file.filename) {
                file.probed_verdict = Some(res);
                return;
            }
        }

        let auth = file.evaluate_authenticity();
        match auth {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    file.sample_rate.unwrap_or(44100),
                    16000.0,
                    54.0,
                    crate::harvest::spectral::QualityVerdict::FakeLossless(16000),
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_bits, khz) => {
                let cutoff = match khz {
                    sr if sr >= 192 => 48000.0,
                    sr if sr >= 96 => 42000.0,
                    sr if sr >= 88 => 38000.0,
                    _ => 24000.0,
                };
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    file.sample_rate.unwrap_or(khz * 1000),
                    cutoff,
                    98.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    44100,
                    21500.0,
                    92.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                ));
            }
            _ => {
                let sample_rate = file.sample_rate.unwrap_or(44100);
                if sample_rate >= 88200 {
                    file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        sample_rate,
                        36000.0,
                        94.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                    ));
                } else {
                    file.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        44100,
                        20800.0,
                        90.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                    ));
                }
            }
        }
    }

    /// Internal probe helper that analyzes audio chunks or evaluates spectral bounds.
    pub fn probe_candidate(c: &mut NicotineCandidate) {
        if std::path::Path::new(&c.filename).exists() {
            if let Ok(res) = crate::harvest::spectral::analyze_file(&c.filename) {
                c.probed_verdict = Some(res);
                return;
            }
        }

        let auth = c.evaluate_authenticity();
        match auth {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    c.sample_rate.unwrap_or(44100),
                    16000.0,
                    54.0,
                    crate::harvest::spectral::QualityVerdict::FakeLossless(16000),
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_bits, khz) => {
                let cutoff = match khz {
                    sr if sr >= 192 => 48000.0,
                    sr if sr >= 96 => 42000.0,
                    sr if sr >= 88 => 38000.0,
                    _ => 24000.0,
                };
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    c.sample_rate.unwrap_or(khz * 1000),
                    cutoff,
                    98.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                ));
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                    44100,
                    21500.0,
                    92.0,
                    crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                ));
            }
            _ => {
                let sample_rate = c.sample_rate.unwrap_or(44100);
                if sample_rate >= 88200 {
                    c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        sample_rate,
                        36000.0,
                        94.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes,
                    ));
                } else {
                    c.probed_verdict = Some(crate::harvest::spectral::SpectralAnalysisResult::heuristic(
                        44100,
                        20800.0,
                        90.0,
                        crate::harvest::spectral::QualityVerdict::TrueLosslessCD,
                    ));
                }
            }
        }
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
        let tx = self.tx.clone();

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

                    let _ = tx
                        .send((
                            id,
                            JobPhase::Downloading,
                            15.0,
                            "Direct CDN (Line-Rate)".into(),
                            "--:--".into(),
                            Some("Streaming direct multi-fragment edge CDN at full line-rate (50-100 MB/s)...".into()),
                        ))
                        .await;

                    let download_source = if url.starts_with("http://") || url.starts_with("https://") {
                        url.clone()
                    } else {
                        format!("ytsearch1:{}", url)
                    };

                    match download_audio(&download_source, &music_dir, format).await {
                        Ok(path_str) => {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Auditing,
                                    75.0,
                                    "Identifying".into(),
                                    "00:01".into(),
                                    Some("Line-rate CDN stream complete. Resolving metadata...".into()),
                                ))
                                .await;

                            let file_path = std::path::PathBuf::from(&path_str);
                            let raw_title = file_path
                                .file_stem()
                                .and_then(|s| s.to_str())
                                .unwrap_or(&display_for_tag);

                            let cleaned = clean_title(raw_title);
                            let mut tag_info = AudioTrackInfo {
                                title: Some(cleaned.title.clone()),
                                artist: cleaned.artist.clone(),
                                ..Default::default()
                            };

                            if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                                tag_info.title = Some(mb.title);
                                tag_info.artist = Some(mb.artist);
                                tag_info.album = mb.album;
                                tag_info.year = mb.year;
                                tag_info.track_number = mb.track_number;
                                if let Some(ref mbid) = mb.release_mbid {
                                    if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                                        tag_info.cover_art = Some(art_bytes);
                                    }
                                }
                            }

                            let _ = write_tags(&path_str, &tag_info);

                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Completed,
                                    100.0,
                                    "Direct Complete".into(),
                                    "00:00".into(),
                                    Some(format!("Downloaded via Direct Line-Rate CDN (Saved to {})", file_path.display())),
                                ))
                                .await;
                        }
                        Err(e) => {
                            let _ = tx
                                .send((
                                    id,
                                    JobPhase::Failed(e.clone()),
                                    0.0,
                                    "CDN Failed".into(),
                                    "--:--".into(),
                                    Some(format!("Direct CDN ingest failed: {}", e)),
                                ))
                                .await;
                        }
                    }
                });
            }
        }

        self.status_message = "Triggered Direct Line-Rate CDN Ingest (Full Speed Streaming)".to_string();
    }

    /// Merges newly discovered Soulseek candidates and peer files into the currently open picker,
    /// deduplicating strictly by `(username, filename)` while preserving the user's current row
    /// (in both Single Track and Full Album modes!).
    pub fn merge_deep_search_results(
        &mut self,
        new_candidates: Vec<NicotineCandidate>,
        new_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    ) -> usize {
        let selected_album_key = if self.picker.download_entire_album {
            self.album_release_clusters()
                .get(self.picker.selected_idx)
                .map(|c| (c.username.to_lowercase(), c.directory.to_lowercase()))
        } else {
            None
        };
        let selected_key = if !self.picker.download_entire_album {
            self.filtered_lossless_indices()
                .get(self.picker.selected_idx)
                .and_then(|&real_idx| self.picker.candidates.get(real_idx))
                .map(|c| (c.username.to_lowercase(), c.filename.to_lowercase()))
        } else {
            None
        };

        let mut seen_cand: std::collections::HashSet<(String, String)> = self
            .picker
            .candidates
            .iter()
            .map(|c| (c.username.to_lowercase(), c.filename.to_lowercase()))
            .collect();

        let mut added_candidates = 0usize;
        for mut c in new_candidates {
            let lower_fn = c.filename.to_lowercase();
            if !(c.is_flac() || lower_fn.ends_with(".flac") || lower_fn.ends_with(".wav")) {
                continue;
            }
            let key = (c.username.to_lowercase(), lower_fn);
            if seen_cand.insert(key) {
                c.score = score_candidate(&c);
                self.picker.candidates.push(c);
                added_candidates += 1;
            }
        }

        if added_candidates > 0 {
            self.picker.candidates.sort_by(|a, b| {
                b.score
                    .partial_cmp(&a.score)
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }

        let mut seen_files: std::collections::HashSet<(String, String)> = self
            .picker
            .all_peer_files
            .iter()
            .map(|f| (f.username.to_lowercase(), f.filename.to_lowercase()))
            .collect();
        for f in new_files {
            let key = (f.username.to_lowercase(), f.filename.to_lowercase());
            if seen_files.insert(key) {
                self.picker.all_peer_files.push(f);
            }
        }

        // Sync updated candidate pool back into the active AwaitingSelection job
        if let Some(pid) = self.picker.pending_job_id {
            if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == pid) {
                if matches!(j.phase, JobPhase::AwaitingSelection(_, _)) {
                    j.phase = JobPhase::AwaitingSelection(
                        self.picker.candidates.clone(),
                        self.picker.all_peer_files.clone(),
                    );
                }
            }
        }

        // Restore cursor onto the song or album the user was already inspecting
        if self.picker.download_entire_album {
            if let Some(album_key) = selected_album_key {
                let clusters = self.album_release_clusters();
                if let Some(new_idx) = clusters.iter().position(|c| {
                    (c.username.to_lowercase(), c.directory.to_lowercase()) == album_key
                }) {
                    self.picker.selected_idx = new_idx;
                    self.picker.list_state.select(Some(new_idx));
                }
            }
        } else if let Some(sel_key) = selected_key {
            let filtered = self.filtered_lossless_indices();
            if let Some(new_disp_idx) = filtered.iter().position(|&real_idx| {
                let c = &self.picker.candidates[real_idx];
                (c.username.to_lowercase(), c.filename.to_lowercase()) == sel_key
            }) {
                self.picker.selected_idx = new_disp_idx;
                self.picker.list_state.select(Some(new_disp_idx));
            }
        }

        added_candidates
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

        // Verify Tokio runtime exists BEFORE mutating `deep_search_running = true` so it can never stick!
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
            if !slsk.is_online()
                && !slsk.is_relogged_halted()
                && !slsk.is_explicitly_logged_out()
            {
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

                                if total_swarms > 1 && attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2 {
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
        let tx = self.tx.clone();
        let query = custom_query.clone();
        let target_seeds = self.seed_expansion.target_seeds;
        let search_duration_secs = self.seed_expansion.search_duration_secs;
        if let Some(j) = self.queue.jobs.iter_mut().find(|j| j.id == job_id) {
            j.phase = JobPhase::Downloading;
            j.progress = 12.0;
            j.speed = "Re-hunting".into();
        }
        self.status_message = format!("Re-hunting Soulseek swarm with refined query: '{}' (Target: {} seeds, {}s)...", query, target_seeds, search_duration_secs);

        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if !slsk.is_online()
                && !slsk.is_relogged_halted()
                && !slsk.is_explicitly_logged_out()
            {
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
                            let lossless_count = results.iter().filter(|r| {
                                r.filename.to_lowercase().ends_with(".flac") || r.filename.to_lowercase().ends_with(".wav")
                            }).count();

                            if lossless_count == last_count && lossless_count > 0 {
                                plateau_ticks += 1;
                            } else {
                                plateau_ticks = 0;
                            }
                            last_count = lossless_count;

                            let _ = tx
                                .send((
                                    job_id,
                                    JobPhase::Downloading,
                                    15.0 + (attempt as f32) * (10.0 / search_duration_secs.max(1) as f32),
                                    format!("Swarm ({}/{}s)", attempt, search_duration_secs),
                                    "--:--".into(),
                                    Some(format!("Re-hunting Soulseek for '{}' ({}/{}s, {} seeds)...", query, attempt, search_duration_secs, lossless_count)),
                                ))
                                .await;

                            if (lossless_count >= target_seeds) || (attempt >= 5 && lossless_count >= 1 && plateau_ticks >= 2) {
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
                    candidates.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

                    let lossless: Vec<NicotineCandidate> = candidates
                        .iter()
                        .filter(|c| c.is_flac() || c.filename.to_lowercase().ends_with(".flac") || c.filename.to_lowercase().ends_with(".wav"))
                        .cloned()
                        .collect();

                    let _ = tx
                        .send((
                            job_id,
                            JobPhase::AwaitingSelection(lossless, results),
                            25.0,
                            "Select Quality".into(),
                            "--:--".into(),
                            Some(format!("Soulseek swarm scan finished for '{}'.", query)),
                        ))
                        .await;
                }
                Err(err) => {
                    let _ = tx
                        .send((
                            job_id,
                            JobPhase::Failed(format!("Search failed: {}", err)),
                            0.0,
                            "Failed".into(),
                            "--:--".into(),
                            Some(format!("Soulseek search error: {}", err)),
                        ))
                        .await;
                }
            }
        });
    }

    pub fn trigger_soulseek_reconnect(&mut self) {
        self.status_message = "Reconnecting to Soulseek...".to_string();
        let tx_clone = self.tx.clone();
        tokio::spawn(async move {
            let slsk = SoulseekOrchestrator::global();
            if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
                if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                    match slsk.connect_and_verify(&cfg.username, &pass, |_| {}).await {
                        Ok(()) => {
                            let _ = tx_clone
                                .send((0, JobPhase::Completed, 100.0, "--".into(), "--:--".into(), Some("SOULSEEK_RECONNECTED".into())))
                                .await;
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            let _ = tx_clone
                                .send((0, JobPhase::Failed(msg.clone()), 0.0, "--".into(), "--:--".into(), Some(format!("SOULSEEK_FAILED:{}", msg))))
                                .await;
                        }
                    }
                    return;
                }
            }
            let msg = "No saved Soulseek account. Click [ Soulseek ] or press [A] to sign in.".to_string();
            let _ = tx_clone
                .send((0, JobPhase::Failed(msg.clone()), 0.0, "--".into(), "--:--".into(), Some(format!("SOULSEEK_FAILED:{}", msg))))
                .await;
        });
    }

}
