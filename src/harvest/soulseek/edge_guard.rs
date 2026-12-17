//! Rigid 4-Layer Edge-Case Detector, Bounded Auto-Fixer & Redacted Anomaly Journal.
//!
//! Classifies all 14 known Soulseek / Nicotine+ / `slskd` failure modes into typed
//! `SoulseekAnomaly` events, maps each to a bounded `RemediationAction` with strict
//! anti-ban / anti-flapping guardrails, and writes secret-redacted JSONL records to
//! `~/.config/orchestria/soulseek_anomalies.jsonl` for `:slsk-diag`.

use crate::harvest::slskd::{SlskdClient, SlskdTransferFile};
use crate::harvest::soulseek::backend::{SharePolicy, SoulseekBackendKind, SoulseekError};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Maximum anomaly journal file size before automatic rotation (`1 MiB`).
pub const MAX_JOURNAL_BYTES: u64 = 1024 * 1024;

/// Default peer blacklist TTL (`15 minutes`).
pub const PEER_BLACKLIST_TTL: Duration = Duration::from_secs(15 * 60);

/// Default minimum spacing between Soulseek search dispatches (`2.5 seconds`).
pub const SEARCH_PACE_INTERVAL: Duration = Duration::from_millis(2500);

/// Maximum concurrent in-flight Soulseek searches.
pub const MAX_CONCURRENT_SEARCHES: usize = 3;

/// Maximum seconds an `InProgress` transfer can stay at 0 B/s delta before stall remediation.
pub const TRANSFER_STALL_TIMEOUT: Duration = Duration::from_secs(35);

/// Maximum seconds a transfer waits in a deep queue before pivoting if a `Q:0` peer exists.
pub const DEEP_QUEUE_TIMEOUT: Duration = Duration::from_secs(90);

/// Circuit breaker cooldown after promoting `Native -> slskd` (`10 minutes`).
pub const CIRCUIT_BREAKER_COOLDOWN: Duration = Duration::from_secs(10 * 60);

/// Minimum cooldown between managed `slskd` auto-restarts on 401/port conflict (`60 seconds`).
pub const DAEMON_RESTART_COOLDOWN: Duration = Duration::from_secs(60);

/// Max peer failovers per track to prevent unbounded retry loops.
pub const MAX_FAILOVERS_PER_TRACK: usize = 5;

/// All 14 deterministic Soulseek / Nicotine+ / `slskd` edge-case anomaly types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SoulseekAnomaly {
    InvalidCredentials,
    SessionRelogged,
    SearchBurstThrottled,
    LockedFilesOnly,
    EncodingOrPathMismatch,
    PeerRejectedTerminal,
    LeechRejected,
    DeepQueueCongestion,
    TransferStalled,
    MidStreamFakeLossless,
    StrictNatWall,
    NativeProtocolFault,
    DaemonAuthOrPortConflict,
    CorruptOrTruncatedFile,
}

impl SoulseekAnomaly {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidCredentials => "InvalidCredentials",
            Self::SessionRelogged => "SessionRelogged",
            Self::SearchBurstThrottled => "SearchBurstThrottled",
            Self::LockedFilesOnly => "LockedFilesOnly",
            Self::EncodingOrPathMismatch => "EncodingOrPathMismatch",
            Self::PeerRejectedTerminal => "PeerRejectedTerminal",
            Self::LeechRejected => "LeechRejected",
            Self::DeepQueueCongestion => "DeepQueueCongestion",
            Self::TransferStalled => "TransferStalled",
            Self::MidStreamFakeLossless => "MidStreamFakeLossless",
            Self::StrictNatWall => "StrictNatWall",
            Self::NativeProtocolFault => "NativeProtocolFault",
            Self::DaemonAuthOrPortConflict => "DaemonAuthOrPortConflict",
            Self::CorruptOrTruncatedFile => "CorruptOrTruncatedFile",
        }
    }
}

