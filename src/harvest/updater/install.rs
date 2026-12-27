use super::{
    check_latest_release, current_display_version_label, detect_install_channel,
    record_pending_post_update_welcome, resolved_current_exe, updater_user_agent, UpdateInfo,
    MIN_VALID_BINARY_BYTES, UPDATE_PUBLIC_KEY, UPDATE_REPO,
};
use crate::harvest::integrity;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// `SHA256SUMS` and its `.minisig` signature, located next to the archive in the same release.
pub fn checksum_urls(archive_url: &str) -> Option<(String, String)> {
    let (dir, _) = archive_url.rsplit_once('/')?;
    Some((
        format!("{dir}/SHA256SUMS"),
        format!("{dir}/SHA256SUMS.minisig"),
    ))
}

async fn fetch_text(url: &str) -> Result<String, String> {
    let response = crate::harvest::http::shared_client()
        .get(url)
        .header(reqwest::header::USER_AGENT, updater_user_agent())
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .and_then(|response| response.error_for_status())
        .map_err(|e| format!("Could not fetch {}: {}", url, e))?;
    response
        .text()
        .await
        .map_err(|e| format!("Could not read {}: {}", url, e))
}

/// Validates that the first 4 bytes of an extracted executable match the current OS's native
/// binary magic header (Mach-O on macOS, ELF on Linux, PE MZ on Windows).
pub fn has_valid_native_magic(hdr: &[u8]) -> bool {
    if hdr.len() < 4 {
        return false;
    }
    #[cfg(target_os = "macos")]
    {
        matches!(
            [hdr[0], hdr[1], hdr[2], hdr[3]],
            [0xCF, 0xFA, 0xED, 0xFE]
                | [0xFE, 0xED, 0xFA, 0xCF]
                | [0xCA, 0xFE, 0xBA, 0xBE]
                | [0xBE, 0xBA, 0xFE, 0xCA]
        )
    }
    #[cfg(target_os = "linux")]
    {
        if hdr[0..4] != [0x7F, b'E', b'L', b'F'] {
            return false;
        }
        if hdr.len() >= 20 {
            let e_machine = u16::from_le_bytes([hdr[18], hdr[19]]);
            #[cfg(target_arch = "aarch64")]
            if e_machine != 183 {
                return false;
            }
            #[cfg(target_arch = "x86_64")]
            if e_machine != 62 {
                return false;
            }
        }
        true
    }
    #[cfg(target_os = "windows")]
    {
        hdr[0..2] == [b'M', b'Z']
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        true
    }
}

/// verifies that `bin_path` is a valid, non-truncated native executable for this OS.
pub fn verify_extracted_binary(bin_path: &Path) -> Result<(), String> {
    let meta = std::fs::metadata(bin_path)
        .map_err(|e| format!("Cannot stat extracted binary {}: {}", bin_path.display(), e))?;
    if meta.len() < MIN_VALID_BINARY_BYTES {
        return Err(format!(
            "Extracted binary is unexpectedly small ({} bytes < {} minimum). Refusing to install.",
            meta.len(),
            MIN_VALID_BINARY_BYTES
        ));
    }
    let mut file = std::fs::File::open(bin_path)
        .map_err(|e| format!("Cannot open extracted binary: {}", e))?;
    let mut hdr = [0u8; 20];
    let n = file
        .read(&mut hdr)
        .map_err(|e| format!("Cannot read binary magic header: {}", e))?;
    if !has_valid_native_magic(&hdr[..n]) {
        return Err(
            "Extracted binary failed native OS/arch executable header check (Mach-O/ELF/PE)."
                .to_string(),
        );
    }
    Ok(())
}

/// Path where the single-generation rollback binary (`orchestria.prev`) is stored before any self-update.
pub fn rollback_binary_path() -> PathBuf {
    let name = if cfg!(target_os = "windows") {
        "orchestria.prev.exe"
    } else {
        "orchestria.prev"
    };
    crate::driver::bundle::user_driver_cache_dir()
        .join("rollback")
        .join(name)
}

/// Saves a backup of `current_exe` to `rollback_binary_path()` so `--rollback` / `:rollback` can
/// restore the previous known-good binary in one command.
pub fn save_rollback_backup(current_exe: &Path) -> Result<PathBuf, String> {
    save_rollback_backup_to(current_exe, &rollback_binary_path())
}

