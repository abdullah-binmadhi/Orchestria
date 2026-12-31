//! Event reporting and UI state ingestion for background download, deep-search,
//! editor-preparation, and export workers.

use crate::harvest::nicotine::{score_candidate, NicotineCandidate};
use crate::ui::downloader::editor::ExportUpdate;
use crate::ui::downloader::library::TrackOrigin;
use crate::ui::downloader::state::{DownloaderState, EditorPrepUpdate};
use crate::ui::downloader::types::{
    safe_truncate, DeepSearchUpdate, DownloadTarget, DownloaderTab, JobPhase,
};
use tokio::sync::mpsc::Sender;

pub enum JobEvent {
    Progress(usize, u64, JobPhase, f32, String, String, Option<String>),
    Metadata {
        id: usize,
        attempt: u64,
        target: DownloadTarget,
    },
}

/// Thin typed wrapper over the downloader's job-progress channel so transfer workers
/// report structured status without touching UI state directly.
#[derive(Clone)]
pub struct DownloadEventReporter {
    tx: Sender<JobEvent>,
    attempt: u64,
}

impl DownloadEventReporter {
    pub fn new(tx: Sender<JobEvent>, attempt: u64) -> Self {
        Self { tx, attempt }
    }

    pub async fn report(
        &self,
        job_id: Option<usize>,
        phase: JobPhase,
        progress: f32,
        speed: impl Into<String>,
        eta: impl Into<String>,
        verdict: Option<String>,
    ) {
        if let Some(id) = job_id {
            let _ = self
                .tx
                .send(JobEvent::Progress(
                    id,
                    self.attempt,
                    phase,
                    progress,
                    speed.into(),
                    eta.into(),
                    verdict,
                ))
                .await;
        }
    }

    pub(super) async fn fail_transfer(&self, job_id: Option<usize>, error: impl std::fmt::Display) {
        let message = error.to_string();
        let phase = JobPhase::Failed(message.clone());
        if job_id.is_some() {
            self.report(job_id, phase, 0.0, "Failed", "--:--", Some(message))
                .await;
        } else {
            self.report_system(phase, 0.0, message).await;
        }
    }

    pub async fn report_system(&self, phase: JobPhase, progress: f32, verdict: impl Into<String>) {
        let _ = self
            .tx
            .send(JobEvent::Progress(
                0,
                0,
                phase,
                progress,
                "--".into(),
                "--:--".into(),
                Some(verdict.into()),
            ))
            .await;
    }
}

