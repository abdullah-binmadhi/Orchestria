//! Audio Editor state (waveform cache, undo/redo, markers, merge queue) and
//! unified Export Modal state shared between `[3] EQ Lab` and `[4] Editor`.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;

use crate::dsp::editor_dsp::{
    apply_fades, compute_waveform_buckets, compute_waveform_peaks, cut_out_region, loop_region,
    normalize_peak, trim_buffer, ExportFormat, MergeTransition, WaveformBucket,
};

use super::library::TrackOrigin;

const MAX_UNDO_STEPS: usize = 10;

/// Selectable visual rendering styles for the `[4] Editor` Waveform Timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum TimelineVisualStyle {
    #[default]
    MirrorStudio,
    StereoSplit,
    SilkBraille,
    DjSpectral,
    SoundCloudBars,
    ClassicScope,
}

impl TimelineVisualStyle {
    pub const fn all() -> &'static [TimelineVisualStyle] {
        &[
            TimelineVisualStyle::MirrorStudio,
            TimelineVisualStyle::StereoSplit,
            TimelineVisualStyle::SilkBraille,
            TimelineVisualStyle::DjSpectral,
            TimelineVisualStyle::SoundCloudBars,
            TimelineVisualStyle::ClassicScope,
        ]
    }

    pub const fn count() -> usize {
        Self::all().len()
    }

    pub const fn index(self) -> usize {
        match self {
            TimelineVisualStyle::MirrorStudio => 0,
            TimelineVisualStyle::StereoSplit => 1,
            TimelineVisualStyle::SilkBraille => 2,
            TimelineVisualStyle::DjSpectral => 3,
            TimelineVisualStyle::SoundCloudBars => 4,
            TimelineVisualStyle::ClassicScope => 5,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            TimelineVisualStyle::MirrorStudio => "Mirror Studio",
            TimelineVisualStyle::StereoSplit => "Stereo L/R",
            TimelineVisualStyle::SilkBraille => "Silk HD",
            TimelineVisualStyle::DjSpectral => "DJ Spectral",
            TimelineVisualStyle::SoundCloudBars => "SoundCloud Bars",
            TimelineVisualStyle::ClassicScope => "Classic Scope",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            TimelineVisualStyle::MirrorStudio => "Mirror",
            TimelineVisualStyle::StereoSplit => "Stereo L/R",
            TimelineVisualStyle::SilkBraille => "Silk HD",
            TimelineVisualStyle::DjSpectral => "Spectral",
            TimelineVisualStyle::SoundCloudBars => "Bars",
            TimelineVisualStyle::ClassicScope => "Scope",
        }
    }

    pub const fn next(self) -> Self {
        let all = Self::all();
        all[(self.index() + 1) % all.len()]
    }

    pub const fn prev(self) -> Self {
        let all = Self::all();
        all[(self.index() + all.len() - 1) % all.len()]
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct EditorPrefs {
    #[serde(default)]
    timeline_style: TimelineVisualStyle,
}

fn editor_prefs_path() -> PathBuf {
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!(
            "orchestria_test_editor_prefs_{}_{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    #[allow(unreachable_code)]
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".config")
            .join("orchestria")
            .join("editor_prefs.json")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join(".config")
            .join("orchestria")
            .join("editor_prefs.json")
    } else {
        PathBuf::from(".config/orchestria/editor_prefs.json")
    }
}

fn load_editor_prefs() -> EditorPrefs {
    let path = editor_prefs_path();
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return EditorPrefs::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

fn save_editor_prefs(prefs: &EditorPrefs) {
    let path = editor_prefs_path();
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = std::fs::write(&path, json);
    }
}

#[derive(Debug, Clone)]
pub struct MergeEntry {
    pub path: PathBuf,
    pub title: String,
    pub duration_secs: f32,
}

#[derive(Debug, Clone)]
pub enum ExportSource {
    EqLabTrack(PathBuf),
    EditorBuffer,
    AlbumBatch(usize),
}

#[derive(Debug, Clone)]
pub enum ExportUpdate {
    Progress(String),
    Completed(PathBuf, TrackOrigin),
    BatchCompleted(Vec<PathBuf>, String),
    Failed(String),
}

