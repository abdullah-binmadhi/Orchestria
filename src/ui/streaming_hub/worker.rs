use super::{
    next_queue_entry_id, LoopMode, PendingResolveRequest, StreamItemStatus, StreamOperationKind,
    StreamQueueItem, StreamWorkerEvent, StreamingHubState, MAX_PREFETCH_WORKERS,
    MAX_RESOLVE_WORKERS,
};
use crate::dsp::{PlaybackErrorKind, PlaybackOwner, TrackCompletion};
use crate::harvest::library_sync::{LibrarySyncEngine, TrackSortMode};
use crate::harvest::playlist_parser::{PlaylistParser, StreamingService};
use crate::harvest::stream_resolver::{
    is_app_owned_cache_file, is_app_owned_cache_path, AudioQualityTier, StreamResolver,
};
#[cfg(test)]
use crate::harvest::stream_resolver::{is_app_owned_cache_file_in, is_app_owned_cache_path_in};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

fn try_acquire_worker_slot(counter: &AtomicUsize, limit: usize) -> bool {
    let mut cur = counter.load(Ordering::Acquire);
    loop {
        if cur >= limit {
            return false;
        }
        match counter.compare_exchange_weak(cur, cur + 1, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => return true,
            Err(observed) => cur = observed,
        }
    }
}

struct WorkerSlotGuard(Arc<AtomicUsize>);

