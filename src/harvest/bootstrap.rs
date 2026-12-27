use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// Progress information for tool downloading.
#[derive(Debug, Clone)]
pub struct DownloadProgress {
    pub tool_name: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub is_finished: bool,
    pub error: Option<String>,
}

/// Status of an external dependency tool.
#[derive(Debug, Clone)]
pub struct ToolInfo {
    pub name: String,
    pub is_installed: bool,
    pub resolved_path: Option<PathBuf>,
    pub version: Option<String>,
}

/// Resolver for external media binaries (`yt-dlp`, `ffmpeg`, etc.)
pub struct ToolResolver;

impl ToolResolver {
    /// Return the user-isolated directory for Orchestria external tools (`~/.local/share/orchestria/bin` on Unix, `%APPDATA%\Orchestria\bin` on Windows).
    pub fn user_tools_dir() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let p = PathBuf::from(appdata).join("Orchestria").join("bin");
            return p;
        }

        if let Ok(home) = std::env::var("HOME") {
            let p = PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("orchestria")
                .join("bin");
            return p;
        }

        PathBuf::from("/tmp/orchestria_tools")
    }

    /// Return sibling `./bin` directory next to the current running executable.
    pub fn sibling_tools_dir() -> Option<PathBuf> {
        if let Ok(exe_path) = std::env::current_exe() {
            if let Some(parent) = exe_path.parent() {
                let sibling_bin = parent.join("bin");
                if sibling_bin.is_dir() {
                    return Some(sibling_bin);
                }
                let sibling_tools = parent.join("tools");
                if sibling_tools.is_dir() {
                    return Some(sibling_tools);
                }
            }
        }
        None
    }

    fn is_executable_file(path: &Path) -> bool {
        if !path.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(path)
                .map(|m| m.permissions().mode() & 0o111 != 0)
                .unwrap_or(false)
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    /// Resolve the executable path of a given tool name using priority:
    /// 1. Orchestria User Tools directory (`~/.local/share/orchestria/bin`)
    /// 2. Sibling directory (`./bin` or `./tools`)
    /// 3. Global system `PATH`
    pub fn resolve_tool(name: &str) -> Option<PathBuf> {
        let exe_name = if cfg!(target_os = "windows") {
            format!("{}.exe", name)
        } else {
            name.to_string()
        };

        // 1. Check user isolated tools directory
        let user_bin = Self::user_tools_dir().join(&exe_name);
        if Self::is_executable_file(&user_bin) {
            return Some(user_bin);
        }

        // 2. Check sibling directory
        if let Some(sibling) = Self::sibling_tools_dir() {
            let sibling_bin = sibling.join(&exe_name);
            if Self::is_executable_file(&sibling_bin) {
                return Some(sibling_bin);
            }
        }

        // 3. Check system PATH
        if let Ok(path_var) = std::env::var("PATH") {
            let separator = if cfg!(target_os = "windows") {
                ';'
            } else {
                ':'
            };
            for dir in path_var.split(separator) {
                if dir.is_empty() {
                    continue;
                }
                let candidate = Path::new(dir).join(&exe_name);
                if Self::is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }

        None
    }

    /// Dedicated directory for Orchestria-managed `slskd` runtime files (binary + any companion assets).
    pub fn slskd_runtime_dir() -> PathBuf {
        Self::user_tools_dir()
            .parent()
            .map(|p| p.join("slskd-runtime"))
            .unwrap_or_else(|| Self::user_tools_dir().join("slskd-runtime"))
    }

    /// Resolve the `slskd` binary across Orchestria's managed runtime dir, user tools dir,
    /// workspace `tools/slskd/`, and system `PATH`.
    pub fn resolve_slskd() -> Option<PathBuf> {
        let exe_name = if cfg!(target_os = "windows") {
            "slskd.exe"
        } else {
            "slskd"
        };

        // 1. Orchestria auto-bootstrapped slskd runtime directory
        let runtime_bin = Self::slskd_runtime_dir().join(exe_name);
        if runtime_bin.is_file() {
            return Some(runtime_bin);
        }

        // 2. Standard tool resolution (user bin dir, sibling bin/tools, system PATH)
        if let Some(found) = Self::resolve_tool("slskd") {
            return Some(found);
        }

        // 3. Local workspace dev paths
        let local_dev = PathBuf::from("tools/slskd").join(exe_name);
        if local_dev.is_file() {
            return Some(local_dev);
        }
        if let Ok(home) = std::env::var("HOME") {
            let workspace_dev = PathBuf::from(home)
                .join("Projects/Orchestria/tools/slskd")
                .join(exe_name);
            if workspace_dev.is_file() {
                return Some(workspace_dev);
            }
        }

        None
    }

    /// Check the status and version of a specific tool.
    pub fn probe_tool(name: &str) -> ToolInfo {
        if let Some(path) = Self::resolve_tool(name) {
            let version = Self::fetch_version(&path);
            ToolInfo {
                name: name.to_string(),
                is_installed: true,
                resolved_path: Some(path),
                version,
            }
        } else {
            ToolInfo {
                name: name.to_string(),
                is_installed: false,
                resolved_path: None,
                version: None,
            }
        }
    }

    fn fetch_version(path: &Path) -> Option<String> {
        let is_ffmpeg = path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.eq_ignore_ascii_case("ffmpeg"))
            .unwrap_or(false);
        let arg = if is_ffmpeg { "-version" } else { "--version" };
        let output = Command::new(path).arg(arg).output().ok()?;
        if output.status.success() {
            let s = String::from_utf8_lossy(&output.stdout);
            let first_line = s.lines().next().unwrap_or("").trim();
            if !first_line.is_empty() {
                return Some(first_line.to_string());
            }
        }
        None
    }

    /// Prepends `dir` to a `PATH`-formatted string unless already present.
    pub fn prepend_dir_to_path_value(current_path: &str, dir: &str) -> String {
        if current_path.contains(dir) {
            current_path.to_string()
        } else {
            let separator = if cfg!(target_os = "windows") {
                ";"
            } else {
                ":"
            };
            format!("{}{}{}", dir, separator, current_path)
        }
    }

    /// Prepend the user tools directory to the current process `PATH` (at most once per process).
    pub fn activate_user_tools_path() {
        static ACTIVATED: std::sync::Once = std::sync::Once::new();
        ACTIVATED.call_once(|| {
            let tools_dir = Self::user_tools_dir();
            if let Some(tools_str) = tools_dir.to_str() {
                let current_path = std::env::var("PATH").unwrap_or_default();
                let new_path = Self::prepend_dir_to_path_value(&current_path, tools_str);
                if new_path != current_path {
                    std::env::set_var("PATH", new_path);
                }
            }
        });
    }
}