/// Bounded, deterministic remediation action produced by `EdgeCaseRemediator`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemediationAction {
    /// Fail immediately with 0 retries and NO backend fallback (prevents 30-min Soulseek IP ban).
    AbortImmediate { user_message: String },
    /// Halt automatic reconnection; another client took over the Soulseek session.
    HaltReconnect { user_message: String },
    /// Delay search dispatch until the `SearchPacer` token bucket frees up.
    DelaySearch(Duration),
    /// Blacklist the peer (15m TTL) and immediately fail over to the next candidate.
    BlacklistAndFailover {
        peer: String,
        reason: String,
        hint: Option<String>,
    },
    /// Cancel a slow deep-queued transfer and pivot to a faster `Q:0` candidate.
    PivotToFasterPeer {
        peer: String,
        filename: String,
        reason: String,
    },
    /// Attempt a single resume from the existing `.part` byte offset on first stall.
    ResumeTransfer { peer: String, filename: String },
    /// Abort mid-stream fake FLAC, delete `.part`, blacklist peer, and fail over.
    AbortFakeAndFailover {
        peer: String,
        filename: String,
        cutoff_hz: u32,
    },
    /// Cleanly disconnect Native -> 500 ms settle -> silently promote session to `SlskdBackend`.
    PromoteToSlskdFallback { reason: String },
    /// Restart managed `slskd` on a free port with a freshly generated `SLSKD_API_KEY`.
    RestartSlskdOnFreePort { reason: String },
    /// Quarantine corrupt/truncated output file, blacklist peer, and fail over.
    QuarantineAndFailover {
        peer: String,
        filename: String,
        reason: String,
    },
    /// Informational / already handled locally (e.g. locked files stripped).
    NoOp,
}

/// Global token-bucket search pacer enforcing >=2.5s spacing and <=3 concurrent searches.
#[derive(Debug)]
pub struct SearchPacer {
    min_spacing: Duration,
    max_concurrent: usize,
    last_dispatch: Option<Instant>,
    active_ids: Vec<String>,
}

impl Default for SearchPacer {
    fn default() -> Self {
        Self::new(SEARCH_PACE_INTERVAL, MAX_CONCURRENT_SEARCHES)
    }
}

impl SearchPacer {
    pub fn new(min_spacing: Duration, max_concurrent: usize) -> Self {
        Self {
            min_spacing,
            max_concurrent: max_concurrent.max(1),
            last_dispatch: None,
            active_ids: Vec::new(),
        }
    }

    /// Computes how long the caller must wait before dispatching a new search.
    /// Returns `None` if ready immediately; `Some(wait)` if throttled.
    pub fn check_delay(&self, now: Instant) -> Option<Duration> {
        if let Some(last) = self.last_dispatch {
            let elapsed = now.saturating_duration_since(last);
            if elapsed < self.min_spacing {
                return Some(self.min_spacing - elapsed);
            }
        }
        None
    }

    /// Atomically reserves the next dispatch slot under the lock so concurrent callers never burst.
    pub fn reserve_slot(&mut self, now: Instant) -> Option<Duration> {
        let next_allowed = match self.last_dispatch {
            Some(prev) => prev + self.min_spacing,
            None => now,
        };
        if next_allowed > now {
            self.last_dispatch = Some(next_allowed);
            Some(next_allowed.saturating_duration_since(now))
        } else {
            self.last_dispatch = Some(now);
            None
        }
    }

    /// Records a newly dispatched search ID and returns the oldest search ID to evict if
    /// concurrency exceeds `max_concurrent`.
    pub fn record_dispatch(&mut self, search_id: String, now: Instant) -> Option<String> {
        if self.last_dispatch.map(|p| now > p).unwrap_or(true) {
            self.last_dispatch = Some(now);
        }
        self.active_ids.push(search_id);
        if self.active_ids.len() > self.max_concurrent {
            Some(self.active_ids.remove(0))
        } else {
            None
        }
    }

    pub fn record_finish(&mut self, search_id: &str) {
        self.active_ids.retain(|id| id != search_id);
    }

    pub fn active_count(&self) -> usize {
        self.active_ids.len()
    }
}

/// Session-scoped peer blacklist with TTL expiration (`15 minutes`).
#[derive(Debug, Default)]
pub struct PeerBlacklist {
    entries: HashMap<String, (Instant, String)>,
    ttl: Duration,
}

impl PeerBlacklist {
    pub fn new(ttl: Duration) -> Self {
        Self {
            entries: HashMap::new(),
            ttl,
        }
    }

    pub fn blacklist(&mut self, username: &str, reason: impl Into<String>, now: Instant) {
        self.entries
            .insert(username.to_ascii_lowercase(), (now + self.ttl, reason.into()));
    }

    pub fn is_blacklisted(&mut self, username: &str, now: Instant) -> bool {
        let key = username.to_ascii_lowercase();
        match self.entries.get(&key) {
            Some((expires, _)) if *expires > now => true,
            Some(_) => {
                self.entries.remove(&key);
                false
            }
            None => false,
        }
    }