pub struct EditorState {
    pub source_path: Option<PathBuf>,
    pub track_title: String,
    pub sample_rate: f32,
    pub samples: Vec<[f32; 2]>,
    pub undo_stack: Vec<Vec<[f32; 2]>>,
    pub redo_stack: Vec<Vec<[f32; 2]>>,
    pub in_point: Option<usize>,
    pub out_point: Option<usize>,
    pub loop_preview: bool,
    pub loop_repeat_count: usize,
    pub zoom: f32,
    pub view_start: f32,
    pub merge_queue: Vec<MergeEntry>,
    pub merge_selected_idx: usize,
    pub merge_transition: MergeTransition,
    pub is_modified: bool,
    pub edit_count: usize,
    pub fade_secs: f32,
    pub timeline_style: TimelineVisualStyle,
    waveform_cache: Vec<f32>,
    waveform_cache_key: (usize, usize, u32, u32),
    bucket_cache: Vec<WaveformBucket>,
    bucket_cache_key: (usize, usize, u32, u32),
}

impl Default for EditorState {
    fn default() -> Self {
        let prefs = load_editor_prefs();
        Self {
            source_path: None,
            track_title: "No track loaded".to_string(),
            sample_rate: 48000.0,
            samples: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            in_point: None,
            out_point: None,
            loop_preview: false,
            loop_repeat_count: 2,
            zoom: 1.0,
            view_start: 0.0,
            merge_queue: Vec::new(),
            merge_selected_idx: 0,
            merge_transition: MergeTransition::default(),
            is_modified: false,
            edit_count: 0,
            fade_secs: 1.5,
            timeline_style: prefs.timeline_style,
            waveform_cache: Vec::new(),
            waveform_cache_key: (0, 0, 0, 0),
            bucket_cache: Vec::new(),
            bucket_cache_key: (0, 0, 0, 0),
        }
    }
}

impl EditorState {
    pub fn has_buffer(&self) -> bool {
        !self.samples.is_empty()
    }

    pub fn duration_secs(&self) -> f32 {
        if self.sample_rate <= 0.0 {
            return 0.0;
        }
        self.samples.len() as f32 / self.sample_rate
    }

    pub fn frame_to_secs(&self, frame: usize) -> f32 {
        if self.sample_rate <= 0.0 {
            return 0.0;
        }
        frame as f32 / self.sample_rate
    }

    pub fn visible_ratio_range(&self) -> (f32, f32) {
        let z = self.zoom.clamp(1.0, 32.0);
        let span = (1.0 / z).clamp(0.03125, 1.0);
        let start = self.view_start.clamp(0.0, (1.0 - span).max(0.0));
        let end = (start + span).min(1.0);
        (start, end)
    }

    pub fn load_buffer(
        &mut self,
        source: Option<PathBuf>,
        title: String,
        samples: Vec<[f32; 2]>,
        sample_rate: f32,
    ) {
        self.source_path = source;
        self.track_title = title;
        self.sample_rate = sample_rate.max(8000.0);
        self.samples = samples;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.in_point = None;
        self.out_point = None;
        self.loop_preview = false;
        self.zoom = 1.0;
        self.view_start = 0.0;
        self.is_modified = false;
        self.edit_count = 0;
        self.invalidate_waveform();
    }

    fn invalidate_waveform(&mut self) {
        self.waveform_cache_key = (0, 0, 0, 0);
        self.bucket_cache_key = (0, 0, 0, 0);
    }

    pub fn next_timeline_style(&mut self) -> TimelineVisualStyle {
        self.timeline_style = self.timeline_style.next();
        save_editor_prefs(&EditorPrefs {
            timeline_style: self.timeline_style,
        });
        self.timeline_style
    }

