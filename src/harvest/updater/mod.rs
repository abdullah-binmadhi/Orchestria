mod install;
mod notes;
pub mod state_machine;

#[cfg(test)]
mod tests;

pub use install::*;
pub use notes::*;
pub use state_machine::*;

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Default GitHub repository used for self-update checks.
pub const UPDATE_REPO: &str = "abdullah-binmadhi/Orchestria";

/// Minimum valid size (1 MB) for an extracted Orchestria native executable.
pub const MIN_VALID_BINARY_BYTES: u64 = 1_000_000;

/// Release signing key, in minisign's base64 format.
/// When configured (non-empty), `apply_self_update` enforces Ed25519 signature verification on
/// `SHA256SUMS.minisig` in addition to `SHA256SUMS` digest and native binary magic verification.
pub const UPDATE_PUBLIC_KEY: &str = "RWQoxXAAqo6ZNmIo4jcnQER2kQq5TbsafoxxljDBJ94yl1OLYLPfqEHs";

/// GitHub Release API JSON structures.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    pub name: Option<String>,
    pub body: Option<String>,
    #[serde(default)]
    pub assets: Vec<GitHubAsset>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
}

/// How the currently running `orchestria` binary was installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum InstallChannel {
    #[default]
    Standalone,
    Cargo,
    Homebrew,
    Pacman,
    Apt,
    Dnf,
    Scoop,
    Nix,
    SystemReadOnly,
}

impl InstallChannel {
    /// True when managed by an external package manager or read-only system directory.
    pub fn is_externally_managed(self) -> bool {
        !matches!(self, Self::Standalone | Self::Cargo)
    }

    /// Standalone GitHub Releases installs receive both SemVer tags and rolling `main@sha` builds.
    pub fn allows_rolling_updates(self) -> bool {
        matches!(self, Self::Standalone)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Standalone => "Standalone",
            Self::Cargo => "Cargo (crates.io)",
            Self::Homebrew => "Homebrew",
            Self::Pacman => "Arch / AUR",
            Self::Apt => "Debian / APT",
            Self::Dnf => "Fedora / RPM",
            Self::Scoop => "Windows Scoop",
            Self::Nix => "Nix",
            Self::SystemReadOnly => "System Package",
        }
    }

    pub fn upgrade_command(self) -> Option<&'static str> {
        match self {
            Self::Homebrew => Some("brew upgrade orchestria"),
            Self::Pacman => Some("yay -Syu orchestria-bin  (or: paru -Syu orchestria-bin)"),
            Self::Apt => Some("sudo apt update && sudo apt upgrade"),
            Self::Dnf => Some("sudo dnf upgrade orchestria"),
            Self::Scoop => Some("scoop update orchestria"),
            Self::Nix => Some("nix profile upgrade orchestria"),
            Self::SystemReadOnly => {
                Some("Update via your system package manager or install script")
            }
            Self::Standalone | Self::Cargo => None,
        }
    }

    pub fn upgrade_banner(self) -> Option<String> {
        let cmd = self.upgrade_command()?;
        Some(format!("Managed by {} — run: {}", self.label(), cmd))
    }
}

/// User preference for how Orchestria handles incoming updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum AutoUpdateMode {
    /// Download, verify SHA-256, install, and auto-relaunch when audio/downloads are idle.
    #[default]
    AutoInstall,
    /// Show the Update Available popup and wait for user confirmation.
    Notify,
    /// Disable automatic background checks (manual `Ctrl+U` / `orchestria update` still works).
    Disabled,
}

impl AutoUpdateMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::AutoInstall => "Auto-Install",
            Self::Notify => "Notify Me",
            Self::Disabled => "Off",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::AutoInstall => "Downloads, verifies, and relaunches automatically when idle",
            Self::Notify => "Shows the Update Available popup and waits for your click",
            Self::Disabled => "Manual checks only (press Ctrl+U or run `orchestria update`)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::AutoInstall => Self::Notify,
            Self::Notify => Self::Disabled,
            Self::Disabled => Self::AutoInstall,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct UpdatePrefs {
    #[serde(default)]
    mode: AutoUpdateMode,
}

