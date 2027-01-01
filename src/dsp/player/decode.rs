mod ffmpeg;
mod native;

use super::{
    AsyncLoadResult, DecodePoolState, DecodeRequest, DecodeWorkerShared, PlaybackErrorKind,
    PlaybackOwner, TrackInfo, TrackPlayer, MAX_ASYNC_LOAD_RESULTS, MAX_DECODE_WORKERS,
    MODE_IN_MEMORY, MODE_STREAMING_RING,
};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Decodes a complete audio file into a whole in-memory stereo PCM buffer for offline editing,
/// merging, or export — explicitly separated from bounded-ring streaming playback.
pub fn decode_whole_file(
    path: &Path,
    target_sr: u32,
) -> Result<(Vec<[f32; 2]>, TrackInfo), String> {
    let decoder = TrackPlayer::new(target_sr.max(8_000) as f32);
    let info = decoder.load_file(path)?;
    let (pcm, _) = decoder
        .clone_samples()
        .ok_or_else(|| "Decoded zero audio samples".to_string())?;
    Ok((pcm, info))
}

impl TrackPlayer {
    pub(super) fn reap_stale_children(
        active_children: &Mutex<Vec<(u64, Child)>>,
        reaper_tx: &Mutex<Option<std::sync::mpsc::Sender<Child>>>,
        keep_gen: Option<u64>,
    ) {
        let to_reap: Vec<Child> = {
            let Ok(mut children) = active_children.lock() else {
                return;
            };
            let mut extracted = Vec::new();
            let mut i = 0;
            while i < children.len() {
                let stale = match keep_gen {
                    Some(g) => children[i].0 != g,
                    None => true,
                };
                if stale {
                    extracted.push(children.swap_remove(i).1);
                } else {
                    i += 1;
                }
            }
            extracted
        };
        if to_reap.is_empty() {
            return;
        }
        let tx = {
            let Ok(mut slot) = reaper_tx.lock() else {
                for mut child in to_reap {
                    let _ = child.kill();
                    let _ = child.wait();
                }
                return;
            };
            if slot.is_none() {
                let (new_tx, rx) = std::sync::mpsc::channel::<Child>();
                let spawned = std::thread::Builder::new()
                    .name("orchestria-proc-reaper".to_string())
                    .spawn(move || {
                        while let Ok(mut child) = rx.recv() {
                            let _ = child.kill();
                            let _ = child.wait();
                        }
                    });
                if spawned.is_ok() {
                    *slot = Some(new_tx);
                }
            }
            slot.clone()
        };
        if let Some(sender) = tx {
            for child in to_reap {
                if let Err(err) = sender.send(child) {
                    let mut unsent = err.0;
                    let _ = unsent.kill();
                    let _ = unsent.wait();
                }
            }
        } else {
            for mut child in to_reap {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    fn push_async_result_locked(
        results_arc: &Mutex<VecDeque<AsyncLoadResult>>,
        current_gen: u64,
        result: AsyncLoadResult,
    ) {
        if let Ok(mut q) = results_arc.lock() {
            q.retain(|r| r.generation == current_gen);
            while q.len() >= MAX_ASYNC_LOAD_RESULTS {
                q.pop_front();
            }
            q.push_back(result);
        }
    }

    /// Number of active background streaming decode worker threads (`<= MAX_DECODE_WORKERS`).
    pub fn active_decode_workers(&self) -> usize {
        self.decode_pool
            .lock()
            .map(|p| p.active_workers)
            .unwrap_or(0)
    }

    /// Number of live `ffmpeg` child decoder processes registered for cancellation/reaping.
    pub fn active_ffmpeg_children(&self) -> usize {
        self.active_children.lock().map(|c| c.len()).unwrap_or(0)
    }

    pub fn is_loading(&self) -> bool {
        self.is_loading.load(Ordering::Acquire)
    }

    pub fn is_streaming_mode(&self) -> bool {
        self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING
    }

    /// Starts decoding `path` on a cancellable background worker directly into the bounded PCM ring,
    /// returning immediately without blocking UI event polling.
    pub fn start_streaming_file(&self, path: PathBuf, autoplay: bool) -> u64 {
        self.start_streaming_session(path, 0.0, autoplay, PlaybackOwner::None, 0, 0)
    }

    /// Starts (or seeks) streaming playback of `path` from `start_secs` on a cancellable worker.
    pub fn start_streaming_file_from_secs(
        &self,
        path: PathBuf,
        start_secs: f32,
        autoplay: bool,
    ) -> u64 {
        self.start_streaming_session(path, start_secs, autoplay, PlaybackOwner::None, 0, 0)
    }

    /// Starts a streaming session bound to an explicit playback owner and correlation ids.
    /// The replacement becomes authoritative at the moment `session_state` is updated below.
    pub fn start_streaming_session(
        &self,
        path: PathBuf,
        start_secs: f32,
        autoplay: bool,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) -> u64 {
        self.start_streaming_session_with_duration_hint(
            path,
            start_secs,
            autoplay,
            owner,
            owner_entry_id,
            owner_context_id,
            None,
        )
    }

    /// Starts a streaming session with an optional known duration hint (e.g. from playlist/search
    /// metadata or prior media probe) so the seek bar and total time are accurate immediately even
    /// for fragmented or header-poor containers.
    #[allow(clippy::too_many_arguments)]
    pub fn start_streaming_session_with_duration_hint(
        &self,
        path: PathBuf,
        start_secs: f32,
        autoplay: bool,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
        duration_hint_secs: Option<f32>,
    ) -> u64 {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(8_000);
        let start_frame = (start_secs.max(0.0) * target_sr as f32).round() as usize;
        let clean_hint = duration_hint_secs.filter(|d| d.is_finite() && *d > 0.0);

        let (session, effective_hint) = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            let session = self.advance_session_locked(
                &mut state,
                Some((owner, owner_entry_id, owner_context_id)),
                Some(autoplay),
            );
            Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
            self.loop_enabled.store(false, Ordering::SeqCst);
            self.is_loading.store(true, Ordering::Release);
            self.playback_mode
                .store(MODE_STREAMING_RING, Ordering::Release);
            self.stream_ring.clear();
            self.position.store(start_frame, Ordering::SeqCst);
            let same_path = if let Ok(mut sp) = self.streaming_path.lock() {
                let same = sp.as_deref() == Some(path.as_path());
                if !same {
                    self.stream_ring.set_total_frames_hint(0);
                }
                *sp = Some(path.clone());
                same
            } else {
                false
            };
            let resolved_hint = if let Ok(mut dh) = self.streaming_duration_hint.lock() {
                if !same_path || clean_hint.is_some() {
                    *dh = clean_hint;
                }
                *dh
            } else {
                clean_hint
            };
            if let Some(hint_secs) = resolved_hint {
                if !same_path || self.stream_ring.total_frames_hint() == 0 {
                    let hint_frames = (hint_secs * target_sr as f32).round() as usize;
                    if hint_frames > 0 {
                        self.stream_ring.set_total_frames_hint(hint_frames);
                    }
                }
            }
            // Clear whole-buffer slot and metadata so stale audio/tags cannot remain visible.
            self.pcm_bank.clear();
            if let Ok(mut src_guard) = self.source_samples.lock() {
                *src_guard = None;
            }
            if let Ok(mut ti) = self.track_info.lock() {
                *ti = None;
            }
            (session, resolved_hint)
        };
        let gen = session.generation;

        let req = DecodeRequest {
            gen,
            path: path.clone(),
            start_secs,
            target_sr,
            duration_hint_secs: effective_hint,
        };
        let spawn_shared = {
            let mut pool = self.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
            if pool.active_workers < MAX_DECODE_WORKERS {
                pool.active_workers += 1;
                Some(DecodeWorkerShared {
                    stream_ring: Arc::clone(&self.stream_ring),
                    decode_generation: Arc::clone(&self.decode_generation),
                    session_state: Arc::clone(&self.session_state),
                    session_play_state: Arc::clone(&self.session_play_state),
                    is_loading: Arc::clone(&self.is_loading),
                    track_info: Arc::clone(&self.track_info),
                    async_load_results: Arc::clone(&self.async_load_results),
                    playback_mode: Arc::clone(&self.playback_mode),
                    active_children: Arc::clone(&self.active_children),
                    decode_pool: Arc::clone(&self.decode_pool),
                    #[cfg(test)]
                    async_gate: Arc::clone(&self.async_gate),
                    #[cfg(test)]
                    ffmpeg_bin_override: Arc::clone(&self.ffmpeg_bin_override),
                })
            } else {
                // Bounded worker ceiling reached: coalesce superseded pending request.
                pool.pending = Some(req);
                return gen;
            }
        };

        if let Some(shared) = spawn_shared {
            struct DecodePoolGuard {
                pool: Arc<Mutex<DecodePoolState>>,
                completed: bool,
            }
            impl Drop for DecodePoolGuard {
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

            let spawn_res = std::thread::Builder::new()
                .name(format!("orchestria-decode-{}", gen))
                .spawn(move || {
                    let mut guard = DecodePoolGuard {
                        pool: Arc::clone(&shared.decode_pool),
                        completed: false,
                    };
                    let mut next_req = Some(req);
                    while let Some(cur) = next_req {
                        Self::execute_decode_request(&shared, cur);
                        let mut pool = shared.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
                        next_req = pool.pending.take();
                        if next_req.is_none() {
                            pool.active_workers = pool.active_workers.saturating_sub(1);
                            guard.completed = true;
                        }
                    }
                });
            if let Err(err) = spawn_res {
                {
                    let mut pool = self.decode_pool.lock().unwrap_or_else(|e| e.into_inner());
                    pool.active_workers = pool.active_workers.saturating_sub(1);
                    if pool.active_workers == 0 {
                        pool.pending = None;
                    }
                }
                if let Ok(state) = self.session_state.lock() {
                    if state.generation == gen {
                        self.is_loading.store(false, Ordering::Release);
                        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
                        Self::push_async_result_locked(
                            &self.async_load_results,
                            gen,
                            AsyncLoadResult {
                                generation: gen,
                                owner: state.owner,
                                owner_entry_id: state.owner_entry_id,
                                owner_context_id: state.owner_context_id,
                                path,
                                autoplay: state.desired_playing,
                                error_kind: Some(PlaybackErrorKind::DecoderFailed),
                                result: Err(format!("Failed to spawn decode worker: {}", err)),
                            },
                        );
                    }
                }
            }
        }

        gen
    }

    fn execute_decode_request(shared: &DecodeWorkerShared, req: DecodeRequest) {
        let DecodeRequest {
            gen,
            path,
            start_secs,
            target_sr,
            duration_hint_secs,
        } = req;
        let ring = &shared.stream_ring;
        let gen_arc = &shared.decode_generation;
        let session_state = &shared.session_state;
        let play_state = &shared.session_play_state;
        let is_loading = &shared.is_loading;
        let track_info_arc = &shared.track_info;
        let results_arc = &shared.async_load_results;
        let playback_mode = &shared.playback_mode;

        #[cfg(test)]
        let gate_opt = shared.async_gate.lock().unwrap().take();
        #[cfg(test)]
        if let Some(gate) = gate_opt {
            gate.wait();
        }

        let is_cancelled = || gen_arc.load(Ordering::Acquire) != gen;
        if is_cancelled() {
            return;
        }
        let push_chunk = |slice: &[[f32; 2]]| -> Option<usize> {
            let state = session_state.lock().ok()?;
            if state.generation != gen {
                return None;
            }
            Some(ring.push_chunk(slice))
        };

        if !path.exists() {
            if let Ok(state) = session_state.lock() {
                if state.generation == gen {
                    is_loading.store(false, Ordering::Release);
                    Self::push_async_result_locked(
                        results_arc,
                        gen,
                        AsyncLoadResult {
                            generation: gen,
                            owner: state.owner,
                            owner_entry_id: state.owner_entry_id,
                            owner_context_id: state.owner_context_id,
                            path,
                            autoplay: state.desired_playing,
                            error_kind: Some(PlaybackErrorKind::MissingFile),
                            result: Err("File does not exist".to_string()),
                        },
                    );
                }
            }
            return;
        }

        let notified_ready = AtomicBool::new(false);
        let mut publish_ready = |info: &TrackInfo| {
            if notified_ready.load(Ordering::Relaxed) {
                return;
            }
            if let Ok(state) = session_state.lock() {
                if state.generation != gen {
                    return;
                }
                notified_ready.store(true, Ordering::Relaxed);
                let total_f = (info.duration_secs.max(0.0) * target_sr as f32).round() as usize;
                if total_f > 0 {
                    ring.set_total_frames_hint(total_f);
                }
                if let Ok(mut ti) = track_info_arc.lock() {
                    *ti = Some(info.clone());
                }
                let effective_autoplay = state.desired_playing;
                is_loading.store(false, Ordering::Release);
                Self::set_playing_for_gen(play_state, gen, effective_autoplay);
                Self::push_async_result_locked(
                    results_arc,
                    gen,
                    AsyncLoadResult {
                        generation: gen,
                        owner: state.owner,
                        owner_entry_id: state.owner_entry_id,
                        owner_context_id: state.owner_context_id,
                        path: path.clone(),
                        autoplay: effective_autoplay,
                        error_kind: None,
                        result: Ok(info.clone()),
                    },
                );
            }
        };

        let mark_eof_if_current = || {
            if let Ok(state) = session_state.lock() {
                if state.generation == gen {
                    ring.mark_eof();
                }
            }
        };

        // Try streaming native Symphonia decode first; fall back to streaming ffmpeg pipe.
        let sym_res = Self::stream_with_symphonia(
            &path,
            target_sr,
            start_secs,
            duration_hint_secs,
            &push_chunk,
            &is_cancelled,
            &mark_eof_if_current,
            &mut publish_ready,
        );

        #[cfg(test)]
        let ffmpeg_bin: std::ffi::OsString = shared
            .ffmpeg_bin_override
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .unwrap_or_else(|| std::ffi::OsString::from("ffmpeg"));
        #[cfg(not(test))]
        let ffmpeg_bin: std::ffi::OsString = std::ffi::OsString::from("ffmpeg");

        let final_res: Result<TrackInfo, (PlaybackErrorKind, String)> = match sym_res {
            Ok(info) => Ok(info),
            Err(sym_err) => {
                if is_cancelled() {
                    return;
                }
                if !notified_ready.load(Ordering::Relaxed) {
                    if let Ok(state) = session_state.lock() {
                        if state.generation != gen {
                            return;
                        }
                        ring.clear();
                    }
                    Self::stream_with_ffmpeg(
                        gen,
                        &ffmpeg_bin,
                        &path,
                        target_sr,
                        start_secs,
                        duration_hint_secs,
                        &push_chunk,
                        &is_cancelled,
                        &mark_eof_if_current,
                        &mut publish_ready,
                        &shared.active_children,
                    )
                    .map_err(|(kind, ff_err)| {
                        let effective_kind = if kind == PlaybackErrorKind::MissingDecoder
                            && Self::is_symphonia_native_extension(&path)
                        {
                            PlaybackErrorKind::DecoderFailed
                        } else {
                            kind
                        };
                        let msg = if effective_kind == PlaybackErrorKind::MissingDecoder {
                            format!("Missing decoder ({}) | Symphonia: {}", ff_err, sym_err)
                        } else {
                            format!("Decoder error: Symphonia: {} | ffmpeg: {}", sym_err, ff_err)
                        };
                        (effective_kind, msg)
                    })
                } else {
                    Err((PlaybackErrorKind::DecoderFailed, sym_err))
                }
            }
        };

        match final_res {
            Ok(info) => {
                if let Ok(state) = session_state.lock() {
                    if state.generation != gen {
                        return;
                    }
                    if start_secs <= 0.05 && info.duration_secs > 0.0 {
                        let total_f =
                            (info.duration_secs.max(0.0) * target_sr as f32).round() as usize;
                        ring.set_total_frames_hint(total_f);
                        if let Ok(mut ti) = track_info_arc.lock() {
                            if let Some(ref mut cur) = *ti {
                                cur.duration_secs = info.duration_secs;
                            } else {
                                *ti = Some(info.clone());
                            }
                        }
                    }
                    ring.mark_eof();
                }
                publish_ready(&info);
            }
            Err((err_kind, err)) => {
                if is_cancelled() {
                    return;
                }
                if let Ok(state) = session_state.lock() {
                    if state.generation != gen {
                        return;
                    }
                    ring.mark_eof();
                    is_loading.store(false, Ordering::Release);
                    if !notified_ready.load(Ordering::Relaxed) {
                        playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
                        Self::push_async_result_locked(
                            results_arc,
                            gen,
                            AsyncLoadResult {
                                generation: gen,
                                owner: state.owner,
                                owner_entry_id: state.owner_entry_id,
                                owner_context_id: state.owner_context_id,
                                path,
                                autoplay: state.desired_playing,
                                error_kind: Some(err_kind),
                                result: Err(err),
                            },
                        );
                    }
                }
            }
        }
    }

    fn push_blocking_cancellable(
        push_chunk: &impl Fn(&[[f32; 2]]) -> Option<usize>,
        mut slice: &[[f32; 2]],
        is_cancelled: &impl Fn() -> bool,
    ) -> bool {
        while !slice.is_empty() {
            if is_cancelled() {
                return false;
            }
            match push_chunk(slice) {
                Some(written) if written > 0 => {
                    slice = &slice[written..];
                }
                Some(_) => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                None => return false,
            }
        }
        true
    }

    /// Formats whose standard codecs are natively decoded by Symphonia (`features = ["all"]`).
    /// When Symphonia fails on one of these and `ffmpeg` is absent, the file itself is corrupt or
    /// truncated (`DecoderFailed`) rather than waiting on an external decoder (`MissingDecoder`).
    fn is_symphonia_native_extension(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "wav" | "flac" | "mp3" | "aiff" | "aif" | "caf"
                )
            })
            .unwrap_or(false)
    }

    pub(super) fn decode_file(&self, path: &Path) -> Result<(Vec<[f32; 2]>, u32), String> {
        match self.decode_with_symphonia(path) {
            Ok(res) => Ok(res),
            Err(sym_err) => self.decode_with_ffmpeg(path).map_err(|ff_err| {
                format!("Decoder error: Symphonia: {} | ffmpeg: {}", sym_err, ff_err)
            }),
        }
    }
}
