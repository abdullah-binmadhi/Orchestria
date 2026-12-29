use super::worker::{build_resampler_config, destroy_resampler_config};
use super::{
    encode_resampling_mode, hermite_interp_4, sinc_interp_16, validate_resampler_ratio,
    ResamplerConfig, ResamplingMode, ServoControl, ServoReader, FORMAT_CHANGE_TOL, HISTORY_FRAMES,
    INPUT_RESERVE, MAX_CORRECTION, SERVO_HISTORY_CAP,
};
use std::sync::atomic::Ordering;

impl Drop for ServoReader {
    fn drop(&mut self) {
        let mut sent_any = false;
        let mut to_destroy_local: Vec<Box<ResamplerConfig>> = Vec::new();
        // Hold `worker_state` across the `worker_running` check and retire pushes so shutdown
        // cannot exit between checking liveness and enqueueing the final retired configs.
        {
            let mut st = match self.shared.0.worker_state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let can_send_to_worker = !st.shutdown
                && !self.retire_tx.is_abandoned()
                && self.shared.0.worker_running.load(Ordering::Acquire);

            if let Some(cfg) = self.active_config.take() {
                if can_send_to_worker && self.retire_tx.slots() > 0 {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(cfg) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        to_destroy_local.push(unsent);
                    } else {
                        sent_any = true;
                    }
                } else {
                    to_destroy_local.push(cfg);
                }
            }

            // Drain any unconsumed ready configurations on teardown so accounting returns to zero.
            while let Ok(cfg) = self.ready_rx.pop() {
                self.shared.0.ready_queued.fetch_sub(1, Ordering::Relaxed);
                if can_send_to_worker && self.retire_tx.slots() > 0 {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(cfg) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        to_destroy_local.push(unsent);
                    } else {
                        sent_any = true;
                    }
                } else {
                    to_destroy_local.push(cfg);
                }
            }
            st.reader_dropped = true;
        }
        for cfg in to_destroy_local {
            destroy_resampler_config(cfg, &self.shared.0);
        }
        // Always wake the worker after setting `reader_dropped = true` so it drains any
        // remaining retired configs and exits without leaking its `Arc<ServoShared>`.
        let _ = sent_any;
        self.shared.0.worker_cvar.notify_all();
    }
}

