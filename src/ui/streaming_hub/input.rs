use super::{next_queue_entry_id, StreamItemStatus, StreamQueueItem, StreamingHubState};
use crate::harvest::library_sync::{
    DividerPlatformPriority, LibrarySyncEngine, LinkedAccountsConfig, TrackSortMode,
};
use crate::harvest::stream_resolver::AudioQualityTier;
use crate::ui::account_modal::AccountModalAction;
use crossterm::event::KeyCode;

impl StreamingHubState {
    pub fn handle_key(&mut self, code: KeyCode) {
        if self.saved_playlists_modal.is_open {
            if let Some(action) = self.saved_playlists_modal.handle_key(code) {
                self.apply_saved_playlists_action(action);
            }
            return;
        }
        if self.match_picker_open {
            if self.match_picker_editing_query {
                match code {
                    KeyCode::Esc => {
                        self.match_picker_editing_query = false;
                    }
                    KeyCode::Enter => {
                        self.trigger_match_picker_search();
                    }
                    KeyCode::Backspace => {
                        self.match_picker_query.pop();
                    }
                    KeyCode::Char(c) => {
                        self.match_picker_query.push(c);
                    }
                    _ => {}
                }
                return;
            }
            let page = self.match_picker_visible_slots.max(1) as isize;
            match code {
                KeyCode::Esc | KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.close_match_picker();
                }
                KeyCode::Char('/') => {
                    self.match_picker_editing_query = true;
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.trigger_match_picker_search();
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.copy_selected_match_url();
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.move_match_picker_selection(-1);
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.move_match_picker_selection(1);
                }
                KeyCode::PageUp => {
                    self.move_match_picker_selection(-page);
                }
                KeyCode::PageDown => {
                    self.move_match_picker_selection(page);
                }
                KeyCode::Home | KeyCode::Char('g') => {
                    if !self.match_picker_candidates.is_empty() {
                        self.match_picker_selected = 0;
                        self.ensure_match_picker_selection_visible(
                            self.match_picker_visible_slots.max(1),
                        );
                    }
                }
                KeyCode::End | KeyCode::Char('G') => {
                    if !self.match_picker_candidates.is_empty() {
                        self.match_picker_selected = self.match_picker_candidates.len() - 1;
                        self.ensure_match_picker_selection_visible(
                            self.match_picker_visible_slots.max(1),
                        );
                    }
                }
                KeyCode::Char(c @ '1'..='9') => {
                    let idx = (c as usize) - ('1' as usize);
                    if idx < self.match_picker_candidates.len() {
                        self.match_picker_selected = idx;
                        self.ensure_match_picker_selection_visible(
                            self.match_picker_visible_slots.max(1),
                        );
                    }
                }
                KeyCode::Enter => {
                    if let Some(cand) = self
                        .match_picker_candidates
                        .get(self.match_picker_selected)
                        .cloned()
                    {
                        self.select_alternate_match(cand);
                    }
                }
                _ => {}
            }
            return;
        }
        if self.account_modal.is_open {
            if let Some(action) = self.account_modal.handle_key(code) {
                self.apply_account_modal_action(action);
            }
            return;
        }

