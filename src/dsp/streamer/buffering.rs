//! Pure sample-rate-scaled adaptive buffering policy controller.
//!
//! Decouples user intent (`Automatic` / `Manual`, latency preference, resampling quality)
//! from hardware buffer negotiation (`cpal::BufferSize::Default`) and runtime overlays
//! (Game Mode). All automatic downward trials converge via the existing PID PLL
//! (`ServoControl::set_target_frames_smooth`) with zero dropped frames.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::dsp::servo::ResamplingMode;

use super::types::SyncMode;

/// Base 9-step half-octave ladder at <=48 kHz. Scaled linearly by `ceil(input_rate / 48_000)`
/// for high-rate (96 / 192 kHz) streams so buffer headroom stays constant in milliseconds.
pub const BASE_LADDER_48K: [usize; 9] = [256, 384, 512, 768, 1024, 1536, 2048, 3072, 4096];

/// Reserved headroom inside the 32,768-frame ring for interpolation history and burst absorption.
pub const RING_RESERVE_FRAMES: usize = 512;

pub const BUFFERING_SCHEMA_VERSION: u32 = 1;
pub const ELIGIBLE_WINDOW_MS: u64 = 2_000;
pub const TRANSITION_GRACE_MS: u64 = 3_500;
pub const STEP_UP_COOLDOWN_MS: u64 = 10_000;
pub const STEP_UP_UNDERRUN_THRESHOLD: u64 = 3;
pub const CLEAN_REDUCTION_WINDOW_MS: u64 = 120_000;
pub const TRIAL_REVERT_WINDOW_MS: u64 = 30_000;
pub const TRIAL_REVERT_BACKOFF_MS: u64 = 300_000;
pub const SESSION_HINT_EXPIRE_MS: u64 = 1_800_000; // 30 minutes idle
pub const MAX_TICK_ELAPSED_MS: u64 = 4_000; // Clamp wake jumps so sleep never advances clean timer

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferingMode {
    #[default]
    Automatic,
    Manual,
}

impl BufferingMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Automatic => "Automatic",
            Self::Manual => "Manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BufferingPreference {
    LowLatency,
    #[default]
    Balanced,
    Stability,
}

impl BufferingPreference {
    pub const ALL: [Self; 3] = [Self::LowLatency, Self::Balanced, Self::Stability];

    pub fn label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low Latency",
            Self::Balanced => "Balanced",
            Self::Stability => "Stability",
        }
    }

    pub fn detail_label(self) -> &'static str {
        match self {
            Self::LowLatency => "Low Latency (~11 ms target)",
            Self::Balanced => "Balanced (~21 ms target)",
            Self::Stability => "Stability (~43 ms target)",
        }
    }

    /// Returns `(initial_frames, min_frames, max_frames)` at <=48 kHz base rate.
    pub fn base_frames_48k(self) -> (usize, usize, usize) {
        match self {
            Self::LowLatency => (512, 256, 1024),
            Self::Balanced => (1024, 512, 3072),
            Self::Stability => (2048, 1024, 4096),
        }
    }
}

/// Persistent user buffering intent stored in `audio-buffering.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BufferingPolicy {
    pub version: u32,
    pub mode: BufferingMode,
    pub preference: BufferingPreference,
    pub manual_frames: usize,
    pub resampling: ResamplingMode,
}

impl Default for BufferingPolicy {
    fn default() -> Self {
        Self {
            version: BUFFERING_SCHEMA_VERSION,
            mode: BufferingMode::Automatic,
            preference: BufferingPreference::Balanced,
            manual_frames: 1024,
            resampling: ResamplingMode::AudiophileSinc,
        }
    }
}

impl BufferingPolicy {
    pub fn validate(&self) -> Result<(), String> {
        if self.version != BUFFERING_SCHEMA_VERSION {
            return Err(format!(
                "Unsupported audio-buffering.json version {}",
                self.version
            ));
        }
        if self.manual_frames < 256 || self.manual_frames > 16_384 {
            return Err(format!(
                "manual_frames {} is outside allowed range [256, 16384]",
                self.manual_frames
            ));
        }
        Ok(())
    }

    /// Maps a legacy `SyncMode` from `volume.json` into a read-only migrated policy.
    /// `None` or `Some(Balanced)` -> `Automatic / Balanced / AudiophileSinc`.
    /// `Extreme | Ultra | Stable` -> `Manual` preserving the chosen software target.
    pub fn from_legacy_sync_mode(legacy: Option<SyncMode>) -> Self {
        match legacy {
            None | Some(SyncMode::Balanced) => Self::default(),
            Some(SyncMode::Extreme) => Self {
                version: BUFFERING_SCHEMA_VERSION,
                mode: BufferingMode::Manual,
                preference: BufferingPreference::LowLatency,
                manual_frames: 256,
                resampling: ResamplingMode::FastHermite,
            },
            Some(SyncMode::Ultra) => Self {
                version: BUFFERING_SCHEMA_VERSION,
                mode: BufferingMode::Manual,
                preference: BufferingPreference::LowLatency,
                manual_frames: 512,
                resampling: ResamplingMode::AudiophileSinc,
            },
            Some(SyncMode::Stable) => Self {
                version: BUFFERING_SCHEMA_VERSION,
                mode: BufferingMode::Manual,
                preference: BufferingPreference::Stability,
                manual_frames: 2048,
                resampling: ResamplingMode::AudiophileSinc,
            },
        }
    }

