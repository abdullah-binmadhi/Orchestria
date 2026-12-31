//! Managed `slskd` Backend Adapter (`Option 1` — Automatic Silent Fallback).
//!
//! Wraps the existing verified `SlskdClient` (auto-bootstrap, env-injected `SLSKD_API_KEY`,
//! free-port selection, live login verification) behind the unified `SoulseekBackend` trait.

use crate::harvest::slskd::{
    SlskdClient, SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use crate::harvest::soulseek::backend::{
    BoxFuture, ProgressCallback, SharePolicy, SharingSnapshot, SoulseekBackend,
    SoulseekBackendKind, SoulseekError,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub struct SlskdBackend {
    client: Mutex<Option<SlskdClient>>,
    online: AtomicBool,
    sharing: Mutex<SharingSnapshot>,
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
            sharing: Mutex::new(SharingSnapshot::default()),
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

    async fn read_sharing(&self, preview: bool) -> Result<SharingSnapshot, SoulseekError> {
        let client = self.current_client();
        let (options, app, shares, transfers) = tokio::join!(
            client.sharing_data("options"),
            client.sharing_data("application"),
            client.sharing_data("shares"),
            client.transfers("uploads"),
        );
        let options = options.map_err(Self::map_err)?;
        let app = app.map_err(Self::map_err)?;
        let shares = shares.map_err(Self::map_err)?;
        let mut report = self.sharing.lock().unwrap().clone();
        let previous_folders = report.folders.clone();
        let state = &app["shares"];
        let roots = shares["local"]
            .as_array()
            .ok_or_else(|| Self::map_err("slskd share list unavailable".into()))?;
        report.folders = roots
            .iter()
            .filter_map(|root| {
                if root["isExcluded"].as_bool() == Some(true) {
                    return None;
                }
                root["localPath"].as_str().map(str::to_owned)
            })
            .collect();
        let counts = state["directories"]
            .as_u64()
            .zip(state["files"].as_u64())
            .map(|(dirs, files)| (dirs as u32, files as u32));
        let scanning = state["scanning"].as_bool() == Some(true)
            || state["scanPending"].as_bool() == Some(true);
        let ready = state["ready"].as_bool() == Some(true) && !scanning;
        if ready
            && (report.scanning || report.counts != counts || report.folders != previous_folders)
        {
            report.files = None;
            report.counts = counts;
            if !report.folders.is_empty() {
                report.last_scan = Some(std::time::SystemTime::now());
            }
        }
        report.scanning = scanning;
        report.port = options["soulseek"]["listenPort"]
            .as_u64()
            .and_then(|p| u16::try_from(p).ok());
        report.slots = options["transfers"]["upload"]["slots"]
            .as_u64()
            .map(|n| n as usize);
        report.error = if state["faulted"].as_bool() == Some(true)
            || state["cancelled"].as_bool() == Some(true)
        {
            Some("slskd scan failed".to_string())
        } else if app["pendingRestart"].as_bool() == Some(true) {
            Some("Restart slskd to apply changes. Transfers will be interrupted.".to_string())
        } else {
            None
        };
        let configured = options["shares"]["directories"].as_array();
        let filtered = options["shares"]["filters"]
            .as_array()
            .is_some_and(|filters| {
                filters
                    .iter()
                    .any(|f| f.as_str() == Some(SlskdClient::PART_FILTER))
            });
        report.effective = match configured {
            Some(dirs)
                if dirs.is_empty() && roots.is_empty() && counts.is_some_and(|(_, n)| n == 0) =>
            {
                Some(SharePolicy::Off)
            }
            Some(dirs)
                if filtered
                    && dirs.len() == 1
                    && report.folders.len() == 1
                    && dirs[0].as_str() == Some(report.folders[0].as_str()) =>
            {
                Some(SharePolicy::Polite {
                    dir: report.folders[0].clone().into(),
                    max_slots: report.slots.unwrap_or_default(),
                    max_kbps: 0,
                })
            }
            _ => None,
        };
        report.uploads = transfers.ok().map(|list| {
            list.into_iter()
                .map(|t| {
                    use soulseek_rs::UploadStatus;
                    let state = t.state.to_ascii_lowercase();
                    let status = if state.contains("succeeded") {
                        UploadStatus::Completed
                    } else if state.contains("cancelled") {
                        UploadStatus::Cancelled
                    } else if state.contains("completed")
                        || state.contains("errored")
                        || state.contains("rejected")
                    {
                        UploadStatus::Failed(t.state)
                    } else if state.contains("queued") {
                        UploadStatus::Queued(0)
                    } else {
                        UploadStatus::InProgress
                    };
                    soulseek_rs::UploadInfo {
                        username: t.username,
                        filename: t.filename,
                        size: t.size,
                        bytes_sent: t.bytes_transferred,
                        speed_bytes_per_sec: t.average_speed,
                        status,
                    }
                })
                .collect()
        });
        report.occupied = report.uploads.as_ref().map_or(0, |uploads| {
            uploads
                .iter()
                .filter(|u| u.status == soulseek_rs::UploadStatus::InProgress)
                .count()
        });
        if preview && ready && report.files.is_none() {
            let listing = client
                .sharing_data("shares/contents")
                .await
                .map_err(Self::map_err)?;
            let mut paths = Vec::new();
            for dir in listing
                .as_array()
                .ok_or_else(|| Self::map_err("slskd file listing unavailable".into()))?
            {
                let Some(name) = dir["name"].as_str() else {
                    continue;
                };
                if let Some(files) = dir["files"].as_array() {
                    paths.extend(files.iter().filter_map(|file| {
                        file["filename"]
                            .as_str()
                            .map(|leaf| format!("{name}\\{leaf}"))
                    }));
                }
            }
            paths.sort_unstable();
            report.files = Some(paths.into());
        }
        *self.sharing.lock().unwrap() = report.clone();
        Ok(report)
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
                    *self.sharing.lock().unwrap() = SharingSnapshot::default();
                    if let Ok(mut guard) = self.client.lock() {
                        *guard = Some(ext);
                    }
                    self.online.store(true, Ordering::SeqCst);
                    on_progress(format!("Connected to Soulseek as '{}'!", u));
                    return Ok(());
                }
            }

            let pre_dir = match &share_policy {
                SharePolicy::Polite { dir, .. } if dir.is_dir() => Some(dir.as_path()),
                _ => None,
            };
            let _ = SlskdClient::apply_share_policy_to_config(pre_dir);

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
                    *self.sharing.lock().unwrap() = SharingSnapshot::default();
                    if let Ok(mut guard) = self.client.lock() {
                        *guard = Some(client);
                    }
                    self.online.store(true, Ordering::SeqCst);
                    let missing =
                        matches!(&share_policy, SharePolicy::Polite { dir, .. } if !dir.is_dir());
                    if let Err(e) = self
                        .set_share_policy(if missing {
                            SharePolicy::Off
                        } else {
                            share_policy
                        })
                        .await
                    {
                        self.disconnect().await;
                        return Err(e);
                    }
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
            *self.sharing.lock().unwrap() = SharingSnapshot::default();
        })
    }

    fn is_online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    fn check_server_health<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<SlskdServerStatus, SoulseekError>> {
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
        Box::pin(async move { client.cancel_download(&u, &f).await.map_err(Self::map_err) })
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

    fn sharing_snapshot(
        &self,
        preview: bool,
    ) -> BoxFuture<'_, Result<SharingSnapshot, SoulseekError>> {
        Box::pin(async move {
            if !self.is_online() {
                return Ok(SharingSnapshot::default());
            }
            self.read_sharing(preview).await
        })
    }

    fn trigger_shares_scan(&self) -> BoxFuture<'_, Result<(), SoulseekError>> {
        Box::pin(async move {
            if !self.is_online() || Self::has_external_env_config() {
                return Ok(());
            }
            self.current_client()
                .trigger_shares_scan()
                .await
                .map_err(Self::map_err)?;
            let mut state = self.sharing.lock().unwrap();
            state.files = None;
            state.scanning = true;
            Ok(())
        })
    }

    fn set_share_policy(&self, policy: SharePolicy) -> BoxFuture<'_, Result<(), SoulseekError>> {
        Box::pin(async move {
            if Self::has_external_env_config() {
                return Err(Self::map_err(
                    "External slskd manages its own shares".into(),
                ));
            }
            let dir = match &policy {
                SharePolicy::Polite { dir, .. } => Some(dir.as_path()),
                SharePolicy::Off => None,
            };
            SlskdClient::apply_share_policy_to_config(dir).map_err(Self::map_err)?;
            if !self.is_online() {
                return Ok(());
            }
            if let Some(path) = dir {
                if !path.is_dir() {
                    return Err(SoulseekError::Io(format!(
                        "Missing folder {}",
                        path.display()
                    )));
                }
            }
            let mut requested_scan = false;
            for _ in 0..20 {
                if !requested_scan {
                    let _ = self.trigger_shares_scan().await;
                    requested_scan = true;
                }
                let report = self.read_sharing(false).await?;
                let applied = match (&report.effective, dir) {
                    (Some(SharePolicy::Off), None) => true,
                    (Some(SharePolicy::Polite { dir, .. }), Some(wanted)) => dir == wanted,
                    _ => false,
                };
                if let Some(error) = report.error {
                    return Err(Self::map_err(error));
                }
                if applied && !report.scanning && report.counts.is_some() {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            Err(Self::map_err(
                "slskd change unconfirmed. Restart when idle to avoid interrupting transfers."
                    .into(),
            ))
        })
    }
}