impl DownloaderState {
    pub fn poll_updates(&mut self) {
        // -2. Drain bounded background streaming TrackPlayer decode results for Library
        const MAX_ASYNC_RESULTS_PER_TICK: usize = 16;
        for _ in 0..MAX_ASYNC_RESULTS_PER_TICK {
            let Some(res) = self
                .player
                .poll_async_load_for_owner(crate::dsp::PlaybackOwner::Library)
            else {
                break;
            };
            match res.result {
                Ok(info) => {
                    self.active_lab_track = Some(res.path.clone());
                    self.active_album_context = self.library.find_album_track_context(&res.path);
                    self.status_message = format!(
                        "{}: '{}'{}",
                        if res.autoplay { "Playing" } else { "Loaded" },
                        info.title,
                        if res.autoplay {
                            ""
                        } else {
                            " (Paused — press Space to play)"
                        }
                    );
                }
                Err(e) => {
                    self.status_message = format!("Failed to load '{}': {}", res.path.display(), e);
                }
            }
        }

        // -1b. Drain whole-buffer Editor load / merge worker updates (separated from playback)
        let mut editor_update = None;
        let mut clear_editor_rx = false;
        if let Some(ref rx) = self.editor_prep_rx {
            match rx.try_recv() {
                Ok(upd) => {
                    editor_update = Some(upd);
                    clear_editor_rx = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    clear_editor_rx = true;
                }
            }
        }
        if clear_editor_rx {
            self.editor_prep_rx = None;
        }
        if let Some(upd) = editor_update {
            match upd {
                EditorPrepUpdate::LoadedTrack {
                    path,
                    title,
                    samples,
                    sample_rate,
                } => {
                    self.active_lab_track = Some(path.clone());
                    self.active_album_context = self.library.find_album_track_context(&path);
                    self.editor
                        .load_buffer(Some(path), title.clone(), samples, sample_rate);
                    self.sync_editor_to_player(false);
                    self.active_tab = DownloaderTab::Editor;
                    self.status_message = format!(
                        "Editor: Loaded '{}'. Set [A]/[B] markers, [T] Trim, [D] Cut, [L] Loop, [X] Export.",
                        title
                    );
                }
                EditorPrepUpdate::MergedTracks {
                    title,
                    samples,
                    sample_rate,
                    track_count,
                    transition_label,
                } => {
                    self.editor
                        .replace_with_merged_buffer(samples, title, sample_rate);
                    self.sync_editor_to_player(false);
                    self.status_message = format!(
                        "Merged {} tracks ({}) — length {:.1}s. Press [Space] to preview or [X] to export.",
                        track_count,
                        transition_label,
                        self.editor.duration_secs()
                    );
                }
                EditorPrepUpdate::Failed(msg) => {
                    self.status_message = msg;
                }
            }
        }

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
                ExportUpdate::Progress(msg) => {
                    self.export_modal.progress_msg = msg;
                }
                ExportUpdate::Completed(path, origin) => {
                    clear_export_rx = true;
                    self.export_modal.close();
                    self.library.register_file(&path, origin);
                    self.status_message =
                        format!("Exported to '{}'. Added to [2] Library.", path.display());
                }
                ExportUpdate::BatchCompleted(paths, album_name) => {
                    clear_export_rx = true;
                    self.export_modal.close();
                    let count = paths.len();
                    for p in &paths {
                        self.library
                            .origin_map
                            .insert(p.clone(), TrackOrigin::EqExport);
                    }
                    self.library.persist_index();
                    self.library.refresh();
                    self.status_message = format!(
                        "Batch exported {} EQ track(s) from '{}'.",
                        count, album_name
                    );
                }
                ExportUpdate::Failed(err) => {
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
            if !self.picker.is_open
                || upd_gen != expected_gen
                || upd_job != expected_job
                || self.picker.deep_search_attempt.is_some_and(|attempt| {
                    upd_job
                        .and_then(|id| self.queue.job(id))
                        .is_none_or(|job| job.attempt != attempt)
                })
            {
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
                    self.picker.deep_search_added_total =
                        self.picker.deep_search_added_total.saturating_add(added);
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

        while let Ok(event) = self.rx.try_recv() {
            let (id, attempt, mut phase, prog, speed, eta, verdict) = match event {
                JobEvent::Progress(id, attempt, phase, prog, speed, eta, verdict) => {
                    (id, attempt, phase, prog, speed, eta, verdict)
                }
                JobEvent::Metadata {
                    id,
                    attempt,
                    target,
                } => {
                    if let Some(job) = self
                        .queue
                        .jobs
                        .iter_mut()
                        .find(|j| j.id == id && j.attempt == attempt)
                    {
                        job.apply_metadata(target);
                        job.search.query = job.target().query();
                    }
                    continue;
                }
            };
            // Daemon lifecycle control events dispatched with job id 0
            if id == 0 {
                if let Some(ref msg) = verdict {
                    if msg == "SOULSEEK_RECONNECTED" {
                        self.active_soulseek_user =
                            crate::harvest::slskd::SlskdClient::detect_configured_username()
                                .or_else(|| {
                                    crate::harvest::nicotine::NicotineConfig::detect_local()
                                        .map(|c| c.username)
                                });
                        self.status_message =
                            "Soulseek swarm daemon successfully reconnected on port 5030."
                                .to_string();
                    } else if let Some(err) = msg.strip_prefix("SOULSEEK_FAILED:") {
                        self.status_message =
                            format!("Failed to reconnect Soulseek daemon: {}", err);
                    }
                }
                continue;
            }

            let Some(index) = self.queue.index(id) else {
                continue;
            };
            let job = &mut self.queue.jobs[index];
            if job.attempt != attempt
                || matches!(
                    job.phase,
                    JobPhase::Choosing(_)
                        | JobPhase::AwaitingSelection(..)
                        | JobPhase::AwaitingQueryOverride(_)
                )
            {
                continue;
            }
            let waiting = matches!(
                phase,
                JobPhase::AwaitingSelection(..) | JobPhase::AwaitingQueryOverride(_)
            );
            if let JobPhase::AwaitingSelection(candidates, files) = &mut phase {
                if job.search.expanding {
                    if let Some(JobPhase::AwaitingSelection(mut previous, mut peer_files)) =
                        job.search.saved.take()
                    {
                        merge_results(
                            &mut previous,
                            &mut peer_files,
                            std::mem::take(candidates),
                            std::mem::take(files),
                        );
                        *candidates = previous;
                        *files = peer_files;
                    }
                }
                if candidates.is_empty() {
                    phase = JobPhase::AwaitingQueryOverride(job.search.query.clone());
                } else {
                    job.search.found_at = Some(std::time::SystemTime::now());
                    job.search.saved = None;
                    if !job.search.expanding {
                        job.search.view = None;
                    }
                }
                job.search.expanding = false;
            }
            if matches!(phase, JobPhase::Completed) {
                job.search.saved = None;
                job.search.view = None;
            }
            if matches!(phase, JobPhase::Failed(_)) {
                job.search.expanding = false;
            }
            if waiting {
                job.search.draft = None;
                job.spectral_verdict = None;
            }
            {
                let became_complete = !matches!(job.phase, JobPhase::Completed)
                    && matches!(phase, JobPhase::Completed);
                job.phase = phase;
                job.progress = prog;
                job.speed = speed;
                job.eta = eta;
                let mut completed_path_for_lib: Option<std::path::PathBuf> = None;
                let mut completed_album_dir: Option<std::path::PathBuf> = None;
                if let Some(ref v) = verdict.filter(|_| !waiting) {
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
                                job.resolve_url_filename(&path);
                                completed_path_for_lib = Some(path.clone());
                                job.output_path = Some(path);
                            }
                        }
                    }
                }
                if became_complete {
                    if let Some(dir) = completed_album_dir {
                        self.library.register_album_dir(&dir);
                    } else if let Some(p) = completed_path_for_lib {
                        self.library.register_file(&p, TrackOrigin::Downloaded);
                    } else {
                        self.library.refresh();
                    }
                }
            }
            if waiting
                && self.queue.foreground == Some(id)
                && self.queue.selected_id == Some(id)
                && self.active_tab == DownloaderTab::Queue
                && !self.is_capturing_input()
            {
                self.open_job(id);
            }
        }

