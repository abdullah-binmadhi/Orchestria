//! Hearing Safety & Listening Comfort Estimator.
//!
//! Combines smooth 3-second ear-weighted loudness (ITU-R BS.1770 short-term LUFS),
//! live output volume level, and per-device gear power profiles (plus optional
//! 1-click ear-match calibration) to estimate listening loudness in plain-English dB.
//!
//! Advisory-only by design: Orchestria never lowers volume automatically behind the
//! user's back. It warns after sustained loud listening and provides an explicit
//! manual action to lower volume toward the user's chosen safe limit.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::enhancer::{AcousticGearProfile, GearFormFactor};

/// Default daily safe listening guideline chosen for Orchestria (adjustable 65..=95 dB).
pub const DEFAULT_SAFE_LIMIT_DB: u8 = 75;
pub const MIN_SAFE_LIMIT_DB: u8 = 65;
pub const MAX_SAFE_LIMIT_DB: u8 = 95;
pub const SAFE_LIMIT_PRESETS: [u8; 5] = [70, 75, 80, 85, 90];

/// Target SPL anchored by the 1-click "This Feels Normal" calibration button.
pub const CALIBRATION_NORMAL_TARGET_DB: f32 = 70.0;
pub const MIN_PERSONAL_OFFSET_DB: f32 = -36.0;
pub const MAX_PERSONAL_OFFSET_DB: f32 = 24.0;

/// Seconds sustained above the safe limit before escalating from Getting Loud to Too Loud.
pub const SUSTAINED_WARNING_SECS: f32 = 3.0;
/// Seconds sustained Too Loud on another tab before showing a calm bottom-bar notice.
pub const CROSS_TAB_NOTICE_SECS: f32 = 10.0;
/// Cooldown between repeated cross-tab notices.
pub const CROSS_TAB_COOLDOWN_SECS: f32 = 35.0;

static SAVE_SEQ: AtomicU64 = AtomicU64::new(0);

/// Plain-English gear power tier reflecting how easily an output gets loud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GearDriveProfile {
    EasyToDrive,
    #[default]
    Standard,
    HardToDrive,
    Speakers,
}

impl GearDriveProfile {
    pub const ALL: [Self; 4] = [
        Self::EasyToDrive,
        Self::Standard,
        Self::HardToDrive,
        Self::Speakers,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::EasyToDrive => "Easy to Drive",
            Self::Standard => "Standard",
            Self::HardToDrive => "Hard to Drive",
            Self::Speakers => "Speakers",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::EasyToDrive => "Easy (IEM/Buds)",
            Self::Standard => "Standard",
            Self::HardToDrive => "Hard to Drive",
            Self::Speakers => "Speakers",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::EasyToDrive => "Earbuds & IEMs (loud at low volume)",
            Self::Standard => "Everyday & wireless headphones",
            Self::HardToDrive => "Studio / high-power headphones",
            Self::Speakers => "Laptop or desk speakers",
        }
    }

    /// Estimated full-scale dB SPL anchor at 0 LUFS digital loudness and 100% OS volume.
    pub fn full_scale_spl_db(self) -> f32 {
        match self {
            Self::EasyToDrive => 104.0,
            Self::Standard => 96.0,
            Self::HardToDrive => 86.0,
            Self::Speakers => 84.0,
        }
    }

    /// Infers a sensible starting gear power tier from the active device name and Acoustic Gear Profile.
    pub fn infer_from_device(device_name: &str, gear: &AcousticGearProfile) -> Self {
        let low = device_name.to_lowercase();
        if low.contains("speaker")
            || low.contains("macbook")
            || low.contains("convolver")
            || low.contains("monitor")
            || low.contains("bookshelf")
            || low.contains("hdmi")
        {
            return Self::Speakers;
        }
        if low.contains("airpod")
            || low.contains("buds")
            || low.contains("iem")
            || low.contains("earphone")
            || low.contains("kato")
            || low.contains("aria")
        {
            return Self::EasyToDrive;
        }
        if low.contains("hd 6")
            || low.contains("hd6")
            || low.contains("hd 8")
            || low.contains("hd8")
            || low.contains("dt 990")
            || low.contains("dt 770")
            || low.contains("dt 1990")
            || low.contains("planar")
            || low.contains("sundara")
            || low.contains("arya")
            || low.contains("he400")
        {
            return Self::HardToDrive;
        }
        // Studio USB audio interfaces have external hardware gain knobs, so avoid inheriting
        // an unrelated IEM/EasyToDrive profile before the user runs ear-match calibration.
        if low.contains("focusrite")
            || low.contains("scarlett")
            || low.contains("motu")
            || low.contains("rme")
            || low.contains("audient")
            || low.contains("apollo")
            || low.contains("universal audio")
            || low.contains("presonus")
            || low.contains("steinberg")
            || low.contains("behringer")
            || low.contains("pro-output")
        {
            return Self::Standard;
        }

        match gear.form_factor {
            GearFormFactor::InEar | GearFormFactor::Earbuds => Self::EasyToDrive,
            GearFormFactor::BuiltinLaptopSpeakers | GearFormFactor::DesktopBookshelfSpeakers => {
                Self::Speakers
            }
            GearFormFactor::OverEar | GearFormFactor::OnEar
                if gear.drivers[1] || gear.drivers[3] =>
            {
                Self::HardToDrive
            }
            _ => Self::Standard,
        }
    }
}

