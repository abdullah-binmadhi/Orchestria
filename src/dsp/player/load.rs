use super::{
    build_track_info, PlaybackOwner, RateAnchor, TrackInfo, TrackPlayer, MODE_IN_MEMORY,
    MODE_STREAMING_RING, NO_COMPLETION,
};
use std::path::Path;
use std::sync::atomic::Ordering;

impl TrackPlayer {
    /// Reclaims retired in-memory PCM slots on the control thread (never called from RT callback).
    pub fn reclaim_retired(&self) -> usize {
        self.pcm_bank.reclaim_retired()
    }

    /// Synchronously decodes an audio file into the lock-free in-memory PCM bank.
    /// Prefer `start_streaming_file()` for interactive UI playback so UI event polling never blocks.
    pub fn load_file(&self, path: &Path) -> Result<TrackInfo, String> {
        self.load_file_for_session(path, PlaybackOwner::None, 0, 0)
    }

    /// Synchronously decodes `path` for an explicit playback owner and correlation ids.
    /// If another operation supersedes this load while decoding, nothing is overwritten.
    pub fn load_file_for_session(
        &self,
        path: &Path,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) -> Result<TrackInfo, String> {
        if !path.exists() {
            return Err(format!("File does not exist: {:?}", path));
        }

        let gen = {
            let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
            let session = self.advance_session_locked(
                &mut state,
                Some((owner, owner_entry_id, owner_context_id)),
                Some(false),
            );
            Self::set_playing_for_gen(&self.session_play_state, session.generation, false);
            self.is_loading.store(true, Ordering::Release);
            session.generation
        };

        #[cfg(test)]
        let gate_opt = self.decode_gate.lock().unwrap().take();
        #[cfg(test)]
        if let Some(gate) = gate_opt {
            gate.wait();
        }

        // Try native Symphonia decoding first, seamlessly fall back to ffmpeg for Opus/WebM/AAC
        let decoded = self.decode_file(path);
        let (decoded_stereo, original_rate) = match decoded {
            Ok(res) => res,
            Err(err) => {
                let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
                if state.generation == gen {
                    self.is_loading.store(false, Ordering::Release);
                }
                return Err(err);
            }
        };

        // Retain original unmodified decoded source PCM so subsequent device sample-rate switches
        // resample cleanly from the original source without compounding conversion damage.
        let target_sr = self.sample_rate();
        let target_sr_u32 = target_sr.round() as u32;
        let duration_secs = decoded_stereo.len() as f32 / (original_rate.max(1) as f32);
        let final_samples = if original_rate != target_sr_u32 {
            Self::resample_stereo(&decoded_stereo, original_rate, target_sr_u32)
        } else {
            decoded_stereo.clone()
        };

        let info = build_track_info(path, duration_secs, target_sr_u32);

        let state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        if state.generation != gen {
            return Err("Load superseded by newer playback session".to_string());
        }

        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        self.stream_ring.set_total_frames_hint(0);
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        if let Ok(mut dh) = self.streaming_duration_hint.lock() {
            *dh = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((decoded_stereo, original_rate));
        }
        self.pcm_bank.publish(final_samples);
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
        self.is_loading.store(false, Ordering::Release);
        Self::set_playing_for_gen(
            &self.session_play_state,
            state.generation,
            state.desired_playing,
        );
        self.has_finished.store(false, Ordering::SeqCst);
        self.pending_completion_gen
            .store(NO_COMPLETION, Ordering::SeqCst);
        self.loop_enabled.store(false, Ordering::SeqCst);
        self.loop_start_frame.store(0, Ordering::SeqCst);
        self.loop_end_frame.store(0, Ordering::SeqCst);
        if let Ok(mut la) = self.loop_anchor.lock() {
            *la = None;
        }
        if let Ok(mut t) = self.track_info.lock() {
            *t = Some(info.clone());
        }

        Ok(info)
    }

    /// Loads an in-memory stereo PCM buffer directly into the lock-free player bank (Editor preview).
    pub fn load_pcm_buffer(&self, samples: Vec<[f32; 2]>, info: TrackInfo) {
        self.load_pcm_buffer_for_session(samples, info, PlaybackOwner::None, 0, 0);
    }