    pub fn reason(&self, username: &str) -> Option<&str> {
        self.entries
            .get(&username.to_ascii_lowercase())
            .map(|(_, r)| r.as_str())
    }

    pub fn active_count(&mut self, now: Instant) -> usize {
        self.entries.retain(|_, (exp, _)| *exp > now);
        self.entries.len()
    }
}

/// Per-transfer stall & deep-queue tracker.
/// Strictly distinguishes `Queued` (0 B/s is normal!) from `InProgress` with 0 byte delta >35s.
#[derive(Debug, Clone)]
struct TransferProgressMark {
    last_bytes: u64,
    last_progress_at: Instant,
    queued_since: Option<Instant>,
    resume_attempts: u8,
}

#[derive(Debug, Default)]
pub struct StallTracker {
    marks: HashMap<(String, String), TransferProgressMark>,
    stall_timeout: Duration,
    deep_queue_timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallObservation {
    Healthy,
    /// First `InProgress` stall (>35s at 0 B/s delta): attempt 1 resume from `.part` offset.
    NeedsResume,
    /// Second `InProgress` stall (resume already tried): blacklist peer & failover.
    ExhaustedFailover,
    /// Stuck in queue >90s (eligible for pivot only if a `Q:0` candidate exists).
    DeepQueueExceeded,
}

impl StallTracker {
    pub fn new(stall_timeout: Duration, deep_queue_timeout: Duration) -> Self {
        Self {
            marks: HashMap::new(),
            stall_timeout,
            deep_queue_timeout,
        }
    }

    /// Classifies transfer state into normalized phase.
    pub fn is_queued_state(state: &str) -> bool {
        let s = state.to_ascii_lowercase();
        s.contains("queued") || s.contains("requested") || s.contains("initializing")
    }

    pub fn is_in_progress_state(state: &str) -> bool {
        let s = state.to_ascii_lowercase();
        s.contains("inprogress") || s.contains("in progress") || s.contains("downloading")
    }

    pub fn is_terminal_state(state: &str) -> bool {
        let s = state.to_ascii_lowercase();
        s.contains("completed")
            || s.contains("errored")
            || s.contains("rejected")
            || s.contains("cancelled")
            || s.contains("aborted")
            || s.contains("timedout")
            || s.contains("failed")
    }

    /// Updates tracking for `transfer` at `now` and returns whether it is stalled or deep-queued.
    pub fn observe(
        &mut self,
        transfer: &SlskdTransferFile,
        has_q0_alternative: bool,
        now: Instant,
    ) -> StallObservation {
        let key = (transfer.username.clone(), transfer.filename.clone());

        if Self::is_terminal_state(&transfer.state) {
            self.marks.remove(&key);
            return StallObservation::Healthy;
        }

        let entry = self.marks.entry(key).or_insert_with(|| TransferProgressMark {
            last_bytes: transfer.bytes_transferred,
            last_progress_at: now,
            queued_since: if Self::is_queued_state(&transfer.state) {
                Some(now)
            } else {
                None
            },
            resume_attempts: 0,
        });

        // Queued transfers MUST NEVER trigger `TransferStalled` (0 B/s is normal while waiting).
        if Self::is_queued_state(&transfer.state) {
            let qs = *entry.queued_since.get_or_insert(now);
            entry.last_progress_at = now; // Reset stall clock while queued
            if has_q0_alternative && now.saturating_duration_since(qs) >= self.deep_queue_timeout {
                return StallObservation::DeepQueueExceeded;
            }
            return StallObservation::Healthy;
        }

        // Transitioned out of queue into active transfer.
        entry.queued_since = None;

        if transfer.bytes_transferred > entry.last_bytes {
            entry.last_bytes = transfer.bytes_transferred;
            entry.last_progress_at = now;
            return StallObservation::Healthy;
        }

        if Self::is_in_progress_state(&transfer.state)
            && now.saturating_duration_since(entry.last_progress_at) >= self.stall_timeout
        {
            if entry.resume_attempts == 0 {
                entry.resume_attempts = 1;
                entry.last_progress_at = now;
                return StallObservation::NeedsResume;
            } else {
                return StallObservation::ExhaustedFailover;
            }
        }

        StallObservation::Healthy
    }