/// Per-output-device hearing safety calibration saved independently for each gear.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DeviceHearingCalibration {
    pub drive_profile: GearDriveProfile,
    pub personal_offset_db: f32,
}

impl DeviceHearingCalibration {
    pub fn new(drive_profile: GearDriveProfile) -> Self {
        Self {
            drive_profile,
            personal_offset_db: 0.0,
        }
    }

    pub fn sanitized(mut self) -> Self {
        self.personal_offset_db = self
            .personal_offset_db
            .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB);
        self
    }

    pub fn is_calibrated(&self) -> bool {
        self.personal_offset_db.abs() > 0.01
    }
}

/// Persisted hearing safety settings across launches.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HearingSafetyConfig {
    pub safe_limit_db: u8,
    pub warn_across_tabs: bool,
    pub show_digital_view: bool,
    #[serde(default)]
    pub devices: HashMap<String, DeviceHearingCalibration>,
}

impl Default for HearingSafetyConfig {
    fn default() -> Self {
        Self {
            safe_limit_db: DEFAULT_SAFE_LIMIT_DB,
            warn_across_tabs: true,
            show_digital_view: false,
            devices: HashMap::new(),
        }
    }
}

impl HearingSafetyConfig {
    pub fn path() -> PathBuf {
        #[cfg(test)]
        {
            return std::env::temp_dir().join(format!(
                "orchestria_test_hearing_{}_{:?}.json",
                std::process::id(),
                std::thread::current().id()
            ));
        }
        #[allow(unreachable_code)]
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home)
                .join(".config")
                .join("orchestria")
                .join("hearing_safety.json")
        } else if let Ok(appdata) = std::env::var("APPDATA") {
            PathBuf::from(appdata)
                .join("orchestria")
                .join("hearing_safety.json")
        } else if let Ok(profile) = std::env::var("USERPROFILE") {
            PathBuf::from(profile)
                .join(".config")
                .join("orchestria")
                .join("hearing_safety.json")
        } else {
            PathBuf::from(".config/orchestria/hearing_safety.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::path();
        if !path.exists() {
            return Self::default();
        }
        if let Ok(mut file) = File::open(&path) {
            let mut contents = String::new();
            if file.read_to_string(&mut contents).is_ok() {
                if let Ok(mut cfg) = serde_json::from_str::<Self>(&contents) {
                    cfg.safe_limit_db = cfg
                        .safe_limit_db
                        .clamp(MIN_SAFE_LIMIT_DB, MAX_SAFE_LIMIT_DB);
                    for cal in cfg.devices.values_mut() {
                        cal.personal_offset_db = cal
                            .personal_offset_db
                            .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB);
                    }
                    return cfg;
                }
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut safe_cfg = self.clone();
        safe_cfg.safe_limit_db = safe_cfg
            .safe_limit_db
            .clamp(MIN_SAFE_LIMIT_DB, MAX_SAFE_LIMIT_DB);
        for cal in safe_cfg.devices.values_mut() {
            cal.personal_offset_db = cal
                .personal_offset_db
                .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB);
        }

        if let Ok(json) = serde_json::to_string_pretty(&safe_cfg) {
            let seq = SAVE_SEQ.fetch_add(1, Ordering::Relaxed);
            let file_name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("hearing_safety.json");
            let tmp_path =
                path.with_file_name(format!("{}.{}.{}.tmp", file_name, std::process::id(), seq));
            let write_ok = File::create(&tmp_path)
                .and_then(|mut f| {
                    f.write_all(json.as_bytes())?;
                    f.sync_all()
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
}

/// Plain-English listening comfort zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HearingLevelZone {
    Quiet,
    Safe,
    GettingLoud,
    TooLoud,
}

impl HearingLevelZone {
    pub fn label(self) -> &'static str {
        match self {
            Self::Quiet => "Quiet",
            Self::Safe => "Safe",
            Self::GettingLoud => "Getting Loud",
            Self::TooLoud => "Too Loud",
        }
    }
}

pub fn normalize_device_key(name: &str) -> String {
    let trimmed = name.trim().to_lowercase();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed
    }
}

/// Converts a perceptual OS volume scalar (0.0..=1.5, cubic taper matching macOS & PipeWire %)
/// into approximate attenuation in dB.
pub fn os_volume_to_db(volume_scalar: f32) -> f32 {
    if volume_scalar <= 0.001 {
        -72.0
    } else {
        (60.0 * volume_scalar.clamp(0.001, 1.5).log10()).clamp(-60.0, 12.0)
    }
}

/// Pure estimator returning `None` when audio is silent or muted.
pub fn estimate_spl_db(
    lufs_short_term: f32,
    os_volume_scalar: f32,
    cal: &DeviceHearingCalibration,
) -> Option<f32> {
    if lufs_short_term <= -65.0 || os_volume_scalar <= 0.001 {
        return None;
    }
    let raw = cal.drive_profile.full_scale_spl_db()
        + lufs_short_term.clamp(-65.0, 0.0)
        + os_volume_to_db(os_volume_scalar)
        + cal
            .personal_offset_db
            .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB);
    Some(raw.clamp(30.0, 115.0))
}

