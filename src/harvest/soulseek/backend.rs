//! Unified Soulseek backend trait, policy types, and typed errors.
//!
//! Both the pure-Rust Native backend (`soulseek-rs-lib`, Option 3) and the
//! managed `slskd` backend (Option 1) implement `SoulseekBackend` so
//! `SoulseekOrchestrator` can transparently switch between them while keeping
//! the rest of Orchestria completely backend-agnostic.

use crate::harvest::slskd::{
    SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

/// Boxed `Send` future alias used by `SoulseekBackend` methods (avoids extra macro crates).
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Optional thread-safe progress callback used during login/connection.
pub type ProgressCallback = Arc<dyn Fn(String) + Send + Sync>;

/// Which underlying Soulseek protocol engine is currently handling a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SoulseekBackendKind {
    /// Pure-Rust native Soulseek protocol client (`soulseek-rs-lib`).
    #[default]
    Native,
    /// Managed `slskd` daemon over local HTTP API.
    Slskd,
}

impl fmt::Display for SoulseekBackendKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Native => write!(f, "native"),
            Self::Slskd => write!(f, "slskd"),
        }
    }
}

/// Power-user / developer preference for backend selection (`:slsk-engine`).
/// Normal users stay on `Auto` (Native primary with silent `slskd` fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum EnginePreference {
    #[default]
    Auto,
    Native,
    Slskd,
}

impl EnginePreference {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "native" => Some(Self::Native),
            "slskd" => Some(Self::Slskd),
            _ => None,
        }
    }
}

impl fmt::Display for EnginePreference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => write!(f, "auto"),
            Self::Native => write!(f, "native"),
            Self::Slskd => write!(f, "slskd"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareSettings {
    pub policy: SharePolicy,
    pub slots: usize,
    pub preferred_port: u16,
    /// Total across all native uploads. Zero means unlimited.
    pub upload_kib_per_sec: u32,
}

impl Default for ShareSettings {
    fn default() -> Self {
        Self {
            policy: SharePolicy::default_polite(),
            slots: SharePolicy::DEFAULT_MAX_SLOTS,
            preferred_port: 2234,
            upload_kib_per_sec: 0,
        }
    }
}

impl ShareSettings {
    pub const MAX_UPLOAD_KIB_PER_SEC: u32 = 1_000_000;

    pub fn set_slots(&mut self, slots: usize) {
        self.slots = slots.clamp(1, 4);
        if let SharePolicy::Polite { max_slots, .. } = &mut self.policy {
            *max_slots = self.slots;
        }
    }

    pub fn toggle(&mut self) {
        self.policy = self.policy.toggled();
        self.set_slots(self.slots);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SharingSnapshot {
    pub backend: SoulseekBackendKind,
    pub session: u64,
    pub username: Option<String>,
    pub online: bool,
    pub effective: Option<SharePolicy>,
    pub folders: Vec<String>,
    pub counts: Option<(u32, u32)>,
    pub last_scan: Option<std::time::SystemTime>,
    pub scanning: bool,
    pub error: Option<String>,
    pub port: Option<u16>,
    pub preferred_port: Option<u16>,
    pub slots: Option<usize>,
    pub upload_kib_per_sec: Option<u32>,
    pub occupied: usize,
    pub uploads: Option<Vec<soulseek_rs::UploadInfo>>,
    pub files: Option<Arc<[String]>>,
    pub local_listener: Option<bool>,
    pub local_route: Option<std::net::IpAddr>,
}

/// User-controlled sharing policy persisted in `~/.config/orchestria/soulseek.ini`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SharePolicy {
    /// Read-only polite sharing (default) — prevents 0-file anti-leech bans from audiophile peers.
    Polite {
        dir: PathBuf,
        max_slots: usize,
        max_kbps: u32,
    },
    /// Download-only mode — shares nothing with the Soulseek network.
    Off,
}

impl Default for SharePolicy {
    fn default() -> Self {
        Self::default_polite()
    }
}

impl SharePolicy {
    pub const DEFAULT_MAX_SLOTS: usize = 2;
    pub const DEFAULT_MAX_KBPS: u32 = 250;

    /// Returns the default `~/Music` directory used for Polite Sharing.
    pub fn default_music_dir() -> PathBuf {
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            PathBuf::from(home).join("Music")
        } else {
            PathBuf::from("Music")
        }
    }

    pub fn default_polite() -> Self {
        Self::Polite {
            dir: Self::default_music_dir(),
            max_slots: Self::DEFAULT_MAX_SLOTS,
            max_kbps: Self::DEFAULT_MAX_KBPS,
        }
    }

    pub fn is_polite(&self) -> bool {
        matches!(self, Self::Polite { .. })
    }

    pub fn toggled(&self) -> Self {
        match self {
            Self::Polite { .. } => Self::Off,
            Self::Off => Self::default_polite(),
        }
    }

    pub fn to_ini_value(&self) -> &'static str {
        match self {
            Self::Polite { .. } => "polite",
            Self::Off => "off",
        }
    }

    pub fn from_ini_value(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "false" | "0" => Self::Off,
            _ => Self::default_polite(),
        }
    }

    pub fn ui_label(&self) -> String {
        match self {
            Self::Polite { dir, max_slots, .. } => {
                let dir_display = if let Ok(home) =
                    std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))
                {
                    let s = dir.to_string_lossy();
                    if let Some(rest) = s.strip_prefix(&home) {
                        format!("~{}", rest)
                    } else {
                        s.into_owned()
                    }
                } else {
                    dir.to_string_lossy().into_owned()
                };
                format!(
                    "Polite ({}, {} slot{})",
                    dir_display,
                    max_slots,
                    if *max_slots == 1 { "" } else { "s" }
                )
            }
            Self::Off => "Off (Download-Only)".to_string(),
        }
    }
}

