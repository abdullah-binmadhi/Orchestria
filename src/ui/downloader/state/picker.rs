use super::DownloaderState;
use crate::harvest::nicotine::NicotineCandidate;
use crate::ui::downloader::types::{JobPhase, PickerView};

impl DownloaderState {
    /// Returns `(filename, peer_username)` for the currently selected Release Picker entry.
    pub fn selected_lossless_info(&self) -> Option<(String, String)> {
        if self.picker.download_entire_album {
            let clusters = self.album_release_clusters();
            clusters.get(self.picker.selected_idx).map(|c| {
                let fname = c
                    .tracks
                    .first()
                    .map(|t| t.filename.clone())
                    .unwrap_or_else(|| c.directory.clone());
                (fname, c.username.clone())
            })
        } else {
            let filtered = self.filtered_lossless_indices();
            filtered
                .get(self.picker.selected_idx)
                .and_then(|&idx| self.picker.candidates.get(idx))
                .map(|c| (c.filename.clone(), c.username.clone()))
        }
    }

    pub fn block_selected_lossless_peer(&mut self) -> Option<String> {
        let (_, peer) = self.selected_lossless_info()?;
        self.soulseek
            .guard()
            .blacklist_peer(&peer, "Blocked by user from Release Picker");
        self.picker.candidates.retain(|c| c.username != peer);
        self.picker.all_peer_files.retain(|f| f.username != peer);
        let remaining = self.filtered_lossless_indices().len();
        if remaining == 0 {
            self.picker.selected_idx = 0;
            self.picker.list_state.select(None);
        } else {
            self.picker.selected_idx = self.picker.selected_idx.min(remaining - 1);
            self.picker
                .list_state
                .select(Some(self.picker.selected_idx));
        }
        self.picker.bypass_fake_warning = false;
        self.status_message = format!("Blocked peer @{} and hid their files.", peer);
        Some(peer)
    }

    pub fn open_picker_for_job(&mut self, id: usize) -> bool {
        if self.picker.is_open && self.picker.pending_job_id == Some(id) {
            return true;
        }
        if !self.queue.job(id).is_some_and(
            |job| matches!(&job.phase, JobPhase::AwaitingSelection(c, _) if !c.is_empty()),
        ) {
            return false;
        }
        if self.picker.is_open {
            self.close_picker();
        }
        let Some(idx) = self.queue.index(id) else {
            return false;
        };
        let job = &mut self.queue.jobs[idx];
        let JobPhase::AwaitingSelection(candidates, files) = &mut job.phase else {
            return false;
        };

        // Move the results into the editor while it is open. Closing returns the
        // same buffers, including deep-search additions and quality checks.
        self.picker.candidates = std::mem::take(candidates);
        self.picker.all_peer_files = std::mem::take(files);
        job.phase = JobPhase::Choosing(self.picker.candidates.len());
        self.picker.set_target(job.target());
        let view = job.search.view.clone();
        self.picker.pending_job_id = Some(id);
        self.picker.is_open = true;
        self.picker.filter_text.clear();
        self.picker.album_sort_mode = Default::default();
        self.picker.deep_search_swarm_count = 3;
        self.picker.list_state = Default::default();
        self.picker.selected_idx = 0;
        self.picker.manual_entry_artist.clear();
        self.picker.manual_entry_track.clear();
        self.picker.manual_entry_album.clear();
        self.picker.bypass_fake_warning = false;
        self.picker.warned_file = None;
        self.seed_expansion.close_and_clear();
        self.queue.select(id);
        if let Some(view) = view {
            self.picker.download_entire_album = view.album;
            self.picker.filter_text = view.filter;
            self.picker.album_sort_mode = view.sort;
            self.picker.deep_search_swarm_count = view.swarm_count;
            self.restore_picker_selection(view.selection, view.index);
            *self.picker.list_state.offset_mut() = view.offset.min(self.picker.selected_idx);
        } else {
            self.picker.list_state.select(Some(0));
        }
        self.status_message = format!(
            "Job #{id} · {} lossless results",
            self.picker.candidates.len()
        );
        true
    }

    pub(in crate::ui::downloader) fn picker_selection(&self) -> Option<(String, String)> {
        if self.picker.download_entire_album {
            self.album_release_clusters()
                .get(self.picker.selected_idx)
                .map(|album| (album.username.clone(), album.directory.clone()))
        } else {
            self.filtered_lossless_indices()
                .get(self.picker.selected_idx)
                .map(|&i| &self.picker.candidates[i])
                .map(|candidate| (candidate.username.clone(), candidate.filename.clone()))
        }
    }

    pub(in crate::ui::downloader) fn restore_picker_selection(
        &mut self,
        key: Option<(String, String)>,
        index: usize,
    ) {
        let (position, len) = if self.picker.download_entire_album {
            let albums = self.album_release_clusters();
            let pos = albums.iter().position(|album| {
                key.as_ref()
                    .is_some_and(|(peer, dir)| album.username == *peer && album.directory == *dir)
            });
            (pos, albums.len())
        } else {
            let filtered = self.filtered_lossless_indices();
            let pos = filtered.iter().position(|&i| {
                let c = &self.picker.candidates[i];
                key.as_ref()
                    .is_some_and(|(peer, path)| c.username == *peer && c.filename == *path)
            });
            (pos, filtered.len())
        };
        self.picker.selected_idx = position.unwrap_or(index).min(len.saturating_sub(1));
        self.picker
            .list_state
            .select((len > 0).then_some(self.picker.selected_idx));
        if position.is_none() {
            self.picker.bypass_fake_warning = false;
            self.picker.warned_file = None;
        }
    }

