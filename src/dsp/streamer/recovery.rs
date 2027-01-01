//! Pure audio stream recovery state machine, stage-classified errors, monotonic clocks,
//! and bounded anonymized diagnostic event log.
//!
//! Guarantees:
//! - Bounded recovery incidents (default: max 3 attempts within 10 seconds).
//! - Generation-scoped liveness validation: an open counts as healthy only after
//!   `callback_seq > 0` for its own `route_generation`.
//! - First actionable backend error is preserved across retries.
//! - Hung OS open calls are quarantined by `(generation, request_id)` so overlapping retries
//!   are never launched and late completions are dropped cleanly.
//! - Explicit `Stop` / `Quit` immediately cancels pending recovery and prevents further retries.
//! - `user_pinned_output` is strictly respected: recovery never silently switches pinned
//!   headphones/DACs onto built-in speakers.
//! - Sleep/wake monotonic jumps grant one brief post-wake grace window instead of falsely
//!   poisoning stall detection or cooldowns.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};

use super::types::{monotonic_ms, CaptureBackendKind};

/// Injectable monotonic clock (milliseconds) for deterministic recovery & buffering tests.
pub trait MonotonicClock: Send + Sync {
    fn now_ms(&self) -> u64;
}

/// Production process-local monotonic clock.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemMonotonicClock;

impl MonotonicClock for SystemMonotonicClock {
    #[inline]
    fn now_ms(&self) -> u64 {
        monotonic_ms()
    }
}

/// Deterministic fake monotonic clock for unit and integration tests.
#[derive(Debug)]
pub struct FakeClock {
    now: AtomicU64,
}

impl FakeClock {
    pub fn new(initial_ms: u64) -> Self {
        Self {
            now: AtomicU64::new(initial_ms.max(1)),
        }
    }

    pub fn advance(&self, delta_ms: u64) -> u64 {
        self.now.fetch_add(delta_ms, Ordering::SeqCst) + delta_ms
    }

    pub fn set(&self, value_ms: u64) {
        self.now.store(value_ms.max(1), Ordering::SeqCst);
    }
}

impl MonotonicClock for FakeClock {
    fn now_ms(&self) -> u64 {
        self.now.load(Ordering::SeqCst)
    }
}

/// Explicit lifecycle stage where an audio failure occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorStage {
    Enumerate,
    Configure,
    Build,
    Play,
    FirstCallback,
    CallbackStall,
    CaptureAttach,
    IpcBind,
    HungOpen,
}

impl ErrorStage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Enumerate => "device enumeration",
            Self::Configure => "stream configuration",
            Self::Build => "stream build",
            Self::Play => "stream start",
            Self::FirstCallback => "first audio callback",
            Self::CallbackStall => "audio callback stall",
            Self::CaptureAttach => "system capture attach",
            Self::IpcBind => "IPC socket bind",
            Self::HungOpen => "hung backend open",
        }
    }
}

/// Typed, stage-classified audio backend error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageError {
    pub stage: ErrorStage,
    pub message: String,
    pub transient: bool,
}

impl StageError {
    pub fn new(stage: ErrorStage, message: impl Into<String>, transient: bool) -> Self {
        Self {
            stage,
            message: message.into(),
            transient,
        }
    }

    pub fn summary(&self) -> String {
        format!("{}: {}", self.stage.label(), self.message)
    }
}

/// Visible engine lifecycle state owned by the recovery state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnginePhase {
    Stopped,
    Opening {
        generation: u64,
        attempt: u8,
    },
    Running,
    Paused,
    Recovering {
        attempt: u8,
        max_attempts: u8,
        deadline_mono_ms: u64,
    },
    Unavailable,
}

impl EnginePhase {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Stopped => "Stopped",
            Self::Opening { .. } => "Opening",
            Self::Running => "Running",
            Self::Paused => "Paused",
            Self::Recovering { .. } => "Recovering",
            Self::Unavailable => "Unavailable",
        }
    }
}

/// System-wide capture subsystem status, tracked independently of physical output playback.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CaptureStatus {
    #[default]
    Inactive,
    Active(CaptureBackendKind),
    FallbackAppOnly(String),
}

/// One bounded, anonymized diagnostic transition record for Details & troubleshooting exports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticEvent {
    pub mono_ms: u64,
    pub generation: u64,
    pub kind: &'static str,
    pub detail: String,
}

/// Fixed-capacity ring of recent diagnostic events (no paths, tokens, or hardware serials).
#[derive(Debug, Clone)]
pub struct DiagnosticEventLog {
    events: VecDeque<DiagnosticEvent>,
    capacity: usize,
}

impl Default for DiagnosticEventLog {
    fn default() -> Self {
        Self::new(32)
    }
}

impl DiagnosticEventLog {
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(4);
        Self {
            events: VecDeque::with_capacity(cap),
            capacity: cap,
        }
    }

    pub fn record(&mut self, mono_ms: u64, generation: u64, kind: &'static str, detail: String) {
        if self.events.len() >= self.capacity {
            self.events.pop_front();
        }
        self.events.push_back(DiagnosticEvent {
            mono_ms,
            generation,
            kind,
            detail: sanitize_diagnostic_detail(&detail),
        });
    }

    pub fn recent(&self) -> Vec<DiagnosticEvent> {
        self.events.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }
}