    /// Best-effort legacy `SyncMode` equivalent for readouts that still reference it.
    pub fn approx_sync_mode(&self) -> SyncMode {
        match self.mode {
            BufferingMode::Automatic => match self.preference {
                BufferingPreference::LowLatency => SyncMode::Ultra,
                BufferingPreference::Balanced => SyncMode::Balanced,
                BufferingPreference::Stability => SyncMode::Stable,
            },
            BufferingMode::Manual => match self.manual_frames {
                0..=320 => SyncMode::Extreme,
                321..=768 => SyncMode::Ultra,
                769..=1536 => SyncMode::Balanced,
                _ => SyncMode::Stable,
            },
        }
    }
}

/// Sample-rate multiplier keeping buffer durations constant across 44.1/48, 96, and 192 kHz.
#[inline]
pub fn sample_rate_multiplier(input_sample_rate: u32) -> usize {
    let rate = input_sample_rate.max(8_000) as usize;
    rate.div_ceil(48_000).max(1)
}

/// Computes the sample-rate-scaled half-octave ladder capped to usable ring capacity.
pub fn scaled_ladder(input_sample_rate: u32, ring_capacity_frames: usize) -> Vec<usize> {
    let mult = sample_rate_multiplier(input_sample_rate);
    let usable = ring_capacity_frames.saturating_sub(RING_RESERVE_FRAMES);
    BASE_LADDER_48K
        .iter()
        .map(|&f| f.saturating_mul(mult))
        .filter(|&f| f <= usable)
        .collect()
}

/// Snaps `frames` to the nearest step on `ladder` (preferring the higher step on exact ties).
pub fn snap_to_ladder(frames: usize, ladder: &[usize]) -> usize {
    if ladder.is_empty() {
        return frames.max(256);
    }
    let mut best = ladder[0];
    let mut best_dist = best.abs_diff(frames);
    for &step in &ladder[1..] {
        let dist = step.abs_diff(frames);
        if dist < best_dist || (dist == best_dist && step > best) {
            best = step;
            best_dist = dist;
        }
    }
    best
}

/// Runtime platform, device, and route constraints used to clamp requested targets safely.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteConstraints {
    pub input_sample_rate: u32,
    pub output_sample_rate: u32,
    pub platform_floor_frames: usize,
    pub observed_hw_frames: usize,
    pub producer_block_frames: usize,
    pub ring_capacity_frames: usize,
    pub game_mode_active: bool,
}

impl Default for RouteConstraints {
    fn default() -> Self {
        Self {
            input_sample_rate: 48_000,
            output_sample_rate: 48_000,
            platform_floor_frames: 256,
            observed_hw_frames: 512,
            producer_block_frames: 256,
            ring_capacity_frames: 32_768,
            game_mode_active: false,
        }
    }
}

impl RouteConstraints {
    pub fn usable_ring_capacity(&self) -> usize {
        self.ring_capacity_frames
            .saturating_sub(RING_RESERVE_FRAMES)
    }

    pub fn safe_floor_frames(&self) -> usize {
        let mult = sample_rate_multiplier(self.input_sample_rate);
        let rate_ratio =
            self.input_sample_rate.max(8_000) as f64 / self.output_sample_rate.max(8_000) as f64;
        let scaled_hw_demand =
            (self.observed_hw_frames.max(64) as f64 * rate_ratio).ceil() as usize;
        let base_floor = self.platform_floor_frames.max(256 * mult);
        // Only raise the floor above `base_floor` when the observed hardware callback or
        // producer block genuinely exceeds `base_floor` (e.g., 512f HW quantum at 48 kHz).
        base_floor
            .max(scaled_hw_demand)
            .max(self.producer_block_frames)
    }

    pub fn game_mode_cap_frames(&self) -> usize {
        512 * sample_rate_multiplier(self.input_sample_rate)
    }

    pub fn frames_to_input_ms(&self, frames: usize) -> f32 {
        frames as f32 * 1000.0 / self.input_sample_rate.max(8_000) as f32
    }

    pub fn hw_frames_to_output_ms(&self) -> Option<f32> {
        if self.observed_hw_frames == 0 {
            None
        } else {
            Some(
                self.observed_hw_frames as f32 * 1000.0 / self.output_sample_rate.max(8_000) as f32,
            )
        }
    }
}

/// Resolved target bounds after applying sample-rate scaling, device/platform safety clamps,
/// and any active Game Mode runtime overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub requested_frames: usize,
    pub effective_frames: usize,
    pub min_frames: usize,
    pub max_frames: usize,
    pub clamped_reason: Option<String>,
    pub effective_resampling: ResamplingMode,
}