pub fn update_prefs_path() -> PathBuf {
    crate::driver::bundle::user_driver_cache_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::driver::bundle::user_driver_cache_dir)
        .join("update_prefs.json")
}

pub fn load_auto_update_mode() -> AutoUpdateMode {
    load_auto_update_mode_from(&update_prefs_path())
}

pub fn load_auto_update_mode_from(path: &Path) -> AutoUpdateMode {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<UpdatePrefs>(&raw).ok())
        .map(|p| p.mode)
        .unwrap_or_default()
}

pub fn save_auto_update_mode(mode: AutoUpdateMode) {
    let _ = save_auto_update_mode_to(&update_prefs_path(), mode);
}

pub fn save_auto_update_mode_to(path: &Path, mode: AutoUpdateMode) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(&UpdatePrefs { mode })?;
    std::fs::write(path, json)
}

/// Returns a clean display version label for the currently running build (e.g. `v0.2.0 (43d0389)`).
pub fn current_display_version_label() -> String {
    let ver = env!("CARGO_PKG_VERSION").trim_start_matches(['v', 'V']);
    let sha = current_build_sha();
    if sha != "unknown" && !sha.is_empty() {
        format!("v{} ({})", ver, short_sha(sha))
    } else {
        format!("v{}", ver)
    }
}

/// Information about an available update (SemVer release or rolling commit release).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub download_url: String,
    pub release_name: String,
    pub release_notes: String,
    pub remote_sha: Option<String>,
    pub simple_notes: Vec<String>,
    pub is_homebrew: bool,
    #[serde(default)]
    pub install_channel: InstallChannel,
    pub driver_version: Option<u32>,
}

impl UpdateInfo {
    pub fn effective_channel(&self) -> InstallChannel {
        if self.is_homebrew && self.install_channel == InstallChannel::Standalone {
            InstallChannel::Homebrew
        } else {
            self.install_channel
        }
    }

    pub fn is_externally_managed(&self) -> bool {
        self.effective_channel().is_externally_managed()
    }

    pub fn external_upgrade_hint(&self) -> Option<String> {
        self.effective_channel().upgrade_banner()
    }

    /// Human-friendly label for the incoming build (e.g. `0.2.0 (a1b2c3d)`).
    pub fn display_version(&self) -> String {
        let clean = self
            .latest_version
            .trim()
            .trim_start_matches('v')
            .trim_start_matches('V')
            .trim_end_matches("-rolling");
        match self.remote_sha.as_deref() {
            Some(sha) if sha != "unknown" && !sha.is_empty() => {
                format!("{} ({})", clean, short_sha(sha))
            }
            _ => clean.to_string(),
        }
    }

    /// Human-friendly label for the currently running build.
    pub fn current_display_version(&self) -> String {
        let clean = self
            .current_version
            .trim()
            .trim_start_matches('v')
            .trim_start_matches('V');
        let sha = current_build_sha();
        if sha != "unknown" && !sha.is_empty() {
            format!("{} ({})", clean, short_sha(sha))
        } else {
            clean.to_string()
        }
    }
}

/// Persisted state tracking the last seen build SHA and any pending Post-Update "What's New" popup.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LastSeenBuild {
    pub last_seen_sha: String,
    pub last_seen_version: String,
    pub pending_whats_new: Vec<String>,
    pub updated_to_label: Option<String>,
}

/// Returns the compile-time Git SHA baked by `build.rs`, or `"unknown"`.
pub fn current_build_sha() -> &'static str {
    option_env!("ORCHESTRIA_GIT_SHA").unwrap_or("unknown")
}

/// Returns the compile-time Unix commit timestamp baked by `build.rs`, or `0`.
pub fn current_commit_timestamp() -> i64 {
    option_env!("ORCHESTRIA_COMMIT_TS")
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(0)
}