impl Drop for WorkerSlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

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
    pub(super) fn clear_active_playback_tracking(&mut self) {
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

    pub(super) fn clear_pending_play_resolve(&self) {
        if let Ok(mut pool) = self.resolve_pool.lock() {
            pool.pending = None;
        }
    }

    pub fn seek_active_track_by(&mut self, delta_secs: f32) {
        let Some(ref p) = self.player else {
            return;
        };
        p.seek_by(delta_secs);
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
        let (cur, total) = p.position();
        let sign = if delta_secs >= 0.0 { "+" } else { "" };
        self.status_message = format!(
            "Seek {sign}{:.0}s [{:.0}s / {:.0}s]",
            delta_secs, cur, total
        );
    }

    pub fn active_resolve_workers(&self) -> usize {
        self.resolve_pool
            .lock()
            .map(|p| p.active_workers)
            .unwrap_or(0)
    }

    pub fn active_prefetch_workers(&self) -> usize {
        self.active_prefetch_workers.load(Ordering::Acquire)
    }

    fn spawn_play_resolve(&mut self, req: PendingResolveRequest) {
        let req_op_id = req.op_id;
        let req_entry_id = req.entry_id;
        {
            let mut pool = self.resolve_pool.lock().unwrap_or_else(|e| e.into_inner());
            if pool.active_workers < MAX_RESOLVE_WORKERS {
                pool.active_workers += 1;
            } else {
                // Coalesce superseded play-resolve requests under the same lock as worker exit
                // so a pending request can never hit a lost-wakeup window.
                pool.pending = Some(req);
                return;
            }
        }
        struct ResolvePoolGuard {
            pool: Arc<Mutex<super::ResolvePoolState>>,
            completed: bool,
        }
        impl Drop for ResolvePoolGuard {
            fn drop(&mut self) {
                if !self.completed {
                    let mut pool = self.pool.lock().unwrap_or_else(|e| e.into_inner());
                    pool.active_workers = pool.active_workers.saturating_sub(1);
                    if pool.active_workers == 0 {
                        pool.pending = None;
                    }
                }
            }
        }

        let pool_arc = Arc::clone(&self.resolve_pool);
        let tx = self.stream_tx.clone();
        let spawn_res = thread::Builder::new()
            .name(format!("orchestria-resolve-{}", req_op_id))
            .spawn(move || {
                let mut guard = ResolvePoolGuard {
                    pool: Arc::clone(&pool_arc),
                    completed: false,
                };
                let mut next_req = Some(req);
                while let Some(cur) = next_req {
                    let outcome = if let Some(url) = cur.direct_url {
                        StreamResolver::resolve_and_fetch_direct_url(&url, &cur.artist, &cur.title)
                    } else if let Some(hit) =
                        StreamResolver::find_cached_audio_file(&cur.query, &cur.artist, &cur.title)
                    {
                        Ok(hit)
                    } else {
                        StreamResolver::resolve_and_fetch_audio(&cur.query, &cur.artist, &cur.title)
                    };
                    let _ = tx.send(StreamWorkerEvent {
                        operation_id: cur.op_id,
                        queue_generation: cur.queue_gen,
                        entry_id: cur.entry_id,
                        kind: StreamOperationKind::Play,
                        outcome,
                    });
                    let mut pool = pool_arc.lock().unwrap_or_else(|e| e.into_inner());
                    next_req = pool.pending.take();
                    if next_req.is_none() {
                        pool.active_workers = pool.active_workers.saturating_sub(1);
                        guard.completed = true;
                    }
                }
            });
        if let Err(err) = spawn_res {
            {
                let mut pool = self.resolve_pool.lock().unwrap_or_else(|e| e.into_inner());
                pool.active_workers = pool.active_workers.saturating_sub(1);
                if pool.active_workers == 0 {
                    pool.pending = None;
                }
            }
            if self.active_play_op_id == Some(req_op_id) {
                self.active_play_op_id = None;
            }
            let msg = format!("Resolve worker spawn failed: {}", err);
            if let Some(idx) = self.find_index_by_entry_id(req_entry_id) {
                if self.queue[idx].active_op_id == Some(req_op_id) {
                    self.queue[idx].active_op_id = None;
                    self.queue[idx].status = StreamItemStatus::Failed(msg.clone());
                }
            }
            self.status_message = msg;
        }
    }

    /// Unified asynchronous playback request path shared by cached and newly resolved tracks.
    /// Keeps the queue item in `Resolving` (loading) state until `TrackPlayer` publishes a
    /// matching `AsyncLoadResult` accepted in `poll_stream_worker()`.
    fn start_async_playback(&mut self, req: AsyncPlayRequest) {
        let AsyncPlayRequest {
            idx,
            entry_id,
            queue_gen,
            op_id,
            path,
            fmt_label,
            from_cache,
        } = req;
        let (query, artist, title) = match self.queue.get(idx) {
            Some(item) => (
                item.source_query.clone(),
                item.artist.clone(),
                item.title.clone(),
            ),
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
            .or_insert(super::StreamMatchMeta {
                playback_source,
                matched_recording,
                from_cache,
            });

        if let Some(ref p) = self.player {
            let gen = p.start_streaming_session(
                path.clone(),
                0.0,
                true,
                PlaybackOwner::StreamingHub,
                entry_id,
                queue_gen,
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

    pub(super) fn enqueue_plain_query(&mut self, query: &str, service: StreamingService) {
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

    pub fn prefetch_next_track(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        self.ensure_unique_entry_ids();
        if let Some(next_idx) = self.compute_next_index() {
            if next_idx < self.queue.len() {
                let (entry_id, artist, title, query, existing_path, has_pending_op, is_resolving) = {
                    let item = &self.queue[next_idx];
                    (
                        item.entry_id,
                        item.artist.clone(),
                        item.title.clone(),
                        item.source_query.clone(),
                        item.audio_file_path.clone(),
                        item.active_op_id.is_some(),
                        item.status == StreamItemStatus::Resolving,
                    )
                };

                // Skip if an operation is already in flight for this entry, audio path is already
                // known, or the single prefetch worker slot is already occupied.
                // Disk cache checks run strictly on the background prefetch worker, never on UI.
                if has_pending_op || is_resolving || existing_path.is_some() {
                    return;
                }
                if !try_acquire_worker_slot(&self.active_prefetch_workers, MAX_PREFETCH_WORKERS) {
                    return;
                }

                let op_id = self.allocate_operation_id();
                let queue_gen = self.queue_generation;
                self.queue[next_idx].active_op_id = Some(op_id);

                let workers = Arc::clone(&self.active_prefetch_workers);
                let tx = self.stream_tx.clone();
                let spawn_res = thread::Builder::new()
                    .name(format!("orchestria-prefetch-{}", op_id))
                    .spawn(move || {
                        let _guard = WorkerSlotGuard(workers);
                        let outcome = if let Some(hit) =
                            StreamResolver::find_cached_audio_file(&query, &artist, &title)
                        {
                            Ok(hit)
                        } else {
                            StreamResolver::resolve_and_fetch_audio(&query, &artist, &title)
                        };
                        let _ = tx.send(StreamWorkerEvent {
                            operation_id: op_id,
                            queue_generation: queue_gen,
                            entry_id,
                            kind: StreamOperationKind::Prefetch,
                            outcome,
                        });
                    });
                if spawn_res.is_err() {
                    self.active_prefetch_workers.fetch_sub(1, Ordering::Release);
                    if let Some(item) = self.queue.get_mut(next_idx) {
                        if item.active_op_id == Some(op_id) {
                            item.active_op_id = None;
                        }
                    }
                }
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

    pub fn poll_stream_worker(&mut self) {
        if let Some(action) = self.account_modal.poll_background_sync_action() {
            self.apply_account_modal_action(action);
        }
        if let Some(action) = self.saved_playlists_modal.poll_background_sync_action() {
            self.apply_saved_playlists_action(action);
        }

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
                Ok(_info) => {
                    let (artist, title) = {
                        let item = &mut self.queue[idx];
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

        // Autoplay & Loop handling: consume completion only when StreamingHub owns the session.
        let completion = self
            .player
            .as_ref()
            .and_then(|p| p.consume_completion_if_owner(PlaybackOwner::StreamingHub));
        if let Some(completion) = completion {
            self.handle_track_completion(completion);
        }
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