/// Official download URL resolver for static release binaries.
pub struct OfficialToolUrls;

impl OfficialToolUrls {
    /// Get official static binary download URL for `yt-dlp`.
    pub fn yt_dlp_url() -> (&'static str, &'static str) {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos",
            "yt-dlp",
        );

        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_macos",
            "yt-dlp",
        );

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux",
            "yt-dlp",
        );

        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp_linux_aarch64",
            "yt-dlp",
        );

        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp.exe",
            "yt-dlp.exe",
        );

        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64")
        )))]
        return (
            "https://github.com/yt-dlp/yt-dlp/releases/latest/download/yt-dlp",
            "yt-dlp",
        );
    }

    /// Official static `ffmpeg` release archive URL and archive filename for the current OS/arch.
    /// Returns `(url, archive_filename, binary_name)`.
    pub fn ffmpeg_static_url() -> Option<(&'static str, &'static str, &'static str)> {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        return Some((
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linux64-gpl.tar.xz",
            "ffmpeg.tar.xz",
            "ffmpeg",
        ));

        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        return Some((
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-linuxarm64-gpl.tar.xz",
            "ffmpeg.tar.xz",
            "ffmpeg",
        ));

        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return Some((
            "https://ffmpeg.martin-riedl.de/redirect/latest/macos/arm64/release/ffmpeg.zip",
            "ffmpeg.zip",
            "ffmpeg",
        ));

        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        return Some((
            "https://ffmpeg.martin-riedl.de/redirect/latest/macos/amd64/release/ffmpeg.zip",
            "ffmpeg.zip",
            "ffmpeg",
        ));

        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        return Some((
            "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip",
            "ffmpeg.zip",
            "ffmpeg.exe",
        ));

        #[cfg(not(any(
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "x86_64")
        )))]
        None
    }

    /// Official GitHub release asset suffix for `slskd/slskd` matching the current OS and CPU architecture.
    pub fn slskd_asset_suffix() -> &'static str {
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        return "osx-arm64.zip";

        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        return "osx-x64.zip";

        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        return "linux-x64.zip";

        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        return "linux-arm64.zip";

        #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
        return "win-x64.zip";

        #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
        return "win-arm64.zip";

        #[cfg(not(any(
            all(target_os = "macos", target_arch = "aarch64"),
            all(target_os = "macos", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "x86_64"),
            all(target_os = "linux", target_arch = "aarch64"),
            all(target_os = "windows", target_arch = "x86_64"),
            all(target_os = "windows", target_arch = "aarch64")
        )))]
        return "linux-x64.zip";
    }
}

