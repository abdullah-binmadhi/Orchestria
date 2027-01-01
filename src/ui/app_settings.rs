//! Atomic, versioned persistence for Orchestria's unified app-level settings.
//!
//! Stores user preferences that do not already have a dedicated specialized store
//! (`theme`, `download_policy`, `mp3_quality`, `download_lyrics`, and `stream_viz_mode`)
//! at `~/.config/orchestria/app-settings.json` (or an isolated temp file under `#[cfg(test)]`).

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::downloader::{AcquisitionPolicy, Mp3Quality};
use super::streaming_hub::NowPlayingVizMode;
use super::theme::ThemeKind;

const VERSION: u64 = 1;
static NEXT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Persisted app-level settings loaded at startup and updated live from the Settings popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppSettingsData {
    pub theme: ThemeKind,
    pub download_policy: AcquisitionPolicy,
    pub mp3_quality: Mp3Quality,
    pub download_lyrics: bool,
    pub stream_viz_mode: NowPlayingVizMode,
}

impl Default for AppSettingsData {
    fn default() -> Self {
        Self {
            theme: ThemeKind::CyberpunkNeon,
            download_policy: AcquisitionPolicy::StandardMp3,
            mp3_quality: Mp3Quality::Mp3_320k,
            download_lyrics: true,
            stream_viz_mode: NowPlayingVizMode::Wave,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct StoredAppSettings {
    #[serde(default = "default_version")]
    version: u64,
    #[serde(default)]
    theme: Option<String>,
    #[serde(default)]
    download_policy: Option<String>,
    #[serde(default)]
    mp3_quality: Option<String>,
    #[serde(default)]
    download_lyrics: Option<bool>,
    #[serde(default)]
    stream_viz_mode: Option<String>,
}

fn default_version() -> u64 {
    VERSION
}

fn theme_to_str(kind: ThemeKind) -> &'static str {
    match kind {
        ThemeKind::CyberpunkNeon => "cyberpunk_neon",
        ThemeKind::TokyoNight => "tokyo_night",
        ThemeKind::MonokaiPro => "monokai_pro",
        ThemeKind::MatrixGreen => "matrix_green",
        ThemeKind::NordicFrost => "nordic_frost",
        ThemeKind::DraculaNight => "dracula_night",
        ThemeKind::AmberCrt => "amber_crt",
    }
}

fn theme_from_str(s: &str) -> Option<ThemeKind> {
    match s.trim().to_ascii_lowercase().as_str() {
        "cyberpunk_neon" => Some(ThemeKind::CyberpunkNeon),
        "tokyo_night" => Some(ThemeKind::TokyoNight),
        "monokai_pro" => Some(ThemeKind::MonokaiPro),
        "matrix_green" => Some(ThemeKind::MatrixGreen),
        "nordic_frost" => Some(ThemeKind::NordicFrost),
        "dracula_night" => Some(ThemeKind::DraculaNight),
        "amber_crt" => Some(ThemeKind::AmberCrt),
        _ => None,
    }
}

fn policy_to_str(policy: AcquisitionPolicy) -> &'static str {
    match policy {
        AcquisitionPolicy::LosslessOnly => "lossless_only",
        AcquisitionPolicy::Fallback => "fallback",
        AcquisitionPolicy::StandardMp3 => "standard_mp3",
    }
}

fn policy_from_str(s: &str) -> Option<AcquisitionPolicy> {
    match s.trim().to_ascii_lowercase().as_str() {
        "lossless_only" => Some(AcquisitionPolicy::LosslessOnly),
        "fallback" => Some(AcquisitionPolicy::Fallback),
        "standard_mp3" => Some(AcquisitionPolicy::StandardMp3),
        _ => None,
    }
}

fn quality_to_str(q: Mp3Quality) -> &'static str {
    match q {
        Mp3Quality::Mp3_320k => "mp3_320k",
        Mp3Quality::Mp3_V0 => "mp3_v0",
        Mp3Quality::Mp3_256k => "mp3_256k",
        Mp3Quality::Mp3_128k => "mp3_128k",
        Mp3Quality::Aac_256k => "aac_256k",
        Mp3Quality::FlacLossless => "flac_lossless",
        Mp3Quality::Wav24 => "wav_24",
        Mp3Quality::Opus160k => "opus_160k",
    }
}

