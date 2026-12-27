//! Persistent Downloaded Library index & live `~/Music` scanner.
//!
//! Displays all albums and single tracks downloaded or exported by Orchestria,
//! persisting origin metadata (`Downloaded`, `EqExport`, `EditorExport`) to
//! `~/.config/orchestria/downloads_library.json` while discovering existing files on disk.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use lofty::prelude::*;
use lofty::probe::Probe;
use ratatui::widgets::ListState;
use serde::{Deserialize, Serialize};

use crate::harvest::title_cleaner::clean_title;

const AUDIO_EXTENSIONS: [&str; 9] = [
    "flac", "wav", "mp3", "m4a", "aac", "opus", "ogg", "aiff", "alac",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TrackOrigin {
    #[default]
    Downloaded,
    EqExport,
    EditorExport,
}

impl TrackOrigin {
    pub fn badge(&self) -> &'static str {
        match self {
            TrackOrigin::Downloaded => "",
            TrackOrigin::EqExport => "EQ",
            TrackOrigin::EditorExport => "ED",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            TrackOrigin::Downloaded => "Downloaded",
            TrackOrigin::EqExport => "EQ Lab Export",
            TrackOrigin::EditorExport => "Editor Export",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryTrack {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub format: String,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u8>,
    pub duration_secs: Option<f32>,
    pub size_bytes: u64,
    pub origin: TrackOrigin,
    pub added_epoch: u64,
}

impl LibraryTrack {
    pub fn filename(&self) -> String {
        self.path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("track")
            .to_string()
    }

    pub fn formatted_duration(&self) -> String {
        match self.duration_secs {
            Some(sec) if sec > 0.0 => {
                let s = sec.round() as u64;
                format!("{:02}:{:02}", s / 60, s % 60)
            }
            _ => "--:--".to_string(),
        }
    }

    pub fn formatted_size(&self) -> String {
        let mb = self.size_bytes as f64 / (1024.0 * 1024.0);
        if mb >= 1024.0 {
            format!("{:.2} GB", mb / 1024.0)
        } else {
            format!("{:.1} MB", mb)
        }
    }
}

#[derive(Debug, Clone)]
pub struct LibraryAlbum {
    pub dir_path: PathBuf,
    pub name: String,
    pub artist: String,
    pub tracks: Vec<LibraryTrack>,
    pub has_cover_art: bool,
    pub expanded: bool,
}

impl LibraryAlbum {
    pub fn primary_format(&self) -> String {
        self.tracks
            .first()
            .map(|t| {
                if let Some(bd) = t.bit_depth {
                    format!("{} {}-bit", t.format, bd)
                } else {
                    t.format.clone()
                }
            })
            .unwrap_or_else(|| "Audio".to_string())
    }

    pub fn total_size_bytes(&self) -> u64 {
        self.tracks.iter().map(|t| t.size_bytes).sum()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LibraryRow {
    AlbumHeader(usize),
    AlbumTrack(usize, usize),
    SingleTrack(usize),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedLibraryIndex {
    origins: HashMap<String, TrackOrigin>,
    added_epochs: HashMap<String, u64>,
}

pub struct LibraryState {
    pub albums: Vec<LibraryAlbum>,
    pub singles: Vec<LibraryTrack>,
    pub filter_text: String,
    pub is_filtering: bool,
    pub selected_row: usize,
    pub list_state: ListState,
    pub root_dir: Option<PathBuf>,
    pub origin_map: HashMap<PathBuf, TrackOrigin>,
    pub added_map: HashMap<PathBuf, u64>,
    pub pending_delete_path: Option<PathBuf>,
    pub last_scan_epoch: u64,
}

impl Default for LibraryState {
    fn default() -> Self {
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        let (origin_map, added_map) = load_persisted_index();
        Self {
            albums: Vec::new(),
            singles: Vec::new(),
            filter_text: String::new(),
            is_filtering: false,
            selected_row: 0,
            list_state,
            root_dir: None,
            origin_map,
            added_map,
            pending_delete_path: None,
            last_scan_epoch: 0,
        }
    }
}

fn index_file_path() -> PathBuf {
    #[cfg(test)]
    {
        return std::env::temp_dir().join(format!(
            "orchestria_test_downloads_lib_{}_{:?}.json",
            std::process::id(),
            std::thread::current().id()
        ));
    }
    #[cfg(not(test))]
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home)
            .join(".config")
            .join("orchestria")
            .join("downloads_library.json")
    } else if let Ok(profile) = std::env::var("USERPROFILE") {
        PathBuf::from(profile)
            .join(".config")
            .join("orchestria")
            .join("downloads_library.json")
    } else {
        PathBuf::from(".config/orchestria/downloads_library.json")
    }
}

fn load_persisted_index() -> (HashMap<PathBuf, TrackOrigin>, HashMap<PathBuf, u64>) {
    let p = index_file_path();
    let Ok(raw) = std::fs::read_to_string(&p) else {
        return (HashMap::new(), HashMap::new());
    };
    let Ok(parsed) = serde_json::from_str::<PersistedLibraryIndex>(&raw) else {
        return (HashMap::new(), HashMap::new());
    };
    let origins = parsed
        .origins
        .into_iter()
        .map(|(k, v)| (PathBuf::from(k), v))
        .collect();
    let added = parsed
        .added_epochs
        .into_iter()
        .map(|(k, v)| (PathBuf::from(k), v))
        .collect();
    (origins, added)
}

fn now_epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

pub fn is_audio_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    AUDIO_EXTENSIONS.contains(&ext.as_str())
}

fn is_image_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_lowercase())
            .as_deref(),
        Some("jpg") | Some("jpeg") | Some("png") | Some("webp")
    )
}

