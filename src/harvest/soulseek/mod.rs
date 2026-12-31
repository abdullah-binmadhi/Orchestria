//! Unified Hybrid Soulseek Engine (`NativeSoulseekBackend` primary + `SlskdBackend` silent fallback)
//! with 4-layer Rigid Edge-Case Detection, Auto-Fixer, and Redacted Anomaly Journal.

pub mod backend;
#[cfg(unix)]
pub mod background;
pub mod edge_guard;
pub mod native;
pub mod orchestrator;
pub(crate) mod port_test;
pub mod slskd_backend;

pub use backend::{
    EnginePreference, SharePolicy, ShareSettings, SharingSnapshot, SoulseekBackend,
    SoulseekBackendKind, SoulseekError,
};
pub use edge_guard::{
    AnomalyJournal, AnomalyRecord, EdgeGuard, PeerBlacklist, RemediationAction, SearchPacer,
    SoulseekAnomaly, StallObservation, StallTracker,
};
pub use native::NativeSoulseekBackend;
pub use orchestrator::SoulseekOrchestrator;
pub use slskd_backend::SlskdBackend;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harvest::slskd::{
        SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
    };
    use crate::harvest::soulseek::backend::{BoxFuture, ProgressCallback};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    /// Configurable mock backend for deterministic fault-injection chaos tests.
    struct MockSoulseekBackend {
        kind: SoulseekBackendKind,
        online: AtomicBool,
        connect_calls: AtomicUsize,
        disconnect_calls: AtomicUsize,
        connect_result: Mutex<Result<(), SoulseekError>>,
        health_result: Mutex<Result<SlskdServerStatus, SoulseekError>>,
        policy_result: Mutex<Result<(), SoulseekError>>,
        search_results: Mutex<Vec<SlskdFileResult>>,
        transfers: Mutex<Vec<SlskdTransferFile>>,
        queued_filenames: Mutex<Vec<(String, String)>>,
        event_log: Arc<Mutex<Vec<String>>>,
    }

    impl MockSoulseekBackend {
        fn new(kind: SoulseekBackendKind, event_log: Arc<Mutex<Vec<String>>>) -> Arc<Self> {
            Arc::new(Self {
                kind,
                online: AtomicBool::new(false),
                connect_calls: AtomicUsize::new(0),
                disconnect_calls: AtomicUsize::new(0),
                connect_result: Mutex::new(Ok(())),
                health_result: Mutex::new(Ok(SlskdServerStatus {
                    address: Some("server.slsknet.org".into()),
                    ip_end_point: None,
                    state: Some("Connected, LoggedIn".into()),
                    is_connected: true,
                    is_connecting: false,
                    is_logged_in: true,
                    is_logging_in: false,
                })),
                policy_result: Mutex::new(Ok(())),
                search_results: Mutex::new(Vec::new()),
                transfers: Mutex::new(Vec::new()),
                queued_filenames: Mutex::new(Vec::new()),
                event_log,
            })
        }

        fn set_connect_result(&self, res: Result<(), SoulseekError>) {
            *self.connect_result.lock().unwrap() = res;
        }

        fn set_health_result(&self, res: Result<SlskdServerStatus, SoulseekError>) {
            *self.health_result.lock().unwrap() = res;
        }
    }

    impl SoulseekBackend for MockSoulseekBackend {
        fn kind(&self) -> SoulseekBackendKind {
            self.kind
        }

        fn connect_and_verify<'a>(
            &'a self,
            _username: &'a str,
            _password: &'a str,
            _share_policy: SharePolicy,
            _on_progress: ProgressCallback,
        ) -> BoxFuture<'a, Result<(), SoulseekError>> {
            Box::pin(async move {
                self.connect_calls.fetch_add(1, Ordering::SeqCst);
                self.event_log
                    .lock()
                    .unwrap()
                    .push(format!("{}:connect", self.kind));
                let res = self.connect_result.lock().unwrap().clone();
                if res.is_ok() {
                    self.online.store(true, Ordering::SeqCst);
                }
                res
            })
        }

        fn disconnect<'a>(&'a self) -> BoxFuture<'a, ()> {
            Box::pin(async move {
                self.disconnect_calls.fetch_add(1, Ordering::SeqCst);
                self.online.store(false, Ordering::SeqCst);
                self.event_log
                    .lock()
                    .unwrap()
                    .push(format!("{}:disconnect", self.kind));
            })
        }

        fn is_online(&self) -> bool {
            self.online.load(Ordering::SeqCst)
        }

        fn check_server_health<'a>(
            &'a self,
        ) -> BoxFuture<'a, Result<SlskdServerStatus, SoulseekError>> {
            Box::pin(async move { self.health_result.lock().unwrap().clone() })
        }

        fn check_login_status<'a>(
            &'a self,
        ) -> BoxFuture<'a, Result<SoulseekLoginStatus, SoulseekError>> {
            Box::pin(async move {
                if self.is_online() {
                    Ok(SoulseekLoginStatus::Valid)
                } else {
                    Ok(SoulseekLoginStatus::Offline)
                }
            })
        }

        fn start_search<'a>(
            &'a self,
            query: &'a str,
        ) -> BoxFuture<'a, Result<String, SoulseekError>> {
            let q = query.to_string();
            Box::pin(async move {
                self.event_log.lock().unwrap().push(format!("search:{q}"));
                Ok(format!("mock-search-{}", q))
            })
        }

        fn get_search_results<'a>(
            &'a self,
            _search_id: &'a str,
        ) -> BoxFuture<'a, Result<Vec<SlskdFileResult>, SoulseekError>> {
            Box::pin(async move { Ok(self.search_results.lock().unwrap().clone()) })
        }

        fn delete_search<'a>(
            &'a self,
            search_id: &'a str,
        ) -> BoxFuture<'a, Result<(), SoulseekError>> {
            Box::pin(async move {
                self.event_log
                    .lock()
                    .unwrap()
                    .push(format!("cancel:{search_id}"));
                Ok(())
            })
        }

        fn queue_download<'a>(
            &'a self,
            username: &'a str,
            filename: &'a str,
            _size: u64,
        ) -> BoxFuture<'a, Result<(), SoulseekError>> {
            let u = username.to_string();
            let f = filename.to_string();
            Box::pin(async move {
                self.queued_filenames.lock().unwrap().push((u, f));
                Ok(())
            })
        }

        fn cancel_download<'a>(
            &'a self,
            _username: &'a str,
            _filename: &'a str,
        ) -> BoxFuture<'a, Result<(), SoulseekError>> {
            Box::pin(async move { Ok(()) })
        }

        fn get_active_transfers<'a>(
            &'a self,
        ) -> BoxFuture<'a, Result<Vec<SlskdTransferFile>, SoulseekError>> {
            Box::pin(async move { Ok(self.transfers.lock().unwrap().clone()) })
        }

        fn get_downloads_dir<'a>(&'a self) -> BoxFuture<'a, Result<String, SoulseekError>> {
            Box::pin(async move { Ok("/tmp/orchestria_mock_dl".to_string()) })
        }

        fn trigger_shares_scan<'a>(&'a self) -> BoxFuture<'a, Result<(), SoulseekError>> {
            Box::pin(async move {
                self.event_log.lock().unwrap().push("scan".into());
                tokio::time::sleep(Duration::from_millis(15)).await;
                Ok(())
            })
        }

        fn set_share_policy<'a>(
            &'a self,
            policy: SharePolicy,
        ) -> BoxFuture<'a, Result<(), SoulseekError>> {
            Box::pin(async move {
                self.event_log
                    .lock()
                    .unwrap()
                    .push(policy.to_ini_value().into());
                tokio::time::sleep(Duration::from_millis(15)).await;
                self.policy_result.lock().unwrap().clone()
            })
        }
    }

    fn temp_guard(name: &str) -> EdgeGuard {
        let p = std::env::temp_dir().join(format!(
            "orchestria_chaos_{}_{}.jsonl",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_file(&p);
        EdgeGuard::new(AnomalyJournal::new(p, 4096))
    }

    #[tokio::test]
    async fn downloader_reopen_is_local_and_confirmation_queues_once() {
        use crate::ui::downloader::{
            AcquisitionPolicy, DownloadJob, DownloadRequest, DownloaderState, JobPhase, Mp3Quality,
        };
        use crossterm::event::KeyCode;
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
        let mut state = DownloaderState::new();
        state.soulseek = Arc::new(SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd,
            temp_guard("queue_reopen"),
            Duration::ZERO,
        ));
        let candidate = crate::harvest::nicotine::NicotineCandidate {
            username: "peer".into(),
            filename: "album/push.flac".into(),
            size_bytes: 30_000_000,
            bitrate_kbps: Some(1411),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            speed_kbps: Some(500.0),
            in_queue: 0,
            score: 90.0,
            probed_verdict: None,
        };
        state.queue.push(DownloadJob {
            id: 1,
            search: Default::default(),
            request: DownloadRequest::from_text("jane remover - push"),
            attempt: 1,
            resolved: None,
            selected_file: None,
            display_name: "jane remover - push".into(),
            output_path: None,
            quality: Mp3Quality::FlacLossless,
            policy: AcquisitionPolicy::LosslessOnly,
            phase: JobPhase::AwaitingSelection(vec![candidate], vec![]),
            progress: 25.0,
            speed: "Select".into(),
            eta: "--:--".into(),
            spectral_verdict: None,
        });
        state.handle_key(KeyCode::Enter);
        state.handle_key(KeyCode::Char('u'));
        for _ in 0..3 {
            state.handle_key(KeyCode::Esc);
            state.handle_key(KeyCode::Enter);
            assert_eq!(state.picker.pending_job_id, Some(1));
        }
        tokio::task::yield_now().await;
        assert!(log.lock().unwrap().is_empty());
        assert!(native.queued_filenames.lock().unwrap().is_empty());
        state.confirm_lossless_selection();
        state.confirm_lossless_selection();
        assert_eq!(state.queue.jobs[0].phase, JobPhase::Queued);
        tokio::task::yield_now().await;
        assert_eq!(native.queued_filenames.lock().unwrap().len(), 1);
        assert!(log.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn soulseek_sharing_serializes_toggles_and_coalesces_refreshes() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
        let orch = SoulseekOrchestrator::with_backends(
            native,
            slskd,
            temp_guard("sharing"),
            Duration::ZERO,
        );
        let (a, b) = tokio::join!(orch.trigger_shares_scan(), orch.trigger_shares_scan());
        a.unwrap();
        b.unwrap();
        orch.set_share_policy(SharePolicy::Off).await.unwrap();
        let (on, off) = tokio::join!(
            orch.set_share_policy(SharePolicy::default_polite()),
            orch.set_share_policy(SharePolicy::Off)
        );
        on.unwrap();
        off.unwrap();
        orch.trigger_shares_scan().await.unwrap();
        assert_eq!(orch.share_policy(), SharePolicy::Off);
        assert_eq!(&*log.lock().unwrap(), &["scan", "off", "polite", "off"]);
    }

    #[tokio::test]
    async fn test_invalid_password_aborts_without_retry_or_fallback() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
        native.set_connect_result(Err(SoulseekError::InvalidCredentials(
            "Invalid Soulseek password (INVALIDPASS)".into(),
        )));

        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd.clone(),
            temp_guard("invalid_pass"),
            Duration::from_millis(5),
        );

        let res = orch.connect_and_verify("alice", "wrongpass", |_| {}).await;
        assert!(matches!(res, Err(SoulseekError::InvalidCredentials(_))));
        // Guardrail: exactly 1 native attempt (0 retries) and 0 slskd fallback attempts!
        assert_eq!(native.connect_calls.load(Ordering::SeqCst), 1);
        assert_eq!(slskd.connect_calls.load(Ordering::SeqCst), 0);
        assert_eq!(
            orch.guard()
                .journal
                .lock()
                .unwrap()
                .count_of(SoulseekAnomaly::InvalidCredentials),
            1
        );
    }

    #[tokio::test]
    async fn test_relogged_halts_reconnect_loop() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());

        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd.clone(),
            temp_guard("relogged"),
            Duration::from_millis(5),
        );
        orch.connect_and_verify("alice", "goodpass", |_| {})
            .await
            .unwrap();

        native.set_health_result(Err(SoulseekError::SessionRelogged(
            "Another client signed in".into(),
        )));

        let health = orch.check_server_health().await;
        assert!(matches!(health, Err(SoulseekError::SessionRelogged(_))));
        assert!(orch.is_relogged_halted());

        // Subsequent auto-failover and searches must remain halted (no ping-pong!).
        let promo = orch.promote_to_slskd_fallback("should halt").await;
        assert!(matches!(promo, Err(SoulseekError::SessionRelogged(_))));
        assert_eq!(slskd.connect_calls.load(Ordering::SeqCst), 0);

        let search = orch.start_search("Pink Floyd").await;
        assert!(matches!(search, Err(SoulseekError::SessionRelogged(_))));
    }

    #[test]
    fn test_search_pacer_enforces_2_5s_spacing() {
        let mut pacer = SearchPacer::default();
        let t0 = Instant::now();
        assert_eq!(pacer.check_delay(t0), None);
        assert_eq!(pacer.record_dispatch("s1".into(), t0), None);

        // 500 ms later -> must request 2000 ms delay
        let delay = pacer.check_delay(t0 + Duration::from_millis(500));
        assert_eq!(delay, Some(Duration::from_millis(2000)));

        // 2500 ms later -> ready immediately
        assert_eq!(pacer.check_delay(t0 + Duration::from_millis(2500)), None);

        // Max 3 concurrent: 4th search evicts oldest ("s1")
        assert_eq!(
            pacer.record_dispatch("s2".into(), t0 + Duration::from_secs(3)),
            None
        );
        assert_eq!(
            pacer.record_dispatch("s3".into(), t0 + Duration::from_secs(6)),
            None
        );
        assert_eq!(
            pacer.record_dispatch("s4".into(), t0 + Duration::from_secs(9)),
            Some("s1".to_string())
        );
        assert_eq!(pacer.active_count(), 3);
    }

    #[tokio::test]
    async fn test_strict_nat_wall_promotes_native_to_slskd_with_exclusive_handoff() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());

        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd.clone(),
            temp_guard("nat_wall"),
            Duration::from_millis(10),
        );

        orch.connect_and_verify("alice", "pass123", |_| {})
            .await
            .unwrap();
        assert_eq!(orch.active_backend_kind(), SoulseekBackendKind::Native);

        // 1st empty search: no promotion yet.
        assert!(!orch.record_search_completed(0).await);
        assert_eq!(orch.active_backend_kind(), SoulseekBackendKind::Native);

        // 2nd consecutive empty search: StrictNatWall -> silently promote to slskd!
        assert!(orch.record_search_completed(0).await);
        assert_eq!(orch.active_backend_kind(), SoulseekBackendKind::Slskd);

        // Assert strict ordering: `native:disconnect` happened BEFORE `slskd:connect`!
        let events = log.lock().unwrap().clone();
        let disc_idx = events
            .iter()
            .position(|e| e == "native:disconnect")
            .expect("native:disconnect must be called");
        let slskd_conn_idx = events
            .iter()
            .position(|e| e == "slskd:connect")
            .expect("slskd:connect must be called");
        assert!(
            disc_idx < slskd_conn_idx,
            "native:disconnect must strictly precede slskd:connect! events={:?}",
            events
        );
    }

    #[test]
    fn test_peer_rejection_and_leech_rejection_blacklist_and_failover() {
        let guard = temp_guard("peer_reject");

        // 1. Standard terminal peer rejection
        let act1 = guard.remediate_peer_rejection(
            SoulseekBackendKind::Native,
            "BadPeer",
            "File not shared",
            &SharePolicy::default_polite(),
        );
        assert!(matches!(
            act1,
            RemediationAction::BlacklistAndFailover { hint: None, .. }
        ));
        assert!(guard.is_peer_blacklisted("BadPeer"));

        // 2. Leech rejection when Sharing is Off -> includes Polite Sharing hint!
        let act2 = guard.remediate_peer_rejection(
            SoulseekBackendKind::Native,
            "StrictPeer",
            "Please share files to download (0 files shared)",
            &SharePolicy::Off,
        );
        match act2 {
            RemediationAction::BlacklistAndFailover { peer, hint, .. } => {
                assert_eq!(peer, "StrictPeer");
                assert!(
                    hint.as_deref().unwrap_or("").contains("Polite Sharing"),
                    "Expected Polite Sharing hint when Sharing is Off"
                );
            }
            other => panic!("Expected BlacklistAndFailover, got {:?}", other),
        }
        assert!(guard.is_peer_blacklisted("StrictPeer"));
    }

    #[test]
    fn test_queued_zero_speed_not_stalled_vs_inprogress_stall_resumes_and_fails_over() {
        let mut tracker = StallTracker::new(Duration::from_secs(35), Duration::from_secs(90));
        let t0 = Instant::now();

        let queued = SlskdTransferFile {
            username: "peerA".into(),
            filename: "@@music\\01.flac".into(),
            size: 30_000_000,
            state: "Queued, Remotely".into(),
            bytes_transferred: 0,
            percent_complete: 0.0,
            average_speed: 0.0,
            remaining_time: None,
        };

        // Queued at 0 B/s for 60s MUST NEVER be marked stalled!
        assert_eq!(
            tracker.observe(&queued, false, t0),
            StallObservation::Healthy
        );
        assert_eq!(
            tracker.observe(&queued, false, t0 + Duration::from_secs(60)),
            StallObservation::Healthy
        );

        // Now transitions to InProgress with 1 MB received
        let mut active = queued.clone();
        active.state = "InProgress".into();
        active.bytes_transferred = 1_000_000;
        let t1 = t0 + Duration::from_secs(61);
        assert_eq!(
            tracker.observe(&active, false, t1),
            StallObservation::Healthy
        );

        // 36s with 0 byte delta -> 1st stall triggers single Resume attempt
        assert_eq!(
            tracker.observe(&active, false, t1 + Duration::from_secs(36)),
            StallObservation::NeedsResume
        );

        // Another 36s with 0 byte delta -> 2nd stall triggers ExhaustedFailover!
        assert_eq!(
            tracker.observe(&active, false, t1 + Duration::from_secs(72)),
            StallObservation::ExhaustedFailover
        );
    }

    #[test]
    fn test_deep_queue_congestion_pivots_only_when_q0_exists() {
        let mut tracker = StallTracker::new(Duration::from_secs(35), Duration::from_secs(90));
        let t0 = Instant::now();
        let queued = SlskdTransferFile {
            username: "slowPeer".into(),
            filename: "@@music\\track.flac".into(),
            size: 40_000_000,
            state: "Queued, Remotely".into(),
            bytes_transferred: 0,
            percent_complete: 0.0,
            average_speed: 0.0,
            remaining_time: None,
        };

        assert_eq!(
            tracker.observe(&queued, false, t0),
            StallObservation::Healthy
        );
        // >90s queued, NO Q:0 alternative -> stays Healthy (no useless pivot)
        assert_eq!(
            tracker.observe(&queued, false, t0 + Duration::from_secs(95)),
            StallObservation::Healthy
        );
        // >90s queued WITH a Q:0 alternative -> pivots!
        assert_eq!(
            tracker.observe(&queued, true, t0 + Duration::from_secs(95)),
            StallObservation::DeepQueueExceeded
        );
    }

    #[tokio::test]
    async fn test_mid_stream_fake_lossless_aborts_and_pivots_to_authentic_peer() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());

        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd.clone(),
            temp_guard("mid_stream_fake"),
            Duration::from_millis(5),
        );

        let fake_transfer = SlskdTransferFile {
            username: "FakeUploader".into(),
            filename: "@@FLAC\\Upscaled.flac".into(),
            size: 35_000_000,
            state: "Completed, Rejected: Fake lossless aborted mid-stream (~16.0 kHz cliff)".into(),
            bytes_transferred: 1_600_000,
            percent_complete: 4.5,
            average_speed: 200_000.0,
            remaining_time: None,
        };

        let action = orch.guard().inspect_transfer(
            SoulseekBackendKind::Native,
            &fake_transfer,
            true,
            &SharePolicy::default_polite(),
        );
        assert!(matches!(
            action,
            RemediationAction::BlacklistAndFailover { ref peer, .. } if peer == "FakeUploader"
        ));
        assert!(orch.guard().is_peer_blacklisted("FakeUploader"));
        assert_eq!(
            orch.guard()
                .journal
                .lock()
                .unwrap()
                .count_of(SoulseekAnomaly::MidStreamFakeLossless),
            1
        );

        // Next search results automatically filter out the blacklisted FakeUploader, leaving AuthenticPeer!
        *native.search_results.lock().unwrap() = vec![
            SlskdFileResult {
                username: "FakeUploader".into(),
                filename: "@@FLAC\\Upscaled.flac".into(),
                size: 35_000_000,
                bitrate: Some(900),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1_000_000),
                queue_length: 0,
                probed_verdict: None,
            },
            SlskdFileResult {
                username: "AuthenticPeer".into(),
                filename: "@@FLAC\\Genuine.flac".into(),
                size: 38_000_000,
                bitrate: Some(980),
                sample_rate: Some(44100),
                bit_depth: Some(16),
                upload_speed: Some(1_200_000),
                queue_length: 0,
                probed_verdict: None,
            },
        ];

        let filtered = orch.get_search_results("s1").await.unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].username, "AuthenticPeer");
    }

    #[tokio::test]
    async fn test_raw_backslash_filename_preserved_verbatim() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd,
            temp_guard("raw_backslash"),
            Duration::from_millis(5),
        );

        let raw_path = r"@@music\Pink Floyd\1973 - Dark Side\04 - Time [24-96].flac";
        orch.queue_download("VinylRipper", raw_path, 85_000_000)
            .await
            .unwrap();

        let queued = native.queued_filenames.lock().unwrap();
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].1, raw_path);
        assert_eq!(
            edge_guard::display_filename(raw_path),
            "04 - Time [24-96].flac"
        );
    }

    #[test]
    fn test_anomaly_journal_redacts_secrets_and_rotates() {
        let tmp = std::env::temp_dir().join(format!(
            "orchestria_journal_test_{}.jsonl",
            std::process::id()
        ));
        let rotated = std::path::PathBuf::from(format!("{}.1", tmp.display()));
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&rotated);

        let mut journal = AnomalyJournal::new(tmp.clone(), 1024);
        let secret_key = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

        for i in 0..20 {
            journal.record(
                SoulseekBackendKind::Native,
                SoulseekAnomaly::NativeProtocolFault,
                "PromoteToSlskdFallback",
                format!(
                    "attempt={} password=SuperSecretPass99 api_key={} bare={}",
                    i, secret_key, secret_key
                ),
            );
        }

        let current = std::fs::read_to_string(&tmp).unwrap();
        assert!(
            !current.contains("SuperSecretPass99"),
            "Password leaked into journal!"
        );
        assert!(
            !current.contains(secret_key),
            "API key leaked into journal!"
        );
        assert!(current.contains("[REDACTED]"));
        assert!(
            rotated.exists(),
            "Journal should auto-rotate past max_bytes"
        );

        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(&rotated);
    }

    #[tokio::test]
    async fn test_logout_disconnects_clears_credentials_and_blocks_auto_reconnect() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());

        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd.clone(),
            temp_guard("logout"),
            Duration::from_millis(5),
        );

        orch.connect_and_verify("alice", "pass123", |_| {})
            .await
            .unwrap();
        assert!(orch.is_online());
        assert_eq!(orch.active_username().as_deref(), Some("alice"));
        assert!(!orch.is_explicitly_logged_out());

        orch.logout().await;
        assert!(!orch.is_online());
        assert_eq!(orch.active_username(), None);
        assert!(orch.is_explicitly_logged_out());
        assert_eq!(native.disconnect_calls.load(Ordering::SeqCst), 1);
        assert_eq!(slskd.disconnect_calls.load(Ordering::SeqCst), 1);

        // Silent fallback cannot reconnect after logout because credentials were wiped.
        let promo = orch.promote_to_slskd_fallback("post-logout").await;
        assert!(matches!(promo, Err(SoulseekError::NotConnected(_))));
        assert_eq!(slskd.connect_calls.load(Ordering::SeqCst), 0);

        // Explicit sign-in clears logged_out flag cleanly.
        orch.connect_and_verify("alice", "pass123", |_| {})
            .await
            .unwrap();
        assert!(orch.is_online());
        assert!(!orch.is_explicitly_logged_out());
    }

    #[tokio::test]
    async fn unconfirmed_share_policy_retries_on_next_apply() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let native = MockSoulseekBackend::new(SoulseekBackendKind::Native, log.clone());
        let slskd = MockSoulseekBackend::new(SoulseekBackendKind::Slskd, log.clone());
        let orch = SoulseekOrchestrator::with_backends(
            native.clone(),
            slskd,
            temp_guard("retry_policy"),
            Duration::ZERO,
        );

        *native.policy_result.lock().unwrap() = Err(SoulseekError::Io("Missing folder".into()));
        assert!(orch.set_share_policy(SharePolicy::Off).await.is_err());

        // Retrying the same target policy after the transient error clears must still call backend!
        *native.policy_result.lock().unwrap() = Ok(());
        orch.set_share_policy(SharePolicy::Off).await.unwrap();
        assert_eq!(&*log.lock().unwrap(), &["off", "off"]);
    }
}
