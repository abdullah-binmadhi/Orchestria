use super::{TrackPlayer, MODE_STREAMING_RING};
use std::sync::atomic::Ordering;

impl TrackPlayer {
    /// Read stereo frames into `out` buffer in real time with ZERO mutex locks, ZERO heap
    /// allocations, and ZERO deallocations.
    ///
    /// Guarantees that any unwritten tail `out[count..]` when reaching end-of-track is
    /// explicitly zero-filled (`[0.0, 0.0]`) so callers can never observe stale scratch data.
    #[inline]
    pub fn read_frames(&self, out: &mut [[f32; 2]]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let play_state = self.session_play_state.load(Ordering::Acquire);
        if (play_state & 1) == 0 {
            return 0;
        }
        let play_gen = play_state >> 1;

        let mark_eof = || {
            let expected = Self::encode_play_state(play_gen, true);
            let cleared = Self::encode_play_state(play_gen, false);
            if self
                .session_play_state
                .compare_exchange(expected, cleared, Ordering::SeqCst, Ordering::Acquire)
                .is_ok()
            {
                self.has_finished.store(true, Ordering::SeqCst);
                self.pending_completion_gen
                    .fetch_max(play_gen.saturating_add(1), Ordering::SeqCst);
            }
        };

        let count = if self.playback_mode.load(Ordering::Acquire) == MODE_STREAMING_RING {
            let (written, consumed, eof) = self.stream_ring.pop_realtime(out);
            if consumed > 0 && self.decode_generation.load(Ordering::Acquire) == play_gen {
                self.position.fetch_add(consumed, Ordering::Relaxed);
            }
            if eof {
                mark_eof();
            }
            written
        } else {
            let Some(count) = self.pcm_bank.with_active_slice(|samples| {
                if samples.is_empty() {
                    mark_eof();
                    out.fill([0.0, 0.0]);
                    return 0;
                }

                let orig_cur = self.position.load(Ordering::Relaxed);
                let mut cur = orig_cur;
                let needed = out.len();
                let loop_on = self.loop_enabled.load(Ordering::Relaxed);
                let l_start = self.loop_start_frame.load(Ordering::Relaxed);
                let l_end = self
                    .loop_end_frame
                    .load(Ordering::Relaxed)
                    .min(samples.len());

                if loop_on && l_end > l_start {
                    let mut written = 0usize;
                    while written < needed {
                        if cur < l_start || cur >= l_end {
                            cur = l_start;
                        }
                        let avail = l_end - cur;
                        let take = (needed - written).min(avail);
                        out[written..written + take].copy_from_slice(&samples[cur..cur + take]);
                        written += take;
                        cur += take;
                        if cur >= l_end {
                            cur = l_start;
                        }
                    }
                    if self.decode_generation.load(Ordering::Acquire) == play_gen {
                        let _ = self.position.compare_exchange(
                            orig_cur,
                            cur,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                    }
                    written
                } else {
                    let available = samples.len().saturating_sub(cur);

                    if available == 0 {
                        mark_eof();
                        out.fill([0.0, 0.0]);
                        return 0;
                    }

                    let count = needed.min(available);
                    out[..count].copy_from_slice(&samples[cur..cur + count]);
                    if self.decode_generation.load(Ordering::Acquire) == play_gen {
                        let _ = self.position.compare_exchange(
                            orig_cur,
                            cur + count,
                            Ordering::AcqRel,
                            Ordering::Relaxed,
                        );
                    }
                    if count < needed {
                        out[count..].fill([0.0, 0.0]);
                        mark_eof();
                    }
                    count
                }
            }) else {
                mark_eof();
                out.fill([0.0, 0.0]);
                return 0;
            };
            count
        };

        #[cfg(all(target_os = "macos", not(test)))]
        {
            // Hardware DAC volume is in 1:1 control of output. Pass at unity dynamic range.
        }
        #[cfg(any(not(target_os = "macos"), test))]
        {
            let vol = self.volume.load(Ordering::Relaxed) as f32 / 100.0;
            if (vol - 1.0).abs() > 1e-4 {
                for frame in out[..count].iter_mut() {
                    frame[0] *= vol;
                    frame[1] *= vol;
                }
            }
        }

        count
    }
}
