use super::SlskdClient;
use std::path::{Path, PathBuf};

impl SlskdClient {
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

        let policy = crate::harvest::nicotine::NicotineConfig::load_share_policy();
        let share_dir = match &policy {
            crate::harvest::soulseek::SharePolicy::Polite { dir, .. } => Some(dir.as_path()),
            crate::harvest::soulseek::SharePolicy::Off => None,
        };
        let downloads_dir = Self::app_data_dir().join("downloads");
        let incomplete_dir = Self::app_data_dir().join("incomplete");
        let _ = std::fs::create_dir_all(&downloads_dir);
        let _ = std::fs::create_dir_all(&incomplete_dir);

        let shares_block = Self::shares_block(share_dir);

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

    /// Discovers stored `(username, password)` from Orchestria/Nicotine+/slskd configs.
    pub(super) fn detect_saved_credentials() -> Option<(String, String)> {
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

    pub(crate) const PART_FILTER: &'static str =
        r"(?i)(\.part(\.[0-9]+\.[0-9]+|-frag[0-9]+)?|\.ytdl)$";

    fn shares_block(dir: Option<&Path>) -> String {
        let directories = dir
            .filter(|d| d.is_dir())
            .map(|d| format!("[{}]", Self::yaml_quote(&d.to_string_lossy())))
            .unwrap_or_else(|| "[]".to_string());
        format!(
            "shares:\n  directories: {directories}\n  filters:\n    - '{}'\n",
            Self::PART_FILTER
        )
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
        updated.push_str(&Self::shares_block(share_dir));
        if updated != content {
            Self::write_secret_file(&path, &updated)?;
        }
        Ok(())
    }
}