        if self.sort_modal_open {
            let modes = [
                TrackSortMode::LatestAdded,
                TrackSortMode::OldestAdded,
                TrackSortMode::TitleAZ,
                TrackSortMode::TitleZA,
                TrackSortMode::ArtistAZ,
                TrackSortMode::ArtistZA,
                TrackSortMode::DurationShortest,
                TrackSortMode::DurationLongest,
                TrackSortMode::PlatformDividers,
            ];
            match code {
                KeyCode::Esc => {
                    self.sort_modal_open = false;
                    self.status_message = "Closed Queue Sort menu.".to_string();
                }
                KeyCode::Char(c @ '1'..='9') => {
                    let idx = (c as usize) - ('1' as usize);
                    if let Some(&m) = modes.get(idx) {
                        self.sort_modal_selected_idx = idx;
                        self.apply_sort_mode(m);
                        self.sort_modal_open = false;
                    }
                }
                KeyCode::Char('0') => {
                    self.divider_platform_priority = DividerPlatformPriority::AppleMusicFirst;
                    self.sort_modal_selected_idx = 8;
                    self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    self.sort_modal_open = false;
                }
                KeyCode::Char('-') => {
                    self.divider_platform_priority = DividerPlatformPriority::YouTubeFirst;
                    self.sort_modal_selected_idx = 8;
                    self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    self.sort_modal_open = false;
                }
                KeyCode::Char('p') | KeyCode::Char('P') => {
                    self.divider_platform_priority = self.divider_platform_priority.next();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.divider_platform_priority = self.divider_platform_priority;
                    let _ = cfg.save();
                    if self.sort_mode == TrackSortMode::PlatformDividers {
                        self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    } else {
                        self.status_message = format!(
                            "Lead Platform set to: {}",
                            self.divider_platform_priority.label()
                        );
                    }
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.divider_sub_sort = self.divider_sub_sort.next();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.divider_sub_sort = self.divider_sub_sort;
                    let _ = cfg.save();
                    if self.sort_mode == TrackSortMode::PlatformDividers {
                        self.apply_sort_mode(TrackSortMode::PlatformDividers);
                    } else {
                        self.status_message = format!(
                            "Divider Section Sub-Sort set to: {}",
                            self.divider_sub_sort.label()
                        );
                    }
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.platform_color_mode = self.platform_color_mode.cycle();
                    let mut cfg = LinkedAccountsConfig::load();
                    cfg.platform_color_mode = self.platform_color_mode;
                    let _ = cfg.save();
                    self.status_message = format!(
                        "Platform Color Coding set to: {}",
                        self.platform_color_mode.label()
                    );
                }
                KeyCode::Up | KeyCode::Char('k') => {
                    self.sort_modal_selected_idx = if self.sort_modal_selected_idx == 0 {
                        modes.len() - 1
                    } else {
                        self.sort_modal_selected_idx - 1
                    };
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    self.sort_modal_selected_idx = (self.sort_modal_selected_idx + 1) % modes.len();
                }
                KeyCode::Enter | KeyCode::Char(' ') => {
                    if let Some(&m) = modes.get(self.sort_modal_selected_idx) {
                        self.apply_sort_mode(m);
                        self.sort_modal_open = false;
                    }
                }
                KeyCode::Char('o') | KeyCode::Char('O') => {
                    self.sort_modal_selected_idx = (self.sort_modal_selected_idx + 1) % modes.len();
                    if let Some(&m) = modes.get(self.sort_modal_selected_idx) {
                        self.apply_sort_mode(m);
                    }
                }
                _ => {}
            }
            return;
        }