/// Formats a Git SHA down to its 7-character short form.
pub fn short_sha(sha: &str) -> &str {
    let trimmed = sha.trim();
    if trimmed.len() >= 7 {
        &trimmed[..7]
    } else {
        trimmed
    }
}

/// Extracts `<!-- orchestria-sha:40_HEX_CHARS -->` from a GitHub Release body.
pub fn extract_release_sha(body: Option<&str>) -> Option<String> {
    let text = body?;
    let marker = "<!-- orchestria-sha:";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find("-->")?;
    let sha = rest[..end].trim().to_ascii_lowercase();
    if sha.len() >= 7 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(sha)
    } else {
        None
    }
}

/// Extracts `<!-- orchestria-ts:UNIX_EPOCH -->` from a GitHub Release body.
pub fn extract_release_timestamp(body: Option<&str>) -> Option<i64> {
    let text = body?;
    let marker = "<!-- orchestria-ts:";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find("-->")?;
    rest[..end].trim().parse::<i64>().ok()
}

/// Extracts `<!-- orchestria-driver-ver:N -->` from a GitHub Release body.
pub fn extract_release_driver_version(body: Option<&str>) -> Option<u32> {
    let text = body?;
    let marker = "<!-- orchestria-driver-ver:";
    let start = text.find(marker)? + marker.len();
    let rest = &text[start..];
    let end = rest.find("-->")?;
    rest[..end].trim().parse::<u32>().ok()
}

/// Checks if a given executable path resides inside a Homebrew prefix or Cellar.
pub fn is_homebrew_binary_path(path: &Path) -> bool {
    let s = path.to_string_lossy().replace('\\', "/");
    s.contains("/Cellar/orchestria/")
        || s.contains("/Caskroom/orchestria/")
        || s.contains("/homebrew/bin/orchestria")
        || s.contains("/linuxbrew/.linuxbrew/bin/orchestria")
}

pub(super) fn resolved_current_exe() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    Some(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Human-readable path of the running executable (for the Update Info tab).
pub fn current_executable_display_path() -> String {
    capture_launch_exe_path()
        .or_else(resolved_current_exe)
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "unknown".to_string())
}

/// Pure, side-effect-free path classification for well-known package manager install roots.
pub fn classify_install_channel_by_path(path: &Path) -> Option<InstallChannel> {
    let norm = path.to_string_lossy().replace('\\', "/");
    let lower = norm.to_ascii_lowercase();
    if is_homebrew_binary_path(path) {
        return Some(InstallChannel::Homebrew);
    }
    if norm.starts_with("/nix/store/") || norm.contains("/.nix-profile/") {
        return Some(InstallChannel::Nix);
    }
    if lower.contains("/scoop/apps/orchestria/") || lower.contains("/scoop/shims/") {
        return Some(InstallChannel::Scoop);
    }
    if lower.contains("/.cargo/bin/") {
        return Some(InstallChannel::Cargo);
    }
    None
}

#[cfg(unix)]
fn is_system_binary_prefix(path: &Path) -> bool {
    let norm = path.to_string_lossy();
    norm.starts_with("/usr/bin/")
        || norm.starts_with("/usr/local/bin/")
        || norm.starts_with("/bin/")
        || norm.starts_with("/opt/")
}

#[cfg(unix)]
fn probe_unix_package_owner(path: &Path) -> Option<InstallChannel> {
    use std::process::Stdio;
    let probes: &[(&str, &[&str], InstallChannel)] = &[
        ("/usr/bin/pacman", &["-Qo"], InstallChannel::Pacman),
        ("/usr/bin/dpkg", &["-S"], InstallChannel::Apt),
        ("/usr/bin/rpm", &["-qf"], InstallChannel::Dnf),
    ];
    for (bin, args, channel) in probes {
        if !Path::new(bin).is_file() {
            continue;
        }
        let ok = std::process::Command::new(bin)
            .args(*args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            return Some(*channel);
        }
    }
    None
}