/// Strips potential user-home paths or excessively long strings from diagnostic lines.
pub fn sanitize_diagnostic_detail(raw: &str) -> String {
    let mut s = raw.trim().replace('\n', " ").replace('\r', "");
    if let Ok(home) = std::env::var("HOME") {
        if !home.is_empty() {
            s = s.replace(&home, "~");
        }
    }
    if let Ok(profile) = std::env::var("USERPROFILE") {
        if !profile.is_empty() {
            s = s.replace(&profile, "~");
        }
    }
    if s.chars().count() > 160 {
        let mut truncated: String = s.chars().take(157).collect();
        truncated.push_str("...");
        truncated
    } else {
        s
    }
}

/// Tunable recovery timing & budget parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecoveryConfig {
    pub max_attempts: u8,
    pub incident_deadline_ms: u64,
    pub first_callback_timeout_ms: u64,
    pub stall_timeout_ms: u64,
    pub wake_gap_threshold_ms: u64,
    pub wake_grace_ms: u64,
    pub hotplug_debounce_ms: u64,
    pub sustained_health_ms: u64,
    pub transient_backoffs_ms: [u64; 2],
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            max_attempts: 3,
            incident_deadline_ms: 10_000,
            first_callback_timeout_ms: 1_500,
            stall_timeout_ms: 2_500,
            wake_gap_threshold_ms: 5_000,
            wake_grace_ms: 2_500,
            hotplug_debounce_ms: 750,
            sustained_health_ms: 5_000,
            transient_backoffs_ms: [400, 1_200],
        }
    }
}

/// Concrete candidate stream-open target produced by the recovery planner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryCandidate {
    pub device_name: Option<String>,
    pub use_default_hw_buffer: bool,
    pub reason: &'static str,
}

/// Pure side-effect instruction returned by [`RecoveryStateMachine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecoveryAction {
    None,
    OpenCandidate {
        generation: u64,
        request_id: u64,
        attempt: u8,
        candidate: RecoveryCandidate,
    },
    FallbackAppOnly {
        reason: String,
    },
    EnterUnavailable {
        error: StageError,
    },
    QuarantineHungOpen {
        generation: u64,
        request_id: u64,
        error: StageError,
    },
}

/// Pure, deterministic state machine governing audio stream opening, liveness verification,
/// bounded retry incidents, hung-open quarantine, hotplug debounce, and sleep/wake grace.
#[derive(Debug, Clone)]
pub struct RecoveryStateMachine {
    pub config: RecoveryConfig,
    phase: EnginePhase,
    want_running: bool,
    generation: u64,
    request_id: u64,
    in_flight_request: Option<(u64, u64)>,
    quarantined_open: Option<(u64, u64)>,
    incident_started_ms: Option<u64>,
    incident_deadline_ms: u64,
    attempts_used: u8,
    next_retry_ms: u64,
    candidate_queue: VecDeque<RecoveryCandidate>,
    attempted_devices: Vec<Option<String>>,
    first_error: Option<StageError>,
    last_error: Option<StageError>,
    requested_device: Option<String>,
    last_working_device: Option<String>,
    active_device: Option<String>,
    user_pinned_output: bool,
    opening_started_ms: u64,
    healthy_since_ms: Option<u64>,
    wake_grace_until_ms: u64,
    last_tick_ms: u64,
    pending_hotplug_return: Option<(String, u64)>,
    capture_status: CaptureStatus,
    pub events: DiagnosticEventLog,
}

impl Default for RecoveryStateMachine {
    fn default() -> Self {
        Self::new(RecoveryConfig::default())
    }
}

impl RecoveryStateMachine {
    pub fn new(config: RecoveryConfig) -> Self {
        Self {
            config,
            phase: EnginePhase::Stopped,
            want_running: false,
            generation: 0,
            request_id: 0,
            in_flight_request: None,
            quarantined_open: None,
            incident_started_ms: None,
            incident_deadline_ms: 0,
            attempts_used: 0,
            next_retry_ms: 0,
            candidate_queue: VecDeque::new(),
            attempted_devices: Vec::new(),
            first_error: None,
            last_error: None,
            requested_device: None,
            last_working_device: None,
            active_device: None,
            user_pinned_output: false,
            opening_started_ms: 0,
            healthy_since_ms: None,
            wake_grace_until_ms: 0,
            last_tick_ms: 0,
            pending_hotplug_return: None,
            capture_status: CaptureStatus::Inactive,
            events: DiagnosticEventLog::default(),
        }
    }

    pub fn phase(&self) -> &EnginePhase {
        &self.phase
    }