pub fn save_rollback_backup_to(current_exe: &Path, backup_dest: &Path) -> Result<PathBuf, String> {
    if !current_exe.is_file() {
        return Err(format!(
            "Current executable {} does not exist",
            current_exe.display()
        ));
    }
    if let Some(parent) = backup_dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create rollback directory: {}", e))?;
    }
    std::fs::copy(current_exe, backup_dest)
        .map_err(|e| format!("Failed to save rollback backup: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(backup_dest) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(backup_dest, perms);
        }
    }
    Ok(backup_dest.to_path_buf())
}

/// Restores the previous binary saved at `rollback_binary_path()` over the currently running executable.
pub fn apply_rollback() -> Result<PathBuf, String> {
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to locate current executable: {}", e))?;
    apply_rollback_from(&rollback_binary_path(), &current_exe)
}

pub fn apply_rollback_from(backup_path: &Path, target_exe: &Path) -> Result<PathBuf, String> {
    if !backup_path.is_file() {
        return Err(format!(
            "No rollback backup found at {}. A backup is created automatically during your first self-update.",
            backup_path.display()
        ));
    }
    verify_extracted_binary(backup_path)?;
    atomic_replace_binary(backup_path, target_exe)?;
    Ok(target_exe.to_path_buf())
}

/// Cleans up any leftover `.old_version` or `.new_version` staging binaries next to `current_exe`.
pub fn cleanup_legacy_update_files() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::fs::remove_file(exe.with_extension("old_version"));
        let _ = std::fs::remove_file(exe.with_extension("new_version"));
    }
}

// Require the requested suffix through EOF, even for chunked transfers.
pub(super) fn resume_total(range: &str, offset: u64) -> Option<u64> {
    let (span, size) = range.strip_prefix("bytes ")?.split_once('/')?;
    let (start, end) = span.split_once('-')?;
    let size = size.parse::<u64>().ok()?;
    (start.parse::<u64>().ok()? == offset && offset < size && end.parse::<u64>().ok()? == size - 1)
        .then_some(size)
}