    pub fn prev_timeline_style(&mut self) -> TimelineVisualStyle {
        self.timeline_style = self.timeline_style.prev();
        save_editor_prefs(&EditorPrefs {
            timeline_style: self.timeline_style,
        });
        self.timeline_style
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.samples.clone());
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.samples, prev);
        if self.redo_stack.len() >= MAX_UNDO_STEPS {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(cur);
        self.edit_count = self.edit_count.saturating_sub(1);
        self.is_modified = self.edit_count > 0;
        self.clamp_markers();
        self.invalidate_waveform();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let cur = std::mem::replace(&mut self.samples, next);
        if self.undo_stack.len() >= MAX_UNDO_STEPS {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(cur);
        self.edit_count = self.edit_count.saturating_add(1);
        self.is_modified = true;
        self.clamp_markers();
        self.invalidate_waveform();
        true
    }

    fn clamp_markers(&mut self) {
        let max_frame = self.samples.len();
        if let Some(a) = self.in_point {
            self.in_point = if max_frame == 0 {
                None
            } else {
                Some(a.min(max_frame))
            };
        }
        if let Some(b) = self.out_point {
            self.out_point = if max_frame == 0 {
                None
            } else {
                Some(b.min(max_frame))
            };
        }
        if let (Some(a), Some(b)) = (self.in_point, self.out_point) {
            if a > b {
                self.in_point = Some(b);
                self.out_point = Some(a);
            }
        }
    }

    pub fn set_in_at_frame(&mut self, frame: usize) {
        if self.samples.is_empty() {
            return;
        }
        let clamped = frame.min(self.samples.len());
        self.in_point = Some(clamped);
        if let Some(b) = self.out_point {
            if clamped > b {
                self.out_point = Some(self.samples.len());
            }
        }
    }

    pub fn set_out_at_frame(&mut self, frame: usize) {
        if self.samples.is_empty() {
            return;
        }
        let clamped = frame.min(self.samples.len());
        self.out_point = Some(clamped);
        if let Some(a) = self.in_point {
            if clamped < a {
                self.in_point = Some(0);
            }
        }
    }

    pub fn clear_markers(&mut self) {
        self.in_point = None;
        self.out_point = None;
        self.loop_preview = false;
    }

    /// Returns ordered `(start_frame, end_frame)` if both markers define a non-empty range.
    pub fn selected_range(&self) -> Option<(usize, usize)> {
        if self.samples.is_empty() {
            return None;
        }
        let len = self.samples.len();
        let a = self.in_point.unwrap_or(0).min(len);
        let b = self.out_point.unwrap_or(len).min(len);
        let (s, e) = if a <= b { (a, b) } else { (b, a) };
        if e > s {
            Some((s, e))
        } else {
            None
        }
    }

    pub fn has_explicit_selection(&self) -> bool {
        matches!((self.in_point, self.out_point), (Some(a), Some(b)) if b > a)
            || matches!((self.in_point, self.out_point), (Some(a), None) if a < self.samples.len())
            || matches!((self.in_point, self.out_point), (None, Some(b)) if b > 0)
    }

    pub fn apply_trim(&mut self) -> Result<String, String> {
        let (s, e) = self
            .selected_range()
            .ok_or_else(|| "Set [A] and [B] markers first to trim.".to_string())?;
        if s == 0 && e == self.samples.len() {
            return Err(
                "Selection covers the whole track — move [A] or [B] inward first.".to_string(),
            );
        }
        let next = trim_buffer(&self.samples, s, e, self.sample_rate);
        if next.is_empty() {
            return Err("Trim range is empty.".to_string());
        }
        self.push_undo();
        self.samples = next;
        self.clear_markers();
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
        Ok(format!("Trimmed track to {:.2}s.", self.duration_secs()))
    }

    pub fn apply_cut(&mut self) -> Result<String, String> {
        if !self.has_explicit_selection() {
            return Err("Set [A] and [B] markers first to cut out a section.".to_string());
        }
        let (s, e) = self
            .selected_range()
            .ok_or_else(|| "Invalid cut range.".to_string())?;
        let next = cut_out_region(&self.samples, s, e, 10.0, self.sample_rate);
        if next.is_empty() {
            return Err("Cannot cut the entire track — use Trim or adjust markers.".to_string());
        }
        let removed_secs = self.frame_to_secs(e - s);
        self.push_undo();
        self.samples = next;
        self.clear_markers();
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
        Ok(format!(
            "Cut {:.2}s with 10ms equal-power crossfade (new length: {:.2}s).",
            removed_secs,
            self.duration_secs()
        ))
    }

    pub fn cycle_loop_repeats(&mut self) -> usize {
        self.loop_repeat_count = match self.loop_repeat_count {
            2 => 3,
            3 => 4,
            4 => 6,
            _ => 2,
        };
        self.loop_repeat_count
    }

    pub fn apply_loop_bake(&mut self) -> Result<String, String> {
        if self.samples.is_empty() {
            return Err("Load a track into the Editor first.".to_string());
        }
        let (s, e) = self.selected_range().unwrap_or((0, self.samples.len()));
        let next = loop_region(
            &self.samples,
            s,
            e,
            self.loop_repeat_count,
            8.0,
            self.sample_rate,
        );
        if next.is_empty() {
            return Err("Loop region is empty.".to_string());
        }
        self.push_undo();
        self.samples = next;
        self.clear_markers();
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
        Ok(format!(
            "Looped selection {}x (new length: {:.2}s).",
            self.loop_repeat_count,
            self.duration_secs()
        ))
    }

    pub fn apply_fades(&mut self) -> Result<String, String> {
        if self.samples.is_empty() {
            return Err("Load a track into the Editor first.".to_string());
        }
        self.push_undo();
        apply_fades(
            &mut self.samples,
            self.fade_secs,
            self.fade_secs,
            self.sample_rate,
        );
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
        Ok(format!(
            "Applied {:.1}s smooth cosine fade-in & fade-out.",
            self.fade_secs
        ))
    }

    pub fn apply_normalize(&mut self) -> Result<String, String> {
        if self.samples.is_empty() {
            return Err("Load a track into the Editor first.".to_string());
        }
        self.push_undo();
        normalize_peak(&mut self.samples, -1.0);
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
        Ok("Peak-normalized buffer to -1.0 dBFS.".to_string())
    }

    pub fn zoom_in(&mut self) {
        self.zoom = (self.zoom * 1.5).min(32.0);
        let (_, _) = self.visible_ratio_range();
        let span = 1.0 / self.zoom;
        self.view_start = self.view_start.min((1.0 - span).max(0.0));
        self.invalidate_waveform();
    }

    pub fn zoom_out(&mut self) {
        self.zoom = (self.zoom / 1.5).max(1.0);
        let span = 1.0 / self.zoom;
        self.view_start = self.view_start.min((1.0 - span).max(0.0));
        self.invalidate_waveform();
    }

    pub fn pan(&mut self, delta_fraction: f32) {
        let span = (1.0 / self.zoom.clamp(1.0, 32.0)).clamp(0.03125, 1.0);
        let max_start = (1.0 - span).max(0.0);
        self.view_start = (self.view_start + delta_fraction * span).clamp(0.0, max_start);
        self.invalidate_waveform();
    }

    /// Returns cached peak buckets for the current zoom/pan viewport.
    #[allow(dead_code)]
    pub fn waveform_peaks(&mut self, width: usize) -> &[f32] {
        let (r0, r1) = self.visible_ratio_range();
        let key = (self.samples.len(), width, self.zoom.to_bits(), r0.to_bits());
        if self.waveform_cache_key != key {
            self.waveform_cache = compute_waveform_peaks(&self.samples, width, r0, r1);
            self.waveform_cache_key = key;
        }
        &self.waveform_cache
    }

    /// Returns cached stereo peak/RMS/brightness buckets for the current zoom/pan viewport.
    pub fn waveform_buckets(&mut self, width: usize) -> &[WaveformBucket] {
        let (r0, r1) = self.visible_ratio_range();
        let key = (self.samples.len(), width, self.zoom.to_bits(), r0.to_bits());
        if self.bucket_cache_key != key {
            self.bucket_cache = compute_waveform_buckets(&self.samples, width, r0, r1);
            self.bucket_cache_key = key;
        }
        &self.bucket_cache
    }

    pub fn add_to_merge_queue(&mut self, path: PathBuf, title: String, duration_secs: f32) {
        self.merge_queue.push(MergeEntry {
            path,
            title,
            duration_secs,
        });
        if self.merge_queue.len() == 1 {
            self.merge_selected_idx = 0;
        }
    }

    pub fn remove_selected_merge_entry(&mut self) -> Option<MergeEntry> {
        if self.merge_queue.is_empty() {
            return None;
        }
        let idx = self.merge_selected_idx.min(self.merge_queue.len() - 1);
        let removed = self.merge_queue.remove(idx);
        if self.merge_queue.is_empty() {
            self.merge_selected_idx = 0;
        } else {
            self.merge_selected_idx = self.merge_selected_idx.min(self.merge_queue.len() - 1);
        }
        Some(removed)
    }

    pub fn move_merge_entry(&mut self, delta: isize) {
        let len = self.merge_queue.len();
        if len < 2 {
            return;
        }
        let cur = self.merge_selected_idx.min(len - 1);
        let next = (cur as isize + delta).clamp(0, (len - 1) as isize) as usize;
        if next != cur {
            self.merge_queue.swap(cur, next);
            self.merge_selected_idx = next;
        }
    }

    pub fn cycle_merge_transition(&mut self) {
        self.merge_transition = self.merge_transition.next();
    }

    pub fn estimated_merge_duration(&self) -> f32 {
        if self.merge_queue.is_empty() {
            return 0.0;
        }
        let sum: f32 = self
            .merge_queue
            .iter()
            .map(|e| e.duration_secs.max(0.0))
            .sum();
        let joins = self.merge_queue.len().saturating_sub(1) as f32;
        (sum + joins * self.merge_transition.delta_secs()).max(0.0)
    }

    pub fn replace_with_merged_buffer(
        &mut self,
        merged: Vec<[f32; 2]>,
        title: String,
        sample_rate: f32,
    ) {
        if self.has_buffer() {
            self.push_undo();
        }
        self.samples = merged;
        self.sample_rate = sample_rate.max(8000.0);
        self.track_title = title;
        self.clear_markers();
        self.zoom = 1.0;
        self.view_start = 0.0;
        self.is_modified = true;
        self.edit_count += 1;
        self.invalidate_waveform();
    }
}

