//! Persistent Volume Safety & Calibration Engine
//!
//! Preserves user-configured audio player volume percentage and system CoreAudio hardware volume
//! across app launches, updates, and mode switches, preventing accidental 100% volume blasts.

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

const DEFAULT_PLAYER_VOLUME_PCT: usize = 50;
const DEFAULT_SYSTEM_VOLUME_SCALAR: f32 = 0.5;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VolumeConfig {
    pub player_volume_pct: usize,
    pub system_volume_scalar: f32,
    #[serde(default)]
    pub dac_flavor: Option<super::enhancer::DacHardwareFlavor>,
    #[serde(default)]
    pub system_capture_enabled: Option<bool>,
    #[serde(default)]
    pub sync_mode: Option<super::streamer::SyncMode>,
}

impl Default for VolumeConfig {
    fn default() -> Self {
        Self {
            player_volume_pct: DEFAULT_PLAYER_VOLUME_PCT,
            system_volume_scalar: DEFAULT_SYSTEM_VOLUME_SCALAR,
            dac_flavor: Some(super::enhancer::DacHardwareFlavor::StockOemPlus),
            system_capture_enabled: None,
            sync_mode: None,
        }
    }
}

pub fn volume_config_path() -> PathBuf {
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!(
            "orchestria_test_vol_{}_{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    #[allow(unreachable_code)]
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".config")
            .join("orchestria")
            .join("volume.json")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join(".config")
            .join("orchestria")
            .join("volume.json")
    } else {
        PathBuf::from(".config/orchestria/volume.json")
    }
}

/// Loads the full persistent volume/audio configuration from disk, falling back to safe defaults.
pub fn load_config() -> VolumeConfig {
    load_config_from_path(&volume_config_path())
}

/// Loads a `VolumeConfig` from an explicit file path, falling back to safe defaults.
pub fn load_config_from_path(path: &std::path::Path) -> VolumeConfig {
    if !path.exists() {
        return VolumeConfig::default();
    }

    if let Ok(mut file) = File::open(path) {
        let mut contents = String::new();
        if file.read_to_string(&mut contents).is_ok() {
            if let Ok(mut cfg) = serde_json::from_str::<VolumeConfig>(&contents) {
                cfg.player_volume_pct = cfg.player_volume_pct.clamp(0, 100);
                cfg.system_volume_scalar = cfg.system_volume_scalar.clamp(0.0, 1.0);
                return cfg;
            }
        }
    }

    VolumeConfig::default()
}

/// Atomically persists the full configuration via a sibling temp file + rename.
pub fn save_config(cfg: &VolumeConfig) {
    let path = volume_config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let safe_cfg = VolumeConfig {
        player_volume_pct: cfg.player_volume_pct.clamp(0, 100),
        system_volume_scalar: cfg.system_volume_scalar.clamp(0.0, 1.0),
        dac_flavor: cfg.dac_flavor,
        system_capture_enabled: cfg.system_capture_enabled,
        sync_mode: cfg.sync_mode,
    };

    if let Ok(json) = serde_json::to_string_pretty(&safe_cfg) {
        let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("volume.json");
        let tmp_name = format!("{}.{}.{}.tmp", file_name, std::process::id(), seq);
        let tmp_path = path.with_file_name(tmp_name);
        let write_ok = File::create(&tmp_path)
            .and_then(|mut file| {
                file.write_all(json.as_bytes())?;
                file.sync_all()
            })
            .is_ok();
        if write_ok {
            if fs::rename(&tmp_path, &path).is_err() {
                let _ = fs::remove_file(&tmp_path);
                let _ = fs::write(&path, json.as_bytes());
            }
        } else {
            let _ = fs::remove_file(&tmp_path);
        }
    }
}

/// Loads persistent volume settings from disk. If missing or invalid, falls back to safe 50% defaults.
pub fn load_volume_settings() -> (usize, f32) {
    let cfg = load_config();
    (cfg.player_volume_pct, cfg.system_volume_scalar)
}

