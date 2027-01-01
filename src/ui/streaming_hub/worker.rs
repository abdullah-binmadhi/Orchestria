use super::{PendingResolveRequest, StreamItemStatus, StreamOperationKind, StreamingHubState};
use crate::harvest::stream_resolver::{AudioQualityTier, StreamResolver};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::thread;

mod import;
mod playback;
mod resolve;

struct AsyncPlayRequest {
    idx: usize,
    entry_id: u64,
    queue_gen: u64,
    op_id: u64,
    path: PathBuf,
    fmt_label: String,
    from_cache: bool,
}

impl StreamingHubState {
    pub fn poll_stream_worker(&mut self) {
        self.poll_import_actions();
        self.poll_match_results();
        self.poll_playlist_results();
        self.poll_resolution_results();
        self.poll_decode_results();
        self.poll_completion();
    }

    fn poll_import_actions(&mut self) {
        if let Some(action) = self.account_modal.poll_background_sync_action() {
            self.apply_account_modal_action(action);
        }
        if let Some(action) = self.saved_playlists_modal.poll_background_sync_action() {
            self.apply_saved_playlists_action(action);
        }
    }

    fn poll_match_results(&mut self) {
        // Drain non-blocking alternative recording search results
        while let Ok((entry_id, res)) = self.alt_match_rx.try_recv() {
            if entry_id != self.match_picker_entry_id {
                continue;
            }
            self.match_picker_loading = false;
            match res {
                Ok(candidates) => {
                    self.match_picker_candidates = candidates;
                    self.match_picker_selected = 0;
                    self.match_picker_scroll = 0;
                    self.match_picker_error = None;
                }
                Err(err) => {
                    self.match_picker_error = Some(err);
                }
            }
        }
    }

    fn poll_resolution_results(&mut self) {
        const MAX_STREAM_SCAN_PER_TICK: usize = 512;
        const MAX_STREAM_HANDLED_PER_TICK: usize = 64;
        let mut scanned = 0usize;
        let mut handled = 0usize;
        while scanned < MAX_STREAM_SCAN_PER_TICK && handled < MAX_STREAM_HANDLED_PER_TICK {
            let Ok(ev) = self.stream_rx.try_recv() else {
                break;
            };
            scanned += 1;
            // Reject any event belonging to an invalidated queue generation (e.g. after clear/refill).
            if ev.queue_generation != self.queue_generation {
                continue;
            }
            // Resolve target by stable entry_id — never by raw Vec index.
            let Some(idx) = self.find_index_by_entry_id(ev.entry_id) else {
                continue;
            };
            // Verify the operation generation still matches this entry's authorized in-flight op.
            if self.queue[idx].active_op_id != Some(ev.operation_id) {
                continue;
            }
            // Play operations must also match the active playback request generation.
            if ev.kind == StreamOperationKind::Play
                && self.active_play_op_id != Some(ev.operation_id)
            {
                continue;
            }
            handled += 1;

            // Consume the operation token before mutating item state.
            self.queue[idx].active_op_id = None;
            if ev.kind == StreamOperationKind::Play {
                self.active_play_op_id = None;
            }

            match ev.outcome {
                Ok((path, media_props, tier, fmt_label)) => {
                    let query_for_meta = self.queue[idx].source_query.clone();
                    if self.queue[idx].duration_secs.unwrap_or(0) == 0 {
                        if let Some(dur) = media_props.duration_secs.filter(|&d| d > 0) {
                            self.queue[idx].duration_secs = Some(dur as u32);
                        }
                    }
                    self.queue[idx].audio_file_path = Some(path.clone());
                    self.queue[idx].media_info = Some(media_props);
                    self.queue[idx].quality_tier = tier;
                    let (playback_source, matched_recording) =
                        crate::harvest::stream_resolver::describe_playback_source(
                            &query_for_meta,
                            &path,
                            false,
                        );
                    self.match_metadata
                        .entry(ev.entry_id)
                        .and_modify(|m| {
                            m.playback_source = playback_source.clone();
                            m.from_cache = false;
                        })
                        .or_insert(super::StreamMatchMeta {
                            playback_source,
                            matched_recording,
                            from_cache: false,
                        });

                    // Prefetch results cache path/format only and must NEVER initiate playback.
                    if ev.kind == StreamOperationKind::Play && self.player.is_some() {
                        self.start_async_playback(AsyncPlayRequest {
                            idx,
                            entry_id: ev.entry_id,
                            queue_gen: ev.queue_generation,
                            op_id: ev.operation_id,
                            path,
                            fmt_label,
                            from_cache: false,
                        });
                    }
                }
                Err(err) => {
                    // Only active Play failures update item status / banner; prefetch errors are silent.
                    if ev.kind == StreamOperationKind::Play {
                        self.queue[idx].status = StreamItemStatus::Failed(err.clone());
                        self.status_message = format!("Stream resolution failed: {}", err);
                    }
                }
            }
        }
    }

