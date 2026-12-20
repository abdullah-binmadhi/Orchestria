//! Pure-Rust Native Soulseek Backend (`Option 3`, powered by `soulseek-rs-lib` v22).
//!
//! Runs `soulseek_rs::Client` inside a single-owner background actor thread bridged to
//! async callers over bounded channels, providing:
//! - Instant login (<0.5s) and ~10 MB RAM footprint without an external daemon binary
//! - Live Polite Sharing toggle (`~/Music`, read-only, 1 upload slot) or Download-Only (`Off`)
//! - Exact verbatim `\` peer filename preservation and standard Soulseek attribute parsing
//! - Two-stage non-blocking mid-stream Spectral v2 probing (`1.5 MB` & `5.0 MB` on `.part` files)
//!   that calls `cancel_download` immediately on `SpectralConfidence::ConfirmedFake`

use crate::harvest::slskd::{
    SlskdClient, SlskdFileResult, SlskdServerStatus, SlskdTransferFile, SoulseekLoginStatus,
};
use crate::harvest::soulseek::backend::{
    BoxFuture, ProgressCallback, SharePolicy, SoulseekBackend, SoulseekBackendKind, SoulseekError,
};
use crate::harvest::spectral::{self, SpectralAnalysisResult, SpectralConfidence};
use soulseek_rs::{Client, ClientSettings, DownloadStatus, SessionLoss, SoulseekRs};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Stage 1 mid-stream `.part` probe threshold (`1.5 MB`).
const MID_STREAM_STAGE1_BYTES: u64 = 1_500_000;

/// Stage 2 mid-stream `.part` probe threshold (`5.0 MB`, used only if Stage 1 was `Inconclusive`).
const MID_STREAM_STAGE2_BYTES: u64 = 5_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProbeStage {
    Pending,
    ProbingStage1,
    WaitingStage2,
    ProbingStage2,
    DoneAuthentic,
    DoneInconclusive,
    AbortedFake(u32),
}

#[derive(Debug, Clone)]
struct TrackedDownload {
    username: String,
    filename: String,
    downloads_dir: PathBuf,
    started_at: std::time::SystemTime,
    probe_stage: ProbeStage,
    abort_reason: Option<String>,
    last_probe: Option<SpectralAnalysisResult>,
}

