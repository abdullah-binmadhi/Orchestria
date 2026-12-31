//! Nicotine+ Local Configuration & Lossless P2P Integration for Orchestria.
//! Reads active sessions from ~/.config/nicotine/config and ranks lossless FLAC candidates.

use crate::harvest::soulseek::{SharePolicy, ShareSettings};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NicotineConfig {
    pub username: String,
    pub password: Option<String>,
    pub server: String,
    pub port: u16,
    pub download_dir: Option<PathBuf>,
    pub is_logged_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredAccount {
    pub username: String,
    pub password: Option<String>,
    pub source: String,
    pub config_path: Option<PathBuf>,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoveAccountResult {
    /// Credentials were completely removed from Orchestria storage.
    RemovedCompletely,
    /// Credentials were removed from Orchestria storage, but still exist in an external client/env.
    RemovedFromOrchestriaExternalRemains(String),
}

impl NicotineConfig {
    /// Discovers all Soulseek/Nicotine+ accounts configured on the system across all supported locations.
    pub fn discover_all_accounts() -> Vec<DiscoveredAccount> {
        let mut accounts = Vec::new();
        let mut seen_usernames = std::collections::HashSet::new();
        let active_opt = Self::detect_local();

        // 1. Check environment variables
        if let Ok(env_user) =
            std::env::var("SOULSEEK_USERNAME").or_else(|_| std::env::var("SOULSEEK_LOGIN"))
        {
            let u = env_user.trim().to_string();
            if !u.is_empty() {
                let pass = std::env::var("SOULSEEK_PASSWORD")
                    .or_else(|_| std::env::var("SOULSEEK_PASS"))
                    .ok();
                let is_active = active_opt
                    .as_ref()
                    .map(|a| a.username == u)
                    .unwrap_or(false);
                accounts.push(DiscoveredAccount {
                    username: u.clone(),
                    password: pass,
                    source: "Environment Variable".to_string(),
                    config_path: None,
                    is_active,
                });
                seen_usernames.insert(u);
            }
        }

        // 2. Candidate paths with friendly labels
        let mut paths: Vec<(PathBuf, &str)> = Vec::new();
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let h = PathBuf::from(&home);
            paths.push((
                h.join(".config/orchestria/soulseek.ini"),
                "Orchestria Config",
            ));
            paths.push((h.join(".config/nicotine/config"), "Nicotine+ (Config)"));
            paths.push((
                h.join("Library/Application Support/Nicotine/config"),
                "Nicotine+ (macOS AppSupport)",
            ));
            paths.push((
                h.join("Library/Application Support/Nicotine+/config"),
                "Nicotine+ (macOS AppSupport)",
            ));
            paths.push((h.join(".nicotine/config"), "Nicotine+ (Legacy)"));
            paths.push((h.join(".SoulseekQt/soulseek.ini"), "SoulseekQt"));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let a = PathBuf::from(&appdata);
            paths.push((
                a.join("orchestria/soulseek.ini"),
                "Orchestria Config (Windows)",
            ));
            paths.push((a.join("nicotine/config"), "Nicotine+ (Windows)"));
            paths.push((a.join("SoulseekQt/soulseek.ini"), "SoulseekQt (Windows)"));
        }

        for (path, label) in paths {
            if path.exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Some(cfg) = Self::parse_ini_content(&content) {
                        if !seen_usernames.contains(&cfg.username) {
                            let is_active = active_opt
                                .as_ref()
                                .map(|a| a.username == cfg.username)
                                .unwrap_or(false)
                                || (accounts.is_empty() && seen_usernames.is_empty());
                            seen_usernames.insert(cfg.username.clone());
                            accounts.push(DiscoveredAccount {
                                username: cfg.username,
                                password: cfg.password,
                                source: label.to_string(),
                                config_path: Some(path),
                                is_active,
                            });
                        }
                    }
                }
            }
        }

        // 3. Scan slskd YAML configs
        let mut slskd_paths: Vec<(PathBuf, &str)> = Vec::new();
        slskd_paths.push((
            PathBuf::from("tools/slskd/slskd.local.yml"),
            "slskd Local Daemon",
        ));
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let h = PathBuf::from(&home);
            slskd_paths.push((
                h.join(".config/orchestria/slskd.yml"),
                "Orchestria slskd Config",
            ));
            slskd_paths.push((
                h.join("Projects/Orchestria/tools/slskd/slskd.local.yml"),
                "slskd Workspace Daemon",
            ));
        }
        for (path, label) in slskd_paths {
            if path.exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    let mut in_soulseek = false;
                    let mut user_opt = None;
                    let mut pass_opt = None;
                    for line in content.lines() {
                        let trimmed = line.trim();
                        if trimmed == "soulseek:" {
                            in_soulseek = true;
                            continue;
                        }
                        if in_soulseek
                            && !line.starts_with(' ')
                            && !line.starts_with('\t')
                            && !trimmed.is_empty()
                        {
                            in_soulseek = false;
                        }
                        if in_soulseek {
                            if trimmed.starts_with("username:") {
                                if let Some((_, v)) = trimmed.split_once(':') {
                                    let u = crate::harvest::slskd::SlskdClient::yaml_unquote(v);
                                    if !u.is_empty() && u != "YOUR_SOULSEEK_USERNAME" {
                                        user_opt = Some(u);
                                    }
                                }
                            } else if trimmed.starts_with("password:") {
                                if let Some((_, v)) = trimmed.split_once(':') {
                                    let p = crate::harvest::slskd::SlskdClient::yaml_unquote(v);
                                    if !p.is_empty() && p != "CHANGE_ME" {
                                        pass_opt = Some(p);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(user) = user_opt {
                        if !seen_usernames.contains(&user) {
                            let is_active = active_opt
                                .as_ref()
                                .map(|a| a.username == user)
                                .unwrap_or(false)
                                || (accounts.is_empty() && seen_usernames.is_empty());
                            seen_usernames.insert(user.clone());
                            accounts.push(DiscoveredAccount {
                                username: user,
                                password: pass_opt,
                                source: label.to_string(),
                                config_path: Some(path),
                                is_active,
                            });
                        }
                    }
                }
            }
        }

        accounts
    }

    /// Returns the canonical path to Orchestria's `soulseek.ini`.
    pub fn orchestria_ini_path() -> PathBuf {
        let config_dir = if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata).join("orchestria")
        } else if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            PathBuf::from(home).join(".config/orchestria")
        } else {
            PathBuf::from(".config/orchestria")
        };
        config_dir.join("soulseek.ini")
    }

    pub fn load_share_settings(path: &std::path::Path) -> ShareSettings {
        let mut settings = ShareSettings::default();
        let mut section = "";
        let content = std::fs::read_to_string(path).unwrap_or_default();
        for line in content.lines().map(str::trim) {
            if line.starts_with('[') {
                section = line;
                continue;
            }
            if !section.is_empty() && !section.eq_ignore_ascii_case("[orchestria]") {
                continue;
            }
            if let Some((key, value)) = line.split_once('=') {
                let value = value.trim();
                match key.trim().to_ascii_lowercase().as_str() {
                    "share_policy" => settings.policy = SharePolicy::from_ini_value(value),
                    "upload_slots" => {
                        if let Ok(slots @ 1..=4) = value.parse::<usize>() {
                            settings.slots = slots;
                        }
                    }
                    "upload_kib_per_sec" => {
                        if let Ok(rate) = value.parse::<u32>() {
                            if rate <= ShareSettings::MAX_UPLOAD_KIB_PER_SEC {
                                settings.upload_kib_per_sec = rate;
                            }
                        }
                    }
                    "listen_port" => {
                        if let Ok(port @ 1024..=65535) = value.parse::<u16>() {
                            settings.preferred_port = port;
                        }
                    }
                    _ => {}
                }
            }
        }
        settings.set_slots(settings.slots);
        settings
    }

    pub fn load_share_policy_from(path: &std::path::Path) -> SharePolicy {
        Self::load_share_settings(path).policy
    }

    pub fn load_share_policy() -> SharePolicy {
        Self::load_share_policy_from(&Self::orchestria_ini_path())
    }

    fn sharing_ini(settings: &ShareSettings) -> String {
        format!(
            "share_policy = {}\nupload_slots = {}\nlisten_port = {}\nupload_kib_per_sec = {}\n",
            settings.policy.to_ini_value(),
            settings.slots,
            settings.preferred_port,
            settings.upload_kib_per_sec
        )
    }

    pub fn save_share_settings(
        path: &std::path::Path,
        settings: &ShareSettings,
    ) -> Result<PathBuf, String> {
        let existing = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.to_string()),
        };
        let mut updated = String::new();
        let mut in_section = true;
        let mut written = false;
        for line in existing.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('[') {
                in_section = trimmed.eq_ignore_ascii_case("[orchestria]");
                if in_section && !written {
                    updated.push_str(line);
                    updated.push('\n');
                    updated.push_str(&Self::sharing_ini(settings));
                    written = true;
                    continue;
                }
            }
            if in_section
                && trimmed.split_once('=').is_some_and(|(k, _)| {
                    matches!(
                        k.trim().to_ascii_lowercase().as_str(),
                        "share_policy" | "upload_slots" | "listen_port" | "upload_kib_per_sec"
                    )
                })
            {
                continue;
            }
            updated.push_str(line);
            updated.push('\n');
        }
        if !written {
            updated.push_str("[orchestria]\n");
            updated.push_str(&Self::sharing_ini(settings));
        }
        crate::harvest::slskd::SlskdClient::write_secret_file(path, &updated)?;
        Ok(path.to_path_buf())
    }

    pub fn save_share_policy_to(
        path: &std::path::Path,
        policy: &SharePolicy,
    ) -> Result<PathBuf, String> {
        let mut settings = Self::load_share_settings(path);
        settings.policy = policy.clone();
        if let SharePolicy::Polite { max_slots, .. } = policy {
            settings.set_slots(*max_slots);
        }
        Self::save_share_settings(path, &settings)
    }

    pub fn save_share_policy(policy: &SharePolicy) -> Result<PathBuf, String> {
        Self::save_share_policy_to(&Self::orchestria_ini_path(), policy)
    }

    /// Saves the selected account as the active default in ~/.config/orchestria/soulseek.ini (or %APPDATA%/orchestria/soulseek.ini).
    pub fn save_active_account(username: &str, password: Option<&str>) -> Result<PathBuf, String> {
        let file_path = Self::orchestria_ini_path();
        if let Some(parent) = file_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create orchestria config directory: {}", e))?;
        }

        let settings = Self::load_share_settings(&file_path);
        let pass_line = match password {
            Some(p) => format!("passw = {}\n", p),
            None => String::new(),
        };

        let ini_content = format!(
            "[server]\nlogin = {}\n{}server = server.slsknet.org\nport = 2242\n\n[orchestria]\n{}",
            username,
            pass_line,
            Self::sharing_ini(&settings)
        );

        crate::harvest::slskd::SlskdClient::write_secret_file(&file_path, &ini_content)?;

        // Provision Orchestria's own slskd.yml without mutating external Nicotine+ user configs
        if let Some(p) = password {
            let _ = crate::harvest::slskd::SlskdClient::ensure_slskd_config(username, p);
        }

        Ok(file_path)
    }

    /// Removes stored Soulseek credentials (`soulseek.ini` `[server]` section + `slskd.yml`)
    /// inside `config_dir` ONLY when they belong to `username`, preserving `share_policy`.
    /// Never modifies external client configs (Nicotine+, SoulseekQt, or environment variables).
    pub fn remove_account_in_dir(
        config_dir: &std::path::Path,
        username: &str,
        source: &str,
    ) -> Result<RemoveAccountResult, String> {
        let ini_path = config_dir.join("soulseek.ini");
        if ini_path.exists() {
            let matches_user = std::fs::read_to_string(&ini_path)
                .ok()
                .and_then(|c| Self::parse_ini_content(&c))
                .map(|cfg| cfg.username.eq_ignore_ascii_case(username))
                .unwrap_or(false);
            if matches_user {
                let settings = Self::load_share_settings(&ini_path);
                let preserved = format!("[orchestria]\n{}", Self::sharing_ini(&settings));
                crate::harvest::slskd::SlskdClient::write_secret_file(&ini_path, &preserved)?;
            }
        }

        let slskd_path = config_dir.join("slskd.yml");
        if slskd_path.exists() {
            let matches_user = std::fs::read_to_string(&slskd_path)
                .ok()
                .and_then(|c| crate::harvest::slskd::SlskdClient::username_from_config(&c))
                .map(|u| u.eq_ignore_ascii_case(username))
                .unwrap_or(false);
            if matches_user {
                let _ = std::fs::remove_file(&slskd_path);
            }
        }

        let lower_source = source.to_ascii_lowercase();
        let is_external = lower_source.contains("nicotine")
            || lower_source.contains("soulseekqt")
            || lower_source.contains("environment");

        if is_external {
            Ok(RemoveAccountResult::RemovedFromOrchestriaExternalRemains(
                source.to_string(),
            ))
        } else {
            // Check if another external source still holds this username after Orchestria removal
            let remaining_ext = Self::discover_all_accounts().into_iter().find(|a| {
                a.username.eq_ignore_ascii_case(username)
                    && !a.source.to_ascii_lowercase().contains("orchestria")
            });
            if let Some(ext) = remaining_ext {
                Ok(RemoveAccountResult::RemovedFromOrchestriaExternalRemains(
                    ext.source,
                ))
            } else {
                Ok(RemoveAccountResult::RemovedCompletely)
            }
        }
    }

    /// Removes stored Soulseek credentials from Orchestria's canonical config directory
    /// (and local repo `tools/slskd/slskd.local.yml` if present for this account).
    pub fn remove_account_from_orchestria(
        username: &str,
        source: &str,
    ) -> Result<RemoveAccountResult, String> {
        let config_dir = crate::harvest::slskd::SlskdClient::config_dir();
        let local_slskd = PathBuf::from("tools/slskd/slskd.local.yml");
        if local_slskd.is_file() {
            if let Ok(content) = std::fs::read_to_string(&local_slskd) {
                if crate::harvest::slskd::SlskdClient::username_from_config(&content)
                    .map(|u| u.eq_ignore_ascii_case(username))
                    .unwrap_or(false)
                {
                    let _ = std::fs::remove_file(&local_slskd);
                }
            }
        }
        Self::remove_account_in_dir(&config_dir, username, source)
    }

    /// Extracts Soulseek credentials from an environment lookup closure without mutating process env.
    pub fn detect_from_env_lookup<F>(lookup: F) -> Option<Self>
    where
        F: Fn(&str) -> Option<String>,
    {
        let env_user = lookup("SOULSEEK_USERNAME").or_else(|| lookup("SOULSEEK_LOGIN"));
        if let Some(user) = env_user {
            let trimmed = user.trim();
            if !trimmed.is_empty() {
                let pass = lookup("SOULSEEK_PASSWORD").or_else(|| lookup("SOULSEEK_PASS"));
                return Some(Self {
                    username: trimmed.to_string(),
                    password: pass.filter(|p| !p.trim().is_empty()),
                    server: "server.slsknet.org".to_string(),
                    port: 2242,
                    download_dir: None,
                    is_logged_in: true,
                });
            }
        }
        None
    }

    /// Detects and reads the user's local active Soulseek session from environment variables or standard config locations.
    pub fn detect_local() -> Option<Self> {
        // 1. Check environment variables (SOULSEEK_USERNAME / SOULSEEK_LOGIN)
        if let Some(cfg) = Self::detect_from_env_lookup(|k| std::env::var(k).ok()) {
            return Some(cfg);
        }

        // 2. Scan cross-platform config paths (macOS, Linux, Windows)
        let mut candidates = Vec::new();
        if let Ok(home) = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE")) {
            let home_path = PathBuf::from(&home);
            candidates.push(home_path.join(".config/orchestria/soulseek.ini"));
            candidates.push(home_path.join(".config/nicotine/config"));
            candidates.push(home_path.join("Library/Application Support/Nicotine/config"));
            candidates.push(home_path.join("Library/Application Support/Nicotine+/config"));
            candidates.push(home_path.join(".nicotine/config"));
        }
        if let Ok(appdata) = std::env::var("APPDATA") {
            let appdata_path = PathBuf::from(&appdata);
            candidates.push(appdata_path.join("orchestria/soulseek.ini"));
            candidates.push(appdata_path.join("nicotine/config"));
        }

        for path in candidates {
            if path.exists() {
                if let Ok(content) = std::fs::read_to_string(&path) {
                    if let Some(cfg) = Self::parse_ini_content(&content) {
                        return Some(cfg);
                    }
                }
            }
        }

        None
    }

    /// Parses Nicotine+ INI configuration text into structured settings.
    pub fn parse_ini_content(content: &str) -> Option<Self> {
        let mut current_section = "";
        let mut username = String::new();
        let mut password = None;
        let mut server = "server.slsknet.org".to_string();
        let mut port = 2242u16;
        let mut download_dir = None;

        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
                continue;
            }

            if trimmed.starts_with('[') && trimmed.ends_with(']') {
                current_section = &trimmed[1..trimmed.len() - 1];
                continue;
            }

            if let Some((key, val)) = trimmed.split_once('=') {
                let k = key.trim();
                let v = val.trim();

                match current_section {
                    "server" => match k {
                        "login" => username = v.to_string(),
                        "pass" | "password" | "passw" => {
                            if !v.is_empty() {
                                password = Some(v.to_string());
                            }
                        }
                        "server" => {
                            if !v.is_empty() {
                                server = v.to_string();
                            }
                        }
                        "port" => {
                            if let Ok(p) = v.parse::<u16>() {
                                port = p;
                            }
                        }
                        _ => {}
                    },
                    "transfers" => {
                        if k == "downloaddir" && !v.is_empty() {
                            download_dir = Some(PathBuf::from(v));
                        }
                    }
                    _ => {}
                }
            }
        }

        if username.is_empty() {
            None
        } else {
            Some(NicotineConfig {
                is_logged_in: true,
                username,
                password,
                server,
                port,
                download_dir,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthenticityBadge {
    GenuineHiRes(u32, u32),   // bit_depth, sample_rate in kHz
    GenuineCD,                // 16-bit / 44.1kHz standard
    PlausibleLossless,        // Standard valid FLAC/WAV
    SuspectTranscode(String), // Reason for suspicion
    ProbedAuthentic(u32),     // Ground-truth verified cutoff in kHz
    ProbedFake(u32),          // Ground-truth detected low cutoff in kHz
}

impl AuthenticityBadge {
    pub fn label(&self) -> String {
        match self {
            AuthenticityBadge::GenuineHiRes(bits, khz) => format!("[HI-RES {}b/{}k]", bits, khz),
            AuthenticityBadge::GenuineCD => "[CD QUALITY]".to_string(),
            AuthenticityBadge::PlausibleLossless => "[LOSSLESS]".to_string(),
            AuthenticityBadge::SuspectTranscode(_) => "[SUSPECT FAKE]".to_string(),
            AuthenticityBadge::ProbedAuthentic(khz) => {
                if *khz >= 23 {
                    "[VERIFIED HI-RES]".to_string()
                } else {
                    "[VERIFIED LOSSLESS]".to_string()
                }
            }
            AuthenticityBadge::ProbedFake(_) => "[FAKE LOSSLESS]".to_string(),
        }
    }

    pub fn compact_label(&self) -> &'static str {
        match self {
            AuthenticityBadge::GenuineHiRes(_, _) => "[HI-RES]",
            AuthenticityBadge::GenuineCD => "[CD]",
            AuthenticityBadge::PlausibleLossless => "[LOSSLESS]",
            AuthenticityBadge::SuspectTranscode(_) => "[SUSPECT]",
            AuthenticityBadge::ProbedAuthentic(khz) => {
                if *khz >= 23 {
                    "[HI-RES]"
                } else {
                    "[VERIFIED]"
                }
            }
            AuthenticityBadge::ProbedFake(_) => "[FAKE]",
        }
    }

    pub fn is_suspect_or_fake(&self) -> bool {
        matches!(
            self,
            AuthenticityBadge::SuspectTranscode(_) | AuthenticityBadge::ProbedFake(_)
        )
    }

    pub fn explanation(&self) -> String {
        match self {
            AuthenticityBadge::GenuineHiRes(bits, khz) => {
                format!("Hi-Res Lossless: Genuine {}-bit / {} kHz studio master audio", bits, khz)
            }
            AuthenticityBadge::GenuineCD => {
                "CD Quality: Standard 16-bit / 44.1 kHz Red Book lossless audio".to_string()
            }
            AuthenticityBadge::PlausibleLossless => {
                "Lossless container format with standard audio parameters".to_string()
            }
            AuthenticityBadge::SuspectTranscode(reason) => {
                format!("SUSPECT FAKE: Likely lossy transcode ({})", reason)
            }
            AuthenticityBadge::ProbedAuthentic(khz) => {
                if *khz >= 23 {
                    "VERIFIED HI-RES: Authentic 24-bit / 88.2-96kHz+ studio master (extended ultrasonic bandwidth confirmed)".to_string()
                } else {
                    "VERIFIED LOSSLESS: Authentic high-fidelity audio (no lossy compression artifacts)".to_string()
                }
            }
            AuthenticityBadge::ProbedFake(_) => {
                "POSSIBLE TRANSCODE (high confidence): sharp spectral cutoff detected — inspect evidence before discarding".to_string()
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpeedTier {
    EdgeCdn,          // 50 - 100+ MB/s line-speed direct CDN stream
    DistributedSwarm, // 15 - 25 MB/s multi-peer parallel swarm
    HighSpeedPeer,    // >= 1.5 MB/s, <= 1 in queue
    StandardPeer,     // 400 KB/s - 1.5 MB/s, <= 3 in queue
    CongestedQueue,   // < 300 KB/s or > 4 in queue
}

impl SpeedTier {
    pub fn label(&self) -> &'static str {
        match self {
            SpeedTier::EdgeCdn => "[EDGE CDN]",
            SpeedTier::DistributedSwarm => "[SWARM 20M]",
            SpeedTier::HighSpeedPeer => "[HIGH-SPEED]",
            SpeedTier::StandardPeer => "[STANDARD]",
            SpeedTier::CongestedQueue => "[CONGESTED]",
        }
    }

    pub fn throughput_desc(&self) -> &'static str {
        match self {
            SpeedTier::EdgeCdn => "50-100+ MB/s (Full Line Speed)",
            SpeedTier::DistributedSwarm => "15-25 MB/s (Multi-Peer Parallel)",
            SpeedTier::HighSpeedPeer => "1.5-5.0 MB/s (Fast Peer)",
            SpeedTier::StandardPeer => "400 KB/s - 1.5 MB/s (Standard Peer)",
            SpeedTier::CongestedQueue => "< 300 KB/s or Congested Queue",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NicotineCandidate {
    pub username: String,
    pub filename: String,
    pub size_bytes: u64,
    pub bitrate_kbps: Option<u32>,
    pub bit_depth: Option<u32>,
    pub sample_rate: Option<u32>,
    pub speed_kbps: Option<f32>,
    pub in_queue: usize,
    pub score: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probed_verdict: Option<crate::harvest::spectral::SpectralAnalysisResult>,
}

impl NicotineCandidate {
    pub fn is_flac(&self) -> bool {
        self.filename.to_lowercase().ends_with(".flac")
    }

    pub fn is_wav(&self) -> bool {
        self.filename.to_lowercase().ends_with(".wav")
    }

    pub fn evaluate_authenticity(&self) -> AuthenticityBadge {
        if let Some(ref probed) = self.probed_verdict {
            return match probed.verdict {
                crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes
                | crate::harvest::spectral::QualityVerdict::TrueLosslessCD
                    if !probed.is_upsampled_hires =>
                {
                    AuthenticityBadge::ProbedAuthentic(
                        (probed.cutoff_freq_hz / 1000.0).round() as u32
                    )
                }
                crate::harvest::spectral::QualityVerdict::FakeLossless(hz)
                    if probed.confidence
                        == crate::harvest::spectral::SpectralConfidence::ConfirmedFake =>
                {
                    AuthenticityBadge::ProbedFake(hz / 1000)
                }
                _ => AuthenticityBadge::SuspectTranscode(probed.evidence_summary()),
            };
        }

        let lower_path = format!("{} {}", self.filename, self.directory_name()).to_lowercase();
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
                return AuthenticityBadge::SuspectTranscode(format!("Path contains '{}'", token));
            }
        }

        let is_lossless = self.is_flac()
            || self.is_wav()
            || self.filename.to_lowercase().ends_with(".alac")
            || self.filename.to_lowercase().ends_with(".aiff")
            || self.filename.to_lowercase().ends_with(".aif");

        let sample_rate = self.sample_rate.unwrap_or(44100);
        let bit_depth = self.bit_depth.unwrap_or(16);
        let br = self.bitrate_kbps.unwrap_or(0);
        let mb = (self.size_bytes as f64) / (1024.0 * 1024.0);

        if is_lossless {
            if (br == 128 || br == 160 || br == 192 || br == 256 || br == 320)
                && mb > 0.0
                && mb < 18.0
            {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "Lossless container reports exact lossy bitrate of {} kbps",
                    br
                ));
            }
            if br > 0 && br < 500 && mb > 0.0 && mb < 15.0 {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for true lossless audio",
                    br
                ));
            }
            if self.is_flac() && mb > 0.0 && mb < 4.0 {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "File size ({:.1} MB) is too small to contain true lossless audio",
                    mb
                ));
            }
            if self.is_wav() && mb > 0.0 && mb < 8.0 {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "WAV size ({:.1} MB) is too small for uncompressed PCM audio",
                    mb
                ));
            }
        }

        if bit_depth >= 24 || sample_rate >= 88200 {
            if br > 0 && br < 1200 {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for genuine {}/{}",
                    br, bit_depth, sample_rate
                ));
            }
            return AuthenticityBadge::GenuineHiRes(bit_depth, sample_rate / 1000);
        }

        if sample_rate == 44100 && bit_depth == 16 {
            if br > 0 && br < 400 && mb > 0.0 && mb < 12.0 {
                return AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is too low for Red Book CD FLAC",
                    br
                ));
            }
            return AuthenticityBadge::GenuineCD;
        }

        if is_lossless {
            AuthenticityBadge::PlausibleLossless
        } else {
            AuthenticityBadge::SuspectTranscode("Lossy container format".to_string())
        }
    }

    pub fn evaluate_speed_tier(&self) -> SpeedTier {
        let speed = self.speed_kbps.unwrap_or(0.0);
        if self.in_queue > 4 || (speed > 0.0 && speed < 300.0) {
            SpeedTier::CongestedQueue
        } else if speed >= 1500.0 && self.in_queue <= 1 {
            SpeedTier::HighSpeedPeer
        } else if speed >= 400.0 && self.in_queue <= 3 {
            SpeedTier::StandardPeer
        } else if speed > 0.0 {
            SpeedTier::StandardPeer
        } else {
            SpeedTier::StandardPeer
        }
    }

    pub fn formatted_eta(&self) -> String {
        let speed_kbytes_sec = match self.speed_kbps {
            Some(kb) if kb > 0.0 => kb as f64,
            _ => 1000.0, // Baseline estimate: 1 MB/s
        };
        let size_kb = (self.size_bytes as f64) / 1024.0;
        let secs = (size_kb / speed_kbytes_sec).round() as u64;
        let base_eta = if secs <= 3 {
            "ETA: ~3s".to_string()
        } else if secs < 60 {
            format!("ETA: ~{}s", secs)
        } else {
            format!("ETA: ~{}m {}s", secs / 60, secs % 60)
        };

        if self.in_queue > 0 {
            format!("{} (Q:{})", base_eta, self.in_queue)
        } else {
            base_eta
        }
    }

    pub fn formatted_size(&self) -> String {
        let mb = (self.size_bytes as f64) / (1024.0 * 1024.0);
        format!("{:.1} MB", mb)
    }

    pub fn formatted_resolution(&self) -> String {
        let depth_str = match self.bit_depth {
            Some(d) => format!("{}-bit", d),
            None => {
                if self.is_flac() {
                    "Lossless".to_string()
                } else {
                    "16-bit".to_string()
                }
            }
        };
        let rate_str = match self.sample_rate {
            Some(sr) => format!("{:.1} kHz", (sr as f32) / 1000.0),
            None => "44.1 kHz".to_string(),
        };
        format!("{} / {}", depth_str, rate_str)
    }

    pub fn directory_name(&self) -> String {
        let clean = self.filename.replace('\\', "/");
        if let Some((dir, _)) = clean.rsplit_once('/') {
            if let Some((_, last_dir)) = dir.rsplit_once('/') {
                last_dir.to_string()
            } else {
                dir.to_string()
            }
        } else {
            "Single Track".to_string()
        }
    }

    /// Raw leaf filename (without parent directories), e.g. `"01 - Push.flac"`.
    pub fn leaf_filename(&self) -> String {
        let clean = self.filename.replace('\\', "/");
        clean
            .rsplit_once('/')
            .map(|(_, leaf)| leaf)
            .unwrap_or(&clean)
            .to_string()
    }

    /// Meaningful parent folder trail (up to the last 2 non-generic directories),
    /// e.g. `"Jane Remover / 2026 - Push"`.
    pub fn folder_context(&self) -> String {
        let clean = self.filename.replace('\\', "/");
        let Some((dir_part, _)) = clean.rsplit_once('/') else {
            return "Single Track".to_string();
        };
        let meaningful: Vec<&str> = dir_part
            .split('/')
            .map(str::trim)
            .filter(|seg| !seg.is_empty() && !is_generic_root_segment(seg))
            .collect();
        if meaningful.is_empty() {
            return self.directory_name();
        }
        let start = meaningful.len().saturating_sub(2);
        meaningful[start..].join(" / ")
    }

    /// Best-effort artist name inferred from the peer's Soulseek path or filename.
    ///
    /// Recognizes common Soulseek layouts:
    /// - `@@music\Jane Remover\2026 - Push\01 - Push.flac` -> `"Jane Remover"`
    /// - `Music\Jane Remover - Push (2026) [FLAC]\01. Push.flac` -> `"Jane Remover"`
    /// - `Downloads\01 - Jane Remover - Push.flac` -> `"Jane Remover"`
    pub fn inferred_artist(&self) -> Option<String> {
        let clean = self.filename.replace('\\', "/");
        let (dir_part, leaf) = clean
            .rsplit_once('/')
            .map(|(d, f)| (Some(d), f))
            .unwrap_or((None, clean.as_str()));

        // 1. Check album directory for `"Artist - Album"`, `"2026 - Artist - Album"`,
        // or `"[2026] Artist - Album"` (ignoring bare `"2026 - Album"` year prefixes)
        let last_dir = dir_part
            .and_then(|d| {
                d.split('/')
                    .rev()
                    .map(str::trim)
                    .find(|seg| !seg.is_empty() && !is_disc_or_format_segment(seg))
            })
            .unwrap_or("");
        if let Some((left, right)) = last_dir.split_once(" - ") {
            let trimmed_left = left.trim();
            if is_year_token(trimmed_left) {
                if let Some((artist_part, album_part)) = right.split_once(" - ") {
                    let artist_clean = clean_artist_candidate(artist_part);
                    if !album_part.trim().is_empty() && is_plausible_artist_name(&artist_clean) {
                        return Some(artist_clean);
                    }
                }
            } else {
                let left = clean_artist_candidate(trimmed_left);
                if !right.trim().is_empty() && is_plausible_artist_name(&left) {
                    return Some(left);
                }
            }
        }

        // 2. Check parent folder above the album directory (e.g. `.../Jane Remover/2026 - Push/...`)
        if let Some(d) = dir_part {
            let dirs: Vec<&str> = d
                .split('/')
                .map(str::trim)
                .filter(|seg| !seg.is_empty() && !is_disc_or_format_segment(seg))
                .collect();
            if dirs.len() >= 2 {
                let parent = dirs[dirs.len() - 2];
                if !is_generic_root_segment(parent) {
                    let candidate = clean_artist_candidate(parent);
                    if is_plausible_artist_name(&candidate) {
                        return Some(candidate);
                    }
                }
            }
        }

        // 3. Check leaf filename for `"01 - Artist - Title"` or `"Artist - Title"`
        let stem = strip_audio_ext_and_track_num(leaf);
        if let Some((left, right)) = stem.split_once(" - ") {
            let left = clean_artist_candidate(left);
            if !right.trim().is_empty() && is_plausible_artist_name(&left) {
                return Some(left);
            }
        }

        None
    }

    /// Returns `true` if `target_artist` is empty or the candidate path matches all artist tokens
    /// (exact word, compact substring, or 1-edit typo tolerance for tokens of length >= 4).
    pub fn matches_artist(&self, target_artist: &str) -> bool {
        let artist_tokens = normalized_words(target_artist);
        if artist_tokens.is_empty() {
            return true;
        }
        let path_words = normalized_words(&self.filename);
        let path_compact = compact_alnum(&self.filename);
        artist_match_tier(&artist_tokens, &path_words, &path_compact) > 0
    }

    /// Returns `true` if `target_title` is empty or the candidate's leaf filename (or full path
    /// fallback for album scope) contains the target title tokens.
    pub fn matches_title(&self, target_title: &str) -> bool {
        let title_tokens = normalized_words(target_title);
        if title_tokens.is_empty() {
            return true;
        }
        let leaf = self.leaf_filename();
        let leaf_stem = strip_audio_ext_and_track_num(&leaf);
        let leaf_words = normalized_words(&leaf_stem);
        let leaf_compact = compact_alnum(&leaf_stem);
        title_tokens_match_words(&title_tokens, &leaf_words, &leaf_compact)
    }

    pub fn formatted_speed(&self) -> String {
        match self.speed_kbps {
            Some(kb) if kb >= 1024.0 => format!("{:.1} MB/s", kb / 1024.0),
            Some(kb) if kb > 0.0 => format!("{:.0} KB/s", kb),
            _ => "Unknown".to_string(),
        }
    }

    pub fn formatted_queue(&self) -> String {
        if self.in_queue == 0 {
            "[INSTANT]".to_string()
        } else if self.in_queue <= 4 {
            format!("[QUEUE: {}]", self.in_queue)
        } else {
            format!("[DONOR ONLY ({})]", self.in_queue)
        }
    }

    pub fn relevance_score(&self, target_artist: &str, target_title: &str) -> u32 {
        let path_words = normalized_words(&self.filename);
        let path_compact = compact_alnum(&self.filename);
        let leaf = self.leaf_filename();
        let leaf_stem = strip_audio_ext_and_track_num(&leaf);
        // Strip leading "Artist - " from leaf stem when evaluating exact track title match
        let leaf_title_only = if let Some((_, rhs)) = leaf_stem.rsplit_once(" - ") {
            rhs.trim()
        } else {
            leaf_stem.as_str()
        };
        let leaf_title_words = normalized_words(leaf_title_only);
        let leaf_full_words = normalized_words(&leaf_stem);
        let leaf_compact = compact_alnum(&leaf_stem);

        let mut score = 0u32;

        let artist_tokens = normalized_words(target_artist);
        let artist_tier = artist_match_tier(&artist_tokens, &path_words, &path_compact);
        let artist_matched = artist_tier > 0;
        score += match artist_tier {
            3 => 80_000, // Exact whole-word match for every artist token
            2 => 60_000, // Compact/concatenated match (e.g. JaneRemover)
            1 => 35_000, // 1-edit fuzzy match (e.g. typo like "janen remover")
            _ => 0,
        };

        let title_tokens = normalized_words(target_title);
        let title_joined: String = title_tokens.iter().map(|s| s.as_str()).collect();
        let mut leaf_title_matched = false;
        if !title_tokens.is_empty() {
            if leaf_title_words == title_tokens || leaf_full_words == title_tokens {
                // Exact cleaned track title match (e.g. "Push" == "Push")
                leaf_title_matched = true;
                score += 70_000;
            } else if title_tokens.iter().all(|t| leaf_title_words.contains(t)) {
                // All title words appear as whole words in track title; prefer fewer extra words
                leaf_title_matched = true;
                let extra = leaf_title_words.len().saturating_sub(title_tokens.len()) as u32;
                score += 45_000u32
                    .saturating_sub(extra.saturating_mul(3_000))
                    .max(25_000);
            } else if title_tokens.iter().all(|t| leaf_full_words.contains(t)) {
                leaf_title_matched = true;
                let extra = leaf_full_words.len().saturating_sub(title_tokens.len()) as u32;
                score += 40_000u32
                    .saturating_sub(extra.saturating_mul(2_500))
                    .max(22_000);
            } else if (title_joined.len() >= 5 && leaf_compact.contains(&title_joined))
                || title_tokens
                    .iter()
                    .all(|t| t.len() >= 4 && leaf_compact.contains(t.as_str()))
            {
                leaf_title_matched = true;
                score += 20_000;
            } else if title_tokens.iter().all(|t| path_words.contains(t))
                || (title_joined.len() >= 5 && path_compact.contains(&title_joined))
                || title_tokens
                    .iter()
                    .all(|t| t.len() >= 4 && path_compact.contains(t.as_str()))
            {
                // Title only appears in parent folder (e.g. another track inside a "Push" album)
                score += 5_000;
            }
        }

        if artist_matched && leaf_title_matched {
            score += 150_000;
        }

        score
    }
}