    /// Loads an in-memory stereo PCM buffer bound to an explicit playback owner.
    pub fn load_pcm_buffer_for_session(
        &self,
        samples: Vec<[f32; 2]>,
        mut info: TrackInfo,
        owner: PlaybackOwner,
        owner_entry_id: u64,
        owner_context_id: u64,
    ) {
        let target_sr = self.target_sample_rate.load(Ordering::Relaxed).max(1);
        let src_rate = if info.sample_rate > 0 {
            info.sample_rate
        } else {
            target_sr
        };
        let active_samples = if src_rate != target_sr {
            Self::resample_stereo(&samples, src_rate, target_sr)
        } else {
            samples.clone()
        };
        info.duration_secs = samples.len() as f32 / (src_rate.max(1) as f32);
        info.sample_rate = target_sr;

        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let _ = self.advance_session_locked(
            &mut state,
            Some((owner, owner_entry_id, owner_context_id)),
            Some(false),
        );
        self.is_loading.store(false, Ordering::Release);
        Self::set_playing_for_gen(&self.session_play_state, state.generation, false);
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        self.stream_ring.set_total_frames_hint(0);
        if let Ok(mut sp) = self.streaming_path.lock() {
            *sp = None;
        }
        if let Ok(mut dh) = self.streaming_duration_hint.lock() {
            *dh = None;
        }
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((samples, src_rate));
        }
        self.pcm_bank.publish(active_samples);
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
        if let Ok(mut t) = self.track_info.lock() {
            *t = Some(info);
        }
    }

    pub(crate) fn resample_stereo(src: &[[f32; 2]], src_rate: u32, dst_rate: u32) -> Vec<[f32; 2]> {
        crate::dsp::servo::resample_stereo_hq(src, src_rate, dst_rate)
    }

    /// Updates the player's target DAC sample rate.
    /// - In streaming mode, reopens the original source file at the current wall-clock position
    ///   using the new target sample rate.
    /// - In whole-buffer mode, always resamples directly from the retained original source PCM
    ///   so repeated device rate switches preserve duration, pitch, playhead, and loop positions.
    pub fn set_target_sample_rate(&self, new_rate: u32) {
        let clamped = new_rate.max(8000);
        let old_rate = self
            .target_sample_rate
            .swap(clamped, Ordering::SeqCst)
            .max(1);
        if old_rate == clamped {
            return;
        }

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
            let old_pos = self.position.load(Ordering::SeqCst);
            let pos_secs = (old_pos as f64 / old_rate as f64) as f32;
            let dur_hint = self
                .streaming_duration_hint
                .lock()
                .ok()
                .and_then(|g| *g)
                .or_else(|| {
                    let tf = self.stream_ring.total_frames_hint();
                    (tf > 0).then_some(tf as f32 / old_rate as f32)
                });
            // Rescale total_frames_hint to the new target rate cleanly on reopen.
            self.stream_ring.set_total_frames_hint(0);
            let path_opt = self.streaming_path.lock().ok().and_then(|g| g.clone());
            if let Some(path) = path_opt {
                self.start_streaming_session_with_duration_hint(
                    path,
                    pos_secs,
                    was_playing,
                    owner,
                    entry_id,
                    ctx_id,
                    dur_hint,
                );
            }
            return;
        }

        let (new_len, exact_duration_secs) = {
            let src_opt = self.source_samples.lock().ok().and_then(|g| g.clone());
            if let Some((orig, orig_rate)) = src_opt {
                if orig.is_empty() {
                    (0, 0.0f32)
                } else {
                    let dur = orig.len() as f32 / (orig_rate.max(1) as f32);
                    let resampled = if orig_rate == clamped {
                        orig
                    } else {
                        Self::resample_stereo(&orig, orig_rate, clamped)
                    };
                    let len = resampled.len();
                    self.pcm_bank.publish(resampled);
                    (len, dur)
                }
            } else if let Some(orig) = self.pcm_bank.clone_active() {
                if orig.is_empty() {
                    (0, 0.0f32)
                } else {
                    if let Ok(mut src_guard) = self.source_samples.lock() {
                        *src_guard = Some((orig.clone(), old_rate));
                    }
                    let dur = orig.len() as f32 / (old_rate.max(1) as f32);
                    let resampled = Self::resample_stereo(&orig, old_rate, clamped);
                    let len = resampled.len();
                    self.pcm_bank.publish(resampled);
                    (len, dur)
                }
            } else {
                (0, 0.0f32)
            }
        };

        if new_len > 0 {
            let max_pos = new_len.saturating_sub(1);
            let old_pos = self.position.load(Ordering::SeqCst);
            let pos_secs = self
                .position_anchor
                .lock()
                .ok()
                .and_then(|g| {
                    g.as_ref()
                        .filter(|a| a.frame == old_pos)
                        .map(|a| a.exact_secs)
                })
                .unwrap_or_else(|| (old_pos as f64) / (old_rate as f64));
            let new_pos = ((pos_secs * (clamped as f64)).round() as usize).min(max_pos);
            self.position.store(new_pos, Ordering::SeqCst);
            if let Ok(mut a) = self.position_anchor.lock() {
                *a = Some(RateAnchor {
                    frame: new_pos,
                    exact_secs: pos_secs,
                });
            }

            let old_ls = self.loop_start_frame.load(Ordering::SeqCst);
            let old_le = self.loop_end_frame.load(Ordering::SeqCst);
            let (ls_secs, le_secs) = self
                .loop_anchor
                .lock()
                .ok()
                .and_then(|g| {
                    g.as_ref()
                        .filter(|(s_a, e_a)| s_a.frame == old_ls && e_a.frame == old_le)
                        .map(|(s_a, e_a)| (s_a.exact_secs, e_a.exact_secs))
                })
                .unwrap_or_else(|| {
                    (
                        (old_ls as f64) / (old_rate as f64),
                        (old_le as f64) / (old_rate as f64),
                    )
                });
            let new_ls = ((ls_secs * (clamped as f64)).round() as usize).min(new_len);
            let new_le = ((le_secs * (clamped as f64)).round() as usize).min(new_len);
            self.loop_start_frame.store(new_ls, Ordering::SeqCst);
            self.loop_end_frame.store(new_le, Ordering::SeqCst);
            if let Ok(mut la) = self.loop_anchor.lock() {
                *la = Some((
                    RateAnchor {
                        frame: new_ls,
                        exact_secs: ls_secs,
                    },
                    RateAnchor {
                        frame: new_le,
                        exact_secs: le_secs,
                    },
                ));
            }

            if let Ok(mut t) = self.track_info.lock() {
                if let Some(ref mut info) = *t {
                    info.sample_rate = clamped;
                    info.duration_secs = exact_duration_secs;
                }
            }
        }
    }

    /// Clones the currently loaded whole PCM buffer and sample rate without blocking the audio callback.
    pub fn clone_samples(&self) -> Option<(Vec<[f32; 2]>, u32)> {
        let s = self.pcm_bank.clone_active()?;
        if s.is_empty() {
            return None;
        }
        Some((s, self.target_sample_rate.load(Ordering::Relaxed).max(1)))
    }

    pub fn load_test_samples(&self, samples: Vec<[f32; 2]>) {
        let mut state = self.session_state.lock().unwrap_or_else(|e| e.into_inner());
        let _ =
            self.advance_session_locked(&mut state, Some((PlaybackOwner::None, 0, 0)), Some(false));
        self.is_loading.store(false, Ordering::Release);
        self.playback_mode.store(MODE_IN_MEMORY, Ordering::Release);
        self.stream_ring.clear();
        self.stream_ring.set_total_frames_hint(0);
        if let Ok(mut dh) = self.streaming_duration_hint.lock() {
            *dh = None;
        }
        let sr = self.target_sample_rate.load(Ordering::Relaxed).max(8000);
        if let Ok(mut src_guard) = self.source_samples.lock() {
            *src_guard = Some((samples.clone(), sr));
        }
        self.pcm_bank.publish(samples);
        self.position.store(0, Ordering::SeqCst);
        if let Ok(mut a) = self.position_anchor.lock() {
            *a = None;
        }
    }
}
