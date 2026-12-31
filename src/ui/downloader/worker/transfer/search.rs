use super::super::events::DownloadEventReporter;
use crate::harvest::nicotine::{score_candidate, NicotineCandidate};
use crate::ui::downloader::state::DownloaderState;
use crate::ui::downloader::types::{
    build_deep_swarm_queries, clean_album_track_title, safe_truncate, DeepSearchUpdate,
    DownloadRequest, JobPhase,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

impl DownloaderState {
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

        let target = self
            .picker
            .pending_job_id
            .and_then(|id| self.queue.jobs.iter().find(|job| job.id == id))
            .map(|job| job.target());
        let artist = target
            .map_or(self.picker.target_artist.as_str(), |t| &t.artist)
            .trim();
        let mut title = target
            .map_or(self.picker.target_title.as_str(), |t| t.title())
            .trim()
            .to_owned();
        let mut album = target
            .map_or(self.picker.manual_entry_album.as_str(), |t| &t.album)
            .trim()
            .to_owned();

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
        let queries = build_deep_swarm_queries(artist, &title, &album, swarm_count);
        let filter_artist = artist.to_owned();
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
        self.picker.deep_search_attempt = bound_job_id
            .and_then(|id| self.queue.job(id))
            .map(|job| job.attempt);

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

        let soulseek = self.soulseek.clone();
        handle.spawn(async move {
            let slsk = &*soulseek;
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

                        let mut candidates: Vec<NicotineCandidate> = results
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
                        if !filter_artist.is_empty()
                            && candidates.iter().any(|c| c.matches_artist(&filter_artist))
                        {
                            candidates.retain(|c| c.matches_artist(&filter_artist));
                        }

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

    pub(in crate::ui::downloader) fn refine_search(
        &mut self,
        job_id: usize,
        request: DownloadRequest,
    ) {
        if let Some(job) = self.queue.jobs.iter_mut().find(|j| j.id == job_id) {
            let query = request.target.query();
            job.search.expanding = false;
            job.search.draft = None;
            job.display_name = request.label();
            if job.request.kind == crate::ui::downloader::RequestKind::Url {
                // Keep the original link available for direct fallback.
                job.resolved = Some(request.target);
            } else {
                job.resolved = None;
                job.request = request;
            }
            self.rehunt_soulseek(job_id, query);
        }
    }

    /// Re-hunts the Soulseek swarm with a custom user-supplied search query.
    pub fn rehunt_soulseek(&mut self, job_id: usize, custom_query: String) {
        let Some(idx) = self.queue.index(job_id) else {
            return;
        };
        let job = &mut self.queue.jobs[idx];
        let query = custom_query;
        let target_artist = job.target().artist.trim().to_owned();
        let target_title = job.target().title().trim().to_owned();
        let target_seeds = job.search.target_seeds;
        let search_duration_secs = job.search.duration_secs;
        job.attempt += 1;
        let reporter = DownloadEventReporter::new(self.tx.clone(), job.attempt);
        job.search.query = query.clone();
        let old_phase = std::mem::replace(&mut job.phase, JobPhase::Searching(0));
        if matches!(old_phase, JobPhase::AwaitingSelection(..)) {
            job.search.saved = Some(old_phase);
        }
        job.progress = 12.0;
        job.speed = "Re-hunting".into();
        job.spectral_verdict = None;
        self.queue.foreground = Some(job_id);
        self.status_message = format!(
            "Re-hunting Soulseek swarm with refined query: '{}' (Target: {} seeds, {}s)...",
            query, target_seeds, search_duration_secs
        );

        let soulseek = self.soulseek.clone();
        tokio::spawn(async move {
            let slsk = &*soulseek;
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
                                    JobPhase::Searching(lossless_count),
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
                        let rel_a = a.relevance_score(&target_artist, &target_title);
                        let rel_b = b.relevance_score(&target_artist, &target_title);
                        rel_b.cmp(&rel_a).then_with(|| {
                            b.score
                                .partial_cmp(&a.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                    });

                    let mut lossless: Vec<NicotineCandidate> = candidates
                        .iter()
                        .filter(|c| {
                            c.is_flac()
                                || c.filename.to_lowercase().ends_with(".flac")
                                || c.filename.to_lowercase().ends_with(".wav")
                        })
                        .cloned()
                        .collect();
                    if !target_artist.is_empty()
                        && lossless.iter().any(|c| c.matches_artist(&target_artist))
                    {
                        lossless.retain(|c| c.matches_artist(&target_artist));
                    }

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
        let reporter = DownloadEventReporter::new(self.tx.clone(), 0);
        let soulseek = self.soulseek.clone();
        tokio::spawn(async move {
            let slsk = &*soulseek;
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
