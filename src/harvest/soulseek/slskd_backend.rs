//! Managed `slskd` Backend Adapter (`Option 1` — Automatic Silent Fallback).
//!
//! Wraps the existing verified `SlskdClient` (auto-bootstrap, env-injected `SLSKD_API_KEY`,
//! free-port selection, live login verification) behind the unified `SoulseekBackend` trait.

use crate::harvest::slskd::{
    SlskdClient, SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use crate::harvest::soulseek::backend::{
    BoxFuture, ProgressCallback, SharePolicy, SoulseekBackend, SoulseekBackendKind, SoulseekError,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub struct SlskdBackend {
    client: Mutex<Option<SlskdClient>>,
    online: AtomicBool,
}

impl Default for SlskdBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SlskdBackend {
    pub fn new() -> Self {
        Self {
            client: Mutex::new(None),
            online: AtomicBool::new(false),
        }
    }

    /// Returns the active `SlskdClient`, falling back to `SlskdClient::detect_local()` if an
    /// external `SLSKD_URL`/`SLSKD_API_KEY` or already-running daemon exists.
    fn current_client(&self) -> SlskdClient {
        if let Ok(guard) = self.client.lock() {
            if let Some(ref c) = *guard {
                return c.clone();
            }
        }
        SlskdClient::detect_local()
    }

    /// Returns true if the user explicitly configured an external `slskd` via environment variables.
    pub fn has_external_env_config() -> bool {
        std::env::var("SLSKD_URL")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_some()
            && std::env::var("SLSKD_API_KEY")
                .ok()
                .filter(|v| !v.trim().is_empty())
                .is_some()
    }

    fn map_err(err: String) -> SoulseekError {
        let lower = err.to_ascii_lowercase();
        if lower.contains("invalidpass")
            || lower.contains("invalid password")
            || lower.contains("invalid soulseek password")
            || lower.contains("invalid username")
            || lower.contains("invalidusername")
            || lower.contains("login rejected")
        {
            return SoulseekError::InvalidCredentials(err);
        }
        if lower.contains("401") || lower.contains("unauthorized") {
            return SoulseekError::DaemonError {
                status: Some(401),
                message: err,
            };
        }
        if lower.contains("403") || lower.contains("forbidden") {
            return SoulseekError::DaemonError {
                status: Some(403),
                message: err,
            };
        }
        if lower.contains("timed out") || lower.contains("timeout") {
            return SoulseekError::Timeout(err);
        }
        if lower.contains("unreachable") {
            return SoulseekError::NotConnected(err);
        }
        SoulseekError::DaemonError {
            status: None,
            message: err,
        }
    }
}

impl SoulseekBackend for SlskdBackend {
    fn kind(&self) -> SoulseekBackendKind {
        SoulseekBackendKind::Slskd
    }

    fn connect_and_verify<'a>(
        &'a self,
        username: &'a str,
        password: &'a str,
        share_policy: SharePolicy,
        on_progress: ProgressCallback,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let u = username.to_string();
        let p = password.to_string();
        Box::pin(async move {
            // If the user explicitly set SLSKD_URL + SLSKD_API_KEY in their environment and it is
            // already logged in, reuse it directly without spawning a second daemon.
            if Self::has_external_env_config() {
                let ext = SlskdClient::detect_local();
                if let Ok(SoulseekLoginStatus::Valid) = ext.check_login_status().await {
                    if let Ok(mut guard) = self.client.lock() {
                        *guard = Some(ext);
                    }
                    self.online.store(true, Ordering::SeqCst);
                    on_progress(format!("Connected to Soulseek as '{}'!", u));
                    return Ok(());
                }
            }

            let cb = on_progress.clone();
            let u_cb = u.clone();
            let res = SlskdClient::connect_and_verify(&u, &p, move |msg| {
                // Keep UI messages engine-agnostic for normal users.
                let clean = if msg.to_ascii_lowercase().contains("slskd") {
                    format!("Connecting to Soulseek as '{}'...", u_cb)
                } else {
                    msg
                };
                cb(clean);
            })
            .await;

            match res {
                Ok(client) => {
                    // Sync the user's SharePolicy into slskd.yml and refresh shares if Polite.
                    let share_dir = match &share_policy {
                        SharePolicy::Polite { dir, .. } => Some(dir.as_path()),
                        SharePolicy::Off => None,
                    };
                    let _ = SlskdClient::apply_share_policy_to_config(share_dir);
                    if share_dir.is_some() {
                        let _ = client.trigger_shares_scan().await;
                    }
                    if let Ok(mut guard) = self.client.lock() {
                        *guard = Some(client);
                    }
                    self.online.store(true, Ordering::SeqCst);
                    Ok(())
                }
                Err(e) => {
                    self.online.store(false, Ordering::SeqCst);
                    Err(Self::map_err(e))
                }
            }
        })
    }

    fn disconnect<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let _ = tokio::task::spawn_blocking(SlskdClient::stop_managed_daemon).await;
            if let Ok(mut guard) = self.client.lock() {
                *guard = None;
            }
            self.online.store(false, Ordering::SeqCst);
        })
    }

    fn is_online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    fn check_server_health<'a>(&'a self) -> BoxFuture<'a, Result<SlskdServerStatus, SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move {
            let status = client.check_server_health().await.map_err(Self::map_err)?;
            self.online.store(status.is_logged_in, Ordering::SeqCst);
            Ok(status)
        })
    }

    fn check_login_status<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<SoulseekLoginStatus, SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move {
            let status = client.check_login_status().await.map_err(Self::map_err)?;
            self.online.store(status.is_valid(), Ordering::SeqCst);
            Ok(status)
        })
    }

    fn start_search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<String, SoulseekError>> {
        let client = self.current_client();
        let q = query.to_string();
        Box::pin(async move { client.start_search(&q).await.map_err(Self::map_err) })
    }

    fn get_search_results<'a>(
        &'a self,
        search_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SlskdFileResult>, SoulseekError>> {
        let client = self.current_client();
        let id = search_id.to_string();
        Box::pin(async move { client.get_search_results(&id).await.map_err(Self::map_err) })
    }

    fn delete_search<'a>(&'a self, search_id: &'a str) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let client = self.current_client();
        let id = search_id.to_string();
        Box::pin(async move { client.delete_search(&id).await.map_err(Self::map_err) })
    }

    fn queue_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
        size: u64,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let client = self.current_client();
        let u = username.to_string();
        let f = filename.to_string();
        Box::pin(async move {
            client
                .queue_download(&u, &f, size)
                .await
                .map_err(Self::map_err)
        })
    }

    fn cancel_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let client = self.current_client();
        let u = username.to_string();
        let f = filename.to_string();
        Box::pin(async move {
            client
                .cancel_download(&u, &f)
                .await
                .map_err(Self::map_err)
        })
    }

    fn get_active_transfers<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Vec<SlskdTransferFile>, SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move { client.get_active_transfers().await.map_err(Self::map_err) })
    }

    fn get_downloads_dir<'a>(&'a self) -> BoxFuture<'a, Result<String, SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move {
            let dir = client.get_downloads_dir().await;
            Ok(dir.to_string_lossy().into_owned())
        })
    }

    fn trigger_shares_scan<'a>(&'a self) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move { client.trigger_shares_scan().await.map_err(Self::map_err) })
    }

    fn set_share_policy<'a>(
        &'a self,
        policy: SharePolicy,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let client = self.current_client();
        Box::pin(async move {
            let share_dir = match &policy {
                SharePolicy::Polite { dir, .. } => Some(dir.as_path()),
                SharePolicy::Off => None,
            };
            let _ = SlskdClient::apply_share_policy_to_config(share_dir);
            if share_dir.is_some() && self.is_online() {
                let _ = client.trigger_shares_scan().await;
            }
            Ok(())
        })
    }
}
