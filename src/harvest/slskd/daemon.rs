use super::{SlskdClient, SoulseekLoginStatus};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Default)]
struct ManagedSlskdState {
    child: Option<std::process::Child>,
    api_key: Option<String>,
    port: Option<u16>,
    username: Option<String>,
}

fn managed_state() -> &'static Mutex<ManagedSlskdState> {
    static STATE: OnceLock<Mutex<ManagedSlskdState>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(ManagedSlskdState::default()))
}

pub(super) fn has_managed_child() -> bool {
    managed_state()
        .lock()
        .map(|g| g.child.is_some())
        .unwrap_or(false)
}

impl SlskdClient {
    /// Path to the PID file tracking the Orchestria-managed `slskd` daemon.
    fn pid_file_path() -> PathBuf {
        Self::config_dir().join("slskd.pid")
    }

    /// Inspects recent `slskd.log` output for Soulseek authentication rejection messages.
    pub fn detect_recent_log_auth_error() -> Option<String> {
        let content = std::fs::read_to_string(Self::daemon_log_path()).ok()?;
        Self::parse_log_auth_error(&content)
    }

    /// Pure parser for Soulseek authentication errors inside `slskd` log lines.
    pub fn parse_log_auth_error(log_content: &str) -> Option<String> {
        for line in log_content.lines().rev().take(60) {
            let lower = line.to_ascii_lowercase();
            if lower.contains("invalidpass")
                || lower.contains("invalid password")
                || lower.contains("rejected: invalidpass")
            {
                return Some("Invalid Soulseek password (server rejected login)".to_string());
            }
            if lower.contains("invalidusername") || lower.contains("invalid username") {
                return Some("Invalid Soulseek username".to_string());
            }
            if lower.contains("banned") && lower.contains("login") {
                return Some("Soulseek account/IP rejected by server".to_string());
            }
        }
        None
    }

    /// Returns the last meaningful error line from `slskd.log` for diagnostics.
    fn recent_log_tail() -> Option<String> {
        let content = std::fs::read_to_string(Self::daemon_log_path()).ok()?;
        content
            .lines()
            .rev()
            .map(|l| l.trim())
            .find(|l| !l.is_empty())
            .map(|s| s.chars().take(180).collect())
    }

    /// Returns the currently active localhost port for `slskd` (defaults to 5030).
    pub fn active_port() -> u16 {
        if let Ok(guard) = managed_state().lock() {
            if let Some(p) = guard.port {
                return p;
            }
        }
        5030
    }

    /// Automatically connects to the local `slskd` daemon, preferring Orchestria's active
    /// managed session key & port, then environment variables, then local YAML configs.
    pub fn detect_local() -> Self {
        if let Ok(guard) = managed_state().lock() {
            if let (Some(ref key), Some(port)) = (&guard.api_key, guard.port) {
                let url = format!("http://localhost:{}", port);
                return Self::new(&url, Some(key.clone()));
            }
        }

        let base_url = std::env::var("SLSKD_URL")
            .unwrap_or_else(|_| format!("http://localhost:{}", Self::active_port()));
        let mut api_key = std::env::var("SLSKD_API_KEY")
            .ok()
            .filter(|k| !k.trim().is_empty());

        if api_key.is_none() {
            let mut candidates = vec![
                Self::canonical_config_path(),
                PathBuf::from("tools/slskd/slskd.local.yml"),
                PathBuf::from("tools/slskd/slskd.yml"),
                PathBuf::from("slskd.yml"),
            ];
            if let Ok(home) = std::env::var("HOME") {
                let home_p = PathBuf::from(home);
                candidates.push(home_p.join("Projects/Orchestria/tools/slskd/slskd.local.yml"));
                candidates.push(home_p.join("Projects/Orchestria/tools/slskd/slskd.yml"));
                candidates.push(home_p.join("Library/Application Support/slskd/slskd.yml"));
                candidates.push(home_p.join(".config/slskd/slskd.yml"));
            }
            for path in candidates {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Some(key) = Self::extract_api_key_from_yaml(&content) {
                        api_key = Some(key);
                        break;
                    }
                }
            }
        }