/// Downloads `url` into `dest_path` with HTTP Range resume (`Range: bytes={offset}-`),
/// up to 3 automatic retries, and mandatory SHA-256 verification.
pub async fn download_archive_with_resume<F>(
    url: &str,
    dest_path: &Path,
    progress_cb: &F,
    cancel_signal: &Arc<AtomicBool>,
    expected_sha256: Option<&str>,
) -> Result<(), String>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    if let Some(parent) = dest_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let part_path = dest_path.with_extension("part");
    let client = crate::harvest::http::shared_client();
    let ua = updater_user_agent();

    let mut last_err = String::new();
    let mut complete = false;
    for attempt in 1..=3 {
        if cancel_signal.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&part_path);
            return Err("Update canceled by user.".to_string());
        }

        let existing_len = std::fs::metadata(&part_path).map(|m| m.len()).unwrap_or(0);
        let mut req = client
            .get(url)
            .header(reqwest::header::USER_AGENT, &ua)
            .timeout(std::time::Duration::from_secs(120));
        if existing_len > 0 {
            req = req.header("Range", format!("bytes={}-", existing_len));
        }

        let res = match req.send().await {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("Download attempt {}/3 failed: {}", attempt, e);
                continue;
            }
        };

        let status = res.status();
        if !status.is_success() {
            last_err = format!("Download failed with HTTP status {}", status);
            if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
                let _ = std::fs::remove_file(&part_path);
            }
            continue;
        }

        let is_partial = status == reqwest::StatusCode::PARTIAL_CONTENT;
        let total_size = if is_partial {
            let total = res
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|value| value.to_str().ok())
                .and_then(|range| resume_total(range, existing_len));
            if total.is_none() || existing_len == 0 {
                last_err = "Unexpected update download range.".into();
                let _ = std::fs::remove_file(&part_path);
                continue;
            }
            total
        } else {
            res.content_length()
        };

        let file_res = if is_partial {
            std::fs::OpenOptions::new().append(true).open(&part_path)
        } else {
            std::fs::File::create(&part_path)
        };
        let mut file =
            file_res.map_err(|e| format!("Cannot open temporary download file: {}", e))?;
        let mut downloaded = if is_partial { existing_len } else { 0 };
        progress_cb(downloaded, total_size);

        let mut stream_ok = true;
        let mut response = res;
        loop {
            if cancel_signal.load(Ordering::Relaxed) {
                let _ = std::fs::remove_file(&part_path);
                return Err("Update canceled by user.".to_string());
            }
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if let Err(e) = file.write_all(&chunk) {
                        drop(file);
                        let _ = std::fs::remove_file(&part_path);
                        return Err(format!("Failed writing update archive to disk: {}", e));
                    }
                    downloaded += chunk.len() as u64;
                    progress_cb(downloaded, total_size);
                }
                Ok(None) => break,
                Err(e) => {
                    last_err = format!("Stream interrupted on attempt {}/3: {}", attempt, e);
                    stream_ok = false;
                    break;
                }
            }
        }
        file.flush()
            .map_err(|e| format!("Failed to flush update archive: {e}"))?;
        drop(file);

        if stream_ok {
            if let Err(e) =
                crate::harvest::bootstrap::ToolBootstrapper::check_complete(downloaded, total_size)
            {
                last_err = e;
                let _ = std::fs::remove_file(&part_path);
                continue;
            }
            complete = true;
            break;
        }
    }

    if !complete {
        return Err(if last_err.is_empty() {
            "Download failed.".to_string()
        } else {
            last_err
        });
    }

    if let Some(expected) = expected_sha256 {
        let actual = integrity::sha256_file(&part_path)?;
        if !actual.eq_ignore_ascii_case(expected.trim()) {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!(
                "SHA-256 mismatch for {}: expected {}, got {}",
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
    std::fs::rename(&part_path, dest_path)
        .map_err(|e| format!("Failed to finalize downloaded archive: {}", e))
}

/// Applies a self-update from `UpdateInfo`, recording its plain-English release notes for the
/// post-restart "What's New & Fixed" welcome popup.
pub async fn apply_self_update_with_info<F>(
    info: &UpdateInfo,
    progress_cb: F,
    cancel_signal: Arc<AtomicBool>,
) -> Result<PathBuf, String>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    let path = apply_self_update(&info.download_url, progress_cb, cancel_signal).await?;
    record_pending_post_update_welcome(info);
    Ok(path)
}

/// Downloads the release archive, verifies `SHA256SUMS` (plus `SHA256SUMS.minisig` when
/// `UPDATE_PUBLIC_KEY` is configured), validates the native executable magic and minimum size,
/// saves a rollback backup, and atomically replaces the currently executing binary.
pub async fn apply_self_update<F>(
    download_url: &str,
    progress_cb: F,
    cancel_signal: Arc<AtomicBool>,
) -> Result<PathBuf, String>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    let current_exe = std::env::current_exe()
        .map_err(|e| format!("Failed to get current executable path: {}", e))?;
    apply_self_update_to_target(
        download_url,
        &current_exe,
        &rollback_binary_path(),
        UPDATE_PUBLIC_KEY,
        Some(&crate::driver::bundle::user_driver_cache_dir()),
        progress_cb,
        cancel_signal,
    )
    .await
}

/// Target-isolated self-update implementation used by both production [`apply_self_update`]
/// and deterministic release-qualification tests (against local mock HTTP servers and private
/// temp directories without touching the live executable or host config).
pub async fn apply_self_update_to_target<F>(
    download_url: &str,
    target_exe: &Path,
    rollback_dest: &Path,
    public_key: &str,
    driver_cache_dir: Option<&Path>,
    progress_cb: F,
    cancel_signal: Arc<AtomicBool>,
) -> Result<PathBuf, String>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    static UPDATE_RUN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let run_id = UPDATE_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_dir = std::env::temp_dir().join(format!(
        "orchestria_update_{}_{}",
        std::process::id(),
        run_id
    ));
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("Failed to create temporary update directory: {}", e))?;

    let result = apply_self_update_inner(
        download_url,
        target_exe,
        rollback_dest,
        public_key,
        driver_cache_dir,
        &temp_dir,
        progress_cb,
        cancel_signal,
    )
    .await;

    // Always clean up temp staging directory even when an update fails or is cancelled.
    let _ = std::fs::remove_dir_all(&temp_dir);
    result
}