/// Asynchronous bootstrapper that downloads missing tools into Orchestria's isolated user directory.
pub struct ToolBootstrapper;

impl ToolBootstrapper {
    /// Downloads `url` into `dest_path`. The body is written to a temporary file first, so a failed or
    /// truncated transfer never replaces an existing file. With `expected_sha256`, the finished file must
    /// match that digest before it is moved into place.
    pub async fn download_file<F>(
        url: &str,
        dest_path: &Path,
        progress_cb: F,
        cancel_signal: Arc<AtomicBool>,
        expected_sha256: Option<&str>,
    ) -> Result<(), String>
    where
        F: Fn(u64, Option<u64>) + Send + 'static,
    {
        if let Some(parent) = dest_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let res = crate::harvest::http::shared_client()
            .get(url)
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await
            .map_err(|e| format!("HTTP request failed: {}", e))?;

        if !res.status().is_success() {
            return Err(format!(
                "Download failed with HTTP status: {}",
                res.status()
            ));
        }

        let temp_dest = dest_path.with_extension("tmp_download");
        if let Err(e) =
            Self::stream_body_to_file(res, &temp_dest, &progress_cb, &cancel_signal).await
        {
            let _ = std::fs::remove_file(&temp_dest);
            return Err(e);
        }

        if let Some(expected) = expected_sha256 {
            let actual = match crate::harvest::integrity::sha256_file(&temp_dest) {
                Ok(h) => h,
                Err(e) => {
                    let _ = std::fs::remove_file(&temp_dest);
                    return Err(e);
                }
            };
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                let _ = std::fs::remove_file(&temp_dest);
                return Err(format!(
                    "Checksum mismatch for {}: expected {}, got {}",
                    url,
                    expected.trim(),
                    actual
                ));
            }
        }

        #[cfg(windows)]
        {
            let _ = std::fs::remove_file(dest_path);
        }
        if let Err(e) = std::fs::rename(&temp_dest, dest_path) {
            let _ = std::fs::remove_file(&temp_dest);
            return Err(format!(
                "Failed to move downloaded file to destination: {}",
                e
            ));
        }

