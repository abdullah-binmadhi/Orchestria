//! Atomic persistence and read-only legacy migration for `audio-buffering.json`.
//!
//! Stored as a sibling to `volume.json` so buffering writes stay completely isolated from
//! gain/capture writers, older v1.5.9 builds continue reading `volume.json` untouched,
//! and corrupt/unknown-version files are preserved untouched until explicit Apply or Reset.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use super::streamer::buffering::{BufferingPolicy, BUFFERING_SCHEMA_VERSION};
use super::streamer::SyncMode;
use super::volume_storage::{load_config_from_path, volume_config_path};

static SAVE_LOCK: Mutex<()> = Mutex::new(());
static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Describes how the active session buffering policy was loaded at startup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufferingLoadSource {
    /// Loaded cleanly from `audio-buffering.json`.
    ConfigFile,
    /// Fresh install or legacy default (`sync_mode: None`).
    FreshDefault,
    /// Legacy `volume.json` had `Some(SyncMode::Balanced)` -> upgraded to Automatic/Balanced (read-only).
    MigratedBalancedToAuto,
    /// Legacy `volume.json` had `Extreme | Ultra | Stable` -> preserved as Manual (read-only).
    MigratedLegacyManual(SyncMode),
    /// Existing `audio-buffering.json` was corrupt or unsupported; original bytes preserved untouched.
    CorruptFallback(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedBufferingPolicy {
    pub policy: BufferingPolicy,
    pub source: BufferingLoadSource,
    pub warning: Option<String>,
}

pub fn buffering_config_path() -> PathBuf {
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!(
            "orchestria_test_buffering_{}_{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    #[allow(unreachable_code)]
    volume_config_path().with_file_name("audio-buffering.json")
}

/// Loads `audio-buffering.json` (falling back read-only to legacy `volume.json` `sync_mode`).
pub fn load_buffering_policy() -> LoadedBufferingPolicy {
    load_buffering_policy_from_paths(&buffering_config_path(), &volume_config_path())
}

pub fn load_buffering_policy_from_paths(
    buffering_path: &Path,
    volume_path: &Path,
) -> LoadedBufferingPolicy {
    if buffering_path.exists() {
        match File::open(buffering_path).and_then(|mut f| {
            let mut buf = String::new();
            f.read_to_string(&mut buf)?;
            Ok(buf)
        }) {
            Ok(contents) => match serde_json::from_str::<BufferingPolicy>(&contents) {
                Ok(policy) => match policy.validate() {
                    Ok(()) => {
                        return LoadedBufferingPolicy {
                            policy,
                            source: BufferingLoadSource::ConfigFile,
                            warning: None,
                        };
                    }
                    Err(err) => {
                        let msg = format!(
                            "audio-buffering.json invalid ({}); using Automatic Balanced for this session (original file preserved).",
                            err
                        );
                        return LoadedBufferingPolicy {
                            policy: BufferingPolicy::default(),
                            source: BufferingLoadSource::CorruptFallback(msg.clone()),
                            warning: Some(msg),
                        };
                    }
                },
                Err(err) => {
                    let msg = format!(
                        "audio-buffering.json could not be parsed ({}); using Automatic Balanced for this session (original file preserved).",
                        err
                    );
                    return LoadedBufferingPolicy {
                        policy: BufferingPolicy::default(),
                        source: BufferingLoadSource::CorruptFallback(msg.clone()),
                        warning: Some(msg),
                    };
                }
            },
            Err(err) => {
                let msg = format!(
                    "Could not read audio-buffering.json ({}); using Automatic Balanced for this session.",
                    err
                );
                return LoadedBufferingPolicy {
                    policy: BufferingPolicy::default(),
                    source: BufferingLoadSource::CorruptFallback(msg.clone()),
                    warning: Some(msg),
                };
            }
        }
    }

    // Read-only legacy migration from sibling `volume.json` (never writes until explicit Apply/Use Auto).
    let legacy = load_config_from_path(volume_path).sync_mode;
    let policy = BufferingPolicy::from_legacy_sync_mode(legacy);
    match legacy {
        None => LoadedBufferingPolicy {
            policy,
            source: BufferingLoadSource::FreshDefault,
            warning: None,
        },
        Some(SyncMode::Balanced) => LoadedBufferingPolicy {
            policy,
            source: BufferingLoadSource::MigratedBalancedToAuto,
            warning: None,
        },
        Some(other) => LoadedBufferingPolicy {
            policy,
            source: BufferingLoadSource::MigratedLegacyManual(other),
            warning: None,
        },
    }
}

/// Validates and atomically writes `audio-buffering.json` (temp file + `sync_all` + rename).
pub fn save_buffering_policy(policy: &BufferingPolicy) -> Result<(), String> {
    save_buffering_policy_to_path(policy, &buffering_config_path())
}

pub fn save_buffering_policy_to_path(policy: &BufferingPolicy, path: &Path) -> Result<(), String> {
    let mut normalized = *policy;
    normalized.version = BUFFERING_SCHEMA_VERSION;
    normalized.validate()?;

    let _guard = SAVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create config directory: {}", e))?;
    }
    let json = serde_json::to_string_pretty(&normalized)
        .map_err(|e| format!("Failed to serialize buffering settings: {}", e))?;

    let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("audio-buffering.json");
    let tmp_path = path.with_file_name(format!("{}.{}.{}.tmp", file_name, std::process::id(), seq));

    let write_res = File::create(&tmp_path).and_then(|mut f| {
        f.write_all(json.as_bytes())?;
        f.sync_all()
    });
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to write {}: {}", tmp_path.display(), err));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Failed to replace {} atomically: {}",
            path.display(),
            err
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::servo::ResamplingMode;
    use crate::dsp::streamer::buffering::{BufferingMode, BufferingPreference};
    use crate::dsp::volume_storage::VolumeConfig;

    fn temp_dir(tag: &str) -> PathBuf {
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "orchestria_buf_store_{}_{}_{}",
            tag,
            std::process::id(),
            seq
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn audio_buffering_legacy_migration_matrix_is_read_only() {
        let dir = temp_dir("migration");
        let buf_path = dir.join("audio-buffering.json");
        let vol_path = dir.join("volume.json");

        // 1. sync_mode: None -> FreshDefault Automatic/Balanced
        let none_cfg = VolumeConfig::default();
        fs::write(&vol_path, serde_json::to_string_pretty(&none_cfg).unwrap()).unwrap();
        let loaded = load_buffering_policy_from_paths(&buf_path, &vol_path);
        assert_eq!(loaded.source, BufferingLoadSource::FreshDefault);
        assert_eq!(loaded.policy.mode, BufferingMode::Automatic);
        assert_eq!(loaded.policy.preference, BufferingPreference::Balanced);
        assert!(!buf_path.exists(), "Migration must be read-only");

        // 2. sync_mode: Some(Balanced) -> Automatic/Balanced
        let bal_cfg = VolumeConfig {
            sync_mode: Some(SyncMode::Balanced),
            ..Default::default()
        };
        fs::write(&vol_path, serde_json::to_string_pretty(&bal_cfg).unwrap()).unwrap();
        let loaded_bal = load_buffering_policy_from_paths(&buf_path, &vol_path);
        assert_eq!(
            loaded_bal.source,
            BufferingLoadSource::MigratedBalancedToAuto
        );
        assert_eq!(loaded_bal.policy.mode, BufferingMode::Automatic);
        assert!(!buf_path.exists());

        // 3. Extreme / Ultra / Stable -> Manual preserving frame count & Extreme FastHermite
        for (mode, frames, resampler) in [
            (SyncMode::Extreme, 256, ResamplingMode::FastHermite),
            (SyncMode::Ultra, 512, ResamplingMode::AudiophileSinc),
            (SyncMode::Stable, 2048, ResamplingMode::AudiophileSinc),
        ] {
            let cfg = VolumeConfig {
                sync_mode: Some(mode),
                ..Default::default()
            };
            fs::write(&vol_path, serde_json::to_string_pretty(&cfg).unwrap()).unwrap();
            let loaded_m = load_buffering_policy_from_paths(&buf_path, &vol_path);
            assert_eq!(
                loaded_m.source,
                BufferingLoadSource::MigratedLegacyManual(mode)
            );
            assert_eq!(loaded_m.policy.mode, BufferingMode::Manual);
            assert_eq!(loaded_m.policy.manual_frames, frames);
            assert_eq!(loaded_m.policy.resampling, resampler);
            assert!(!buf_path.exists());
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_buffering_corrupt_and_unknown_version_preserve_original_bytes() {
        let dir = temp_dir("corrupt");
        let buf_path = dir.join("audio-buffering.json");
        let vol_path = dir.join("volume.json");

        let corrupt_bytes = b"{ not valid json !!!";
        fs::write(&buf_path, corrupt_bytes).unwrap();
        let loaded = load_buffering_policy_from_paths(&buf_path, &vol_path);
        assert!(matches!(
            loaded.source,
            BufferingLoadSource::CorruptFallback(_)
        ));
        assert!(loaded.warning.is_some());
        assert_eq!(loaded.policy, BufferingPolicy::default());
        assert_eq!(
            fs::read(&buf_path).unwrap(),
            corrupt_bytes,
            "Corrupt file bytes must remain untouched until explicit Apply or Reset"
        );

        let future_bytes =
            br#"{"version":99,"mode":"automatic","preference":"balanced","manual_frames":1024,"resampling":"audiophile_sinc"}"#;
        fs::write(&buf_path, future_bytes).unwrap();
        let loaded_v = load_buffering_policy_from_paths(&buf_path, &vol_path);
        assert!(matches!(
            loaded_v.source,
            BufferingLoadSource::CorruptFallback(_)
        ));
        assert_eq!(fs::read(&buf_path).unwrap(), future_bytes);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn audio_buffering_atomic_save_roundtrip_and_precedence() {
        let dir = temp_dir("save");
        let buf_path = dir.join("audio-buffering.json");
        let vol_path = dir.join("volume.json");

        let legacy = VolumeConfig {
            sync_mode: Some(SyncMode::Extreme),
            ..Default::default()
        };
        fs::write(&vol_path, serde_json::to_string_pretty(&legacy).unwrap()).unwrap();

        let policy = BufferingPolicy {
            version: BUFFERING_SCHEMA_VERSION,
            mode: BufferingMode::Automatic,
            preference: BufferingPreference::Stability,
            manual_frames: 2048,
            resampling: ResamplingMode::AudiophileSinc,
        };
        save_buffering_policy_to_path(&policy, &buf_path).unwrap();

        let loaded = load_buffering_policy_from_paths(&buf_path, &vol_path);
        assert_eq!(loaded.source, BufferingLoadSource::ConfigFile);
        assert_eq!(loaded.policy, policy);

        // Verify volume.json was untouched.
        let vol_after = load_config_from_path(&vol_path);
        assert_eq!(vol_after.sync_mode, Some(SyncMode::Extreme));

        let _ = fs::remove_dir_all(&dir);
    }
}
