use super::{
    AsyncLoadResult, PlaybackOwner, PlaybackSession, SessionState, TrackCompletion, TrackPlayer,
    MODE_STREAMING_RING, NO_COMPLETION,
};
use std::sync::atomic::{AtomicU64, Ordering};

impl TrackPlayer {
    #[inline]
    pub(super) fn encode_play_state(generation: u64, playing: bool) -> u64 {
        (generation << 1) | u64::from(playing)
    }

    #[inline]
    pub(super) fn set_playing_for_gen(play_state: &AtomicU64, generation: u64, playing: bool) {
        play_state.store(
            Self::encode_play_state(generation, playing),
            Ordering::SeqCst,
        );
    }

    pub(super) fn advance_session_locked(
        &self,
        state: &mut SessionState,
        new_owner: Option<(PlaybackOwner, u64, u64)>,
        desired_playing: Option<bool>,
    ) -> PlaybackSession {
        state.generation = state.generation.wrapping_add(1).max(1);
        if let Some((owner, entry_id, context_id)) = new_owner {
            state.owner = owner;
            state.owner_entry_id = entry_id;
            state.owner_context_id = context_id;
        }
        if let Some(dp) = desired_playing {
            state.desired_playing = dp;
        }
        state.streaming_needs_reopen = false;
        state.last_completed_gen = None;
        let session = PlaybackSession {
            generation: state.generation,
            owner: state.owner,
            owner_entry_id: state.owner_entry_id,
            owner_context_id: state.owner_context_id,
        };
        self.decode_generation
            .store(session.generation, Ordering::SeqCst);
        Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
        let _ = state.session_writer.publish(session);
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.has_finished.store(false, Ordering::SeqCst);
        if let Ok(mut q) = self.async_load_results.lock() {
            q.clear();
        }
        Self::reap_stale_children(
            &self.active_children,
            &self.reaper_tx,
            Some(session.generation),
        );
        session
    }

    pub fn current_session(&self) -> PlaybackSession {
        if let Ok(state) = self.session_state.lock() {
            PlaybackSession {
                generation: state.generation,
                owner: state.owner,
                owner_entry_id: state.owner_entry_id,
                owner_context_id: state.owner_context_id,
            }
        } else {
            self.active_session_rx.load()
        }
    }

    pub fn current_generation(&self) -> u64 {
        self.decode_generation.load(Ordering::Acquire)
    }

    /// Cancels any active background streaming decode worker immediately.
    pub fn cancel_decode(&self) -> u64 {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        self.is_loading.store(false, Ordering::Release);
        let gen = self
            .advance_session_locked(&mut state, None, Some(false))
            .generation;
        if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            state.streaming_needs_reopen = true;
        }
        gen
    }

    fn poll_async_load_internal(
        &self,
        expected_owner: Option<PlaybackOwner>,
    ) -> Option<AsyncLoadResult> {
        let state = self.session_state.lock().ok()?;
        let cur_gen = state.generation;
        let mut q = self.async_load_results.lock().ok()?;
        while let Some(front) = q.front() {
            if front.generation != cur_gen {
                q.pop_front();
            } else {
                break;
            }
        }
        if let Some(expected) = expected_owner {
            if q.front().map(|r| r.owner) != Some(expected) {
                return None;
            }
        }
        q.pop_front()
    }

    /// Non-blocking poll for completed background file loads (safe to call from UI event loops).
    /// Discards stale results without starving the active session's result.
    pub fn poll_async_load(&self) -> Option<AsyncLoadResult> {
        self.poll_async_load_internal(None)
    }

    /// Non-blocking poll restricted to a specific playback owner. Stale results are discarded;
    /// a valid result belonging to a different owner is left intact.
    pub fn poll_async_load_for_owner(&self, owner: PlaybackOwner) -> Option<AsyncLoadResult> {
        self.poll_async_load_internal(Some(owner))
    }

    pub fn is_finished(&self) -> bool {
        let enc = self.pending_completion_gen.load(Ordering::SeqCst);
        enc != NO_COMPLETION && (enc - 1) == self.decode_generation.load(Ordering::Acquire)
    }

    pub fn set_finished(&self, finished: bool) {
        if let Ok(mut state) = self.session_state.lock() {
            if finished {
                state.last_completed_gen = None;
                self.has_finished.store(true, Ordering::SeqCst);
                self.pending_completion_gen
                    .store(state.generation.saturating_add(1), Ordering::SeqCst);
            } else {
                self.has_finished.store(false, Ordering::SeqCst);
                self.pending_completion_gen
                    .store(NO_COMPLETION, Ordering::SeqCst);
            }
        }
    }

    fn consume_completion_internal(
        &self,
        expected_owner: Option<PlaybackOwner>,
    ) -> Option<TrackCompletion> {
        let mut state = self.session_state.lock().ok()?;
        let enc = self.pending_completion_gen.load(Ordering::SeqCst);
        if enc == NO_COMPLETION {
            return None;
        }
        let completed_gen = enc - 1;
        if completed_gen != state.generation || state.last_completed_gen == Some(completed_gen) {
            let _ = self.pending_completion_gen.compare_exchange(
                enc,
                NO_COMPLETION,
                Ordering::SeqCst,
                Ordering::Relaxed,
            );
            if completed_gen != state.generation {
                self.has_finished.store(false, Ordering::SeqCst);
            }
            return None;
        }
        if let Some(expected) = expected_owner {
            if state.owner != expected {
                // Leave the pending completion intact for its rightful owner.
                return None;
            }
        }
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.has_finished.store(false, Ordering::SeqCst);
        state.desired_playing = false;
        state.last_completed_gen = Some(completed_gen);
        Some(TrackCompletion {
            session: PlaybackSession {
                generation: state.generation,
                owner: state.owner,
                owner_entry_id: state.owner_entry_id,
                owner_context_id: state.owner_context_id,
            },
        })
    }

    /// Consumes the pending completion event once, returning the owning session identity.
    pub fn consume_completion(&self) -> Option<TrackCompletion> {
        self.consume_completion_internal(None)
    }

    /// Consumes the pending completion event only if it belongs to `expected_owner`.
    pub fn consume_completion_if_owner(
        &self,
        expected_owner: PlaybackOwner,
    ) -> Option<TrackCompletion> {
        self.consume_completion_internal(Some(expected_owner))
    }

    pub fn consume_finished(&self) -> bool {
        self.consume_completion().is_some()
    }
}