/// Computes a safe target volume scalar (~1 dB below `safe_limit_db`) and the dB reduction.
/// Always clamped to at least 5% so a manual click never silently mutes audio to zero.
pub fn compute_safe_target_volume(
    current_spl_db: f32,
    safe_limit_db: u8,
    current_vol_scalar: f32,
) -> (f32, f32) {
    let target_spl = (safe_limit_db as f32 - 1.0).max(40.0);
    let reduction_db = (current_spl_db - target_spl).max(1.0);
    let cur_vol = current_vol_scalar.clamp(0.05, 1.0);
    let new_vol_db = os_volume_to_db(cur_vol) - reduction_db;
    let new_scalar = 10.0_f32.powf(new_vol_db / 60.0).clamp(0.05, cur_vol);
    (new_scalar, reduction_db)
}

/// Stateful tracker smoothing live estimates and managing sustained-loudness warnings.
#[derive(Debug, Clone)]
pub struct HearingSafetyTracker {
    pub config: HearingSafetyConfig,
    pub current_spl_db: Option<f32>,
    pub smoothed_spl_db: Option<f32>,
    pub zone: HearingLevelZone,
    pub sustained_over_secs: f32,
    pub last_lufs: f32,
    pub last_os_vol: f32,
    last_update: Option<Instant>,
    last_cross_tab_notice: Option<Instant>,
}

impl Default for HearingSafetyTracker {
    fn default() -> Self {
        Self::new(HearingSafetyConfig::default())
    }
}

impl HearingSafetyTracker {
    pub fn new(config: HearingSafetyConfig) -> Self {
        Self {
            config,
            current_spl_db: None,
            smoothed_spl_db: None,
            zone: HearingLevelZone::Quiet,
            sustained_over_secs: 0.0,
            last_lufs: -96.0,
            last_os_vol: 0.70,
            last_update: None,
            last_cross_tab_notice: None,
        }
    }

    pub fn load() -> Self {
        Self::new(HearingSafetyConfig::load())
    }

    pub fn active_calibration(
        &self,
        device_name: &str,
        gear: &AcousticGearProfile,
    ) -> DeviceHearingCalibration {
        let key = normalize_device_key(device_name);
        if let Some(cal) = self.config.devices.get(&key) {
            cal.clone().sanitized()
        } else {
            DeviceHearingCalibration::new(GearDriveProfile::infer_from_device(device_name, gear))
        }
    }

