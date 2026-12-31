//! `SoulseekOrchestrator`: Unified Single-Session Coordinator for Hybrid Soulseek.
//!
//! Coordinates `NativeSoulseekBackend` (Option 3, primary) and `SlskdBackend` (Option 1,
//! automatic silent fallback) under an exclusive `session_handoff_lock` so two backends
//! never collide against Soulseek's 1-session-per-username rule (`Relogged` prevention).

use crate::harvest::nicotine::NicotineConfig;
use crate::harvest::slskd::{
    SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use crate::harvest::soulseek::backend::{
    EnginePreference, ProgressCallback, SharePolicy, ShareSettings, SharingSnapshot,
    SoulseekBackend, SoulseekBackendKind, SoulseekError,
};
use crate::harvest::soulseek::edge_guard::{EdgeGuard, RemediationAction, SoulseekAnomaly};
#[cfg(any(not(unix), test))]
use crate::harvest::soulseek::native::NativeSoulseekBackend;
use crate::harvest::soulseek::slskd_backend::SlskdBackend;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Standard settle window between disconnecting one backend and connecting the other
/// so `server.slsknet.org` releases the username cleanly without triggering `Relogged`.
pub const DEFAULT_HANDOFF_SETTLE: Duration = Duration::from_millis(500);

struct ListenerCheck {
    session: u64,
    port: u16,
    route: Option<std::net::IpAddr>,
    checked: Instant,
    listening: bool,
}

pub struct SoulseekOrchestrator {
    native: Arc<dyn SoulseekBackend>,
    slskd: Arc<dyn SoulseekBackend>,
    guard: EdgeGuard,
    active: Mutex<SoulseekBackendKind>,
    preference: Mutex<EnginePreference>,
    sharing: Mutex<ShareSettings>,
    policy_unconfirmed: AtomicBool,
    scan: tokio::sync::Mutex<Result<(), SoulseekError>>,
    sharing_session: std::sync::atomic::AtomicU64,
    listener_check: Mutex<Option<ListenerCheck>>,
    credentials: Mutex<Option<(String, String)>>,
    relogged_halt: AtomicBool,
    explicitly_logged_out: AtomicBool,
    session_epoch: std::sync::atomic::AtomicU64,
    slskd_prearm_started: AtomicBool,
    session_handoff_lock: tokio::sync::Mutex<()>,
    handoff_settle: Duration,
    persist_credentials: bool,
}

impl SoulseekOrchestrator {
    /// Returns the process-wide singleton orchestrator used by the TUI & Downloader.
    pub fn global() -> &'static Self {
        Self::shared()
    }

    pub(crate) fn shared() -> &'static Arc<Self> {
        static ORCH: OnceLock<Arc<SoulseekOrchestrator>> = OnceLock::new();
        ORCH.get_or_init(|| {
            let settings =
                NicotineConfig::load_share_settings(&NicotineConfig::orchestria_ini_path());
            let initial_backend = if SlskdBackend::has_external_env_config() {
                SoulseekBackendKind::Slskd
            } else {
                SoulseekBackendKind::Native
            };
            Arc::new(Self {
                #[cfg(any(not(unix), test))]
                native: Arc::new(NativeSoulseekBackend::default()),
                #[cfg(all(unix, not(test)))]
                native: Arc::new(super::background::Session::default()),
                slskd: Arc::new(SlskdBackend::new()),
                guard: EdgeGuard::default(),
                active: Mutex::new(initial_backend),
                preference: Mutex::new(EnginePreference::Auto),
                sharing: Mutex::new(settings),
                policy_unconfirmed: AtomicBool::new(false),
                scan: tokio::sync::Mutex::new(Ok(())),
                sharing_session: Default::default(),
                listener_check: Default::default(),
                credentials: Mutex::new(None),
                relogged_halt: AtomicBool::new(false),
                explicitly_logged_out: AtomicBool::new(false),
                session_epoch: std::sync::atomic::AtomicU64::new(0),
                slskd_prearm_started: AtomicBool::new(false),
                session_handoff_lock: tokio::sync::Mutex::new(()),
                handoff_settle: DEFAULT_HANDOFF_SETTLE,
                persist_credentials: true,
            })
        })
    }

    /// Constructs an isolated orchestrator with injected backends (used in chaos tests).
    pub fn with_backends(
        native: Arc<dyn SoulseekBackend>,
        slskd: Arc<dyn SoulseekBackend>,
        guard: EdgeGuard,
        handoff_settle: Duration,
    ) -> Self {
        Self {
            native,
            slskd,
            guard,
            active: Mutex::new(SoulseekBackendKind::Native),
            preference: Mutex::new(EnginePreference::Auto),
            sharing: Mutex::new(ShareSettings::default()),
            policy_unconfirmed: AtomicBool::new(false),
            scan: tokio::sync::Mutex::new(Ok(())),
            sharing_session: Default::default(),
            listener_check: Default::default(),
            credentials: Mutex::new(None),
            relogged_halt: AtomicBool::new(false),
            explicitly_logged_out: AtomicBool::new(false),
            session_epoch: std::sync::atomic::AtomicU64::new(0),
            slskd_prearm_started: AtomicBool::new(false),
            session_handoff_lock: tokio::sync::Mutex::new(()),
            handoff_settle,
            persist_credentials: false,
        }
    }

    pub fn guard(&self) -> &EdgeGuard {
        &self.guard
    }

    pub fn active_backend_kind(&self) -> SoulseekBackendKind {
        self.active
            .lock()
            .map(|g| *g)
            .unwrap_or(SoulseekBackendKind::Native)
    }

    pub fn engine_preference(&self) -> EnginePreference {
        self.preference
            .lock()
            .map(|g| *g)
            .unwrap_or(EnginePreference::Auto)
    }

    /// Sets `:slsk-engine auto|native|slskd`. Resets Native circuit breaker when switching back to Auto/Native.
    pub fn set_engine_preference(&self, pref: EnginePreference) {
        if let Ok(mut g) = self.preference.lock() {
            *g = pref;
        }
        if matches!(pref, EnginePreference::Auto | EnginePreference::Native) {
            if let Ok(mut nat) = self.guard.nat_health.lock() {
                nat.reset_circuit();
            }
        }
    }

    pub fn share_settings(&self) -> ShareSettings {
        self.sharing.lock().unwrap().clone()
    }

    pub fn share_policy(&self) -> SharePolicy {
        self.share_settings().policy
    }

    pub async fn set_share_policy(&self, policy: SharePolicy) -> Result<(), SoulseekError> {
        let mut settings = self.share_settings();
        settings.policy = policy;
        if let SharePolicy::Polite { max_slots, .. } = settings.policy {
            settings.set_slots(max_slots);
        }
        self.apply_share_settings(settings).await
    }

    pub async fn apply_share_settings(&self, settings: ShareSettings) -> Result<(), SoulseekError> {
        let _guard = self.session_handoff_lock.lock().await;
        if settings.upload_kib_per_sec > ShareSettings::MAX_UPLOAD_KIB_PER_SEC {
            return Err(SoulseekError::Other("Upload limit out of range".into()));
        }
        let previous = self.share_settings();
        if self.persist_credentials {
            NicotineConfig::save_share_settings(&NicotineConfig::orchestria_ini_path(), &settings)
                .map_err(SoulseekError::Io)?;
        }
        self.native.set_preferred_port(settings.preferred_port);
        if settings.upload_kib_per_sec != previous.upload_kib_per_sec {
            self.native
                .set_upload_limit(settings.upload_kib_per_sec)
                .await?;
        }
        *self.sharing.lock().unwrap() = settings.clone();
        if self.persist_credentials
            && settings.policy != previous.policy
            && !SlskdBackend::has_external_env_config()
        {
            let share_dir = match &settings.policy {
                SharePolicy::Polite { dir, .. } => Some(dir.as_path()),
                SharePolicy::Off => None,
            };
            let _ = crate::harvest::slskd::SlskdClient::apply_share_policy_to_config(share_dir);
        }
        if settings.policy != previous.policy || self.policy_unconfirmed.load(Ordering::SeqCst) {
            if let Err(err) = self
                .active_backend()
                .set_share_policy(settings.policy)
                .await
            {
                self.policy_unconfirmed.store(true, Ordering::SeqCst);
                return Err(err);
            }
            self.policy_unconfirmed.store(false, Ordering::SeqCst);
        }
        Ok(())
    }

    pub fn sharing_session(&self) -> u64 {
        self.sharing_session.load(Ordering::SeqCst)
    }

    pub async fn sharing_snapshot(&self, preview: bool) -> Result<SharingSnapshot, SoulseekError> {
        let session = self.sharing_session();
        let backend = self.active_backend();
        let mut report = backend.sharing_snapshot(preview).await?;
        report.backend = backend.kind();
        report.online = self.is_online();
        report.username = self.active_username().filter(|_| report.online);
        report.session = session;
        report.scanning |= self.scan.try_lock().is_err();
        if session != self.sharing_session.load(Ordering::SeqCst)
            || report.backend != self.active_backend_kind()
        {
            return Err(SoulseekError::NotConnected(
                "Soulseek session changed".into(),
            ));
        }
        if let Some(port) = report.port.filter(|_| report.online) {
            let route = super::port_test::local_route();
            report.local_route = route;
            let mut cache = self.listener_check.lock().unwrap();
            let valid = cache.as_ref().filter(|check| {
                check.session == session
                    && check.port == port
                    && check.route == route
                    && check.checked.elapsed() < Duration::from_secs(30)
            });
            let listening = valid.map(|check| check.listening).unwrap_or_else(|| {
                let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
                let listening =
                    std::net::TcpStream::connect_timeout(&address, Duration::from_millis(300))
                        .is_ok();
                *cache = Some(ListenerCheck {
                    session,
                    port,
                    route,
                    checked: Instant::now(),
                    listening,
                });
                listening
            });
            report.local_listener = Some(listening);
        }
        Ok(report)
    }

    /// Reclaim an explicitly detached native connection without another login.
    pub async fn resume_sharing(&self) -> Result<Option<String>, SoulseekError> {
        let _guard = self.session_handoff_lock.lock().await;
        let Some(username) = self.native.resume().await? else {
            return Ok(None);
        };
        let saved = std::fs::read_to_string(NicotineConfig::orchestria_ini_path())
            .ok()
            .and_then(|ini| NicotineConfig::parse_ini_content(&ini));
        let settings = if self.persist_credentials {
            let fresh = NicotineConfig::load_share_settings(&NicotineConfig::orchestria_ini_path());
            *self.sharing.lock().unwrap() = fresh.clone();
            fresh
        } else {
            self.share_settings()
        };
        let Some(password) = saved
            .filter(|cfg| cfg.username.eq_ignore_ascii_case(&username))
            .and_then(|cfg| cfg.password)
            .filter(|_| settings.policy.is_polite())
        else {
            self.native.disconnect().await;
            return Err(SoulseekError::NotConnected(
                "Sharing stopped because the saved account or mode changed".into(),
            ));
        };
        self.native.set_preferred_port(settings.preferred_port);
        self.native
            .set_upload_limit(settings.upload_kib_per_sec)
            .await?;
        self.native.set_share_policy(settings.policy).await?;
        self.policy_unconfirmed.store(false, Ordering::SeqCst);
        self.explicitly_logged_out.store(false, Ordering::SeqCst);
        self.relogged_halt.store(false, Ordering::SeqCst);
        self.set_active_kind(SoulseekBackendKind::Native);
        *self.credentials.lock().unwrap() = Some((username.clone(), password));
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        Ok(Some(username))
    }

    pub fn can_keep_sharing(&self) -> bool {
        self.active_backend_kind() == SoulseekBackendKind::Native
            && self.is_online()
            && self.share_policy().is_polite()
            && self.native.can_keep_sharing()
    }

    pub async fn keep_sharing(&self) -> Result<(), SoulseekError> {
        let _guard = self.session_handoff_lock.lock().await;
        if !self.can_keep_sharing() {
            return Err(SoulseekError::NotConnected("No active share".into()));
        }
        self.native.keep_sharing().await?;
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.explicitly_logged_out.store(true, Ordering::SeqCst);
        Ok(())
    }

    pub fn is_online(&self) -> bool {
        !self.is_explicitly_logged_out() && self.active_backend().is_online()
    }

    pub fn is_relogged_halted(&self) -> bool {
        self.relogged_halt.load(Ordering::SeqCst)
    }

    pub fn is_explicitly_logged_out(&self) -> bool {
        self.explicitly_logged_out.load(Ordering::SeqCst)
    }

    /// Returns the username of the currently authenticated session, if online.
    pub fn active_username(&self) -> Option<String> {
        if self.is_explicitly_logged_out() {
            return None;
        }
        self.credentials
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|(u, _)| u.clone()))
    }

    /// Returns true when the dormant `.NET slskd` fallback binary + config are staged on disk.
    pub fn is_fallback_prearmed(&self) -> bool {
        crate::harvest::bootstrap::ToolResolver::resolve_slskd().is_some()
            && crate::harvest::slskd::SlskdClient::canonical_config_path().is_file()
    }

    pub fn diagnostic_summary(&self) -> String {
        let base = self
            .guard
            .diagnostic_summary(self.active_backend_kind(), &self.share_policy());
        let prearm = if self.is_fallback_prearmed() {
            "Pre-Armed"
        } else {
            "On-Demand"
        };
        format!("{} | Fallback: {}", base, prearm)
    }

    fn active_backend(&self) -> Arc<dyn SoulseekBackend> {
        match self.active_backend_kind() {
            SoulseekBackendKind::Native => self.native.clone(),
            SoulseekBackendKind::Slskd => self.slskd.clone(),
        }
    }

    fn set_active_kind(&self, kind: SoulseekBackendKind) {
        if let Ok(mut g) = self.active.lock() {
            *g = kind;
        }
    }

    /// Connects and verifies credentials live against the Soulseek network.
    ///
    /// - In `EnginePreference::Auto` (default): tries `Native` first; on `InvalidCredentials`
    ///   aborts immediately with 0 retries and NO fallback; on Native protocol/transport fault,
    ///   disconnects Native cleanly, waits 500 ms, and silently promotes to `Slskd`.
    pub async fn connect_and_verify<F>(
        &self,
        username: &str,
        password: &str,
        on_progress: F,
    ) -> Result<(), SoulseekError>
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        let _handoff_guard = self.session_handoff_lock.lock().await;
        let epoch = self.session_epoch.load(Ordering::SeqCst);
        self.relogged_halt.store(false, Ordering::SeqCst);

        let cb: ProgressCallback = Arc::new(on_progress);
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        let settings = self.share_settings();
        self.native.set_preferred_port(settings.preferred_port);
        let policy = settings.policy;
        let pref = self.engine_preference();

        let circuit_open = self
            .guard
            .nat_health
            .lock()
            .map(|n| n.is_native_circuit_open(Instant::now()))
            .unwrap_or(false);

        let use_slskd_directly = match pref {
            EnginePreference::Slskd => true,
            EnginePreference::Native => false,
            EnginePreference::Auto => {
                circuit_open
                    || (self.persist_credentials && SlskdBackend::has_external_env_config())
            }
        };

        if use_slskd_directly {
            // A second window must not displace a detached or attached native login.
            if !self.native.is_online() && self.native.resume().await?.is_some() {
                self.native.keep_sharing().await?;
                return Err(SoulseekError::Other(
                    "Soulseek already connected. Reopen Orchestria to resume.".into(),
                ));
            }
            // Ensure Native is disconnected before Slskd logs in (single-session rule).
            if self.native.is_online() || self.active_backend_kind() == SoulseekBackendKind::Native
            {
                self.native.disconnect().await;
                tokio::time::sleep(self.handoff_settle).await;
            }
            if self.session_epoch.load(Ordering::SeqCst) != epoch {
                return Err(SoulseekError::NotConnected(
                    "Login cancelled by logout".to_string(),
                ));
            }
            let res = self
                .slskd
                .connect_and_verify(username, password, policy, cb)
                .await;
            match res {
                Ok(()) => {
                    if self.session_epoch.load(Ordering::SeqCst) != epoch {
                        self.slskd.disconnect().await;
                        return Err(SoulseekError::NotConnected(
                            "Login cancelled by logout".to_string(),
                        ));
                    }
                    self.on_login_verified(SoulseekBackendKind::Slskd, username, password);
                    return Ok(());
                }
                Err(e) => {
                    let action = self
                        .guard
                        .remediate_login_error(SoulseekBackendKind::Slskd, &e);
                    if matches!(action, RemediationAction::HaltReconnect { .. }) || e.is_relogged()
                    {
                        self.relogged_halt.store(true, Ordering::SeqCst);
                    }
                    return Err(e);
                }
            }
        }

        // Primary path: NativeSoulseekBackend (Option 3).
        self.native
            .set_upload_limit(settings.upload_kib_per_sec)
            .await?;
        // Make sure fallback `slskd` isn't holding a competing session for this username.
        if self.slskd.is_online() {
            self.slskd.disconnect().await;
            tokio::time::sleep(self.handoff_settle).await;
        }
        if self.session_epoch.load(Ordering::SeqCst) != epoch {
            return Err(SoulseekError::NotConnected(
                "Login cancelled by logout".to_string(),
            ));
        }

        match self
            .native
            .connect_and_verify(username, password, policy.clone(), cb.clone())
            .await
        {
            Ok(()) => {
                if self.session_epoch.load(Ordering::SeqCst) != epoch {
                    self.native.disconnect().await;
                    return Err(SoulseekError::NotConnected(
                        "Login cancelled by logout".to_string(),
                    ));
                }
                if let Ok(mut nat) = self.guard.nat_health.lock() {
                    nat.record_protocol_success();
                }
                self.on_login_verified(SoulseekBackendKind::Native, username, password);
                Ok(())
            }
            Err(err) => {
                let action = self
                    .guard
                    .remediate_login_error(SoulseekBackendKind::Native, &err);

                match action {
                    RemediationAction::AbortImmediate { .. }
                    | RemediationAction::HaltReconnect { .. } => {
                        if err.is_relogged() {
                            self.relogged_halt.store(true, Ordering::SeqCst);
                        }
                        // Strict guardrail: 0 retries, NO fallback on InvalidCredentials or Relogged!
                        Err(err)
                    }
                    RemediationAction::PromoteToSlskdFallback { .. }
                        if pref == EnginePreference::Auto =>
                    {
                        if self.session_epoch.load(Ordering::SeqCst) != epoch {
                            return Err(SoulseekError::NotConnected(
                                "Login cancelled by logout".to_string(),
                            ));
                        }
                        cb(format!("Connecting to Soulseek as '{}'...", username));
                        // Exclusive handoff: disconnect Native FIRST, then wait 500 ms before Slskd!
                        self.native.disconnect().await;
                        tokio::time::sleep(self.handoff_settle).await;
                        if self.session_epoch.load(Ordering::SeqCst) != epoch {
                            return Err(SoulseekError::NotConnected(
                                "Login cancelled by logout".to_string(),
                            ));
                        }

                        match self
                            .slskd
                            .connect_and_verify(username, password, policy, cb)
                            .await
                        {
                            Ok(()) => {
                                if self.session_epoch.load(Ordering::SeqCst) != epoch {
                                    self.slskd.disconnect().await;
                                    return Err(SoulseekError::NotConnected(
                                        "Login cancelled by logout".to_string(),
                                    ));
                                }
                                self.on_login_verified(
                                    SoulseekBackendKind::Slskd,
                                    username,
                                    password,
                                );
                                Ok(())
                            }
                            Err(slskd_err) => Err(slskd_err),
                        }
                    }
                    _ => Err(err),
                }
            }
        }
    }

    fn on_login_verified(&self, kind: SoulseekBackendKind, username: &str, password: &str) {
        self.set_active_kind(kind);
        self.policy_unconfirmed.store(false, Ordering::SeqCst);
        self.explicitly_logged_out.store(false, Ordering::SeqCst);
        if let Ok(mut creds) = self.credentials.lock() {
            *creds = Some((username.to_string(), password.to_string()));
        }
        if self.persist_credentials {
            // 1. Persist credentials into soulseek.ini AND pre-provision slskd.yml + auto API key.
            let _ = NicotineConfig::save_active_account(username, Some(password));
            // 2. Sync SharePolicy into slskd.yml so fallback matches the user's Polite/Off toggle.
            let share_dir = match self.share_policy() {
                SharePolicy::Polite { dir, .. } => Some(dir),
                SharePolicy::Off => None,
            };
            let _ = crate::harvest::slskd::SlskdClient::apply_share_policy_to_config(
                share_dir.as_deref(),
            );
            // 3. Warm Pre-Arm: silently stage the dormant `slskd` binary on disk (without starting
            //    it — 0 MB RAM, 0 conflicting Soulseek session) so fallback handoff takes ~2s.
            if kind == SoulseekBackendKind::Native {
                self.prearm_slskd_in_background();
            }
        }
    }

    /// Silently stages the dormant `slskd` runtime binary on disk once per process without
    /// launching it, ensuring zero RAM overhead and zero `Relogged` conflicts while making
    /// future silent fallback nearly instantaneous.
    fn prearm_slskd_in_background(&self) {
        if crate::harvest::bootstrap::ToolResolver::resolve_slskd().is_some() {
            return;
        }
        if self.slskd_prearm_started.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::Builder::new()
            .name("orchestria-slskd-prearm".to_string())
            .spawn(|| {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    let _ = rt.block_on(
                        crate::harvest::bootstrap::ToolBootstrapper::bootstrap_slskd(
                            |_, _| {},
                            Arc::new(AtomicBool::new(false)),
                        ),
                    );
                }
            })
            .ok();
    }

    /// Cleanly logs out of the active Soulseek session (disconnects Native & stops managed slskd),
    /// clears in-memory credentials, and marks the session explicitly logged out so background
    /// tasks do not silently reconnect until the user signs in again.
    pub async fn logout(&self) {
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        self.explicitly_logged_out.store(true, Ordering::SeqCst);
        let _handoff_guard = self.session_handoff_lock.lock().await;
        self.relogged_halt.store(false, Ordering::SeqCst);
        if let Ok(mut creds) = self.credentials.lock() {
            *creds = None;
        }
        self.native.disconnect().await;
        self.slskd.disconnect().await;
    }

    /// Cleanly logs out of the active Soulseek session with an upper timeout bound.
    pub async fn logout_with_timeout(&self, timeout: Duration) {
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        self.explicitly_logged_out.store(true, Ordering::SeqCst);
        if tokio::time::timeout(timeout, self.logout()).await.is_err() {
            self.relogged_halt.store(false, Ordering::SeqCst);
            if let Ok(mut creds) = self.credentials.lock() {
                *creds = None;
            }
            let _ = tokio::task::spawn_blocking(
                crate::harvest::slskd::SlskdClient::stop_managed_daemon,
            )
            .await;
        }
    }

    /// Synchronous logout helper safe to invoke from both sync code and inside an active Tokio runtime.
    pub fn logout_blocking(&self) {
        let run_on_fresh_rt = || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(self.logout_with_timeout(Duration::from_secs(2)));
            } else {
                self.explicitly_logged_out.store(true, Ordering::SeqCst);
                if let Ok(mut creds) = self.credentials.lock() {
                    *creds = None;
                }
                crate::harvest::slskd::SlskdClient::stop_managed_daemon();
            }
        };

        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| {
                let _ = s.spawn(run_on_fresh_rt).join();
            });
        } else {
            run_on_fresh_rt();
        }
    }

    /// Silently promotes an active `Native` session to `SlskdBackend` when runtime anomalies
    /// (`StrictNatWall` or `NativeProtocolFault`) occur mid-session.
    /// Guarantees `native.disconnect()` completes strictly before `slskd.connect_and_verify()`.
    pub async fn promote_to_slskd_fallback(&self, reason: &str) -> Result<(), SoulseekError> {
        let _handoff_guard = self.session_handoff_lock.lock().await;

        if self.engine_preference() == EnginePreference::Native {
            return Err(SoulseekError::ProtocolFault(format!(
                "Native fallback skipped (engine forced to native): {}",
                reason
            )));
        }
        if self.active_backend_kind() == SoulseekBackendKind::Slskd && self.slskd.is_online() {
            return Ok(());
        }
        if self.is_relogged_halted() {
            return Err(SoulseekError::SessionRelogged(
                "Auto-failover halted because account was signed in elsewhere".to_string(),
            ));
        }

        let creds = self.credentials.lock().ok().and_then(|g| g.clone());
        let Some((username, password)) = creds else {
            return Err(SoulseekError::NotConnected(
                "No cached session credentials for silent fallback".to_string(),
            ));
        };

        if let Ok(mut nat) = self.guard.nat_health.lock() {
            nat.open_native_circuit(Instant::now());
        }

        // Strict Single-Session Handoff: disconnect Native -> settle -> connect Slskd.
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        self.native.disconnect().await;
        tokio::time::sleep(self.handoff_settle).await;

        let noop_cb: ProgressCallback = Arc::new(|_| {});
        let policy = self.share_policy();
        self.slskd
            .connect_and_verify(&username, &password, policy, noop_cb)
            .await?;

        self.set_active_kind(SoulseekBackendKind::Slskd);
        Ok(())
    }

    /// Cleanly disconnects whichever backend is active (called on Orchestria exit).
    pub async fn disconnect(&self) {
        let _handoff_guard = self.session_handoff_lock.lock().await;
        self.native.disconnect().await;
        self.slskd.disconnect().await;
    }

    /// Cleanly disconnects whichever backend is active with an upper timeout bound.
    pub async fn disconnect_with_timeout(&self, timeout: Duration) {
        self.session_epoch.fetch_add(1, Ordering::SeqCst);
        self.sharing_session.fetch_add(1, Ordering::SeqCst);
        if tokio::time::timeout(timeout, self.disconnect())
            .await
            .is_err()
        {
            let _ = tokio::task::spawn_blocking(
                crate::harvest::slskd::SlskdClient::stop_managed_daemon,
            )
            .await;
        }
    }

    /// Synchronous shutdown helper safe to invoke from both sync code and inside an active Tokio runtime.
    pub fn shutdown_blocking(&self) {
        let run_on_fresh_rt = || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                rt.block_on(self.disconnect_with_timeout(Duration::from_secs(2)));
            } else {
                crate::harvest::slskd::SlskdClient::stop_managed_daemon();
            }
        };

        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|s| {
                let _ = s.spawn(run_on_fresh_rt).join();
            });
        } else {
            run_on_fresh_rt();
        }
    }

    /// Checks server health and automatically detects `SessionRelogged` (halting reconnects).
    pub async fn check_server_health(&self) -> Result<SlskdServerStatus, SoulseekError> {
        let kind = self.active_backend_kind();
        let res = self.active_backend().check_server_health().await;
        if let Err(ref e) = res {
            if e.is_relogged() {
                self.relogged_halt.store(true, Ordering::SeqCst);
                self.guard.record_anomaly(
                    kind,
                    SoulseekAnomaly::SessionRelogged,
                    "HaltReconnect",
                    e.message(),
                );
            }
        }
        res
    }

    pub async fn check_login_status(&self) -> Result<SoulseekLoginStatus, SoulseekError> {
        let kind = self.active_backend_kind();
        let res = self.active_backend().check_login_status().await;
        if let Err(ref e) = res {
            if e.is_relogged() {
                self.relogged_halt.store(true, Ordering::SeqCst);
                self.guard.record_anomaly(
                    kind,
                    SoulseekAnomaly::SessionRelogged,
                    "HaltReconnect",
                    e.message(),
                );
            }
        }
        res
    }

    /// Starts a search through the global `SearchPacer` (2.5s spacing, max 3 concurrent)
    /// and promotes `Native -> slskd` silently if repeated protocol faults occur.
    pub async fn start_search(&self, query: &str) -> Result<String, SoulseekError> {
        if self.is_explicitly_logged_out() {
            return Err(SoulseekError::NotConnected(
                "Logged out of Soulseek; please sign in first".to_string(),
            ));
        }
        if self.is_relogged_halted() {
            return Err(SoulseekError::SessionRelogged(
                "Signed in elsewhere; please reconnect manually".to_string(),
            ));
        }

        // Layer 1/2: Global SearchPacer atomic slot reservation (prevents concurrent bursts).
        let delay = self
            .guard
            .pacer
            .lock()
            .ok()
            .and_then(|mut p| p.reserve_slot(Instant::now()));
        if let Some(wait) = delay {
            self.guard.record_anomaly(
                self.active_backend_kind(),
                SoulseekAnomaly::SearchBurstThrottled,
                format!("DelaySearch({}ms)", wait.as_millis()),
                format!("query={}", query),
            );
            tokio::time::sleep(wait).await;
        }

        let kind = self.active_backend_kind();
        let res = self.active_backend().start_search(query).await;
        match res {
            Ok(search_id) => {
                if let Ok(mut nat) = self.guard.nat_health.lock() {
                    nat.record_protocol_success();
                }
                let evicted = self
                    .guard
                    .pacer
                    .lock()
                    .ok()
                    .and_then(|mut p| p.record_dispatch(search_id.clone(), Instant::now()));
                if let Some(old_id) = evicted {
                    let _ = self.active_backend().delete_search(&old_id).await;
                }
                Ok(search_id)
            }
            Err(err) => {
                if err.is_relogged() {
                    self.relogged_halt.store(true, Ordering::SeqCst);
                    self.guard.record_anomaly(
                        kind,
                        SoulseekAnomaly::SessionRelogged,
                        "HaltReconnect",
                        err.message(),
                    );
                    return Err(err);
                }
                if kind == SoulseekBackendKind::Native && err.is_transport_or_protocol_fault() {
                    let should_promote = self
                        .guard
                        .nat_health
                        .lock()
                        .ok()
                        .and_then(|mut n| n.record_protocol_fault(Instant::now()))
                        .is_some();
                    if should_promote && self.engine_preference() == EnginePreference::Auto {
                        self.guard.record_anomaly(
                            kind,
                            SoulseekAnomaly::NativeProtocolFault,
                            "PromoteToSlskdFallback",
                            err.message(),
                        );
                        if self.promote_to_slskd_fallback(err.message()).await.is_ok() {
                            let sid = self.slskd.start_search(query).await?;
                            let evicted =
                                self.guard.pacer.lock().ok().and_then(|mut p| {
                                    p.record_dispatch(sid.clone(), Instant::now())
                                });
                            if let Some(old_id) = evicted {
                                let _ = self.slskd.delete_search(&old_id).await;
                            }
                            return Ok(sid);
                        }
                    }
                }
                Err(err)
            }
        }
    }

    /// Fetches search results, stripping any blacklisted peers automatically.
    pub async fn get_search_results(
        &self,
        search_id: &str,
    ) -> Result<Vec<SlskdFileResult>, SoulseekError> {
        let kind = self.active_backend_kind();
        let results = match self.active_backend().get_search_results(search_id).await {
            Ok(r) => r,
            Err(e) => {
                if e.is_relogged() {
                    self.relogged_halt.store(true, Ordering::SeqCst);
                    self.guard.record_anomaly(
                        kind,
                        SoulseekAnomaly::SessionRelogged,
                        "HaltReconnect",
                        e.message(),
                    );
                }
                return Err(e);
            }
        };
        let filtered = results
            .into_iter()
            .filter(|f| !self.guard.is_peer_blacklisted(&f.username))
            .collect();
        Ok(filtered)
    }

    /// Records the final result count of a search to detect `StrictNatWall` (2 consecutive 0-result
    /// searches) and trigger silent `Native -> slskd` promotion when appropriate.
    pub async fn record_search_completed(&self, result_count: usize) -> bool {
        if self.active_backend_kind() != SoulseekBackendKind::Native
            || self.engine_preference() != EnginePreference::Auto
        {
            return false;
        }
        let anomaly = self
            .guard
            .nat_health
            .lock()
            .ok()
            .and_then(|mut n| n.record_search_outcome(result_count, Instant::now()));
        if anomaly == Some(SoulseekAnomaly::StrictNatWall) {
            self.guard.record_anomaly(
                SoulseekBackendKind::Native,
                SoulseekAnomaly::StrictNatWall,
                "PromoteToSlskdFallback",
                "2 consecutive searches returned 0 peers",
            );
            return self
                .promote_to_slskd_fallback("Strict NAT wall detected (0 search peers)")
                .await
                .is_ok();
        }
        false
    }

    pub async fn delete_search(&self, search_id: &str) -> Result<(), SoulseekError> {
        if let Ok(mut p) = self.guard.pacer.lock() {
            p.record_finish(search_id);
        }
        self.active_backend().delete_search(search_id).await
    }

    /// Queues a download preserving `filename` verbatim (`\` separators intact) after
    /// rejecting unsafe path-traversal/empty leaf filenames.
    pub async fn queue_download(
        &self,
        username: &str,
        filename: &str,
        size: u64,
    ) -> Result<(), SoulseekError> {
        if self.is_explicitly_logged_out() {
            return Err(SoulseekError::NotConnected(
                "Logged out of Soulseek; please sign in first".to_string(),
            ));
        }
        let _ = crate::harvest::soulseek::native::safe_remote_leaf(filename)?;
        let kind = self.active_backend_kind();
        let res = self
            .active_backend()
            .queue_download(username, filename, size)
            .await;
        if let Err(ref e) = res {
            if e.is_relogged() {
                self.relogged_halt.store(true, Ordering::SeqCst);
                self.guard.record_anomaly(
                    kind,
                    SoulseekAnomaly::SessionRelogged,
                    "HaltReconnect",
                    e.message(),
                );
            }
        }
        res
    }

    pub async fn cancel_download(
        &self,
        username: &str,
        filename: &str,
    ) -> Result<(), SoulseekError> {
        if let Ok(mut s) = self.guard.stalls.lock() {
            s.clear(username, filename);
        }
        self.active_backend()
            .cancel_download(username, filename)
            .await
    }

    pub async fn get_active_transfers(&self) -> Result<Vec<SlskdTransferFile>, SoulseekError> {
        self.active_backend().get_active_transfers().await
    }

    pub async fn get_downloads_dir(&self) -> Result<String, SoulseekError> {
        self.active_backend().get_downloads_dir().await
    }

    pub async fn trigger_shares_scan(&self) -> Result<(), SoulseekError> {
        let mut scan = match self.scan.try_lock() {
            Ok(guard) => guard,
            Err(_) => return self.scan.lock().await.clone(),
        };
        let _guard = self.session_handoff_lock.lock().await;
        if !self.share_policy().is_polite() {
            return Ok(());
        }
        *scan = self.active_backend().trigger_shares_scan().await;
        scan.clone()
    }
}