/// Resolves a [`BufferingPolicy`] under [`RouteConstraints`] without mutating saved intent.
pub fn resolve_policy_target(
    policy: &BufferingPolicy,
    constraints: &RouteConstraints,
) -> Result<ResolvedTarget, String> {
    policy.validate()?;
    let usable = constraints.usable_ring_capacity();
    if usable < 256 {
        return Err("Ring buffer capacity is too small for safe buffering.".to_string());
    }
    let ladder = scaled_ladder(
        constraints.input_sample_rate,
        constraints.ring_capacity_frames,
    );
    if ladder.is_empty() {
        return Err("No safe buffer ladder step fits the active ring capacity.".to_string());
    }

    let mult = sample_rate_multiplier(constraints.input_sample_rate);
    let safe_floor = constraints.safe_floor_frames();
    if safe_floor > usable {
        return Err(format!(
            "Safe floor ({}f) exceeds usable ring capacity ({}f).",
            safe_floor, usable
        ));
    }

    let (requested, raw_min, raw_max) = match policy.mode {
        BufferingMode::Automatic => {
            let (init_48, min_48, max_48) = policy.preference.base_frames_48k();
            (
                snap_to_ladder(init_48 * mult, &ladder),
                snap_to_ladder(min_48 * mult, &ladder),
                snap_to_ladder(max_48 * mult, &ladder),
            )
        }
        BufferingMode::Manual => {
            let snapped = snap_to_ladder(policy.manual_frames, &ladder);
            (policy.manual_frames, snapped, snapped)
        }
    };

    let mut effective_min = raw_min.max(safe_floor).min(usable);
    let mut effective_max = raw_max.max(effective_min).min(usable);
    let mut effective = requested.clamp(effective_min, effective_max);
    let mut clamped_reason = None;

    if effective > requested {
        clamped_reason = Some(format!("clamped by device floor ({}f)", safe_floor));
    } else if effective < requested {
        clamped_reason = Some(format!("clamped by ring cap ({}f)", usable));
    }

    // Game Mode acts strictly as a non-destructive runtime overlay.
    let effective_resampling = if constraints.game_mode_active {
        let gm_cap = constraints
            .game_mode_cap_frames()
            .max(safe_floor)
            .min(usable);
        effective_max = effective_max.min(gm_cap).max(safe_floor);
        effective_min = effective_min.min(effective_max);
        if effective > gm_cap {
            effective = gm_cap;
            clamped_reason = Some(format!("Game Mode override (cap {}f)", gm_cap));
        }
        ResamplingMode::FastHermite
    } else {
        policy.resampling
    };

    Ok(ResolvedTarget {
        requested_frames: requested,
        effective_frames: effective,
        min_frames: effective_min,
        max_frames: effective_max,
        clamped_reason,
        effective_resampling,
    })
}

/// Volatile in-memory session hint remembering a device's last stable adapted target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SessionBufferHint {
    pub frames: usize,
    pub sample_rate: u32,
    pub last_used_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TrialReductionState {
    previous_frames: usize,
    elapsed_active_ms: u64,
}

/// Input sample passed into [`AdaptiveBufferingController::observe_window`] every tick/poll.
#[derive(Debug, Clone, Copy, Default)]
pub struct WindowSample {
    pub now_ms: u64,
    pub elapsed_ms: u64,
    /// True ONLY during active buffered input (not paused, idle, direct TrackPlayer, prefill, or transition).
    pub active_buffered_playback: bool,
    pub underrun_delta: u64,
    pub overflow_delta: u64,
    pub deadline_miss_delta: u64,
    pub adequate_fill: bool,
}

/// Pure output decision from [`AdaptiveBufferingController`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdaptationAction {
    None,
    StepUp {
        from_frames: usize,
        to_frames: usize,
        underruns: u64,
    },
    /// Automatic downward trial: caller MUST apply with `ServoControl::set_target_frames_smooth`
    /// (no `pending_trim`, zero dropped frames).
    TrialStepDownPll {
        from_frames: usize,
        to_frames: usize,
    },
    RevertTrialUp {
        from_frames: usize,
        to_frames: usize,
    },
    AtCeilingJitter {
        frames: usize,
        underruns: u64,
    },
    DiagnosticNotice(String),
}

/// Stateful pure adaptive buffering controller. Never writes to disk.
#[derive(Debug, Clone)]
pub struct AdaptiveBufferingController {
    policy: BufferingPolicy,
    constraints: RouteConstraints,
    device_key: String,
    resolved: ResolvedTarget,
    current_target_frames: usize,
    at_ceiling_jitter: bool,
    grace_until_ms: u64,
    last_step_up_ms: u64,
    window_elapsed_ms: u64,
    window_underruns: u64,
    window_overflows: u64,
    window_deadline_misses: u64,
    clean_active_ms: u64,
    trial_reduction: Option<TrialReductionState>,
    reduction_backoff_remaining_ms: u64,
    session_hints: HashMap<String, SessionBufferHint>,
}

impl AdaptiveBufferingController {
    pub fn new(
        policy: BufferingPolicy,
        constraints: RouteConstraints,
        device_key: impl Into<String>,
        now_ms: u64,
    ) -> Self {
        let resolved = resolve_policy_target(&policy, &constraints).unwrap_or(ResolvedTarget {
            requested_frames: 1024,
            effective_frames: 1024,
            min_frames: 512,
            max_frames: 3072,
            clamped_reason: None,
            effective_resampling: ResamplingMode::AudiophileSinc,
        });
        let current = resolved.effective_frames;
        Self {
            policy,
            constraints,
            device_key: device_key.into(),
            resolved,
            current_target_frames: current,
            at_ceiling_jitter: false,
            grace_until_ms: now_ms.saturating_add(TRANSITION_GRACE_MS),
            last_step_up_ms: 0,
            window_elapsed_ms: 0,
            window_underruns: 0,
            window_overflows: 0,
            window_deadline_misses: 0,
            clean_active_ms: 0,
            trial_reduction: None,
            reduction_backoff_remaining_ms: 0,
            session_hints: HashMap::new(),
        }
    }

    pub fn policy(&self) -> BufferingPolicy {
        self.policy
    }

