use super::{
    decode_resampling_mode, encode_resampling_mode, validate_resampler_ratio,
    FrameAccountingSnapshot, ResamplerRequest, ResamplerWorkerStats, ResamplingMode, ServoControl,
    ServoShared, AUTO_CUSHION_COOLDOWN_MS, AUTO_CUSHION_GRACE_MS, AUTO_CUSHION_UNDERRUN_THRESHOLD,
    CUSHION_LADDER, MAX_RESAMPLER_RATIO, MIN_RESAMPLER_RATIO,
};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

impl ServoShared {
    fn enqueue_config_request(&self, ratio: Option<f64>, mode: Option<ResamplingMode>) -> u64 {
        let mut st = match self.worker_state.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        if st.shutdown || st.reader_dropped || !self.worker_running.load(Ordering::Acquire) {
            st.last_error = Some("resampler control worker is shut down".to_string());
            self.worker_cvar.notify_all();
            return self.desired_generation.load(Ordering::Acquire);
        }
        let effective_ratio = match ratio {
            Some(r) => match validate_resampler_ratio(r) {
                Ok(valid) => valid,
                Err(err) => {
                    st.last_error = Some(err);
                    self.worker_cvar.notify_all();
                    return self.desired_generation.load(Ordering::Acquire);
                }
            },
            None => f64::from_bits(self.nominal_ratio_bits.load(Ordering::Acquire))
                .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO),
        };
        let effective_mode = mode.unwrap_or_else(|| {
            decode_resampling_mode(self.resampling_mode.load(Ordering::Acquire))
        });

        let gen = self.desired_generation.fetch_add(1, Ordering::AcqRel) + 1;
        if ratio.is_some() {
            self.nominal_ratio_bits
                .store(effective_ratio.to_bits(), Ordering::Release);
        }
        if mode.is_some() {
            self.resampling_mode
                .store(encode_resampling_mode(effective_mode), Ordering::Release);
        }
        if st
            .latest_request
            .replace(ResamplerRequest {
                generation: gen,
                ratio: effective_ratio,
                mode: effective_mode,
            })
            .is_some()
        {
            self.coalesced_requests.fetch_add(1, Ordering::Relaxed);
        }
        self.worker_cvar.notify_all();
        gen
    }
}

impl ServoControl {
    pub fn capacity_frames(&self) -> usize {
        self.0.capacity_frames
    }

    #[inline]
    pub fn record_rendered_frames(&self, frames: u64) {
        self.0.rendered_frames.fetch_add(frames, Ordering::Relaxed);
    }

    /// Accounts for frames requested from an external transport/capture source that were dropped
    /// before entering the ring (e.g., rejected IPC packet or contended writer).
    #[inline]
    pub fn record_external_drop(&self, requested: u64, dropped: u64) {
        if requested > 0 {
            self.0
                .requested_frames
                .fetch_add(requested, Ordering::Relaxed);
        }
        if dropped > 0 {
            self.0.dropped_frames.fetch_add(dropped, Ordering::Relaxed);
        }
    }

    pub fn frame_accounting(&self) -> FrameAccountingSnapshot {
        FrameAccountingSnapshot {
            requested_frames: self.0.requested_frames.load(Ordering::Relaxed),
            accepted_frames: self.0.accepted_frames.load(Ordering::Relaxed),
            dropped_frames: self.0.dropped_frames.load(Ordering::Relaxed),
            rendered_frames: self.0.rendered_frames.load(Ordering::Relaxed),
            overflow_events: self.0.overflow_events.load(Ordering::Relaxed),
            underrun_events: self.0.total_underrun_events.load(Ordering::Relaxed),
        }
    }

    /// Requested cushion, including any automatic step-up, in input frames.
    pub fn target_frames(&self) -> usize {
        self.0.target_frames.load(Ordering::Relaxed)
    }

    /// Pre-read target after applying the last block's demand and the ring capacity.
    pub fn effective_target_frames(&self) -> usize {
        self.target_frames()
            .max(self.0.minimum_frames.load(Ordering::Relaxed))
            .min(self.capacity_frames())
    }

    pub fn underrun_count(&self) -> u64 {
        self.0.underrun_count.load(Ordering::Relaxed)
    }

    pub fn reset_underrun_counter(&self) {
        self.0.underrun_count.store(0, Ordering::Relaxed);
    }

    pub fn set_target_frames(&self, target: usize) {
        let clamped = target.max(64).min(self.capacity_frames());
        let prev = self.0.target_frames.swap(clamped, Ordering::Relaxed);
        if clamped < prev {
            self.0.pending_trim.store(true, Ordering::Relaxed);
        }
    }

