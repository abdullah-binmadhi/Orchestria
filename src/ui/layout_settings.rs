//! Local, versioned layout overrides. Only Apply writes to disk.

use super::downloader::DownloaderTab;
use super::mode_modal::WorkstationMode;
use ratatui::layout::{Constraint, Layout, Rect};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const VERSION: u64 = 1;
static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(super) enum LayoutTarget {
    #[serde(rename = "system_eq.graphic_eq")]
    GraphicEq,
    #[serde(rename = "system_eq.sound_enhancer")]
    SoundEnhancer,
    #[serde(rename = "system_eq.audio_output")]
    AudioOutput,
    #[serde(rename = "system_eq.presets_gear")]
    PresetsGear,
    #[serde(rename = "system_eq.visuals")]
    Visuals,
    #[serde(rename = "downloader.queue")]
    Queue,
    #[serde(rename = "downloader.library")]
    Library,
    #[serde(rename = "downloader.eq_lab")]
    EqLab,
    #[serde(rename = "downloader.editor")]
    Editor,
    #[serde(rename = "downloader.player")]
    Player,
    #[serde(rename = "stream.main")]
    StreamMain,
}

impl LayoutTarget {
    pub const EQ: [Self; 5] = [
        Self::GraphicEq,
        Self::SoundEnhancer,
        Self::AudioOutput,
        Self::PresetsGear,
        Self::Visuals,
    ];
    pub const DOWNLOADS: [Self; 5] = [
        Self::Queue,
        Self::Library,
        Self::EqLab,
        Self::Editor,
        Self::Player,
    ];
    pub const WORKSTATIONS: [WorkstationMode; 3] = [
        WorkstationMode::SystemEq,
        WorkstationMode::Downloader,
        WorkstationMode::StreamingHub,
    ];

    pub fn tabs(mode: WorkstationMode) -> &'static [Self] {
        match mode {
            WorkstationMode::SystemEq => &Self::EQ,
            WorkstationMode::Downloader => &Self::DOWNLOADS,
            WorkstationMode::StreamingHub => &[Self::StreamMain],
        }
    }

    pub fn workstation(self) -> WorkstationMode {
        match self {
            Self::GraphicEq
            | Self::SoundEnhancer
            | Self::AudioOutput
            | Self::PresetsGear
            | Self::Visuals => WorkstationMode::SystemEq,
            Self::Queue | Self::Library | Self::EqLab | Self::Editor | Self::Player => {
                WorkstationMode::Downloader
            }
            Self::StreamMain => WorkstationMode::StreamingHub,
        }
    }

    pub fn workstation_label(mode: WorkstationMode) -> &'static str {
        match mode {
            WorkstationMode::SystemEq => "EQ & Sound",
            WorkstationMode::Downloader => "Downloads",
            WorkstationMode::StreamingHub => "Stream",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::GraphicEq => "10-Band EQ",
            Self::SoundEnhancer => "Sound Enhancer",
            Self::AudioOutput => "Audio Output",
            Self::PresetsGear => "Presets & Gear",
            Self::Visuals => "Visuals",
            Self::Queue => "Queue",
            Self::Library => "Library",
            Self::EqLab => "EQ Lab",
            Self::Editor => "Editor",
            Self::Player => "Player",
            Self::StreamMain => "Main view",
        }
    }

    pub fn tab_index(self) -> usize {
        Self::tabs(self.workstation())
            .iter()
            .position(|&tab| tab == self)
            .unwrap()
    }

    pub fn split(self, area: Rect) -> (Rect, Rect) {
        let (navigation, body) = match self.workstation() {
            WorkstationMode::SystemEq => (3, 9),
            WorkstationMode::Downloader => (1, 10),
            WorkstationMode::StreamingHub => (4, 10),
        };
        let chunks =
            Layout::vertical([Constraint::Length(navigation), Constraint::Min(body)]).split(area);
        (chunks[0], chunks[1])
    }

    pub fn body(self, area: Rect, pref: LayoutPreference) -> Rect {
        let (min_width, min_height) = match self {
            Self::GraphicEq => (92, 10),
            Self::SoundEnhancer => (116, 20),
            Self::PresetsGear => (90, 16),
            Self::Visuals => (64, 16),
            Self::Queue => (60, 10),
            Self::Library => (88, 11),
            Self::EqLab => (92, 16),
            Self::Editor => (100, 19),
            Self::Player => (88, 20),
            Self::StreamMain => (120, 24),
            // Audio Output computes the body and plot heights together.
            Self::AudioOutput => return area,
        };
        let (width, height) = match pref.preset {
            Preset::Original | Preset::Auto | Preset::Full => return area,
            Preset::Balanced => (area.width, LayoutPreference::scale(area.height, 90)),
            Preset::Compact => (area.width, LayoutPreference::scale(area.height, 75)),
            Preset::Custom => pref.requested_size(area.width, area.height),
        };
        pref.aligned(area, width.max(min_width), height.max(min_height))
    }
}