        if self.is_editing_search {
            match code {
                KeyCode::Enter => {
                    self.is_editing_search = false;
                    let query = self.search_input.trim().to_string();
                    if !query.is_empty() {
                        self.submit_search_or_url(query);
                    }
                }
                KeyCode::Esc => {
                    self.is_editing_search = false;
                }
                KeyCode::Backspace => {
                    self.search_input.pop();
                }
                KeyCode::Char(c) => {
                    self.search_input.push(c);
                }
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Char('s') | KeyCode::Char('S') | KeyCode::Char('/') => {
                self.jump_input.clear();
                self.is_editing_search = true;
                self.search_input.clear();
                self.status_message =
                    "Enter song name (Artist - Title) or paste Spotify/Apple/YouTube URL:"
                        .to_string();
            }
            KeyCode::Char(c @ '0'..='9') => {
                self.jump_input.push(c);
                self.status_message = format!(
                    "Jump to track #{}: Press [Enter] to play or [Esc] to cancel",
                    self.jump_input
                );
            }
            KeyCode::Esc => {
                self.jump_input.clear();
                self.status_message = "Cancelled track jump.".to_string();
            }
            KeyCode::Up | KeyCode::Char('k') => {
                self.jump_input.clear();
                if !self.queue.is_empty() && self.selected_idx > 0 {
                    self.selected_idx -= 1;
                }
                self.queue_list_state.select(Some(self.selected_idx));
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.jump_input.clear();
                if !self.queue.is_empty() && self.selected_idx + 1 < self.queue.len() {
                    self.selected_idx += 1;
                }
                self.queue_list_state.select(Some(self.selected_idx));
            }
            KeyCode::PageDown | KeyCode::Char('J') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = (self.selected_idx + 10).min(self.queue.len() - 1);
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!(
                        "Jumped to track #{}/{}",
                        self.selected_idx + 1,
                        self.queue.len()
                    );
                }
            }
            KeyCode::PageUp | KeyCode::Char('K') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = self.selected_idx.saturating_sub(10);
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!(
                        "Jumped to track #{}/{}",
                        self.selected_idx + 1,
                        self.queue.len()
                    );
                }
            }
            KeyCode::Home | KeyCode::Char('g') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = 0;
                    self.queue_list_state.select(Some(0));
                    self.status_message = format!("Jumped to top track #1/{}", self.queue.len());
                }
            }
            KeyCode::End | KeyCode::Char('G') => {
                self.jump_input.clear();
                if !self.queue.is_empty() {
                    self.selected_idx = self.queue.len() - 1;
                    self.queue_list_state.select(Some(self.selected_idx));
                    self.status_message = format!(
                        "Jumped to end track #{}/{}",
                        self.selected_idx + 1,
                        self.queue.len()
                    );
                }
            }
            KeyCode::Enter => {
                if !self.jump_input.is_empty() {
                    let num_str = std::mem::take(&mut self.jump_input);
                    if let Ok(num) = num_str.parse::<usize>() {
                        if num >= 1 && num <= self.queue.len() {
                            let target = num - 1;
                            self.play_track_at_index(target);
                            return;
                        } else {
                            self.status_message = format!(
                                "Track #{} is out of range (1 - {}).",
                                num,
                                self.queue.len()
                            );
                            return;
                        }
                    }
                }
                if !self.queue.is_empty() {
                    self.play_track_at_index(self.selected_idx);
                }
            }
            KeyCode::Char(' ') => {
                if self.queue.is_empty() {
                    self.status_message =
                        "Play Queue is empty. Add or import a playlist first.".to_string();
                    return;
                }
                if let Some(idx) = self.currently_playing_idx {
                    if let Some(item) = self.queue.get(idx) {
                        if item.status == StreamItemStatus::Resolving {
                            self.status_message = "Stream resolving... Please wait.".to_string();
                            return;
                        }
                    }
                }
                let has_loaded_audio = self
                    .player
                    .as_ref()
                    .map(|p| p.has_loaded_audio())
                    .unwrap_or(false);
                let needs_resolve = match self.currently_playing_idx.and_then(|i| self.queue.get(i))
                {
                    None => true,
                    Some(item) => {
                        matches!(
                            item.status,
                            StreamItemStatus::Failed(_)
                                | StreamItemStatus::Queued
                                | StreamItemStatus::Completed
                        ) || !has_loaded_audio
                    }
                };
                if needs_resolve {
                    let target_idx = self
                        .currently_playing_idx
                        .unwrap_or(self.selected_idx)
                        .min(self.queue.len().saturating_sub(1));
                    self.play_track_at_index(target_idx);
                    return;
                }
                if let Some(ref p) = self.player {
                    let is_active = p.toggle();
                    if let Some(idx) = self.currently_playing_idx {
                        if let Some(item) = self.queue.get_mut(idx) {
                            item.status = if is_active {
                                StreamItemStatus::Playing
                            } else {
                                StreamItemStatus::Paused
                            };
                        }
                    }
                    self.status_message = format!(
                        "Universal Player: {}",
                        if is_active {
                            "PLAYING [Active DSP]"
                        } else {
                            "PAUSED"
                        }
                    );
                }
            }
            KeyCode::Left => {
                self.seek_active_track_by(-5.0);
            }
            KeyCode::Right => {
                self.seek_active_track_by(5.0);
            }
            KeyCode::Char('+') | KeyCode::Char('=') => {
                if let Some(ref p) = self.player {
                    let new_vol = p.adjust_volume_pct(5);
                    self.status_message =
                        format!("Universal Audio Player Volume: {}% (Persisted)", new_vol);
                }
            }
            KeyCode::Char('-') | KeyCode::Char('_') => {
                if let Some(ref p) = self.player {
                    let new_vol = p.adjust_volume_pct(-5);
                    self.status_message =
                        format!("Universal Audio Player Volume: {}% (Persisted)", new_vol);
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') => {
                self.play_next();
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                self.play_previous();
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.loop_mode = self.loop_mode.next();
                self.status_message = format!(
                    "Playback Loop Mode: {} ([R] cycles Off -> 1 -> All)",
                    self.loop_mode.label()
                );
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => {
                self.shuffle = !self.shuffle;
                self.shuffle_history.clear();
                self.status_message = format!(
                    "Playback Shuffle: {} ([Z] toggles)",
                    if self.shuffle {
                        "ON (Randomized Order)"
                    } else {
                        "OFF (Sequential Order)"
                    }
                );
            }
            KeyCode::Char('v') | KeyCode::Char('V') => {
                self.cycle_viz_mode();
            }
            KeyCode::Char('a') | KeyCode::Char('A') => {
                self.open_match_picker();
            }
            KeyCode::Char('o') | KeyCode::Char('O') => {
                self.sort_modal_open = false;
                self.toggle_sort_modal();
                self.status_message = format!(
                    "Sort & Partition Queue (Current: {})",
                    self.sort_mode.label()
                );
            }
            KeyCode::Char('d') | KeyCode::Delete => {
                if !self.queue.is_empty() && self.selected_idx < self.queue.len() {
                    let removed = self.queue.remove(self.selected_idx);
                    self.match_metadata.remove(&removed.entry_id);
                    self.shuffle_history.retain(|&id| id != removed.entry_id);
                    if self.currently_playing_idx == Some(self.selected_idx) {
                        if let Some(ref p) = self.player {
                            p.stop();
                        }
                        self.currently_playing_idx = None;
                        self.active_play_op_id = None;
                        self.clear_pending_play_resolve();
                        self.clear_active_playback_tracking();
                    } else if let Some(curr) = self.currently_playing_idx {
                        if curr > self.selected_idx {
                            self.currently_playing_idx = Some(curr - 1);
                        }
                    }
                    if self.selected_idx >= self.queue.len() && !self.queue.is_empty() {
                        self.selected_idx = self.queue.len() - 1;
                    }
                    self.queue_list_state.select(if self.queue.is_empty() {
                        None
                    } else {
                        Some(self.selected_idx)
                    });
                    self.status_message = format!(
                        "Removed '{} - {}' from streaming queue.",
                        removed.artist, removed.title
                    );
                }
            }
            KeyCode::Char('c') | KeyCode::Char('C') => {
                if let Some(ref p) = self.player {
                    p.stop();
                }
                self.queue_generation = self.queue_generation.wrapping_add(1);
                self.active_play_op_id = None;
                self.clear_pending_play_resolve();
                self.clear_active_playback_tracking();
                self.shuffle_history.clear();
                self.match_metadata.clear();
                self.queue.clear();
                self.currently_playing_idx = None;
                self.selected_idx = 0;
                self.queue_list_state.select(None);
                self.status_message = "Cleared streaming queue.".to_string();
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.account_modal.is_open = false;
                self.saved_playlists_modal.youtube_browser = self.account_modal.selected_browser();
                self.saved_playlists_modal.deduplicate = self.account_modal.deduplicate;
                self.saved_playlists_modal.sort_mode = self.account_modal.sort_mode;
                self.saved_playlists_modal.open();
            }
            _ => {}
        }
    }

    /// Shared handler for actions emitted by the Import & Saved Playlists modal (keyboard or mouse).
    pub fn apply_account_modal_action(&mut self, action: AccountModalAction) {
        match action {
            AccountModalAction::ImportCollections(collections, deduplicate, sort_mode) => {
                let browser = self.account_modal.selected_browser();
                self.status_message = format!(
                    "Importing tracks from {} saved playlists...",
                    collections.len()
                );
                let mut all_items = Vec::new();
                for col in &collections {
                    if let Ok(tracks) =
                        LibrarySyncEngine::fetch_tracks_for_collection(col, &browser)
                    {
                        let n = tracks.len();
                        for (idx, t) in tracks.into_iter().enumerate() {
                            let query = if let Some(ref url) = t.source_url {
                                if url.starts_with("http://") || url.starts_with("https://") {
                                    url.clone()
                                } else {
                                    format!("{} - {}", t.artist, t.title)
                                }
                            } else {
                                format!("{} - {}", t.artist, t.title)
                            };
                            all_items.push(StreamQueueItem {
                                entry_id: next_queue_entry_id(),
                                title: t.title.clone(),
                                artist: t.artist.clone(),
                                album: t.album,
                                duration_secs: t.duration_secs.map(|d| d as u32),
                                quality_tier: AudioQualityTier::Unknown,
                                media_info: None,
                                service: col.service,
                                source_query: query,
                                status: StreamItemStatus::Queued,
                                audio_file_path: None,
                                library_name: col.title.clone(),
                                added_order: if n > 0 {
                                    ((idx as u64 + 1) * 1_000_000) / (n as u64)
                                } else {
                                    0
                                },
                                active_op_id: None,
                            });
                        }
                    }
                }

                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(
                    all_items,
                    deduplicate,
                    sort_mode,
                );
                self.merge_items_into_queue(organized, deduplicate, sort_mode, false);
            }
            AccountModalAction::ImportTracks(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(
                    all_items,
                    deduplicate,
                    sort_mode,
                );
                self.merge_items_into_queue(organized, deduplicate, sort_mode, false);
            }
            AccountModalAction::PlayTracksNow(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(
                    all_items,
                    deduplicate,
                    sort_mode,
                );
                self.merge_items_into_queue(organized, deduplicate, sort_mode, true);
            }
            AccountModalAction::Close => {
                self.status_message = "Closed Import Playlist.".to_string();
            }
        }
    }

    pub fn apply_saved_playlists_action(
        &mut self,
        action: crate::ui::saved_playlists_modal::SavedPlaylistsAction,
    ) {
        use crate::ui::saved_playlists_modal::SavedPlaylistsAction;
        match action {
            SavedPlaylistsAction::PlayTracksNow(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(
                    all_items,
                    deduplicate,
                    sort_mode,
                );
                self.merge_items_into_queue(organized, deduplicate, sort_mode, true);
            }
            SavedPlaylistsAction::AddTracksToQueue(tracks, deduplicate, sort_mode) => {
                let all_items = Self::discovered_tracks_to_queue_items(tracks);
                let organized = LibrarySyncEngine::deduplicate_and_organize_tracks(
                    all_items,
                    deduplicate,
                    sort_mode,
                );
                self.merge_items_into_queue(organized, deduplicate, sort_mode, false);
            }
            SavedPlaylistsAction::OpenImportPlaylist => {
                self.saved_playlists_modal.close();
                self.account_modal.open_for_import();
            }
            SavedPlaylistsAction::SavedListChanged => {
                self.account_modal.reload_link_bank();
            }
            SavedPlaylistsAction::Close => {
                self.status_message = "Closed Saved Playlists.".to_string();
            }
        }
    }
}