pub struct ExportModalState {
    pub is_open: bool,
    pub source: Option<ExportSource>,
    pub source_label: String,
    pub output_dir: PathBuf,
    pub filename: String,
    pub format: ExportFormat,
    pub save_to_exports_dir: bool,
    pub apply_eq: bool,
    pub apply_restoration: bool,
    pub apply_limiter: bool,
    pub preserve_tags: bool,
    /// 0: Filename, 1: Save Folder, 2: Format, 3: EQ, 4: Restoration, 5: Limiter, 6: Tags, 7: Export btn
    pub focused_field: usize,
    pub is_exporting: bool,
    pub progress_msg: String,
    pub rx: Option<Receiver<ExportUpdate>>,
}

impl Default for ExportModalState {
    fn default() -> Self {
        Self {
            is_open: false,
            source: None,
            source_label: String::new(),
            output_dir: PathBuf::new(),
            filename: String::new(),
            format: ExportFormat::Flac24,
            save_to_exports_dir: false,
            apply_eq: true,
            apply_restoration: false,
            apply_limiter: true,
            preserve_tags: true,
            focused_field: 0,
            is_exporting: false,
            progress_msg: String::new(),
            rx: None,
        }
    }
}

fn sanitize_filename_stem(s: &str) -> String {
    let cleaned: String = s
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        "orchestria_export".to_string()
    } else {
        trimmed.to_string()
    }
}