    /// Updates the ring target frames WITHOUT arming `pending_trim`, allowing the near-target
    /// two-zone PID PLL (`±1000 ppm`) to converge smoothly with zero dropped frames and zero
    /// crossfade splice. Used for automatic step-ups and zero-drop automatic trial reductions.
    pub fn set_target_frames_smooth(&self, target: usize) {
        let clamped = target.max(64).min(self.capacity_frames());
        self.0.target_frames.store(clamped, Ordering::Relaxed);
    }

    /// Marks whether the effective target is currently adapted above the user's base preference.
    pub fn set_auto_cushion_bumped(&self, bumped: bool) {
        self.0.auto_cushion_bumped.store(bumped, Ordering::Relaxed);
    }

    /// Sets a user-chosen cushion target, resets the auto-cushion flag, and starts the 2s grace window.
    pub fn set_user_target_frames(&self, target: usize, max_auto: usize, now_ms: u64) {
        let clamped = target.max(64);
        let clamped_max = max_auto.max(clamped);
        let prev = self.0.target_frames.swap(clamped, Ordering::Relaxed);
        self.0.base_target_frames.store(clamped, Ordering::Relaxed);
        self.0
            .auto_cushion_max_frames
            .store(clamped_max, Ordering::Relaxed);
        self.0.auto_cushion_bumped.store(false, Ordering::Relaxed);
        self.0.underrun_count.store(0, Ordering::Relaxed);
        self.0.grace_until_epoch_ms.store(
            now_ms.saturating_add(AUTO_CUSHION_GRACE_MS),
            Ordering::Relaxed,
        );
        if clamped < prev {
            self.0.pending_trim.store(true, Ordering::Relaxed);
        }
    }

    pub fn request_trim(&self) {
        self.0.pending_trim.store(true, Ordering::Relaxed);
    }

    /// Queues a ratio update on the off-thread resampler control worker.
    /// Non-blocking for the audio callback; invalid ratios and post-shutdown requests are rejected
    /// without disturbing the active or pending configuration and surfaced via
    /// `resampler_error()` / `take_resampler_error()`.
    pub fn set_nominal_ratio(&self, ratio: f64) {
        self.0.enqueue_config_request(Some(ratio), None);
    }