#[cfg(test)]
mod runtime_safety_tests {
    use super::*;

    #[tokio::test]
    async fn test_shutdown_and_logout_blocking_safe_inside_tokio_runtime() {
        let orch = SoulseekOrchestrator::global();
        // Previously panicked with: "Cannot start a runtime from within a runtime"
        orch.logout_blocking();
        orch.shutdown_blocking();
        orch.logout_with_timeout(Duration::from_millis(200)).await;
        orch.disconnect_with_timeout(Duration::from_millis(200))
            .await;
        assert!(!orch.is_online());
    }

    #[test]
    fn test_audit_security_and_edge_case_regressions() {
        use crate::harvest::slskd::SlskdClient;
        use crate::harvest::soulseek::edge_guard::AnomalyJournal;
        use crate::harvest::soulseek::native::safe_remote_leaf;

        // 1. Path traversal / special-leaf validation
        assert_eq!(
            safe_remote_leaf(r"Music\Album\01 Track.flac").unwrap(),
            "01 Track.flac"
        );
        assert!(safe_remote_leaf(r"foo\..").is_err());
        assert!(safe_remote_leaf("..").is_err());
        assert!(safe_remote_leaf(r"trailing\").is_err());
        assert!(safe_remote_leaf("C:evil.flac").is_err());
        assert!(safe_remote_leaf("bad\0name.flac").is_err());

        // 2. Percent-encoding untrusted REST path segments
        assert_eq!(
            SlskdClient::percent_encode_path_segment("../admin?x=1#y"),
            "..%2Fadmin%3Fx%3D1%23y"
        );

        // 3. YAML quote/unquote roundtrip with special characters
        let tricky = r#"p@ss"word\with:colon"#;
        let quoted = SlskdClient::yaml_quote(tricky);
        assert_eq!(SlskdClient::yaml_unquote(&quoted), tricky);

        // 4. Secret redaction covers JSON/colon formats too
        let redacted =
            AnomalyJournal::redact_secrets(r#"{"password": "mySecret123", "x-api-key": "abc999"}"#);
        assert!(!redacted.contains("mySecret123"));
        assert!(!redacted.contains("abc999"));
    }
}
