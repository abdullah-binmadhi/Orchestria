use super::*;

impl AccountSyncModal {
    pub fn saved_playlists_count(&self) -> usize {
        self.link_bank_modal.store.active_entries().len()
    }

    pub fn reload_link_bank(&mut self) {
        self.link_bank_modal.store = crate::harvest::link_bank::LinkBankStore::load();
    }

    pub fn is_selected_playlist_saved(&self) -> bool {
        let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        else {
            return false;
        };
        let url = col.url.trim();
        if url.is_empty() {
            return false;
        }
        self.link_bank_modal
            .store
            .active_entries()
            .iter()
            .any(|e| e.url.trim().eq_ignore_ascii_case(url))
    }

    pub fn save_selected_playlist(&mut self) -> bool {
        let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
            .cloned()
        else {
            self.status_message =
                "Paste and fetch a playlist link first before saving.".to_string();
            return false;
        };
        let clean = col.url.trim();
        if clean.is_empty() {
            self.status_message =
                "Selected playlist does not have a valid URL to save.".to_string();
            return false;
        }
        if self.is_selected_playlist_saved() {
            self.status_message = format!("'{}' is already in Saved Playlists.", col.title);
            return false;
        }
        let count = self
            .tracks_cache
            .get(&col.id)
            .map(|t| t.len())
            .filter(|&n| n > 0)
            .unwrap_or(col.track_count);
        self.link_bank_modal.store.add_link(clean, None, None);
        self.link_bank_modal
            .store
            .update_metadata(clean, &col.title, count);
        let _ = self.link_bank_modal.store.save();
        self.status_message = format!("Saved '{}' to Saved Playlists.", col.title);
        true
    }

