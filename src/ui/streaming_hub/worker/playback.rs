use super::super::{
    format_track_time, LoopMode, PendingResolveRequest, StreamItemStatus, StreamingHubState,
};
use super::AsyncPlayRequest;
use crate::dsp::{PlaybackErrorKind, PlaybackOwner, TrackCompletion};
use crate::harvest::stream_resolver::{
    is_app_owned_cache_file, is_app_owned_cache_path, AudioQualityTier,
};
#[cfg(test)]
use crate::harvest::stream_resolver::{is_app_owned_cache_file_in, is_app_owned_cache_path_in};
use std::path::Path;

impl StreamingHubState {
    pub(in crate::ui::streaming_hub) fn clear_active_playback_tracking(&mut self) {
        self.active_playback_gen = None;
        self.active_playback_entry_id = None;
        self.active_playback_path = None;
        self.active_playback_fmt_label = None;
        self.active_playback_from_cache = false;
    }

    fn is_removable_cache_file(&self, path: &Path) -> bool {
        #[cfg(test)]
        if let Some(ref override_dir) = self.cache_dir_override {
            return is_app_owned_cache_file_in(path, override_dir);
        }
        is_app_owned_cache_file(path)
    }

    fn is_removable_cache_path(&self, path: &Path) -> bool {
        #[cfg(test)]
        if let Some(ref override_dir) = self.cache_dir_override {
            return is_app_owned_cache_path_in(path, override_dir);
        }
        is_app_owned_cache_path(path)
    }

    /// Returns the unified `(current_secs, total_secs)` for the active Stream track.
    /// Prefers the player's measured timeline while defending against missing or truncated
    /// container headers using probed `media_info` and queue metadata, and never returns
    /// `total < current` while playing.
    pub fn active_track_time(&self) -> (f32, f32) {
        let (cur_raw, player_total) = self
            .player
            .as_ref()
            .map(|p| p.position())
            .unwrap_or((0.0, 0.0));
        let cur = cur_raw.max(0.0);
        let meta_total = self
            .currently_playing_idx
            .and_then(|idx| self.queue.get(idx))
            .and_then(|item| {
                item.media_info
                    .as_ref()
                    .and_then(|m| m.duration_secs)
                    .filter(|&d| d > 0)
                    .map(|d| d as f32)
                    .or_else(|| item.duration_secs.filter(|&d| d > 0).map(|d| d as f32))
            });
        let total = if player_total > 0.0 {
            if let Some(meta) = meta_total {
                if player_total < 15.0 && meta >= player_total * 2.0 {
                    meta
                } else {
                    player_total
                }
            } else {
                player_total
            }
        } else {
            meta_total.unwrap_or(0.0)
        };
        let total = if cur > 0.0 { total.max(cur) } else { total.max(0.0) };
        (cur, total)
    }

    pub fn seek_active_track_by(&mut self, delta_secs: f32) {
        if self.player.is_none() {
            return;
        }
        let (cur_before, total_before) = self.active_track_time();
        let target = if total_before > 0.0 {
            (cur_before + delta_secs).clamp(0.0, total_before)
        } else {
            (cur_before + delta_secs).max(0.0)
        };
        let Some(ref p) = self.player else {
            return;
        };
        p.seek_to_secs(target);
        if p.is_streaming_mode() {
            let new_gen = p.current_generation();
            self.active_playback_gen = Some(new_gen);
            if let Some(idx) = self.currently_playing_idx {
                if let Some(item) = self.queue.get(idx) {
                    self.active_playback_entry_id = Some(item.entry_id);
                    self.active_playback_path = item.audio_file_path.clone();
                    self.active_playback_fmt_label = Some(
                        item.media_info
                            .as_ref()
                            .map(|m| m.format_label())
                            .unwrap_or_else(|| "Audio".to_string()),
                    );
                    self.active_playback_from_cache = true;
                }
            }
        }
        let (cur, total) = self.active_track_time();
        let sign = if delta_secs >= 0.0 { "+" } else { "" };
        self.status_message = format!(
            "Seek {sign}{:.0}s [{} / {}]",
            delta_secs,
            format_track_time(cur),
            format_track_time(total)
        );
    }