    pub fn set_device_drive_profile(
        &mut self,
        device_name: &str,
        gear: &AcousticGearProfile,
        profile: GearDriveProfile,
    ) {
        let key = normalize_device_key(device_name);
        let mut cal = self.active_calibration(device_name, gear);
        cal.drive_profile = profile;
        self.config.devices.insert(key, cal);
        self.config.save();
    }

    pub fn set_safe_limit(&mut self, limit_db: u8) {
        let clamped = limit_db.clamp(MIN_SAFE_LIMIT_DB, MAX_SAFE_LIMIT_DB);
        self.config.safe_limit_db = clamped;
        if self
            .smoothed_spl_db
            .map(|s| s <= clamped as f32)
            .unwrap_or(true)
        {
            self.sustained_over_secs = 0.0;
        }
        self.config.save();
    }

    pub fn adjust_safe_limit(&mut self, delta: i8) {
        let next = (self.config.safe_limit_db as i16 + delta as i16)
            .clamp(MIN_SAFE_LIMIT_DB as i16, MAX_SAFE_LIMIT_DB as i16) as u8;
        self.set_safe_limit(next);
    }

    pub fn adjust_device_offset(
        &mut self,
        device_name: &str,
        gear: &AcousticGearProfile,
        delta_db: f32,
    ) {
        let key = normalize_device_key(device_name);
        let mut cal = self.active_calibration(device_name, gear);
        cal.personal_offset_db = (cal.personal_offset_db + delta_db)
            .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB)
            .round();
        self.config.devices.insert(key, cal);
        self.config.save();
    }

    pub fn reset_device_offset(&mut self, device_name: &str, gear: &AcousticGearProfile) {
        let key = normalize_device_key(device_name);
        let mut cal = self.active_calibration(device_name, gear);
        cal.personal_offset_db = 0.0;
        self.config.devices.insert(key, cal);
        self.config.save();
    }

    pub fn toggle_cross_tab_warn(&mut self) -> bool {
        self.config.warn_across_tabs = !self.config.warn_across_tabs;
        self.config.save();
        self.config.warn_across_tabs
    }

    pub fn toggle_digital_view(&mut self) -> bool {
        self.config.show_digital_view = !self.config.show_digital_view;
        self.config.save();
        self.config.show_digital_view
    }

    /// 1-click ear-match calibration: anchors the currently playing loudness + volume to ~70 dB.
    pub fn calibrate_normal_70db(
        &mut self,
        device_name: &str,
        gear: &AcousticGearProfile,
    ) -> Result<f32, String> {
        if self.last_lufs <= -60.0 || self.last_os_vol <= 0.01 {
            return Err(
                "Play a song first, then click Match My Ears at your comfortable volume."
                    .to_string(),
            );
        }
        let key = normalize_device_key(device_name);
        let mut cal = self.active_calibration(device_name, gear);
        let base = cal.drive_profile.full_scale_spl_db()
            + self.last_lufs.clamp(-65.0, 0.0)
            + os_volume_to_db(self.last_os_vol);
        let new_offset = (CALIBRATION_NORMAL_TARGET_DB - base)
            .clamp(MIN_PERSONAL_OFFSET_DB, MAX_PERSONAL_OFFSET_DB)
            .round();
        cal.personal_offset_db = new_offset;
        self.config.devices.insert(key, cal);
        self.smoothed_spl_db = Some(CALIBRATION_NORMAL_TARGET_DB);
        self.current_spl_db = Some(CALIBRATION_NORMAL_TARGET_DB);
        self.sustained_over_secs = 0.0;
        self.zone = HearingLevelZone::Safe;
        self.config.save();
        Ok(new_offset)
    }

    pub fn excess_db(&self) -> f32 {
        match self.smoothed_spl_db {
            Some(spl) => (spl - self.config.safe_limit_db as f32).max(0.0),
            None => 0.0,
        }
    }

    /// Advances the tracker using real elapsed wall-clock time (clamped to `<= 0.25s`).
    /// Returns an optional calm cross-tab notice if sustained loud listening persists.
    pub fn update(
        &mut self,
        lufs_short_term: f32,
        os_volume_scalar: f32,
        device_name: &str,
        gear: &AcousticGearProfile,
        allow_cross_tab_notice: bool,
    ) -> Option<String> {
        let now = Instant::now();
        let dt = self
            .last_update
            .map(|prev| now.duration_since(prev).as_secs_f32().clamp(0.0, 0.25))
            .unwrap_or(0.0);
        self.last_update = Some(now);
        self.step_with_dt(
            dt,
            now,
            lufs_short_term,
            os_volume_scalar,
            device_name,
            gear,
            allow_cross_tab_notice,
        )
    }

    /// Deterministic step helper (used by both `update` and unit tests).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step_with_dt(
        &mut self,
        dt: f32,
        now: Instant,
        lufs_short_term: f32,
        os_volume_scalar: f32,
        device_name: &str,
        gear: &AcousticGearProfile,
        allow_cross_tab_notice: bool,
    ) -> Option<String> {
        self.last_lufs = lufs_short_term;
        self.last_os_vol = os_volume_scalar.clamp(0.0, 1.5);

        let cal = self.active_calibration(device_name, gear);
        let est = estimate_spl_db(lufs_short_term, os_volume_scalar, &cal);
        self.current_spl_db = est;

        let Some(raw_spl) = est else {
            self.smoothed_spl_db = None;
            self.sustained_over_secs = 0.0;
            self.zone = HearingLevelZone::Quiet;
            return None;
        };

        let smoothed = match self.smoothed_spl_db {
            Some(prev) => prev * 0.70 + raw_spl * 0.30,
            None => raw_spl,
        };
        self.smoothed_spl_db = Some(smoothed);

        let limit = self.config.safe_limit_db as f32;
        if smoothed > limit {
            self.sustained_over_secs = (self.sustained_over_secs + dt).min(120.0);
            self.zone = if self.sustained_over_secs >= SUSTAINED_WARNING_SECS {
                HearingLevelZone::TooLoud
            } else {
                HearingLevelZone::GettingLoud
            };
        } else if smoothed > limit - 2.0 {
            self.sustained_over_secs = (self.sustained_over_secs - dt).max(0.0);
            self.zone = HearingLevelZone::GettingLoud;
        } else {
            self.sustained_over_secs = (self.sustained_over_secs - dt * 2.0).max(0.0);
            self.zone = HearingLevelZone::Safe;
        }

        if allow_cross_tab_notice
            && self.config.warn_across_tabs
            && self.zone == HearingLevelZone::TooLoud
            && self.sustained_over_secs >= CROSS_TAB_NOTICE_SECS
        {
            let cooldown_ok = self
                .last_cross_tab_notice
                .map(|t| now.duration_since(t).as_secs_f32() >= CROSS_TAB_COOLDOWN_SECS)
                .unwrap_or(true);
            if cooldown_ok {
                self.last_cross_tab_notice = Some(now);
                return Some(format!(
                    "Hearing Safety: ~{:.0} dB is above your {} dB limit (Tab 3 -> Adjust Safety)",
                    smoothed.round(),
                    self.config.safe_limit_db
                ));
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_default_safe_limit_is_75_db() {
        let cfg = HearingSafetyConfig::default();
        assert_eq!(cfg.safe_limit_db, 75);
        assert!(cfg.warn_across_tabs);
        assert!(!cfg.show_digital_view);
    }

    #[test]
    fn test_estimate_spl_differs_by_gear_drive_profile() {
        let lufs = -12.0;
        let vol = 0.70;
        let easy = estimate_spl_db(
            lufs,
            vol,
            &DeviceHearingCalibration::new(GearDriveProfile::EasyToDrive),
        )
        .unwrap();
        let std_hp = estimate_spl_db(
            lufs,
            vol,
            &DeviceHearingCalibration::new(GearDriveProfile::Standard),
        )
        .unwrap();
        let hard = estimate_spl_db(
            lufs,
            vol,
            &DeviceHearingCalibration::new(GearDriveProfile::HardToDrive),
        )
        .unwrap();
        let spk = estimate_spl_db(
            lufs,
            vol,
            &DeviceHearingCalibration::new(GearDriveProfile::Speakers),
        )
        .unwrap();

        assert!(easy > std_hp);
        assert!(std_hp > hard);
        assert!(hard > spk);
        assert!(estimate_spl_db(
            -72.0,
            vol,
            &DeviceHearingCalibration::new(GearDriveProfile::Standard)
        )
        .is_none());
        assert!(estimate_spl_db(
            lufs,
            0.0,
            &DeviceHearingCalibration::new(GearDriveProfile::Standard)
        )
        .is_none());
    }

    #[test]
    fn test_sustained_loudness_ignores_brief_spikes_and_alerts_after_3s() {
        let gear = AcousticGearProfile::default();
        let mut tracker = HearingSafetyTracker::new(HearingSafetyConfig::default());
        let t0 = Instant::now();

        // Loud signal: EasyToDrive (104) + (-10) + 0 = 94 dB > 75 dB
        for i in 0..10 {
            let notice = tracker.step_with_dt(
                0.1,
                t0 + Duration::from_millis(i * 100),
                -10.0,
                1.0,
                "Moondrop KATO",
                &gear,
                true,
            );
            assert!(notice.is_none());
        }
        assert_eq!(
            tracker.zone,
            HearingLevelZone::GettingLoud,
            "1s spike should not yet escalate to TooLoud"
        );

        // Sustain past 3.0 seconds
        for i in 10..35 {
            let _ = tracker.step_with_dt(
                0.1,
                t0 + Duration::from_millis(i * 100),
                -10.0,
                1.0,
                "Moondrop KATO",
                &gear,
                true,
            );
        }
        assert_eq!(tracker.zone, HearingLevelZone::TooLoud);

        // Sustain past 10.0 seconds -> cross-tab notice fires once
        let mut fired = None;
        for i in 35..110 {
            if let Some(msg) = tracker.step_with_dt(
                0.1,
                t0 + Duration::from_millis(i * 100),
                -10.0,
                1.0,
                "Moondrop KATO",
                &gear,
                true,
            ) {
                fired = Some(msg);
                break;
            }
        }
        assert!(
            fired.is_some(),
            "Expected calm cross-tab notice after 10s sustained loud audio"
        );
    }

    #[test]
    fn test_calibrate_normal_70db_and_per_device_persistence() {
        let _ = fs::remove_file(HearingSafetyConfig::path());
        let gear = AcousticGearProfile::default();
        let mut tracker = HearingSafetyTracker::new(HearingSafetyConfig::default());

        // Cannot calibrate when silent
        assert!(tracker.calibrate_normal_70db("My IEM", &gear).is_err());

        // Feed live audio and calibrate to ~70 dB
        tracker.last_lufs = -12.0;
        tracker.last_os_vol = 0.65;
        let offset = tracker.calibrate_normal_70db("My IEM", &gear).unwrap();
        assert!((MIN_PERSONAL_OFFSET_DB..=MAX_PERSONAL_OFFSET_DB).contains(&offset));
        assert_eq!(tracker.smoothed_spl_db, Some(70.0));
        assert!(tracker.active_calibration("My IEM", &gear).is_calibrated());
        let scarlett = "alsa_output.usb-Focusrite_Scarlett_18i6_USB_00006B46-00.pro-output-0";
        assert!(!tracker.active_calibration(scarlett, &gear).is_calibrated());
        assert_eq!(
            GearDriveProfile::infer_from_device(scarlett, &gear),
            GearDriveProfile::Standard
        );

        tracker.set_device_drive_profile("HD 600", &gear, GearDriveProfile::HardToDrive);
        tracker.set_safe_limit(80);

        let reloaded = HearingSafetyConfig::load();
        assert_eq!(reloaded.safe_limit_db, 80);
        assert_eq!(
            reloaded.devices.get("hd 600").map(|d| d.drive_profile),
            Some(GearDriveProfile::HardToDrive)
        );
        assert!(reloaded.devices.contains_key("my iem"));

        let _ = fs::remove_file(HearingSafetyConfig::path());
    }

    #[test]
    fn test_compute_safe_target_volume_never_mutes_below_5_percent() {
        let (vol, red) = compute_safe_target_volume(92.0, 75, 0.75);
        assert!(red >= 17.0);
        assert!(vol < 0.75 && vol >= 0.05);

        let (floor_vol, _) = compute_safe_target_volume(115.0, 65, 0.10);
        assert!((floor_vol - 0.05).abs() < 1e-4);
    }
}
