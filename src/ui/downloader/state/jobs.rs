use super::{BatchQueueState, DownloaderState};
use crate::ui::downloader::library::is_audio_file;
use crate::ui::downloader::types::{DownloadJob, DownloaderTab, JobPhase, RequestKind};

impl BatchQueueState {
    pub fn index(&self, id: usize) -> Option<usize> {
        self.jobs.iter().position(|job| job.id == id)
    }

    pub fn job(&self, id: usize) -> Option<&DownloadJob> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn selected_index(&self) -> Option<usize> {
        self.selected_id.and_then(|id| self.index(id))
    }

    pub fn selected(&self) -> Option<&DownloadJob> {
        self.selected_id.and_then(|id| self.job(id))
    }

    pub fn select(&mut self, id: usize) -> bool {
        let Some(index) = self.index(id) else {
            return false;
        };
        self.foreground = None;
        self.selected_id = Some(id);
        self.list_state.select(Some(index));
        true
    }

    pub fn push(&mut self, job: DownloadJob) {
        let id = job.id;
        self.next_job_id = self.next_job_id.max(id + 1);
        self.jobs.push(job);
        self.select(id);
        self.foreground = Some(id);
    }
}

impl DownloaderState {
    pub fn cancel_auto_open(&mut self) {
        self.queue.foreground = None;
    }

    pub fn open_job(&mut self, id: usize) {
        if self.queue.job(id).is_none() {
            self.status_message = format!("Job #{id} is no longer in the queue.");
            return;
        }
        if self.picker.is_open && self.picker.pending_job_id != Some(id) {
            self.close_picker();
        }
        self.queue.select(id);
        self.active_tab = DownloaderTab::Queue;
        let Some(job) = self.queue.selected() else {
            return;
        };
        match &job.phase {
            JobPhase::AwaitingSelection(c, _)
                if !c.is_empty()
                    && (c.len() >= job.search.target_seeds || job.search.view.is_some()) =>
            {
                self.open_picker_for_job(id);
            }
            JobPhase::AwaitingSelection(c, _) if !c.is_empty() => {
                let seed = &mut self.seed_expansion;
                seed.is_open = true;
                seed.job_id = Some(id);
                seed.found_count = c.len();
                seed.target_seeds = job.search.target_seeds;
                seed.duration_secs = job.search.duration_secs;
                seed.search_duration_secs = job.search.duration_secs;
                seed.time_input = seed.duration_secs.to_string();
            }
            JobPhase::AwaitingSelection(_, _) | JobPhase::AwaitingQueryOverride(_) => {
                self.show_query_override_modal = true;
                self.query_override_job_id = Some(id);
                let fallback_query = match &job.phase {
                    JobPhase::AwaitingQueryOverride(q) if !q.trim().is_empty() => q.clone(),
                    _ if !job.search.query.trim().is_empty() => job.search.query.clone(),
                    _ => job.target().query(),
                };
                self.query_override_input = job.search.draft.clone().unwrap_or(fallback_query);
            }
            JobPhase::Completed => {
                self.active_tab = DownloaderTab::Visuals;
                self.load_selected_track_into_player();
            }
            JobPhase::Choosing(_) => {}
            _ => {
                self.details_job_id = Some(id);
                self.details_scroll = 0;
            }
        }
    }

    pub(in crate::ui::downloader) fn restore_saved_results(&mut self, id: usize) {
        let Some(idx) = self.queue.index(id) else {
            return;
        };
        let job = &mut self.queue.jobs[idx];
        let Some(saved) = job.search.saved.take() else {
            return;
        };
        job.phase = saved;
        job.spectral_verdict = None;
        job.selected_file = None;
        job.search.expanding = false;
        self.details_job_id = None;
        self.show_query_override_modal = false;
        self.query_override_job_id = None;
        self.open_job(id);
    }

    pub fn click_queue(&mut self, col: u16, row: u16) {
        let Some(id) = self.queue_row_at(col, row) else {
            self.queue.last_click = None;
            return;
        };
        let now = std::time::Instant::now();
        let double = self.queue.last_click.is_some_and(|(time, prev, x, y)| {
            prev == id
                && now.duration_since(time).as_millis() <= 450
                && x.abs_diff(col) <= 2
                && y == row
        });
        let action = self.hitboxes.queue_actions.iter().any(|&(rect, job)| {
            job == id && crate::ui::keybinds_modal::rect_contains(rect, col, row)
        });
        if double || action {
            self.queue.last_click = None;
            self.open_job(id);
        } else if self.queue.select(id) {
            self.queue.last_click = Some((now, id, col, row));
        }
    }

    /// Deletes the currently selected search or download job from the queue.
    pub fn delete_selected_job(&mut self) {
        if self.queue.jobs.is_empty() {
            self.status_message = "No search or download jobs in queue to delete.".to_string();
            return;
        }

        if let Some(id) = self.queue.selected_id {
            self.delete_job(id);
        }
    }

