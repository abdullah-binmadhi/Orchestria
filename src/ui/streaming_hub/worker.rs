use super::{PendingResolveRequest, StreamItemStatus, StreamOperationKind, StreamingHubState};
use crate::harvest::stream_resolver::{AudioQualityTier, StreamResolver};
use std::path::PathBuf;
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
        self.match_picker_candidates.clear();
        self.match_picker_selected = 0;
        self.match_picker_error = None;
        self.match_picker_loading = !cfg!(test);
        if !cfg!(test) {
            let tx = self.alt_match_tx.clone();
            thread::spawn(move || {
                let res = StreamResolver::search_alternative_matches(&artist, &title, 6);
                let _ = tx.send((entry_id, res));
            });
        }
    }

    /// Switches a queue entry to an explicitly selected alternate recording URL and re-resolves it.
    pub fn select_alternate_match(
        &mut self,
        candidate: crate::harvest::stream_resolver::StreamMatchCandidate,
    ) {
        let Some(idx) = self.find_index_by_entry_id(self.match_picker_entry_id) else {
            self.match_picker_open = false;
            return;
        };
        let entry_id = self.queue[idx].entry_id;
        let artist = self.queue[idx].artist.clone();
        let title = self.queue[idx].title.clone();
        self.queue[idx].source_query = candidate.url.clone();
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
        self.match_picker_open = false;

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