#[cfg(unix)]
fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".orchestria-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Detects how the currently running `orchestria` executable was installed (cached for process lifetime).
pub fn detect_install_channel() -> InstallChannel {
    static CACHED: std::sync::OnceLock<InstallChannel> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        let Some(exe) = capture_launch_exe_path().or_else(resolved_current_exe) else {
            return InstallChannel::Standalone;
        };
        if let Some(ch) = classify_install_channel_by_path(&exe) {
            return ch;
        }
        #[cfg(unix)]
        if is_system_binary_prefix(&exe) {
            if let Some(ch) = probe_unix_package_owner(&exe) {
                return ch;
            }
            if let Some(parent) = exe.parent() {
                if !is_dir_writable(parent) {
                    return InstallChannel::SystemReadOnly;
                }
            }
        }
        InstallChannel::Standalone
    })
}

/// Checks if the currently executing binary is managed by Homebrew.
pub fn is_homebrew_install() -> bool {
    detect_install_channel() == InstallChannel::Homebrew
}

/// Parses a semantic version string (e.g., "0.2.1" or "v0.2.1-rolling") into (major, minor, patch).
pub fn parse_semver(v: &str) -> (u32, u32, u32) {
    let clean = v.trim().trim_start_matches('v').trim_start_matches('V');
    let mut parts = clean.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts
        .next()
        .and_then(|s| s.split('-').next()?.parse().ok())
        .unwrap_or(0);
    (major, minor, patch)
}

/// Compares two version strings. Returns true if `remote` is strictly newer than `local`.
pub fn is_newer_version(local: &str, remote: &str) -> bool {
    let (l_maj, l_min, l_pat) = parse_semver(local);
    let (r_maj, r_min, r_pat) = parse_semver(remote);

    if r_maj > l_maj {
        return true;
    }
    if r_maj == l_maj && r_min > l_min {
        return true;
    }
    if r_maj == l_maj && r_min == l_min && r_pat > l_pat {
        return true;
    }

    false
}

/// Returns the expected release asset archive name for the current platform.
pub fn expected_asset_name() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    return "orchestria-macos-arm64.tar.gz";

    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    return "orchestria-macos-x86_64.tar.gz";

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    return "orchestria-linux-x86_64.tar.gz";

    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    return "orchestria-linux-arm64.tar.gz";

    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    return "orchestria-windows-x64.zip";

    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
        all(target_os = "windows", target_arch = "x86_64")
    )))]
    return "orchestria.tar.gz";
}

/// Evaluates a `GitHubRelease` against the running binary's SemVer version, commit SHA, and timestamp.
/// Returns `UpdateInfo` always so callers can inspect `has_update` or display release metadata.
pub fn evaluate_release_update(
    release: &GitHubRelease,
    current_version: &str,
    local_sha: &str,
    local_ts: i64,
    asset_name: &str,
    is_homebrew: bool,
) -> UpdateInfo {
    let channel = if is_homebrew {
        InstallChannel::Homebrew
    } else {
        InstallChannel::Standalone
    };
    evaluate_release_update_for_channel(
        release,
        current_version,
        local_sha,
        local_ts,
        asset_name,
        channel,
    )
}