/// Loads persistent DAC Mimicker flavor from disk. Defaults to StockOemPlus.
pub fn load_dac_flavor_setting() -> super::enhancer::DacHardwareFlavor {
    load_config()
        .dac_flavor
        .unwrap_or(super::enhancer::DacHardwareFlavor::StockOemPlus)
}

/// Loads the user's saved system-wide sound toggle (`X`). `None` means not explicitly set yet.
pub fn load_system_capture_setting() -> Option<bool> {
    load_config().system_capture_enabled
}

/// Saves current volume levels to disk preserving all other settings.
pub fn save_volume_settings(player_pct: usize, sys_scalar: f32) {
    let mut cfg = load_config();
    cfg.player_volume_pct = player_pct.clamp(0, 100);
    cfg.system_volume_scalar = sys_scalar.clamp(0.0, 1.0);
    save_config(&cfg);
}

/// Saves persistent DAC Mimicker flavor to disk preserving all other settings.
pub fn save_dac_flavor_setting(flavor: super::enhancer::DacHardwareFlavor) {
    let mut cfg = load_config();
    cfg.dac_flavor = Some(flavor);
    save_config(&cfg);
}

/// Saves the user's explicit system-wide sound toggle (`X`) preserving all other settings.
pub fn save_system_capture_setting(enabled: bool) {
    let mut cfg = load_config();
    cfg.system_capture_enabled = Some(enabled);
    save_config(&cfg);
}

/// Loads the user's saved audio delay preset. Defaults to `SyncMode::Balanced`.
pub fn load_sync_mode_setting() -> super::streamer::SyncMode {
    load_config()
        .sync_mode
        .unwrap_or(super::streamer::SyncMode::Balanced)
}

/// Saves the user's chosen audio delay preset preserving all other settings.
pub fn save_sync_mode_setting(mode: super::streamer::SyncMode) {
    let mut cfg = load_config();
    cfg.sync_mode = Some(mode);
    save_config(&cfg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_volume_config_serialization_and_defaults() {
        let default_cfg = VolumeConfig::default();
        assert_eq!(default_cfg.player_volume_pct, 50);
        assert!((default_cfg.system_volume_scalar - 0.5).abs() < 1e-4);
        assert_eq!(default_cfg.system_capture_enabled, None);

        let json = serde_json::to_string(&default_cfg).unwrap();
        let deserialized: VolumeConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(deserialized.player_volume_pct, 50);
        assert_eq!(
            deserialized.dac_flavor,
            Some(crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus)
        );
        assert_eq!(deserialized.system_capture_enabled, None);
    }

    #[test]
    fn test_legacy_json_without_system_capture_field() {
        let legacy = r#"{"player_volume_pct":72,"system_volume_scalar":0.65}"#;
        let parsed: VolumeConfig = serde_json::from_str(legacy).unwrap();
        assert_eq!(parsed.player_volume_pct, 72);
        assert!((parsed.system_volume_scalar - 0.65).abs() < 1e-4);
        assert_eq!(parsed.dac_flavor, None);
        assert_eq!(parsed.system_capture_enabled, None);
    }

    #[test]
    fn test_save_volume_and_flavor_preserve_system_capture() {
        let path = volume_config_path();
        let _ = fs::remove_file(&path);

        save_system_capture_setting(false);
        assert_eq!(load_system_capture_setting(), Some(false));

        save_volume_settings(80, 0.75);
        assert_eq!(load_system_capture_setting(), Some(false));
        assert_eq!(load_volume_settings(), (80, 0.75));

        save_dac_flavor_setting(crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac);
        assert_eq!(load_system_capture_setting(), Some(false));
        assert_eq!(
            load_dac_flavor_setting(),
            crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac
        );

        save_system_capture_setting(true);
        assert_eq!(load_system_capture_setting(), Some(true));

        let _ = fs::remove_file(&path);
    }
}