    pub fn constraints(&self) -> RouteConstraints {
        self.constraints
    }

    pub fn resolved(&self) -> &ResolvedTarget {
        &self.resolved
    }

    pub fn current_target_frames(&self) -> usize {
        self.current_target_frames
    }

    pub fn is_adapted_above_base(&self) -> bool {
        self.policy.mode == BufferingMode::Automatic
            && self.current_target_frames > self.resolved.effective_frames
    }

    pub fn adapted_delta_frames(&self) -> isize {
        self.current_target_frames as isize - self.resolved.effective_frames as isize
    }

    pub fn is_at_ceiling_jitter(&self) -> bool {
        self.at_ceiling_jitter
    }

    pub fn is_in_grace(&self, now_ms: u64) -> bool {
        now_ms < self.grace_until_ms
    }

    pub fn effective_resampling(&self) -> ResamplingMode {
        self.resolved.effective_resampling
    }

    pub fn start_grace(&mut self, now_ms: u64, duration_ms: u64) {
        self.grace_until_ms = self.grace_until_ms.max(now_ms.saturating_add(duration_ms));
        self.reset_window_accumulators();
    }

    /// Applies a new validated user policy in-place without restarting the hardware stream.
    /// Returns `(new_target_frames, should_trim_if_manual_drop, resolved)`.
    pub fn apply_policy(
        &mut self,
        policy: BufferingPolicy,
        now_ms: u64,
    ) -> Result<(usize, bool, ResolvedTarget), String> {
        let resolved = resolve_policy_target(&policy, &self.constraints)?;
        let prev = self.current_target_frames;
        self.policy = policy;
        self.resolved = resolved.clone();
        self.current_target_frames = resolved.effective_frames;
        self.at_ceiling_jitter = false;
        self.trial_reduction = None;
        self.clean_active_ms = 0;
        self.reduction_backoff_remaining_ms = 0;
        self.grace_until_ms = now_ms.saturating_add(TRANSITION_GRACE_MS);
        self.reset_window_accumulators();

        let should_trim = policy.mode == BufferingMode::Manual && self.current_target_frames < prev;
        Ok((self.current_target_frames, should_trim, resolved))
    }

    /// Restores defaults (`Automatic / Balanced / AudiophileSinc`) and clears volatile device hints.
    pub fn restore_defaults(&mut self, now_ms: u64) -> Result<(usize, ResolvedTarget), String> {
        self.session_hints.clear();
        let (target, _, resolved) = self.apply_policy(BufferingPolicy::default(), now_ms)?;
        Ok((target, resolved))
    }

    /// Toggles or updates the non-destructive Game Mode overlay. Saved policy is untouched.
    pub fn set_game_mode(&mut self, enabled: bool, now_ms: u64) -> ResolvedTarget {
        if self.constraints.game_mode_active == enabled {
            return self.resolved.clone();
        }
        self.constraints.game_mode_active = enabled;
        if let Ok(resolved) = resolve_policy_target(&self.policy, &self.constraints) {
            self.resolved = resolved;
            if enabled {
                self.current_target_frames = self
                    .current_target_frames
                    .clamp(self.resolved.min_frames, self.resolved.max_frames);
            } else {
                // Resume saved preference (or valid session hint for this device).
                self.current_target_frames = self.pick_initial_target_for_device(now_ms);
            }
            self.at_ceiling_jitter = false;
            self.trial_reduction = None;
            self.clean_active_ms = 0;
            self.grace_until_ms = now_ms.saturating_add(TRANSITION_GRACE_MS);
            self.reset_window_accumulators();
        }
        self.resolved.clone()
    }

    /// Updates route/device/sample-rate constraints on route change, saving the outgoing
    /// device's adapted step into volatile session memory and recalling any fresh hint for
    /// the incoming device.
    pub fn on_route_changed(
        &mut self,
        new_device_key: impl Into<String>,
        new_constraints: RouteConstraints,
        now_ms: u64,
    ) -> ResolvedTarget {
        let new_key = new_device_key.into();
        if self.policy.mode == BufferingMode::Automatic
            && !self.device_key.is_empty()
            && !self.constraints.game_mode_active
        {
            self.session_hints.insert(
                self.device_key.clone(),
                SessionBufferHint {
                    frames: self.current_target_frames,
                    sample_rate: self.constraints.input_sample_rate,
                    last_used_ms: now_ms,
                },
            );
        }

        self.device_key = new_key;
        self.constraints = new_constraints;
        if let Ok(resolved) = resolve_policy_target(&self.policy, &self.constraints) {
            self.resolved = resolved;
        }
        self.current_target_frames = self.pick_initial_target_for_device(now_ms);
        self.at_ceiling_jitter = false;
        self.trial_reduction = None;
        self.clean_active_ms = 0;
        self.grace_until_ms = now_ms.saturating_add(TRANSITION_GRACE_MS);
        self.reset_window_accumulators();
        self.resolved.clone()
    }

    pub fn session_hint_for(&self, device_key: &str) -> Option<SessionBufferHint> {
        self.session_hints.get(device_key).copied()
    }