    pub fn delete_job(&mut self, id: usize) {
        let Some(idx) = self.queue.index(id) else {
            self.status_message = format!("Job #{id} is no longer in the queue.");
            return;
        };
        let selected = self.queue.selected_id;
        if self.details_job_id == Some(id) {
            self.details_job_id = None;
        }
        if self.queue.foreground == Some(id) {
            self.queue.foreground = None;
        }
        let removed = self.queue.jobs.remove(idx);

        // If the deleted job was currently awaiting selection or seed expansion, dismiss the modal
        if self.picker.pending_job_id == Some(removed.id) {
            self.picker.clear_stale_data();
            self.picker.list_state.select(None);
        }
        if self.seed_expansion.job_id == Some(removed.id) {
            self.seed_expansion.close_and_clear();
        }
        if self.query_override_job_id == Some(removed.id) {
            self.show_query_override_modal = false;
            self.query_override_job_id = None;
        }

        if selected == Some(id) {
            self.queue.selected_id = self
                .queue
                .jobs
                .get(idx)
                .or_else(|| self.queue.jobs.last())
                .map(|job| job.id);
        }
        self.queue.list_state.select(self.queue.selected_index());
        self.hitboxes.queue_row_rects.retain(|&(_, job)| job != id);
        self.hitboxes.queue_actions.retain(|&(_, job)| job != id);

        self.status_message = format!("Deleted job #{}: {}", removed.id, removed.display_name);
    }