        // Bind completed jobs to their files when the worker did not supply a path.
        let to_heal: Vec<_> = self
            .queue
            .jobs
            .iter()
            .filter(|job| {
                matches!(job.phase, JobPhase::Completed)
                    && (job.output_path.is_none() || job.needs_url_title())
            })
            .filter_map(|job| self.find_audio_for_job(job).map(|path| (job.id, path)))
            .collect();

        for (id, path) in to_heal {
            if let Some(job) = self.queue.jobs.iter_mut().find(|j| j.id == id) {
                job.resolve_url_filename(&path);
                job.output_path = Some(path);
            }
        }
    }

    /// Merges newly discovered Soulseek candidates and peer files into the currently open picker,
    /// deduplicating strictly by `(username, filename)` while preserving the user's current row.
    pub fn merge_deep_search_results(
        &mut self,
        new_candidates: Vec<NicotineCandidate>,
        new_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    ) -> usize {
        let key = self.picker_selection();
        let index = self.picker.selected_idx;
        let added = merge_results(
            &mut self.picker.candidates,
            &mut self.picker.all_peer_files,
            new_candidates,
            new_files,
        );
        self.restore_picker_selection(key, index);
        if let Some(idx) = self
            .picker
            .pending_job_id
            .and_then(|id| self.queue.index(id))
        {
            if let JobPhase::Choosing(count) = &mut self.queue.jobs[idx].phase {
                *count = self.picker.candidates.len();
            }
        }
        added
    }
}

fn merge_results(
    candidates: &mut Vec<NicotineCandidate>,
    files: &mut Vec<crate::harvest::slskd::SlskdFileResult>,
    new_candidates: Vec<NicotineCandidate>,
    new_files: Vec<crate::harvest::slskd::SlskdFileResult>,
) -> usize {
    let mut seen_cand: std::collections::HashSet<(String, String)> = candidates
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
            candidates.push(c);
            added_candidates += 1;
        }
    }

    if added_candidates > 0 {
        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
    }

    let mut seen_files: std::collections::HashSet<(String, String)> = files
        .iter()
        .map(|f| (f.username.to_lowercase(), f.filename.to_lowercase()))
        .collect();
    for f in new_files {
        let key = (f.username.to_lowercase(), f.filename.to_lowercase());
        if seen_files.insert(key) {
            files.push(f);
        }
    }

    added_candidates
}