    pub fn close_picker(&mut self) {
        let id = self.picker.pending_job_id;
        if let Some(idx) = id.and_then(|id| self.queue.index(id)) {
            let selection = self.picker_selection();
            let view = PickerView {
                album: self.picker.download_entire_album,
                filter: std::mem::take(&mut self.picker.filter_text),
                sort: self.picker.album_sort_mode,
                selection,
                index: self.picker.selected_idx,
                offset: self.picker.list_state.offset(),
                swarm_count: self.picker.deep_search_swarm_count,
            };
            let job = &mut self.queue.jobs[idx];
            if matches!(job.phase, JobPhase::Choosing(_)) {
                job.search.view = Some(view);
                job.phase = JobPhase::AwaitingSelection(
                    std::mem::take(&mut self.picker.candidates),
                    std::mem::take(&mut self.picker.all_peer_files),
                );
            }
            self.queue.select(self.queue.jobs[idx].id);
        }
        self.picker.clear_stale_data();
        self.active_tab = super::DownloaderTab::Queue;
        self.status_message = "Results saved · Enter to choose".into();
    }

    pub fn reset_picker_cursor(&mut self) {
        self.picker.selected_idx = 0;
        *self.picker.list_state.offset_mut() = 0;
        let has_items = !self.filtered_lossless_indices().is_empty();
        self.picker.list_state.select(has_items.then_some(0));
        self.picker.bypass_fake_warning = false;
        self.picker.warned_file = None;
    }

    pub fn clear_picker_filter(&mut self) {
        self.picker.filter_text.clear();
        self.picker.is_filtering = false;
        self.reset_picker_cursor();
    }

    pub fn picker_row_at(&self, col: u16, row: u16) -> Option<usize> {
        let area = self.hitboxes.picker_list_area;
        if !crate::ui::keybinds_modal::rect_contains(area, col, row) {
            return None;
        }
        let item_h = self.hitboxes.picker_list_item_height.max(1) as usize;
        let rel_y = row.saturating_sub(area.y) as usize;
        let idx = self.picker.list_state.offset() + (rel_y / item_h);
        let count = self.filtered_lossless_indices().len();
        if idx < count {
            Some(idx)
        } else {
            None
        }
    }

    pub fn picker_album_track_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.picker_album_track_rows {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    /// Switches from Single Track picker to Full Album picker and focuses the matching album cluster.
    pub fn jump_to_matching_album_for_selected_track(&mut self) -> bool {
        let matching = self.filtered_lossless_indices();
        let selected = matching
            .get(self.picker.selected_idx)
            .and_then(|&idx| self.picker.candidates.get(idx))
            .cloned();
        let clusters = self.album_release_clusters();
        if clusters.is_empty() {
            self.status_message = "No full album folders found for this search yet.".to_string();
            return false;
        }
        let target_idx = if let Some(cand) = selected {
            let dir = cand.directory_name();
            clusters
                .iter()
                .position(|c| c.username == cand.username && c.directory.eq_ignore_ascii_case(&dir))
                .or_else(|| {
                    clusters
                        .iter()
                        .position(|c| c.directory.eq_ignore_ascii_case(&dir))
                })
                .unwrap_or(0)
        } else {
            0
        };
        self.picker.download_entire_album = true;
        self.picker.selected_idx = target_idx;
        self.picker.list_state.select(Some(target_idx));
        self.picker.bypass_fake_warning = false;
        self.status_message = format!("Viewing full album: {}", clusters[target_idx].directory);
        true
    }

    /// Downloads a single track directly when double-clicked inside the Full Album tracklist.
    pub fn download_single_track_from_selected_album(&mut self, track_idx: usize) -> bool {
        let clusters = self.album_release_clusters();
        let Some(cluster) = clusters.get(self.picker.selected_idx) else {
            return false;
        };
        let Some(track) = cluster.tracks.get(track_idx) else {
            return false;
        };

        let existing_pos = self
            .picker
            .candidates
            .iter()
            .position(|c| c.username == cluster.username && c.filename == track.filename);
        let cand_idx = if let Some(pos) = existing_pos {
            pos
        } else {
            let new_cand = NicotineCandidate {
                username: cluster.username.clone(),
                filename: track.filename.clone(),
                size_bytes: track.size,
                bitrate_kbps: track.bitrate,
                bit_depth: track.bit_depth,
                sample_rate: track.sample_rate,
                speed_kbps: track.upload_speed.map(|s| s as f32 / 1024.0),
                in_queue: track.queue_length as usize,
                score: 100.0,
                probed_verdict: track.probed_verdict.clone(),
            };
            self.picker.candidates.push(new_cand);
            self.picker.candidates.len() - 1
        };

        self.picker.download_entire_album = false;
        self.picker.bypass_fake_warning = false;
        self.picker.filter_text.clear();
        self.picker.is_filtering = false;
        let filtered = self.filtered_lossless_indices();
        let disp_idx = filtered.iter().position(|&i| i == cand_idx).unwrap_or(0);
        self.picker.selected_idx = disp_idx;
        self.picker.list_state.select(Some(disp_idx));
        self.confirm_lossless_selection();
        true
    }

    pub fn scroll_lossless_picker(&mut self, delta: i32) {
        let count = self.filtered_lossless_indices().len();
        if count == 0 {
            return;
        }
        self.picker.bypass_fake_warning = false;
        let next = (self.picker.selected_idx as i32 + delta).clamp(0, (count - 1) as i32) as usize;
        self.picker.selected_idx = next;
        self.picker.list_state.select(Some(next));
    }
}