impl From<DownloaderTab> for LayoutTarget {
    fn from(tab: DownloaderTab) -> Self {
        match tab {
            DownloaderTab::Queue => Self::Queue,
            DownloaderTab::Library => Self::Library,
            DownloaderTab::Eq => Self::EqLab,
            DownloaderTab::Editor => Self::Editor,
            DownloaderTab::Visuals => Self::Player,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Preset {
    #[default]
    Original,
    Auto,
    Balanced,
    Compact,
    Full,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Alignment {
    #[default]
    Center,
    Top,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct LayoutPreference {
    pub preset: Preset,
    pub width_percent: u16,
    pub height_percent: u16,
    pub alignment: Alignment,
}

impl Default for LayoutPreference {
    fn default() -> Self {
        Self {
            preset: Preset::Original,
            width_percent: 100,
            height_percent: 100,
            alignment: Alignment::Center,
        }
    }
}

impl LayoutPreference {
    fn scale(size: u16, percent: u16) -> u16 {
        ((u32::from(size) * u32::from(percent) + 50) / 100) as u16
    }

    pub fn requested_size(self, width: u16, height: u16) -> (u16, u16) {
        (
            Self::scale(width, self.width_percent),
            Self::scale(height, self.height_percent),
        )
    }

    pub fn aligned(self, area: Rect, width: u16, height: u16) -> Rect {
        let width = width.min(area.width);
        let height = height.min(area.height);
        let dy = match self.alignment {
            Alignment::Center => (area.height - height) / 2,
            Alignment::Top => 0,
        };
        Rect::new(
            area.x.saturating_add((area.width - width) / 2),
            area.y.saturating_add(dy),
            width,
            height,
        )
    }

    pub fn valid(self) -> bool {
        [self.width_percent, self.height_percent]
            .iter()
            .all(|p| (50..=100).contains(p) && p % 5 == 0)
    }
}

type Overrides = BTreeMap<LayoutTarget, LayoutPreference>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredLayouts {
    version: u64,
    overrides: BTreeMap<String, serde_json::Value>,
}

pub(super) struct LayoutSettings {
    path: PathBuf,
    overrides: Overrides,
    warning: Option<String>,
}

impl LayoutSettings {
    pub fn load() -> Self {
        #[cfg(not(test))]
        let path =
            crate::dsp::hearing_safety::HearingSafetyConfig::path().with_file_name("layout.json");
        #[cfg(test)]
        let path = std::env::temp_dir()
            .join(format!(
                "orchestria_layout_{}_{}",
                std::process::id(),
                NEXT_FILE.fetch_add(1, Ordering::Relaxed)
            ))
            .join("layout.json");
        Self::load_from(path)
    }

    pub fn load_from(path: PathBuf) -> Self {
        let mut settings = Self {
            path,
            overrides: Overrides::new(),
            warning: None,
        };
        let bytes = match fs::read(&settings.path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return settings,
            Err(e) => {
                settings.warning = Some(format!("Cannot read layout.json ({e})"));
                return settings;
            }
        };
        let Ok(file) = serde_json::from_slice::<StoredLayouts>(&bytes) else {
            settings.warning = Some("Invalid layout.json. Repair it before applying.".into());
            return settings;
        };
        if file.version != VERSION {
            settings.warning = Some(format!("Unsupported layout.json version {}", file.version));
            return settings;
        }
        for (key, value) in file.overrides {
            let target = serde_json::from_value::<LayoutTarget>(key.as_str().into());
            let preference = serde_json::from_value::<LayoutPreference>(value);
            if let (Ok(target), Ok(pref)) = (target, preference) {
                if pref.valid() {
                    settings.overrides.insert(target, pref);
                    continue;
                }
            }
            settings.warning = Some(format!(
                "Invalid layout.json entry {key}. Repair before applying."
            ));
        }
        settings
    }

    pub fn warning(&self) -> Option<&str> {
        self.warning.as_deref()
    }

    pub fn resolve(&self, target: LayoutTarget) -> LayoutPreference {
        self.overrides.get(&target).copied().unwrap_or_default()
    }

    #[cfg(test)]
    pub fn test_path(&self) -> &Path {
        &self.path
    }

    #[cfg(test)]
    pub fn set_fixture(&mut self, target: LayoutTarget, pref: LayoutPreference) {
        self.overrides.insert(target, pref);
    }

    pub fn apply(
        &mut self,
        target: LayoutTarget,
        preference: Option<LayoutPreference>,
    ) -> Result<(), String> {
        // Lock a stable sibling because the JSON file is replaced on each save.
        // Keep the lock through the entire read/merge/rename transaction.
        let _lock =
            lock_layout(&self.path).map_err(|e| format!("Cannot lock layout.json ({e})"))?;
        let mut next = Self::load_from(self.path.clone());
        if let Some(warning) = next.warning {
            return Err(warning);
        }
        if let Some(pref) = preference {
            if !pref.valid() {
                return Err("Use 50–100% in steps of 5%.".into());
            }
            next.overrides.insert(target, pref);
        } else {
            next.overrides.remove(&target);
        }
        let json = serde_json::to_vec_pretty(&serde_json::json!({
            "version": VERSION,
            "overrides": next.overrides,
        }))
        .map_err(|e| e.to_string())?;
        write_atomic(&self.path, &json).map_err(|e| format!("Cannot save layout.json ({e})"))?;
        *self = next;
        Ok(())
    }
}

fn lock_layout(path: &Path) -> io::Result<fs::File> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let lock = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("lock"))?;
    lock.try_lock().map_err(io::Error::from)?;
    Ok(lock)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_file_name(format!(
        "layout.{}.{}.tmp",
        std::process::id(),
        NEXT_FILE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let result = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = result.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn custom() -> LayoutPreference {
        LayoutPreference {
            preset: Preset::Custom,
            width_percent: 100,
            height_percent: 65,
            alignment: Alignment::Center,
        }
    }

    #[test]
    fn layout_busy_save_can_retry_without_losing_another_tab() {
        let mut first = LayoutSettings::load();
        let path = first.path.clone();
        let mut second = LayoutSettings::load_from(path.clone());
        let lock = lock_layout(&path).unwrap();
        assert!(second.apply(LayoutTarget::Queue, Some(custom())).is_err());
        assert_eq!(
            second.resolve(LayoutTarget::Queue),
            LayoutPreference::default()
        );
        assert!(!path.exists());
        drop(lock);
        first
            .apply(LayoutTarget::AudioOutput, Some(custom()))
            .unwrap();
        second.apply(LayoutTarget::Queue, Some(custom())).unwrap();
        let saved = LayoutSettings::load_from(path.clone());
        assert_eq!(saved.resolve(LayoutTarget::Queue), custom());
        assert_eq!(saved.resolve(LayoutTarget::AudioOutput), custom());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn layout_all_targets_round_trip_independently() {
        let mut settings = LayoutSettings::load();
        let path = settings.test_path().to_owned();
        let tabs = LayoutTarget::EQ
            .into_iter()
            .chain(LayoutTarget::DOWNLOADS)
            .chain([LayoutTarget::StreamMain]);
        for (index, target) in tabs.clone().enumerate() {
            let pref = LayoutPreference {
                width_percent: 50 + index as u16 * 5,
                ..custom()
            };
            settings.apply(target, Some(pref)).unwrap();
        }
        settings.apply(LayoutTarget::GraphicEq, None).unwrap();
        let restarted = LayoutSettings::load_from(path.clone());
        assert_eq!(
            restarted.resolve(LayoutTarget::GraphicEq),
            LayoutPreference::default()
        );
        for (index, target) in tabs.enumerate().skip(1) {
            assert_eq!(
                restarted.resolve(target).width_percent,
                50 + index as u16 * 5
            );
        }
        assert_eq!(restarted.resolve(LayoutTarget::EqLab).width_percent, 85);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn layout_body_uses_each_workstations_navigation_and_tab_minimums() {
        let workspace = Rect::new(5, 3, 240, 72);
        for workstation in LayoutTarget::WORKSTATIONS {
            for &target in LayoutTarget::tabs(workstation) {
                let (navigation, area) = target.split(workspace);
                assert_eq!(navigation.bottom(), area.y);
                assert_eq!(area.bottom(), workspace.bottom());
                assert_eq!(
                    area.height,
                    match workstation {
                        WorkstationMode::SystemEq => 69,
                        WorkstationMode::Downloader => 71,
                        WorkstationMode::StreamingHub => 68,
                    }
                );
                assert_eq!(target.body(area, LayoutPreference::default()), area);
                if target == LayoutTarget::AudioOutput {
                    continue;
                }
                for (preset, percent) in [(Preset::Balanced, 90), (Preset::Compact, 75)] {
                    let pref = LayoutPreference {
                        preset,
                        ..Default::default()
                    };
                    let body = target.body(area, pref);
                    assert_eq!(body.width, area.width);
                    assert_eq!(body.height, LayoutPreference::scale(area.height, percent));
                    assert_eq!(body.y, area.y + (area.height - body.height) / 2);
                }
                let mut pref = custom();
                pref.width_percent = 75;
                pref.alignment = Alignment::Top;
                let body = target.body(area, pref);
                assert_eq!(body.x, 35);
                assert_eq!(body.y, area.y);
                assert_eq!(body.width, 180);
                let small = Rect::new(5, area.y, 48, 8);
                assert_eq!(target.body(small, pref), small);
            }
        }
    }

    #[test]
    fn layout_round_trip_reset_and_independent_tabs() {
        let mut settings = LayoutSettings::load();
        let path = settings.path.clone();
        assert!(!path.exists());
        assert!(settings.warning().is_none());
        assert_eq!(
            settings.resolve(LayoutTarget::AudioOutput),
            LayoutPreference::default()
        );
        let mut other = LayoutSettings::load_from(path.clone());
        settings
            .apply(LayoutTarget::AudioOutput, Some(custom()))
            .unwrap();
        let queue = LayoutPreference {
            preset: Preset::Full,
            ..Default::default()
        };
        other.apply(LayoutTarget::Queue, Some(queue)).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(json["version"], 1);
        assert_eq!(
            json["overrides"]["system_eq.audio_output"]["height_percent"],
            65
        );
        assert_eq!(json["overrides"]["downloader.queue"]["preset"], "full");
        let mut restarted = LayoutSettings::load_from(path.clone());
        assert_eq!(restarted.resolve(LayoutTarget::AudioOutput), custom());
        assert_eq!(restarted.resolve(LayoutTarget::Queue), queue);
        restarted.apply(LayoutTarget::AudioOutput, None).unwrap();
        let reset = LayoutSettings::load_from(path.clone());
        assert_eq!(
            reset.resolve(LayoutTarget::AudioOutput),
            LayoutPreference::default()
        );
        assert_eq!(reset.resolve(LayoutTarget::Queue), queue);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn layout_invalid_data_preserves_valid_entries_and_blocks_overwrite() {
        let mut settings = LayoutSettings::load();
        let path = settings.path.clone();
        settings
            .apply(LayoutTarget::AudioOutput, Some(custom()))
            .unwrap();
        for damaged in [
            "{",
            r#"{"version":2,"overrides":{}}"#,
            r#"{"version":1,"overrides":{"system_eq.audio_output":{"preset":"auto"}}}"#,
        ] {
            fs::write(&path, damaged).unwrap();
            assert!(LayoutSettings::load_from(path.clone()).warning().is_some());
            assert!(settings.apply(LayoutTarget::AudioOutput, None).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), damaged);
            assert_eq!(settings.resolve(LayoutTarget::AudioOutput), custom());
        }
        let mut invalid = custom();
        for percent in [49, 63, 101] {
            invalid.height_percent = percent;
            assert!(!invalid.valid());
            let json = serde_json::json!({
                "version": 1,
                "overrides": {"system_eq.audio_output": custom(), "downloader.queue": invalid}
            });
            fs::write(&path, json.to_string()).unwrap();
            let mut partial = LayoutSettings::load_from(path.clone());
            assert!(partial.warning().is_some());
            assert_eq!(partial.resolve(LayoutTarget::AudioOutput), custom());
            assert_eq!(
                partial.resolve(LayoutTarget::Queue),
                LayoutPreference::default()
            );
            assert!(partial.apply(LayoutTarget::Queue, None).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), json.to_string());
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}