/// Typed Soulseek error so the edge-case detector can distinguish auth rejections,
/// relog kicks, peer rejections, and backend transport faults deterministically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoulseekError {
    /// Server rejected username or password (`INVALIDPASS` / `INVALIDUSERNAME`).
    /// Guardrail: 0 retries, never fall back to another backend.
    InvalidCredentials(String),
    /// Another Soulseek client logged into the same username (`SessionLoss::Displaced`).
    /// Guardrail: halt auto-reconnect immediately.
    SessionRelogged(String),
    /// Backend is not connected to the Soulseek server.
    NotConnected(String),
    /// Native protocol or transport failure eligible for silent `slskd` promotion.
    ProtocolFault(String),
    /// `slskd` daemon HTTP / auth / port conflict error.
    DaemonError {
        status: Option<u16>,
        message: String,
    },
    /// Peer rejected the queued file (banned, file not shared, leech filter, etc.).
    PeerRejected { username: String, reason: String },
    /// Operation timed out waiting for server or peer.
    Timeout(String),
    /// Filesystem or local I/O error.
    Io(String),
    /// Generic fallback error.
    Other(String),
}

impl SoulseekError {
    pub fn is_auth_rejection(&self) -> bool {
        matches!(self, Self::InvalidCredentials(_))
    }

    pub fn is_relogged(&self) -> bool {
        matches!(self, Self::SessionRelogged(_))
    }

    pub fn is_transport_or_protocol_fault(&self) -> bool {
        matches!(
            self,
            Self::ProtocolFault(_) | Self::Timeout(_) | Self::NotConnected(_)
        )
    }

    pub fn message(&self) -> &str {
        match self {
            Self::InvalidCredentials(m)
            | Self::SessionRelogged(m)
            | Self::NotConnected(m)
            | Self::ProtocolFault(m)
            | Self::Timeout(m)
            | Self::Io(m)
            | Self::Other(m) => m,
            Self::DaemonError { message, .. } => message,
            Self::PeerRejected { reason, .. } => reason,
        }
    }
}

impl fmt::Display for SoulseekError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCredentials(m) => write!(f, "{}", m),
            Self::SessionRelogged(m) => write!(f, "Signed in elsewhere: {}", m),
            Self::NotConnected(m) => write!(f, "Soulseek not connected: {}", m),
            Self::ProtocolFault(m) => write!(f, "Soulseek protocol fault: {}", m),
            Self::DaemonError {
                status: Some(s),
                message,
            } => {
                write!(f, "slskd error (HTTP {}): {}", s, message)
            }
            Self::DaemonError {
                status: None,
                message,
            } => write!(f, "slskd error: {}", message),
            Self::PeerRejected { username, reason } => {
                write!(f, "Peer '{}' rejected transfer: {}", username, reason)
            }
            Self::Timeout(m) => write!(f, "Soulseek timeout: {}", m),
            Self::Io(m) => write!(f, "Soulseek I/O error: {}", m),
            Self::Other(m) => write!(f, "{}", m),
        }
    }
}

