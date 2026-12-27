//! Asynchronous yt-dlp Audio Downloader for Orchestria.
//! Wraps system yt-dlp to download high-resolution audio (FLAC / OPUS) with real-time progress parsing.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

static LAST_TMP_SWEEP_SECS: AtomicU64 = AtomicU64::new(0);

/// Returns Orchestria's persistent cache root directory across Linux, macOS, and Windows.
/// Avoids volatile `/tmp` tmpfs mounts so large PyInstaller extractions and stream caches don't fill RAM/tmp.
pub fn orchestria_cache_root() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(local_app_data) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local_app_data);
            if !p.as_os_str().is_empty() {
                return p.join("orchestria");
            }
        }
        if let Ok(profile) = std::env::var("USERPROFILE") {
            let p = PathBuf::from(profile);
            if !p.as_os_str().is_empty() {
                return p.join("AppData").join("Local").join("orchestria");
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Ok(xdg) = std::env::var("XDG_CACHE_HOME") {
            let trimmed = xdg.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join("orchestria");
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let trimmed = home.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed).join(".cache").join("orchestria");
            }
        }
    }
    std::env::temp_dir().join("orchestria")
}

/// Returns the isolated temporary directory dedicated to `yt-dlp` PyInstaller extractions (`_MEI*`).
pub fn orchestria_ytdlp_tmp_dir() -> PathBuf {
    let dir = orchestria_cache_root().join("ytdlp_tmp");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Sweeps stale orphaned `_MEI*` / `yt-dlp*` extraction directories inside `dir` older than `max_age`.
pub fn sweep_stale_ytdlp_tmp_dirs_in(dir: &Path, max_age: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let now = SystemTime::now();
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        let is_ytdlp_temp = name_str.starts_with("_MEI") || name_str.starts_with("yt-dlp");
        if !is_ytdlp_temp {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let age = now.duration_since(modified).unwrap_or(Duration::ZERO);
        if age >= max_age {
            let ok = if meta.is_dir() {
                std::fs::remove_dir_all(&path).is_ok()
            } else {
                std::fs::remove_file(&path).is_ok()
            };
            if ok {
                removed += 1;
            }
        }
    }
    removed
}

/// Throttled periodic sweep of stale `yt-dlp` temp extractions in `orchestria_ytdlp_tmp_dir()`.
pub fn sweep_stale_ytdlp_tmp_dirs() {
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let prev = LAST_TMP_SWEEP_SECS.load(Ordering::Relaxed);
    if now_secs.saturating_sub(prev) < 120 {
        return;
    }
    if LAST_TMP_SWEEP_SECS
        .compare_exchange(prev, now_secs, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
    {
        let dir = orchestria_ytdlp_tmp_dir();
        let _ = sweep_stale_ytdlp_tmp_dirs_in(&dir, Duration::from_secs(10 * 60));
    }
}

/// Configures a `std::process::Command` to use Orchestria's isolated `yt-dlp` temp directory.
pub fn configure_std_command(cmd: &mut std::process::Command) {
    sweep_stale_ytdlp_tmp_dirs();
    let tmp = orchestria_ytdlp_tmp_dir();
    cmd.env("TMPDIR", &tmp)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .stdin(Stdio::null());
}

/// Configures a `tokio::process::Command` to use Orchestria's isolated `yt-dlp` temp directory.
pub fn configure_tokio_command(cmd: &mut Command) {
    sweep_stale_ytdlp_tmp_dirs();
    let tmp = orchestria_ytdlp_tmp_dir();
    cmd.env("TMPDIR", &tmp)
        .env("TEMP", &tmp)
        .env("TMP", &tmp)
        .stdin(Stdio::null());
}

/// Builds a `std::process::Command` for `yt-dlp` with isolated `TMPDIR`/`TEMP`/`TMP`.
pub fn build_ytdlp_command() -> std::process::Command {
    let bin = get_yt_dlp_bin().unwrap_or_else(|_| {
        if cfg!(target_os = "windows") {
            "yt-dlp.exe".to_string()
        } else {
            "yt-dlp".to_string()
        }
    });
    let mut cmd = std::process::Command::new(bin);
    configure_std_command(&mut cmd);
    cmd
}

/// Builds a `tokio::process::Command` for `yt-dlp` with isolated `TMPDIR`/`TEMP`/`TMP`.
pub fn build_ytdlp_tokio_command() -> Command {
    let bin = get_yt_dlp_bin().unwrap_or_else(|_| {
        if cfg!(target_os = "windows") {
            "yt-dlp.exe".to_string()
        } else {
            "yt-dlp".to_string()
        }
    });
    let mut cmd = Command::new(bin);
    configure_tokio_command(&mut cmd);
    cmd
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioFormat {
    Mp3,
    Aac,
    Flac,
    Wav,
    Opus,
}

impl AudioFormat {
    pub fn as_str(&self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac => "m4a",
            AudioFormat::Flac => "flac",
            AudioFormat::Wav => "wav",
            AudioFormat::Opus => "opus",
        }
    }

    pub fn yt_audio_format(&self) -> &'static str {
        match self {
            AudioFormat::Mp3 => "mp3",
            AudioFormat::Aac => "aac",
            AudioFormat::Flac => "flac",
            AudioFormat::Wav => "wav",
            AudioFormat::Opus => "opus",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct YtDlpProgress {
    pub percent: f32,
    pub speed: String,
    pub eta: String,
    pub is_finished: bool,
}

/// Resolves the executable path for yt-dlp across local tools, PATH and standard install directories.
pub fn get_yt_dlp_bin() -> Result<String, String> {
    if let Some(path) = crate::harvest::bootstrap::ToolResolver::resolve_tool("yt-dlp") {
        return Ok(path.to_string_lossy().to_string());
    }

    let binary_name = if cfg!(target_os = "windows") {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    };

    let mut probe = std::process::Command::new(binary_name);
    probe.arg("--version");
    configure_std_command(&mut probe);
    if let Ok(output) = probe.output() {
        if output.status.success() {
            return Ok(binary_name.to_string());
        }
    }

    let candidates = [
        "/opt/homebrew/bin/yt-dlp",
        "/usr/local/bin/yt-dlp",
        "/usr/bin/yt-dlp",
        "/bin/yt-dlp",
    ];

    for path in &candidates {
        if std::path::Path::new(path).exists() {
            return Ok(path.to_string());
        }
    }

    if let Ok(home) = std::env::var("HOME") {
        let user_bin = std::path::PathBuf::from(home)
            .join(".local")
            .join("bin")
            .join("yt-dlp");
        if user_bin.exists() {
            return Ok(user_bin.to_string_lossy().to_string());
        }
    }

    Err("yt-dlp not found. Install via: brew install yt-dlp (macOS) or winget install yt-dlp (Windows).".to_string())
}

/// Checks if yt-dlp is available in PATH and returns its version string.
pub async fn check_installed() -> Result<String, String> {
    let bin = get_yt_dlp_bin()?;
    let mut cmd = Command::new(&bin);
    configure_tokio_command(&mut cmd);
    let output = cmd
        .arg("--version")
        .output()
        .await
        .map_err(|e| format!("yt-dlp binary not found: {}", e))?;

    if output.status.success() {
        let ver = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(ver)
    } else {
        Err("yt-dlp exited with non-zero status".to_string())
    }
}

/// Parses a single line from yt-dlp stdout into a structured progress state.
pub fn parse_progress_line(line: &str) -> Option<YtDlpProgress> {
    // Example: [download]  42.5% of   15.20MiB at    3.15MiB/s ETA 00:03
    if !line.contains("[download]") {
        if line.contains("100%") || line.contains("Destination:") {
            return Some(YtDlpProgress {
                percent: 100.0,
                speed: "Done".to_string(),
                eta: "00:00".to_string(),
                is_finished: true,
            });
        }
        return None;
    }

    let parts: Vec<&str> = line.split_whitespace().collect();
    let mut percent = 0.0f32;
    let mut speed = String::new();
    let mut eta = String::new();

    for (i, &p) in parts.iter().enumerate() {
        if p.ends_with('%') {
            if let Ok(val) = p.trim_end_matches('%').parse::<f32>() {
                percent = val;
            }
        }
        if p == "at" && i + 1 < parts.len() {
            speed = parts[i + 1].to_string();
        }
        if p == "ETA" && i + 1 < parts.len() {
            eta = parts[i + 1].to_string();
        }
    }

    Some(YtDlpProgress {
        percent,
        speed,
        eta,
        is_finished: percent >= 99.9,
    })
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AlbumInfo {
    pub title: String,
    pub artist: String,
    pub track_count: usize,
    pub tracks: Vec<AlbumTrack>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AlbumTrack {
    pub index: usize,
    pub title: String,
    pub artist: String,
    pub url: String,
    pub duration_secs: Option<u64>,
}

/// Checks if a given URL is a playlist or album.
pub fn is_playlist_or_album(url: &str) -> bool {
    let lower = url.to_lowercase();
    lower.contains("playlist?list=")
        || lower.contains("&list=")
        || lower.contains("?list=")
        || lower.contains("/browse/vl")
        || lower.contains("/album/")
}

/// Sanitizes a string for safe use in file and directory paths.
pub fn sanitize_filename(name: &str) -> String {
    let invalid = ['/', '\\', ':', '*', '?', '"', '<', '>', '|'];
    let mut clean: String = name.chars().filter(|c| !invalid.contains(c)).collect();
    clean = clean.trim().to_string();
    if clean.is_empty() {
        "Untitled".to_string()
    } else {
        clean
    }
}

/// Constructs a hierarchical path: `<base_dir>/<Artist>/<Album>/<TrackNumber:02> - <Title>.<ext>`
pub fn get_album_track_path<P: AsRef<Path>>(
    base_dir: P,
    artist: &str,
    album: &str,
    track_num: usize,
    title: &str,
    format: AudioFormat,
) -> std::path::PathBuf {
    let clean_artist = sanitize_filename(artist);
    let clean_album = sanitize_filename(album);
    let clean_title = sanitize_filename(title);
    base_dir
        .as_ref()
        .join(clean_artist)
        .join(clean_album)
        .join(format!(
            "{:02} - {}.{}",
            track_num,
            clean_title,
            format.as_str()
        ))
}

/// Expands a YouTube Music album or playlist into individual track metadata using yt-dlp.
pub async fn expand_album_tracks(url: &str) -> Result<AlbumInfo, String> {
    let bin = get_yt_dlp_bin()?;
    let mut cmd = Command::new(&bin);
    configure_tokio_command(&mut cmd);
    let output = cmd
        .arg("--flat-playlist")
        .arg("-J")
        .arg(url)
        .output()
        .await
        .map_err(|e| format!("Failed to execute yt-dlp: {}", e))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("yt-dlp album expansion failed: {}", err.trim()));
    }

    let json: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Failed to parse playlist JSON: {}", e))?;

    let album_title = json
        .get("title")
        .or_else(|| json.get("playlist_title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Album")
        .to_string();

    let album_artist = json
        .get("uploader")
        .or_else(|| json.get("channel"))
        .or_else(|| json.get("artist"))
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown Artist")
        .to_string();

    let mut tracks = Vec::new();
    if let Some(entries) = json.get("entries").and_then(|v| v.as_array()) {
        for (idx, entry) in entries.iter().enumerate() {
            let track_title = entry
                .get("title")
                .and_then(|v| v.as_str())
                .unwrap_or("Unknown Track")
                .to_string();

            let track_url = if let Some(u) = entry.get("url").and_then(|v| v.as_str()) {
                if u.starts_with("http") {
                    u.to_string()
                } else {
                    format!("https://www.youtube.com/watch?v={}", u)
                }
            } else if let Some(id) = entry.get("id").and_then(|v| v.as_str()) {
                format!("https://www.youtube.com/watch?v={}", id)
            } else {
                continue;
            };

            let track_artist = entry
                .get("artist")
                .or_else(|| entry.get("uploader"))
                .and_then(|v| v.as_str())
                .unwrap_or(&album_artist)
                .to_string();

            let duration_secs = entry.get("duration").and_then(|v| v.as_u64());

            tracks.push(AlbumTrack {
                index: idx + 1,
                title: track_title,
                artist: track_artist,
                url: track_url,
                duration_secs,
            });
        }
    }

    let track_count = tracks.len();
    Ok(AlbumInfo {
        title: album_title,
        artist: album_artist,
        track_count,
        tracks,
    })
}

/// Fetches the raw title of a video or audio stream using yt-dlp.
pub async fn fetch_video_title(url: &str) -> Result<String, String> {
    let bin = get_yt_dlp_bin()?;
    let mut cmd = Command::new(&bin);
    configure_tokio_command(&mut cmd);
    let output = cmd
        .arg("--print")
        .arg("%(title)s")
        .arg("--no-warnings")
        .arg(url)
        .output()
        .await
        .map_err(|e| format!("Failed to execute yt-dlp: {}", e))?;

    if output.status.success() {
        let title = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !title.is_empty() {
            return Ok(title);
        }
    }
    Err("Failed to resolve video title".to_string())
}

/// Downloads audio from `url` into `output_dir` using the chosen `format`.
pub async fn download_audio<P: AsRef<Path>>(
    url: &str,
    output_dir: P,
    format: AudioFormat,
) -> Result<String, String> {
    let out_template = format!("{}/%(title)s.%(ext)s", output_dir.as_ref().display());
    download_with_template(url, &out_template, format).await
}

/// Downloads audio from `url` targeting an explicit output file path.
pub async fn download_audio_to_path<P: AsRef<Path>>(
    url: &str,
    target_path: P,
    format: AudioFormat,
) -> Result<String, String> {
    if let Some(parent) = target_path.as_ref().parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let out_template = target_path.as_ref().to_string_lossy().to_string();
    download_with_template(url, &out_template, format).await
}

async fn download_with_template(
    url: &str,
    out_template: &str,
    format: AudioFormat,
) -> Result<String, String> {
    let bin = get_yt_dlp_bin()?;
    let mut cmd = Command::new(&bin);
    configure_tokio_command(&mut cmd);
    cmd.arg("-x")
        .arg("--audio-format")
        .arg(format.yt_audio_format())
        .arg("--audio-quality")
        .arg("0")
        .arg("--embed-metadata")
        .arg("--embed-thumbnail")
        .arg("--convert-thumbnails")
        .arg("jpg")
        .arg("-o")
        .arg(out_template)
        .arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Failed to start yt-dlp: {}", e))?;

    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to capture yt-dlp stdout".to_string())?;

    let mut reader = BufReader::new(stdout).lines();
    let mut last_destination = String::new();

    while let Ok(Some(line)) = reader.next_line().await {
        if line.contains("Destination: ") {
            if let Some(dest) = line.split("Destination: ").nth(1) {
                last_destination = dest.trim().to_string();
            }
        }
    }

    let status = child
        .wait()
        .await
        .map_err(|e| format!("Failed to wait for yt-dlp: {}", e))?;

    if status.success() {
        if last_destination.is_empty() {
            Ok(out_template.to_string())
        } else {
            Ok(last_destination)
        }
    } else {
        Err("yt-dlp download failed with non-zero status".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_progress_line() {
        let line = "[download]  45.0% of 10.00MiB at 2.50MiB/s ETA 00:04";
        let prog = parse_progress_line(line);
        assert!(prog.is_some());
        let p = prog.unwrap();
        assert_eq!(p.percent, 45.0);
        assert_eq!(p.speed, "2.50MiB/s");
        assert_eq!(p.eta, "00:04");
        assert!(!p.is_finished);
    }

    #[test]
    fn test_parse_finished_line() {
        let line = "[download] 100% of 10.00MiB in 00:02";
        let prog = parse_progress_line(line);
        assert!(prog.is_some());
        let p = prog.unwrap();
        assert_eq!(p.percent, 100.0);
        assert!(p.is_finished);
    }

    #[test]
    fn test_is_playlist_or_album() {
        assert!(is_playlist_or_album(
            "https://music.youtube.com/playlist?list=OLAK5uy_foo"
        ));
        assert!(is_playlist_or_album(
            "https://www.youtube.com/playlist?list=PL123456789"
        ));
        assert!(is_playlist_or_album(
            "https://music.youtube.com/browse/VLOLAK5uy_bar"
        ));
        assert!(!is_playlist_or_album(
            "https://www.youtube.com/watch?v=dQw4w9WgXcQ"
        ));
    }

    #[test]
    fn test_sanitize_filename() {
        assert_eq!(
            sanitize_filename("Radiohead: OK Computer / 1997?"),
            "Radiohead OK Computer  1997"
        );
        assert_eq!(sanitize_filename(""), "Untitled");
    }

    #[test]
    fn test_get_album_track_path() {
        let path = get_album_track_path(
            "/tmp/Music",
            "Radiohead",
            "OK Computer",
            1,
            "Airbag",
            AudioFormat::Mp3,
        );
        let expected = std::path::PathBuf::from("/tmp/Music")
            .join("Radiohead")
            .join("OK Computer")
            .join("01 - Airbag.mp3");
        assert_eq!(path, expected);
    }

    #[test]
    fn test_audio_formats() {
        assert_eq!(AudioFormat::Mp3.as_str(), "mp3");
        assert_eq!(AudioFormat::Aac.as_str(), "m4a");
        assert_eq!(AudioFormat::Flac.as_str(), "flac");
        assert_eq!(AudioFormat::Wav.as_str(), "wav");
        assert_eq!(AudioFormat::Opus.as_str(), "opus");

        assert_eq!(AudioFormat::Aac.yt_audio_format(), "aac");
    }

    #[test]
    fn test_v1_2_1_isolated_ytdlp_tmpdir_and_sweeper() {
        let tmp_dir = orchestria_ytdlp_tmp_dir();
        assert!(tmp_dir.ends_with("ytdlp_tmp"));
        assert!(tmp_dir.exists());

        let cmd = build_ytdlp_command();
        let envs: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            envs.get("TMPDIR").map(String::as_str),
            Some(tmp_dir.to_string_lossy().as_ref())
        );
        assert_eq!(
            envs.get("TEMP").map(String::as_str),
            Some(tmp_dir.to_string_lossy().as_ref())
        );
        assert_eq!(
            envs.get("TMP").map(String::as_str),
            Some(tmp_dir.to_string_lossy().as_ref())
        );

        // Verify sweeper removes matching _MEI* dirs older than max_age=0 while keeping unrelated entries
        let unique = format!(
            "orchestria_sweep_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let test_root = std::env::temp_dir().join(unique);
        let mei_dir = test_root.join("_MEI999999");
        let keep_dir = test_root.join("unrelated_dir");
        std::fs::create_dir_all(&mei_dir).unwrap();
        std::fs::create_dir_all(&keep_dir).unwrap();
        std::fs::write(mei_dir.join("dummy.so"), b"x").unwrap();

        let removed = sweep_stale_ytdlp_tmp_dirs_in(&test_root, Duration::ZERO);
        assert_eq!(removed, 1);
        assert!(!mei_dir.exists(), "Stale _MEI* dir must be swept");
        assert!(keep_dir.exists(), "Unrelated dir must not be touched");

        let _ = std::fs::remove_dir_all(&test_root);
    }
}
