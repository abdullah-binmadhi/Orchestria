use super::{
    PlaybackOwner, TrackInfo, TrackPlayer, MODE_IN_MEMORY, MODE_STREAMING_RING, NO_COMPLETION,
};
use std::sync::atomic::Ordering;

impl TrackPlayer {
    /// Number of streaming starvation (underrun) recovery events recorded.
    pub fn starvation_events(&self) -> u64 {
        self.stream_ring.starvation_events()
    }

    /// Current frames buffered inside the bounded streaming PCM ring.
    pub fn streaming_buffered_frames(&self) -> usize {
        self.stream_ring.available()
    }

    pub fn sample_rate(&self) -> f32 {
        self.target_sample_rate.load(Ordering::Relaxed).max(1) as f32
    }

    fn total_frames_current(&self) -> usize {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            self.stream_ring.total_frames_hint()
        } else {
            self.pcm_bank.len()
        }
    }

    /// Returns `(current_frame, total_frames)` for exact frame-locked timeline tracking.
    pub fn position_frame(&self) -> (usize, usize) {
        let cur = self.position.load(Ordering::SeqCst);
        let total = self.total_frames_current();
        if total > 0 {
            if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING && cur > total {
                (cur, cur)
            } else {
                (cur.min(total), total)
            }
        } else {
            (cur, 0)
        }
    }

    /// Configures real-time A-B loop playback. When enabled with `end_frame > start_frame`,
    /// playback seamlessly wraps back to `start_frame` at `end_frame`.
    pub fn set_loop_region(&self, enabled: bool, start_frame: usize, end_frame: usize) {
        let (s, e) = if start_frame <= end_frame {
            (start_frame, end_frame)
        } else {
            (end_frame, start_frame)
        };
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(s, Ordering::SeqCst);
        self.loop_end_frame.store(e, Ordering::SeqCst);
        self.loop_enabled.store(enabled && e > s, Ordering::SeqCst);
    }

    pub fn is_loop_enabled(&self) -> bool {
        self.loop_enabled.load(Ordering::Relaxed)
    }

    /// Returns true if decoded audio samples or an active streaming source are loaded.
    pub fn has_loaded_audio(&self) -> bool {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            self.stream_ring.available() > 0
                || self.is_loading.load(Ordering::Acquire)
                || self
                    .streaming_path
                    .lock()
                    .map(|p| p.is_some())
                    .unwrap_or(false)
        } else {
            !self.pcm_bank.is_empty()
        }
    }

    pub fn play(&self) {
        let reopen_target = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            if !self.has_loaded_audio() {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                return;
            }
            let is_streaming = self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING;
            let ring_exhausted = !self.is_loading.load(Ordering::Acquire)
                && self.stream_ring.is_eof()
                && self.stream_ring.available() == 0;
            if is_streaming && (state.streaming_needs_reopen || ring_exhausted) {
                self.streaming_path
                    .lock()
                    .ok()
                    .and_then(|g| g.clone())
                    .map(|path| {
                        (
                            path,
                            state.owner,
                            state.owner_entry_id,
                            state.owner_context_id,
                        )
                    })
            } else {
                state.desired_playing = true;
                state.last_completed_gen = None;
                self.pending_completion_gen
                    .store(NO_COMPLETION, Ordering::SeqCst);
                self.has_finished.store(false, Ordering::SeqCst);
                if !self.is_loading.load(Ordering::Acquire) {
                    Self::set_playing_for_gen(&self.session_play_state, state.generation, true);
                }
                None
            }
        };
        if let Some((path, owner, entry_id, ctx_id)) = reopen_target {
            let hint = self.streaming_duration_hint.lock().ok().and_then(|g| *g);
            self.start_streaming_session_with_duration_hint(
                path, 0.0, true, owner, entry_id, ctx_id, hint,
            );
        }
    }

    pub fn pause(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        state.desired_playing = false;
        Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
    }

    /// Stops playback, rewinds to 0, and invalidates pending async loads and completions
    /// from the stopped session without altering ownership metadata.
    pub fn stop(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let _ = self.advance_session_locked(&mut state, None, Some(false));
        self.position.store(0, Ordering::SeqCst);
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            state.streaming_needs_reopen = true;
        }
    }

    /// Completely purges loaded audio samples, cancels streaming decode, clears owner,
    /// and clears metadata.
    pub fn clear(&self) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let _ =
            self.advance_session_locked(&mut state, Some((PlaybackOwner::None, 0, 0)), Some(false));
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        self.stream_ring.set_total_frames_hint(0);
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        if let Ok(mut dh) = self.streaming_duration_hint.lock() {
            *dh = None;
        }
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(0, Ordering::SeqCst);
        self.loop_end_frame.store(0, Ordering::SeqCst);
        if let Ok(mut la) = self.loop_anchor.lock() {
            *la = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = None;
        }
        self.pcm_bank.clear();
        if let Ok(mut t) = self.track_info.lock() {
            *t = None;
        }
    }

    pub fn toggle(&self) -> bool {
        let (next, reopen_target) = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            if !self.has_loaded_audio() {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                return false;
            }
            let currently_playing = if self.is_loading.load(Ordering::Acquire) {
                state.desired_playing
            } else {
                self.is_playing()
            };
            let next = !currently_playing;
            if next {
                let is_streaming =
                    self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING;
                let ring_exhausted = !self.is_loading.load(Ordering::Acquire)
                    && self.stream_ring.is_eof()
                    && self.stream_ring.available() == 0;
                if is_streaming && (state.streaming_needs_reopen || ring_exhausted) {
                    let target =
                        self.streaming_path
                            .lock()
                            .ok()
                            .and_then(|g| g.clone())
                            .map(|path| {
                                (
                                    path,
                                    state.owner,
                                    state.owner_entry_id,
                                    state.owner_context_id,
                                )
                            });
                    if target.is_some() {
                        (true, target)
                    } else {
                        state.desired_playing = false;
                        Self::set_playing_for_gen(
                            &self.session_play_state,
                            state.generation,
                            false,
                        );
                        (false, None)
                    }
                } else {
                    state.desired_playing = true;
                    state.last_completed_gen = None;
                    self.pending_completion_gen
                        .store(NO_COMPLETION, Ordering::SeqCst);
                    self.has_finished.store(false, Ordering::SeqCst);
                    if !self.is_loading.load(Ordering::Acquire) {
                        Self::set_playing_for_gen(&self.session_play_state, state.generation, true);
                    }
                    (true, None)
                }
            } else {
                state.desired_playing = false;
                Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
                (false, None)
            }
        };
        if let Some((path, owner, entry_id, ctx_id)) = reopen_target {
            let hint = self.streaming_duration_hint.lock().ok().and_then(|g| *g);
            self.start_streaming_session_with_duration_hint(
                path, 0.0, true, owner, entry_id, ctx_id, hint,
            );
        }
        next
    }

    pub fn restart(&self) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (owner, entry_id, ctx_id) = {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                (state.owner, state.owner_entry_id, state.owner_context_id)
            };
            if let Some(path) = self.streaming_path.lock().ok().and_then(|g| g.clone()) {
                let hint = self.streaming_duration_hint.lock().ok().and_then(|g| *g);
                self.start_streaming_session_with_duration_hint(
                    path, 0.0, true, owner, entry_id, ctx_id, hint,
                );
                return;
            }
        }
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let session = self.advance_session_locked(&mut state, None, Some(true));
        self.position.store(0, Ordering::SeqCst);
        Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
    }

    pub fn seek_by(&self, delta_secs: f32) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let sr = self.sample_rate().max(1.0);
            let cur_secs = self.position.load(Ordering::SeqCst) as f32 / sr;
            let total_secs = self.total_frames_current() as f32 / sr;
            let target = if total_secs > 0.0 {
                (cur_secs + delta_secs).clamp(0.0, total_secs.max(cur_secs))
            } else {
                (cur_secs + delta_secs).max(0.0)
            };
            self.seek_to_secs(target);
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        let delta_frames = (delta_secs * self.sample_rate()) as isize;
        let cur = self.position.load(Ordering::SeqCst) as isize;
        let max_pos = total.saturating_sub(1) as isize;
        let new_pos = (cur + delta_frames).clamp(0, max_pos) as usize;
        self.position.store(new_pos, Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn seek_to_secs(&self, target_secs: f32) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (was_playing, owner, entry_id, ctx_id) = {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                let active = if self.is_loading.load(Ordering::Acquire) {
                    state.desired_playing
                } else {
                    self.is_playing()
                };
                (
                    active,
                    state.owner,
                    state.owner_entry_id,
                    state.owner_context_id,
                )
            };
            if let Some(path) = self.streaming_path.lock().ok().and_then(|g| g.clone()) {
                let hint = self.streaming_duration_hint.lock().ok().and_then(|g| *g);
                self.start_streaming_session_with_duration_hint(
                    path,
                    target_secs.max(0.0),
                    was_playing,
                    owner,
                    entry_id,
                    ctx_id,
                    hint,
                );
            }
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        let target_frame = (target_secs.max(0.0) * self.sample_rate()).round() as usize;
        self.position
            .store(target_frame.min(total.saturating_sub(1)), Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn seek_to_frame(&self, frame: usize) {
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let target_secs = frame as f32 / self.sample_rate().max(1.0);
            self.seek_to_secs(target_secs);
            return;
        }
        let total = self.pcm_bank.len();
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let was_playing = self.is_playing();
        let session = self.advance_session_locked(&mut state, None, Some(was_playing));
        if total == 0 {
            self.position.store(0, Ordering::SeqCst);
            return;
        }
        self.position
            .store(frame.min(total.saturating_sub(1)), Ordering::SeqCst);
        if was_playing {
            Self::set_playing_for_gen(&self.session_play_state, session.generation, true);
        }
    }

    pub fn is_playing(&self) -> bool {
        (self.session_play_state.load(Ordering::SeqCst) & 1) != 0
    }

    pub fn has_track(&self) -> bool {
        self.track_info.lock().map(|t| t.is_some()).unwrap_or(false)
    }

    pub fn track_info(&self) -> Option<TrackInfo> {
        self.track_info.lock().ok().and_then(|t| t.clone())
    }

    pub fn progress(&self) -> (f32, f32) {
        let cur = self.position.load(Ordering::SeqCst);
        let total = self.total_frames_current();
        let sr = self.sample_rate();
        let cur_secs = cur as f32 / sr;
        let total_secs = if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING
            && total > 0
            && cur > total
        {
            cur_secs
        } else {
            total as f32 / sr
        };
        (cur_secs, total_secs)
    }

    pub fn position(&self) -> (f32, f32) {
        self.progress()
    }

    #[cfg(all(target_os = "macos", not(test)))]
    fn sync_macos_system_volume(pct: usize) {
        let script = format!("set volume output volume {}", pct);
        let _ = std::process::Command::new("osascript")
            .args(["-e", &script])
            .output();
    }

    #[cfg(all(target_os = "macos", not(test)))]
    pub fn get_macos_system_volume() -> Option<usize> {
        let output = std::process::Command::new("osascript")
            .args(["-e", "output volume of (get volume settings)"])
            .output()
            .ok()?;
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout);
            s.trim().parse::<usize>().ok()
        } else {
            None
        }
    }

    pub fn volume(&self) -> f32 {
        self.volume_pct() as f32 / 100.0
    }

    pub fn volume_pct(&self) -> usize {
        #[cfg(all(target_os = "macos", not(test)))]
        {
            static LAST_CHECK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            let last = LAST_CHECK.load(Ordering::Relaxed);
            if now.saturating_sub(last) > 800 {
                LAST_CHECK.store(now, Ordering::Relaxed);
                if let Some(sys) = Self::get_macos_system_volume() {
                    self.volume.store(sys, Ordering::Relaxed);
                    return sys;
                }
            }
        }
        self.volume.load(Ordering::Relaxed)
    }

    pub fn set_volume(&self, vol: f32) {
        let pct = (vol * 100.0).clamp(0.0, 100.0).round() as usize;
        self.set_volume_pct(pct);
    }

    pub fn set_volume_pct(&self, pct: usize) {
        let safe = pct.min(100);
        self.volume.store(safe, Ordering::Relaxed);
        #[cfg(all(target_os = "macos", not(test)))]
        {
            Self::sync_macos_system_volume(safe);
        }
        let (_, sys) = crate::dsp::volume_storage::load_volume_settings();
        crate::dsp::volume_storage::save_volume_settings(safe, sys);
    }

    pub fn adjust_volume(&self, delta: f32) -> f32 {
        let step = (delta * 100.0).round() as isize;
        let new_pct = self.adjust_volume_pct(step);
        new_pct as f32 / 100.0
    }

    pub fn adjust_volume_pct(&self, delta: isize) -> usize {
        let cur = self.volume_pct();
        let new_pct = (cur as isize + delta).clamp(0, 100) as usize;
        self.set_volume_pct(new_pct);
        new_pct
    }
}