    pub fn want_running(&self) -> bool {
        self.want_running
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn request_id(&self) -> u64 {
        self.request_id
    }

    pub fn attempts_used(&self) -> u8 {
        self.attempts_used
    }

    pub fn max_attempts(&self) -> u8 {
        self.config.max_attempts
    }

    pub fn first_error(&self) -> Option<&StageError> {
        self.first_error.as_ref()
    }

    pub fn last_error(&self) -> Option<&StageError> {
        self.last_error.as_ref()
    }

    pub fn actionable_error(&self) -> Option<&StageError> {
        self.first_error.as_ref().or(self.last_error.as_ref())
    }

    pub fn is_quarantined(&self) -> bool {
        self.quarantined_open.is_some()
    }

    pub fn capture_status(&self) -> &CaptureStatus {
        &self.capture_status
    }

    pub fn set_capture_status(&mut self, status: CaptureStatus, now_ms: u64) {
        if self.capture_status != status {
            let detail = match &status {
                CaptureStatus::Inactive => "inactive".to_string(),
                CaptureStatus::Active(kind) => format!("active ({})", kind.label()),
                CaptureStatus::FallbackAppOnly(reason) => format!("app_only_fallback: {}", reason),
            };
            self.events
                .record(now_ms, self.generation, "capture_status", detail);
            self.capture_status = status;
        }
    }

    pub fn last_working_device(&self) -> Option<&str> {
        self.last_working_device.as_deref()
    }

    pub fn remaining_deadline_ms(&self, now_ms: u64) -> u64 {
        match self.phase {
            EnginePhase::Recovering {
                deadline_mono_ms, ..
            } => deadline_mono_ms.saturating_sub(now_ms),
            _ => 0,
        }
    }

    /// Starts a fresh open or user-triggered recovery incident.
    pub fn request_start(
        &mut self,
        now_ms: u64,
        requested_device: Option<String>,
        user_pinned_output: bool,
        available_outputs: &[String],
    ) -> RecoveryAction {
        if self.quarantined_open.is_some() {
            let err = StageError::new(
                ErrorStage::HungOpen,
                "Audio backend open is hung; restart Orchestria or reconnect audio hardware.",
                false,
            );
            self.record_error(err.clone());
            self.phase = EnginePhase::Unavailable;
            return RecoveryAction::EnterUnavailable { error: err };
        }

        self.want_running = true;
        self.requested_device = requested_device;
        self.user_pinned_output = user_pinned_output;
        self.pending_hotplug_return = None;
        self.begin_incident(now_ms, available_outputs, "start")
    }

    /// Explicit user `Recover Audio` trigger: re-arms a fresh bounded incident.
    pub fn request_recover(
        &mut self,
        now_ms: u64,
        requested_device: Option<String>,
        user_pinned_output: bool,
        available_outputs: &[String],
    ) -> RecoveryAction {
        self.events.record(
            now_ms,
            self.generation,
            "user_recover",
            format!(
                "requested={:?} pinned={}",
                requested_device, user_pinned_output
            ),
        );
        self.request_start(
            now_ms,
            requested_device,
            user_pinned_output,
            available_outputs,
        )
    }

    /// Authoritative user `Stop` or `Quit`. Cancels all pending retries immediately.
    pub fn request_stop(&mut self, now_ms: u64) {
        self.want_running = false;
        self.generation = self.generation.saturating_add(1);
        self.in_flight_request = None;
        self.incident_started_ms = None;
        self.incident_deadline_ms = 0;
        self.attempts_used = 0;
        self.next_retry_ms = 0;
        self.candidate_queue.clear();
        self.attempted_devices.clear();
        self.healthy_since_ms = None;
        self.pending_hotplug_return = None;
        self.phase = EnginePhase::Stopped;
        self.events
            .record(now_ms, self.generation, "stop", "explicit stop".to_string());
    }

    /// Records that the backend built and called `play()` on a candidate stream.
    /// Does NOT declare `Running` yet: waits for `callback_seq > 0` for `generation`.
    pub fn on_open_succeeded(
        &mut self,
        now_ms: u64,
        generation: u64,
        request_id: u64,
        actual_device: Option<String>,
    ) -> bool {
        if self.quarantined_open == Some((generation, request_id)) {
            self.quarantined_open = None;
            self.events.record(
                now_ms,
                generation,
                "quarantined_late_open_dropped",
                format!("req={}", request_id),
            );
            return false;
        }
        if !self.want_running || self.in_flight_request != Some((generation, request_id)) {
            self.events.record(
                now_ms,
                generation,
                "stale_open_ignored",
                format!(
                    "req={} expected={:?} want_running={}",
                    request_id, self.in_flight_request, self.want_running
                ),
            );
            return false;
        }
        self.active_device = actual_device.clone();
        self.opening_started_ms = now_ms;
        self.phase = EnginePhase::Opening {
            generation,
            attempt: self.attempts_used,
        };
        self.events.record(
            now_ms,
            generation,
            "stream_play_ok",
            format!(
                "device={} attempt={}/{}",
                actual_device.as_deref().unwrap_or("default"),
                self.attempts_used,
                self.config.max_attempts
            ),
        );
        true
    }

    /// Records an open failure (Enumerate/Configure/Build/Play/HungOpen/IpcBind).
    pub fn on_open_failed(
        &mut self,
        now_ms: u64,
        generation: u64,
        request_id: u64,
        error: StageError,
        available_outputs: &[String],
    ) -> RecoveryAction {
        if self.quarantined_open == Some((generation, request_id)) {
            self.quarantined_open = None;
            self.events.record(
                now_ms,
                generation,
                "quarantined_late_err_dropped",
                error.summary(),
            );
            return RecoveryAction::None;
        }
        if !self.want_running || self.in_flight_request != Some((generation, request_id)) {
            self.events.record(
                now_ms,
                generation,
                "stale_error_ignored",
                format!("req={} {}", request_id, error.summary()),
            );
            return RecoveryAction::None;
        }

        // IPC bind failure alone leaves local playback unaffected.
        if error.stage == ErrorStage::IpcBind {
            self.events
                .record(now_ms, generation, "ipc_bind_failed", error.message);
            return RecoveryAction::None;
        }

        self.record_error(error.clone());
        self.events
            .record(now_ms, generation, "open_failed", error.summary());

        if error.stage == ErrorStage::HungOpen {
            self.quarantined_open = Some((generation, request_id));
            self.in_flight_request = None;
            self.candidate_queue.clear();
            self.phase = EnginePhase::Unavailable;
            return RecoveryAction::QuarantineHungOpen {
                generation,
                request_id,
                error,
            };
        }

        self.in_flight_request = None;
        self.schedule_retry_or_unavailable(now_ms, error.transient, available_outputs)
    }

    /// Handles a system-capture failure without tearing down working physical output.
    pub fn on_capture_failed(&mut self, now_ms: u64, reason: String) -> RecoveryAction {
        self.set_capture_status(CaptureStatus::FallbackAppOnly(reason.clone()), now_ms);
        RecoveryAction::FallbackAppOnly { reason }
    }

    /// Handles an asynchronous backend error callback or device disconnect on the active generation.
    pub fn on_stream_error_signal(
        &mut self,
        now_ms: u64,
        generation: u64,
        error: StageError,
        available_outputs: &[String],
    ) -> RecoveryAction {
        if !self.want_running || generation != self.generation {
            return RecoveryAction::None;
        }
        if self.quarantined_open.is_some() {
            return RecoveryAction::None;
        }
        self.record_error(error.clone());
        self.events
            .record(now_ms, generation, "stream_error", error.summary());
        self.healthy_since_ms = None;
        self.in_flight_request = None;

        if self.incident_started_ms.is_none() {
            self.begin_incident(now_ms, available_outputs, "stream_error")
        } else {
            self.schedule_retry_or_unavailable(now_ms, error.transient, available_outputs)
        }
    }

    /// Notifies the state machine that a desired physical device reappeared on the bus.
    /// Debounced (`hotplug_debounce_ms`) so repeated identical OS notifications cannot spam retries.
    pub fn on_hotplug_device_returned(&mut self, now_ms: u64, device_name: String) {
        if !self.want_running || self.phase != EnginePhase::Unavailable {
            return;
        }
        if self.quarantined_open.is_some() {
            return;
        }
        let matches_desired = self
            .requested_device
            .as_deref()
            .map(|d| d == device_name)
            .unwrap_or(true)
            || self
                .last_working_device
                .as_deref()
                .map(|d| d == device_name)
                .unwrap_or(false);
        if !matches_desired {
            return;
        }
        if let Some((ref existing, _)) = self.pending_hotplug_return {
            if existing == &device_name {
                // Identical repeated OS notification: do not reset debounce or budget.
                return;
            }
        }
        self.pending_hotplug_return = Some((device_name.clone(), now_ms));
        self.events.record(
            now_ms,
            self.generation,
            "hotplug_return_pending",
            format!("device={}", device_name),
        );
    }

    /// Periodic monotonic tick driven by the Audio Control Worker or deterministic test harness.
    ///
    /// `liveness` is `Some((generation, callback_seq, last_mono_ms))` from the active stream's
    /// [`CallbackLiveness`].
    pub fn tick(
        &mut self,
        now_ms: u64,
        liveness: Option<(u64, u64, u64)>,
        is_paused: bool,
        available_outputs: &[String],
    ) -> RecoveryAction {
        // 1. Detect sleep/wake gap cleanly and grant one brief post-wake grace window.
        if self.last_tick_ms > 0
            && now_ms.saturating_sub(self.last_tick_ms) >= self.config.wake_gap_threshold_ms
        {
            let gap = now_ms.saturating_sub(self.last_tick_ms);
            self.wake_grace_until_ms = now_ms.saturating_add(self.config.wake_grace_ms);
            self.events.record(
                now_ms,
                self.generation,
                "wake_gap_detected",
                format!("gap_ms={} grace_ms={}", gap, self.config.wake_grace_ms),
            );
        }
        self.last_tick_ms = now_ms;

        if !self.want_running || self.phase == EnginePhase::Stopped {
            return RecoveryAction::None;
        }
        if self.quarantined_open.is_some() {
            return RecoveryAction::None;
        }

        // 2. Debounced hotplug re-arm when Unavailable.
        if self.phase == EnginePhase::Unavailable {
            if let Some((dev, seen_ms)) = self.pending_hotplug_return.clone() {
                if now_ms.saturating_sub(seen_ms) >= self.config.hotplug_debounce_ms {
                    self.pending_hotplug_return = None;
                    if available_outputs.is_empty() || available_outputs.iter().any(|d| d == &dev) {
                        self.events.record(
                            now_ms,
                            self.generation,
                            "hotplug_rearm",
                            format!("device={}", dev),
                        );
                        return self.begin_incident(now_ms, available_outputs, "hotplug_return");
                    }
                }
            }
            return RecoveryAction::None;
        }

        // 3. Verify Opening -> Running/Paused only after a fresh callback for this generation.
        if let EnginePhase::Opening { generation, .. } = self.phase {
            if let Some((live_gen, seq, _last_cb_ms)) = liveness {
                if live_gen == generation && seq > 0 {
                    self.in_flight_request = None;
                    self.phase = if is_paused {
                        EnginePhase::Paused
                    } else {
                        EnginePhase::Running
                    };
                    self.healthy_since_ms = Some(now_ms);
                    if let Some(ref dev) = self.active_device {
                        self.last_working_device = Some(dev.clone());
                    }
                    self.events.record(
                        now_ms,
                        generation,
                        "first_callback_ok",
                        format!("seq={} paused={}", seq, is_paused),
                    );
                    return RecoveryAction::None;
                }
            }

            if now_ms >= self.wake_grace_until_ms
                && now_ms.saturating_sub(self.opening_started_ms)
                    >= self.config.first_callback_timeout_ms
            {
                let err = StageError::new(
                    ErrorStage::FirstCallback,
                    "Output stream started but produced no audio callbacks.",
                    true,
                );
                self.record_error(err.clone());
                self.events
                    .record(now_ms, generation, "first_callback_timeout", err.summary());
                self.in_flight_request = None;
                return self.schedule_retry_or_unavailable(now_ms, true, available_outputs);
            }
            return RecoveryAction::None;
        }

        // 4. Running / Paused health check & sustained-health budget reset.
        if matches!(self.phase, EnginePhase::Running | EnginePhase::Paused) {
            self.phase = if is_paused {
                EnginePhase::Paused
            } else {
                EnginePhase::Running
            };

            let stalled = if now_ms < self.wake_grace_until_ms {
                false
            } else if let Some((live_gen, seq, last_cb_ms)) = liveness {
                live_gen == self.generation
                    && seq > 0
                    && last_cb_ms > 0
                    && now_ms.saturating_sub(last_cb_ms) > self.config.stall_timeout_ms
            } else {
                false
            };

            if stalled {
                let err = StageError::new(
                    ErrorStage::CallbackStall,
                    "Audio hardware callbacks stopped arriving.",
                    true,
                );
                self.record_error(err.clone());
                self.events
                    .record(now_ms, self.generation, "callback_stall", err.summary());
                self.healthy_since_ms = None;
                return self.begin_incident(now_ms, available_outputs, "callback_stall");
            }

            // Require sustained healthy callbacks before clearing incident history.
            if let Some(since) = self.healthy_since_ms {
                if self.incident_started_ms.is_some()
                    && now_ms.saturating_sub(since) >= self.config.sustained_health_ms
                {
                    self.incident_started_ms = None;
                    self.incident_deadline_ms = 0;
                    self.attempts_used = 0;
                    self.first_error = None;
                    self.last_error = None;
                    self.candidate_queue.clear();
                    self.events.record(
                        now_ms,
                        self.generation,
                        "sustained_health_cleared",
                        format!("sustained_ms={}", self.config.sustained_health_ms),
                    );
                }
            }
            return RecoveryAction::None;
        }

        // 5. Recovering: check deadline and backoff timer.
        if let EnginePhase::Recovering {
            deadline_mono_ms, ..
        } = self.phase
        {
            if now_ms >= deadline_mono_ms {
                return self.enter_unavailable(now_ms, "incident deadline reached");
            }
            if now_ms >= self.next_retry_ms {
                return self.dispatch_next_candidate(now_ms);
            }
        }

        RecoveryAction::None
    }

    fn record_error(&mut self, error: StageError) {
        if self.first_error.is_none() {
            self.first_error = Some(error.clone());
        }
        self.last_error = Some(error);
    }

    fn begin_incident(
        &mut self,
        now_ms: u64,
        available_outputs: &[String],
        trigger: &'static str,
    ) -> RecoveryAction {
        self.incident_started_ms = Some(now_ms);
        self.incident_deadline_ms = now_ms.saturating_add(self.config.incident_deadline_ms);
        self.attempts_used = 0;
        self.next_retry_ms = now_ms;
        self.first_error = None;
        self.last_error = None;
        self.healthy_since_ms = None;
        self.attempted_devices.clear();
        self.build_candidate_queue(available_outputs);
        self.events.record(
            now_ms,
            self.generation,
            "incident_start",
            format!(
                "trigger={} candidates={} deadline_ms={}",
                trigger,
                self.candidate_queue.len(),
                self.config.incident_deadline_ms
            ),
        );
        self.dispatch_next_candidate(now_ms)
    }

    fn build_candidate_queue(&mut self, available_outputs: &[String]) {
        self.candidate_queue.clear();
        let mut seen: Vec<Option<String>> = Vec::new();
        let mut push_unique = |device_name: Option<String>, reason: &'static str| {
            if !seen.contains(&device_name) {
                seen.push(device_name.clone());
                self.candidate_queue.push_back(RecoveryCandidate {
                    device_name,
                    use_default_hw_buffer: true,
                    reason,
                });
            }
        };

        // 1. Requested compatible route (OS-default hardware buffer).
        push_unique(self.requested_device.clone(), "requested_route");

        // 2. Last known working route (if distinct, and allowed if pinned matches or not pinned).
        if let Some(ref last_ok) = self.last_working_device {
            let allowed =
                !self.user_pinned_output || self.requested_device.as_deref() == Some(last_ok);
            if allowed {
                push_unique(Some(last_ok.clone()), "last_working_route");
            }
        }

        // 3. Supported OS-default buffer on an allowed physical output (ONLY when not user-pinned).
        if !self.user_pinned_output {
            for dev in available_outputs {
                push_unique(Some(dev.clone()), "fallback_physical_output");
            }
        }
    }

