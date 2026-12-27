//! Asynchronous Soulseek / Slskd API Client for Orchestria.
//! Interacts with Slskd daemon to search lossless flac/wav files and monitor transfers.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdFileResult {
    pub username: String,
    pub filename: String,
    pub size: u64,
    #[serde(alias = "bitRate")]
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub upload_speed: Option<u64>,
    #[serde(default)]
    pub queue_length: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probed_verdict: Option<crate::harvest::spectral::SpectralAnalysisResult>,
}

impl SlskdFileResult {
    pub fn is_flac(&self) -> bool {
        self.filename.to_lowercase().ends_with(".flac")
    }

    pub fn is_wav(&self) -> bool {
        self.filename.to_lowercase().ends_with(".wav")
    }

    pub fn format_tag(&self) -> &'static str {
        let lower = self.filename.to_lowercase();
        if lower.ends_with(".flac") {
            "FLAC"
        } else if lower.ends_with(".wav") {
            "WAV"
        } else if lower.ends_with(".alac") || lower.ends_with(".m4a") {
            "ALAC"
        } else if lower.ends_with(".aiff") || lower.ends_with(".aif") {
            "AIFF"
        } else if lower.ends_with(".mp3") {
            "MP3"
        } else if lower.ends_with(".ogg") {
            "OGG"
        } else {
            "AUDIO"
        }
    }

    pub fn formatted_size(&self) -> String {
        let mb = (self.size as f64) / (1024.0 * 1024.0);
        format!("{:.1} MB", mb)
    }

    pub fn formatted_resolution(&self) -> String {
        let depth_str = match self.bit_depth {
            Some(d) if d > 0 => format!("{}-bit", d),
            _ => {
                if self.is_flac() || self.is_wav() {
                    "Lossless".to_string()
                } else {
                    "16-bit".to_string()
                }
            }
        };
        let rate_str = match self.sample_rate {
            Some(sr) if sr > 0 => {
                if sr % 1000 == 0 {
                    format!("{}kHz", sr / 1000)
                } else {
                    format!("{:.1}kHz", (sr as f32) / 1000.0)
                }
            }
            _ => "44.1kHz".to_string(),
        };
        format!("{}/{}", depth_str, rate_str)
    }

    pub fn formatted_bitrate(&self) -> String {
        match self.bitrate {
            Some(b) if b > 0 => format!("{} kbps", b),
            _ => {
                if self.is_flac() {
                    "VBR Lossless".to_string()
                } else if self.is_wav() {
                    "1411 kbps".to_string()
                } else {
                    "Lossless".to_string()
                }
            }
        }
    }

    pub fn evaluate_authenticity(&self) -> crate::harvest::nicotine::AuthenticityBadge {
        if let Some(ref probed) = self.probed_verdict {
            return match probed.verdict {
                crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes
                | crate::harvest::spectral::QualityVerdict::TrueLosslessCD
                    if !probed.is_upsampled_hires =>
                {
                    crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(
                        (probed.cutoff_freq_hz / 1000.0).round() as u32,
                    )
                }
                crate::harvest::spectral::QualityVerdict::FakeLossless(hz)
                    if probed.confidence
                        == crate::harvest::spectral::SpectralConfidence::ConfirmedFake =>
                {
                    crate::harvest::nicotine::AuthenticityBadge::ProbedFake(hz / 1000)
                }
                _ => crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(
                    probed.evidence_summary(),
                ),
            };
        }

        let lower_path = self.filename.to_lowercase();
        let suspect_tokens = [
            "transcode",
            "upscale",
            "upscaled",
            "lossy to flac",
            "youtube",
            "yt-dlp",
            "128k to flac",
            "converted",
            "webrip 128",
            "soundclick",
            "webrip",
            "spotify-rip",
            "spotdl",
            "aac2flac",
            "mp3toflac",
            "opus2flac",
            "fake flac",
            "fakeflac",
            "lossy-master",
            "rip from youtube",
            "re-encoded",
            "192k to flac",
            "256k to flac",
            "320k to flac",
        ];
        for token in suspect_tokens {
            if lower_path.contains(token) {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Path contains '{}'",
                    token
                ));
            }
        }

        let is_lossless = self.is_flac()
            || self.is_wav()
            || lower_path.ends_with(".alac")
            || lower_path.ends_with(".aiff")
            || lower_path.ends_with(".aif");

        let sample_rate = self.sample_rate.unwrap_or(44100);
        let bit_depth = self.bit_depth.unwrap_or(16);
        let br = self.bitrate.unwrap_or(0);
        let mb = (self.size as f64) / (1024.0 * 1024.0);

        if is_lossless {
            if (br == 128 || br == 160 || br == 192 || br == 256 || br == 320)
                && mb > 0.0
                && mb < 18.0
            {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Lossless container reports exact lossy bitrate of {} kbps",
                    br
                ));
            }
            if br > 0 && br < 500 && mb > 0.0 && mb < 15.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for true lossless audio",
                    br
                ));
            }
            if self.is_flac() && mb > 0.0 && mb < 4.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "File size ({:.1} MB) is too small to contain true lossless audio",
                    mb
                ));
            }
            if self.is_wav() && mb > 0.0 && mb < 8.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "WAV size ({:.1} MB) is too small for uncompressed PCM audio",
                    mb
                ));
            }
        }

        if bit_depth >= 24 || sample_rate >= 88200 {
            if br > 0 && br < 1200 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for genuine {}/{}",
                    br, bit_depth, sample_rate
                ));
            }
            return crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(
                bit_depth,
                sample_rate / 1000,
            );
        }

        if sample_rate == 44100 && bit_depth == 16 {
            if br > 0 && br < 400 && mb > 0.0 && mb < 12.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is too low for Red Book CD FLAC",
                    br
                ));
            }
            return crate::harvest::nicotine::AuthenticityBadge::GenuineCD;
        }

        if is_lossless {
            crate::harvest::nicotine::AuthenticityBadge::PlausibleLossless
        } else {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(
                "Lossy container format".to_string(),
            )
        }
    }

    pub fn evaluate_speed_tier(&self) -> crate::harvest::nicotine::SpeedTier {
        let speed_kb = self
            .upload_speed
            .map(|s| (s as f32) / 1024.0)
            .unwrap_or(0.0);
        let q = self.queue_length as usize;
        if q > 4 || (speed_kb > 0.0 && speed_kb < 300.0) {
            crate::harvest::nicotine::SpeedTier::CongestedQueue
        } else if speed_kb >= 1500.0 && q <= 1 {
            crate::harvest::nicotine::SpeedTier::HighSpeedPeer
        } else if speed_kb >= 400.0 && q <= 3 {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        } else if speed_kb > 0.0 {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        } else {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        }
    }

    pub fn formatted_eta(&self) -> String {
        let speed_kbytes_sec = self
            .upload_speed
            .map(|s| (s as f64) / 1024.0)
            .unwrap_or(1000.0);
        let size_kb = (self.size as f64) / 1024.0;
        let secs = (size_kb / speed_kbytes_sec.max(1.0)).round() as u64;
        let base_eta = if secs <= 3 {
            "ETA: ~3s".to_string()
        } else if secs < 60 {
            format!("ETA: ~{}s", secs)
        } else {
            format!("ETA: ~{}m {}s", secs / 60, secs % 60)
        };

        if self.queue_length > 0 {
            format!("{} (Q:{})", base_eta, self.queue_length)
        } else {
            base_eta
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdTransferFile {
    pub username: String,
    pub filename: String,
    pub size: u64,
    pub state: String,
    pub bytes_transferred: u64,
    pub percent_complete: f32,
    pub average_speed: f64,
    pub remaining_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdDownloadStatus {
    pub username: String,
    pub filename: String,
    pub percent: f32,
    pub speed_bytes_per_sec: u64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdServerStatus {
    pub address: Option<String>,
    pub ip_end_point: Option<String>,
    pub state: Option<String>,
    #[serde(default)]
    pub is_connected: bool,
    #[serde(default)]
    pub is_connecting: bool,
    #[serde(default)]
    pub is_logged_in: bool,
    #[serde(default)]
    pub is_logging_in: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdApplicationInfo {
    pub user: Option<SlskdUserInfo>,
    pub server: Option<SlskdServerStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SoulseekLoginStatus {
    Valid,
    InvalidCredentials(String),
    Connecting,
    Offline,
}

impl SoulseekLoginStatus {
    pub fn is_valid(&self) -> bool {
        matches!(self, SoulseekLoginStatus::Valid)
    }

    pub fn display_badge(&self) -> &'static str {
        match self {
            SoulseekLoginStatus::Valid => "Verified",
            SoulseekLoginStatus::InvalidCredentials(_) => "Wrong Password",
            SoulseekLoginStatus::Connecting => "Connecting",
            SoulseekLoginStatus::Offline => "Offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdUserInfo {
    pub username: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SlskdClient {
    client: reqwest::Client,
    pub base_url: String,
    pub api_key: Option<String>,
}

impl SlskdClient {
    fn auth_request(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let req = req.timeout(std::time::Duration::from_secs(10));
        if let Some(ref key) = self.api_key {
            req.header("X-API-KEY", key.as_str())
        } else {
            req
        }
    }

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.get(url))
    }

    fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.post(url))
    }

    fn put(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.put(url))
    }

    fn delete(&self, url: &str) -> reqwest::RequestBuilder {
        self.auth_request(self.client.delete(url))
    }

    pub async fn check_server_health(&self) -> Result<SlskdServerStatus, String> {
        let url = format!("{}/api/v0/server", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("slskd daemon unreachable: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "slskd server health query returned status {}",
                resp.status()
            ));
        }

        resp.json::<SlskdServerStatus>()
            .await
            .map_err(|e| format!("Failed to parse server status: {}", e))
    }

    pub async fn get_application_info(&self) -> Result<SlskdApplicationInfo, String> {
        let url = format!("{}/api/v0/application", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("slskd daemon unreachable: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "slskd application query returned status {}",
                resp.status()
            ));
        }

        resp.json::<SlskdApplicationInfo>()
            .await
            .map_err(|e| format!("Failed to parse application info: {}", e))
    }

    /// Checks the server authentication status to detect whether credentials are valid or invalid.
    pub async fn check_login_status(&self) -> Result<SoulseekLoginStatus, String> {
        let status = self.check_server_health().await?;
        let has_managed = managed_state()
            .lock()
            .map(|g| g.child.is_some())
            .unwrap_or(false);
        if status.is_logged_in {
            Ok(SoulseekLoginStatus::Valid)
        } else if has_managed {
            if let Some(log_err) = Self::detect_recent_log_auth_error() {
                return Ok(SoulseekLoginStatus::InvalidCredentials(log_err));
            }
            if status.is_connected && !status.is_logging_in {
                let state_low = status.state.as_deref().unwrap_or("").to_ascii_lowercase();
                if state_low.contains("invalid")
                    || state_low.contains("reject")
                    || state_low.contains("fail")
                    || state_low.contains("error")
                {
                    let reason = status
                        .state
                        .unwrap_or_else(|| "Invalid username or password".to_string());
                    return Ok(SoulseekLoginStatus::InvalidCredentials(reason));
                }
                return Ok(SoulseekLoginStatus::Connecting);
            }
            if status.is_connecting || status.is_logging_in {
                Ok(SoulseekLoginStatus::Connecting)
            } else {
                Ok(SoulseekLoginStatus::Offline)
            }
        } else if status.is_connected && !status.is_logging_in {
            let state_low = status.state.as_deref().unwrap_or("").to_ascii_lowercase();
            if state_low.contains("invalid")
                || state_low.contains("reject")
                || state_low.contains("fail")
            {
                let reason = status
                    .state
                    .unwrap_or_else(|| "Invalid username or password".to_string());
                Ok(SoulseekLoginStatus::InvalidCredentials(reason))
            } else {
                Ok(SoulseekLoginStatus::Connecting)
            }
        } else if status.is_connecting || status.is_logging_in {
            Ok(SoulseekLoginStatus::Connecting)
        } else {
            Ok(SoulseekLoginStatus::Offline)
        }
    }

    /// Generates a cryptographically secure 32-byte (64 hex characters) API key using the OS CSPRNG.
    pub fn generate_secure_api_key() -> String {
        let mut bytes = [0u8; 32];
        getrandom::getrandom(&mut bytes).expect("OS cryptographic RNG (getrandom) unavailable");
        bytes.iter().map(|b| format!("{:02x}", b)).collect()
    }

    /// Atomically creates or truncates a secret file with `0o600` permissions on Unix (no chmod TOCTOU).
    pub fn write_secret_file(path: &Path, content: &str) -> Result<(), String> {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .mode(0o600)
                .open(path)
                .map_err(|e| format!("Failed to open secret file {:?}: {}", path, e))?;
            // Ensure existing files with wider permissions are tightened as well.
            let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
            file.write_all(content.as_bytes())
                .map_err(|e| format!("Failed to write secret file {:?}: {}", path, e))?;
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(path)
                .map_err(|e| format!("Failed to open secret file {:?}: {}", path, e))?;
            file.write_all(content.as_bytes())
                .map_err(|e| format!("Failed to write secret file {:?}: {}", path, e))?;
            Ok(())
        }
    }

    /// Safely percent-encodes an untrusted URL path segment (`username`, `search_id`, `transfer_id`).
    pub fn percent_encode_path_segment(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for b in input.bytes() {
            if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{:02X}", b));
            }
        }
        out
    }

    /// Safely double-quotes a string for YAML so special characters (`:`, `#`, `@`, quotes) never break parsing.
    pub fn yaml_quote(val: &str) -> String {
        let escaped = val
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\r', "\\r");
        format!("\"{}\"", escaped)
    }

    /// Reverses `yaml_quote` (and strips single/double quotes) when reading YAML scalar values.
    pub fn yaml_unquote(val: &str) -> String {
        let trimmed = val.trim();
        if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
            let inner = &trimmed[1..trimmed.len() - 1];
            let mut out = String::with_capacity(inner.len());
            let mut chars = inner.chars();
            while let Some(c) = chars.next() {
                if c == '\\' {
                    match chars.next() {
                        Some('n') => out.push('\n'),
                        Some('r') => out.push('\r'),
                        Some('"') => out.push('"'),
                        Some('\\') => out.push('\\'),
                        Some(other) => {
                            out.push('\\');
                            out.push(other);
                        }
                        None => out.push('\\'),
                    }
                } else {
                    out.push(c);
                }
            }
            out
        } else if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
            trimmed[1..trimmed.len() - 1].replace("''", "'")
        } else {
            trimmed.to_string()
        }
    }

    /// Canonical Orchestria config directory (`~/.config/orchestria` on Unix, `%APPDATA%\orchestria` on Windows).
    pub fn config_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("orchestria");
        }
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(".config/orchestria");
        }
        PathBuf::from(".config/orchestria")
    }

    /// Canonical Orchestria-managed `slskd.yml` path.
    pub fn canonical_config_path() -> PathBuf {
        Self::config_dir().join("slskd.yml")
    }

    /// Isolated `slskd` application data directory (`~/.local/share/orchestria/slskd` on Unix).
    pub fn app_data_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("Orchestria").join("slskd");
        }
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            return PathBuf::from(home).join(".local/share/orchestria/slskd");
        }
        PathBuf::from(".orchestria_slskd")
    }

    /// Path to the managed `slskd` process log file (captures startup/auth diagnostics).
    pub fn daemon_log_path() -> PathBuf {
        Self::app_data_dir().join("slskd.log")
    }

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

    /// Extracts an API key from a `slskd` YAML config, supporting both modern
    /// `web.authentication.api_keys.<name>.key` and legacy `web.authentication.api_key`.
    pub fn extract_api_key_from_yaml(content: &str) -> Option<String> {
        let mut in_api_keys = false;
        let mut api_keys_indent: usize = 0;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let indent = line.len() - line.trim_start().len();

            if in_api_keys && indent <= api_keys_indent {
                in_api_keys = false;
            }

            if trimmed == "api_keys:" || trimmed.starts_with("api_keys:") {
                in_api_keys = true;
                api_keys_indent = indent;
                continue;
            }

            if in_api_keys && trimmed.starts_with("key:") {
                if let Some((_, val)) = trimmed.split_once(':') {
                    let key = val.trim().trim_matches('"').trim_matches('\'');
                    if !key.is_empty() && !key.contains("CHANGE_ME") {
                        return Some(key.to_string());
                    }
                }
            }

            if trimmed.starts_with("api_key:") {
                if let Some((_, val)) = trimmed.split_once(':') {
                    let key = val.trim().trim_matches('"').trim_matches('\'');
                    if !key.is_empty() && !key.contains("CHANGE_ME") {
                        return Some(key.to_string());
                    }
                }
            }
        }
        None
    }

    /// Reads both `username` and `password` from the `soulseek:` section of a `slskd` YAML file.
    fn credentials_from_config(content: &str) -> Option<(String, String)> {
        let mut in_soulseek_section = false;
        let mut user = None;
        let mut pass = None;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed == "soulseek:" {
                in_soulseek_section = true;
                continue;
            }
            if in_soulseek_section
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.is_empty()
            {
                in_soulseek_section = false;
            }
            if in_soulseek_section {
                if trimmed.starts_with("username:") {
                    if let Some((_, val)) = trimmed.split_once(':') {
                        let u = Self::yaml_unquote(val);
                        if !u.is_empty() && u != "YOUR_SOULSEEK_USERNAME" {
                            user = Some(u);
                        }
                    }
                } else if trimmed.starts_with("password:") {
                    if let Some((_, val)) = trimmed.split_once(':') {
                        let p = Self::yaml_unquote(val);
                        if !p.is_empty() && p != "CHANGE_ME" {
                            pass = Some(p);
                        }
                    }
                }
            }
        }
        match (user, pass) {
            (Some(u), Some(p)) => Some((u, p)),
            _ => None,
        }
    }

    /// Auto-provisions a valid modern `slskd.yml` config at `target_path` with the given Soulseek
    /// credentials, HTTP port, and auto-generated (or supplied) API key.
    pub fn ensure_slskd_config_at_with_key(
        target_path: &Path,
        username: &str,
        password: &str,
        port: u16,
        explicit_api_key: Option<&str>,
    ) -> Result<(PathBuf, String), String> {
        let api_key = match explicit_api_key {
            Some(k) if !k.is_empty() && !k.contains("CHANGE_ME") => k.to_string(),
            _ => {
                let existing = std::fs::read_to_string(target_path)
                    .ok()
                    .and_then(|c| Self::extract_api_key_from_yaml(&c))
                    .or_else(|| Self::detect_local().api_key);
                match existing {
                    Some(k) if !k.is_empty() && !k.contains("CHANGE_ME") => k,
                    _ => Self::generate_secure_api_key(),
                }
            }
        };

        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        let music_dir = PathBuf::from(&home).join("Music");
        let downloads_dir = Self::app_data_dir().join("downloads");
        let incomplete_dir = Self::app_data_dir().join("incomplete");
        let _ = std::fs::create_dir_all(&downloads_dir);
        let _ = std::fs::create_dir_all(&incomplete_dir);

        let shares_block = if music_dir.is_dir() {
            format!(
                "shares:\n  directories:\n    - {}\n",
                Self::yaml_quote(&music_dir.to_string_lossy())
            )
        } else {
            String::new()
        };

        let yaml_content = format!(
            "# Auto-provisioned by Orchestria\nsoulseek:\n  username: {}\n  password: {}\n  listen_port: 50300\nweb:\n  port: {}\n  ip_address: 127.0.0.1\n  https:\n    disabled: true\n  authentication:\n    disabled: false\n    api_keys:\n      orchestria:\n        key: {}\n        role: administrator\n        cidr: 127.0.0.1/32,::1/128\n  url_base: /\nremote_configuration: true\ndirectories:\n  downloads: {}\n  incomplete: {}\n{}",
            Self::yaml_quote(username),
            Self::yaml_quote(password),
            port,
            Self::yaml_quote(&api_key),
            Self::yaml_quote(&downloads_dir.to_string_lossy()),
            Self::yaml_quote(&incomplete_dir.to_string_lossy()),
            shares_block
        );

        Self::write_secret_file(target_path, &yaml_content)?;

        Ok((target_path.to_path_buf(), api_key))
    }

    /// Auto-provisions slskd YAML config at a target path with the specified credentials and API key.
    pub fn ensure_slskd_config_at(
        target_path: &Path,
        username: &str,
        password: &str,
    ) -> Result<(PathBuf, String), String> {
        let port = Self::active_port();
        Self::ensure_slskd_config_at_with_key(target_path, username, password, port, None)
    }

    /// Auto-provisions the canonical `~/.config/orchestria/slskd.yml` config with the specified
    /// Soulseek credentials and an auto-generated API key (and mirrors to `tools/slskd/slskd.local.yml`
    /// when running inside the source repository).
    pub fn ensure_slskd_config(
        username: &str,
        password: &str,
    ) -> Result<(PathBuf, String), String> {
        let global_path = Self::canonical_config_path();
        let port = Self::active_port();
        let (path, api_key) =
            Self::ensure_slskd_config_at_with_key(&global_path, username, password, port, None)?;

        let local_dir = PathBuf::from("tools/slskd");
        if local_dir.is_dir() {
            let local_path = local_dir.join("slskd.local.yml");
            let _ = Self::ensure_slskd_config_at_with_key(
                &local_path,
                username,
                password,
                port,
                Some(&api_key),
            );
        }

        Ok((path, api_key))
    }

    pub fn new(base_url: &str, api_key: Option<String>) -> Self {
        Self {
            client: crate::harvest::http::shared_client().clone(),
            base_url: base_url.trim_end_matches('/').to_string(),
            api_key,
        }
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

    /// Reads `username` under the `soulseek:` section of a slskd YAML document. The template placeholder counts as unset.
    pub fn username_from_config(content: &str) -> Option<String> {
        let mut in_soulseek_section = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed == "soulseek:" {
                in_soulseek_section = true;
                continue;
            }
            if in_soulseek_section
                && !line.starts_with(' ')
                && !line.starts_with('\t')
                && !trimmed.is_empty()
            {
                in_soulseek_section = false;
            }
            if in_soulseek_section && trimmed.starts_with("username:") {
                if let Some((_, val)) = trimmed.split_once(':') {
                    let user = Self::yaml_unquote(val);
                    if !user.is_empty() && user != "YOUR_SOULSEEK_USERNAME" {
                        return Some(user);
                    }
                }
            }
        }
        None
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

    /// Discovers stored `(username, password)` from Orchestria/Nicotine+/slskd configs.
    fn detect_saved_credentials() -> Option<(String, String)> {
        if let Some(cfg) = crate::harvest::nicotine::NicotineConfig::detect_local() {
            if let Some(pass) = cfg.password.filter(|p| !p.trim().is_empty()) {
                return Some((cfg.username, pass));
            }
        }

        let candidates = [
            Self::canonical_config_path(),
            PathBuf::from("tools/slskd/slskd.local.yml"),
        ];
        for path in candidates {
            if let Ok(content) = std::fs::read_to_string(&path) {
                if let Some(creds) = Self::credentials_from_config(&content) {
                    return Some(creds);
                }
            }
        }
        None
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

    /// Initiates a search query on the Soulseek network.
    pub async fn start_search(&self, text: &str) -> Result<String, String> {
        let url = format!("{}/api/v0/searches", self.base_url);
        let body = serde_json::json!({
            "searchText": text
        });

        let resp = self
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Failed to initiate search: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Search initiation error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse response: {}", e))?;

        let id = json["id"]
            .as_str()
            .ok_or_else(|| "Search ID not found in response".to_string())?;

        Ok(id.to_string())
    }

    /// Fetches search results for an active search ID.
    pub async fn get_search_results(
        &self,
        search_id: &str,
    ) -> Result<Vec<SlskdFileResult>, String> {
        let url = format!(
            "{}/api/v0/searches/{}/responses",
            self.base_url,
            Self::percent_encode_path_segment(search_id)
        );
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Failed to query search results: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Query results error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse JSON: {}", e))?;

        let mut results = Vec::new();
        let resp_list_opt = json
            .as_array()
            .or_else(|| json.get("responses").and_then(|r| r.as_array()));

        if let Some(responses) = resp_list_opt {
            for r in responses {
                let username = r["username"].as_str().unwrap_or_default().to_string();
                let upload_speed = r["uploadSpeed"].as_u64();
                let queue_length = r["queueLength"].as_u64().map(|v| v as u32).unwrap_or(0);

                if let Some(files) = r["files"].as_array() {
                    for f in files {
                        let filename = f["filename"].as_str().unwrap_or_default().to_string();
                        let size = f["size"].as_u64().unwrap_or_default();
                        let bitrate = f["bitRate"].as_u64().map(|v| v as u32);
                        let sample_rate = f["sampleRate"].as_u64().map(|v| v as u32);
                        let bit_depth = f["bitDepth"].as_u64().map(|v| v as u32);

                        results.push(SlskdFileResult {
                            username: username.clone(),
                            filename,
                            size,
                            bitrate,
                            sample_rate,
                            bit_depth,
                            upload_speed,
                            queue_length,
                            probed_verdict: None,
                        });
                    }
                }
            }
        }

        Ok(results)
    }

    /// Deletes a search on the Soulseek network, stopping peer listening in slskd.
    pub async fn delete_search(&self, search_id: &str) -> Result<(), String> {
        let url = format!(
            "{}/api/v0/searches/{}",
            self.base_url,
            Self::percent_encode_path_segment(search_id)
        );
        let _ = self.delete(&url).send().await;
        Ok(())
    }

    /// Fetches all currently active download transfers across all peers.
    pub async fn get_active_transfers(&self) -> Result<Vec<SlskdTransferFile>, String> {
        let url = format!("{}/api/v0/transfers/downloads", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Query transfers error: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Query transfers error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse transfers JSON: {}", e))?;

        let mut transfers = Vec::new();
        if let Some(user_arr) = json.as_array() {
            for user_obj in user_arr {
                let username = user_obj["username"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                if let Some(dir_arr) = user_obj["directories"].as_array() {
                    for dir_obj in dir_arr {
                        if let Some(files) = dir_obj["files"].as_array() {
                            for f in files {
                                let filename =
                                    f["filename"].as_str().unwrap_or_default().to_string();
                                let size = f["size"].as_u64().unwrap_or_default();
                                let state = f["state"].as_str().unwrap_or("Unknown").to_string();
                                let bytes_transferred =
                                    f["bytesTransferred"].as_u64().unwrap_or_default();
                                let percent_complete =
                                    f["percentComplete"].as_f64().unwrap_or(0.0) as f32;
                                let average_speed = f["averageSpeed"].as_f64().unwrap_or(0.0);
                                let remaining_time =
                                    f["remainingTime"].as_str().map(|s| s.to_string());

                                transfers.push(SlskdTransferFile {
                                    username: username.clone(),
                                    filename,
                                    size,
                                    state,
                                    bytes_transferred,
                                    percent_complete,
                                    average_speed,
                                    remaining_time,
                                });
                            }
                        }
                    }
                }
            }
        }

        Ok(transfers)
    }

    /// Returns the active download directory for slskd.
    pub async fn get_downloads_dir(&self) -> std::path::PathBuf {
        let url = format!("{}/api/v0/options", self.base_url);
        if let Ok(resp) = self.get(&url).send().await {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if let Some(p) = json
                    .get("directories")
                    .and_then(|d| d.get("downloads"))
                    .and_then(|v| v.as_str())
                {
                    let path = std::path::PathBuf::from(p);
                    if path.exists() {
                        return path;
                    }
                }
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let mac_default =
            std::path::PathBuf::from(&home).join("Library/Application Support/slskd/downloads");
        if mac_default.exists() {
            return mac_default;
        }
        let xdg_default = std::path::PathBuf::from(&home).join(".local/share/slskd/downloads");
        if xdg_default.exists() {
            return xdg_default;
        }
        std::path::PathBuf::from(&home).join("Music")
    }

    /// Triggers a re-scan of configured shares in slskd to update published file count.
    pub async fn trigger_shares_scan(&self) -> Result<(), String> {
        let url = format!("{}/api/v0/shares", self.base_url);
        let resp = self
            .put(&url)
            .send()
            .await
            .map_err(|e| format!("Trigger shares scan error: {}", e))?;

        if resp.status().is_success() {
            Ok(())
        } else {
            Err(format!(
                "Trigger shares scan failed: HTTP {}",
                resp.status()
            ))
        }
    }

    /// Queues a file for download from a Soulseek user.
    pub async fn queue_download(
        &self,
        username: &str,
        filename: &str,
        size: u64,
    ) -> Result<(), String> {
        let enc_user = Self::percent_encode_path_segment(username);
        let url = format!("{}/api/v0/transfers/downloads/{}", self.base_url, enc_user);
        let body = serde_json::json!([
            {
                "filename": filename,
                "size": size
            }
        ]);

        let resp = self
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("Download request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Download error: HTTP {}", resp.status()));
        }

        Ok(())
    }

    /// Cancels an active or queued download in `slskd` by matching `(username, filename)` to its transfer ID.
    pub async fn cancel_download(&self, username: &str, filename: &str) -> Result<(), String> {
        let enc_user = Self::percent_encode_path_segment(username);
        let list_url = format!("{}/api/v0/transfers/downloads/{}", self.base_url, enc_user);
        if let Ok(resp) = self.get(&list_url).send().await {
            if let Ok(json) = resp.json::<serde_json::Value>().await {
                if let Some(dirs) = json.get("directories").and_then(|d| d.as_array()) {
                    for d in dirs {
                        if let Some(files) = d.get("files").and_then(|f| f.as_array()) {
                            for f in files {
                                if f.get("filename").and_then(|v| v.as_str()) == Some(filename) {
                                    if let Some(id) = f.get("id").and_then(|v| v.as_str()) {
                                        let enc_id = Self::percent_encode_path_segment(id);
                                        let del_url = format!(
                                            "{}/api/v0/transfers/downloads/{}/{}?remove=true",
                                            self.base_url, enc_user, enc_id
                                        );
                                        let _ = self.delete(&del_url).send().await;
                                        return Ok(());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// Updates the `shares:` block inside `~/.config/orchestria/slskd.yml` to match Polite vs. Off.
    pub fn apply_share_policy_to_config(share_dir: Option<&Path>) -> Result<(), String> {
        let path = Self::canonical_config_path();
        if !path.exists() {
            return Ok(());
        }
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("Failed reading slskd.yml: {}", e))?;

        let mut kept_lines = Vec::new();
        let mut skipping_shares = false;
        for line in content.lines() {
            let trimmed = line.trim();
            if !line.starts_with(' ') && !line.starts_with('\t') {
                if trimmed == "shares:" {
                    skipping_shares = true;
                    continue;
                } else {
                    skipping_shares = false;
                }
            }
            if !skipping_shares {
                kept_lines.push(line.to_string());
            }
        }

        let mut updated = kept_lines.join("\n");
        if !updated.ends_with('\n') {
            updated.push('\n');
        }
        if let Some(dir) = share_dir {
            if dir.is_dir() {
                updated.push_str(&format!(
                    "shares:\n  directories:\n    - {}\n",
                    Self::yaml_quote(&dir.to_string_lossy())
                ));
            }
        }

        std::fs::write(&path, updated).map_err(|e| format!("Failed writing slskd.yml: {}", e))
    }

    /// Fetches all active downloads and their current transfer states.
    pub async fn get_active_downloads(&self) -> Result<Vec<SlskdDownloadStatus>, String> {
        let url = format!("{}/api/v0/transfers/downloads", self.base_url);
        let resp = self
            .get(&url)
            .send()
            .await
            .map_err(|e| format!("Failed to get downloads: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Downloads status error: HTTP {}", resp.status()));
        }

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| format!("Failed to parse downloads JSON: {}", e))?;

        let mut downloads = Vec::new();
        if let Some(arr) = json.as_array() {
            for item in arr {
                let username = item["username"].as_str().unwrap_or_default().to_string();
                let filename = item["filename"].as_str().unwrap_or_default().to_string();
                let bytes_transferred = item["bytesTransferred"].as_f64().unwrap_or(0.0);
                let size = item["size"].as_f64().unwrap_or(1.0);
                let speed = item["speed"].as_u64().unwrap_or(0);
                let state = item["state"].as_str().unwrap_or("Unknown").to_string();

                let percent = ((bytes_transferred / size.max(1.0)) * 100.0) as f32;

                downloads.push(SlskdDownloadStatus {
                    username,
                    filename,
                    percent: percent.clamp(0.0, 100.0),
                    speed_bytes_per_sec: speed,
                    state,
                });
            }
        }

        Ok(downloads)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_slskd_client_url_construction() {
        let client = SlskdClient::new("http://127.0.0.1:5030/", Some("secret".into()));
        assert_eq!(client.base_url, "http://127.0.0.1:5030");
        assert_eq!(client.api_key.as_deref(), Some("secret"));
    }

    #[test]
    fn test_slskd_file_result_parsing() {
        let json_str = r#"{
            "username": "AudiophileMaster",
            "filename": "Pink Floyd - Time (1973).flac",
            "size": 45182900,
            "bitrate": 960,
            "sampleRate": 44100,
            "bitDepth": 16
        }"#;

        let res: Result<SlskdFileResult, _> = serde_json::from_str(json_str);
        assert!(res.is_ok());
        let f = res.unwrap();
        assert_eq!(f.username, "AudiophileMaster");
        assert_eq!(f.bit_depth, Some(16));
    }

    #[test]
    fn test_slskd_detect_local() {
        let client = SlskdClient::detect_local();
        assert_eq!(client.base_url, "http://localhost:5030");
    }

    #[test]
    fn test_slskd_server_status_parsing() {
        let sample = r#"{
            "address": "vps.slsknet.org",
            "ipEndPoint": "208.76.170.59:2271",
            "state": "Connected, LoggedIn",
            "isConnected": true,
            "isConnecting": false,
            "isLoggedIn": true,
            "isLoggingIn": false
        }"#;

        let status: Result<SlskdServerStatus, _> = serde_json::from_str(sample);
        assert!(status.is_ok());
        let s = status.unwrap();
        assert!(s.is_connected);
        assert!(s.is_logged_in);
        assert_eq!(s.address.as_deref(), Some("vps.slsknet.org"));
    }

    #[test]
    fn test_slskd_application_info_parsing() {
        let sample = r#"{
            "user": {
                "username": "abdullah"
            },
            "server": {
                "address": "vps.slsknet.org",
                "state": "Connected, LoggedIn",
                "isConnected": true,
                "isLoggedIn": true
            }
        }"#;

        let app_info: Result<SlskdApplicationInfo, _> = serde_json::from_str(sample);
        assert!(app_info.is_ok());
        let info = app_info.unwrap();
        assert_eq!(
            info.user.and_then(|u| u.username),
            Some("abdullah".to_string())
        );
        let s = info.server.unwrap();
        assert!(s.is_connected);
        assert!(s.is_logged_in);
    }

    #[test]
    fn test_slskd_username_is_read_from_soulseek_section() {
        let config = "web:\n  port: 5030\nsoulseek:\n  username: \"alice\"\n  password: secret\n";
        assert_eq!(
            SlskdClient::username_from_config(config),
            Some("alice".to_string())
        );
        let placeholder = "soulseek:\n  username: YOUR_SOULSEEK_USERNAME\n";
        assert_eq!(SlskdClient::username_from_config(placeholder), None);
    }

    #[test]
    fn test_generate_secure_api_key() {
        let key1 = SlskdClient::generate_secure_api_key();
        let key2 = SlskdClient::generate_secure_api_key();
        assert_eq!(key1.len(), 64);
        assert_eq!(key2.len(), 64);
        assert_ne!(key1, key2);
        assert!(key1.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn test_login_status_variants() {
        assert!(SoulseekLoginStatus::Valid.is_valid());
        assert_eq!(SoulseekLoginStatus::Valid.display_badge(), "Verified");
        assert!(!SoulseekLoginStatus::InvalidCredentials("bad pass".into()).is_valid());
        assert_eq!(
            SoulseekLoginStatus::InvalidCredentials("bad pass".into()).display_badge(),
            "Wrong Password"
        );
        assert_eq!(
            SoulseekLoginStatus::Connecting.display_badge(),
            "Connecting"
        );
        assert_eq!(SoulseekLoginStatus::Offline.display_badge(), "Offline");
    }

    #[test]
    fn test_ensure_slskd_config() {
        let temp_dir = std::env::temp_dir().join(format!("slskd_test_{}", std::process::id()));
        let temp_path = temp_dir.join("slskd.local.yml");
        let res = SlskdClient::ensure_slskd_config_at(&temp_path, "testuser", "p@ss:word#1");
        assert!(res.is_ok());
        let (path, key) = res.unwrap();
        assert!(path.exists());
        assert_eq!(key.len(), 64);
        let content = std::fs::read_to_string(&path).unwrap();
        assert!(content.contains("username: \"testuser\""));
        assert!(content.contains("password: \"p@ss:word#1\""));
        assert!(content.contains("api_keys:"));
        assert!(content.contains("role: administrator"));
        assert!(content.contains(&key));
        assert_eq!(SlskdClient::extract_api_key_from_yaml(&content), Some(key));
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_extract_api_key_supports_modern_and_legacy_yaml() {
        let modern = "web:\n  port: 5030\n  authentication:\n    api_keys:\n      orchestria:\n        key: \"abcdef1234567890abcdef1234567890\"\n        role: administrator\n";
        assert_eq!(
            SlskdClient::extract_api_key_from_yaml(modern).as_deref(),
            Some("abcdef1234567890abcdef1234567890")
        );

        let legacy = "web:\n  authentication:\n    api_key: legacy_secret_key_123456\n";
        assert_eq!(
            SlskdClient::extract_api_key_from_yaml(legacy).as_deref(),
            Some("legacy_secret_key_123456")
        );
    }

    #[test]
    fn test_parse_log_auth_error() {
        let log = "[INF] Connecting to server...\n[ERR] Login rejected: INVALIDPASS\n";
        let err = SlskdClient::parse_log_auth_error(log);
        assert!(err.is_some());
        assert!(err.unwrap().to_lowercase().contains("password"));
    }

    /// Live end-to-end verification (run with an isolated HOME):
    /// downloads official `slskd`, spawns it with an auto-generated API key, verifies
    /// HTTP 200 on `/api/v0/server` with the key and HTTP 401 without the key, then stops `slskd`.
    #[tokio::test]
    #[ignore]
    async fn test_live_slskd_bootstrap_and_api_key_auth() {
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let bin =
            crate::harvest::bootstrap::ToolBootstrapper::bootstrap_slskd(|_dl, _tot| {}, cancel)
                .await
                .expect("bootstrap_slskd should download and extract slskd binary");
        assert!(
            bin.is_file(),
            "Bootstrapped slskd binary must exist: {:?}",
            bin
        );

        SlskdClient::spawn_managed_daemon_with_credentials(
            "orchestria_smoke_probe",
            "smoke_test_pass_123",
        )
        .expect("spawn_managed_daemon_with_credentials should launch slskd");

        let authed_client = SlskdClient::detect_local();
        assert!(
            authed_client.api_key.is_some(),
            "Auto-generated API key must be active"
        );

        // 1. Authenticated health check must succeed (HTTP 200 + valid JSON)
        let health = authed_client.check_server_health().await;
        assert!(
            health.is_ok(),
            "Authenticated /api/v0/server check failed (API key auth bug!): {:?}",
            health
        );

        // 2. Unauthenticated client against the exact same URL must fail with 401
        let unauthed_client = SlskdClient::new(&authed_client.base_url, None);
        let unauthed = unauthed_client.check_server_health().await;
        assert!(
            matches!(unauthed, Err(ref e) if e.contains("401")),
            "Unauthenticated request should return 401 Unauthorized, got: {:?}",
            unauthed
        );

        SlskdClient::stop_managed_daemon();
    }

    #[test]
    fn test_slskd_file_result_formatters() {
        let f1 = SlskdFileResult {
            username: "peer1".to_string(),
            filename: "Artist/Album/01 - Song.flac".to_string(),
            size: 47_185_920, // ~45 MB
            bitrate: None,
            sample_rate: Some(96000),
            bit_depth: Some(24),
            upload_speed: Some(2_097_152),
            queue_length: 0,
            probed_verdict: None,
        };
        assert!(f1.is_flac());
        assert!(!f1.is_wav());
        assert_eq!(f1.format_tag(), "FLAC");
        assert_eq!(f1.formatted_size(), "45.0 MB");
        assert_eq!(f1.formatted_resolution(), "24-bit/96kHz");
        assert_eq!(f1.formatted_bitrate(), "VBR Lossless");

        let f2 = SlskdFileResult {
            username: "peer2".to_string(),
            filename: "02 - Track.mp3".to_string(),
            size: 10_485_760,
            bitrate: Some(320),
            sample_rate: Some(44100),
            bit_depth: Some(16),
            upload_speed: None,
            queue_length: 2,
            probed_verdict: None,
        };
        assert_eq!(f2.format_tag(), "MP3");
        assert_eq!(f2.formatted_resolution(), "16-bit/44.1kHz");
        assert_eq!(f2.formatted_bitrate(), "320 kbps");
    }

    #[test]
    fn test_slskd_is_daemon_online_probe() {
        // Fast non-blocking probe returns without hanging
        let _online = SlskdClient::is_daemon_online();
    }
}