/// Channel-aware release evaluator. Only `Standalone` installs trigger on same-SemVer `-rolling`
/// commits so package-manager users never see false alerts for unpublished rolling commits.
pub fn evaluate_release_update_for_channel(
    release: &GitHubRelease,
    current_version: &str,
    local_sha: &str,
    local_ts: i64,
    asset_name: &str,
    channel: InstallChannel,
) -> UpdateInfo {
    let remote_tag = release.tag_name.trim().to_string();
    let remote_sha = extract_release_sha(release.body.as_deref());
    let remote_ts = extract_release_timestamp(release.body.as_deref()).unwrap_or(0);
    let driver_version = extract_release_driver_version(release.body.as_deref());

    let semver_newer = is_newer_version(current_version, &remote_tag);
    let is_rolling_tag = remote_tag.ends_with("-rolling") || remote_tag == "latest";
    let remote_not_older_semver = !is_newer_version(&remote_tag, current_version);

    let sha_differs = match remote_sha.as_deref() {
        Some(r_sha) if local_sha != "unknown" && !local_sha.is_empty() => {
            !r_sha.eq_ignore_ascii_case(local_sha)
        }
        _ => false,
    };
    let timestamp_not_older = remote_ts == 0 || local_ts == 0 || remote_ts >= local_ts;

    let rolling_newer = channel.allows_rolling_updates()
        && is_rolling_tag
        && remote_not_older_semver
        && sha_differs
        && timestamp_not_older;
    let matching_asset = release
        .assets
        .iter()
        .find(|a| a.name == asset_name || a.name.contains(asset_name));
    let asset_available = release.assets.is_empty() || matching_asset.is_some();
    let has_update = (semver_newer || rolling_newer) && asset_available;

    let download_url = matching_asset
        .map(|a| a.browser_download_url.clone())
        .unwrap_or_else(|| {
            format!(
                "https://github.com/{}/releases/download/{}/{}",
                UPDATE_REPO, remote_tag, asset_name
            )
        });

    let raw_notes = release.body.clone().unwrap_or_default();
    let simple_notes = simplify_release_notes(&raw_notes);

    UpdateInfo {
        current_version: current_version.to_string(),
        latest_version: remote_tag,
        has_update,
        download_url,
        release_name: release.name.clone().unwrap_or_default(),
        release_notes: raw_notes,
        remote_sha,
        simple_notes,
        is_homebrew: channel == InstallChannel::Homebrew,
        install_channel: channel,
        driver_version,
    }
}

pub(super) fn updater_user_agent() -> String {
    format!("Orchestria-SelfUpdater/{}", env!("CARGO_PKG_VERSION"))
}

/// Checks the GitHub Releases API for the latest version (SemVer or rolling commit release).
pub async fn check_latest_release(repo: &str) -> Result<Option<UpdateInfo>, String> {
    let url = format!("https://api.github.com/repos/{}/releases/latest", repo);

    let res = crate::harvest::http::shared_client()
        .get(&url)
        .header(reqwest::header::USER_AGENT, updater_user_agent())
        .timeout(std::time::Duration::from_secs(15))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("GitHub API request failed: {}", e))?;

    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }

    if !res.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", res.status()));
    }

    let release: GitHubRelease = res
        .json()
        .await
        .map_err(|e| format!("Failed to parse GitHub release JSON: {}", e))?;

    let info = evaluate_release_update_for_channel(
        &release,
        env!("CARGO_PKG_VERSION"),
        current_build_sha(),
        current_commit_timestamp(),
        expected_asset_name(),
        detect_install_channel(),
    );

    Ok(Some(info))
}

/// Path to `last_seen_build.json` used to trigger the one-time Post-Update "What's New" Welcome popup.
pub fn last_seen_build_path() -> PathBuf {
    crate::driver::bundle::user_driver_cache_dir()
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::driver::bundle::user_driver_cache_dir)
        .join("last_seen_build.json")
}

/// Records the incoming update's plain-English release notes before restarting so the newly launched
/// binary can display the "What's New & Fixed" welcome popup once on startup.
pub fn record_pending_post_update_welcome(info: &UpdateInfo) {
    let _ = record_pending_post_update_welcome_at(&last_seen_build_path(), info);
}

pub fn record_pending_post_update_welcome_at(
    path: &Path,
    info: &UpdateInfo,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let state = LastSeenBuild {
        last_seen_sha: info
            .remote_sha
            .clone()
            .unwrap_or_else(|| current_build_sha().to_string()),
        last_seen_version: info.latest_version.clone(),
        pending_whats_new: if info.simple_notes.is_empty() {
            simplify_release_notes(&info.release_notes)
        } else {
            info.simple_notes.clone()
        },
        updated_to_label: Some(info.display_version()),
    };
    let json = serde_json::to_string_pretty(&state)?;
    std::fs::write(path, json)
}