    /// Processes monotonic observation ticks. Never touches disk or restarts hardware streams.
    pub fn observe(&mut self, sample: WindowSample) -> AdaptationAction {
        let clamped_elapsed = sample.elapsed_ms.min(MAX_TICK_ELAPSED_MS);
        if !sample.active_buffered_playback {
            // Pause, idle/silence, direct TrackPlayer playback, or transitions do not advance
            // active windows, clean timers, or trial revert timers.
            return AdaptationAction::None;
        }

        // 1. Check post-trial-reduction revert FIRST — NEVER suppressed by grace window!
        if let Some(mut trial) = self.trial_reduction {
            if sample.underrun_delta > 0 {
                let from = self.current_target_frames;
                let to = trial
                    .previous_frames
                    .clamp(self.resolved.min_frames, self.resolved.max_frames);
                self.current_target_frames = to;
                self.trial_reduction = None;
                self.clean_active_ms = 0;
                self.reduction_backoff_remaining_ms = TRIAL_REVERT_BACKOFF_MS;
                self.last_step_up_ms = sample.now_ms;
                self.record_device_hint(sample.now_ms);
                self.reset_window_accumulators();
                return AdaptationAction::RevertTrialUp {
                    from_frames: from,
                    to_frames: to,
                };
            }
            trial.elapsed_active_ms = trial.elapsed_active_ms.saturating_add(clamped_elapsed);
            if trial.elapsed_active_ms >= TRIAL_REVERT_WINDOW_MS {
                self.trial_reduction = None;
                self.record_device_hint(sample.now_ms);
            } else {
                self.trial_reduction = Some(trial);
            }
        }

        // 2. Advance baselines silently during grace window.
        if sample.now_ms < self.grace_until_ms {
            self.reset_window_accumulators();
            return AdaptationAction::None;
        }

        // 3. Decrement 5-minute active backoff after a reverted trial reduction.
        if self.reduction_backoff_remaining_ms > 0 {
            self.reduction_backoff_remaining_ms = self
                .reduction_backoff_remaining_ms
                .saturating_sub(clamped_elapsed);
        }

        // 4. Accumulate 2-second eligible monotonic window.
        self.window_elapsed_ms = self.window_elapsed_ms.saturating_add(clamped_elapsed);
        self.window_underruns = self.window_underruns.saturating_add(sample.underrun_delta);
        self.window_overflows = self.window_overflows.saturating_add(sample.overflow_delta);
        self.window_deadline_misses = self
            .window_deadline_misses
            .saturating_add(sample.deadline_miss_delta);

        // Clean timer advances only when zero underruns, zero overflows, and adequate fill.
        if sample.underrun_delta == 0 && sample.overflow_delta == 0 && sample.adequate_fill {
            self.clean_active_ms = self.clean_active_ms.saturating_add(clamped_elapsed);
        } else {
            self.clean_active_ms = 0;
        }

        if self.window_elapsed_ms < ELIGIBLE_WINDOW_MS {
            return AdaptationAction::None;
        }

        let underruns = self.window_underruns;
        let overflows = self.window_overflows;
        let deadline_misses = self.window_deadline_misses;
        self.reset_window_accumulators();

        // Diagnose overflow and CPU callback deadline misses separately — never blindly inflate
        // the buffer when the cause is a full ring or CPU spike.
        if overflows > 0 && underruns < STEP_UP_UNDERRUN_THRESHOLD {
            return AdaptationAction::DiagnosticNotice(format!(
                "Ring overflow ({} event(s)): producer exceeded buffer.",
                overflows
            ));
        }
        if deadline_misses > 0 && underruns < STEP_UP_UNDERRUN_THRESHOLD {
            return AdaptationAction::DiagnosticNotice(format!(
                "CPU callback deadline miss ({} miss(es)).",
                deadline_misses
            ));
        }

        // Manual mode never auto-adjusts target, only surfaces diagnostics.
        if self.policy.mode == BufferingMode::Manual {
            if underruns >= STEP_UP_UNDERRUN_THRESHOLD {
                return AdaptationAction::DiagnosticNotice(format!(
                    "Manual buffer {}f had {} underruns in 2s.",
                    self.current_target_frames, underruns
                ));
            }
            return AdaptationAction::None;
        }

        // 5. Automatic step-up rule (>=3 genuine underruns in one eligible 2s window, 10s cooldown).
        if underruns >= STEP_UP_UNDERRUN_THRESHOLD {
            self.clean_active_ms = 0;
            let cooldown_ok = self.last_step_up_ms == 0
                || sample.now_ms.saturating_sub(self.last_step_up_ms) >= STEP_UP_COOLDOWN_MS;
            if !cooldown_ok {
                return AdaptationAction::None;
            }
            let ladder = scaled_ladder(
                self.constraints.input_sample_rate,
                self.constraints.ring_capacity_frames,
            );
            if let Some(next) = ladder
                .iter()
                .copied()
                .find(|&step| step > self.current_target_frames && step <= self.resolved.max_frames)
            {
                let from = self.current_target_frames;
                self.current_target_frames = next;
                self.last_step_up_ms = sample.now_ms;
                self.at_ceiling_jitter = false;
                self.record_device_hint(sample.now_ms);
                return AdaptationAction::StepUp {
                    from_frames: from,
                    to_frames: next,
                    underruns,
                };
            } else {
                self.at_ceiling_jitter = true;
                return AdaptationAction::AtCeilingJitter {
                    frames: self.current_target_frames,
                    underruns,
                };
            }
        }

        // Clear ceiling jitter warning once playback runs cleanly.
        if underruns == 0 && self.at_ceiling_jitter && self.clean_active_ms >= 4_000 {
            self.at_ceiling_jitter = false;
        }

        // 6. Zero-drop PLL trial reduction after 120 uninterrupted active clean seconds.
        if self.clean_active_ms >= CLEAN_REDUCTION_WINDOW_MS
            && self.reduction_backoff_remaining_ms == 0
            && self.trial_reduction.is_none()
            && self.current_target_frames > self.resolved.min_frames
        {
            let ladder = scaled_ladder(
                self.constraints.input_sample_rate,
                self.constraints.ring_capacity_frames,
            );
            if let Some(prev_step) =
                ladder.iter().rev().copied().find(|&step| {
                    step < self.current_target_frames && step >= self.resolved.min_frames
                })
            {
                let from = self.current_target_frames;
                self.current_target_frames = prev_step;
                self.clean_active_ms = 0;
                self.trial_reduction = Some(TrialReductionState {
                    previous_frames: from,
                    elapsed_active_ms: 0,
                });
                return AdaptationAction::TrialStepDownPll {
                    from_frames: from,
                    to_frames: prev_step,
                };
            }
        }

        AdaptationAction::None
    }