    pub fn clear(&mut self, username: &str, filename: &str) {
        self.marks
            .remove(&(username.to_string(), filename.to_string()));
    }
}

/// Sliding NAT & transport health window + Native circuit breaker (10-minute cooldown).
#[derive(Debug)]
pub struct NatHealthWindow {
    consecutive_empty_searches: u32,
    consecutive_peer_timeouts: u32,
    consecutive_protocol_faults: u32,
    circuit_open_until: Option<Instant>,
    last_daemon_restart: Option<Instant>,
    cooldown: Duration,
}

impl Default for NatHealthWindow {
    fn default() -> Self {
        Self::new(CIRCUIT_BREAKER_COOLDOWN)
    }
}

impl NatHealthWindow {
    pub fn new(cooldown: Duration) -> Self {
        Self {
            consecutive_empty_searches: 0,
            consecutive_peer_timeouts: 0,
            consecutive_protocol_faults: 0,
            circuit_open_until: None,
            last_daemon_restart: None,
            cooldown,
        }
    }

    pub fn is_native_circuit_open(&self, now: Instant) -> bool {
        self.circuit_open_until.map(|until| now < until).unwrap_or(false)
    }

    pub fn open_native_circuit(&mut self, now: Instant) {
        self.circuit_open_until = Some(now + self.cooldown);
        self.consecutive_empty_searches = 0;
        self.consecutive_peer_timeouts = 0;
        self.consecutive_protocol_faults = 0;
    }

    pub fn reset_circuit(&mut self) {
        self.circuit_open_until = None;
        self.consecutive_empty_searches = 0;
        self.consecutive_peer_timeouts = 0;
        self.consecutive_protocol_faults = 0;
    }

    /// Records the number of results returned by a completed search.
    /// Returns `Some(SoulseekAnomaly::StrictNatWall)` on >= 2 consecutive 0-result searches.
    pub fn record_search_outcome(&mut self, result_count: usize, now: Instant) -> Option<SoulseekAnomaly> {
        if result_count > 0 {
            self.consecutive_empty_searches = 0;
            return None;
        }
        self.consecutive_empty_searches += 1;
        if self.consecutive_empty_searches >= 2 && !self.is_native_circuit_open(now) {
            Some(SoulseekAnomaly::StrictNatWall)
        } else {
            None
        }
    }

    /// Records a peer connect outcome. Returns `StrictNatWall` on >= 4 consecutive timeouts.
    pub fn record_peer_connect_outcome(&mut self, timed_out: bool, now: Instant) -> Option<SoulseekAnomaly> {
        if !timed_out {
            self.consecutive_peer_timeouts = 0;
            return None;
        }
        self.consecutive_peer_timeouts += 1;
        if self.consecutive_peer_timeouts >= 4 && !self.is_native_circuit_open(now) {
            Some(SoulseekAnomaly::StrictNatWall)
        } else {
            None
        }
    }

    /// Records a Native protocol/transport error. Opens fallback after 3 consecutive faults.
    pub fn record_protocol_fault(&mut self, now: Instant) -> Option<SoulseekAnomaly> {
        self.consecutive_protocol_faults += 1;
        if self.consecutive_protocol_faults >= 3 && !self.is_native_circuit_open(now) {
            Some(SoulseekAnomaly::NativeProtocolFault)
        } else {
            None
        }
    }

    pub fn record_protocol_success(&mut self) {
        self.consecutive_protocol_faults = 0;
    }

    /// Enforces max 1 managed `slskd` auto-restart per 60s.
    pub fn allow_daemon_restart(&mut self, now: Instant) -> bool {
        if let Some(last) = self.last_daemon_restart {
            if now.saturating_duration_since(last) < DAEMON_RESTART_COOLDOWN {
                return false;
            }
        }
        self.last_daemon_restart = Some(now);
        true
    }
}

/// One secret-redacted JSONL record stored in `soulseek_anomalies.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnomalyRecord {
    pub ts_unix: u64,
    pub backend: SoulseekBackendKind,
    pub anomaly: SoulseekAnomaly,
    pub action: String,
    pub detail: String,
}

/// Secret-redacting, auto-rotating JSONL anomaly journal.
#[derive(Debug)]
pub struct AnomalyJournal {
    path: PathBuf,
    max_bytes: u64,
    counts: HashMap<SoulseekAnomaly, u64>,
    recent: VecDeque<AnomalyRecord>,
}

impl Default for AnomalyJournal {
    fn default() -> Self {
        Self::new(
            SlskdClient::config_dir().join("soulseek_anomalies.jsonl"),
            MAX_JOURNAL_BYTES,
        )
    }
}

