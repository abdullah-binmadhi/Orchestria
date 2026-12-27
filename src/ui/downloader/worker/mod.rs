//! Background download/search workers split cleanly by responsibility:
//! - [`policy`]: job deduplication, cancellation generations, retry budgets, failover selection
//! - [`transfer`]: atomic staging/commit, Soulseek single/album transfers, direct CDN, deep search
//! - [`verification`]: byte integrity checks, authenticity probing, spectral verdict formatting
//! - [`tagging`]: clean display titles, MusicBrainz enrichment, artwork, lyrics, and audio tags
//! - [`events`]: typed progress reporting and UI state ingestion

pub mod events;
pub mod policy;
pub mod tagging;
pub mod transfer;
pub mod verification;

#[cfg(test)]
mod tests {
    use super::policy::{DownloadJobPolicy, JobPolicyError};
    use super::transfer::atomic_stage_and_commit;
    use super::verification::{verify_downloaded_file_size, FileIntegrityVerdict};
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn policy_prevents_duplicate_jobs_and_rejects_stale_cancelled_events() {
        let mut policy = DownloadJobPolicy::new(3);
        let tok1 = policy.begin_job(42).expect("first start must succeed");
        assert_eq!(tok1.job_id, 42);
        assert!(policy.is_event_current(42, tok1.generation));

        // Duplicate concurrent start for the same job must be rejected.
        let dup = policy.begin_job(42);
        assert_eq!(
            dup.unwrap_err(),
            JobPolicyError::DuplicateActiveJob {
                job_id: 42,
                generation: tok1.generation
            }
        );

        // Cancel invalidates generation and trips the worker's cancel flag.
        assert!(policy.cancel_job(42));
        assert!(tok1.is_cancelled());
        assert!(!policy.is_event_current(42, tok1.generation));
        assert!(!policy.finish_attempt(42, tok1.generation));
    }

    #[test]
    fn policy_retry_cancels_prior_attempt_bumps_generation_and_enforces_budget() {
        let mut policy = DownloadJobPolicy::new(2);
        let t1 = policy.begin_job(7).unwrap();
        assert_eq!(policy.attempts(7), 1);

        // Retrying cancels t1 and produces a newer generation.
        let t2 = policy.retry_job(7).unwrap();
        assert!(t1.is_cancelled());
        assert!(!t2.is_cancelled());
        assert!(t2.generation > t1.generation);
        assert!(!policy.is_event_current(7, t1.generation));
        assert!(policy.is_event_current(7, t2.generation));
        assert_eq!(policy.attempts(7), 2);

        // Third attempt exceeds budget.
        assert_eq!(
            policy.retry_job(7).unwrap_err(),
            JobPolicyError::RetryBudgetExhausted {
                job_id: 7,
                attempts: 2,
                max_attempts: 2,
            }
        );

        // Finishing current attempt releases active lock cleanly.
        assert!(policy.finish_attempt(7, t2.generation));
        assert!(!policy.is_job_active(7));
    }

    #[test]
    fn atomic_stage_and_commit_leaves_no_partial_saves_on_cancel_or_truncation() {
        let dir = std::env::temp_dir().join(format!("orchestria_dl_stage_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let src = dir.join("source.flac");
        let dest = dir.join("final.flac");
        let payload = vec![0xABu8; 8192];
        std::fs::write(&src, &payload).unwrap();

        // 1. Cancelled transfer leaves neither dest nor any .part file.
        let cancelled = AtomicBool::new(true);
        let err =
            atomic_stage_and_commit(&src, &dest, payload.len() as u64, &cancelled, 1).unwrap_err();
        assert!(err.contains("cancelled"));
        assert!(!dest.exists());
        let left_parts: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".part."))
            .collect();
        assert!(left_parts.is_empty(), "must not leave .part files behind");

        // 2. Truncated source (expected 64 KiB, actual 8 KiB) is rejected with zero partial save.
        let active = AtomicBool::new(false);
        let trunc_err = atomic_stage_and_commit(&src, &dest, 65_536, &active, 2).unwrap_err();
        assert!(trunc_err.contains("truncated"));
        assert!(!dest.exists());

        // 3. Valid transfer commits atomically and matches exact bytes.
        let committed =
            atomic_stage_and_commit(&src, &dest, payload.len() as u64, &active, 3).unwrap();
        assert_eq!(committed, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
        assert_eq!(
            verify_downloaded_file_size(&dest, payload.len() as u64).unwrap(),
            FileIntegrityVerdict::Valid {
                actual_bytes: payload.len() as u64
            }
        );

        // Clean up temp dir
        active.store(true, Ordering::Release);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