    fn schedule_retry_or_unavailable(
        &mut self,
        now_ms: u64,
        transient: bool,
        available_outputs: &[String],
    ) -> RecoveryAction {
        if self.attempts_used >= self.config.max_attempts || now_ms >= self.incident_deadline_ms {
            return self.enter_unavailable(now_ms, "retry budget exhausted");
        }

        // If candidate queue is empty but the error is transient (e.g. device busy on a pinned device),
        // retry the requested route with bounded backoff within the remaining budget.
        if self.candidate_queue.is_empty() {
            if transient {
                self.candidate_queue.push_back(RecoveryCandidate {
                    device_name: self.requested_device.clone(),
                    use_default_hw_buffer: true,
                    reason: "transient_retry",
                });
            } else if !self.user_pinned_output {
                for dev in available_outputs {
                    let cand = Some(dev.clone());
                    if !self.attempted_devices.contains(&cand) {
                        self.candidate_queue.push_back(RecoveryCandidate {
                            device_name: cand,
                            use_default_hw_buffer: true,
                            reason: "fallback_physical_output",
                        });
                        break;
                    }
                }
            }
        }

        if self.candidate_queue.is_empty() {
            return self.enter_unavailable(now_ms, "no viable candidates");
        }

        let backoff_idx = (self.attempts_used.saturating_sub(1) as usize)
            .min(self.config.transient_backoffs_ms.len() - 1);
        let backoff = if transient {
            self.config.transient_backoffs_ms[backoff_idx]
        } else {
            100
        };
        let target_retry = now_ms.saturating_add(backoff);
        if target_retry >= self.incident_deadline_ms {
            return self.enter_unavailable(now_ms, "deadline before next backoff");
        }

        self.next_retry_ms = target_retry;
        self.phase = EnginePhase::Recovering {
            attempt: self.attempts_used,
            max_attempts: self.config.max_attempts,
            deadline_mono_ms: self.incident_deadline_ms,
        };
        self.events.record(
            now_ms,
            self.generation,
            "retry_scheduled",
            format!(
                "attempt={}/{} backoff_ms={}",
                self.attempts_used + 1,
                self.config.max_attempts,
                backoff
            ),
        );
        RecoveryAction::None
    }