#[allow(clippy::too_many_arguments)]
async fn apply_self_update_inner<F>(
    download_url: &str,
    target_exe: &Path,
    rollback_dest: &Path,
    public_key: &str,
    driver_cache_dir: Option<&Path>,
    temp_dir: &Path,
    progress_cb: F,
    cancel_signal: Arc<AtomicBool>,
) -> Result<PathBuf, String>
where
    F: Fn(u64, Option<u64>) + Send + 'static,
{
    let is_zip = download_url.ends_with(".zip");
    let archive_path = temp_dir.join(if is_zip {
        "update.zip"
    } else {
        "update.tar.gz"
    });

    // 1. Fetch release SHA256SUMS and verify signature if `public_key` is configured.
    let archive_name = download_url
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string();
    let (sums_url, sig_url) =
        checksum_urls(download_url).ok_or("Update URL is not a release asset URL")?;
    let sums = fetch_text(&sums_url).await?;
    if !public_key.trim().is_empty() {
        let signature = fetch_text(&sig_url).await?;
        integrity::verify_minisign(sums.as_bytes(), &signature, public_key)?;
    }
    let expected = integrity::expected_sha256_for(&sums, &archive_name)
        .ok_or_else(|| format!("{} is missing from SHA256SUMS", archive_name))?;

    // 2. Download archive with HTTP Range resume and SHA-256 verification.
    download_archive_with_resume(
        download_url,
        &archive_path,
        &progress_cb,
        &cancel_signal,
        Some(expected.as_str()),
    )
    .await?;

    // 3. Unpack archive.
    let extract_dir = temp_dir.join("extracted");
    std::fs::create_dir_all(&extract_dir)
        .map_err(|e| format!("Failed to create extraction directory: {}", e))?;

    if is_zip {
        let status = Command::new("tar")
            .arg("-xf")
            .arg(&archive_path)
            .arg("-C")
            .arg(&extract_dir)
            .status();

        if status.is_err() || !status.unwrap().success() {
            let ps_status = Command::new("powershell")
                .env("ORCHESTRIA_ARCHIVE", &archive_path)
                .env("ORCHESTRIA_EXTRACT", &extract_dir)
                .args(["-NoProfile", "-NonInteractive", "-Command",
                    "Expand-Archive -LiteralPath $env:ORCHESTRIA_ARCHIVE -DestinationPath $env:ORCHESTRIA_EXTRACT -Force -ErrorAction Stop"])
                .status()
                .map_err(|e| format!("Failed to unpack zip archive: {}", e))?;

            if !ps_status.success() {
                return Err("Failed to extract update zip archive.".to_string());
            }
        }
    } else {
        let status = Command::new("tar")
            .arg("-xzf")
            .arg(&archive_path)
            .arg("-C")
            .arg(&extract_dir)
            .status()
            .map_err(|e| format!("Failed to invoke tar: {}", e))?;

        if !status.success() {
            return Err("tar extraction failed with non-zero exit status.".to_string());
        }
    }

    // 4. Locate new orchestria binary inside extracted folder.
    let binary_name = if cfg!(target_os = "windows") {
        "orchestria.exe"
    } else {
        "orchestria"
    };
    let mut new_bin: Option<PathBuf> = None;

    if extract_dir.join(binary_name).is_file() {
        new_bin = Some(extract_dir.join(binary_name));
    } else if extract_dir.join("bin").join(binary_name).is_file() {
        new_bin = Some(extract_dir.join("bin").join(binary_name));
    } else if let Ok(entries) = std::fs::read_dir(&extract_dir) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                let candidate = entry.path().join(binary_name);
                if candidate.is_file() {
                    new_bin = Some(candidate);
                    break;
                }
            }
        }
    }

    let new_bin_path =
        new_bin.ok_or("Failed to locate new orchestria binary in extracted release archive.")?;

    // 5. Verify native executable magic (Mach-O / ELF / PE MZ) and minimum binary size (>= 1 MB).
    verify_extracted_binary(&new_bin_path)?;

    // 6. Save single-generation rollback backup of `target_exe` before modifying anything.
    let _ = save_rollback_backup_to(target_exe, rollback_dest);

    // 7. Perform atomic swap over `target_exe` (with macOS quarantine strip + ad-hoc codesign).
    atomic_replace_binary(&new_bin_path, target_exe)?;

    // 8. Stage updated HAL driver bundle cleanly into `driver_cache_dir` (matching install.sh)
    //    instead of cluttering bin/, and remove any legacy sibling copy if writable.
    let extracted_driver = extract_dir.join("OrchestriaAudio.driver");
    if extracted_driver.is_dir() {
        if let Some(cache_root) = driver_cache_dir {
            let cache_dest = cache_root.join("OrchestriaAudio.driver");
            let _ = copy_dir_recursive(&extracted_driver, &cache_dest);
            #[cfg(target_os = "macos")]
            {
                let _ = Command::new("xattr")
                    .args(["-dr", "com.apple.quarantine"])
                    .arg(&cache_dest)
                    .output();
            }
            if let Some(legacy_sibling) = target_exe
                .parent()
                .map(|p| p.join("OrchestriaAudio.driver"))
            {
                if legacy_sibling.is_dir() && legacy_sibling != cache_dest {
                    let _ = std::fs::remove_dir_all(&legacy_sibling);
                }
            }
        }
    }

    Ok(target_exe.to_path_buf())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    if dst.exists() {
        let _ = std::fs::remove_dir_all(dst);
    }
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            std::fs::copy(entry.path(), &dst_path)?;
        }
    }
    Ok(())
}