/// Infers `TrackOrigin` from filename markers if not explicitly recorded.
fn infer_origin_from_name(path: &Path) -> TrackOrigin {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    if stem.contains("(eq)") || stem.contains("_eq") || stem.contains("lossless_restored") {
        TrackOrigin::EqExport
    } else if stem.contains("(edited)")
        || stem.contains("(looped")
        || stem.contains("(merged)")
        || stem.contains("_edited")
    {
        TrackOrigin::EditorExport
    } else {
        TrackOrigin::Downloaded
    }
}

/// Builds a `LibraryTrack` using fast header-only `lofty` metadata reading (no PCM decode).
pub fn inspect_audio_track(
    path: &Path,
    origin_override: Option<TrackOrigin>,
    added_epoch: u64,
) -> LibraryTrack {
    let size_bytes = path.metadata().map(|m| m.len()).unwrap_or(0);
    let format = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("AUDIO")
        .to_uppercase();

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown Track");
    let cleaned = clean_title(stem);
    let mut title = cleaned.title;
    let mut artist = cleaned
        .artist
        .unwrap_or_else(|| "Unknown Artist".to_string());
    let mut album: Option<String> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bit_depth: Option<u8> = None;
    let mut duration_secs: Option<f32> = None;

    if let Ok(probe) = Probe::open(path) {
        if let Ok(tagged) = probe.read() {
            let props = tagged.properties();
            let d = props.duration().as_secs_f32();
            if d > 0.0 {
                duration_secs = Some(d);
            }
            sample_rate = props.sample_rate();
            bit_depth = props.bit_depth();

            if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
                if let Some(t) = tag.title().filter(|s| !s.trim().is_empty()) {
                    title = t.to_string();
                }
                if let Some(a) = tag.artist().filter(|s| !s.trim().is_empty()) {
                    artist = a.to_string();
                }
                if let Some(alb) = tag.album().filter(|s| !s.trim().is_empty()) {
                    album = Some(alb.to_string());
                }
            }
        }
    }

    let origin = origin_override.unwrap_or_else(|| infer_origin_from_name(path));

    LibraryTrack {
        path: path.to_path_buf(),
        title,
        artist,
        album,
        format,
        sample_rate,
        bit_depth,
        duration_secs,
        size_bytes,
        origin,
        added_epoch,
    }
}

fn collect_audio_and_art(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    audio_out: &mut Vec<PathBuf>,
    has_art: &mut bool,
) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') {
            continue;
        }
        if p.is_file() {
            if is_audio_file(&p) {
                audio_out.push(p);
            } else if is_image_file(&p) {
                *has_art = true;
            }
        } else if p.is_dir() && depth < max_depth {
            collect_audio_and_art(&p, depth + 1, max_depth, audio_out, has_art);
        }
    }
}