    fn dispatch_next_candidate(&mut self, now_ms: u64) -> RecoveryAction {
        if self.attempts_used >= self.config.max_attempts || now_ms >= self.incident_deadline_ms {
            return self.enter_unavailable(now_ms, "budget exhausted before dispatch");
        }
        let Some(candidate) = self.candidate_queue.pop_front() else {
            return self.enter_unavailable(now_ms, "candidate queue empty");
        };

        self.attempts_used = self.attempts_used.saturating_add(1);
        self.generation = self.generation.saturating_add(1);
        self.request_id = self.request_id.saturating_add(1);
        self.in_flight_request = Some((self.generation, self.request_id));
        self.opening_started_ms = now_ms;
        if !self.attempted_devices.contains(&candidate.device_name) {
            self.attempted_devices.push(candidate.device_name.clone());
        }
        self.phase = EnginePhase::Opening {
            generation: self.generation,
            attempt: self.attempts_used,
        };
        self.events.record(
            now_ms,
            self.generation,
            "open_candidate",
            format!(
                "attempt={}/{} device={} reason={}",
                self.attempts_used,
                self.config.max_attempts,
                candidate.device_name.as_deref().unwrap_or("default"),
                candidate.reason
            ),
        );
        RecoveryAction::OpenCandidate {
            generation: self.generation,
            request_id: self.request_id,
            attempt: self.attempts_used,
            candidate,
        }
    }