fn quality_from_str(s: &str) -> Option<Mp3Quality> {
    match s.trim().to_ascii_lowercase().as_str() {
        "mp3_320k" => Some(Mp3Quality::Mp3_320k),
        "mp3_v0" => Some(Mp3Quality::Mp3_V0),
        "mp3_256k" => Some(Mp3Quality::Mp3_256k),
        "mp3_128k" => Some(Mp3Quality::Mp3_128k),
        "aac_256k" => Some(Mp3Quality::Aac_256k),
        "flac_lossless" => Some(Mp3Quality::FlacLossless),
        "wav_24" => Some(Mp3Quality::Wav24),
        "opus_160k" => Some(Mp3Quality::Opus160k),
        _ => None,
    }
}

fn viz_to_str(mode: NowPlayingVizMode) -> &'static str {
    match mode {
        NowPlayingVizMode::Wave => "wave",
        NowPlayingVizMode::Bars => "bars",
        NowPlayingVizMode::Mirror => "mirror",
    }
}

fn viz_from_str(s: &str) -> Option<NowPlayingVizMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "wave" => Some(NowPlayingVizMode::Wave),
        "bars" => Some(NowPlayingVizMode::Bars),
        "mirror" => Some(NowPlayingVizMode::Mirror),
        _ => None,
    }
}

/// Persistent store handle for `app-settings.json`.
pub struct AppSettingsStore {
    path: PathBuf,
    data: AppSettingsData,
    warning: Option<String>,
}

impl AppSettingsStore {
    /// Loads settings from the standard Orchestria config path (or isolated temp file in tests).
    pub fn load() -> Self {
        #[cfg(not(test))]
        let path = crate::dsp::hearing_safety::HearingSafetyConfig::path()
            .with_file_name("app-settings.json");
        #[cfg(test)]
        let path = isolated_test_path();
        Self::load_from(path)
    }

    /// Creates a clean, default store backed by a unique temporary file for isolated tests.
    #[cfg(test)]
    pub fn new_isolated() -> Self {
        Self {
            path: isolated_test_path(),
            data: AppSettingsData::default(),
            warning: None,
        }
    }

    /// Loads settings from a specific path, gracefully falling back to defaults on corruption.
    pub fn load_from(path: PathBuf) -> Self {
        let raw = match fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Self {
                    path,
                    data: AppSettingsData::default(),
                    warning: None,
                };
            }
            Err(_) => {
                return Self {
                    path,
                    data: AppSettingsData::default(),
                    warning: Some(
                        "Saved app settings could not be read; using defaults.".to_string(),
                    ),
                };
            }
        };

        let parsed: StoredAppSettings = match serde_json::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(_) => {
                return Self {
                    path,
                    data: AppSettingsData::default(),
                    warning: Some(
                        "Saved app settings file was unreadable; restored defaults.".to_string(),
                    ),
                };
            }
        };

        if parsed.version != VERSION {
            return Self {
                path,
                data: AppSettingsData::default(),
                warning: Some(format!(
                    "Unsupported app settings version {}; using defaults.",
                    parsed.version
                )),
            };
        }

        let mut data = AppSettingsData::default();
        let mut ignored = false;

        if let Some(ref raw_theme) = parsed.theme {
            if let Some(theme) = theme_from_str(raw_theme) {
                data.theme = theme;
            } else {
                ignored = true;
            }
        }
        if let Some(ref raw_policy) = parsed.download_policy {
            if let Some(policy) = policy_from_str(raw_policy) {
                data.download_policy = policy;
            } else {
                ignored = true;
            }
        }
        if let Some(ref raw_quality) = parsed.mp3_quality {
            if let Some(quality) = quality_from_str(raw_quality) {
                data.mp3_quality = quality;
            } else {
                ignored = true;
            }
        }
        if let Some(lyrics) = parsed.download_lyrics {
            data.download_lyrics = lyrics;
        }
        if let Some(ref raw_viz) = parsed.stream_viz_mode {
            if let Some(viz) = viz_from_str(raw_viz) {
                data.stream_viz_mode = viz;
            } else {
                ignored = true;
            }
        }

        Self {
            path,
            data,
            warning: ignored.then(|| {
                "Some unrecognized fields in app-settings.json were reset to defaults.".to_string()
            }),
        }
    }

    pub fn data(&self) -> &AppSettingsData {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut AppSettingsData {
        &mut self.data
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Atomically persists the current `AppSettingsData` via temp file + `sync_all` + rename.
    pub fn save(&mut self) -> Result<(), String> {
        let payload = StoredAppSettings {
            version: VERSION,
            theme: Some(theme_to_str(self.data.theme).to_string()),
            download_policy: Some(policy_to_str(self.data.download_policy).to_string()),
            mp3_quality: Some(quality_to_str(self.data.mp3_quality).to_string()),
            download_lyrics: Some(self.data.download_lyrics),
            stream_viz_mode: Some(viz_to_str(self.data.stream_viz_mode).to_string()),
        };

        let bytes = serde_json::to_vec_pretty(&payload)
            .map_err(|e| format!("Could not serialize app settings: {}", e))?;
        atomic_write(&self.path, &bytes)
            .map_err(|e| format!("Could not save app settings: {}", e))?;
        self.warning = None;
        Ok(())
    }
}

#[cfg(test)]
fn isolated_test_path() -> PathBuf {
    let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "orchestria_test_app_settings_{}_{}.json",
        std::process::id(),
        seq
    ))
}

