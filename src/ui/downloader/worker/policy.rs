//! Download job lifecycle policy: deduplication, cancellation generations, retries,
//! and lossless peer/failover selection rules.

use crate::harvest::nicotine::NicotineCandidate;
use crate::harvest::slskd::SlskdFileResult;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Token authorizing a single active execution attempt of a download job.
#[derive(Debug, Clone)]
pub struct JobRunToken {
    pub job_id: usize,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
}

impl JobRunToken {
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }
}

/// Typed policy error for download job lifecycle operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobPolicyError {
    DuplicateActiveJob {
        job_id: usize,
        generation: u64,
    },
    RetryBudgetExhausted {
        job_id: usize,
        attempts: u32,
        max_attempts: u32,
    },
}

impl std::fmt::Display for JobPolicyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DuplicateActiveJob { job_id, generation } => write!(
                f,
                "job {} already has an active run (gen {})",
                job_id, generation
            ),
            Self::RetryBudgetExhausted {
                job_id,
                attempts,
                max_attempts,
            } => write!(
                f,
                "job {} exhausted retry budget ({}/{})",
                job_id, attempts, max_attempts
            ),
        }
    }
}

impl std::error::Error for JobPolicyError {}

#[derive(Debug, Clone)]
struct JobSlot {
    generation: u64,
    attempts: u32,
    active_cancel: Option<Arc<AtomicBool>>,
    cancelled_permanently: bool,
}

/// Pure, UI-independent coordinator that prevents duplicate in-flight jobs,
/// tracks cancellation tokens per job, and filters stale worker events.
#[derive(Debug, Clone)]
pub struct DownloadJobPolicy {
    max_attempts: u32,
    slots: HashMap<usize, JobSlot>,
}

impl Default for DownloadJobPolicy {
    fn default() -> Self {
        Self::new(3)
    }
}

impl DownloadJobPolicy {
    pub fn new(max_attempts: u32) -> Self {
        Self {
            max_attempts: max_attempts.max(1),
            slots: HashMap::new(),
        }
    }

    /// Acquires an exclusive run token for `job_id`. Fails if the job already has
    /// an active in-flight run, preventing duplicate concurrent downloads.
    pub fn begin_job(&mut self, job_id: usize) -> Result<JobRunToken, JobPolicyError> {
        let slot = self.slots.entry(job_id).or_insert(JobSlot {
            generation: 0,
            attempts: 0,
            active_cancel: None,
            cancelled_permanently: false,
        });

        if slot.active_cancel.is_some() {
            return Err(JobPolicyError::DuplicateActiveJob {
                job_id,
                generation: slot.generation,
            });
        }

        slot.cancelled_permanently = false;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        slot.attempts = 1;
        let cancel = Arc::new(AtomicBool::new(false));
        slot.active_cancel = Some(cancel.clone());

        Ok(JobRunToken {
            job_id,
            generation: slot.generation,
            cancel,
        })
    }

    /// Cancels any active attempt for `job_id` and invalidates its generation so late
    /// events from that attempt are rejected.
    pub fn cancel_job(&mut self, job_id: usize) -> bool {
        let Some(slot) = self.slots.get_mut(&job_id) else {
            return false;
        };
        if let Some(flag) = slot.active_cancel.take() {
            flag.store(true, Ordering::Release);
        }
        slot.cancelled_permanently = true;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        true
    }

    /// Marks the active attempt for `(job_id, generation)` as finished (success or failure).
    /// Returns `false` if the completion came from a stale generation.
    pub fn finish_attempt(&mut self, job_id: usize, generation: u64) -> bool {
        let Some(slot) = self.slots.get_mut(&job_id) else {
            return false;
        };
        if slot.generation != generation || slot.cancelled_permanently {
            return false;
        }
        slot.active_cancel = None;
        true
    }

    /// Cancels any stale attempt and issues a fresh retry run token if within `max_attempts`.
    pub fn retry_job(&mut self, job_id: usize) -> Result<JobRunToken, JobPolicyError> {
        let slot = self.slots.entry(job_id).or_insert(JobSlot {
            generation: 0,
            attempts: 0,
            active_cancel: None,
            cancelled_permanently: false,
        });
        if slot.attempts >= self.max_attempts {
            return Err(JobPolicyError::RetryBudgetExhausted {
                job_id,
                attempts: slot.attempts,
                max_attempts: self.max_attempts,
            });
        }
        if let Some(old) = slot.active_cancel.take() {
            old.store(true, Ordering::Release);
        }
        slot.cancelled_permanently = false;
        slot.generation = slot.generation.wrapping_add(1).max(1);
        slot.attempts += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        slot.active_cancel = Some(cancel.clone());

        Ok(JobRunToken {
            job_id,
            generation: slot.generation,
            cancel,
        })
    }

    /// Returns `true` strictly if `(job_id, generation)` matches the latest active attempt
    /// and the job has not been cancelled.
    pub fn is_event_current(&self, job_id: usize, generation: u64) -> bool {
        self.slots
            .get(&job_id)
            .map(|slot| !slot.cancelled_permanently && slot.generation == generation)
            .unwrap_or(false)
    }

    pub fn is_job_active(&self, job_id: usize) -> bool {
        self.slots
            .get(&job_id)
            .and_then(|s| s.active_cancel.as_ref())
            .is_some()
    }

    pub fn attempts(&self, job_id: usize) -> u32 {
        self.slots.get(&job_id).map(|s| s.attempts).unwrap_or(0)
    }
}

/// Chooses the fastest/lowest-queue peer offering an equivalent file in multi-peer dispersion.
pub fn select_best_peer_for_track<'a>(
    default_peer: &str,
    track: &'a SlskdFileResult,
    all_peer_files: &'a [SlskdFileResult],
    is_blacklisted: impl Fn(&str) -> bool,
) -> (String, String, u64) {
    let clean_fn = track.filename.replace('\\', "/");
    let leaf = clean_fn
        .rsplit_once('/')
        .map(|(_, l)| l)
        .unwrap_or(&clean_fn);

    let mut best_peer = default_peer.to_string();
    let mut best_file = track.filename.clone();
    let mut best_size = track.size;
    let mut best_speed = track.upload_speed.unwrap_or(0);
    let mut best_queue = track.queue_length;

    for other in all_peer_files {
        if other.username != default_peer && !is_blacklisted(&other.username) {
            let other_clean = other.filename.replace('\\', "/");
            let other_leaf = other_clean
                .rsplit_once('/')
                .map(|(_, l)| l)
                .unwrap_or(&other_clean);
            if other_leaf.eq_ignore_ascii_case(leaf) && other.size.abs_diff(track.size) < 100_000 {
                let other_speed = other.upload_speed.unwrap_or(0);
                if other.queue_length < best_queue
                    || (other.queue_length == best_queue && other_speed > best_speed)
                {
                    best_peer = other.username.clone();
                    best_file = other.filename.clone();
                    best_size = other.size;
                    best_speed = other_speed;
                    best_queue = other.queue_length;
                }
            }
        }
    }

    (best_peer, best_file, best_size)
}

/// Picks the next untried, non-blacklisted candidate for transfer failover.
pub fn select_failover_candidate<'a>(
    candidates: &'a [NicotineCandidate],
    attempted_peers: &[String],
    require_zero_queue: bool,
    is_blacklisted: impl Fn(&str) -> bool,
) -> Option<&'a NicotineCandidate> {
    candidates.iter().find(|c| {
        (!require_zero_queue || c.in_queue == 0)
            && !attempted_peers.contains(&c.username)
            && !is_blacklisted(&c.username)
    })
}