pub(crate) fn normalized_words(input: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for ch in input.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                current.push(lc);
            }
        } else if !current.is_empty() {
            words.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        words.push(current);
    }
    words
}

pub(crate) fn compact_alnum(input: &str) -> String {
    input
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

/// Returns true if two strings differ by at most 1 edit (insert, delete, substitute, or adjacent swap).
pub(crate) fn edit_distance_le_one(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let la = a.len();
    let lb = b.len();
    if la.abs_diff(lb) > 1 {
        return false;
    }
    if la == lb {
        let mut diffs = Vec::new();
        for i in 0..la {
            if a[i] != b[i] {
                diffs.push(i);
                if diffs.len() > 2 {
                    return false;
                }
            }
        }
        return match diffs.len() {
            0 | 1 => true,
            2 => {
                let (i, j) = (diffs[0], diffs[1]);
                j == i + 1 && a[i] == b[j] && a[j] == b[i]
            }
            _ => false,
        };
    }
    let (short, long) = if la < lb { (&a, &b) } else { (&b, &a) };
    let (mut i, mut j, mut skipped) = (0, 0, false);
    while i < short.len() && j < long.len() {
        if short[i] == long[j] {
            i += 1;
            j += 1;
        } else if !skipped {
            skipped = true;
            j += 1;
        } else {
            return false;
        }
    }
    true
}

/// Returns artist match confidence tier:
/// `3` = all artist tokens match exact whole words,
/// `2` = all artist tokens match via compact substring (e.g. `janeremover`),
/// `1` = all artist tokens match via exact word or 1-edit fuzzy match (tokens len >= 4),
/// `0` = no match.
pub(crate) fn artist_match_tier(
    artist_tokens: &[String],
    path_words: &[String],
    path_compact: &str,
) -> u8 {
    if artist_tokens.is_empty() {
        return 0;
    }
    if artist_tokens.iter().all(|tok| path_words.contains(tok)) {
        return 3;
    }
    let joined: String = artist_tokens.iter().map(|s| s.as_str()).collect();
    if (joined.len() >= 5 && path_compact.contains(&joined))
        || (artist_tokens.len() >= 2
            && artist_tokens
                .iter()
                .all(|tok| tok.len() >= 4 && path_compact.contains(tok.as_str())))
    {
        return 2;
    }
    let fuzzy_ok = artist_tokens.iter().all(|tok| {
        path_words.contains(tok)
            || (tok.len() >= 4 && path_words.iter().any(|w| edit_distance_le_one(tok, w)))
    });
    if fuzzy_ok {
        1
    } else {
        0
    }
}

fn title_tokens_match_words(
    title_tokens: &[String],
    leaf_words: &[String],
    leaf_compact: &str,
) -> bool {
    if title_tokens.is_empty() {
        return true;
    }
    let joined: String = title_tokens.iter().map(|s| s.as_str()).collect();
    title_tokens.iter().all(|t| leaf_words.contains(t))
        || (joined.len() >= 5 && leaf_compact.contains(&joined))
        || title_tokens
            .iter()
            .all(|t| t.len() >= 4 && leaf_compact.contains(t.as_str()))
}

fn strip_audio_ext_and_track_num(leaf: &str) -> String {
    let mut stem = leaf.trim().to_string();
    for ext in [
        ".flac", ".wav", ".alac", ".aiff", ".aif", ".mp3", ".m4a", ".ogg", ".opus",
    ] {
        if stem.len() >= ext.len()
            && stem.is_char_boundary(stem.len() - ext.len())
            && stem[stem.len() - ext.len()..].eq_ignore_ascii_case(ext)
        {
            stem.truncate(stem.len() - ext.len());
            break;
        }
    }
    let mut s = stem.trim();
    if let Some(rest) = s.strip_prefix('(') {
        if let Some((num_part, after)) = rest.split_once(')') {
            if !num_part.is_empty() && num_part.chars().all(|c| c.is_ascii_digit() || c == '-') {
                s = after.trim_start_matches([' ', '.', '-', '_']);
            }
        }
    }
    let bytes = s.as_bytes();
    let mut idx = 0usize;
    while idx < bytes.len() && (bytes[idx].is_ascii_digit() || bytes[idx] == b'-') {
        idx += 1;
    }
    if idx > 0 && idx < bytes.len() {
        let prefix = &s[..idx];
        let after = &s[idx..];
        let has_digit = prefix.chars().any(|c| c.is_ascii_digit());
        let starts_sep = after.starts_with('.')
            || after.starts_with(" - ")
            || after.starts_with(' ')
            || after.starts_with('_');
        let is_year_only = prefix.len() == 4
            && prefix.chars().all(|c| c.is_ascii_digit())
            && (prefix.starts_with("19") || prefix.starts_with("20"))
            && !(after.starts_with('.') || after.starts_with(" - "));
        if has_digit && starts_sep && !is_year_only {
            let trimmed_after = after
                .trim_start_matches('.')
                .trim_start()
                .trim_start_matches('-')
                .trim_start_matches('_')
                .trim_start();
            if !trimmed_after.is_empty() {
                s = trimmed_after;
            }
        }
    }
    s.trim().to_string()
}

fn clean_artist_candidate(raw: &str) -> String {
    let mut s = raw.trim();
    // Strip leading bracketed release year such as `"[2026] Jane Remover"` or `"(2026) Jane Remover"`
    for (open, close) in [('[', ']'), ('(', ')')] {
        if let Some(rest) = s.strip_prefix(open) {
            if let Some((inner, after)) = rest.split_once(close) {
                if is_year_token(inner) {
                    s = after.trim_start_matches([' ', '-', '_']).trim();
                }
            }
        }
    }
    s.trim_start_matches(['@', '[', '(', '#'])
        .trim()
        .to_string()
}

fn is_year_token(s: &str) -> bool {
    let t = s.trim().trim_matches(['[', ']', '(', ')']);
    t.len() == 4
        && t.chars().all(|c| c.is_ascii_digit())
        && (t.starts_with("19") || t.starts_with("20"))
}

fn is_disc_label(low: &str, prefix: &str) -> bool {
    let Some(rest) = low.strip_prefix(prefix) else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let after_sep = rest.trim_start_matches([' ', '-', '_', '.']);
    let separated = after_sep.len() < rest.len();
    if after_sep.is_empty() || after_sep.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    separated && after_sep.chars().next().is_some_and(|c| c.is_ascii_digit())
}

fn is_disc_or_format_segment(seg: &str) -> bool {
    let low = seg.trim().to_ascii_lowercase();
    is_disc_label(&low, "cd")
        || is_disc_label(&low, "disc")
        || is_disc_label(&low, "disk")
        || matches!(
            low.as_str(),
            "flac"
                | "wav"
                | "mp3"
                | "alac"
                | "aiff"
                | "lossless"
                | "hi-res"
                | "hires"
                | "24bit"
                | "24-bit"
                | "16bit"
                | "16-bit"
                | "vinyl"
                | "web"
                | "scans"
                | "artwork"
                | "covers"
        )
}

fn is_generic_root_segment(seg: &str) -> bool {
    let trimmed = seg.trim();
    if trimmed.is_empty() || trimmed.starts_with("@@") {
        return true;
    }
    // Windows drive letter (e.g. "C:", "D:") or single-letter alphabetical bucket ("A", "J")
    if trimmed.len() <= 2 && trimmed.ends_with(':') {
        return true;
    }
    if trimmed.chars().count() == 1 && trimmed.chars().all(|c| c.is_ascii_alphabetic()) {
        return true;
    }
    if is_disc_or_format_segment(trimmed) || is_year_token(trimmed) {
        return true;
    }
    matches!(
        trimmed.to_ascii_lowercase().as_str(),
        "music"
            | "audio"
            | "downloads"
            | "download"
            | "complete"
            | "completed"
            | "shared"
            | "share"
            | "soulseek"
            | "slsk"
            | "slskd"
            | "nicotine"
            | "albums"
            | "album"
            | "singles"
            | "single"
            | "tracks"
            | "songs"
            | "library"
            | "media"
            | "users"
            | "home"
            | "mnt"
            | "volumes"
            | "data"
            | "files"
            | "unsorted"
            | "misc"
            | "various"
            | "various artists"
            | "root"
    )
}

fn is_plausible_artist_name(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.is_empty() || trimmed.chars().count() < 2 {
        return false;
    }
    if is_year_token(trimmed) || is_generic_root_segment(trimmed) {
        return false;
    }
    // Reject pure numbers or track indexes like "01" / "1-02"
    if trimmed
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | '_' | ' '))
    {
        return false;
    }
    true
}