fn atomic_write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("app-settings.json");

    for _ in 0..8 {
        let seq = NEXT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_path = parent.join(format!(".{}.tmp.{}.{}", stem, std::process::id(), seq));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(mut file) => {
                let write_res = file.write_all(bytes).and_then(|()| file.sync_all());
                drop(file);
                if let Err(err) = write_res {
                    let _ = fs::remove_file(&temp_path);
                    return Err(err);
                }
                if let Err(err) = replace_file(&temp_path, path) {
                    let _ = fs::remove_file(&temp_path);
                    return Err(err);
                }
                return Ok(());
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate unique temp file for app settings",
    ))
}

fn replace_file(temp_path: &Path, target: &Path) -> io::Result<()> {
    match fs::rename(temp_path, target) {
        Ok(()) => Ok(()),
        #[cfg(windows)]
        Err(_) if target.exists() => {
            fs::remove_file(target)?;
            fs::rename(temp_path, target)
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_settings_atomic_roundtrip_persists_all_fields() {
        let path = isolated_test_path();
        let _ = fs::remove_file(&path);

        let mut store = AppSettingsStore::load_from(path.clone());
        assert_eq!(store.data(), &AppSettingsData::default());
        assert!(store.warning().is_none());

        store.data_mut().theme = ThemeKind::TokyoNight;
        store.data_mut().download_policy = AcquisitionPolicy::LosslessOnly;
        store.data_mut().mp3_quality = Mp3Quality::FlacLossless;
        store.data_mut().download_lyrics = false;
        store.data_mut().stream_viz_mode = NowPlayingVizMode::Mirror;
        store.save().expect("save app-settings.json");

        let reloaded = AppSettingsStore::load_from(path.clone());
        assert!(reloaded.warning().is_none());
        assert_eq!(reloaded.data().theme, ThemeKind::TokyoNight);
        assert_eq!(
            reloaded.data().download_policy,
            AcquisitionPolicy::LosslessOnly
        );
        assert_eq!(reloaded.data().mp3_quality, Mp3Quality::FlacLossless);
        assert!(!reloaded.data().download_lyrics);
        assert_eq!(reloaded.data().stream_viz_mode, NowPlayingVizMode::Mirror);

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn app_settings_corrupt_json_falls_back_cleanly_to_defaults() {
        let path = isolated_test_path();
        fs::write(&path, "{not valid json!!!").expect("write corrupt file");

        let loaded = AppSettingsStore::load_from(path.clone());
        assert_eq!(loaded.data(), &AppSettingsData::default());
        assert!(loaded.warning().is_some());

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn app_settings_unknown_version_falls_back_to_defaults() {
        let path = isolated_test_path();
        fs::write(&path, r#"{"version": 99, "theme": "tokyo_night"}"#).expect("write v99 file");

        let loaded = AppSettingsStore::load_from(path.clone());
        assert_eq!(loaded.data(), &AppSettingsData::default());
        assert!(loaded
            .warning()
            .unwrap_or_default()
            .contains("Unsupported app settings version"));

        let _ = fs::remove_file(&path);
    }
}