enum ActorCmd {
    Connect {
        username: String,
        password: String,
        share_policy: SharePolicy,
        downloads_dir: PathBuf,
        on_progress: ProgressCallback,
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    Disconnect {
        reply: tokio::sync::oneshot::Sender<()>,
    },
    CheckHealth {
        reply: tokio::sync::oneshot::Sender<Result<SlskdServerStatus, SoulseekError>>,
    },
    CheckLoginStatus {
        reply: tokio::sync::oneshot::Sender<Result<SoulseekLoginStatus, SoulseekError>>,
    },
    StartSearch {
        query: String,
        reply: tokio::sync::oneshot::Sender<Result<String, SoulseekError>>,
    },
    GetSearchResults {
        search_id: String,
        reply: tokio::sync::oneshot::Sender<Result<Vec<SlskdFileResult>, SoulseekError>>,
    },
    DeleteSearch {
        search_id: String,
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    QueueDownload {
        username: String,
        filename: String,
        size: u64,
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    CancelDownload {
        username: String,
        filename: String,
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    GetActiveTransfers {
        reply: tokio::sync::oneshot::Sender<Result<Vec<SlskdTransferFile>, SoulseekError>>,
    },
    GetDownloadsDir {
        reply: tokio::sync::oneshot::Sender<Result<String, SoulseekError>>,
    },
    SetSharePolicy {
        policy: SharePolicy,
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    TriggerSharesScan {
        reply: tokio::sync::oneshot::Sender<Result<(), SoulseekError>>,
    },
    ProbeFinished {
        username: String,
        filename: String,
        stage: u8,
        result: Result<SpectralAnalysisResult, String>,
    },
}

/// Pure-Rust Native Soulseek backend backed by a single-owner `soulseek-rs-lib` actor thread.
pub struct NativeSoulseekBackend {
    cmd_tx: Mutex<Sender<ActorCmd>>,
    online: Arc<AtomicBool>,
}

impl Default for NativeSoulseekBackend {
    fn default() -> Self {
        Self::new(default_native_downloads_dir())
    }
}

/// Default downloads directory for the Native backend (mirrors Orchestria's managed downloads dir).
pub fn default_native_downloads_dir() -> PathBuf {
    let dir = SlskdClient::app_data_dir().join("downloads");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Routes `soulseek-rs-lib`'s internal logger to a rotating file (`<app_data_dir>/soulseek.log`)
/// at `LogLevel::Error` so malformed peer frames or peer disconnect warnings can NEVER write
/// raw `[WARN] [client]` text to stderr over the active Ratatui TUI canvas.
pub fn init_quiet_soulseek_logger() -> PathBuf {
    static QUIET_LOGGER_PATH: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    QUIET_LOGGER_PATH
        .get_or_init(|| {
            let dir = SlskdClient::app_data_dir();
            let _ = std::fs::create_dir_all(&dir);
            let log_path = std::env::var_os("LOG_FILE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    let p = dir.join("soulseek.log");
                    std::env::set_var("LOG_FILE", &p);
                    p
                });
            soulseek_rs::utils::logger::init();
            soulseek_rs::utils::logger::set_log_level(soulseek_rs::utils::logger::LogLevel::Error);
            log_path
        })
        .clone()
}

impl NativeSoulseekBackend {
    pub fn new(downloads_dir: PathBuf) -> Self {
        let _ = init_quiet_soulseek_logger();
        let _ = std::fs::create_dir_all(&downloads_dir);
        let (tx, rx) = mpsc::channel::<ActorCmd>();
        let online = Arc::new(AtomicBool::new(false));
        let online_flag = online.clone();
        let tx_for_probes = tx.clone();

        std::thread::Builder::new()
            .name("orchestria-slsk-native".to_string())
            .spawn(move || {
                run_native_actor(rx, tx_for_probes, online_flag, downloads_dir);
            })
            .expect("failed to spawn NativeSoulseekActor thread");

        Self {
            cmd_tx: Mutex::new(tx),
            online,
        }
    }

    async fn send_cmd<T>(
        &self,
        make: impl FnOnce(tokio::sync::oneshot::Sender<T>) -> ActorCmd,
    ) -> Result<T, SoulseekError> {
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        {
            let guard = self
                .cmd_tx
                .lock()
                .map_err(|_| SoulseekError::ProtocolFault("Native actor lock poisoned".into()))?;
            guard
                .send(make(reply_tx))
                .map_err(|_| SoulseekError::ProtocolFault("Native Soulseek actor stopped".into()))?;
        }
        reply_rx
            .await
            .map_err(|_| SoulseekError::ProtocolFault("Native Soulseek actor dropped reply".into()))
    }
}

fn is_lossless_remote_name(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    lower.ends_with(".flac")
        || lower.ends_with(".wav")
        || lower.ends_with(".aiff")
        || lower.ends_with(".aif")
        || lower.ends_with(".alac")
}

/// Validates that a peer-supplied remote Soulseek filename yields a single safe leaf filename
/// (rejects empty names, `.`, `..`, NUL bytes, path traversal, or Windows drive-relative leaves).
pub fn safe_remote_leaf(remote_filename: &str) -> Result<String, SoulseekError> {
    if remote_filename.contains('\0') {
        return Err(SoulseekError::ProtocolFault(
            "Rejected remote filename containing NUL byte".to_string(),
        ));
    }
    let leaf = remote_filename
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or("");
    if leaf.is_empty() || leaf == "." || leaf == ".." || leaf.contains(':') {
        return Err(SoulseekError::ProtocolFault(format!(
            "Rejected unsafe remote filename leaf: '{}'",
            remote_filename
        )));
    }
    let mut comps = Path::new(leaf).components();
    match (comps.next(), comps.next()) {
        (Some(std::path::Component::Normal(_)), None) => Ok(leaf.to_string()),
        _ => Err(SoulseekError::ProtocolFault(format!(
            "Rejected path-traversal remote filename: '{}'",
            remote_filename
        ))),
    }
}

/// Locates the growing `.part` file written by `soulseek-rs-lib` (`{basename}.{8hex}.part` or `{basename}.part`),
/// filtering out stale leftover `.part` files from earlier peers using `started_at`.
fn find_part_file(
    downloads_dir: &Path,
    remote_filename: &str,
    started_at: std::time::SystemTime,
) -> Option<PathBuf> {
    let basename = safe_remote_leaf(remote_filename).ok()?;
    let min_mtime = started_at
        .checked_sub(Duration::from_secs(2))
        .unwrap_or(std::time::UNIX_EPOCH);

    let direct = downloads_dir.join(format!("{}.part", basename));
    if direct.is_file() {
        let fresh = direct
            .metadata()
            .and_then(|m| m.modified())
            .map(|mt| mt >= min_mtime)
            .unwrap_or(true);
        if fresh {
            return Some(direct);
        }
    }

    let prefix = format!("{}.", basename);
    if let Ok(entries) = std::fs::read_dir(downloads_dir) {
        let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if name_str.starts_with(&prefix) && name_str.ends_with(".part") {
                if let Ok(meta) = entry.metadata() {
                    let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                    if mtime >= min_mtime && best.as_ref().map(|(b, _)| mtime > *b).unwrap_or(true) {
                        best = Some((mtime, entry.path()));
                    }
                }
            }
        }
        if let Some((_, path)) = best {
            return Some(path);
        }
    }
    None
}

fn share_dirs_for_policy(policy: &SharePolicy) -> (Vec<String>, usize) {
    match policy {
        SharePolicy::Polite { dir, max_slots, .. } => {
            let dirs = if dir.is_dir() {
                vec![dir.to_string_lossy().into_owned()]
            } else {
                Vec::new()
            };
            (dirs, (*max_slots).max(1))
        }
        SharePolicy::Off => (Vec::new(), 1),
    }
}

fn map_login_error(err: SoulseekRs) -> SoulseekError {
    match err {
        SoulseekRs::LoginRejected { reason, detail } => {
            let upper = reason.to_ascii_uppercase();
            let friendly = match upper.as_str() {
                "INVALIDPASS" => {
                    "Invalid Soulseek password (server rejected login)".to_string()
                }
                "INVALIDUSERNAME" => match detail.as_deref() {
                    Some(d) if !d.is_empty() => format!("Invalid Soulseek username ({})", d),
                    _ => "Invalid Soulseek username".to_string(),
                },
                "EMPTYPASSWORD" => "Soulseek password cannot be empty".to_string(),
                _ => {
                    return SoulseekError::ProtocolFault(format!(
                        "Soulseek server rejected native client ({})",
                        reason
                    ));
                }
            };
            SoulseekError::InvalidCredentials(friendly)
        }
        SoulseekRs::AuthenticationFailed => {
            SoulseekError::InvalidCredentials("Soulseek authentication failed".to_string())
        }
        SoulseekRs::Timeout => {
            SoulseekError::Timeout("Timed out waiting for Soulseek server handshake".to_string())
        }
        SoulseekRs::ConnectionClosed | SoulseekRs::NotConnected => {
            SoulseekError::ProtocolFault("Native Soulseek connection closed unexpectedly".to_string())
        }
        SoulseekRs::NetworkError(e) => {
            SoulseekError::ProtocolFault(format!("Native Soulseek network error: {}", e))
        }
        other => SoulseekError::ProtocolFault(other.to_string()),
    }
}

fn run_native_actor(
    rx: mpsc::Receiver<ActorCmd>,
    self_tx: Sender<ActorCmd>,
    online_flag: Arc<AtomicBool>,
    mut downloads_dir: PathBuf,
) {
    let _ = init_quiet_soulseek_logger();

    let mut client: Option<Client> = None;
    let mut active_searches: HashMap<String, String> = HashMap::new(); // search_id -> query
    let mut search_seq: u64 = 0;
    let mut tracked_downloads: HashMap<(String, String), TrackedDownload> = HashMap::new();
    let mut current_share_policy = SharePolicy::default_polite();

    while let Ok(cmd) = rx.recv() {
        let step_res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            handle_native_cmd(
                cmd,
                &mut client,
                &mut active_searches,
                &mut search_seq,
                &mut tracked_downloads,
                &mut current_share_policy,
                &mut downloads_dir,
                &self_tx,
                &online_flag,
            );
        }));
        if step_res.is_err() {
            // Isolate any unexpected panic inside peer/protocol handling so the actor thread
            // stays alive and subsequent commands/reconnects remain healthy.
            if let Some(mut c) = client.take() {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.disconnect()));
            }
            online_flag.store(false, Ordering::SeqCst);
        }
    }

    // Clean teardown when actor channel closes.
    if let Some(mut c) = client.take() {
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| c.disconnect()));
    }
    online_flag.store(false, Ordering::SeqCst);
}