    pub(super) fn start_async_playback(&mut self, req: AsyncPlayRequest) {
        let AsyncPlayRequest {
            idx,
            entry_id,
            queue_gen,
            op_id,
            path,
            fmt_label,
            from_cache,
        } = req;
        let (query, artist, title, duration_hint_secs) = match self.queue.get(idx) {
            Some(item) => {
                let dur_hint = item
                    .media_info
                    .as_ref()
                    .and_then(|m| m.duration_secs)
                    .filter(|&d| d > 0)
                    .map(|d| d as f32)
                    .or_else(|| item.duration_secs.filter(|&d| d > 0).map(|d| d as f32));
                (
                    item.source_query.clone(),
                    item.artist.clone(),
                    item.title.clone(),
                    dur_hint,
                )
            }
            None => return,
        };
        let (playback_source, matched_recording) =
            crate::harvest::stream_resolver::describe_playback_source(&query, &path, from_cache);
        self.match_metadata
            .entry(entry_id)
            .and_modify(|m| {
                m.playback_source = playback_source.clone();
                m.from_cache = from_cache;
            })
            .or_insert(super::super::StreamMatchMeta {
                playback_source,
                matched_recording,
                from_cache,
            });

        if let Some(ref p) = self.player {
            let gen = p.start_streaming_session_with_duration_hint(
                path.clone(),
                0.0,
                true,
                PlaybackOwner::StreamingHub,
                entry_id,
                queue_gen,
                duration_hint_secs,
            );
            // Ownership transferred to the player's bounded async decode session.
            self.active_play_op_id = None;
            if let Some(item) = self.queue.get_mut(idx) {
                item.status = StreamItemStatus::Resolving;
                item.active_op_id = None;
            }
            self.currently_playing_idx = Some(idx);
            self.active_playback_gen = Some(gen);
            self.active_playback_entry_id = Some(entry_id);
            self.active_playback_path = Some(path);
            self.active_playback_fmt_label = Some(fmt_label.clone());
            self.active_playback_from_cache = from_cache;
            self.status_message = format!("Loading: {} - {} [{}]", artist, title, fmt_label);
        } else {
            self.active_play_op_id = Some(op_id);
            if let Some(item) = self.queue.get_mut(idx) {
                item.status = StreamItemStatus::Resolving;
                item.active_op_id = Some(op_id);
            }
            self.status_message = format!("Loading: {} - {} [{}]", artist, title, fmt_label);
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
            let seed = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .subsec_nanos() as usize;
            let mut candidates: Vec<usize> = (0..total)
                .filter(|&i| {
                    Some(i) != self.currently_playing_idx
                        && !self.shuffle_history.contains(&self.queue[i].entry_id)
                })
                .collect();
            if candidates.is_empty() {
                candidates = (0..total)
                    .filter(|&i| Some(i) != self.currently_playing_idx)
                    .collect();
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

    pub fn play_track_at_index(&mut self, idx: usize) {
        if idx >= self.queue.len() {
            return;
        }
        self.ensure_unique_entry_ids();

        // 1. Immediately silence old audio and flush sample buffers so track change is instant and silent
        if let Some(ref p) = self.player {
            p.clear();
        }

        // 2. Cancel any prior active play operation and update status of previous track
        self.active_play_op_id = None;
        self.clear_active_playback_tracking();
        if let Some(prev) = self.currently_playing_idx {
            if prev != idx {
                if let Some(item) = self.queue.get_mut(prev) {
                    if item.status == StreamItemStatus::Playing {
                        item.status = StreamItemStatus::Paused;
                    } else if item.status == StreamItemStatus::Resolving {
                        item.status = StreamItemStatus::Queued;
                    }
                    // Invalidate any stale in-flight operation for the superseded track
                    item.active_op_id = None;
                }
            }
        }

        // 3. Immediately mark current track as active and loading in UI state
        self.currently_playing_idx = Some(idx);
        self.selected_idx = idx;
        self.queue_list_state.select(Some(idx));

        let (entry_id, artist, title, query, existing_path, cached_fmt_label) = {
            let item = &self.queue[idx];
            let fmt_label = item
                .media_info
                .as_ref()
                .map(|m| m.format_label())
                .unwrap_or_else(|| "Audio".to_string());
            (
                item.entry_id,
                item.artist.clone(),
                item.title.clone(),
                item.source_query.clone(),
                item.audio_file_path.clone(),
                fmt_label,
            )
        };

        let op_id = self.allocate_operation_id();
        let queue_gen = self.queue_generation;

        // Route both known-path (cache hit) and unresolved tracks through the same async path.
        // Never call `probe_media`, `find_cached_audio_file`, or synchronous decode on the UI thread.
        if let Some(path) = existing_path {
            self.clear_pending_play_resolve();
            self.start_async_playback(AsyncPlayRequest {
                idx,
                entry_id,
                queue_gen,
                op_id,
                path,
                fmt_label: cached_fmt_label,
                from_cache: true,
            });
            return;
        }

        self.active_play_op_id = Some(op_id);
        if let Some(item) = self.queue.get_mut(idx) {
            item.status = StreamItemStatus::Resolving;
            item.active_op_id = Some(op_id);
        }
        self.status_message = format!(
            "Resolving cloud audio stream for '{} - {}'...",
            artist, title
        );

        self.spawn_play_resolve(PendingResolveRequest {
            op_id,
            queue_gen,
            entry_id,
            query,
            artist,
            title,
            direct_url: None,
        });
    }

    pub fn play_next(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        self.ensure_unique_entry_ids();
        if let Some(next_idx) = self.compute_next_index() {
            if self.shuffle {
                if let Some(curr) = self.currently_playing_idx {
                    if let Some(item) = self.queue.get(curr) {
                        self.shuffle_history.push(item.entry_id);
                        if self.shuffle_history.len() > self.queue.len() {
                            self.shuffle_history.remove(0);
                        }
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
            self.status_message =
                "Reached end of streaming queue. [R] Loop or [Z] Shuffle to replay.".to_string();
        }
    }

    pub fn play_previous(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        if self.shuffle {
            while let Some(prev_id) = self.shuffle_history.pop() {
                if let Some(prev_idx) = self.find_index_by_entry_id(prev_id) {
                    self.selected_idx = prev_idx;
                    self.queue_list_state.select(Some(prev_idx));
                    self.play_track_at_index(prev_idx);
                    return;
                }
            }
        }
        let prev_idx = match self.currently_playing_idx {
            Some(curr) if curr > 0 => curr - 1,
            _ => self.queue.len().saturating_sub(1),
        };
        self.selected_idx = prev_idx;
        self.queue_list_state.select(Some(prev_idx));
        self.play_track_at_index(prev_idx);
    }

    /// Handles a verified end-of-track event belonging strictly to `PlaybackOwner::StreamingHub`.
    pub(crate) fn handle_track_completion(&mut self, completion: TrackCompletion) {
        let session = completion.session;
        if session.owner != PlaybackOwner::StreamingHub {
            return;
        }
        if session.owner_context_id != self.queue_generation {
            return;
        }
        let Some(curr) = self.find_index_by_entry_id(session.owner_entry_id) else {
            return;
        };
        if self.currently_playing_idx != Some(curr) {
            return;
        }
        let Some(ref p) = self.player else {
            return;
        };
        if self.loop_mode == LoopMode::Single {
            // Rewind via the active session (async reopen in streaming mode) and track generation.
            p.restart();
            let restarted_gen = p.current_generation();
            let (entry_id, path, fmt_label) = match self.queue.get(curr) {
                Some(item) => (
                    item.entry_id,
                    item.audio_file_path.clone(),
                    item.media_info
                        .as_ref()
                        .map(|m| m.format_label())
                        .unwrap_or_else(|| "Audio".to_string()),
                ),
                None => (session.owner_entry_id, None, "Audio".to_string()),
            };
            if p.is_streaming_mode() {
                self.active_playback_gen = Some(restarted_gen);
                self.active_playback_entry_id = Some(entry_id);
                self.active_playback_path = path;
                self.active_playback_fmt_label = Some(fmt_label);
                self.active_playback_from_cache = true;
            }
            if let Some(item) = self.queue.get(curr) {
                self.status_message = format!(
                    "Looping Track: {} - {} [Single Repeat Active]",
                    item.artist, item.title
                );
            }
        } else {
            if let Some(item) = self.queue.get_mut(curr) {
                item.status = StreamItemStatus::Completed;
            }
            if self.shuffle || curr + 1 < self.queue.len() || self.loop_mode == LoopMode::All {
                self.play_next();
            } else {
                p.stop();
                self.status_message =
                    "Queue finished. Autoplay idle. Press [R] to Loop or [Z] to Shuffle."
                        .to_string();
            }
        }
    }

    pub(super) fn poll_decode_results(&mut self) {
        // Drain bounded async decode completion reports strictly for StreamingHub.
        const MAX_ASYNC_RESULTS_PER_TICK: usize = 16;
        for _ in 0..MAX_ASYNC_RESULTS_PER_TICK {
            let Some(res) = self
                .player
                .as_ref()
                .and_then(|p| p.poll_async_load_for_owner(PlaybackOwner::StreamingHub))
            else {
                break;
            };
            if res.owner != PlaybackOwner::StreamingHub
                || res.owner_context_id != self.queue_generation
            {
                continue;
            }
            let current_gen_matches = self
                .player
                .as_ref()
                .map(|p| p.current_generation() == res.generation)
                .unwrap_or(false);
            if !current_gen_matches {
                continue;
            }
            let active_entry_matches = self
                .currently_playing_idx
                .and_then(|i| self.queue.get(i))
                .map(|item| item.entry_id == res.owner_entry_id)
                .unwrap_or(false);
            let tracked_matches = self.active_playback_gen == Some(res.generation)
                && self.active_playback_entry_id == Some(res.owner_entry_id);
            if !tracked_matches && !active_entry_matches {
                continue;
            }
            let Some(idx) = self.find_index_by_entry_id(res.owner_entry_id) else {
                self.clear_active_playback_tracking();
                continue;
            };
            if self.currently_playing_idx != Some(idx) {
                self.clear_active_playback_tracking();
                continue;
            }
            let fmt_label = self
                .active_playback_fmt_label
                .clone()
                .or_else(|| {
                    self.queue[idx]
                        .media_info
                        .as_ref()
                        .map(|m| m.format_label())
                })
                .unwrap_or_else(|| "Audio".to_string());
            let from_cache = self.active_playback_from_cache;
            let expected_path = self
                .active_playback_path
                .clone()
                .or_else(|| self.queue[idx].audio_file_path.clone());
            self.clear_active_playback_tracking();

            match res.result {
                Ok(info) => {
                    let (artist, title) = {
                        let item = &mut self.queue[idx];
                        if info.duration_secs >= 1.0 && item.duration_secs.unwrap_or(0) == 0 {
                            item.duration_secs = Some(info.duration_secs.round() as u32);
                        }
                        item.status = if res.autoplay {
                            StreamItemStatus::Playing
                        } else {
                            StreamItemStatus::Paused
                        };
                        (item.artist.clone(), item.title.clone())
                    };
                    if res.autoplay {
                        let keep_loop_banner = self.loop_mode == LoopMode::Single
                            && self.status_message.starts_with("Looping Track:");
                        if !keep_loop_banner {
                            self.status_message = if from_cache {
                                format!(
                                    "Instant Playback: {} - {} [{} | Active DSP]",
                                    artist, title, fmt_label
                                )
                            } else {
                                format!(
                                    "Now Streaming: {} - {} [{} | DSP Rack Active]",
                                    artist, title, fmt_label
                                )
                            };
                            self.prefetch_next_track();
                        }
                    } else {
                        self.status_message = format!("Loaded: {} - {} (Paused)", artist, title);
                    }
                }
                Err(err) => {
                    let kind = res.error_kind.unwrap_or(PlaybackErrorKind::DecoderFailed);
                    match kind {
                        PlaybackErrorKind::Cancelled => {}
                        PlaybackErrorKind::MissingFile => {
                            if expected_path.as_deref() == Some(res.path.as_path())
                                && self.is_removable_cache_path(&res.path)
                            {
                                self.queue[idx].audio_file_path = None;
                                self.queue[idx].media_info = None;
                                self.queue[idx].quality_tier = AudioQualityTier::Unknown;
                            }
                            let msg = format!("Missing file: {}", err);
                            self.queue[idx].status = StreamItemStatus::Failed(msg.clone());
                            self.status_message =
                                format!("Missing file '{}': {}", res.path.display(), err);
                        }
                        PlaybackErrorKind::MissingDecoder => {
                            let msg = format!("Missing decoder: {}", err);
                            self.queue[idx].status = StreamItemStatus::Failed(msg.clone());
                            self.status_message = msg;
                        }
                        PlaybackErrorKind::CorruptCache | PlaybackErrorKind::DecoderFailed => {
                            let matches_active_path =
                                expected_path.as_deref() == Some(res.path.as_path());
                            if matches_active_path && self.is_removable_cache_file(&res.path) {
                                let _ = std::fs::remove_file(&res.path);
                                self.queue[idx].audio_file_path = None;
                                self.queue[idx].media_info = None;
                                self.queue[idx].quality_tier = AudioQualityTier::Unknown;
                                let msg = format!("Corrupt cache removed: {}", err);
                                self.queue[idx].status = StreamItemStatus::Failed(msg.clone());
                                self.status_message = msg;
                            } else {
                                let msg = format!("Decoder error: {}", err);
                                self.queue[idx].status = StreamItemStatus::Failed(msg.clone());
                                self.status_message = msg;
                            }
                        }
                    }
                }
            }
        }
    }

    pub(super) fn poll_completion(&mut self) {
        // Autoplay & Loop handling: consume completion only when StreamingHub owns the session.
        let completion = self
            .player
            .as_ref()
            .and_then(|p| p.consume_completion_if_owner(PlaybackOwner::StreamingHub));
        if let Some(completion) = completion {
            self.handle_track_completion(completion);
        }
    }
}