/// Atomically replaces target binary file with source binary.
fn atomic_replace_binary(new_binary: &Path, target_exe: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        let temp_target = target_exe.with_extension("new_version");
        std::fs::copy(new_binary, &temp_target)
            .map_err(|e| format!("Failed to copy new binary to staging: {}", e))?;

        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&temp_target) {
            let mut perms = meta.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&temp_target, perms);
        }

        // On macOS, strip quarantine attribute and ad-hoc codesign the staged inode BEFORE
        // atomic rename so Apple Silicon kernel signature caches never SIGKILL the new binary.
        #[cfg(target_os = "macos")]
        {
            let _ = Command::new("xattr")
                .args(["-d", "com.apple.quarantine"])
                .arg(&temp_target)
                .output();
            let _ = Command::new("codesign")
                .args(["--force", "--sign", "-"])
                .arg(&temp_target)
                .output();
        }

        if let Err(e) = std::fs::rename(&temp_target, target_exe) {
            let _ = std::fs::remove_file(&temp_target);
            return Err(format!("Failed to atomically replace executable: {}", e));
        }

        Ok(())
    }

    #[cfg(windows)]
    {
        let staged = target_exe.with_extension("new_version");
        let old_exe = target_exe.with_extension("old_version");
        let _ = std::fs::remove_file(&staged);
        std::fs::copy(new_binary, &staged)
            .map_err(|e| format!("Failed to stage new executable: {}", e))?;

        let _ = std::fs::remove_file(&old_exe);
        if let Err(e) = std::fs::rename(target_exe, &old_exe) {
            let _ = std::fs::remove_file(&staged);
            return Err(format!(
                "Failed to move the running executable aside: {}",
                e
            ));
        }
        if let Err(e) = std::fs::rename(&staged, target_exe) {
            let _ = std::fs::rename(&old_exe, target_exe);
            let _ = std::fs::remove_file(&staged);
            return Err(format!("Failed to put the new executable in place: {}", e));
        }

        Ok(())
    }
}

static LAUNCH_EXE_PATH: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Strips Linux's `/proc/self/exe` `" (deleted)"` suffix produced after an atomic binary swap.
pub fn clean_relaunch_exe_path(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(clean) = s.strip_suffix(" (deleted)") {
        PathBuf::from(clean)
    } else {
        path
    }
}

/// Captures and caches the running executable path early at startup (before any self-update swaps it).
pub fn capture_launch_exe_path() -> Option<PathBuf> {
    LAUNCH_EXE_PATH
        .get_or_init(|| resolved_current_exe().map(clean_relaunch_exe_path))
        .clone()
}

/// Environment guard set when Orchestria relaunches itself after an update, preventing restart loops.
pub const AUTO_RELAUNCH_GUARD_ENV: &str = "ORCHESTRIA_AUTO_RELAUNCHED";

pub fn was_just_auto_relaunched() -> bool {
    std::env::var(AUTO_RELAUNCH_GUARD_ENV).as_deref() == Ok("1")
}