        // On Unix, apply executable permission (0o755)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(metadata) = std::fs::metadata(dest_path) {
                let mut perms = metadata.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(dest_path, perms);
            }
        }

        Ok(())
    }

    /// Streams the response body into `temp_dest`. A network error, a cancel, or a body shorter than the
    /// announced length is an error, so a partial file is never treated as complete.
    async fn stream_body_to_file<F>(
        mut res: reqwest::Response,
        temp_dest: &Path,
        progress_cb: &F,
        cancel_signal: &AtomicBool,
    ) -> Result<(), String>
    where
        F: Fn(u64, Option<u64>),
    {
        use std::io::Write;
        let total_size = res.content_length();
        let mut file = std::fs::File::create(temp_dest)
            .map_err(|e| format!("Failed to create destination file: {}", e))?;
        let mut downloaded: u64 = 0;

        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| format!("Download interrupted: {}", e))?
        {
            if cancel_signal.load(Ordering::Relaxed) {
                return Err("Download canceled by user.".to_string());
            }
            file.write_all(&chunk)
                .map_err(|e| format!("Failed to write chunk to disk: {}", e))?;
            downloaded += chunk.len() as u64;
            progress_cb(downloaded, total_size);
        }

        file.flush()
            .map_err(|e| format!("Failed to flush file: {}", e))?;
        drop(file);
        Self::check_complete(downloaded, total_size)
    }

    /// Fails when the body ended before the length the server announced.
    pub fn check_complete(downloaded: u64, announced: Option<u64>) -> Result<(), String> {
        match announced {
            Some(total) if downloaded != total => Err(format!(
                "Incomplete download: received {} of {} bytes",
                downloaded, total
            )),
            _ => Ok(()),
        }
    }

    /// Automatically bootstrap `yt-dlp` into the user tools directory. The digest comes from the release's
    /// SHA2-256SUMS, so corrupt or truncated downloads are refused. That list is served by the same release,
    /// so it guards against damage in transit but does not authenticate the release itself.
    pub async fn bootstrap_yt_dlp<F>(
        progress_cb: F,
        cancel_signal: Arc<AtomicBool>,
    ) -> Result<PathBuf, String>
    where
        F: Fn(u64, Option<u64>) + Send + 'static,
    {
        let (url, filename) = OfficialToolUrls::yt_dlp_url();
        let target_path = ToolResolver::user_tools_dir().join(filename);

        let asset = url.rsplit('/').next().unwrap_or(filename);
        let sums_url = url
            .rsplit_once('/')
            .map(|(dir, _)| format!("{dir}/SHA2-256SUMS"))
            .unwrap_or_default();
        let sums = crate::harvest::http::shared_client()
            .get(&sums_url)
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
            .and_then(|response| response.error_for_status())
            .map_err(|e| format!("Could not fetch yt-dlp checksums: {}", e))?
            .text()
            .await
            .map_err(|e| format!("Could not read yt-dlp checksums: {}", e))?;
        let expected = crate::harvest::integrity::expected_sha256_for(&sums, asset)
            .ok_or_else(|| format!("{} is missing from yt-dlp SHA2-256SUMS", asset))?;

        Self::download_file(
            url,
            &target_path,
            progress_cb,
            cancel_signal,
            Some(expected.as_str()),
        )
        .await?;
        ToolResolver::activate_user_tools_path();

        Ok(target_path)
    }

    /// Ensures `ffmpeg` is available on `PATH` or Orchestria's user tools dir.
    /// First tries a zero-dependency static release download (works across Linux x86_64/arm64,
    /// macOS arm64/x86_64, and Windows x64 without requiring Homebrew/apt/winget), validates native
    /// binary magic + `ffmpeg -version`, and falls back to `brew`/`winget` if needed.
    pub async fn bootstrap_ffmpeg_if_missing(
        cancel_signal: Arc<AtomicBool>,
    ) -> Result<Option<PathBuf>, String> {
        if let Some(existing) = ToolResolver::resolve_tool("ffmpeg") {
            return Ok(Some(existing));
        }
        if cancel_signal.load(Ordering::Relaxed) {
            return Err("Setup canceled by user.".to_string());
        }

        // 1. Universal static ffmpeg bootstrap (no package manager required on any OS)
        if let Some((url, archive_name, bin_name)) = OfficialToolUrls::ffmpeg_static_url() {
            if let Ok(path) = Self::download_static_ffmpeg(
                url,
                archive_name,
                bin_name,
                Arc::clone(&cancel_signal),
            )
            .await
            {
                ToolResolver::activate_user_tools_path();
                return Ok(Some(path));
            }
        }

        if cancel_signal.load(Ordering::Relaxed) {
            return Err("Setup canceled by user.".to_string());
        }

        // 2. Platform package-manager fallback
        #[cfg(target_os = "macos")]
        {
            let brew = ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"]
                .into_iter()
                .find(|p| Path::new(p).is_file());
            if let Some(brew_bin) = brew {
                let status = tokio::process::Command::new(brew_bin)
                    .args(["install", "ffmpeg"])
                    .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .await;
                if matches!(status, Ok(s) if s.success()) {
                    ToolResolver::activate_user_tools_path();
                    return Ok(ToolResolver::resolve_tool("ffmpeg"));
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let status = tokio::process::Command::new("winget")
                .args([
                    "install",
                    "--id",
                    "Gyan.FFmpeg",
                    "-e",
                    "--silent",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                ])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .await;
            if matches!(status, Ok(s) if s.success()) {
                ToolResolver::activate_user_tools_path();
                return Ok(ToolResolver::resolve_tool("ffmpeg"));
            }
        }

        Ok(ToolResolver::resolve_tool("ffmpeg"))
    }

    /// Downloads, extracts, validates (native executable header + `-version` smoke test), and
    /// atomically installs a static `ffmpeg` binary into `ToolResolver::user_tools_dir()`.
    async fn download_static_ffmpeg(
        url: &str,
        archive_name: &str,
        bin_name: &str,
        cancel_signal: Arc<AtomicBool>,
    ) -> Result<PathBuf, String> {
        use std::sync::atomic::AtomicU64;
        use std::sync::OnceLock;
        static FFMPEG_BOOTSTRAP_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

        let _guard = FFMPEG_BOOTSTRAP_LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;

        if let Some(existing) = ToolResolver::resolve_tool("ffmpeg") {
            return Ok(existing);
        }

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_root = std::env::temp_dir().join(format!(
            "orchestria_ffmpeg_dl_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&temp_root);
        std::fs::create_dir_all(&temp_root)
            .map_err(|e| format!("Failed to create temp directory: {}", e))?;

        let archive_path = temp_root.join(archive_name);
        let extract_dir = temp_root.join("extracted");

        if let Err(e) =
            Self::download_file(url, &archive_path, |_, _| {}, cancel_signal, None).await
        {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(e);
        }

        let extract_res = if archive_name.ends_with(".zip") {
            Self::extract_zip_archive(&archive_path, &extract_dir)
        } else {
            Self::extract_tar_archive(&archive_path, &extract_dir)
        };
        if let Err(e) = extract_res {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(e);
        }

        let located = Self::find_extracted_binary(&extract_dir, bin_name).ok_or_else(|| {
            let _ = std::fs::remove_dir_all(&temp_root);
            format!("Static archive did not contain '{}'", bin_name)
        })?;

        if let Err(e) = Self::verify_native_binary_header(&located) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!(
                "Downloaded ffmpeg failed binary header check: {}",
                e
            ));
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&located) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&located, perms);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = Command::new("xattr")
                .args(["-dr", "com.apple.quarantine"])
                .arg(&located)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }

        // Smoke-check the downloaded binary before moving it into Orchestria's user tools dir.
        let smoke = Command::new(&located)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !matches!(smoke, Ok(s) if s.success()) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err("Downloaded ffmpeg failed '-version' smoke check.".to_string());
        }

        let tools_dir = ToolResolver::user_tools_dir();
        let _ = std::fs::create_dir_all(&tools_dir);
        let target_path = tools_dir.join(bin_name);
        let staged_path = tools_dir.join(format!("{}.new.{}", bin_name, std::process::id()));
        if let Err(e) = std::fs::copy(&located, &staged_path) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!("Failed to stage ffmpeg binary: {}", e));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(&staged_path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&staged_path, perms);
            }
        }
        #[cfg(windows)]
        {
            let _ = std::fs::remove_file(&target_path);
        }
        if let Err(e) = std::fs::rename(&staged_path, &target_path) {
            let _ = std::fs::remove_file(&staged_path);
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!("Failed to install ffmpeg binary: {}", e));
        }

        let _ = std::fs::remove_dir_all(&temp_root);
        Ok(target_path)
    }

    fn verify_native_binary_header(path: &Path) -> Result<(), String> {
        use std::io::Read;
        let mut f = std::fs::File::open(path)
            .map_err(|e| format!("Failed to open {}: {}", path.display(), e))?;
        let mut header = [0u8; 64];
        let n = f
            .read(&mut header)
            .map_err(|e| format!("Failed to read header of {}: {}", path.display(), e))?;
        if n < 4 || !crate::harvest::updater::has_valid_native_magic(&header[..n]) {
            return Err(format!(
                "File '{}' does not match native executable magic bytes",
                path.display()
            ));
        }
        Ok(())
    }

    fn extract_tar_archive(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(dest_dir);
        let archive_str = archive_path
            .to_str()
            .ok_or_else(|| "Invalid tar archive path".to_string())?;
        let dest_str = dest_dir
            .to_str()
            .ok_or_else(|| "Invalid extraction directory".to_string())?;
        let status = Command::new("tar")
            .args(["-xf", archive_str, "-C", dest_str])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("Failed to invoke tar: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err("Could not extract tar archive.".to_string())
        }
    }

    /// Parses a release tag (e.g. `0.26.2` or `v0.26.2`) from a GitHub `/releases/tag/<tag>` URL.
    pub fn parse_github_release_tag_from_url(url: &str) -> Option<String> {
        let idx = url.find("/releases/tag/")?;
        let rest = &url[idx + "/releases/tag/".len()..];
        let tag = rest.split(['?', '#', '/']).next()?.trim();
        if tag.is_empty() {
            None
        } else {
            Some(tag.to_string())
        }
    }

    /// Fallback resolver for `slskd` release asset URL when `api.github.com` is rate-limited (HTTP 403).
    async fn resolve_slskd_download_url(suffix: &str) -> Result<String, String> {
        let api_res = crate::harvest::http::shared_client()
            .get("https://api.github.com/repos/slskd/slskd/releases/latest")
            .header(reqwest::header::USER_AGENT, "Orchestria-Harvester")
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await;

        if let Ok(resp) = api_res {
            if resp.status().is_success() {
                if let Ok(release) = resp.json::<serde_json::Value>().await {
                    if let Some(url) =
                        release
                            .get("assets")
                            .and_then(|a| a.as_array())
                            .and_then(|assets| {
                                assets.iter().find_map(|asset| {
                                    let name = asset.get("name")?.as_str()?;
                                    if name.ends_with(suffix) && !name.contains("musl") {
                                        asset
                                            .get("browser_download_url")?
                                            .as_str()
                                            .map(|s| s.to_string())
                                    } else {
                                        None
                                    }
                                })
                            })
                    {
                        return Ok(url);
                    }
                }
            }
        }

        // Rate-limit fallback: follow web redirect from /releases/latest -> /releases/tag/<tag>
        let web_resp = crate::harvest::http::shared_client()
            .get("https://github.com/slskd/slskd/releases/latest")
            .header(reqwest::header::USER_AGENT, "Orchestria-Harvester")
            .timeout(std::time::Duration::from_secs(30))
            .send()
            .await
            .map_err(|e| format!("Failed to resolve slskd release URL: {}", e))?;

        let final_url = web_resp.url().as_str().to_string();
        let tag = Self::parse_github_release_tag_from_url(&final_url)
            .ok_or_else(|| format!("Could not resolve latest slskd tag from '{}'", final_url))?;
        let ver = tag.trim_start_matches(['v', 'V']);
        Ok(format!(
            "https://github.com/slskd/slskd/releases/download/{}/slskd-{}-{}",
            tag, ver, suffix
        ))
    }

    /// Unpacks a `.zip` archive into `dest_dir` using cross-platform system extractors.
    fn extract_zip_archive(archive_path: &Path, dest_dir: &Path) -> Result<(), String> {
        let _ = std::fs::create_dir_all(dest_dir);
        let archive_str = archive_path
            .to_str()
            .ok_or_else(|| "Invalid archive path encoding".to_string())?;
        let dest_str = dest_dir
            .to_str()
            .ok_or_else(|| "Invalid extraction directory encoding".to_string())?;

        #[cfg(not(target_os = "windows"))]
        {
            // 1. Prefer `unzip` on Unix (works on both Linux and macOS)
            if let Ok(status) = Command::new("unzip")
                .args(["-o", "-q", archive_str, "-d", dest_str])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }

            // 2. Fallback to BSD `tar` (macOS / bsdtar)
            if let Ok(status) = Command::new("tar")
                .args(["-xf", archive_str, "-C", dest_str])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }

            // 3. Fallback to `python3 -m zipfile` (widely available on Linux/macOS)
            if let Ok(status) = Command::new("python3")
                .args(["-m", "zipfile", "-e", archive_str, dest_str])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            if let Ok(status) = Command::new("tar")
                .args(["-xf", archive_str, "-C", dest_str])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }

            let ps_cmd = format!(
                "Expand-Archive -Path '{}' -DestinationPath '{}' -Force",
                archive_str.replace('\'', "''"),
                dest_str.replace('\'', "''")
            );
            if let Ok(status) = Command::new("powershell")
                .args(["-NoProfile", "-Command", &ps_cmd])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
            {
                if status.success() {
                    return Ok(());
                }
            }
        }

        Err("Could not extract zip archive (tried unzip, tar, python3/powershell).".to_string())
    }

    /// Recursively locates an executable named `exe_name` inside `root`.
    pub fn find_extracted_binary(root: &Path, exe_name: &str) -> Option<PathBuf> {
        let direct = root.join(exe_name);
        if direct.is_file() {
            return Some(direct);
        }
        let entries = std::fs::read_dir(root).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Some(found) = Self::find_extracted_binary(&path, exe_name) {
                    return Some(found);
                }
            }
        }
        None
    }

    /// Copies all contents from `src_dir` into `dst_dir` recursively.
    fn copy_dir_contents(src_dir: &Path, dst_dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dst_dir)
            .map_err(|e| format!("Failed to create directory {}: {}", dst_dir.display(), e))?;
        let entries = std::fs::read_dir(src_dir)
            .map_err(|e| format!("Failed to read directory {}: {}", src_dir.display(), e))?;
        for entry in entries.flatten() {
            let src_path = entry.path();
            let dst_path = dst_dir.join(entry.file_name());
            if src_path.is_dir() {
                Self::copy_dir_contents(&src_path, &dst_path)?;
            } else {
                std::fs::copy(&src_path, &dst_path).map_err(|e| {
                    format!(
                        "Failed to copy {} to {}: {}",
                        src_path.display(),
                        dst_path.display(),
                        e
                    )
                })?;
            }
        }
        Ok(())
    }

    /// Automatically downloads and installs the official `slskd` binary into Orchestria's isolated
    /// runtime directory (`~/.local/share/orchestria/slskd-runtime/`) if not already available.
    pub async fn bootstrap_slskd<F>(
        progress_cb: F,
        cancel_signal: Arc<AtomicBool>,
    ) -> Result<PathBuf, String>
    where
        F: Fn(u64, Option<u64>) + Send + 'static,
    {
        use std::sync::atomic::AtomicU64;
        use std::sync::OnceLock;
        static SLSKD_BOOTSTRAP_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
        static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

        let _guard = SLSKD_BOOTSTRAP_LOCK
            .get_or_init(|| tokio::sync::Mutex::new(()))
            .lock()
            .await;

        if let Some(existing) = ToolResolver::resolve_slskd() {
            return Ok(existing);
        }

        if cancel_signal.load(Ordering::Relaxed) {
            return Err("slskd setup canceled by user.".to_string());
        }

        let suffix = OfficialToolUrls::slskd_asset_suffix();
        let download_url = Self::resolve_slskd_download_url(suffix).await?;

        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_root = std::env::temp_dir().join(format!(
            "orchestria_slskd_dl_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&temp_root);
        let _ = std::fs::create_dir_all(&temp_root);
        let zip_path = temp_root.join("slskd.zip");
        let extract_dir = temp_root.join("extracted");

        let dl_res =
            Self::download_file(&download_url, &zip_path, progress_cb, cancel_signal, None).await;
        if let Err(e) = dl_res {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!("Failed to download slskd: {}", e));
        }

        if let Err(e) = Self::extract_zip_archive(&zip_path, &extract_dir) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(e);
        }

        let exe_name = if cfg!(target_os = "windows") {
            "slskd.exe"
        } else {
            "slskd"
        };

        let located_bin = Self::find_extracted_binary(&extract_dir, exe_name).ok_or_else(|| {
            let _ = std::fs::remove_dir_all(&temp_root);
            format!("Downloaded archive did not contain '{}'", exe_name)
        })?;

        if let Err(e) = Self::verify_native_binary_header(&located_bin) {
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!(
                "Downloaded slskd failed binary header check: {}",
                e
            ));
        }

        let source_root = located_bin.parent().unwrap_or(&extract_dir);
        let runtime_dir = ToolResolver::slskd_runtime_dir();
        let staging_dir = runtime_dir.with_file_name(format!(
            "slskd-runtime.staging.{}.{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&staging_dir);
        if let Err(e) = Self::copy_dir_contents(source_root, &staging_dir) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(e);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let staged_bin = staging_dir.join(exe_name);
            if let Ok(metadata) = std::fs::metadata(&staged_bin) {
                let mut perms = metadata.permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&staged_bin, perms);
            }
        }

        let _ = std::fs::remove_dir_all(&runtime_dir);
        if let Err(e) = std::fs::rename(&staging_dir, &runtime_dir) {
            let _ = std::fs::remove_dir_all(&staging_dir);
            let _ = std::fs::remove_dir_all(&temp_root);
            return Err(format!("Failed to finalize slskd runtime directory: {}", e));
        }

        let _ = std::fs::remove_dir_all(&temp_root);
        let installed_bin = runtime_dir.join(exe_name);
        Ok(installed_bin)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_user_tools_dir_is_not_empty() {
        let dir = ToolResolver::user_tools_dir();
        assert!(!dir.as_os_str().is_empty());
        assert!(dir.ends_with("bin"));
    }

    #[test]
    fn test_yt_dlp_url_resolution() {
        let (url, filename) = OfficialToolUrls::yt_dlp_url();
        assert!(url.starts_with("https://github.com/yt-dlp/yt-dlp/releases"));
        assert!(filename.starts_with("yt-dlp"));
        #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
        assert!(url.ends_with("yt-dlp_linux_aarch64"));
    }

    #[test]
    fn test_ffmpeg_static_url_resolution() {
        let (url, archive, bin) = OfficialToolUrls::ffmpeg_static_url().expect("ffmpeg static url");
        assert!(url.starts_with("https://"));
        assert!(archive.ends_with(".zip") || archive.ends_with(".tar.xz"));
        assert!(bin.starts_with("ffmpeg"));
    }

    #[test]
    fn test_parse_github_release_tag_from_url() {
        assert_eq!(
            ToolBootstrapper::parse_github_release_tag_from_url(
                "https://github.com/slskd/slskd/releases/tag/0.26.2"
            )
            .as_deref(),
            Some("0.26.2")
        );
        assert_eq!(
            ToolBootstrapper::parse_github_release_tag_from_url(
                "https://github.com/slskd/slskd/releases/tag/v1.3.2?ref=latest"
            )
            .as_deref(),
            Some("v1.3.2")
        );
        assert!(ToolBootstrapper::parse_github_release_tag_from_url(
            "https://github.com/slskd/slskd/releases"
        )
        .is_none());
    }

    #[test]
    fn test_tool_probe_returns_struct() {
        let probe = ToolResolver::probe_tool("orchestria_nonexistent_tool_xyz");
        assert_eq!(probe.name, "orchestria_nonexistent_tool_xyz");
        assert!(!probe.is_installed);
        assert!(probe.resolved_path.is_none());
    }

    #[test]
    fn a_body_shorter_than_announced_is_incomplete() {
        assert!(ToolBootstrapper::check_complete(10, Some(12)).is_err());
        assert!(ToolBootstrapper::check_complete(12, Some(12)).is_ok());
        assert!(ToolBootstrapper::check_complete(7, None).is_ok());
    }

    #[test]
    fn test_activate_user_tools_path() {
        let sep = if cfg!(target_os = "windows") {
            ";"
        } else {
            ":"
        };
        let base = format!("/usr/bin{}/bin", sep);
        let dir = "/home/test/.local/share/orchestria/tools";
        let updated = ToolResolver::prepend_dir_to_path_value(&base, dir);
        assert_eq!(updated, format!("{}{}{}", dir, sep, base));
        // Idempotent when already present.
        assert_eq!(
            ToolResolver::prepend_dir_to_path_value(&updated, dir),
            updated
        );
    }

    #[test]
    fn test_slskd_asset_suffix_is_valid_zip() {
        let suffix = OfficialToolUrls::slskd_asset_suffix();
        assert!(suffix.ends_with(".zip"));
        assert!(
            suffix.starts_with("linux-")
                || suffix.starts_with("osx-")
                || suffix.starts_with("win-")
        );
    }

    #[test]
    fn test_find_extracted_binary_nested() {
        let temp = std::env::temp_dir().join(format!("orchestria_find_bin_{}", std::process::id()));
        let nested = temp.join("slskd-0.26.2");
        std::fs::create_dir_all(&nested).unwrap();
        let bin = nested.join("slskd");
        std::fs::write(&bin, b"binary").unwrap();
        let found = ToolBootstrapper::find_extracted_binary(&temp, "slskd");
        assert_eq!(found, Some(bin));
        let _ = std::fs::remove_dir_all(&temp);
    }
}