    /// Returns the latest validated source/requested nominal ratio (`input_rate / output_rate`).
    pub fn nominal_ratio(&self) -> f64 {
        f64::from_bits(self.0.nominal_ratio_bits.load(Ordering::Acquire))
            .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO)
    }

    /// Returns the nominal ratio of the configuration currently active inside `ServoReader`.
    pub fn applied_nominal_ratio(&self) -> f64 {
        f64::from_bits(self.0.applied_ratio_bits.load(Ordering::Acquire))
            .clamp(MIN_RESAMPLER_RATIO, MAX_RESAMPLER_RATIO)
    }

    /// Queues a resampling mode update on the off-thread resampler control worker.
    pub fn set_resampling_mode(&self, mode: ResamplingMode) {
        self.0.enqueue_config_request(None, Some(mode));
    }

    pub fn resampling_mode(&self) -> ResamplingMode {
        decode_resampling_mode(self.0.resampling_mode.load(Ordering::Acquire))
    }

    pub fn requested_config_generation(&self) -> u64 {
        self.0.desired_generation.load(Ordering::Acquire)
    }

    pub fn applied_config_generation(&self) -> u64 {
        self.0.applied_generation.load(Ordering::Acquire)
    }

    pub fn resampler_error(&self) -> Option<String> {
        self.0
            .worker_state
            .lock()
            .ok()
            .and_then(|st| st.last_error.clone())
    }

    pub fn take_resampler_error(&self) -> Option<String> {
        self.0
            .worker_state
            .lock()
            .ok()
            .and_then(|mut st| st.last_error.take())
    }

    pub fn resampler_stats(&self) -> ResamplerWorkerStats {
        ResamplerWorkerStats {
            requested_generation: self.0.desired_generation.load(Ordering::Acquire),
            processed_generation: self.0.processed_generation.load(Ordering::Acquire),
            applied_generation: self.0.applied_generation.load(Ordering::Acquire),
            configs_built: self.0.configs_built.load(Ordering::Acquire),
            configs_destroyed: self.0.configs_destroyed.load(Ordering::Acquire),
            coalesced_requests: self.0.coalesced_requests.load(Ordering::Acquire),
            banks_live: self.0.banks_live.load(Ordering::Acquire),
            bank_bytes_live: self.0.bank_bytes_live.load(Ordering::Acquire),
            ready_queued: self.0.ready_queued.load(Ordering::Acquire),
            retire_queued: self.0.retire_queued.load(Ordering::Acquire),
            worker_running: self.0.worker_running.load(Ordering::Acquire),
        }
    }

    /// Blocks (off the audio thread) until the control worker has published or rejected at least
    /// `min_gen`, or until `timeout` elapses / the worker stops.
    pub fn wait_for_config_published(&self, min_gen: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let Ok(mut st) = self.0.worker_state.lock() else {
            return false;
        };
        loop {
            if self.0.processed_generation.load(Ordering::Acquire) >= min_gen {
                return true;
            }
            if st.shutdown || !self.0.worker_running.load(Ordering::Acquire) {
                return false;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            let Ok((guard, timeout_res)) = self.0.worker_cvar.wait_timeout(st, remaining) else {
                return false;
            };
            st = guard;
            if timeout_res.timed_out()
                && self.0.processed_generation.load(Ordering::Acquire) < min_gen
            {
                return false;
            }
        }
    }

    /// Blocks (off the audio thread) until all retired configurations have been destroyed by the
    /// control worker, or until `timeout` elapses.
    pub fn wait_for_retirement_drain(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let reader_dropped = self
                .0
                .worker_state
                .lock()
                .map(|st| st.reader_dropped)
                .unwrap_or(false);
            let retired = self.0.retire_queued.load(Ordering::Acquire);
            let ready = self.0.ready_queued.load(Ordering::Acquire);
            let in_flight = self
                .0
                .configs_built
                .load(Ordering::Acquire)
                .saturating_sub(self.0.configs_destroyed.load(Ordering::Acquire));
            let max_in_flight = if reader_dropped { 0 } else { 1 };
            if retired == 0 && ready == 0 && in_flight <= max_in_flight {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Explicitly stops and joins the background resampler control worker.
    /// Existing active audio configuration continues running lock-free and allocation-free.
    pub fn shutdown_resampler_worker(&self) {
        self.0.shutdown_worker();
    }

    pub fn request_reset(&self) {
        self.0.pending_reset.store(true, Ordering::Release);
    }

    /// Last pre-read fill after priming, effective target and drift in ppm.
    /// The reader's available() reports the current unconsumed frames.
    pub fn pll_telemetry(&self) -> (usize, usize, f32) {
        (
            self.0.buffered_slots.load(Ordering::Relaxed),
            self.effective_target_frames(),
            f32::from_bits(self.0.drift_ppm_bits.load(Ordering::Relaxed)),
        )
    }

    pub fn is_auto_cushion_bumped(&self) -> bool {
        self.0.auto_cushion_bumped.load(Ordering::Relaxed)
    }

    /// Extends the transition/resync grace window until at least `now_ms + duration_ms`.
    pub fn start_grace_window(&self, now_ms: u64, duration_ms: u64) {
        let until = now_ms.saturating_add(duration_ms);
        self.0
            .grace_until_epoch_ms
            .fetch_max(until, Ordering::Relaxed);
    }

    /// Returns true while inside the post-start, preset-switch, or resync settling window.
    pub fn is_in_grace_window(&self, now_ms: u64) -> bool {
        now_ms < self.0.grace_until_epoch_ms.load(Ordering::Relaxed)
    }

    /// Quietly steps the safety cushion up one notch after repeated underruns,
    /// respecting the post-start/mode-switch grace window, 10s cooldown, and mode cap.
    pub fn maybe_step_up_cushion(&self, now_ms: u64, recent_underruns: u64) -> Option<usize> {
        if recent_underruns < AUTO_CUSHION_UNDERRUN_THRESHOLD {
            return None;
        }
        let grace_until = self.0.grace_until_epoch_ms.load(Ordering::Relaxed);
        if now_ms < grace_until {
            return None;
        }
        let last_bump = self.0.last_bump_epoch_ms.load(Ordering::Relaxed);
        if last_bump > 0 && now_ms.saturating_sub(last_bump) < AUTO_CUSHION_COOLDOWN_MS {
            return None;
        }

        let current = self.0.target_frames.load(Ordering::Relaxed);
        let max_auto = self
            .0
            .auto_cushion_max_frames
            .load(Ordering::Relaxed)
            .min(self.capacity_frames());
        let next = CUSHION_LADDER
            .iter()
            .copied()
            .find(|&step| step > current && step <= max_auto)?;

        self.0.target_frames.store(next, Ordering::Relaxed);
        self.0.auto_cushion_bumped.store(true, Ordering::Relaxed);
        self.0.last_bump_epoch_ms.store(now_ms, Ordering::Relaxed);
        self.0.pending_trim.store(true, Ordering::Relaxed);
        Some(next)
    }

    #[cfg(test)]
    pub fn set_grace_until_for_test(&self, epoch_ms: u64) {
        self.0
            .grace_until_epoch_ms
            .store(epoch_ms, Ordering::Relaxed);
    }
}