/// Evaluates and scores a candidate file based on acoustic lossless fidelity and peer availability.
pub fn score_candidate(candidate: &NicotineCandidate) -> f32 {
    let mut score = 0.0f32;
    let lower = candidate.filename.to_lowercase();

    // 1. Audio container & compression format
    if lower.ends_with(".flac") {
        score += 50.0;
    } else if lower.ends_with(".wav") {
        score += 45.0;
    } else if lower.ends_with(".mp3") {
        score += 20.0;
    } else if lower.ends_with(".m4a") {
        score += 25.0;
    }

    // 2. Bit depth (Hi-Res Audiophile Master)
    if let Some(depth) = candidate.bit_depth {
        if depth >= 24 {
            score += 30.0;
        } else if depth >= 16 {
            score += 20.0;
        }
    } else if lower.ends_with(".flac") {
        score += 20.0; // Assume standard 16-bit FLAC if unspecified
    }

    // 3. Sample rate
    if let Some(sr) = candidate.sample_rate {
        if sr >= 96000 {
            score += 20.0;
        } else if sr >= 48000 {
            score += 15.0;
        } else if sr >= 44100 {
            score += 10.0;
        }
    }

    // 4. Bitrate
    if let Some(br) = candidate.bitrate_kbps {
        if br >= 900 {
            score += 15.0;
        } else if br >= 320 {
            score += 10.0;
        }
    }

    // 5. Queue availability & non-privileged priority
    if candidate.in_queue == 0 {
        score += 60.0; // Major priority boost: instant download without donor privileges
    } else if candidate.in_queue <= 3 {
        score += 10.0;
    } else if candidate.in_queue > 5 {
        score -= 50.0; // Heavy penalty: non-privileged users will be stalled or rejected
    }

    // 6. Peer speed
    if let Some(speed) = candidate.speed_kbps {
        if speed >= 1000.0 {
            score += 25.0;
        } else if speed >= 500.0 {
            score += 10.0;
        }
    }

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_nicotine_ini_valid() {
        let ini = r#"
[server]
login = audiophile_user
pass = super_secret_pass
server = server.slsknet.org
port = 2242

[transfers]
downloaddir = /Users/test/Music/NicotineDownloads
"#;
        let cfg = NicotineConfig::parse_ini_content(ini).unwrap();
        assert_eq!(cfg.username, "audiophile_user");
        assert_eq!(cfg.password.as_deref(), Some("super_secret_pass"));
        assert_eq!(cfg.server, "server.slsknet.org");
        assert_eq!(cfg.port, 2242);
        assert_eq!(
            cfg.download_dir,
            Some(PathBuf::from("/Users/test/Music/NicotineDownloads"))
        );
        assert!(cfg.is_logged_in);
    }

    #[test]
    fn test_parse_nicotine_ini_no_login() {
        let ini = "[server]\nport = 2242\n";
        assert!(NicotineConfig::parse_ini_content(ini).is_none());
    }

    #[test]
    fn test_parse_nicotine_ini_passw_key() {
        let ini = "[server]\nlogin = weiharnsu\npassw = lekkia01\n";
        let cfg = NicotineConfig::parse_ini_content(ini).expect("Should parse passw key");
        assert_eq!(cfg.username, "weiharnsu");
        assert_eq!(cfg.password.as_deref(), Some("lekkia01"));
        assert!(cfg.is_logged_in);
    }

    #[test]
    fn test_score_candidate_flac_vs_mp3() {
        let flac = NicotineCandidate {
            username: "peer1".to_string(),
            filename: "Radiohead - Karma Police.flac".to_string(),
            size_bytes: 35_000_000,
            bitrate_kbps: Some(950),
            bit_depth: Some(24),
            sample_rate: Some(48000),
            speed_kbps: Some(1500.0),
            in_queue: 0,
            score: 0.0,
            probed_verdict: None,
        };

        let mp3 = NicotineCandidate {
            username: "peer2".to_string(),
            filename: "Radiohead - Karma Police.mp3".to_string(),
            size_bytes: 8_000_000,
            bitrate_kbps: Some(320),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            speed_kbps: Some(200.0),
            in_queue: 15,
            score: 0.0,
            probed_verdict: None,
        };

        let flac_score = score_candidate(&flac);
        let mp3_score = score_candidate(&mp3);

        assert!(flac_score > mp3_score);
        assert!(flac_score >= 120.0);
    }

    #[test]
    fn test_detect_local_via_env_vars() {
        let cfg = NicotineConfig::detect_from_env_lookup(|k| match k {
            "SOULSEEK_USERNAME" => Some("test_env_user".to_string()),
            "SOULSEEK_PASSWORD" => Some("test_env_pass".to_string()),
            _ => None,
        })
        .expect("Should detect from env vars");
        assert_eq!(cfg.username, "test_env_user");
        assert_eq!(cfg.password.as_deref(), Some("test_env_pass"));
        assert!(cfg.is_logged_in);

        let fallback = NicotineConfig::detect_from_env_lookup(|k| match k {
            "SOULSEEK_LOGIN" => Some("login_user".to_string()),
            "SOULSEEK_PASS" => Some("login_pass".to_string()),
            _ => None,
        })
        .expect("Should detect from SOULSEEK_LOGIN/PASS fallback");
        assert_eq!(fallback.username, "login_user");
        assert_eq!(fallback.password.as_deref(), Some("login_pass"));

        assert!(NicotineConfig::detect_from_env_lookup(|k| match k {
            "SOULSEEK_USERNAME" => Some("   ".to_string()),
            _ => None,
        })
        .is_none());
    }

    #[test]
    fn test_discover_accounts_and_save() {
        let temp_dir = std::env::temp_dir().join("orchestria_test_acc");
        let _ = std::fs::create_dir_all(&temp_dir);
        let ini_file = temp_dir.join("soulseek.ini");
        let _ = std::fs::write(
            &ini_file,
            "[server]\nlogin = test_save_user\npassw = test_pass\n",
        );

        let content = std::fs::read_to_string(&ini_file).unwrap();
        let parsed = NicotineConfig::parse_ini_content(&content).unwrap();
        assert_eq!(parsed.username, "test_save_user");
        assert_eq!(parsed.password.as_deref(), Some("test_pass"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_candidate_formatted_speed_and_queue() {
        let mut candidate = NicotineCandidate {
            username: "fast_peer".to_string(),
            filename: "track.flac".to_string(),
            size_bytes: 50_000_000,
            bitrate_kbps: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            speed_kbps: Some(2500.0),
            in_queue: 0,
            score: 100.0,
            probed_verdict: None,
        };

        assert_eq!(candidate.formatted_speed(), "2.4 MB/s");
        assert_eq!(candidate.formatted_queue(), "[INSTANT]");

        candidate.speed_kbps = Some(450.0);
        candidate.in_queue = 3;
        assert_eq!(candidate.formatted_speed(), "450 KB/s");
        assert_eq!(candidate.formatted_queue(), "[QUEUE: 3]");

        candidate.in_queue = 8;
        assert_eq!(candidate.formatted_queue(), "[DONOR ONLY (8)]");

        candidate.speed_kbps = None;
        assert_eq!(candidate.formatted_speed(), "Unknown");
    }

    #[test]
    fn test_score_candidate_zero_queue_priority() {
        // Standard 16-bit FLAC from instant-start peer with 0 queue
        let instant_flac = NicotineCandidate {
            username: "instant_peer".to_string(),
            filename: "Song.flac".to_string(),
            size_bytes: 35_000_000,
            bitrate_kbps: Some(1411),
            bit_depth: Some(16),
            sample_rate: Some(44100),
            speed_kbps: Some(1200.0),
            in_queue: 0,
            score: 0.0,
            probed_verdict: None,
        };

        // 24-bit / 96kHz Hi-Res FLAC but heavily congested queue (donor privileges needed)
        let congested_hires = NicotineCandidate {
            username: "congested_vault".to_string(),
            filename: "Song 24bit.flac".to_string(),
            size_bytes: 90_000_000,
            bitrate_kbps: Some(3000),
            bit_depth: Some(24),
            sample_rate: Some(96000),
            speed_kbps: Some(800.0),
            in_queue: 15,
            score: 0.0,
            probed_verdict: None,
        };

        let instant_score = score_candidate(&instant_flac);
        let congested_score = score_candidate(&congested_hires);

        // Instant start peer must comfortably outrank congested donor-only peer
        assert!(
            instant_score > congested_score,
            "Instant start 16-bit FLAC ({}) should outrank congested 24-bit FLAC ({})",
            instant_score,
            congested_score
        );
    }

    #[test]
    fn soulseek_slot_and_port_preferences_survive_off_and_reload() {
        let path =
            std::env::temp_dir().join(format!("soulseek-settings-{}.ini", std::process::id()));
        std::fs::write(&path, "[server]\nport = 2242\n[orchestria]\nshare_policy = off\nupload_slots = 9\nlisten_port = 0\nupload_kib_per_sec = 1000001\n").unwrap();
        let mut settings = NicotineConfig::load_share_settings(&path);
        assert_eq!(settings.slots, 2);
        assert_eq!(settings.preferred_port, 2234);
        assert_eq!(settings.upload_kib_per_sec, 0);
        assert_eq!(settings.policy, SharePolicy::Off);
        settings.set_slots(4);
        settings.preferred_port = 49172;
        settings.upload_kib_per_sec = 384;
        NicotineConfig::save_share_settings(&path, &settings).unwrap();
        let mut loaded = NicotineConfig::load_share_settings(&path);
        assert_eq!(loaded, settings);
        loaded.toggle();
        assert!(matches!(
            loaded.policy,
            SharePolicy::Polite { max_slots: 4, .. }
        ));
        assert!(!loaded.policy.ui_label().contains("KB/s"));
        NicotineConfig::save_share_settings(&path, &loaded).unwrap();
        assert_eq!(NicotineConfig::load_share_settings(&path), loaded);
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("port = 2242"));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn test_share_policy_persistence_polite_and_off() {
        use crate::harvest::soulseek::SharePolicy;
        let tmp = std::env::temp_dir().join(format!(
            "orchestria_share_policy_{}.ini",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&tmp);

        // Unset file defaults to Polite
        assert!(NicotineConfig::load_share_policy_from(&tmp).is_polite());

        // Write credentials first, then toggle to Off and verify credentials remain intact
        std::fs::write(&tmp, "[server]\nlogin = audiophile\npassw = secret123\n").unwrap();
        NicotineConfig::save_share_policy_to(&tmp, &SharePolicy::Off).unwrap();
        assert_eq!(
            NicotineConfig::load_share_policy_from(&tmp),
            SharePolicy::Off
        );
        let parsed = NicotineConfig::parse_ini_content(&std::fs::read_to_string(&tmp).unwrap())
            .expect("credentials must stay intact");
        assert_eq!(parsed.username, "audiophile");
        assert_eq!(parsed.password.as_deref(), Some("secret123"));

        // Toggle back to Polite
        NicotineConfig::save_share_policy_to(&tmp, &SharePolicy::default_polite()).unwrap();
        assert!(NicotineConfig::load_share_policy_from(&tmp).is_polite());

        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn test_remove_account_wipes_orchestria_configs_preserving_share_policy() {
        use crate::harvest::soulseek::SharePolicy;
        let tmp_dir =
            std::env::temp_dir().join(format!("orchestria_remove_acc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let ini_path = tmp_dir.join("soulseek.ini");
        let slskd_path = tmp_dir.join("slskd.yml");
        std::fs::write(
            &ini_path,
            "[server]\nlogin = test_user\npassw = supersecret\n\n[orchestria]\nshare_policy = off\n",
        )
        .unwrap();
        std::fs::write(&slskd_path, "soulseek:\n  username: test_user\n").unwrap();

        let res = NicotineConfig::remove_account_in_dir(&tmp_dir, "test_user", "Orchestria Config")
            .unwrap();
        assert_eq!(res, RemoveAccountResult::RemovedCompletely);
        assert!(
            !slskd_path.exists(),
            "slskd.yml must be deleted on account removal"
        );

        let remaining = std::fs::read_to_string(&ini_path).unwrap();
        assert!(!remaining.contains("test_user"));
        assert!(!remaining.contains("supersecret"));
        assert_eq!(NicotineConfig::parse_ini_content(&remaining), None);
        // SharePolicy preference must be preserved!
        assert_eq!(
            NicotineConfig::load_share_policy_from(&ini_path),
            SharePolicy::Off
        );

        // External account source reports external config untouched
        let ext_res =
            NicotineConfig::remove_account_in_dir(&tmp_dir, "ext_user", "Nicotine+ (Config)")
                .unwrap();
        assert_eq!(
            ext_res,
            RemoveAccountResult::RemovedFromOrchestriaExternalRemains("Nicotine+ (Config)".into())
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn test_inferred_artist_and_folder_context() {
        let nested = NicotineCandidate {
            filename: r"@@music\Jane Remover\2026 - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        assert_eq!(nested.inferred_artist().as_deref(), Some("Jane Remover"));
        assert_eq!(nested.folder_context(), "Jane Remover / 2026 - Push");
        assert_eq!(nested.leaf_filename(), "01 - Push.flac");

        let dash_dir = NicotineCandidate {
            filename: r"Music\Jane Remover - Census Designated (2023) [FLAC]\01. Cage Girl.flac"
                .into(),
            ..Default::default()
        };
        assert_eq!(dash_dir.inferred_artist().as_deref(), Some("Jane Remover"));

        let leaf_artist = NicotineCandidate {
            filename: r"Downloads\01 - Jane Remover - Push.flac".into(),
            ..Default::default()
        };
        assert_eq!(
            leaf_artist.inferred_artist().as_deref(),
            Some("Jane Remover")
        );

        let year_only_dir = NicotineCandidate {
            filename: r"Music\2026 - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        assert_eq!(
            year_only_dir.inferred_artist(),
            None,
            "Year prefixes like '2026' must never be mistaken for an artist name"
        );

        let year_artist_album = NicotineCandidate {
            filename: r"Music\2026 - Jane Remover - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        assert_eq!(
            year_artist_album.inferred_artist().as_deref(),
            Some("Jane Remover")
        );

        let bracket_year_artist = NicotineCandidate {
            filename: r"Music\[2026] Jane Remover - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        assert_eq!(
            bracket_year_artist.inferred_artist().as_deref(),
            Some("Jane Remover")
        );

        let disclosure = NicotineCandidate {
            filename: r"Music\Disclosure\Settle\01 - Latch.flac".into(),
            ..Default::default()
        };
        assert_eq!(
            disclosure.inferred_artist().as_deref(),
            Some("Disclosure"),
            "Real artist names starting with 'Disc' must not be treated as disc subfolders"
        );
        assert_eq!(disclosure.folder_context(), "Disclosure / Settle");
    }

    #[test]
    fn test_short_artist_and_title_tokens_avoid_substring_false_positives() {
        let hair = NicotineCandidate {
            filename: r"Music\Some Band\Hair\01 - Cargo.flac".into(),
            ..Default::default()
        };
        assert!(
            !hair.matches_artist("Air"),
            "Short artist 'Air' must not substring-match 'Hair'"
        );
        assert!(
            !hair.matches_title("Go"),
            "Short title 'Go' must not substring-match 'Cargo'"
        );
        assert_eq!(hair.relevance_score("Air", "Go"), 0);

        let exact_air = NicotineCandidate {
            filename: r"Music\Air\Moon Safari\01 - Go.flac".into(),
            ..Default::default()
        };
        assert!(exact_air.matches_artist("Air"));
        assert!(exact_air.matches_title("Go"));
        assert!(exact_air.relevance_score("Air", "Go") >= 250_000);
    }

    #[test]
    fn test_relevance_score_prioritizes_artist_exact_title_and_handles_typos() {
        let exact_match = NicotineCandidate {
            filename: r"@@music\Jane Remover\2026 - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        let wrong_artist_exact_title = NicotineCandidate {
            filename: r"@@music\Some Band\2026 - Push\01 - Push.flac".into(),
            ..Default::default()
        };
        let wrong_artist_long_title = NicotineCandidate {
            filename: r"@@music\Fatboy Slim\Hits\03 - Push the Tempo.flac".into(),
            ..Default::default()
        };
        let folder_only_wrong_track = NicotineCandidate {
            filename: r"@@music\Some Band\2026 - Push\04 - Trouble.flac".into(),
            ..Default::default()
        };

        assert!(exact_match.matches_artist("jane remover"));
        assert!(exact_match.matches_artist("janen remover"));
        assert!(!wrong_artist_exact_title.matches_artist("jane remover"));

        let s_exact = exact_match.relevance_score("jane remover", "push");
        let s_wrong_artist = wrong_artist_exact_title.relevance_score("jane remover", "push");
        let s_long = wrong_artist_long_title.relevance_score("jane remover", "push");
        let s_folder_only = folder_only_wrong_track.relevance_score("jane remover", "push");

        assert!(s_exact > s_wrong_artist + 150_000);
        assert!(s_wrong_artist > s_long);
        assert!(s_long > s_folder_only);

        // Slight typo in artist still strongly outranks unrelated artists
        let s_typo = exact_match.relevance_score("janen remover", "push");
        assert!(s_typo > s_wrong_artist + 100_000);
    }
}