impl LibraryState {
    pub fn persist_index(&self) {
        let data = PersistedLibraryIndex {
            origins: self
                .origin_map
                .iter()
                .map(|(k, v)| (k.to_string_lossy().to_string(), *v))
                .collect(),
            added_epochs: self
                .added_map
                .iter()
                .map(|(k, v)| (k.to_string_lossy().to_string(), *v))
                .collect(),
        };
        let p = index_file_path();
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(&data) {
            let _ = std::fs::write(p, json);
        }
    }

    /// Scans `root` (typically `~/Music`) and populates `albums` and `singles`.
    /// Preserves album expanded/collapsed states and persisted origin badges.
    pub fn scan_directory(&mut self, root: &Path) {
        self.root_dir = Some(root.to_path_buf());
        let expanded_prev: HashSet<PathBuf> = self
            .albums
            .iter()
            .filter(|a| a.expanded)
            .map(|a| a.dir_path.clone())
            .collect();

        let mut new_albums: Vec<LibraryAlbum> = Vec::new();
        let mut new_singles: Vec<LibraryTrack> = Vec::new();
        let epoch = now_epoch();

        if let Ok(entries) = std::fs::read_dir(root) {
            let mut dirs = Vec::new();
            let mut top_files = Vec::new();
            for entry in entries.flatten() {
                let p = entry.path();
                let name = entry.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                if p.is_dir() {
                    dirs.push(p);
                } else if is_audio_file(&p) {
                    top_files.push(p);
                }
            }

            top_files.sort();
            for p in top_files {
                let origin = self.origin_map.get(&p).copied();
                let added = self.added_map.get(&p).copied().unwrap_or(epoch);
                new_singles.push(inspect_audio_track(&p, origin, added));
            }

            dirs.sort_by(|a, b| {
                a.file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_lowercase()
                    .cmp(
                        &b.file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_lowercase(),
                    )
            });
            for dir in dirs {
                let mut audio_files = Vec::new();
                let mut has_cover_art = false;
                collect_audio_and_art(&dir, 0, 2, &mut audio_files, &mut has_cover_art);
                if audio_files.is_empty() {
                    continue;
                }
                audio_files.sort();

                let tracks: Vec<LibraryTrack> = audio_files
                    .into_iter()
                    .map(|p| {
                        let origin = self.origin_map.get(&p).copied();
                        let added = self.added_map.get(&p).copied().unwrap_or(epoch);
                        inspect_audio_track(&p, origin, added)
                    })
                    .collect();

                let dir_name = dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Album")
                    .to_string();

                let artist = {
                    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
                    for t in &tracks {
                        if t.artist != "Unknown Artist" {
                            *counts.entry(t.artist.as_str()).or_insert(0) += 1;
                        }
                    }
                    counts
                        .into_iter()
                        .max_by_key(|(_, c)| *c)
                        .map(|(a, _)| a.to_string())
                        .unwrap_or_else(|| "Various Artists".to_string())
                };

                // Keep albums collapsed by default unless previously expanded or there is only 1 album.
                let expanded = expanded_prev.contains(&dir)
                    || (expanded_prev.is_empty() && new_albums.is_empty());

                new_albums.push(LibraryAlbum {
                    dir_path: dir,
                    name: dir_name,
                    artist,
                    tracks,
                    has_cover_art,
                    expanded,
                });
            }
        }

        // Default: keep all albums sorted alphabetically (case-insensitive)
        new_albums.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
        new_singles.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));

        self.albums = new_albums;
        self.singles = new_singles;
        self.last_scan_epoch = epoch;
        self.clamp_selection();
    }

    pub fn refresh(&mut self) {
        if let Some(root) = self.root_dir.clone() {
            self.scan_directory(&root);
        }
    }

    /// Registers a newly downloaded or exported file with its origin badge and refreshes if scanned.
    pub fn register_file(&mut self, path: &Path, origin: TrackOrigin) {
        self.origin_map.insert(path.to_path_buf(), origin);
        self.added_map.insert(path.to_path_buf(), now_epoch());
        self.persist_index();
        if let Some(root) = self.root_dir.clone() {
            self.scan_directory(&root);
        } else if is_audio_file(path) {
            let track = inspect_audio_track(path, Some(origin), now_epoch());
            if !self.singles.iter().any(|t| t.path == path) {
                self.singles.push(track);
            }
        }
    }

    pub fn register_album_dir(&mut self, dir: &Path) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            let epoch = now_epoch();
            for entry in entries.flatten() {
                let p = entry.path();
                if is_audio_file(&p) {
                    self.origin_map
                        .entry(p.clone())
                        .or_insert(TrackOrigin::Downloaded);
                    self.added_map.entry(p).or_insert(epoch);
                }
            }
            self.persist_index();
        }
        if let Some(root) = self.root_dir.clone() {
            self.scan_directory(&root);
        }
    }

    pub fn total_track_count(&self) -> usize {
        self.albums.iter().map(|a| a.tracks.len()).sum::<usize>() + self.singles.len()
    }

    /// Returns flattened visible rows applying live search filter and album expand state.
    pub fn visible_rows(&self) -> Vec<LibraryRow> {
        let q = self.filter_text.trim().to_lowercase();
        let mut rows = Vec::new();

        for (ai, album) in self.albums.iter().enumerate() {
            if q.is_empty() {
                rows.push(LibraryRow::AlbumHeader(ai));
                if album.expanded {
                    for ti in 0..album.tracks.len() {
                        rows.push(LibraryRow::AlbumTrack(ai, ti));
                    }
                }
            } else {
                let album_matches = album.name.to_lowercase().contains(&q)
                    || album.artist.to_lowercase().contains(&q);
                let matching_tracks: Vec<usize> = album
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        t.title.to_lowercase().contains(&q)
                            || t.artist.to_lowercase().contains(&q)
                            || t.filename().to_lowercase().contains(&q)
                    })
                    .map(|(idx, _)| idx)
                    .collect();

                if album_matches || !matching_tracks.is_empty() {
                    rows.push(LibraryRow::AlbumHeader(ai));
                    if album_matches {
                        for ti in 0..album.tracks.len() {
                            rows.push(LibraryRow::AlbumTrack(ai, ti));
                        }
                    } else {
                        for ti in matching_tracks {
                            rows.push(LibraryRow::AlbumTrack(ai, ti));
                        }
                    }
                }
            }
        }

        for (si, track) in self.singles.iter().enumerate() {
            let matches = q.is_empty()
                || track.title.to_lowercase().contains(&q)
                || track.artist.to_lowercase().contains(&q)
                || track.filename().to_lowercase().contains(&q);
            if matches {
                rows.push(LibraryRow::SingleTrack(si));
            }
        }

        rows
    }

    pub fn clamp_selection(&mut self) {
        let len = self.visible_rows().len();
        if len == 0 {
            self.selected_row = 0;
            self.list_state.select(None);
        } else {
            self.selected_row = self.selected_row.min(len - 1);
            self.list_state.select(Some(self.selected_row));
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        let len = self.visible_rows().len();
        if len == 0 {
            self.selected_row = 0;
            self.list_state.select(None);
            return;
        }
        let next =
            (self.selected_row as isize + delta).clamp(0, len.saturating_sub(1) as isize) as usize;
        self.selected_row = next;
        self.list_state.select(Some(next));
        self.pending_delete_path = None;
    }

    pub fn selected_row_item(&self) -> Option<LibraryRow> {
        self.visible_rows().get(self.selected_row).copied()
    }

    pub fn track_for_row(&self, row: LibraryRow) -> Option<&LibraryTrack> {
        match row {
            LibraryRow::AlbumHeader(_) => None,
            LibraryRow::AlbumTrack(ai, ti) => self.albums.get(ai)?.tracks.get(ti),
            LibraryRow::SingleTrack(si) => self.singles.get(si),
        }
    }

    pub fn selected_track(&self) -> Option<&LibraryTrack> {
        self.selected_row_item().and_then(|r| self.track_for_row(r))
    }

    pub fn selected_track_path(&self) -> Option<PathBuf> {
        self.selected_track().map(|t| t.path.clone())
    }

    pub fn selected_album_idx(&self) -> Option<usize> {
        match self.selected_row_item()? {
            LibraryRow::AlbumHeader(ai) | LibraryRow::AlbumTrack(ai, _) => Some(ai),
            LibraryRow::SingleTrack(_) => None,
        }
    }

    pub fn toggle_expand_album(&mut self, album_idx: usize) -> bool {
        if let Some(album) = self.albums.get_mut(album_idx) {
            album.expanded = !album.expanded;
            let state = album.expanded;
            self.clamp_selection();
            return state;
        }
        false
    }

    pub fn find_album_track_context(&self, path: &Path) -> Option<(usize, usize)> {
        for (ai, album) in self.albums.iter().enumerate() {
            if let Some(ti) = album.tracks.iter().position(|t| t.path == path) {
                return Some((ai, ti));
            }
        }
        None
    }

    /// Two-step safe delete: first call arms confirmation, second call on same path deletes.
    pub fn request_or_confirm_delete(&mut self, path: &Path) -> Result<Option<String>, String> {
        if self.pending_delete_path.as_deref() == Some(path) {
            self.pending_delete_path = None;
            if !path.exists() {
                return Err("File no longer exists on disk.".to_string());
            }
            std::fs::remove_file(path).map_err(|e| format!("Failed to delete file: {}", e))?;
            self.origin_map.remove(path);
            self.added_map.remove(path);
            self.persist_index();
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("track")
                .to_string();
            self.refresh();
            Ok(Some(format!("Deleted '{}' from disk.", name)))
        } else {
            self.pending_delete_path = Some(path.to_path_buf());
            Ok(None)
        }
    }

    pub fn cancel_pending_delete(&mut self) {
        self.pending_delete_path = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "orchestria_lib_test_{}_{}_{}",
            label,
            std::process::id(),
            now_epoch()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn test_library_scan_albums_singles_and_filter() {
        let root = make_temp_dir("scan");
        let album_dir = root.join("K1 (2025)");
        std::fs::create_dir_all(&album_dir).unwrap();
        std::fs::write(album_dir.join("01 - Intro.flac"), b"fake").unwrap();
        std::fs::write(album_dir.join("02 - Neon Drift.flac"), b"fake").unwrap();
        std::fs::write(album_dir.join("cover.jpg"), b"img").unwrap();
        std::fs::write(root.join("Nujabes - Aruarian Dance.mp3"), b"fake").unwrap();
        std::fs::write(root.join("Nujabes - Aruarian Dance (EQ).flac"), b"fake").unwrap();
        std::fs::write(root.join("notes.txt"), b"ignore").unwrap();

        let mut lib = LibraryState::default();
        lib.scan_directory(&root);

        assert_eq!(lib.albums.len(), 1);
        assert_eq!(lib.albums[0].name, "K1 (2025)");
        assert!(lib.albums[0].has_cover_art);
        assert_eq!(lib.albums[0].tracks.len(), 2);
        assert_eq!(lib.singles.len(), 2);
        assert!(lib
            .singles
            .iter()
            .any(|t| t.origin == TrackOrigin::EqExport));

        // Album starts expanded (since it's the first/only album)
        assert_eq!(lib.visible_rows().len(), 1 + 2 + 2);

        // Collapse hides album tracks
        lib.toggle_expand_album(0);
        assert_eq!(lib.visible_rows().len(), 1 + 2);

        // Filter matches inside collapsed album
        lib.filter_text = "neon".to_string();
        let rows = lib.visible_rows();
        assert_eq!(rows.len(), 2); // Header + matching track
        assert_eq!(rows[0], LibraryRow::AlbumHeader(0));
        assert_eq!(rows[1], LibraryRow::AlbumTrack(0, 1));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn test_library_two_step_delete() {
        let root = make_temp_dir("del");
        let file = root.join("Song.flac");
        std::fs::write(&file, b"audio").unwrap();

        let mut lib = LibraryState::default();
        lib.scan_directory(&root);
        assert_eq!(lib.singles.len(), 1);

        // First call only arms confirmation
        assert_eq!(lib.request_or_confirm_delete(&file).unwrap(), None);
        assert!(file.exists());

        // Second call removes file
        let msg = lib.request_or_confirm_delete(&file).unwrap();
        assert!(msg.is_some());
        assert!(!file.exists());
        assert!(lib.singles.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }
}