        Self::new(&base_url, api_key)
    }

    /// Detects the configured Soulseek account username from local configuration files.
    pub fn detect_configured_username() -> Option<String> {
        if let Ok(guard) = managed_state().lock() {
            if let Some(ref u) = guard.username {
                return Some(u.clone());
            }
        }

        let mut candidates = vec![
            Self::canonical_config_path(),
            PathBuf::from("tools/slskd/slskd.local.yml"),
            PathBuf::from("tools/slskd/slskd.yml"),
            PathBuf::from("slskd.yml"),
        ];
        if let Ok(home) = std::env::var("HOME") {
            let home_p = PathBuf::from(home);
            candidates.push(home_p.join("Library/Application Support/slskd/slskd.yml"));
            candidates.push(home_p.join(".config/slskd/slskd.yml"));
        }
        candidates
            .iter()
            .filter_map(|path| std::fs::read_to_string(path).ok())
            .find_map(|content| Self::username_from_config(&content))
    }

    /// Fast non-blocking check to verify if the local `slskd` daemon is listening on its active port.
    pub fn is_daemon_online() -> bool {
        let port = Self::active_port();
        std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(150),
        )
        .is_ok()
    }

    /// Picks `preferred` (5030) if bindable on 127.0.0.1, otherwise falls back to an open port in `5032..=5050`.
    fn pick_available_port(preferred: u16) -> u16 {
        if std::net::TcpListener::bind(("127.0.0.1", preferred)).is_ok() {
            return preferred;
        }
        for port in 5032..=5050 {
            if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
                return port;
            }
        }
        preferred
    }

    /// Cleanly terminates any `slskd` daemon process spawned/tracked by Orchestria.
    pub fn stop_managed_daemon() {
        if let Ok(mut guard) = managed_state().lock() {
            if let Some(mut child) = guard.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            guard.api_key = None;
            guard.port = None;
            guard.username = None;
        }

        let pid_path = Self::pid_file_path();
        if let Ok(pid_str) = std::fs::read_to_string(&pid_path) {
            if let Ok(pid) = pid_str.trim().parse::<u32>() {
                #[cfg(unix)]
                {
                    let is_slskd = std::process::Command::new("ps")
                        .args(["-p", &pid.to_string(), "-o", "comm="])
                        .output()
                        .ok()
                        .map(|o| {
                            String::from_utf8_lossy(&o.stdout)
                                .to_ascii_lowercase()
                                .contains("slskd")
                        })
                        .unwrap_or(false);
                    if is_slskd {
                        let _ = std::process::Command::new("kill")
                            .args(["-TERM", &pid.to_string()])
                            .output();
                        std::thread::sleep(std::time::Duration::from_millis(250));
                        let _ = std::process::Command::new("kill")
                            .args(["-KILL", &pid.to_string()])
                            .output();
                    }
                }
                #[cfg(target_os = "windows")]
                {
                    let _ = std::process::Command::new("taskkill")
                        .args(["/PID", &pid.to_string(), "/F"])
                        .output();
                }
            }
            let _ = std::fs::remove_file(&pid_path);
        }
    }

    /// Ensures the local `slskd` daemon is running. If unreachable on its active port,
    /// launches the managed binary with saved credentials and auto-generated API key.
    pub fn ensure_daemon_running() -> Result<(), String> {
        if Self::is_daemon_online() {
            return Ok(());
        }

        Self::spawn_hardened_daemon()
    }

    /// Completely restarts the Soulseek daemon, terminating any managed/stale process
    /// and re-spawning with hardened memory parameters and fresh env-injected auth.
    pub fn restart_daemon() -> Result<(), String> {
        Self::stop_managed_daemon();
        #[cfg(unix)]
        {
            let _ = std::process::Command::new("pkill")
                .arg("-f")
                .arg("tools/slskd/slskd")
                .output();
            std::thread::sleep(std::time::Duration::from_millis(250));
        }

        Self::spawn_hardened_daemon()
    }

    /// Spawns the `slskd` daemon using saved credentials (if available) and hardened .NET GC limits.
    pub fn spawn_hardened_daemon() -> Result<(), String> {
        let creds = Self::detect_saved_credentials();
        match creds {
            Some((u, p)) => Self::spawn_managed_daemon_with_credentials(&u, &p),
            None => Err(
                "No Soulseek credentials configured yet. Press [A] -> [M] to sign in with your Soulseek username and password."
                    .to_string(),
            ),
        }
    }

    /// Spawns Orchestria's managed `slskd` daemon with explicit Soulseek credentials and an
    /// auto-generated API key injected directly via environment variables AND synced to
    /// `~/.config/orchestria/slskd.yml`.
    pub fn spawn_managed_daemon_with_credentials(
        username: &str,
        password: &str,
    ) -> Result<(), String> {
        let bin = crate::harvest::bootstrap::ToolResolver::resolve_slskd().ok_or_else(|| {
            "slskd daemon binary is not installed yet. Open [A] Soulseek Accounts and sign in to auto-download it."
                .to_string()
        })?;

        // Cleanly stop any previous Orchestria-managed daemon before binding the port
        Self::stop_managed_daemon();
        std::thread::sleep(std::time::Duration::from_millis(200));

        let port = Self::pick_available_port(5030);
        let api_key = Self::generate_secure_api_key();
        let cfg_path = Self::canonical_config_path();
        Self::ensure_slskd_config_at_with_key(&cfg_path, username, password, port, Some(&api_key))?;

        let local_dir = PathBuf::from("tools/slskd");
        if local_dir.is_dir() {
            let _ = Self::ensure_slskd_config_at_with_key(
                &local_dir.join("slskd.local.yml"),
                username,
                password,
                port,
                Some(&api_key),
            );
        }

        let app_dir = Self::app_data_dir();
        let _ = std::fs::create_dir_all(&app_dir);
        let log_path = Self::daemon_log_path();
        let log_file = std::fs::File::create(&log_path).ok();
        let stdout_cfg = log_file
            .as_ref()
            .and_then(|f| f.try_clone().ok())
            .map(std::process::Stdio::from)
            .unwrap_or_else(std::process::Stdio::null);
        let stderr_cfg = log_file
            .map(std::process::Stdio::from)
            .unwrap_or_else(std::process::Stdio::null);

        let mut cmd = std::process::Command::new(&bin);
        cmd.arg("--config")
            .arg(&cfg_path)
            .env("SLSKD_APP_DIR", &app_dir)
            .env("SLSKD_CONFIG", &cfg_path)
            .env("SLSKD_SLSK_USERNAME", username)
            .env("SLSKD_SLSK_PASSWORD", password)
            .env("SLSKD_API_KEY", &api_key)
            .env("SLSKD_HTTP_PORT", port.to_string())
            .env("SLSKD_NO_HTTPS", "true")
            .env("DOTNET_GCServer", "0") // Workstation GC: ~75% lower RAM usage
            .env("DOTNET_GCHeapHardLimit", "0x18000000") // 384 MB hard memory ceiling
            .env("DOTNET_GCLargeObjectHeapCompactionMode", "1")
            .env("DOTNET_EnableWriteXorExecute", "1")
            .stdin(std::process::Stdio::null())
            .stdout(stdout_cfg)
            .stderr(stderr_cfg);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to spawn slskd daemon ({}): {}", bin.display(), e))?;

        let pid = child.id();
        let _ = std::fs::create_dir_all(Self::config_dir());
        let _ = std::fs::write(Self::pid_file_path(), pid.to_string());

        // Wait up to 8 seconds for the HTTP API socket to come up, failing fast if slskd exits early
        let mut online = false;
        for _ in 0..40 {
            if let Ok(Some(exit_status)) = child.try_wait() {
                let _ = std::fs::remove_file(Self::pid_file_path());
                let tail = Self::recent_log_tail().unwrap_or_default();
                let detail = if tail.is_empty() {
                    format!("slskd exited immediately with {}", exit_status)
                } else {
                    format!("slskd exited ({}): {}", exit_status, tail)
                };
                return Err(detail);
            }
            if std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
                std::time::Duration::from_millis(120),
            )
            .is_ok()
            {
                online = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }

        if !online {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(Self::pid_file_path());
            let tail = Self::recent_log_tail().unwrap_or_default();
            if tail.is_empty() {
                return Err(format!(
                    "slskd did not respond on localhost:{} within 8s",
                    port
                ));
            }
            return Err(format!(
                "slskd failed to start on localhost:{}: {}",
                port, tail
            ));
        }

        if let Ok(mut guard) = managed_state().lock() {
            guard.child = Some(child);
            guard.api_key = Some(api_key);
            guard.port = Some(port);
            guard.username = Some(username.to_string());
        }

        Ok(())
    }

    /// Complete zero-config Soulseek login flow:
    /// 1. Saves username + password locally.
    /// 2. Auto-downloads the `slskd` binary if not installed.
    /// 3. Starts/restarts the managed `slskd` daemon with an auto-generated `SLSKD_API_KEY`.
    /// 4. Polls live Soulseek server authentication until `Valid` or a concrete login error.
    pub async fn connect_and_verify<F>(
        username: &str,
        password: &str,
        status_cb: F,
    ) -> Result<SlskdClient, String>
    where
        F: Fn(String) + Send + Sync + 'static,
    {
        let user = username.trim();
        let pass = password.trim();
        if user.is_empty() {
            return Err("Please enter a Soulseek username.".to_string());
        }
        if pass.is_empty() {
            return Err("Please enter your Soulseek password.".to_string());
        }

        status_cb("Saving Soulseek credentials...".to_string());
        let _ = crate::harvest::nicotine::NicotineConfig::save_active_account(user, Some(pass));

        if crate::harvest::bootstrap::ToolResolver::resolve_slskd().is_none() {
            status_cb("Downloading slskd daemon (one-time setup)...".to_string());
            let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            let cb_arc = std::sync::Arc::new(status_cb);
            let cb_dl = std::sync::Arc::clone(&cb_arc);
            crate::harvest::bootstrap::ToolBootstrapper::bootstrap_slskd(
                move |dl, tot| {
                    if let Some(t) = tot {
                        if t > 0 {
                            let pct = ((dl * 100) / t).min(100);
                            cb_dl(format!("Downloading slskd daemon... {}%", pct));
                        }
                    } else {
                        cb_dl(format!("Downloading slskd daemon ({} KB)...", dl / 1024));
                    }
                },
                cancel,
            )
            .await?;

            cb_arc("Starting slskd with auto-generated API key...".to_string());
            let user_owned = user.to_string();
            let pass_owned = pass.to_string();
            tokio::task::spawn_blocking(move || {
                Self::spawn_managed_daemon_with_credentials(&user_owned, &pass_owned)
            })
            .await
            .map_err(|e| format!("Daemon launcher task failed: {}", e))??;

            return Self::poll_until_verified(user, move |m| cb_arc(m)).await;
        }

        status_cb("Starting slskd with auto-generated API key...".to_string());
        let user_owned = user.to_string();
        let pass_owned = pass.to_string();
        tokio::task::spawn_blocking(move || {
            Self::spawn_managed_daemon_with_credentials(&user_owned, &pass_owned)
        })
        .await
        .map_err(|e| format!("Daemon launcher task failed: {}", e))??;

        Self::poll_until_verified(user, status_cb).await
    }

    async fn poll_until_verified<F>(username: &str, status_cb: F) -> Result<SlskdClient, String>
    where
        F: Fn(String),
    {
        let client = Self::detect_local();
        status_cb(format!(
            "Authenticating '{}' with Soulseek server...",
            username
        ));

        let mut last_state = String::from("Connecting");
        for attempt in 0..30 {
            match client.check_login_status().await {
                Ok(SoulseekLoginStatus::Valid) => {
                    status_cb(format!(
                        "Verified & connected to Soulseek as '{}'!",
                        username
                    ));
                    return Ok(client);
                }
                Ok(SoulseekLoginStatus::InvalidCredentials(reason)) => {
                    return Err(format!("Soulseek login rejected: {}", reason));
                }
                Ok(SoulseekLoginStatus::Connecting) => {
                    last_state = "Connecting to server.slsknet.org".to_string();
                }
                Ok(SoulseekLoginStatus::Offline) => {
                    if let Some(auth_err) = Self::detect_recent_log_auth_error() {
                        return Err(auth_err);
                    }
                    last_state = "Waiting for Soulseek server handshake".to_string();
                }
                Err(err) => {
                    if err.contains("401") || err.contains("403") {
                        return Err(format!("Local slskd API authentication failed ({})", err));
                    }
                    last_state = err;
                }
            }

            if attempt == 6 || attempt == 14 || attempt == 22 {
                status_cb(format!("Authenticating '{}' ({})...", username, last_state));
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }

        if let Some(auth_err) = Self::detect_recent_log_auth_error() {
            return Err(auth_err);
        }
        Err(format!(
            "Timed out verifying Soulseek login ({}). Check username/password or network.",
            last_state
        ))
    }
}
