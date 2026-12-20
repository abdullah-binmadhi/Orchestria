use super::{LoopMode, StreamItemStatus, StreamQueueItem, StreamingHubState};
use crate::harvest::library_sync::{LibrarySyncEngine, TrackSortMode};
use crate::harvest::playlist_parser::{PlaylistParser, StreamingService};
use crate::harvest::stream_resolver::{AudioQualityTier, StreamResolver};
use std::thread;

impl StreamingHubState {
    pub(super) fn discovered_tracks_to_queue_items(
        tracks: Vec<crate::harvest::library_sync::DiscoveredTrackItem>,
    ) -> Vec<StreamQueueItem> {
        tracks
            .into_iter()
            .map(|t| {
                let query = if t.id.starts_with("http://") || t.id.starts_with("https://") {
                    t.id.clone()
                } else {
                    format!("{} - {}", t.artist, t.title)
                };
                StreamQueueItem {
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    quality_tier: AudioQualityTier::CloudOpus160,
                    service: t.service,
                    source_query: query,
                    status: StreamItemStatus::Queued,
                    audio_file_path: None,
                    library_name: t.library_name,
                    added_order: t.added_order,
                }
            })
            .collect()
    }

    pub(super) fn merge_items_into_queue(
        &mut self,
        organized: Vec<StreamQueueItem>,
        deduplicate: bool,
        sort_mode: TrackSortMode,
        replace_and_play: bool,
    ) {
        if replace_and_play {
            if let Some(ref p) = self.player {
                p.pause();
            }
            self.queue = organized;
            self.currently_playing_idx = None;
            self.selected_idx = 0;
            self.apply_sort_mode(sort_mode);
            if !self.queue.is_empty() {
                self.queue_list_state.select(Some(0));
                self.play_track_at_index(0);
                self.status_message = format!(
                    "Playing playlist ({} songs loaded into queue).",
                    self.queue.len()
                );
            }
            return;
        }

        let mut added_new = 0;
        let mut skipped_duplicates = 0;

        if deduplicate {
            self.deduplicate_queue();
            let mut existing_keys: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();
            for item in &self.queue {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                );
                existing_keys.insert(key);
            }
            for item in organized {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist).title.to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title).title.to_lowercase(),
                );
                if existing_keys.contains(&key) {
                    skipped_duplicates += 1;
                } else {
                    existing_keys.insert(key);
                    self.queue.push(item);
                    added_new += 1;
                }
            }
        } else {
            for item in organized {
                self.queue.push(item);
                added_new += 1;
            }
        }

        self.apply_sort_mode(sort_mode);
        if self.currently_playing_idx.is_none() && !self.queue.is_empty() {
            self.play_track_at_index(0);
        }
        if skipped_duplicates > 0 {
            self.status_message = format!(
                "Added {} new song(s) (skipped {} duplicate(s)) · Queue: {} tracks.",
                added_new,
                skipped_duplicates,
                self.queue.len()
            );
        } else {
            self.status_message = format!(
                "Added {} song(s) to Play Queue · Total: {} tracks.",
                added_new,
                self.queue.len()
            );
        }
    }

    pub fn submit_search_or_url(&mut self, query: String) {
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let service = StreamingService::detect(&trimmed);
        if StreamingService::is_playlist_url(&trimmed) {
            match self.account_modal.playlist_paste_mode {
                crate::harvest::library_sync::PlaylistPasteMode::PreviewFirst => {
                    // Middle Ground Default (Option B + 1-click Play): save, open preview modal, scrape in background!
                    self.account_modal.open_and_scrape_url(&trimmed);
                    self.status_message = format!(
                        "Scraping {} playlist for preview...",
                        service.label()
                    );
                }
                crate::harvest::library_sync::PlaylistPasteMode::AutoPlay => {
                    // Option A on demand: save to Saved Playlists & scrape asynchronously straight into Play Queue!
                    self.account_modal.link_bank_modal.store.add_link(&trimmed, None, None);
                    let _ = self.account_modal.link_bank_modal.store.save();
                    self.status_message = format!(
                        "Scraping {} playlist in background (Auto-Play)...",
                        service.label()
                    );
                    let tx = self.playlist_scrape_tx.clone();
                    let url_clone = trimmed.clone();
                    thread::spawn(move || {
                        let parser = PlaylistParser::new();
                        let res = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                            Ok(rt) => rt.block_on(async move {
                                parser.parse_url_or_path(&url_clone).await
                            }),
                            Err(e) => Err(format!("Runtime build error: {}", e)),
                        };
                        match res {
                            Ok(pl) if !pl.tracks.is_empty() => {
                                let mut bank = crate::harvest::link_bank::LinkBankStore::load();
                                bank.update_metadata(&trimmed, &pl.name, pl.tracks.len());
                                let _ = tx.send(Ok((trimmed, service, pl)));
                            }
                            Ok(_) => {
                                let _ = tx.send(Err("No tracks found in playlist. Make sure it is Public or Unlisted.".to_string()));
                            }
                            Err(e) => {
                                let _ = tx.send(Err(e));
                            }
                        }
                    });
                }
            }
        } else {
            self.enqueue_plain_query(&trimmed, service);
        }
    }

    pub(super) fn enqueue_plain_query(&mut self, query: &str, service: StreamingService) {
        let (artist, title) = if let Some((a, t)) = query.split_once(" - ") {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("Search Query".to_string(), query.trim().to_string())
        };

        let next_order = self.queue.iter().map(|q| q.added_order).max().unwrap_or(0) + 1;
        self.queue.push(StreamQueueItem {
            title: title.clone(),
            artist: artist.clone(),
            album: "Single Stream".to_string(),
            duration_secs: None,
            quality_tier: AudioQualityTier::CloudOpus160,
            service,
            source_query: query.to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Manual Search".to_string(),
            added_order: next_order,
        });

        let new_idx = self.queue.len() - 1;
        self.selected_idx = new_idx;
        self.queue_list_state.select(Some(new_idx));
        self.status_message = format!("Added '{} - {}' to streaming queue.", artist, title);

        if self.currently_playing_idx.is_none() {
            self.play_track_at_index(new_idx);
        }
    }

    pub fn compute_next_index(&self) -> Option<usize> {
        if self.queue.is_empty() {
            return None;
        }
        if self.shuffle {
            let total = self.queue.len();
            if total == 1 {
                return Some(0);
            }
            use std::time::{SystemTime, UNIX_EPOCH};
            let seed = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().subsec_nanos() as usize;
            let mut candidates: Vec<usize> = (0..total)
                .filter(|&i| Some(i) != self.currently_playing_idx && !self.shuffle_history.contains(&i))
                .collect();
            if candidates.is_empty() {
                candidates = (0..total).filter(|&i| Some(i) != self.currently_playing_idx).collect();
            }
            if !candidates.is_empty() {
                let chosen = candidates[seed % candidates.len()];
                Some(chosen)
            } else {
                Some(0)
            }
        } else {
            match self.currently_playing_idx {
                Some(curr) => {
                    if curr + 1 < self.queue.len() {
                        Some(curr + 1)
                    } else if self.loop_mode == LoopMode::All {
                        Some(0)
                    } else {
                        None
                    }
                }
                None => Some(0),
            }
        }
    }

    pub fn prefetch_next_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if let Some(next_idx) = self.compute_next_index() {
            if next_idx < self.queue.len() {
                let (artist, title, query, existing_path) = {
                    let item = &self.queue[next_idx];
                    (item.artist.clone(), item.title.clone(), item.source_query.clone(), item.audio_file_path.clone())
                };

                // If already cached on disk, skip background fetch
                if existing_path.as_ref().map(|p| p.exists()).unwrap_or(false)
                    || StreamResolver::find_cached_audio_file(&query, &artist, &title).is_some()
                {
                    return;
                }

                let tx = self.stream_tx.clone();
                // req_id = 0 signifies background prefetch without interrupting active playback
                thread::spawn(move || {
                    if let Ok((file_path, tier, fmt_label)) = StreamResolver::resolve_and_fetch_audio(&query, &artist, &title) {
                        let _ = tx.send(Ok((0, next_idx, file_path, tier, fmt_label)));
                    }
                });
            }
        }
    }

    pub fn play_track_at_index(&mut self, idx: usize) {
        if idx >= self.queue.len() {
            return;
        }

        // 1. Immediately silence old audio and flush sample buffers so track change is instant and silent
        if let Some(ref p) = self.player {
            p.clear();
        }

        // 2. Update status of previous track
        if let Some(prev) = self.currently_playing_idx {
            if prev != idx {
                if let Some(item) = self.queue.get_mut(prev) {
                    if item.status == StreamItemStatus::Playing {
                        item.status = StreamItemStatus::Paused;
                    } else if item.status == StreamItemStatus::Resolving {
                        item.status = StreamItemStatus::Queued;
                    }
                }
            }
        }

        // 3. Immediately mark current track as active in UI state
        self.currently_playing_idx = Some(idx);
        self.selected_idx = idx;
        self.queue_list_state.select(Some(idx));

        let (artist, title, query, existing_path) = {
            let item = &self.queue[idx];
            (item.artist.clone(), item.title.clone(), item.source_query.clone(), item.audio_file_path.clone())
        };

        // Instant Cache Fast-Path: Check if audio is already present on disk in temporary directory
        let cached_hit = existing_path.filter(|p| p.exists()).map(|p| {
            let tier = self.queue[idx].quality_tier;
            (p, tier, format!("{} (Instant Cache)", tier.label()))
        }).or_else(|| {
            StreamResolver::find_cached_audio_file(&query, &artist, &title).map(|(p, tier, label)| {
                if let Some(item) = self.queue.get_mut(idx) {
                    item.audio_file_path = Some(p.clone());
                    item.quality_tier = tier;
                }
                (p, tier, label)
            })
        });

        if let Some((path, _, fmt_label)) = cached_hit {
            if let Some(ref p) = self.player {
                if p.load_file(&path).is_ok() {
                    p.play();
                    if let Some(item) = self.queue.get_mut(idx) {
                        item.status = StreamItemStatus::Playing;
                    }
                    self.status_message = format!("Instant Playback: {} - {} [{} | Active DSP]", artist, title, fmt_label);
                    self.prefetch_next_track();
                    return;
                }
            }
        }

        if let Some(item) = self.queue.get_mut(idx) {
            item.status = StreamItemStatus::Resolving;
        }
        self.status_message = format!("Resolving cloud audio stream for '{} - {}'...", artist, title);

        self.stream_request_id += 1;
        let req_id = self.stream_request_id;
        let tx = self.stream_tx.clone();

        thread::spawn(move || {
            match StreamResolver::resolve_and_fetch_audio(&query, &artist, &title) {
                Ok((file_path, tier, fmt_label)) => {
                    let _ = tx.send(Ok((req_id, idx, file_path, tier, fmt_label)));
                }
                Err(err) => {
                    let _ = tx.send(Err((req_id, idx, err)));
                }
            }
        });
    }

    pub fn play_next(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if let Some(next_idx) = self.compute_next_index() {
            if self.shuffle {
                if let Some(curr) = self.currently_playing_idx {
                    self.shuffle_history.push(curr);
                    if self.shuffle_history.len() > self.queue.len() {
                        self.shuffle_history.remove(0);
                    }
                }
            }
            self.selected_idx = next_idx;
            self.queue_list_state.select(Some(next_idx));
            self.play_track_at_index(next_idx);
        } else if self.loop_mode == LoopMode::All {
            self.selected_idx = 0;
            self.queue_list_state.select(Some(0));
            self.play_track_at_index(0);
        } else {
            self.status_message = "Reached end of streaming queue. [R] Loop or [Z] Shuffle to replay.".to_string();
        }
    }

    pub fn play_previous(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.shuffle && !self.shuffle_history.is_empty() {
            let prev_idx = self.shuffle_history.pop().unwrap_or(0);
            self.selected_idx = prev_idx;
            self.queue_list_state.select(Some(prev_idx));
            self.play_track_at_index(prev_idx);
            return;
        }
        let prev_idx = match self.currently_playing_idx {
            Some(curr) if curr > 0 => curr - 1,
            _ => self.queue.len().saturating_sub(1),
        };
        self.selected_idx = prev_idx;
        self.queue_list_state.select(Some(prev_idx));
        self.play_track_at_index(prev_idx);
    }

    pub fn poll_stream_worker(&mut self) {
        if let Some(action) = self.account_modal.poll_background_sync_action() {
            self.apply_account_modal_action(action);
        }

        // Drain non-blocking Auto-Play playlist scrape results
        while let Ok(scrape_res) = self.playlist_scrape_rx.try_recv() {
            match scrape_res {
                Ok((_url, service, playlist)) => {
                    let count = playlist.tracks.len();
                    let pl_name = playlist.name.clone();
                    let base_order = self.queue.iter().map(|q| q.added_order).max().unwrap_or(0);
                    for (idx, t) in playlist.tracks.into_iter().enumerate() {
                        let track_query = if let Some(ref url) = t.source_url {
                            if (url.starts_with("http://") || url.starts_with("https://"))
                                && !url.contains("/playlist")
                                && !url.contains("list=")
                            {
                                url.clone()
                            } else {
                                format!("{} - {}", t.artist, t.title)
                            }
                        } else {
                            format!("{} - {}", t.artist, t.title)
                        };
                        self.queue.push(StreamQueueItem {
                            title: t.title,
                            artist: t.artist,
                            album: t.album,
                            duration_secs: t.duration_secs.map(|d| d as u32),
                            quality_tier: AudioQualityTier::CloudOpus160,
                            service,
                            source_query: track_query,
                            status: StreamItemStatus::Queued,
                            audio_file_path: None,
                            library_name: pl_name.clone(),
                            added_order: base_order + 1 + idx as u64,
                        });
                    }
                    self.account_modal.link_bank_modal.store.reload();
                    if !self.account_modal.discovered_collections.is_empty() {
                        if let Some(existing) = self
                            .account_modal
                            .discovered_collections
                            .iter_mut()
                            .find(|c| c.url.trim().eq_ignore_ascii_case(_url.trim()))
                        {
                            existing.title = pl_name.clone();
                            existing.track_count = count;
                        } else {
                            self.account_modal.discovered_collections =
                                LibrarySyncEngine::load_saved_playlists();
                        }
                    }
                    self.status_message = format!(
                        "Loaded {} songs from {} playlist '{}' (saved to Saved Playlists).",
                        count,
                        service.label(),
                        pl_name
                    );
                    if self.currently_playing_idx.is_none() && !self.queue.is_empty() {
                        self.play_track_at_index(0);
                    }
                }
                Err(err) => {
                    self.status_message = format!("Playlist scrape failed: {}", err);
                }
            }
        }

        while let Ok(result) = self.stream_rx.try_recv() {
            match result {
                Ok((req_id, idx, path, tier, fmt_label)) => {
                    if let Some(item) = self.queue.get_mut(idx) {
                        item.audio_file_path = Some(path.clone());
                        item.quality_tier = tier;
                        if item.status == StreamItemStatus::Resolving && req_id != self.stream_request_id {
                            item.status = StreamItemStatus::Queued;
                        }
                    }
                    // Only load and start playback if this response matches the active request
                    if req_id != 0 && req_id == self.stream_request_id {
                        if let Some(ref p) = self.player {
                            match p.load_file(&path) {
                                Ok(_) => {
                                    p.play();
                                    self.currently_playing_idx = Some(idx);
                                    if let Some(item) = self.queue.get_mut(idx) {
                                        item.status = StreamItemStatus::Playing;
                                        self.status_message = format!("Now Streaming: {} - {} [{} | DSP Rack Active]", item.artist, item.title, fmt_label);
                                    }
                                    self.prefetch_next_track();
                                }
                                Err(err) => {
                                    if let Some(item) = self.queue.get_mut(idx) {
                                        item.status = StreamItemStatus::Failed(err.clone());
                                    }
                                    self.status_message = format!("Playback error: {}", err);
                                    // Remove corrupt file so retry works
                                    let _ = std::fs::remove_file(&path);
                                }
                            }
                        }
                    }
                }
                Err((req_id, idx, err)) => {
                    if let Some(item) = self.queue.get_mut(idx) {
                        if item.status == StreamItemStatus::Resolving {
                            item.status = if req_id == self.stream_request_id {
                                StreamItemStatus::Failed(err.clone())
                            } else {
                                StreamItemStatus::Queued
                            };
                        }
                    }
                    if req_id == self.stream_request_id {
                        self.status_message = format!("Stream resolution failed: {}", err);
                    }
                }
            }
        }

        // Autoplay & Loop handling: When current track finishes playing
        if let Some(ref p) = self.player {
            if p.consume_finished() {
                if let Some(curr) = self.currently_playing_idx {
                    if self.loop_mode == LoopMode::Single {
                        // Rewind directly in memory with zero network delay and replay
                        p.restart();
                        if let Some(item) = self.queue.get(curr) {
                            self.status_message = format!("Looping Track: {} - {} [Single Repeat Active]", item.artist, item.title);
                        }
                    } else {
                        if let Some(item) = self.queue.get_mut(curr) {
                            item.status = StreamItemStatus::Completed;
                        }
                        if self.shuffle || curr + 1 < self.queue.len() || self.loop_mode == LoopMode::All {
                            self.play_next();
                        } else {
                            p.stop();
                            self.status_message = "Queue finished. Autoplay idle. Press [R] to Loop or [Z] to Shuffle.".to_string();
                        }
                    }
                }
            }
        }
    }
}