impl AnomalyJournal {
    pub fn new(path: PathBuf, max_bytes: u64) -> Self {
        Self {
            path,
            max_bytes: max_bytes.max(1024),
            counts: HashMap::new(),
            recent: VecDeque::with_capacity(64),
        }
    }

    /// Redacts passwords, API keys, and tokens from free-form text before persisting.
    pub fn redact_secrets(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        let mut redact_next_token = false;
        for token in input.split_inclusive(|c: char| c.is_whitespace() || c == ',' || c == ';') {
            let trailing = token
                .chars()
                .last()
                .filter(|c| c.is_whitespace() || *c == ',' || *c == ';');
            if redact_next_token {
                redact_next_token = false;
                out.push_str("[REDACTED]");
                if let Some(t) = trailing {
                    out.push(t);
                }
                continue;
            }
            let lower = token.to_ascii_lowercase();
            let sensitive_key = [
                "password=",
                "passw=",
                "pass=",
                "api_key=",
                "x-api-key=",
                "token=",
                "secret=",
                "password\":",
                "passw\":",
                "api_key\":",
                "x-api-key\":",
                "token\":",
                "secret\":",
                "password:",
                "passw:",
                "api_key:",
                "x-api-key:",
                "token:",
                "secret:",
            ]
            .iter()
            .find(|k| lower.contains(*k));
            if let Some(key) = sensitive_key {
                if let Some(idx) = lower.find(key) {
                    let prefix_end = idx + key.len();
                    let rest_trimmed = token[prefix_end..]
                        .trim_matches(|c: char| c.is_whitespace() || c == ',' || c == ';');
                    out.push_str(&token[..prefix_end]);
                    if rest_trimmed.is_empty() {
                        // Value is in the next whitespace-delimited token (e.g. `"password": "secret"` or `X-API-KEY: abc`)
                        redact_next_token = true;
                        if let Some(t) = trailing {
                            out.push(t);
                        }
                    } else {
                        out.push_str("[REDACTED]");
                        if let Some(t) = trailing {
                            out.push(t);
                        }
                    }
                    continue;
                }
            }
            // Also redact any >=32-hex key (bare token or after `=` / `:`, e.g. `bare=<64hex>`).
            if let Some((prefix, val)) = token.split_once('=').or_else(|| token.split_once(':')) {
                let val_trimmed = val.trim_matches(|c: char| !c.is_ascii_alphanumeric());
                if val_trimmed.len() >= 32 && val_trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
                    let sep = if token.contains('=') { '=' } else { ':' };
                    out.push_str(prefix);
                    out.push(sep);
                    out.push_str(&val.replace(val_trimmed, "[REDACTED_KEY]"));
                    continue;
                }
            }
            let stripped = token.trim_matches(|c: char| !c.is_ascii_alphanumeric());
            if stripped.len() >= 32 && stripped.chars().all(|c| c.is_ascii_hexdigit()) {
                out.push_str(&token.replace(stripped, "[REDACTED_KEY]"));
            } else {
                out.push_str(token);
            }
        }
        out
    }

    pub fn record(
        &mut self,
        backend: SoulseekBackendKind,
        anomaly: SoulseekAnomaly,
        action: impl Into<String>,
        detail: impl Into<String>,
    ) {
        let ts_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();

        let rec = AnomalyRecord {
            ts_unix,
            backend,
            anomaly,
            action: Self::redact_secrets(&action.into()),
            detail: Self::redact_secrets(&detail.into()),
        };

        *self.counts.entry(anomaly).or_insert(0) += 1;
        if self.recent.len() >= 50 {
            self.recent.pop_front();
        }
        self.recent.push_back(rec.clone());

        self.append_to_disk(&rec);
    }

    fn append_to_disk(&self, rec: &AnomalyRecord) {
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Rotate if file exceeds `max_bytes`.
        if let Ok(meta) = std::fs::metadata(&self.path) {
            if meta.len() >= self.max_bytes {
                let rotated = PathBuf::from(format!("{}.1", self.path.display()));
                let _ = std::fs::rename(&self.path, rotated);
            }
        }
        if let Ok(line) = serde_json::to_string(rec) {
            if let Ok(mut f) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)
            {
                let _ = writeln!(f, "{}", line);
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn total_count(&self) -> u64 {
        self.counts.values().sum()
    }

    pub fn count_of(&self, anomaly: SoulseekAnomaly) -> u64 {
        self.counts.get(&anomaly).copied().unwrap_or(0)
    }

    pub fn recent(&self) -> &VecDeque<AnomalyRecord> {
        &self.recent
    }

    pub fn summary_line(&self, active_backend: SoulseekBackendKind, share_policy: &SharePolicy) -> String {
        let total = self.total_count();
        let fakes = self.count_of(SoulseekAnomaly::MidStreamFakeLossless);
        let stalls = self.count_of(SoulseekAnomaly::TransferStalled);
        let rejects = self.count_of(SoulseekAnomaly::PeerRejectedTerminal)
            + self.count_of(SoulseekAnomaly::LeechRejected);
        let fallbacks = self.count_of(SoulseekAnomaly::StrictNatWall)
            + self.count_of(SoulseekAnomaly::NativeProtocolFault);
        let last = self
            .recent
            .back()
            .map(|r| format!("{} -> {}", r.anomaly.as_str(), r.action))
            .unwrap_or_else(|| "none".to_string());
        format!(
            "SLSK-DIAG | Engine: {} | Sharing: {} | Anomalies: {} (Fakes: {}, Stalls: {}, PeerRejects: {}, Fallbacks: {}) | Last: {}",
            active_backend,
            share_policy.ui_label(),
            total,
            fakes,
            stalls,
            rejects,
            fallbacks,
            last
        )
    }
}

/// Pure classifier mapping raw peer rejection strings to either `LeechRejected` or `PeerRejectedTerminal`.
pub fn classify_peer_rejection(reason: &str) -> SoulseekAnomaly {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("share")
        || lower.contains("leech")
        || lower.contains("0 files")
        || lower.contains("no shared")
        || lower.contains("not sharing")
    {
        SoulseekAnomaly::LeechRejected
    } else {
        SoulseekAnomaly::PeerRejectedTerminal
    }
}

/// Pure classifier mapping a `SoulseekError` into an optional `SoulseekAnomaly`.
pub fn classify_error(err: &SoulseekError) -> Option<SoulseekAnomaly> {
    match err {
        SoulseekError::InvalidCredentials(_) => Some(SoulseekAnomaly::InvalidCredentials),
        SoulseekError::SessionRelogged(_) => Some(SoulseekAnomaly::SessionRelogged),
        SoulseekError::ProtocolFault(_) | SoulseekError::Timeout(_) => {
            Some(SoulseekAnomaly::NativeProtocolFault)
        }
        SoulseekError::DaemonError { status, message } => {
            let lower = message.to_ascii_lowercase();
            if matches!(status, Some(401) | Some(403))
                || lower.contains("401")
                || lower.contains("unauthorized")
                || lower.contains("address already in use")
            {
                Some(SoulseekAnomaly::DaemonAuthOrPortConflict)
            } else {
                None
            }
        }
        SoulseekError::PeerRejected { reason, .. } => Some(classify_peer_rejection(reason)),
        _ => None,
    }
}

/// Sanitizes a Soulseek remote path ONLY for human display, leaving the protocol `raw_filename` untouched.
pub fn display_filename(raw_filename: &str) -> String {
    raw_filename
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(raw_filename)
        .chars()
        .filter(|c| !c.is_control())
        .collect()
}

/// Unified thread-safe Edge-Case Guard coordinating all 4 layers (Detector, Remediator,
/// Blacklist/Pacer/Stall/Circuit state, and Redacted Journal).
pub struct EdgeGuard {
    pub pacer: Mutex<SearchPacer>,
    pub blacklist: Mutex<PeerBlacklist>,
    pub stalls: Mutex<StallTracker>,
    pub nat_health: Mutex<NatHealthWindow>,
    pub journal: Mutex<AnomalyJournal>,
}

impl Default for EdgeGuard {
    fn default() -> Self {
        Self::new(AnomalyJournal::default())
    }
}

impl EdgeGuard {
    pub fn new(journal: AnomalyJournal) -> Self {
        Self {
            pacer: Mutex::new(SearchPacer::default()),
            blacklist: Mutex::new(PeerBlacklist::new(PEER_BLACKLIST_TTL)),
            stalls: Mutex::new(StallTracker::new(
                TRANSFER_STALL_TIMEOUT,
                DEEP_QUEUE_TIMEOUT,
            )),
            nat_health: Mutex::new(NatHealthWindow::default()),
            journal: Mutex::new(journal),
        }
    }

    /// Evaluates a login error under the strict anti-ban & single-session guardrails.
    pub fn remediate_login_error(
        &self,
        backend: SoulseekBackendKind,
        err: &SoulseekError,
    ) -> RemediationAction {
        match err {
            SoulseekError::InvalidCredentials(msg) => {
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::InvalidCredentials,
                        "AbortImmediate(0 retries, no fallback)",
                        msg.clone(),
                    );
                }
                RemediationAction::AbortImmediate {
                    user_message: msg.clone(),
                }
            }
            SoulseekError::SessionRelogged(msg) => {
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::SessionRelogged,
                        "HaltReconnect",
                        msg.clone(),
                    );
                }
                RemediationAction::HaltReconnect {
                    user_message: format!("Signed in elsewhere ({})", msg),
                }
            }
            SoulseekError::DaemonError { status, message }
                if matches!(status, Some(401) | Some(403))
                    || message.to_ascii_lowercase().contains("401")
                    || message.to_ascii_lowercase().contains("address already in use") =>
            {
                let allow = self
                    .nat_health
                    .lock()
                    .map(|mut n| n.allow_daemon_restart(Instant::now()))
                    .unwrap_or(false);
                if allow {
                    if let Ok(mut j) = self.journal.lock() {
                        j.record(
                            backend,
                            SoulseekAnomaly::DaemonAuthOrPortConflict,
                            "RestartSlskdOnFreePort",
                            message.clone(),
                        );
                    }
                    RemediationAction::RestartSlskdOnFreePort {
                        reason: message.clone(),
                    }
                } else {
                    RemediationAction::AbortImmediate {
                        user_message: message.clone(),
                    }
                }
            }
            other if backend == SoulseekBackendKind::Native && other.is_transport_or_protocol_fault() => {
                if let Ok(mut n) = self.nat_health.lock() {
                    n.open_native_circuit(Instant::now());
                }
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::NativeProtocolFault,
                        "PromoteToSlskdFallback",
                        other.message(),
                    );
                }
                RemediationAction::PromoteToSlskdFallback {
                    reason: other.message().to_string(),
                }
            }
            other => RemediationAction::AbortImmediate {
                user_message: other.to_string(),
            },
        }
    }

    /// Evaluates a peer rejection (`File not shared`, `Banned`, `Leech`, or `MidStreamFakeLossless`).
    pub fn remediate_peer_rejection(
        &self,
        backend: SoulseekBackendKind,
        peer: &str,
        reason: &str,
        share_policy: &SharePolicy,
    ) -> RemediationAction {
        let now = Instant::now();
        let lower = reason.to_ascii_lowercase();

        if lower.contains("fake lossless") || lower.contains("mid-stream fake") {
            if let Ok(mut bl) = self.blacklist.lock() {
                bl.blacklist(peer, reason, now);
            }
            if let Ok(mut j) = self.journal.lock() {
                j.record(
                    backend,
                    SoulseekAnomaly::MidStreamFakeLossless,
                    "AbortFakeAndFailover",
                    format!("peer={} reason={}", peer, reason),
                );
            }
            return RemediationAction::BlacklistAndFailover {
                peer: peer.to_string(),
                reason: reason.to_string(),
                hint: None,
            };
        }

        let anomaly = classify_peer_rejection(reason);
        if let Ok(mut bl) = self.blacklist.lock() {
            bl.blacklist(peer, reason, now);
        }
        let hint = if anomaly == SoulseekAnomaly::LeechRejected && !share_policy.is_polite() {
            Some("Tip: Press [A] -> [S] to enable Polite Sharing for more FLAC peers".to_string())
        } else {
            None
        };
        if let Ok(mut j) = self.journal.lock() {
            j.record(
                backend,
                anomaly,
                "BlacklistAndFailover(15m)",
                format!("peer={} reason={}", peer, reason),
            );
        }
        RemediationAction::BlacklistAndFailover {
            peer: peer.to_string(),
            reason: reason.to_string(),
            hint,
        }
    }

    /// Evaluates a transfer poll snapshot for stalls, deep queues, or peer rejections.
    pub fn inspect_transfer(
        &self,
        backend: SoulseekBackendKind,
        transfer: &SlskdTransferFile,
        has_q0_alternative: bool,
        share_policy: &SharePolicy,
    ) -> RemediationAction {
        let lower_state = transfer.state.to_ascii_lowercase();

        if lower_state.contains("fake lossless") {
            return self.remediate_peer_rejection(
                backend,
                &transfer.username,
                &transfer.state,
                share_policy,
            );
        }

        if lower_state.contains("rejected")
            || lower_state.contains("banned")
            || lower_state.contains("not shared")
            || lower_state.contains("denied")
        {
            return self.remediate_peer_rejection(
                backend,
                &transfer.username,
                &transfer.state,
                share_policy,
            );
        }

        if lower_state.contains("succeeded") || transfer.bytes_transferred > 0 {
            if let Ok(mut nat) = self.nat_health.lock() {
                nat.record_peer_connect_outcome(false, Instant::now());
            }
        }

        if lower_state.contains("timedout") || lower_state.contains("timed out") {
            let now = Instant::now();
            let already_counted = self.is_peer_blacklisted(&transfer.username);
            if !already_counted {
                if let Ok(mut nat) = self.nat_health.lock() {
                    if let Some(SoulseekAnomaly::StrictNatWall) =
                        nat.record_peer_connect_outcome(true, now)
                    {
                        if backend == SoulseekBackendKind::Native {
                            nat.open_native_circuit(now);
                            if let Ok(mut j) = self.journal.lock() {
                                j.record(
                                    backend,
                                    SoulseekAnomaly::StrictNatWall,
                                    "PromoteToSlskdFallback",
                                    "4 consecutive peer connect timeouts",
                                );
                            }
                            return RemediationAction::PromoteToSlskdFallback {
                                reason: "Repeated peer connect timeouts (Strict NAT)".to_string(),
                            };
                        }
                    }
                }
            }
            return self.remediate_peer_rejection(
                backend,
                &transfer.username,
                "Peer connect timed out",
                share_policy,
            );
        }

        let obs = self
            .stalls
            .lock()
            .map(|mut s| s.observe(transfer, has_q0_alternative, Instant::now()))
            .unwrap_or(StallObservation::Healthy);

        match obs {
            StallObservation::Healthy => RemediationAction::NoOp,
            StallObservation::NeedsResume => {
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::TransferStalled,
                        "ResumeTransfer(attempt 1/1)",
                        format!("peer={} bytes={}", transfer.username, transfer.bytes_transferred),
                    );
                }
                RemediationAction::ResumeTransfer {
                    peer: transfer.username.clone(),
                    filename: transfer.filename.clone(),
                }
            }
            StallObservation::ExhaustedFailover => {
                if let Ok(mut bl) = self.blacklist.lock() {
                    bl.blacklist(&transfer.username, "Transfer stalled twice", Instant::now());
                }
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::TransferStalled,
                        "BlacklistAndFailover(2nd stall)",
                        format!("peer={} bytes={}", transfer.username, transfer.bytes_transferred),
                    );
                }
                RemediationAction::BlacklistAndFailover {
                    peer: transfer.username.clone(),
                    reason: "Transfer stalled twice at 0 B/s".to_string(),
                    hint: None,
                }
            }
            StallObservation::DeepQueueExceeded => {
                if let Ok(mut j) = self.journal.lock() {
                    j.record(
                        backend,
                        SoulseekAnomaly::DeepQueueCongestion,
                        "PivotToFasterPeer(Q:0 available)",
                        format!("peer={} file={}", transfer.username, display_filename(&transfer.filename)),
                    );
                }
                RemediationAction::PivotToFasterPeer {
                    peer: transfer.username.clone(),
                    filename: transfer.filename.clone(),
                    reason: "Queued >90s while Q:0 peer is available".to_string(),
                }
            }
        }
    }

    pub fn is_peer_blacklisted(&self, username: &str) -> bool {
        self.blacklist
            .lock()
            .map(|mut b| b.is_blacklisted(username, Instant::now()))
            .unwrap_or(false)
    }

    pub fn blacklist_peer(&self, username: &str, reason: &str) {
        if let Ok(mut b) = self.blacklist.lock() {
            b.blacklist(username, reason, Instant::now());
        }
    }

    pub fn record_anomaly(
        &self,
        backend: SoulseekBackendKind,
        anomaly: SoulseekAnomaly,
        action: impl Into<String>,
        detail: impl Into<String>,
    ) {
        if let Ok(mut j) = self.journal.lock() {
            j.record(backend, anomaly, action, detail);
        }
    }

    pub fn diagnostic_summary(
        &self,
        active_backend: SoulseekBackendKind,
        share_policy: &SharePolicy,
    ) -> String {
        self.journal
            .lock()
            .map(|j| j.summary_line(active_backend, share_policy))
            .unwrap_or_else(|_| format!("SLSK-DIAG | Engine: {}", active_backend))
    }
}