    fn pick_initial_target_for_device(&self, now_ms: u64) -> usize {
        if self.policy.mode == BufferingMode::Automatic && !self.constraints.game_mode_active {
            if let Some(hint) = self.session_hints.get(&self.device_key) {
                if hint.sample_rate == self.constraints.input_sample_rate
                    && now_ms.saturating_sub(hint.last_used_ms) <= SESSION_HINT_EXPIRE_MS
                {
                    return hint
                        .frames
                        .clamp(self.resolved.min_frames, self.resolved.max_frames);
                }
            }
        }
        self.resolved.effective_frames
    }

    fn record_device_hint(&mut self, now_ms: u64) {
        if self.policy.mode == BufferingMode::Automatic
            && !self.device_key.is_empty()
            && !self.constraints.game_mode_active
        {
            self.session_hints.insert(
                self.device_key.clone(),
                SessionBufferHint {
                    frames: self.current_target_frames,
                    sample_rate: self.constraints.input_sample_rate,
                    last_used_ms: now_ms,
                },
            );
        }
    }

    fn reset_window_accumulators(&mut self) {
        self.window_elapsed_ms = 0;
        self.window_underruns = 0;
        self.window_overflows = 0;
        self.window_deadline_misses = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::servo::create_servo_ring_buffer;

    fn balanced_48k(now_ms: u64) -> AdaptiveBufferingController {
        AdaptiveBufferingController::new(
            BufferingPolicy::default(),
            RouteConstraints::default(),
            "USB DAC",
            now_ms,
        )
    }

    #[test]
    fn audio_buffering_sample_rate_scaling_matches_table() {
        for (sr, mult) in [(44_100, 1), (48_000, 1), (96_000, 2), (192_000, 4)] {
            let c = RouteConstraints {
                input_sample_rate: sr,
                output_sample_rate: sr,
                observed_hw_frames: 256 * mult,
                producer_block_frames: 256 * mult,
                ..Default::default()
            };
            let low = resolve_policy_target(
                &BufferingPolicy {
                    preference: BufferingPreference::LowLatency,
                    ..Default::default()
                },
                &c,
            )
            .unwrap();
            assert_eq!(
                (low.effective_frames, low.min_frames, low.max_frames),
                (512 * mult, 256 * mult, 1024 * mult)
            );

            let bal = resolve_policy_target(&BufferingPolicy::default(), &c).unwrap();
            assert_eq!(
                (bal.effective_frames, bal.min_frames, bal.max_frames),
                (1024 * mult, 512 * mult, 3072 * mult)
            );

            let stab = resolve_policy_target(
                &BufferingPolicy {
                    preference: BufferingPreference::Stability,
                    ..Default::default()
                },
                &c,
            )
            .unwrap();
            assert_eq!(
                (stab.effective_frames, stab.min_frames, stab.max_frames),
                (2048 * mult, 1024 * mult, 4096 * mult)
            );
        }

        // Verify hardware floor clamping surfaces an explicit reason when Manual target < HW quantum.
        let high_hw = RouteConstraints {
            observed_hw_frames: 512,
            ..Default::default()
        };
        let clamped = resolve_policy_target(
            &BufferingPolicy {
                mode: BufferingMode::Manual,
                manual_frames: 256,
                ..Default::default()
            },
            &high_hw,
        )
        .unwrap();
        assert_eq!(clamped.requested_frames, 256);
        assert_eq!(clamped.effective_frames, 512);
        assert!(clamped.clamped_reason.is_some());
    }

    #[test]
    fn audio_buffering_grace_threshold_cooldown_and_ceiling() {
        let mut ctl = balanced_48k(1_000);
        assert_eq!(ctl.current_target_frames(), 1024);

        // Inside 3.5s grace window: 5 underruns must NOT trigger step-up.
        let act = ctl.observe(WindowSample {
            now_ms: 3_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 5,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(act, AdaptationAction::None);
        assert_eq!(ctl.current_target_frames(), 1024);

        // Past grace: 2 underruns (<3 threshold) must NOT trigger step-up.
        let act2 = ctl.observe(WindowSample {
            now_ms: 6_500,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 2,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(act2, AdaptationAction::None);
        assert_eq!(ctl.current_target_frames(), 1024);

        // 3 underruns in one eligible 2s window -> step up 1024 -> 1536.
        let act3 = ctl.observe(WindowSample {
            now_ms: 8_500,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 3,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            act3,
            AdaptationAction::StepUp {
                from_frames: 1024,
                to_frames: 1536,
                underruns: 3
            }
        );

        // Within 10s cooldown: another 4 underruns must NOT step up again yet.
        let act_cd = ctl.observe(WindowSample {
            now_ms: 14_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(act_cd, AdaptationAction::None);
        assert_eq!(ctl.current_target_frames(), 1536);

        // Past 10s cooldown: step up 1536 -> 2048 -> 3072 -> AtCeilingJitter.
        let act4 = ctl.observe(WindowSample {
            now_ms: 19_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 3,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            act4,
            AdaptationAction::StepUp {
                from_frames: 1536,
                to_frames: 2048,
                underruns: 3
            }
        );
        let act5 = ctl.observe(WindowSample {
            now_ms: 30_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 3,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            act5,
            AdaptationAction::StepUp {
                from_frames: 2048,
                to_frames: 3072,
                underruns: 3
            }
        );
        let act6 = ctl.observe(WindowSample {
            now_ms: 41_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 3,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            act6,
            AdaptationAction::AtCeilingJitter {
                frames: 3072,
                underruns: 3
            }
        );
        assert!(ctl.is_at_ceiling_jitter());
    }

    #[test]
    fn audio_buffering_120s_clean_pll_stepdown_30s_revert_and_5min_backoff() {
        let mut ctl = balanced_48k(1_000);
        // Step up once: 1024 -> 1536.
        let _ = ctl.observe(WindowSample {
            now_ms: 6_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(ctl.current_target_frames(), 1536);

        // Run 59 clean 2s windows (118s) -> still 1536.
        let mut t = 6_000u64;
        for _ in 0..59 {
            t += 2_000;
            assert_eq!(
                ctl.observe(WindowSample {
                    now_ms: t,
                    elapsed_ms: 2_000,
                    active_buffered_playback: true,
                    adequate_fill: true,
                    ..Default::default()
                }),
                AdaptationAction::None
            );
        }
        assert_eq!(ctl.current_target_frames(), 1536);

        // Window 60 hits 120s clean -> TrialStepDownPll 1536 -> 1024.
        t += 2_000;
        let down = ctl.observe(WindowSample {
            now_ms: t,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            down,
            AdaptationAction::TrialStepDownPll {
                from_frames: 1536,
                to_frames: 1024
            }
        );
        assert_eq!(ctl.current_target_frames(), 1024);

        // Even if someone calls start_grace(), an underrun within 30 active seconds MUST revert!
        ctl.start_grace(t, 10_000);
        t += 4_000;
        let rev = ctl.observe(WindowSample {
            now_ms: t,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 1,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(
            rev,
            AdaptationAction::RevertTrialUp {
                from_frames: 1024,
                to_frames: 1536
            }
        );
        assert_eq!(ctl.current_target_frames(), 1536);

        // Wait out grace + 140s clean active playback: still suppressed by 5-minute (300s) backoff!
        t += 12_000;
        for _ in 0..70 {
            t += 2_000;
            assert_eq!(
                ctl.observe(WindowSample {
                    now_ms: t,
                    elapsed_ms: 2_000,
                    active_buffered_playback: true,
                    adequate_fill: true,
                    ..Default::default()
                }),
                AdaptationAction::None
            );
        }
        assert_eq!(ctl.current_target_frames(), 1536);

        // Run past 300s total active clean time (another 80 windows = 160s, total 300s) -> allowed again!
        let mut stepped_down = false;
        for _ in 0..85 {
            t += 2_000;
            if matches!(
                ctl.observe(WindowSample {
                    now_ms: t,
                    elapsed_ms: 2_000,
                    active_buffered_playback: true,
                    adequate_fill: true,
                    ..Default::default()
                }),
                AdaptationAction::TrialStepDownPll {
                    from_frames: 1536,
                    to_frames: 1024
                }
            ) {
                stepped_down = true;
                break;
            }
        }
        assert!(
            stepped_down,
            "Trial reduction must re-enable once 5-minute active backoff elapses"
        );
    }

    #[test]
    fn audio_buffering_per_device_session_hints_and_game_mode_overlay() {
        let mut ctl = AdaptiveBufferingController::new(
            BufferingPolicy::default(),
            RouteConstraints::default(),
            "AirPods Pro",
            1_000,
        );
        // Adapt AirPods Pro up to 1536 -> 2048.
        let _ = ctl.observe(WindowSample {
            now_ms: 6_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        let _ = ctl.observe(WindowSample {
            now_ms: 17_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(ctl.current_target_frames(), 2048);

        // Switch to USB DAC -> starts fresh at 1024.
        ctl.on_route_changed("USB DAC", RouteConstraints::default(), 20_000);
        assert_eq!(ctl.current_target_frames(), 1024);

        // Switch back to AirPods Pro -> resumes immediately at 2048 from volatile session hint!
        ctl.on_route_changed("AirPods Pro", RouteConstraints::default(), 25_000);
        assert_eq!(ctl.current_target_frames(), 2048);

        // Enable Game Mode overlay -> caps to 512f & FastHermite without overwriting saved policy.
        let gm = ctl.set_game_mode(true, 30_000);
        assert_eq!(gm.max_frames, 512);
        assert_eq!(ctl.current_target_frames(), 512);
        assert_eq!(ctl.effective_resampling(), ResamplingMode::FastHermite);
        assert_eq!(ctl.policy().preference, BufferingPreference::Balanced);
        assert_eq!(ctl.policy().resampling, ResamplingMode::AudiophileSinc);

        // Turn Game Mode OFF -> restores AirPods Pro hint (2048f) & AudiophileSinc!
        ctl.set_game_mode(false, 35_000);
        assert_eq!(ctl.current_target_frames(), 2048);
        assert_eq!(ctl.effective_resampling(), ResamplingMode::AudiophileSinc);

        // Restore Defaults clears session hints and resets to 1024f.
        ctl.restore_defaults(40_000).unwrap();
        assert_eq!(ctl.current_target_frames(), 1024);
        assert!(ctl.session_hint_for("AirPods Pro").is_none());
    }

    #[test]
    fn audio_buffering_manual_mode_and_wake_jump_and_pause_exclusion() {
        let mut ctl = AdaptiveBufferingController::new(
            BufferingPolicy {
                mode: BufferingMode::Manual,
                manual_frames: 512,
                ..Default::default()
            },
            RouteConstraints::default(),
            "USB DAC",
            1_000,
        );
        assert_eq!(ctl.current_target_frames(), 512);

        // Underruns in Manual mode surface a DiagnosticNotice without altering target.
        let act = ctl.observe(WindowSample {
            now_ms: 6_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        assert!(matches!(act, AdaptationAction::DiagnosticNotice(_)));
        assert_eq!(ctl.current_target_frames(), 512);

        // Switch to Automatic, verify a 300s sleep/wake elapsed jump is clamped and does not
        // falsely fire 120s clean trial reduction, and paused/direct playback never advances it.
        ctl.apply_policy(BufferingPolicy::default(), 7_000).unwrap();
        let _ = ctl.observe(WindowSample {
            now_ms: 12_000,
            elapsed_ms: 2_000,
            active_buffered_playback: true,
            underrun_delta: 4,
            adequate_fill: true,
            ..Default::default()
        });
        assert_eq!(ctl.current_target_frames(), 1536);

        // Paused / direct local playback ticks must not advance clean timer.
        for i in 1..=100 {
            assert_eq!(
                ctl.observe(WindowSample {
                    now_ms: 12_000 + i * 2_000,
                    elapsed_ms: 2_000,
                    active_buffered_playback: false,
                    adequate_fill: true,
                    ..Default::default()
                }),
                AdaptationAction::None
            );
        }
        // Massive single wake jump (300_000 ms elapsed) is clamped to MAX_TICK_ELAPSED_MS.
        assert_eq!(
            ctl.observe(WindowSample {
                now_ms: 500_000,
                elapsed_ms: 300_000,
                active_buffered_playback: true,
                adequate_fill: true,
                ..Default::default()
            }),
            AdaptationAction::None
        );
        assert_eq!(ctl.current_target_frames(), 1536);
    }

    #[test]
    fn audio_buffering_pll_smooth_stepdown_zero_dropped_frames_continuous_sine() {
        let (mut writer, mut reader) = create_servo_ring_buffer(32_768, 1536);
        let ctrl = reader.control();

        let sr = 48_000.0f64;
        let freq = 440.0f64;
        let mut in_pos = 0usize;
        let mut make_sine = |count: usize| -> Vec<[f32; 2]> {
            let mut v = Vec::with_capacity(count);
            for _ in 0..count {
                let s = 0.5 * (2.0 * std::f64::consts::PI * freq * in_pos as f64 / sr).sin() as f32;
                v.push([s, s]);
                in_pos += 1;
            }
            v
        };

        // Prime to 1536 frames.
        let prefill = make_sine(1536);
        assert_eq!(writer.write(&prefill), 1536);

        let block = 256usize;
        let mut out = vec![[0.0f32; 2]; block];

        // Steady state for 10 blocks at 1536f.
        for _ in 0..10 {
            writer.write(&make_sine(block));
            assert_eq!(reader.read(&mut out), block);
        }

        // Trigger automatic PLL smooth reduction: 1536 -> 1024 (NO pending_trim!).
        ctrl.set_target_frames_smooth(1024);

        let mut prev_sample = out[block - 1][0];
        let mut max_step_delta = 0.0f32;
        // Run ~12 seconds of audio (2250 blocks of 256f @ 48 kHz) to verify smooth convergence.
        for _ in 0..2250 {
            writer.write(&make_sine(block));
            let n = reader.read(&mut out);
            assert_eq!(n, block);
            for &[l, _r] in &out {
                let diff = (l - prev_sample).abs();
                if diff > max_step_delta {
                    max_step_delta = diff;
                }
                prev_sample = l;
            }
        }

        let acct = ctrl.frame_accounting();
        assert_eq!(
            acct.dropped_frames, 0,
            "Automatic PLL step-down must drop ZERO frames"
        );
        assert_eq!(
            acct.underrun_events, 0,
            "Automatic PLL step-down must cause ZERO underruns"
        );
        // Max adjacent sample delta of a 440 Hz 0.5-amp sine at 48 kHz is ~0.0288;
        // a dropped-frame splice or click would jump > 0.15.
        assert!(
            max_step_delta < 0.06,
            "Continuous sine must have zero clicks/discontinuities during PLL reduction (max_step_delta={})",
            max_step_delta
        );
        let (avail, target, _) = ctrl.pll_telemetry();
        assert_eq!(target, 1024);
        assert!(
            (avail as isize - 1024).abs() <= 128,
            "PLL should converge ring fill smoothly near 1024f (got {}f)",
            avail
        );
    }
}
