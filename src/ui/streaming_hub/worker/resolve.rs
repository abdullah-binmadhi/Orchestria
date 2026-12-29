use super::super::{
    PendingResolveRequest, StreamItemStatus, StreamOperationKind, StreamWorkerEvent,
    StreamingHubState, MAX_PREFETCH_WORKERS, MAX_RESOLVE_WORKERS,
};
use crate::harvest::stream_resolver::StreamResolver;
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

impl StreamingHubState {
    pub(in crate::ui::streaming_hub) fn clear_pending_play_resolve(&self) {
        if let Ok(mut pool) = self.resolve_pool.lock() {
            pool.pending = None;
        }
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

    pub(super) fn spawn_play_resolve(&mut self, req: PendingResolveRequest) {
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
            pool: Arc<Mutex<super::super::ResolvePoolState>>,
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
}
