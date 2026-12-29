use super::DownloaderState;
use crate::harvest::nicotine::NicotineCandidate;
use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::harvest::title_cleaner::clean_title;
use crate::ui::downloader::types::JobPhase;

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
        SoulseekOrchestrator::global()
            .guard()
            .blacklist_peer(&peer, "Blocked by user from Release Picker");
        self.picker.candidates.retain(|c| c.username != peer);
        self.picker.all_peer_files.retain(|f| f.username != peer);
        let remaining = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if remaining == 0 {
            self.picker.selected_idx = 0;
            self.picker.list_state.select(None);
        } else {
            self.picker.selected_idx = self.picker.selected_idx.min(remaining - 1);
            self.picker
                .list_state
                .select(Some(self.picker.selected_idx));
        }
        self.status_message = format!("Blocked peer @{} and hid their files.", peer);
        Some(peer)
    }

    pub fn open_picker_for_job(&mut self, idx: usize) -> bool {
        if let Some(job) = self.queue.jobs.get(idx).cloned() {
            if let JobPhase::AwaitingSelection(ref cands, ref all_files) = job.phase {
                self.stop_deep_swarm_search();
                self.picker.show_swarm_dropdown = false;
                self.queue.selected_idx = idx;
                self.queue.list_state.select(Some(idx));
                self.picker.candidates = cands.clone();
                self.picker.all_peer_files = all_files.clone();
                self.picker.selected_idx = 0;
                self.picker.list_state.select(Some(0));
                self.picker.pending_job_id = Some(job.id);
                let cleaned = clean_title(&job.display_name);
                self.picker.target_artist = cleaned.artist.unwrap_or_default();
                self.picker.target_title = cleaned.title;
                self.picker.is_open = true;
                self.status_message = format!(
                    "Opened Pick a Download ({} files found).",
                    self.picker.candidates.len()
                );
                return true;
            }
        }
        false
    }

    pub fn picker_row_at(&self, col: u16, row: u16) -> Option<usize> {
        let area = self.hitboxes.picker_list_area;
        if !crate::ui::keybinds_modal::rect_contains(area, col, row) {
            return None;
        }
        let item_h = self.hitboxes.picker_list_item_height.max(1) as usize;
        let rel_y = row.saturating_sub(area.y) as usize;
        let idx = self.picker.list_state.offset() + (rel_y / item_h);
        let count = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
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
        let count = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if count == 0 {
            return;
        }
        self.picker.bypass_fake_warning = false;
        let next = (self.picker.selected_idx as i32 + delta).clamp(0, (count - 1) as i32) as usize;
        self.picker.selected_idx = next;
        self.picker.list_state.select(Some(next));
    }
}