    pub(super) fn default_match_picker_query(artist: &str, title: &str) -> String {
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        if !clean_artist.is_empty()
            && !clean_artist.eq_ignore_ascii_case("search query")
            && !clean_artist.eq_ignore_ascii_case("unknown artist")
            && !clean_title.is_empty()
        {
            format!("{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            clean_artist.to_string()
        }
    }

    /// Opens the Playback Source & Alternative Matches modal for the playing (or selected) track.
    pub fn open_match_picker(&mut self) {
        if self.queue.is_empty() {
            self.status_message = "No track in queue to inspect or switch match.".to_string();
            return;
        }
        self.ensure_unique_entry_ids();
        let target_idx = self
            .currently_playing_idx
            .unwrap_or(self.selected_idx)
            .min(self.queue.len() - 1);
        let entry_id = self.queue[target_idx].entry_id;
        let artist = self.queue[target_idx].artist.clone();
        let title = self.queue[target_idx].title.clone();
        self.match_picker_open = true;
        self.match_picker_entry_id = entry_id;
        self.match_picker_query = Self::default_match_picker_query(&artist, &title);
        self.match_picker_editing_query = false;
        self.trigger_match_picker_search();
    }

    /// Closes the match picker modal and invalidates any in-flight search request.
    pub fn close_match_picker(&mut self) {
        self.match_picker_open = false;
        self.match_picker_editing_query = false;
        self.match_picker_search_seq.fetch_add(1, Ordering::SeqCst);
    }

    /// Launches (or retries) an alternative recording search using `match_picker_query`.
    pub fn trigger_match_picker_search(&mut self) {
        let entry_id = self.match_picker_entry_id;
        let mut query = self.match_picker_query.trim().to_string();
        if query.is_empty() {
            if let Some(item) = self
                .find_index_by_entry_id(entry_id)
                .and_then(|i| self.queue.get(i))
            {
                query = Self::default_match_picker_query(&item.artist, &item.title);
                self.match_picker_query = query.clone();
            }
        }
        let seq = self.match_picker_search_seq.fetch_add(1, Ordering::SeqCst) + 1;
        self.match_picker_candidates.clear();
        self.match_picker_selected = 0;
        self.match_picker_scroll = 0;
        self.match_picker_error = None;
        self.match_picker_editing_query = false;
        if query.is_empty() {
            self.match_picker_loading = false;
            self.match_picker_error =
                Some("Enter a search query to find alternative matches.".to_string());
            return;
        }
        self.match_picker_loading = !cfg!(test);
        if !cfg!(test) {
            let tx = self.alt_match_tx.clone();
            let seq_arc = std::sync::Arc::clone(&self.match_picker_search_seq);
            thread::spawn(move || {
                let res = StreamResolver::search_alternative_matches_query(&query, 8);
                if seq_arc.load(Ordering::SeqCst) == seq {
                    let _ = tx.send((entry_id, res));
                }
            });
        }
    }

    /// Moves the match picker selection by `delta` and keeps it visible in the scroll window.
    pub fn move_match_picker_selection(&mut self, delta: isize) {
        let len = self.match_picker_candidates.len();
        if len == 0 {
            self.match_picker_selected = 0;
            self.match_picker_scroll = 0;
            return;
        }
        let next = (self.match_picker_selected as isize + delta).clamp(0, (len - 1) as isize);
        self.match_picker_selected = next as usize;
        self.ensure_match_picker_selection_visible(self.match_picker_visible_slots.max(1));
    }

    /// Clamps selection and scroll offset so the selected candidate is always visible.
    pub fn ensure_match_picker_selection_visible(&mut self, visible_slots: usize) {
        let len = self.match_picker_candidates.len();
        if len == 0 {
            self.match_picker_selected = 0;
            self.match_picker_scroll = 0;
            return;
        }
        let slots = visible_slots.max(1);
        if self.match_picker_selected >= len {
            self.match_picker_selected = len - 1;
        }
        if self.match_picker_selected < self.match_picker_scroll {
            self.match_picker_scroll = self.match_picker_selected;
        } else if self.match_picker_selected >= self.match_picker_scroll + slots {
            self.match_picker_scroll = self.match_picker_selected + 1 - slots;
        }
        let max_scroll = len.saturating_sub(slots);
        if self.match_picker_scroll > max_scroll {
            self.match_picker_scroll = max_scroll;
        }
    }

    /// Copies the selected candidate's stream URL (or the track's direct URL) to the clipboard.
    pub fn copy_selected_match_url(&mut self) {
        let url = self
            .match_picker_candidates
            .get(self.match_picker_selected)
            .map(|c| c.url.clone())
            .or_else(|| {
                self.find_index_by_entry_id(self.match_picker_entry_id)
                    .and_then(|i| self.queue.get(i))
                    .map(|it| it.source_query.trim().to_string())
                    .filter(|q| q.starts_with("http://") || q.starts_with("https://"))
            });
        let Some(url) = url else {
            self.status_message = "No stream URL available to copy yet.".to_string();
            return;
        };
        #[cfg(test)]
        let copy_res: Result<(), String> = Ok(());
        #[cfg(not(test))]
        let copy_res = crate::ui::context_menu::copy_to_clipboard(&url);
        match copy_res {
            Ok(()) => {
                self.status_message = format!("Copied stream URL: {}", url);
            }
            Err(err) => {
                self.status_message = format!("Clipboard copy failed: {}", err);
            }
        }
    }

    /// Switches a queue entry to an explicitly selected alternate recording URL and re-resolves it.
    pub fn select_alternate_match(
        &mut self,
        candidate: crate::harvest::stream_resolver::StreamMatchCandidate,
    ) {
        let Some(idx) = self.find_index_by_entry_id(self.match_picker_entry_id) else {
            self.close_match_picker();
            return;
        };
        let entry_id = self.queue[idx].entry_id;
        let artist = self.queue[idx].artist.clone();
        let title = self.queue[idx].title.clone();
        self.queue[idx].source_query = candidate.url.clone();
        if let Some(dur) = candidate.duration_secs.filter(|&d| d > 0) {
            self.queue[idx].duration_secs = Some(dur);
        }
        self.queue[idx].audio_file_path = None;
        self.queue[idx].media_info = None;
        self.queue[idx].quality_tier = AudioQualityTier::Unknown;
        self.match_metadata.insert(
            entry_id,
            super::StreamMatchMeta {
                playback_source: candidate.source_label.clone(),
                matched_recording: format!("{} — {}", candidate.title, candidate.uploader),
                from_cache: false,
            },
        );
        self.close_match_picker();

        if let Some(ref p) = self.player {
            p.clear();
        }
        let op_id = self.allocate_operation_id();
        let queue_gen = self.queue_generation;
        self.clear_active_playback_tracking();
        self.currently_playing_idx = Some(idx);
        self.active_play_op_id = Some(op_id);
        self.queue[idx].status = StreamItemStatus::Resolving;
        self.queue[idx].active_op_id = Some(op_id);
        self.status_message = format!("Switching playback match to '{}'...", candidate.title);

        let query = self.queue[idx].source_query.clone();
        self.spawn_play_resolve(PendingResolveRequest {
            op_id,
            queue_gen,
            entry_id,
            query,
            artist,
            title,
            direct_url: Some(candidate.url),
        });
    }
}