    /// Selects playlist at `idx` on the left pane and previews its scraped tracks on the right pane.
    pub fn select_collection(&mut self, idx: usize) {
        if idx >= self.discovered_collections.len() {
            return;
        }
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(col.id.clone(), self.current_tracks.clone());
            }
        }
        self.selected_collection_idx = idx;
        self.collection_list_state.select(Some(idx));
        self.focused_field = 6;
        self.load_tracks_for_selected_collection();
    }

    /// Toggles checkbox selection for a track in the right-hand preview pane.
    pub fn toggle_track_selection(&mut self, idx: usize) {
        if let Some(t) = self.current_tracks.get_mut(idx) {
            t.is_selected = !t.is_selected;
            self.selected_track_idx = idx;
            self.track_list_state.select(Some(idx));
            self.focused_field = 7;
        }
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            self.tracks_cache
                .insert(col.id.clone(), self.current_tracks.clone());
        }
    }

    /// Checks or unchecks every track in the currently previewed playlist.
    pub fn select_all_current_tracks(&mut self, selected: bool) {
        for t in &mut self.current_tracks {
            t.is_selected = selected;
        }
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            self.tracks_cache
                .insert(col.id.clone(), self.current_tracks.clone());
        }
        self.status_message = if selected {
            format!("Selected all {} songs.", self.current_tracks.len())
        } else {
            "Cleared song selection.".to_string()
        };
    }

    /// Removes the currently highlighted playlist from Saved Playlists and LinkBankStore.
    pub fn remove_selected_playlist(&mut self) {
        if self.selected_collection_idx >= self.discovered_collections.len() {
            return;
        }
        let removed = self
            .discovered_collections
            .remove(self.selected_collection_idx);
        self.tracks_cache.remove(&removed.id);
        self.active_fetches.remove(&removed.id);

        let url_lower = removed.url.trim().to_lowercase();
        self.link_bank_modal
            .store
            .entries
            .retain(|e| e.url.trim().to_lowercase() != url_lower);
        let _ = self.link_bank_modal.store.save();

        if self.discovered_collections.is_empty() {
            self.selected_collection_idx = 0;
            self.collection_list_state.select(None);
            self.current_tracks.clear();
            self.track_list_state.select(None);
        } else {
            self.selected_collection_idx = self
                .selected_collection_idx
                .min(self.discovered_collections.len() - 1);
            self.collection_list_state
                .select(Some(self.selected_collection_idx));
            self.load_tracks_for_selected_collection();
        }
        self.status_message = format!("Removed '{}' from Saved Playlists.", removed.title);
    }

    /// Toggles the multi-playlist checkbox for saved playlist `idx` without changing the active preview.
    pub fn toggle_collection_checked(&mut self, idx: usize) {
        if let Some(col) = self.discovered_collections.get_mut(idx) {
            col.is_selected = !col.is_selected;
            self.focused_field = 6;
            let (checked_count, checked_songs) = self.checked_collections_summary();
            self.status_message = format!(
                "{} of {} playlists checked ({} songs) · Click a playlist name to preview",
                checked_count,
                self.discovered_collections.len(),
                checked_songs
            );
        }
    }

    /// Checks or unchecks every saved playlist in one click.
    pub fn set_all_collections_checked(&mut self, checked: bool) {
        for col in &mut self.discovered_collections {
            col.is_selected = checked;
        }
        let (checked_count, checked_songs) = self.checked_collections_summary();
        self.status_message = if checked {
            format!(
                "Selected all {} playlists ({} songs) for combined playback.",
                checked_count, checked_songs
            )
        } else {
            "Cleared playlist checkboxes. Click [✓] to select playlists or play the previewed one."
                .to_string()
        };
    }

    /// Returns `(checked_playlist_count, estimated_selected_songs)` across all checked playlists.
    pub fn checked_collections_summary(&self) -> (usize, usize) {
        let mut checked_playlists = 0usize;
        let mut total_songs = 0usize;
        for (idx, col) in self.discovered_collections.iter().enumerate() {
            if !col.is_selected {
                continue;
            }
            checked_playlists += 1;
            if idx == self.selected_collection_idx && !self.current_tracks.is_empty() {
                total_songs += self.current_tracks.iter().filter(|t| t.is_selected).count();
            } else if let Some(cached) = self.tracks_cache.get(&col.id) {
                total_songs += cached.iter().filter(|t| t.is_selected).count();
            } else {
                total_songs += col.track_count;
            }
        }
        (checked_playlists, total_songs)
    }

    /// Collects tracks from ALL checked saved playlists strictly from in-memory cache/preview
    /// (100% non-blocking on the TUI thread, preserving each playlist's `service` and `library_name`
    /// for Queue Partitioning, honoring unchecked individual songs, and falling back to the
    /// currently previewed playlist when 0 playlists are checked).
    pub fn collect_selected_playlists_tracks(&mut self) -> Vec<DiscoveredTrackItem> {
        // Persist any individual song checkbox edits from the active preview pane first (never cache empty!)
        if let Some(col) = self
            .discovered_collections
            .get(self.selected_collection_idx)
        {
            if !self.current_tracks.is_empty() {
                self.tracks_cache
                    .insert(col.id.clone(), self.current_tracks.clone());
            }
        }

        let mut tracks_to_use = Vec::new();
        let checked_cols: Vec<DiscoveredCollection> = self
            .discovered_collections
            .iter()
            .filter(|c| c.is_selected)
            .cloned()
            .collect();

        if !checked_cols.is_empty() {
            for c in &checked_cols {
                let Some(cached) = self.tracks_cache.get(&c.id) else {
                    continue;
                };
                let selected: Vec<DiscoveredTrackItem> =
                    cached.iter().filter(|t| t.is_selected).cloned().collect();
                let n = selected.len();
                for (idx, mut t) in selected.into_iter().enumerate() {
                    t.library_name = c.title.clone();
                    t.service = c.service;
                    t.added_order = if n > 0 {
                        ((idx as u64 + 1) * 1_000_000) / (n as u64)
                    } else {
                        0
                    };
                    tracks_to_use.push(t);
                }
            }
        }

        // Graceful fallback: if 0 playlists were checked, use the currently previewed playlist.
        if tracks_to_use.is_empty() && checked_cols.is_empty() {
            if let Some(c) = self
                .discovered_collections
                .get(self.selected_collection_idx)
                .cloned()
            {
                let source_tracks = if !self.current_tracks.is_empty() {
                    self.current_tracks.clone()
                } else if let Some(cached) = self.tracks_cache.get(&c.id) {
                    cached.clone()
                } else {
                    Vec::new()
                };

                let selected: Vec<DiscoveredTrackItem> = source_tracks
                    .iter()
                    .filter(|t| t.is_selected)
                    .cloned()
                    .collect();
                let raw = if selected.is_empty() {
                    source_tracks
                } else {
                    selected
                };
                let n = raw.len();
                for (idx, mut t) in raw.into_iter().enumerate() {
                    t.library_name = c.title.clone();
                    t.service = c.service;
                    t.added_order = if n > 0 {
                        ((idx as u64 + 1) * 1_000_000) / (n as u64)
                    } else {
                        0
                    };
                    tracks_to_use.push(t);
                }
            }
        }

        LibrarySyncEngine::sort_track_items(&mut tracks_to_use, self.sort_mode);
        tracks_to_use
    }

    /// Backwards-compatible alias for `collect_selected_playlists_tracks`.
    pub fn collect_active_playlist_tracks(&mut self) -> Vec<DiscoveredTrackItem> {
        self.collect_selected_playlists_tracks()
    }

    /// Plays all checked playlists immediately (replaces Play Queue), scraping any uncached ones
    /// asynchronously in the background without freezing the UI.
    pub fn trigger_play_selected(&mut self) -> Option<AccountModalAction> {
        let missing = self.enqueue_missing_checked_fetches();
        if !missing.is_empty() {
            self.pending_auto_action = Some(PendingPlaylistAction::PlayNow);
            self.pending_wait_ids = missing.into_iter().collect();
            self.status_message = format!(
                "◌ Scraping {} remaining playlist(s) in background — playback starts automatically...",
                self.pending_wait_ids.len()
            );
            return None;
        }
        let tracks = self.collect_selected_playlists_tracks();
        if tracks.is_empty() {
            self.status_message =
                "Wait for scraping to finish or select a playlist with songs first.".to_string();
            return None;
        }
        self.pending_auto_action = None;
        self.pending_wait_ids.clear();
        self.is_open = false;
        Some(AccountModalAction::PlayTracksNow(
            tracks,
            self.deduplicate,
            self.sort_mode,
        ))
    }

    /// Appends all checked playlists' selected songs into the Play Queue (non-blocking).
    pub fn trigger_add_to_queue(&mut self) -> Option<AccountModalAction> {
        let missing = self.enqueue_missing_checked_fetches();
        if !missing.is_empty() {
            self.pending_auto_action = Some(PendingPlaylistAction::AddToQueue);
            self.pending_wait_ids = missing.into_iter().collect();
            self.status_message = format!(
                "◌ Scraping {} remaining playlist(s) in background — adding to queue automatically...",
                self.pending_wait_ids.len()
            );
            return None;
        }
        let tracks = self.collect_selected_playlists_tracks();
        if tracks.is_empty() {
            self.status_message =
                "Wait for scraping to finish or select a playlist with songs first.".to_string();
            return None;
        }
        self.pending_auto_action = None;
        self.pending_wait_ids.clear();
        self.is_open = false;
        Some(AccountModalAction::ImportTracks(
            tracks,
            self.deduplicate,
            self.sort_mode,
        ))
    }

    /// Plays the specific playlist at `idx` cleanly (used when double-clicking a playlist row).
    pub fn trigger_play_single_collection(&mut self, idx: usize) -> Option<AccountModalAction> {
        let Some(col) = self.discovered_collections.get(idx).cloned() else {
            return None;
        };
        if let Some(cached) = self.tracks_cache.get(&col.id).cloned() {
            let selected: Vec<DiscoveredTrackItem> =
                cached.iter().filter(|t| t.is_selected).cloned().collect();
            let raw = if selected.is_empty() {
                cached
            } else {
                selected
            };
            if !raw.is_empty() {
                let n = raw.len();
                let mut tracks: Vec<DiscoveredTrackItem> = raw
                    .into_iter()
                    .enumerate()
                    .map(|(i, mut t)| {
                        t.library_name = col.title.clone();
                        t.service = col.service;
                        t.added_order = if n > 0 {
                            ((i as u64 + 1) * 1_000_000) / (n as u64)
                        } else {
                            0
                        };
                        t
                    })
                    .collect();
                LibrarySyncEngine::sort_track_items(&mut tracks, self.sort_mode);
                self.pending_auto_action = None;
                self.pending_wait_ids.clear();
                self.is_open = false;
                return Some(AccountModalAction::PlayTracksNow(
                    tracks,
                    self.deduplicate,
                    self.sort_mode,
                ));
            }
        }
        // Not cached yet: ensure it is checked and wait non-blockingly for its background scrape
        if let Some(c) = self.discovered_collections.get_mut(idx) {
            c.is_selected = true;
        }
        self.select_collection(idx);
        self.pending_auto_action = Some(PendingPlaylistAction::PlayNow);
        self.pending_wait_ids.clear();
        self.pending_wait_ids.insert(col.id);
        self.status_message = format!(
            "◌ Scraping '{}' — playback will start automatically...",
            col.title
        );
        None
    }

    pub fn selected_browser(&self) -> String {
        self.youtube_browser.clone()
    }
}