impl ExportModalState {
    pub fn open_for_eq(&mut self, path: PathBuf, default_root: &Path) {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("track")
            .to_string();
        let parent = path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| default_root.to_path_buf());
        self.is_open = true;
        self.source = Some(ExportSource::EqLabTrack(path));
        self.source_label = format!("{} (EQ Lab)", stem);
        self.output_dir = parent;
        self.filename = sanitize_filename_stem(&format!("{} (EQ)", stem));
        self.save_to_exports_dir = false;
        self.apply_eq = true;
        self.apply_restoration = false;
        self.apply_limiter = true;
        self.preserve_tags = true;
        self.focused_field = 0;
        self.is_exporting = false;
        self.progress_msg.clear();
    }

    pub fn open_for_editor(
        &mut self,
        title: &str,
        source_path: Option<&Path>,
        default_root: &Path,
    ) {
        let stem = source_path
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or(title)
            .to_string();
        let parent = source_path
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| default_root.to_path_buf());
        self.is_open = true;
        self.source = Some(ExportSource::EditorBuffer);
        self.source_label = format!("{} (Editor Buffer)", title);
        self.output_dir = parent;
        self.filename = sanitize_filename_stem(&format!("{} (Edited)", stem));
        self.save_to_exports_dir = false;
        self.apply_eq = true;
        self.apply_restoration = false;
        self.apply_limiter = true;
        self.preserve_tags = source_path.is_some();
        self.focused_field = 0;
        self.is_exporting = false;
        self.progress_msg.clear();
    }

    pub fn open_for_album(
        &mut self,
        album_idx: usize,
        album_name: &str,
        album_dir: PathBuf,
        track_count: usize,
    ) {
        self.is_open = true;
        self.source = Some(ExportSource::AlbumBatch(album_idx));
        self.source_label = format!("{} ({} tracks — Batch EQ)", album_name, track_count);
        self.output_dir = album_dir;
        self.filename = sanitize_filename_stem(&format!("{} (EQ)", album_name));
        self.save_to_exports_dir = true;
        self.apply_eq = true;
        self.apply_restoration = false;
        self.apply_limiter = true;
        self.preserve_tags = true;
        self.focused_field = 2;
        self.is_exporting = false;
        self.progress_msg.clear();
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.is_exporting = false;
        self.progress_msg.clear();
    }

    pub fn resolved_output_path(&self, default_root: &Path) -> PathBuf {
        let dir = if self.save_to_exports_dir {
            default_root.join("Orchestria Exports")
        } else {
            self.output_dir.clone()
        };
        let stem = sanitize_filename_stem(&self.filename);
        dir.join(format!("{}.{}", stem, self.format.ext()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_editor_state_trim_cut_loop_undo_redo() {
        let mut ed = EditorState::default();
        let buf: Vec<[f32; 2]> = (0..1000)
            .map(|i| [(i as f32 / 1000.0).min(1.0), 0.2])
            .collect();
        ed.load_buffer(None, "Test".to_string(), buf, 1000.0);

        // Trim [200..700)
        ed.set_in_at_frame(200);
        ed.set_out_at_frame(700);
        assert!(ed.apply_trim().is_ok());
        assert_eq!(ed.samples.len(), 500);
        assert!(ed.is_modified);
        assert_eq!(ed.edit_count, 1);

        // Undo restores 1000 frames
        assert!(ed.undo());
        assert_eq!(ed.samples.len(), 1000);
        assert!(!ed.is_modified);

        // Redo reapplies trim
        assert!(ed.redo());
        assert_eq!(ed.samples.len(), 500);

        // Cut [100..200)
        ed.set_in_at_frame(100);
        ed.set_out_at_frame(200);
        assert!(ed.apply_cut().is_ok());
        assert!(ed.samples.len() < 500);

        // Loop bake 2x
        ed.loop_repeat_count = 2;
        let before = ed.samples.len();
        assert!(ed.apply_loop_bake().is_ok());
        assert!(ed.samples.len() > before);
    }

    #[test]
    fn test_editor_zoom_pan_and_merge_queue() {
        let mut ed = EditorState::default();
        ed.load_buffer(None, "Test".to_string(), vec![[0.5, -0.5]; 2000], 1000.0);
        assert_eq!(ed.waveform_peaks(20).len(), 20);
        ed.zoom_in();
        assert!(ed.zoom > 1.0);
        ed.pan(0.5);
        let (r0, r1) = ed.visible_ratio_range();
        assert!(r0 >= 0.0 && r1 <= 1.0 && r1 > r0);

        ed.add_to_merge_queue(PathBuf::from("a.flac"), "A".into(), 10.0);
        ed.add_to_merge_queue(PathBuf::from("b.flac"), "B".into(), 20.0);
        assert!((ed.estimated_merge_duration() - 28.0).abs() < 0.1); // 2.0s crossfade default
        ed.move_merge_entry(1);
        assert_eq!(ed.merge_queue[1].title, "A");
        ed.cycle_merge_transition();
        assert_eq!(ed.merge_queue.len(), 2);
    }

    #[test]
    fn test_export_modal_resolved_path() {
        let mut m = ExportModalState::default();
        let root = PathBuf::from("/tmp/Music");
        m.open_for_eq(PathBuf::from("/tmp/Music/K1/01 - Song.flac"), &root);
        assert_eq!(
            m.resolved_output_path(&root),
            PathBuf::from("/tmp/Music/K1/01 - Song (EQ).flac")
        );
        m.format = ExportFormat::Mp3_320;
        m.save_to_exports_dir = true;
        assert_eq!(
            m.resolved_output_path(&root),
            PathBuf::from("/tmp/Music/Orchestria Exports/01 - Song (EQ).mp3")
        );
    }
}