    fn enter_unavailable(&mut self, now_ms: u64, reason: &str) -> RecoveryAction {
        self.in_flight_request = None;
        self.candidate_queue.clear();
        self.phase = EnginePhase::Unavailable;
        let error = self.actionable_error().cloned().unwrap_or_else(|| {
            StageError::new(
                ErrorStage::Enumerate,
                format!("Audio output unavailable ({}).", reason),
                false,
            )
        });
        self.events.record(
            now_ms,
            self.generation,
            "unavailable",
            format!("{} ({})", error.summary(), reason),
        );
        RecoveryAction::EnterUnavailable { error }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::streamer::types::CallbackLiveness;
    use std::sync::Arc;

    #[derive(Debug, Clone)]
    enum ScriptedOpenOutcome {
        SuccessWithCallbacks,
        SuccessSilentNoCallback,
        Fail(StageError),
        Hang,
    }

    /// Deterministic fake backend driving [`RecoveryStateMachine`] with [`FakeClock`].
    struct FakeBackendHarness {
        clock: FakeClock,
        sm: RecoveryStateMachine,
        available_outputs: Vec<String>,
        scripted_opens: VecDeque<ScriptedOpenOutcome>,
        active_liveness: Option<Arc<CallbackLiveness>>,
        is_paused: bool,
        open_calls: Vec<(u64, u64, Option<String>)>,
        teardown_count: usize,
    }

    impl FakeBackendHarness {
        fn new(outputs: &[&str]) -> Self {
            Self {
                clock: FakeClock::new(1_000),
                sm: RecoveryStateMachine::default(),
                available_outputs: outputs.iter().map(|s| s.to_string()).collect(),
                scripted_opens: VecDeque::new(),
                active_liveness: None,
                is_paused: false,
                open_calls: Vec::new(),
                teardown_count: 0,
            }
        }

        fn push_outcome(&mut self, outcome: ScriptedOpenOutcome) {
            self.scripted_opens.push_back(outcome);
        }

        fn execute_action(&mut self, mut action: RecoveryAction) {
            let mut guard = 0;
            while guard < 16 {
                guard += 1;
                match action {
                    RecoveryAction::OpenCandidate {
                        generation,
                        request_id,
                        candidate,
                        ..
                    } => {
                        self.open_calls.push((
                            generation,
                            request_id,
                            candidate.device_name.clone(),
                        ));
                        let outcome = self
                            .scripted_opens
                            .pop_front()
                            .unwrap_or(ScriptedOpenOutcome::SuccessWithCallbacks);
                        let now = self.clock.now_ms();
                        match outcome {
                            ScriptedOpenOutcome::SuccessWithCallbacks => {
                                if self.active_liveness.is_some() {
                                    self.teardown_count += 1;
                                }
                                let liveness = Arc::new(CallbackLiveness::new(generation));
                                if self.sm.on_open_succeeded(
                                    now,
                                    generation,
                                    request_id,
                                    candidate.device_name,
                                ) {
                                    liveness.record_callback(now);
                                    self.active_liveness = Some(liveness);
                                }
                                action = RecoveryAction::None;
                            }
                            ScriptedOpenOutcome::SuccessSilentNoCallback => {
                                let liveness = Arc::new(CallbackLiveness::new(generation));
                                if self.sm.on_open_succeeded(
                                    now,
                                    generation,
                                    request_id,
                                    candidate.device_name,
                                ) {
                                    self.active_liveness = Some(liveness);
                                }
                                action = RecoveryAction::None;
                            }
                            ScriptedOpenOutcome::Fail(err) => {
                                action = self.sm.on_open_failed(
                                    now,
                                    generation,
                                    request_id,
                                    err,
                                    &self.available_outputs,
                                );
                            }
                            ScriptedOpenOutcome::Hang => {
                                action = self.sm.on_open_failed(
                                    now,
                                    generation,
                                    request_id,
                                    StageError::new(
                                        ErrorStage::HungOpen,
                                        "CoreAudio open timed out",
                                        false,
                                    ),
                                    &self.available_outputs,
                                );
                            }
                        }
                    }
                    _ => break,
                }
            }
        }

        fn tick_advance(&mut self, delta_ms: u64, pulse_callback: bool) -> RecoveryAction {
            let now = self.clock.advance(delta_ms);
            if pulse_callback {
                if let Some(ref live) = self.active_liveness {
                    live.record_callback(now);
                }
            }
            let snap = self.active_liveness.as_ref().map(|l| l.snapshot());
            let action = self
                .sm
                .tick(now, snap, self.is_paused, &self.available_outputs);
            self.execute_action(action.clone());
            action
        }
    }

    #[test]
    fn audio_recovery_bounded_budget_prevents_indefinite_reconnecting_loop() {
        // Reproduces the motivating "indefinite Reconnecting audio..." failure path
        // and verifies it terminates cleanly within <=3 attempts and <=10s.
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        for _ in 0..5 {
            h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
                ErrorStage::Play,
                "CoreAudio device did not start",
                true,
            )));
        }

        let start_act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(start_act);
        assert_eq!(h.open_calls.len(), 1);
        assert!(matches!(h.sm.phase(), EnginePhase::Recovering { .. }));

        // Step forward 500ms intervals for 15 seconds.
        for _ in 0..30 {
            h.tick_advance(500, false);
        }

        assert_eq!(h.sm.phase(), &EnginePhase::Unavailable);
        assert_eq!(
            h.open_calls.len(),
            3,
            "Must stop after exactly 3 bounded attempts"
        );
        assert_eq!(
            h.sm.first_error().map(|e| e.stage),
            Some(ErrorStage::Play),
            "First actionable stage error must be preserved"
        );
    }

    #[test]
    fn audio_recovery_preserves_first_error_across_fallback_retries() {
        let mut h = FakeBackendHarness::new(&["USB DAC", "Built-in Speakers"]);
        h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
            ErrorStage::Build,
            "CoreAudio kAudioHardwareBadDeviceError",
            false,
        )));
        h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
            ErrorStage::Play,
            "secondary fallback failed",
            false,
        )));

        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            false,
            &h.available_outputs,
        );
        h.execute_action(act);
        h.tick_advance(150, false);

        assert_eq!(h.sm.phase(), &EnginePhase::Unavailable);
        assert_eq!(h.sm.first_error().unwrap().stage, ErrorStage::Build);
        assert!(h
            .sm
            .first_error()
            .unwrap()
            .message
            .contains("kAudioHardwareBadDeviceError"));
    }

    #[test]
    fn audio_recovery_respects_user_pinned_output() {
        let mut h = FakeBackendHarness::new(&["AirPods Pro", "MacBook Pro Speakers"]);
        h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
            ErrorStage::Enumerate,
            "AirPods Pro disconnected",
            false,
        )));

        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("AirPods Pro".to_string()),
            true, // user pinned!
            &h.available_outputs,
        );
        h.execute_action(act);

        assert_eq!(h.sm.phase(), &EnginePhase::Unavailable);
        assert!(
            h.open_calls
                .iter()
                .all(|(_, _, dev)| dev.as_deref() == Some("AirPods Pro")),
            "Pinned output must never silently fall back to built-in speakers: {:?}",
            h.open_calls
        );
    }

    #[test]
    fn audio_recovery_first_callback_timeout_and_paused_stream_verification() {
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        h.is_paused = true;
        // Attempt 1 opens ok but produces zero callbacks -> FirstCallback timeout!
        h.push_outcome(ScriptedOpenOutcome::SuccessSilentNoCallback);
        // Attempt 2 opens ok and produces callbacks even while paused -> Paused (healthy)!
        h.push_outcome(ScriptedOpenOutcome::SuccessWithCallbacks);

        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(act);
        assert!(matches!(h.sm.phase(), EnginePhase::Opening { .. }));

        // Before 1500ms timeout: still Opening.
        h.tick_advance(1_000, false);
        assert!(matches!(h.sm.phase(), EnginePhase::Opening { .. }));

        // Past 1500ms timeout: schedules retry.
        h.tick_advance(600, false);
        assert!(matches!(h.sm.phase(), EnginePhase::Recovering { .. }));
        assert_eq!(h.sm.first_error().unwrap().stage, ErrorStage::FirstCallback);

        // After 400ms backoff: dispatches attempt 2, which ticks callback while paused.
        h.tick_advance(450, false);
        h.tick_advance(50, false);
        assert_eq!(h.sm.phase(), &EnginePhase::Paused);
        assert_eq!(h.open_calls.len(), 2);
    }

    #[test]
    fn audio_recovery_ignores_stale_generation_and_quarantines_hung_open() {
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        h.push_outcome(ScriptedOpenOutcome::Hang);

        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(act);
        assert!(h.sm.is_quarantined());
        assert_eq!(h.sm.phase(), &EnginePhase::Unavailable);

        // Ticking or requesting start while quarantined must NOT launch overlapping opens.
        let before_opens = h.open_calls.len();
        h.tick_advance(2_000, false);
        let retry_act = h.sm.request_recover(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(retry_act);
        assert_eq!(h.open_calls.len(), before_opens);

        // Late completion from quarantined open is dropped cleanly and lifts quarantine.
        let (hung_gen, hung_req, _) = h.open_calls[0];
        assert!(!h.sm.on_open_succeeded(
            h.clock.now_ms(),
            hung_gen,
            hung_req,
            Some("USB DAC".to_string())
        ));
        assert!(!h.sm.is_quarantined());
    }

    #[test]
    fn audio_recovery_stop_cancels_pending_retries_authoritatively() {
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
            ErrorStage::Play,
            "device busy",
            true,
        )));
        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(act);
        assert!(matches!(h.sm.phase(), EnginePhase::Recovering { .. }));

        // User hits Stop/Quit during retry backoff.
        h.sm.request_stop(h.clock.now_ms());
        assert_eq!(h.sm.phase(), &EnginePhase::Stopped);

        for _ in 0..20 {
            h.tick_advance(500, false);
        }
        assert_eq!(h.sm.phase(), &EnginePhase::Stopped);
        assert_eq!(
            h.open_calls.len(),
            1,
            "Zero automatic retries may run after explicit stop"
        );
    }

    #[test]
    fn audio_recovery_sleep_wake_grace_and_hotplug_debounce() {
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        h.push_outcome(ScriptedOpenOutcome::SuccessWithCallbacks);
        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(act);
        h.tick_advance(50, true);
        assert_eq!(h.sm.phase(), &EnginePhase::Running);

        // Simulate a 60-second macOS laptop sleep jump without callbacks during sleep.
        h.tick_advance(60_000, false);
        assert_eq!(
            h.sm.phase(),
            &EnginePhase::Running,
            "Wake jump must grant post-wake grace instead of immediately triggering stall"
        );

        // Callbacks resume within wake grace -> stays Running with zero extra opens.
        h.tick_advance(500, true);
        assert_eq!(h.sm.phase(), &EnginePhase::Running);
        assert_eq!(h.open_calls.len(), 1);

        // Now force Unavailable and verify 750ms debounced hotplug re-arm.
        h.push_outcome(ScriptedOpenOutcome::Fail(StageError::new(
            ErrorStage::Enumerate,
            "unplugged",
            false,
        )));
        let err_act = h.sm.on_stream_error_signal(
            h.clock.now_ms(),
            h.sm.generation(),
            StageError::new(ErrorStage::Enumerate, "unplugged", false),
            &[],
        );
        h.execute_action(err_act);
        assert_eq!(h.sm.phase(), &EnginePhase::Unavailable);

        // Repeated identical hotplug notifications before 750ms do not trigger early open.
        h.push_outcome(ScriptedOpenOutcome::SuccessWithCallbacks);
        let opens_before = h.open_calls.len();
        h.sm.on_hotplug_device_returned(h.clock.now_ms(), "USB DAC".to_string());
        h.tick_advance(400, false);
        h.sm.on_hotplug_device_returned(h.clock.now_ms(), "USB DAC".to_string());
        assert_eq!(h.open_calls.len(), opens_before);

        // Crossing 750ms debounce re-arms recovery cleanly.
        h.tick_advance(400, false);
        assert_eq!(h.open_calls.len(), opens_before + 1);
        h.tick_advance(50, false);
        assert_eq!(h.sm.phase(), &EnginePhase::Running);
    }

    #[test]
    fn audio_recovery_sustained_health_resets_budget_and_ipc_failure_keeps_local_playback() {
        let mut h = FakeBackendHarness::new(&["USB DAC"]);
        h.push_outcome(ScriptedOpenOutcome::SuccessWithCallbacks);
        let act = h.sm.request_start(
            h.clock.now_ms(),
            Some("USB DAC".to_string()),
            true,
            &h.available_outputs,
        );
        h.execute_action(act);
        h.tick_advance(50, true);
        assert_eq!(h.sm.phase(), &EnginePhase::Running);
        assert_eq!(h.sm.attempts_used(), 1);

        // IPC bind failure alone leaves local playback running.
        let ipc_act = h.sm.on_open_failed(
            h.clock.now_ms(),
            h.sm.generation(),
            h.sm.request_id(),
            StageError::new(ErrorStage::IpcBind, "address in use", false),
            &h.available_outputs,
        );
        assert_eq!(ipc_act, RecoveryAction::None);
        assert_eq!(h.sm.phase(), &EnginePhase::Running);

        // Capture failure transitions capture status to App Only without stopping playback.
        let cap_act =
            h.sm.on_capture_failed(h.clock.now_ms(), "driver not installed".to_string());
        assert!(matches!(cap_act, RecoveryAction::FallbackAppOnly { .. }));
        assert_eq!(h.sm.phase(), &EnginePhase::Running);

        // Sustained healthy callbacks for >= 5s clear incident attempt counter.
        for _ in 0..6 {
            h.tick_advance(1_000, true);
        }
        assert_eq!(h.sm.attempts_used(), 0);
    }
}
