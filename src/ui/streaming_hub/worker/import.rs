use super::super::{next_queue_entry_id, StreamItemStatus, StreamQueueItem, StreamingHubState};
use crate::harvest::library_sync::{LibrarySyncEngine, TrackSortMode};
use crate::harvest::playlist_parser::{PlaylistParser, StreamingService};
use crate::harvest::stream_resolver::AudioQualityTier;
use std::thread;

impl StreamingHubState {
    pub(in crate::ui::streaming_hub) fn discovered_tracks_to_queue_items(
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
                    entry_id: next_queue_entry_id(),
                    title: t.title,
                    artist: t.artist,
                    album: t.album,
                    duration_secs: t.duration_secs,
                    quality_tier: AudioQualityTier::Unknown,
                    media_info: None,
                    service: t.service,
                    source_query: query,
                    status: StreamItemStatus::Queued,
                    audio_file_path: None,
                    library_name: t.library_name,
                    added_order: t.added_order,
                    active_op_id: None,
                }
            })
            .collect()
    }

    pub(in crate::ui::streaming_hub) fn merge_items_into_queue(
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
            self.queue_generation = self.queue_generation.wrapping_add(1);
            self.active_play_op_id = None;
            self.clear_pending_play_resolve();
            self.clear_active_playback_tracking();
            self.shuffle_history.clear();
            self.queue = organized;
            self.ensure_unique_entry_ids();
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
            let mut existing_keys: std::collections::HashSet<(String, String)> =
                std::collections::HashSet::new();
            for item in &self.queue {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist)
                        .title
                        .to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title)
                        .title
                        .to_lowercase(),
                );
                existing_keys.insert(key);
            }
            for item in organized {
                let key = (
                    crate::harvest::title_cleaner::clean_title(&item.artist)
                        .title
                        .to_lowercase(),
                    crate::harvest::title_cleaner::clean_title(&item.title)
                        .title
                        .to_lowercase(),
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
                    self.status_message =
                        format!("Scraping {} playlist for preview...", service.label());
                }
                crate::harvest::library_sync::PlaylistPasteMode::AutoPlay => {
                    // Option A on demand: scrape asynchronously straight into Play Queue without auto-saving.
                    self.status_message = format!(
                        "Scraping {} playlist in background (Auto-Play)...",
                        service.label()
                    );
                    let tx = self.playlist_scrape_tx.clone();
                    let url_clone = trimmed.clone();
                    thread::spawn(move || {
                        let parser = PlaylistParser::new();
                        let res =
                            match tokio::runtime::Builder::new_current_thread()
                                .enable_all()
                                .build()
                            {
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

    pub(in crate::ui::streaming_hub) fn enqueue_plain_query(
        &mut self,
        query: &str,
        service: StreamingService,
    ) {
        let (artist, title) = if let Some((a, t)) = query.split_once(" - ") {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("Search Query".to_string(), query.trim().to_string())
        };

        let next_order = self.queue.iter().map(|q| q.added_order).max().unwrap_or(0) + 1;
        self.queue.push(StreamQueueItem {
            entry_id: next_queue_entry_id(),
            title: title.clone(),
            artist: artist.clone(),
            album: "Single Stream".to_string(),
            duration_secs: None,
            quality_tier: AudioQualityTier::Unknown,
            media_info: None,
            service,
            source_query: query.to_string(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: "Manual Search".to_string(),
            added_order: next_order,
            active_op_id: None,
        });

        let new_idx = self.queue.len() - 1;
        self.selected_idx = new_idx;
        self.queue_list_state.select(Some(new_idx));
        self.status_message = format!("Added '{} - {}' to streaming queue.", artist, title);

        if self.currently_playing_idx.is_none() {
            self.play_track_at_index(new_idx);
        }
    }

    pub(super) fn poll_playlist_results(&mut self) {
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
                            entry_id: next_queue_entry_id(),
                            title: t.title,
                            artist: t.artist,
                            album: t.album,
                            duration_secs: t.duration_secs.map(|d| d as u32),
                            quality_tier: AudioQualityTier::Unknown,
                            media_info: None,
                            service,
                            source_query: track_query,
                            status: StreamItemStatus::Queued,
                            audio_file_path: None,
                            library_name: pl_name.clone(),
                            added_order: base_order + 1 + idx as u64,
                            active_op_id: None,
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
    }
}