    /// Locates the downloaded audio file associated with a job.
    pub fn find_audio_for_job(&self, job: &DownloadJob) -> Option<std::path::PathBuf> {
        if let Some(ref p) = job.output_path {
            if p.exists() {
                return Some(p.clone());
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let music_dir = std::path::PathBuf::from(home).join("Music");
        let clean_name = job
            .selected_file
            .as_deref()
            .map(|file| file.rsplit(['/', '\\']).next().unwrap_or(file))
            .unwrap_or(&job.display_name)
            .trim();
        let is_url = job.request.kind == RequestKind::Url;

        // If job originated from a YouTube URL, extract the video ID (e.g. ?v=... or youtu.be/...)
        let video_id_opt = if job.request.source.contains("watch?v=") {
            job.request
                .source
                .split("watch?v=")
                .nth(1)
                .and_then(|v| v.split('&').next())
                .filter(|id| !id.is_empty())
        } else if job.request.source.contains("youtu.be/") {
            job.request
                .source
                .split("youtu.be/")
                .nth(1)
                .and_then(|v| v.split('?').next())
                .filter(|id| !id.is_empty())
        } else {
            None
        };

        // 1. Check top-level Music dir
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if matches!(ext, "mp3" | "flac" | "m4a" | "wav" | "aac" | "opus") {
                        if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                            if let Some(vid) = video_id_opt {
                                if file_name.contains(vid) {
                                    return Some(p);
                                }
                            }
                            if !is_url {
                                if file_name
                                    .to_lowercase()
                                    .contains(&clean_name.to_lowercase())
                                    || clean_name
                                        .to_lowercase()
                                        .contains(&file_name.to_lowercase())
                                {
                                    return Some(p);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Search subdirectories inside Music dir (and resolve album folders like `[ALBUM] K1 (2025)`)
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            let clean_lower = clean_name.to_lowercase();
            for entry in entries.flatten() {
                let sub_dir = entry.path();
                if sub_dir.is_dir() {
                    let dir_matches = !is_url
                        && sub_dir
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(|n| {
                                let nl = n.to_lowercase();
                                nl == clean_lower
                                    || (nl.len() >= 2
                                        && clean_lower.len() >= 2
                                        && (nl.contains(&clean_lower) || clean_lower.contains(&nl)))
                            })
                            .unwrap_or(false);
                    if let Ok(sub_entries) = std::fs::read_dir(&sub_dir) {
                        let mut sub_files: Vec<std::path::PathBuf> =
                            sub_entries.flatten().map(|e| e.path()).collect();
                        sub_files.sort();
                        for p in sub_files {
                            if is_audio_file(&p) {
                                if dir_matches {
                                    return Some(p);
                                }
                                if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                                    if let Some(vid) = video_id_opt {
                                        if file_name.contains(vid) {
                                            return Some(p);
                                        }
                                    }
                                    if !is_url {
                                        if file_name.to_lowercase().contains(&clean_lower)
                                            || clean_lower.contains(&file_name.to_lowercase())
                                        {
                                            return Some(p);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2b. Check spectral verdict for `"Album saved to <dir>"`
        if let Some(ref v) = job.spectral_verdict {
            if let Some(after) = v.strip_prefix("Album saved to ") {
                let dir_str = after.split(" (").next().unwrap_or(after).trim();
                let dir_path = std::path::PathBuf::from(dir_str);
                if dir_path.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(&dir_path) {
                        let mut files: Vec<std::path::PathBuf> = entries
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| is_audio_file(p))
                            .collect();
                        files.sort();
                        if let Some(first) = files.into_iter().next() {
                            return Some(first);
                        }
                    }
                }
            }
        }

        // 3. Fallback: check if source is an existing file path
        let source_path = std::path::PathBuf::from(&job.request.source);
        if source_path.exists() && source_path.is_file() {
            return Some(source_path);
        }

        // 4. Fallback for URL-based jobs: scan newest audio file in ~/Music/
        if is_url {
            let mut recent_files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&music_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if matches!(ext, "flac" | "wav" | "mp3" | "m4a" | "aac" | "opus") {
                            if let Ok(meta) = p.metadata() {
                                if let Ok(mtime) = meta.modified() {
                                    recent_files.push((mtime, p));
                                }
                            }
                        }
                    }
                }
            }
            recent_files.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, newest_path)) = recent_files.first() {
                return Some(newest_path.clone());
            }
        }

        None
    }

    /// Loads the currently selected track from the Queue into the Audio Player in paused state (Option A).
    pub fn load_selected_track_into_player(&mut self) {
        if self.queue.jobs.is_empty() {
            self.status_message = "No jobs in queue to audition in Audio Player.".to_string();
            return;
        }

        let Some(idx) = self.queue.selected_index() else {
            return;
        };
        let job = &self.queue.jobs[idx];

        if let Some(path) = self.find_audio_for_job(job) {
            self.queue.jobs[idx].output_path = Some(path.clone());
            self.queue.jobs[idx].resolve_url_filename(&path);
            let display_name = self.queue.jobs[idx].display_name.clone();
            // Decode off the UI thread on a cancellable worker directly into the bounded PCM ring.
            self.active_lab_track = Some(path.clone());
            self.active_album_context = self.library.find_album_track_context(&path);
            let _ = self.player.start_streaming_session(
                path,
                0.0,
                false,
                crate::dsp::PlaybackOwner::Library,
                0,
                0,
            );
            self.status_message = format!(
                "Audio Player: Loading '{}' in background (Paused). Press [Space] once ready.",
                display_name
            );
        } else {
            let display_name = self.queue.jobs[idx].display_name.clone();
            self.status_message = format!(
                "Cannot audition '{}': File not yet downloaded or not found on disk.",
                display_name
            );
        }
    }

    pub fn downloads_directory() -> std::path::PathBuf {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        std::path::PathBuf::from(home).join("Music")
    }

    pub fn queue_row_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.queue_row_rects {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn scroll_queue(&mut self, delta: i32) {
        if self.queue.jobs.is_empty() {
            return;
        }
        let next = (self.queue.selected_index().unwrap_or(0) as i32 + delta)
            .clamp(0, (self.queue.jobs.len() - 1) as i32) as usize;
        self.queue.select(self.queue.jobs[next].id);
        self.queue.last_click = None;
    }

    pub fn lib_row_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.lib_row_rects {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn load_path_into_player(&mut self, path: &std::path::Path, autoplay: bool) -> bool {
        if !path.exists() {
            self.status_message =
                format!("Failed to load '{}': File does not exist", path.display());
            return false;
        }
        self.active_lab_track = Some(path.to_path_buf());
        self.active_album_context = self.library.find_album_track_context(path);
        let title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
        let _ = self.player.start_streaming_session(
            path.to_path_buf(),
            0.0,
            autoplay,
            crate::dsp::PlaybackOwner::Library,
            0,
            0,
        );
        self.status_message = format!(
            "{}: '{}'...",
            if autoplay {
                "Loading & playing"
            } else {
                "Loading"
            },
            title
        );
        true
    }

    pub fn send_path_to_eq_lab(&mut self, path: &std::path::Path) {
        if self.load_path_into_player(path, false) {
            self.active_tab = DownloaderTab::Eq;
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("track");
            self.status_message = format!(
                "EQ Lab: Loading '{}'. Press [Space] to audition, [X] to export EQ version.",
                name
            );
        }
    }

    pub fn play_adjacent_library_track(&mut self, delta: isize) -> bool {
        let Some((ai, ti)) = self.active_album_context else {
            return false;
        };
        let Some(album) = self.library.albums.get(ai) else {
            return false;
        };
        if album.tracks.is_empty() {
            return false;
        }
        let next_ti = ti as isize + delta;
        if next_ti < 0 || next_ti >= album.tracks.len() as isize {
            return false;
        }
        let next_path = album.tracks[next_ti as usize].path.clone();
        self.load_path_into_player(&next_path, true)
    }
}