#[allow(clippy::too_many_arguments)]
fn handle_native_cmd(
    cmd: ActorCmd,
    client: &mut Option<Client>,
    active_searches: &mut HashMap<String, String>,
    search_seq: &mut u64,
    tracked_downloads: &mut HashMap<(String, String), TrackedDownload>,
    current_share_policy: &mut SharePolicy,
    downloads_dir: &mut PathBuf,
    self_tx: &Sender<ActorCmd>,
    online_flag: &Arc<AtomicBool>,
) {
    match cmd {
            ActorCmd::Connect {
                username,
                password,
                share_policy,
                downloads_dir: dl_dir,
                on_progress,
                reply,
            } => {
                // Cleanly disconnect any prior session BEFORE opening a new one (prevents Relogged).
                if let Some(mut old) = client.take() {
                    old.disconnect();
                }
                online_flag.store(false, Ordering::SeqCst);
                active_searches.clear();
                tracked_downloads.clear();
                downloads_dir.clear();
                downloads_dir.push(&dl_dir);
                let _ = std::fs::create_dir_all(&downloads_dir);
                *current_share_policy = share_policy.clone();

                on_progress(format!("Connecting to Soulseek as '{}'...", username));

                let (shared_dirs, max_slots) = share_dirs_for_policy(&share_policy);

                let build_client = |port: u16| {
                    let mut settings = ClientSettings::new(username.clone(), password.clone());
                    settings.enable_listen = true;
                    settings.listen_port = port;
                    settings.shared_directories = shared_dirs.clone();
                    settings.accept_children = false;
                    let c = Client::with_settings(settings);
                    c.set_upload_slots(max_slots);
                    c
                };

                // Prefer port 2234; if already in use (e.g. Nicotine+ running), fall back to OS ephemeral port (0).
                let mut candidate = build_client(2234);
                let connect_res = match candidate.connect() {
                    Ok(()) => Ok(()),
                    Err(SoulseekRs::NetworkError(ref io_err))
                        if io_err.kind() == std::io::ErrorKind::AddrInUse =>
                    {
                        candidate = build_client(0);
                        candidate.connect()
                    }
                    Err(e) => Err(e),
                };

                if let Err(e) = connect_res {
                    let _ = reply.send(Err(map_login_error(e)));
                    return;
                }

                on_progress(format!("Verifying '{}' with Soulseek server...", username));
                match candidate.login() {
                    Ok(true) => {
                        online_flag.store(true, Ordering::SeqCst);
                        *client = Some(candidate);
                        on_progress(format!("Verified & connected as '{}'!", username));
                        let _ = reply.send(Ok(()));
                    }
                    Ok(false) => {
                        candidate.disconnect();
                        let _ = reply.send(Err(SoulseekError::InvalidCredentials(
                            "Invalid Soulseek username or password".to_string(),
                        )));
                    }
                    Err(e) => {
                        candidate.disconnect();
                        let _ = reply.send(Err(map_login_error(e)));
                    }
                }
            }

            ActorCmd::Disconnect { reply } => {
                if let Some(mut c) = client.take() {
                    c.disconnect();
                }
                online_flag.store(false, Ordering::SeqCst);
                active_searches.clear();
                tracked_downloads.clear();
                let _ = reply.send(());
            }

            ActorCmd::CheckHealth { reply } => {
                let res = match client.as_ref() {
                    None => Ok(SlskdServerStatus {
                        address: Some("server.slsknet.org".to_string()),
                        ip_end_point: None,
                        state: Some("Disconnected".to_string()),
                        is_connected: false,
                        is_connecting: false,
                        is_logged_in: false,
                        is_logging_in: false,
                    }),
                    Some(c) => match c.session_loss() {
                        Some(SessionLoss::Displaced) => {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Another client logged into this Soulseek account".to_string(),
                            ))
                        }
                        Some(SessionLoss::Disconnected) => {
                            online_flag.store(false, Ordering::SeqCst);
                            Ok(SlskdServerStatus {
                                address: Some("server.slsknet.org".to_string()),
                                ip_end_point: None,
                                state: Some("Disconnected".to_string()),
                                is_connected: false,
                                is_connecting: false,
                                is_logged_in: false,
                                is_logging_in: false,
                            })
                        }
                        None => Ok(SlskdServerStatus {
                            address: Some("server.slsknet.org".to_string()),
                            ip_end_point: c
                                .listen_port()
                                .map(|p| format!("0.0.0.0:{}", p)),
                            state: Some("Connected, LoggedIn".to_string()),
                            is_connected: true,
                            is_connecting: false,
                            is_logged_in: true,
                            is_logging_in: false,
                        }),
                    },
                };
                let _ = reply.send(res);
            }

            ActorCmd::CheckLoginStatus { reply } => {
                let res = match client.as_ref() {
                    None => Ok(SoulseekLoginStatus::Offline),
                    Some(c) => match c.session_loss() {
                        Some(SessionLoss::Displaced) => {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Signed in elsewhere".to_string(),
                            ))
                        }
                        Some(SessionLoss::Disconnected) => {
                            online_flag.store(false, Ordering::SeqCst);
                            Ok(SoulseekLoginStatus::Offline)
                        }
                        None => Ok(SoulseekLoginStatus::Valid),
                    },
                };
                let _ = reply.send(res);
            }

            ActorCmd::StartSearch { query, reply } => {
                let res = match client.as_ref() {
                    None => Err(SoulseekError::NotConnected(
                        "Not connected to Soulseek".to_string(),
                    )),
                    Some(c) => {
                        if let Some(SessionLoss::Displaced) = c.session_loss() {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Signed in elsewhere".to_string(),
                            ))
                        } else if let Some(SessionLoss::Disconnected) = c.session_loss() {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::ProtocolFault(
                                "Native Soulseek session disconnected".to_string(),
                            ))
                        } else {
                            // Duration::ZERO dispatches the FileSearch packet immediately and
                            // lets peer replies accumulate asynchronously in `c.get_search_results`.
                            match c.search_with_cancel(&query, Duration::ZERO, None) {
                                Ok(_) => {
                                    *search_seq += 1;
                                    let id = format!("native-{}", *search_seq);
                                    active_searches.insert(id.clone(), query);
                                    Ok(id)
                                }
                                Err(e) => Err(map_login_error(e)),
                            }
                        }
                    }
                };
                let _ = reply.send(res);
            }

            ActorCmd::GetSearchResults { search_id, reply } => {
                let res = match client.as_ref() {
                    None => Err(SoulseekError::NotConnected(
                        "Not connected to Soulseek".to_string(),
                    )),
                    Some(c) => {
                        if let Some(SessionLoss::Displaced) = c.session_loss() {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Account signed in from another Soulseek client".to_string(),
                            ))
                        } else {
                            let query = active_searches
                                .get(&search_id)
                                .cloned()
                                .unwrap_or_else(|| search_id.clone());
                            let raw_results = c.get_search_results(&query);
                            let mut out = Vec::new();
                            for sr in raw_results {
                                // `soulseek-rs-lib` already parses only public unlocked files;
                                // preserve `file.name` verbatim (keeping raw `\` path separators).
                                let upload_speed = Some(sr.speed as u64);
                                let queue_length = if sr.slots > 0 { 0 } else { 1 };
                                for f in sr.files {
                                    let bitrate = f.attribs.get(&0).copied();
                                    let sample_rate = f.attribs.get(&4).copied();
                                    let bit_depth = f.attribs.get(&5).copied();
                                    out.push(SlskdFileResult {
                                        username: sr.username.clone(),
                                        filename: f.name,
                                        size: f.size,
                                        bitrate,
                                        sample_rate,
                                        bit_depth,
                                        upload_speed,
                                        queue_length,
                                        probed_verdict: None,
                                    });
                                }
                            }
                            Ok(out)
                        }
                    }
                };
                let _ = reply.send(res);
            }

            ActorCmd::DeleteSearch { search_id, reply } => {
                if let Some(query) = active_searches.remove(&search_id) {
                    if let Some(c) = client.as_ref() {
                        let _ = c.forget_search(&query);
                    }
                }
                let _ = reply.send(Ok(()));
            }

            ActorCmd::QueueDownload {
                username,
                filename,
                size,
                reply,
            } => {
                let res = match client.as_ref() {
                    None => Err(SoulseekError::NotConnected(
                        "Not connected to Soulseek".to_string(),
                    )),
                    Some(c) => {
                        if let Some(SessionLoss::Displaced) = c.session_loss() {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Account signed in from another Soulseek client".to_string(),
                            ))
                        } else if let Err(e) = safe_remote_leaf(&filename) {
                            Err(e)
                        } else {
                            let _ = std::fs::create_dir_all(&downloads_dir);
                            let dl_dir_str = downloads_dir.to_string_lossy().into_owned();
                            // Cancel any active transfer BEFORE removing stale record so two peers never share a `.part`.
                            let _ = c.cancel_download(&username, &filename);
                            let _ = c.remove_download(&username, &filename);
                            match c.download(filename.clone(), username.clone(), size, dl_dir_str) {
                                Ok((_dl, _rx)) => {
                                    tracked_downloads.insert(
                                        (username.clone(), filename.clone()),
                                        TrackedDownload {
                                            username,
                                            filename,
                                            downloads_dir: downloads_dir.clone(),
                                            started_at: std::time::SystemTime::now(),
                                            probe_stage: ProbeStage::Pending,
                                            abort_reason: None,
                                            last_probe: None,
                                        },
                                    );
                                    Ok(())
                                }
                                Err(e) => Err(map_login_error(e)),
                            }
                        }
                    }
                };
                let _ = reply.send(res);
            }

            ActorCmd::CancelDownload {
                username,
                filename,
                reply,
            } => {
                if let Some(c) = client.as_ref() {
                    let _ = c.cancel_download(&username, &filename);
                }
                tracked_downloads.remove(&(username, filename));
                let _ = reply.send(Ok(()));
            }

            ActorCmd::GetActiveTransfers { reply } => {
                let res = match client.as_ref() {
                    None => Ok(Vec::new()),
                    Some(c) => {
                        if let Some(SessionLoss::Displaced) = c.session_loss() {
                            online_flag.store(false, Ordering::SeqCst);
                            Err(SoulseekError::SessionRelogged(
                                "Account signed in from another Soulseek client".to_string(),
                            ))
                        } else {
                        let downloads = c.get_all_downloads();
                        let mut out = Vec::with_capacity(downloads.len());

                        for dl in downloads {
                            let key = (dl.username.clone(), dl.filename.clone());
                            let bytes = dl.bytes_downloaded();
                            let speed = dl.speed_bytes_per_sec();
                            let pct = if dl.size > 0 {
                                ((bytes as f64 / dl.size as f64) * 100.0).clamp(0.0, 100.0) as f32
                            } else if matches!(dl.status, DownloadStatus::Completed) {
                                100.0
                            } else {
                                0.0
                            };

                            // Trigger two-stage non-blocking mid-stream Spectral v2 probe on growing `.part` FLACs.
                            if matches!(dl.status, DownloadStatus::InProgress { .. })
                                && is_lossless_remote_name(&dl.filename)
                            {
                                if let Some(track) = tracked_downloads.get_mut(&key) {
                                    let trigger_stage = match track.probe_stage {
                                        ProbeStage::Pending if bytes >= MID_STREAM_STAGE1_BYTES => {
                                            track.probe_stage = ProbeStage::ProbingStage1;
                                            Some(1u8)
                                        }
                                        ProbeStage::WaitingStage2
                                            if bytes >= MID_STREAM_STAGE2_BYTES =>
                                        {
                                            track.probe_stage = ProbeStage::ProbingStage2;
                                            Some(2u8)
                                        }
                                        _ => None,
                                    };

                                    if let Some(stage) = trigger_stage {
                                        if let Some(part_path) =
                                            find_part_file(&track.downloads_dir, &track.filename, track.started_at)
                                        {
                                            let tx_cb = self_tx.clone();
                                            let u = track.username.clone();
                                            let f = track.filename.clone();
                                            std::thread::spawn(move || {
                                                let probe_res =
                                                    spectral::analyze_partial_file(&part_path);
                                                let _ = tx_cb.send(ActorCmd::ProbeFinished {
                                                    username: u,
                                                    filename: f,
                                                    stage,
                                                    result: probe_res,
                                                });
                                            });
                                        } else {
                                            // `.part` file not yet visible — allow retry on next poll.
                                            track.probe_stage = if stage == 1 {
                                                ProbeStage::Pending
                                            } else {
                                                ProbeStage::WaitingStage2
                                            };
                                        }
                                    }
                                }
                            }

                            let state_str = if let Some(reason) = tracked_downloads
                                .get(&key)
                                .and_then(|t| t.abort_reason.as_ref())
                            {
                                reason.clone()
                            } else {
                                match &dl.status {
                                    DownloadStatus::Queued => match dl.queue_position {
                                        Some(pos) => format!("Queued, Remotely (Q:{})", pos),
                                        None => "Queued, Remotely".to_string(),
                                    },
                                    DownloadStatus::InProgress { .. } => "InProgress".to_string(),
                                    DownloadStatus::Paused { .. } => "Paused".to_string(),
                                    DownloadStatus::Completed => {
                                        "Completed, Succeeded".to_string()
                                    }
                                    DownloadStatus::Cancelled => {
                                        "Completed, Cancelled".to_string()
                                    }
                                    DownloadStatus::Failed(Some(r)) => {
                                        format!("Completed, Rejected: {}", r)
                                    }
                                    DownloadStatus::Failed(None) => {
                                        "Completed, Errored".to_string()
                                    }
                                    DownloadStatus::TimedOut => "Completed, TimedOut".to_string(),
                                }
                            };

                            out.push(SlskdTransferFile {
                                username: dl.username,
                                filename: dl.filename,
                                size: dl.size,
                                state: state_str,
                                bytes_transferred: bytes,
                                percent_complete: pct,
                                average_speed: speed,
                                remaining_time: None,
                            });
                        }

                        Ok(out)
                        }
                    }
                };
                let _ = reply.send(res);
            }

            ActorCmd::ProbeFinished {
                username,
                filename,
                stage,
                result,
            } => {
                let key = (username.clone(), filename.clone());
                if let Some(track) = tracked_downloads.get_mut(&key) {
                    match result {
                        Ok(analysis) => {
                            let cutoff_u32 = analysis.cutoff_freq_hz.round() as u32;
                            track.last_probe = Some(analysis.clone());
                            match analysis.confidence {
                                SpectralConfidence::ConfirmedFake => {
                                    // Abort mid-stream immediately and remove `.part` (or completed fake file on race)!
                                    if let Some(c) = client.as_ref() {
                                        let _ = c.cancel_download(&username, &filename);
                                    }
                                    if let Ok(leaf) = safe_remote_leaf(&filename) {
                                        let finished_fake = track.downloads_dir.join(&leaf);
                                        if finished_fake.is_file() {
                                            let _ = std::fs::remove_file(&finished_fake);
                                        }
                                    }
                                    if let Some(part_path) = find_part_file(
                                        &track.downloads_dir,
                                        &track.filename,
                                        track.started_at,
                                    ) {
                                        let _ = std::fs::remove_file(part_path);
                                    }
                                    track.probe_stage = ProbeStage::AbortedFake(cutoff_u32);
                                    track.abort_reason = Some(format!(
                                        "Completed, Rejected: Fake lossless aborted mid-stream (~{:.1} kHz cliff)",
                                        analysis.cutoff_freq_hz / 1000.0
                                    ));
                                }
                                SpectralConfidence::ConfirmedAuthentic => {
                                    track.probe_stage = ProbeStage::DoneAuthentic;
                                }
                                SpectralConfidence::Inconclusive => {
                                    track.probe_stage = if stage == 1 {
                                        ProbeStage::WaitingStage2
                                    } else {
                                        ProbeStage::DoneInconclusive
                                    };
                                }
                            }
                        }
                        Err(_) => {
                            // Partial header wasn't decodable yet; defer to Stage 2 or post-download check.
                            track.probe_stage = if stage == 1 {
                                ProbeStage::WaitingStage2
                            } else {
                                ProbeStage::DoneInconclusive
                            };
                        }
                    }
                }
            }

            ActorCmd::GetDownloadsDir { reply } => {
                let _ = reply.send(Ok(downloads_dir.to_string_lossy().into_owned()));
            }

            ActorCmd::SetSharePolicy { policy, reply } => {
                *current_share_policy = policy.clone();
                let (dirs, max_slots) = share_dirs_for_policy(&policy);
                let res = if let Some(c) = client.as_ref() {
                    c.set_upload_slots(max_slots);
                    c.set_shared_directories(dirs)
                        .map_err(map_login_error)
                } else {
                    Ok(())
                };
                let _ = reply.send(res);
            }

            ActorCmd::TriggerSharesScan { reply } => {
                let (dirs, max_slots) = share_dirs_for_policy(current_share_policy);
                let res = if let Some(c) = client.as_ref() {
                    c.set_upload_slots(max_slots);
                    c.set_shared_directories(dirs)
                        .map_err(map_login_error)
                } else {
                    Ok(())
                };
                let _ = reply.send(res);
            }
        }
}