/// Consumes and clears any pending Post-Update Welcome notes stored before restart.
pub fn take_post_update_welcome() -> Option<(String, Vec<String>)> {
    take_post_update_welcome_at(&last_seen_build_path())
}

pub fn take_post_update_welcome_at(path: &Path) -> Option<(String, Vec<String>)> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut state: LastSeenBuild = serde_json::from_str(&raw).ok()?;
    if state.pending_whats_new.is_empty() {
        return None;
    }
    let notes = std::mem::take(&mut state.pending_whats_new);
    let label = state
        .updated_to_label
        .take()
        .unwrap_or_else(|| state.last_seen_version.clone());
    state.last_seen_sha = current_build_sha().to_string();
    state.last_seen_version = env!("CARGO_PKG_VERSION").to_string();
    if let Ok(json) = serde_json::to_string_pretty(&state) {
        let _ = std::fs::write(path, json);
    }
    Some((label, notes))
}

/// Checks for a one-time Post-Update "What's New" Welcome popup — triggers both after an in-app
/// self-update AND whenever the binary's version or commit SHA changed externally (via `install.sh`,
/// `orchestria update`, Homebrew/AUR, or local push sync).
pub fn check_or_take_post_update_welcome() -> Option<(String, Vec<String>)> {
    check_or_take_post_update_welcome_at(
        &last_seen_build_path(),
        env!("CARGO_PKG_VERSION"),
        current_build_sha(),
    )
}

pub fn check_or_take_post_update_welcome_at(
    path: &Path,
    running_version: &str,
    running_sha: &str,
) -> Option<(String, Vec<String>)> {
    let running_label = if running_sha != "unknown" && !running_sha.is_empty() {
        format!(
            "{} ({})",
            running_version.trim_start_matches(['v', 'V']),
            short_sha(running_sha)
        )
    } else {
        running_version.trim_start_matches(['v', 'V']).to_string()
    };

    let Ok(raw) = std::fs::read_to_string(path) else {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let initial = LastSeenBuild {
            last_seen_sha: running_sha.to_string(),
            last_seen_version: running_version.to_string(),
            pending_whats_new: Vec::new(),
            updated_to_label: None,
        };
        if let Ok(json) = serde_json::to_string_pretty(&initial) {
            let _ = std::fs::write(path, json);
        }
        return None;
    };

    let Ok(mut state) = serde_json::from_str::<LastSeenBuild>(&raw) else {
        return None;
    };

    if !state.pending_whats_new.is_empty() {
        let pending_notes = std::mem::take(&mut state.pending_whats_new);
        let label = state
            .updated_to_label
            .take()
            .unwrap_or_else(|| running_label.clone());
        state.last_seen_sha = running_sha.to_string();
        state.last_seen_version = running_version.to_string();
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(path, json);
        }
        let notes = if !BUILTIN_CURRENT_RELEASE_NOTES.is_empty() {
            default_current_release_notes()
        } else {
            pending_notes
        };
        return Some((label, notes));
    }

    let version_changed = !state.last_seen_version.is_empty()
        && state.last_seen_version.trim_start_matches(['v', 'V'])
            != running_version.trim_start_matches(['v', 'V']);
    let sha_changed = !state.last_seen_sha.is_empty()
        && state.last_seen_sha != "unknown"
        && running_sha != "unknown"
        && !state.last_seen_sha.eq_ignore_ascii_case(running_sha);

    if version_changed || sha_changed {
        state.last_seen_sha = running_sha.to_string();
        state.last_seen_version = running_version.to_string();
        state.updated_to_label = None;
        if let Ok(json) = serde_json::to_string_pretty(&state) {
            let _ = std::fs::write(path, json);
        }
        return Some((running_label, default_current_release_notes()));
    }

    None
}