impl ServoReader {
    /// Installs a new immutable configuration synchronously (setup/control callers only, never
    /// invoked from `read()`). Retires the previous configuration to the worker when possible.
    fn install_config_sync(&mut self, ratio: f64, mode: ResamplingMode) -> Result<(), String> {
        let valid_ratio = validate_resampler_ratio(ratio)?;
        let prev_ratio = self.nominal_ratio;
        let gen = {
            let mut st = match self.shared.0.worker_state.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            let gen = self
                .shared
                .0
                .desired_generation
                .fetch_add(1, Ordering::AcqRel)
                + 1;
            st.latest_request = None;
            st.last_error = None;
            self.shared
                .0
                .nominal_ratio_bits
                .store(valid_ratio.to_bits(), Ordering::Release);
            self.shared
                .0
                .resampling_mode
                .store(encode_resampling_mode(mode), Ordering::Release);
            gen
        };

        let new_cfg = build_resampler_config(gen, valid_ratio, mode, &self.shared.0)?;
        self.apply_config_fields(&new_cfg, prev_ratio);
        if let Some(old) = self.active_config.replace(new_cfg) {
            let mut local_destroy = None;
            {
                let st = match self.shared.0.worker_state.lock() {
                    Ok(g) => g,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !st.shutdown
                    && !self.retire_tx.is_abandoned()
                    && self.shared.0.worker_running.load(Ordering::Acquire)
                    && self.retire_tx.slots() > 0
                {
                    self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
                    if let Err(rtrb::PushError::Full(unsent)) = self.retire_tx.push(old) {
                        self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                        local_destroy = Some(unsent);
                    }
                } else {
                    local_destroy = Some(old);
                }
            }
            if let Some(unsent) = local_destroy {
                destroy_resampler_config(unsent, &self.shared.0);
            } else {
                self.shared.0.worker_cvar.notify_all();
            }
        }
        self.shared
            .0
            .processed_generation
            .fetch_max(gen, Ordering::Release);
        self.shared.0.worker_cvar.notify_all();
        Ok(())
    }

    #[inline]
    fn apply_config_fields(&mut self, cfg: &ResamplerConfig, prev_ratio: f64) {
        self.nominal_ratio = cfg.nominal_ratio;
        self.resampling_mode = cfg.mode;
        self.shared
            .0
            .applied_ratio_bits
            .store(cfg.nominal_ratio.to_bits(), Ordering::Release);
        self.shared
            .0
            .applied_generation
            .store(cfg.generation, Ordering::Release);
        if (cfg.nominal_ratio - prev_ratio).abs() > FORMAT_CHANGE_TOL {
            self.history = [[0.0, 0.0]; HISTORY_FRAMES];
            self.aa_ring.fill([0.0, 0.0]);
            self.aa_head = 0;
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.drift_ppm = 0.0;
            if self.primed {
                self.primed = false;
                self.in_underrun_recovery = true;
            }
            self.xfade_pos = self.xfade_tail.len();
        }
    }

    /// Adopts at most one immutable configuration prepared by the control worker at a block
    /// boundary. Never allocates, never drops, and never blocks.
    #[inline]
    fn try_adopt_ready_config(&mut self) {
        // Reserve retirement space BEFORE popping so swapping can never drop on the audio thread.
        if self.retire_tx.is_abandoned() || self.retire_tx.slots() == 0 {
            return;
        }
        let Ok(new_cfg) = self.ready_rx.pop() else {
            return;
        };
        self.shared.0.ready_queued.fetch_sub(1, Ordering::Relaxed);

        let active_gen = self.active_config.as_ref().map_or(0, |c| c.generation);
        if new_cfg.generation <= active_gen {
            // Retire superseded config straight back to the worker without touching the heap.
            self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
            if self.retire_tx.push(new_cfg).is_err() {
                self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
            }
            return;
        }

        let prev_ratio = self.nominal_ratio;
        self.apply_config_fields(&new_cfg, prev_ratio);
        if let Some(old) = self.active_config.replace(new_cfg) {
            self.shared.0.retire_queued.fetch_add(1, Ordering::AcqRel);
            if self.retire_tx.push(old).is_err() {
                self.shared.0.retire_queued.fetch_sub(1, Ordering::Release);
                // Unreachable because we reserved a slot above and own the sole producer.
                debug_assert!(false, "reserved retirement slot disappeared");
            }
        }
    }

    #[inline]
    fn push_history(&mut self, sample: [f32; 2]) {
        for k in 0..15 {
            self.history[k] = self.history[k + 1];
        }
        self.history[15] = sample;
        self.aa_ring[self.aa_head & (SERVO_HISTORY_CAP - 1)] = sample;
        self.aa_head = self.aa_head.wrapping_add(1);
    }

    pub fn control(&self) -> ServoControl {
        self.shared.clone()
    }

    pub fn set_target_frames(&self, target: usize) {
        self.shared.set_target_frames(target);
    }

    pub fn request_trim(&self) {
        self.shared.request_trim();
    }

    /// Synchronously configures `nominal_ratio` (setup/non-callback path).
    /// Invalid ratios are rejected and recorded in `control().resampler_error()`.
    pub fn set_nominal_ratio(&mut self, ratio: f64) {
        let mode = self.resampling_mode;
        if let Err(err) = self.install_config_sync(ratio, mode) {
            if let Ok(mut st) = self.shared.0.worker_state.lock() {
                st.last_error = Some(err);
            }
            self.shared.0.worker_cvar.notify_all();
        }
    }

    /// Synchronously configures `resampling_mode` (setup/non-callback path).
    pub fn set_resampling_mode(&mut self, mode: ResamplingMode) {
        let ratio = self.nominal_ratio;
        if let Err(err) = self.install_config_sync(ratio, mode) {
            if let Ok(mut st) = self.shared.0.worker_state.lock() {
                st.last_error = Some(err);
            }
            self.shared.0.worker_cvar.notify_all();
        }
    }

    pub fn resampling_mode(&self) -> ResamplingMode {
        self.resampling_mode
    }

    pub fn available(&self) -> usize {
        self.consumer.slots()
    }

    pub fn underrun_count(&self) -> u64 {
        self.shared.underrun_count()
    }

    pub fn pll_telemetry(&self) -> (usize, usize, f32) {
        self.shared.pll_telemetry()
    }

    /// Input position relative to the current history, including pending whole frames.
    pub fn input_phase(&self) -> f64 {
        self.phase
    }

    /// Upper bound on input pops before the last output sample. The first sample uses the phase
    /// carried from the previous block. Each subsequent sample adds one step.
    pub fn block_demand(&self, frames: usize) -> usize {
        if frames == 0 {
            return 0;
        }
        let phase = if self.primed { self.phase } else { 0.0 };
        (phase + (frames - 1) as f64 * self.max_step()).ceil() as usize
    }

    fn max_step(&self) -> f64 {
        self.nominal_ratio * (1.0 + f64::from(MAX_CORRECTION))
    }

    /// Use a whole block for the steady target so the fractional phase cannot
    /// move the PLL set point every callback. A rate change can leave a larger
    /// pending phase than the new step, so also cover the actual block demand.
    fn minimum_frames(&self, frames: usize) -> usize {
        let block = (frames as f64 * self.max_step()).ceil() as usize;
        block
            .max(self.block_demand(frames))
            .saturating_add(INPUT_RESERVE)
    }

    /// Input watermark for a cold start or recovery with the current ratio.
    pub fn startup_watermark(&self, frames: usize) -> usize {
        self.watermark(self.shared.target_frames(), self.minimum_frames(frames))
    }

    fn watermark(&self, requested: usize, minimum: usize) -> usize {
        requested
            .max(minimum.saturating_add(HISTORY_FRAMES))
            .min(self.shared.capacity_frames())
    }

    pub fn reset(&mut self) {
        self.primed = false;
        self.phase = 0.0;
        self.history = [[0.0, 0.0]; HISTORY_FRAMES];
        self.aa_ring.fill([0.0, 0.0]);
        self.aa_head = 0;
        self.integral_err = 0.0;
        self.prev_err = 0.0;
        self.drift_ppm = 0.0;
        self.gain_env = 1.0;
        self.in_underrun_recovery = false;
        self.recent_signal_peak = 0.0;
        self.xfade_pos = self.xfade_tail.len();
        self.shared.0.pending_trim.store(false, Ordering::Relaxed);
        self.shared.0.pending_reset.store(false, Ordering::Relaxed);
        self.shared.0.minimum_frames.store(0, Ordering::Relaxed);
        self.shared.0.drift_ppm_bits.store(0, Ordering::Relaxed);
        self.shared
            .0
            .buffered_slots
            .store(self.available(), Ordering::Relaxed);
    }

    #[inline]
    fn track_signal_amp(&mut self, frame: [f32; 2]) {
        let amp = frame[0].abs().max(frame[1].abs());
        self.recent_signal_peak = self.recent_signal_peak.max(amp) * 0.9992;
    }

    /// Trims excess frames down to `desired_remaining`, preserving continuity via a 128-sample
    /// smooth crossfade whenever audible audio is actively playing.
    fn trim_ring_smoothly(&mut self, to_drop: usize) {
        // Leave small differences to the PLL. A live trim needs both
        // the old crossfade tail and fresh interpolation history.
        if to_drop == 0 || (self.primed && to_drop < self.xfade_tail.len() + HISTORY_FRAMES) {
            return;
        }
        if self.primed && self.recent_signal_peak > 1e-4 {
            // Capture 128 frames from the old read cursor to crossfade smoothly into the new cursor.
            self.xfade_tail[..8].copy_from_slice(&self.history[8..16]);
            let mut last = self.history[15];
            for k in 8..128 {
                if let Ok(s) = self.consumer.pop() {
                    last = s;
                }
                self.xfade_tail[k] = last;
            }
            let skip = to_drop.saturating_sub(120 + HISTORY_FRAMES);
            for _ in 0..skip {
                let _ = self.consumer.pop();
            }
            let mut h_last = last;
            for _ in 0..HISTORY_FRAMES {
                if let Ok(s) = self.consumer.pop() {
                    self.track_signal_amp(s);
                    h_last = s;
                }
                self.push_history(h_last);
            }
            self.phase = 0.0;
            self.xfade_pos = 0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
        } else {
            for _ in 0..to_drop {
                let _ = self.consumer.pop();
            }
            self.integral_err = 0.0;
            self.prev_err = 0.0;
        }
    }

    /// Reads requested `frames` into `out`, dynamically applying continuous-phase resampling
    /// and a 128-sample (~2.7ms) clickless raised-cosine ramp during underrun concealment / recovery.
    #[inline]
    pub fn read(&mut self, out: &mut [[f32; 2]]) -> usize {
        const RAMP_STEP: f32 = 1.0 / 128.0;

        let needed = out.len();
        if needed == 0 {
            return 0;
        }

        // 1. Adopt at most one complete, immutable configuration from the control worker at
        //    this block boundary (zero allocation, zero free, zero locking).
        self.try_adopt_ready_config();

        // Check whether the incoming source format has already diverged from the active bank.
        let source_ratio = self.shared.nominal_ratio();
        let format_mismatch = (source_ratio - self.nominal_ratio).abs() > FORMAT_CHANGE_TOL;
        if format_mismatch && self.primed {
            self.primed = false;
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.in_underrun_recovery = true;
            self.xfade_pos = self.xfade_tail.len();
        }

        let reset = self.shared.0.pending_reset.swap(false, Ordering::AcqRel);
        let trim = self.shared.0.pending_trim.swap(false, Ordering::Relaxed);
        let requested = self.shared.target_frames();
        let capacity = self.shared.capacity_frames();
        let minimum = self.minimum_frames(needed);
        self.shared
            .0
            .minimum_frames
            .store(minimum, Ordering::Relaxed);
        let target = requested.max(minimum).min(capacity);
        let watermark = self.watermark(requested, minimum);

        // A reset can keep a healthy stream running. Trim against the same
        // pre-read occupancy used by the PLL, allowing for history on cold starts.
        // While waiting for a matching bank after a format change, preserve unread input.
        let mut avail = self.consumer.slots();
        if !format_mismatch && (reset || trim) {
            let keep = if self.primed { target } else { watermark };
            let threshold = keep.saturating_add((keep / 2).max(64));
            if reset || avail > threshold {
                self.trim_ring_smoothly(avail.saturating_sub(keep));
                avail = self.consumer.slots();
            }
            if reset {
                self.integral_err = 0.0;
                self.prev_err = 0.0;
                self.drift_ppm = 0.0;
                if !self.primed || avail < self.block_demand(needed) {
                    self.primed = false;
                    self.phase = 0.0;
                    self.gain_env = 0.0;
                    self.in_underrun_recovery = true;
                    self.xfade_pos = self.xfade_tail.len();
                }
            }
        } else if reset {
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.drift_ppm = 0.0;
        }

        let starting = !self.primed;
        if starting {
            if format_mismatch || avail < watermark || avail == 0 {
                for frame in out.iter_mut() {
                    if self.in_underrun_recovery && self.gain_env > 0.0 {
                        self.gain_env = (self.gain_env - RAMP_STEP).max(0.0);
                        self.history[15][0] *= 0.992;
                        self.history[15][1] *= 0.992;
                        *frame = [
                            self.history[15][0] * self.gain_env,
                            self.history[15][1] * self.gain_env,
                        ];
                    } else {
                        *frame = [0.0, 0.0];
                    }
                }
                self.shared.0.buffered_slots.store(avail, Ordering::Relaxed);
                self.shared
                    .0
                    .drift_ppm_bits
                    .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
                return 0;
            }

            // A full, undersized ring can start with a padded history. Preserve
            // as much real input as possible for this block, even at capacity.
            let demand = if minimum > capacity {
                ((needed - 1) as f64 * self.nominal_ratio) as usize
            } else {
                self.block_demand(needed)
            };
            let history = avail.saturating_sub(demand).clamp(1, HISTORY_FRAMES);
            let first = self.consumer.pop().unwrap_or_default();
            self.track_signal_amp(first);
            self.aa_ring.fill(first);
            self.history.fill(first);
            self.aa_head = 0;
            for _ in 1..history {
                let sample = self.consumer.pop().unwrap_or(first);
                self.track_signal_amp(sample);
                self.push_history(sample);
            }
            avail -= history;
            self.phase = 0.0;
            self.primed = true;
            self.gain_env = if self.in_underrun_recovery { 0.0 } else { 1.0 };
        }

        // 2. Two-Zone PID Phase-Locked Loop (PLL) Clock Servo:
        //    - Near target (|error| <= 0.10): ultra-gentle audiophile PLL (+/-1000 ppm).
        //    - Far from target (preset switch / jitter recovery): smooth slew (+/-8000 ppm)
        //      so upward switches (e.g. 512 -> 2048f) converge cleanly within seconds.
        let error = (avail as f32 - target as f32) / target.max(1) as f32;
        let derivative = error - self.prev_err;
        self.prev_err = error;
        self.integral_err = (self.integral_err + error * 0.01).clamp(-5.0, 5.0);

        let (kp, max_correction) = if error.abs() > 0.10 {
            (0.015, MAX_CORRECTION)
        } else {
            (0.00035, 0.001)
        };
        let mut control = (kp * error + 0.000035 * self.integral_err + 0.00012 * derivative)
            .clamp(-max_correction, max_correction);
        // The gentle near-target gain alone cannot follow a slow input clock
        // when the cushion is close to one block. Use the reserve to reach
        // full negative correction before the last real input frame is needed.
        let deficit = minimum.min(capacity).saturating_sub(avail);
        if deficit > 0 {
            let pressure = (deficit as f32 / INPUT_RESERVE as f32).min(1.0);
            control = control.min(-MAX_CORRECTION * pressure);
        }
        // With no space for a reserve, a full ring must drain at the nominal
        // rate to make room for the next write. History costs one fewer step
        // on a cold start because the first output uses the primed samples.
        if minimum > capacity && (avail == capacity || starting) {
            control = 0.0;
        }
        let ratio = self.nominal_ratio * (1.0 + f64::from(control));
        self.drift_ppm = (control * 1_000_000.0).clamp(-8000.0, 8000.0);

        // 3. Continuous-phase resampling (Anti-Aliased Polyphase Sinc on downsampling,
        //    16-tap Blackman-Harris Sinc on matched/upsampling, or Fast Hermite) + Clickless Concealer
        let mut hit_underrun = false;
        for out_frame in out.iter_mut() {
            while self.phase >= 1.0 {
                let next_sample = if let Ok(next) = self.consumer.pop() {
                    self.track_signal_amp(next);
                    next
                } else {
                    // Underflow concealment: ramp gain smoothly down instead of hard step to zero.
                    // Only count audible underruns (ignore digital silence when desktop playback pauses).
                    if !hit_underrun {
                        hit_underrun = true;
                        if self.recent_signal_peak > 1e-4 {
                            self.shared.0.underrun_count.fetch_add(1, Ordering::Relaxed);
                            self.shared
                                .0
                                .total_underrun_events
                                .fetch_add(1, Ordering::Relaxed);
                        }
                        self.in_underrun_recovery = true;
                    }
                    self.primed = false;
                    [self.history[15][0] * 0.985, self.history[15][1] * 0.985]
                };
                self.push_history(next_sample);
                self.phase -= 1.0;
            }

            let frac = self.phase as f32;
            let aa_bank = self.active_config.as_ref().and_then(|c| c.aa_bank.as_ref());
            let mut raw = if let Some(bank) = aa_bank {
                // Ratio-dependent anti-aliased decimation (guarantees >= 90 dB alias rejection)
                bank.eval_ring(&self.aa_ring, self.aa_head, self.phase)
            } else {
                match self.resampling_mode {
                    ResamplingMode::AudiophileSinc => sinc_interp_16(&self.history, frac),
                    ResamplingMode::FastHermite => hermite_interp_4(
                        self.history[6],
                        self.history[7],
                        self.history[8],
                        self.history[9],
                        frac,
                    ),
                }
            };

            // Apply smooth 128-sample crossfade after an in-place downward trim/resync.
            if self.xfade_pos < self.xfade_tail.len() {
                let t = (self.xfade_pos as f32 + 0.5) / (self.xfade_tail.len() as f32);
                let w = t * t * (3.0 - 2.0 * t); // C1-continuous smoothstep
                let old = self.xfade_tail[self.xfade_pos];
                raw = [
                    old[0] * (1.0 - w) + raw[0] * w,
                    old[1] * (1.0 - w) + raw[1] * w,
                ];
                self.xfade_pos += 1;
            }

            if !self.primed {
                // Mid-callback underrun tail: clickless fade down to 0
                self.gain_env = (self.gain_env - RAMP_STEP).max(0.0);
                *out_frame = [raw[0] * self.gain_env, raw[1] * self.gain_env];
            } else if self.in_underrun_recovery {
                // Recovering after an underrun: clickless fade up to 1.0
                self.gain_env = (self.gain_env + RAMP_STEP).min(1.0);
                *out_frame = [raw[0] * self.gain_env, raw[1] * self.gain_env];
                if self.gain_env >= 0.9999 {
                    self.gain_env = 1.0;
                    self.in_underrun_recovery = false;
                }
            } else {
                *out_frame = raw;
            }

            self.phase += ratio;
        }

        if hit_underrun {
            self.phase = 0.0;
            self.integral_err = 0.0;
            self.prev_err = 0.0;
            self.xfade_pos = self.xfade_tail.len();
        }
        self.shared.0.buffered_slots.store(avail, Ordering::Relaxed);
        self.shared
            .0
            .drift_ppm_bits
            .store(self.drift_ppm.to_bits(), Ordering::Relaxed);
        needed
    }
}