impl SoulseekBackend for NativeSoulseekBackend {
    fn kind(&self) -> SoulseekBackendKind {
        SoulseekBackendKind::Native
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
        let dl_dir = default_native_downloads_dir();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::Connect {
                username: u,
                password: p,
                share_policy,
                downloads_dir: dl_dir,
                on_progress,
                reply,
            })
            .await?
        })
    }

    fn disconnect<'a>(&'a self) -> BoxFuture<'a, ()> {
        Box::pin(async move {
            let _ = self
                .send_cmd(|reply| ActorCmd::Disconnect { reply })
                .await;
        })
    }

    fn is_online(&self) -> bool {
        self.online.load(Ordering::SeqCst)
    }

    fn check_server_health<'a>(&'a self) -> BoxFuture<'a, Result<SlskdServerStatus, SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::CheckHealth { reply })
                .await?
        })
    }

    fn check_login_status<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<SoulseekLoginStatus, SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::CheckLoginStatus { reply })
                .await?
        })
    }

    fn start_search<'a>(&'a self, query: &'a str) -> BoxFuture<'a, Result<String, SoulseekError>> {
        let q = query.to_string();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::StartSearch { query: q, reply })
                .await?
        })
    }

    fn get_search_results<'a>(
        &'a self,
        search_id: &'a str,
    ) -> BoxFuture<'a, Result<Vec<SlskdFileResult>, SoulseekError>> {
        let id = search_id.to_string();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::GetSearchResults {
                search_id: id,
                reply,
            })
            .await?
        })
    }

    fn delete_search<'a>(&'a self, search_id: &'a str) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let id = search_id.to_string();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::DeleteSearch {
                search_id: id,
                reply,
            })
            .await?
        })
    }

    fn queue_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
        size: u64,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let u = username.to_string();
        let f = filename.to_string();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::QueueDownload {
                username: u,
                filename: f,
                size,
                reply,
            })
            .await?
        })
    }

    fn cancel_download<'a>(
        &'a self,
        username: &'a str,
        filename: &'a str,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        let u = username.to_string();
        let f = filename.to_string();
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::CancelDownload {
                username: u,
                filename: f,
                reply,
            })
            .await?
        })
    }

    fn get_active_transfers<'a>(
        &'a self,
    ) -> BoxFuture<'a, Result<Vec<SlskdTransferFile>, SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::GetActiveTransfers { reply })
                .await?
        })
    }

    fn get_downloads_dir<'a>(&'a self) -> BoxFuture<'a, Result<String, SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::GetDownloadsDir { reply })
                .await?
        })
    }

    fn trigger_shares_scan<'a>(&'a self) -> BoxFuture<'a, Result<(), SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::TriggerSharesScan { reply })
                .await?
        })
    }

    fn set_share_policy<'a>(
        &'a self,
        policy: SharePolicy,
    ) -> BoxFuture<'a, Result<(), SoulseekError>> {
        Box::pin(async move {
            self.send_cmd(|reply| ActorCmd::SetSharePolicy { policy, reply })
                .await?
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_init_quiet_soulseek_logger_routes_to_file_at_error_level() {
        let log_path = init_quiet_soulseek_logger();
        assert!(
            log_path.ends_with("soulseek.log") || std::env::var_os("LOG_FILE").is_some(),
            "Expected soulseek log file path, got {:?}",
            log_path
        );
        assert_eq!(
            soulseek_rs::utils::logger::log_level(),
            soulseek_rs::utils::logger::LogLevel::Error,
            "Soulseek logger must stay at Error level so peer disconnect warnings never spam stderr"
        );
    }
}