impl std::error::Error for SoulseekError {}

/// Unified asynchronous Soulseek engine trait implemented by both
/// `NativeSoulseekBackend` (Option 3) and `SlskdBackend` (Option 1),
/// as well as mock backends in the fault-injection chaos test suite.
pub trait SoulseekBackend: Send + Sync {
    fn kind(&self) -> SoulseekBackendKind;

    /// Connects and verifies credentials live against `server.slsknet.org`.
    fn connect_and_verify<'a>(
        &'a self,
        username: &'a str,
        password: &'a str,
        share_policy: SharePolicy,
        on_progress: ProgressCallback,
    ) -> BoxFuture<'a, Result<(), SoulseekError>>;

    /// Cleanly disconnects from the Soulseek server and releases local ports.
    fn disconnect<'a>(&'a self) -> BoxFuture<'a, ()>;

    /// Fast non-blocking check indicating whether this backend currently believes it is online.
    fn is_online(&self) -> bool;

    /// Queries the current server connection/login status.
    fn check_server_health<'a>(&'a self)
        -> BoxFuture<'a, Result<SlskdServerStatus, SoulseekError>>;

    /// Returns high-level login status (Valid, InvalidCredentials, Connecting, Offline).
    fn check_login_status<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<SoulseekLoginStatus, SoulseekError>>;

    /// Starts a Soulseek network search and returns an opaque search ID.
    fn start_search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<String, SoulseekError>>;

    /// Polls accumulated file search results for a running search ID.
    fn get_search_results<'a>(
        &'a self,
        search_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SlskdFileResult>, SoulseekError>>;

    /// Stops and cleans up a search ID.
    fn delete_search<'a>(&'a self, search_id: &'a str) -> BoxFuture<'a, Result<(), SoulseekError>>;

    /// Queues a download using the peer's exact verbatim raw filename (preserving `\` separators).
    fn queue_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
        size: u64,
    ) -> BoxFuture<'a, Result<(), SoulseekError>>;

    /// Cancels an active or queued download and removes any `.part` file.
    fn cancel_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
    ) -> BoxFuture<'a, Result<(), SoulseekError>>;

    /// Returns a snapshot of active/recent downloads in `SlskdTransferFile` format.
    fn get_active_transfers<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Vec<SlskdTransferFile>, SoulseekError>>;

    /// Returns the local filesystem directory where completed downloads are stored.
    fn get_downloads_dir<'a>(&'a self) -> BoxFuture<'a, Result<String, SoulseekError>>;

    fn set_preferred_port(&self, _port: u16) {}

    fn can_keep_sharing(&self) -> bool {
        false
    }

    fn resume(&self) -> BoxFuture<'_, Result<Option<String>, SoulseekError>> {
        Box::pin(async { Ok(None) })
    }

    fn keep_sharing(&self) -> BoxFuture<'_, Result<(), SoulseekError>> {
        Box::pin(async {
            Err(SoulseekError::Other(
                "Background sharing unavailable".into(),
            ))
        })
    }

    fn set_upload_limit(&self, _kib_per_sec: u32) -> BoxFuture<'_, Result<(), SoulseekError>> {
        Box::pin(async { Ok(()) })
    }

    fn sharing_snapshot(
        &self,
        _preview: bool,
    ) -> BoxFuture<'_, Result<SharingSnapshot, SoulseekError>> {
        Box::pin(async { Ok(SharingSnapshot::default()) })
    }

    /// Triggers a refresh of shared directories (no-op when `SharePolicy::Off`).
    fn trigger_shares_scan<'a>(&'a self) -> BoxFuture<'a, Result<(), SoulseekError>>;

    /// Applies an updated `SharePolicy` (`Polite` or `Off`) live to the backend.
    fn set_share_policy<'a>(
        &'a self,
        policy: SharePolicy,
    ) -> BoxFuture<'a, Result<(), SoulseekError>>;
}