/// Replaces the current process in-place with the newly updated binary on disk (Unix `execv`,
/// Windows child spawn + exit). Must be called AFTER `AudioStreamer::terminate()` and `TerminalGuard` drop.
pub fn restart_into_updated_binary() -> Result<(), String> {
    let exe = capture_launch_exe_path()
        .or_else(resolved_current_exe)
        .or_else(|| std::env::current_exe().ok())
        .map(clean_relaunch_exe_path)
        .ok_or_else(|| "Failed to resolve executable path for restart".to_string())?;
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(&exe)
            .args(&args)
            .env(AUTO_RELAUNCH_GUARD_ENV, "1")
            .exec();
        Err(format!(
            "Failed to exec updated binary {}: {}",
            exe.display(),
            err
        ))
    }

    #[cfg(windows)]
    {
        use std::process::Stdio;
        let status = Command::new(&exe)
            .args(&args)
            .env(AUTO_RELAUNCH_GUARD_ENV, "1")
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .map_err(|e| format!("Failed to spawn updated binary {}: {}", exe.display(), e))?;
        std::process::exit(status.code().unwrap_or(0));
    }
}

/// Runs `orchestria update` / `orchestria --update` directly from the terminal using
/// the shared [`super::UpdateStateMachine`].
pub async fn run_update_cli() -> Result<(), String> {
    let channel = detect_install_channel();
    let mut machine = super::UpdateStateMachine::new();
    machine.begin_check();
    println!(
        "Checking GitHub for Orchestria updates (current: {}, channel: {})...",
        current_display_version_label(),
        channel.label()
    );

    let check_tr = machine.on_check_result(check_latest_release(UPDATE_REPO).await);
    let info = match check_tr.phase {
        super::UpdatePhase::UpToDate { note, .. } => {
            println!("{}", note);
            return Ok(());
        }
        super::UpdatePhase::ExternallyManaged { info, hint } => {
            println!(
                "\nUpdate available: {}  ->  {}",
                info.current_display_version(),
                info.display_version()
            );
            println!("{}", hint);
            return Ok(());
        }
        super::UpdatePhase::Available(info) => info,
        super::UpdatePhase::Failed { message, .. } => return Err(message),
        _ => return Ok(()),
    };

    println!(
        "\nUpdate available: {}  ->  {}",
        info.current_display_version(),
        info.display_version()
    );
    println!("What's New & Fixed:");
    for note in &info.simple_notes {
        println!("  - {}", note);
    }
    println!();

    let (cancel, _) = match machine.begin_install(info.clone(), false) {
        Ok(started) => started,
        Err(rejected) => {
            println!("{}", rejected.user_message);
            return Ok(());
        }
    };

    let last_pct = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let last_pct_cb = Arc::clone(&last_pct);
    let install_res = apply_self_update_with_info(
        &info,
        move |downloaded, total| {
            let pct = match total {
                Some(t) if t > 0 => ((downloaded.saturating_mul(100)) / t).min(100),
                _ => 50,
            };
            let prev = last_pct_cb.load(Ordering::Relaxed);
            if pct >= prev.saturating_add(10) || pct == 100 {
                last_pct_cb.store(pct, Ordering::Relaxed);
                let mb = downloaded as f64 / (1024.0 * 1024.0);
                if let Some(t) = total {
                    let tot_mb = t as f64 / (1024.0 * 1024.0);
                    eprint!(
                        "\rDownloading update... {:.1} / {:.1} MB ({}%)   ",
                        mb, tot_mb, pct
                    );
                } else {
                    eprint!("\rDownloading update... {:.1} MB   ", mb);
                }
                let _ = std::io::stderr().flush();
            }
        },
        cancel,
    )
    .await
    .map(Some);

    eprintln!();
    let final_tr = machine.on_install_result(info, install_res);
    match final_tr.phase {
        super::UpdatePhase::ReadyToRestart {
            info,
            installed_path,
        } => {
            if let Some(path) = installed_path {
                println!(
                    "Orchestria updated to {} at {}!",
                    info.display_version(),
                    path.display()
                );
            } else {
                println!("Orchestria updated to {}!", info.display_version());
            }
            println!("Launch `orchestria` to start the new version.");
            Ok(())
        }
        super::UpdatePhase::Cancelled { message, .. } => {
            println!("{}", message);
            Ok(())
        }
        super::UpdatePhase::Failed { message, .. } => Err(message),
        _ => Ok(()),
    }
}
