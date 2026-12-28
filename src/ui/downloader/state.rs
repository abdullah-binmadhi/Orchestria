//! `DownloaderState` definition, queue/picker accessors, filtering, and hitbox queries.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use ratatui::widgets::ListState;
use tokio::sync::mpsc::{channel, Receiver, Sender};

use crate::harvest::nicotine::NicotineCandidate;
use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::harvest::title_cleaner::clean_title;

use super::editor::{EditorState, ExportModalState, ExportSource, ExportUpdate};
use super::library::{is_audio_file, LibraryState, TrackOrigin};
use super::types::{
    AcquisitionPolicy, AlbumReleaseCluster, AlbumSortMode, DeepSearchUpdate, DownloadJob,
    DownloaderHitboxes, DownloaderTab, JobPhase, Mp3Quality, SearchTargetEngine,
};

/// Interactive lossless swarm candidate & full-album picker overlay state.
pub struct LosslessPickerState {
    pub is_open: bool,
    pub candidates: Vec<NicotineCandidate>,
    pub all_peer_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub selected_idx: usize,
    pub list_state: ListState,
    pub filter_text: String,
    pub is_filtering: bool,
    pub show_manual_entry_modal: bool,
    pub manual_entry_artist: String,
    pub manual_entry_album: String,
    pub manual_entry_track: String,
    pub manual_entry_focused_field: usize,
    pub download_entire_album: bool,
    pub album_sort_mode: AlbumSortMode,
    pub bypass_fake_warning: bool,
    pub target_artist: String,
    pub target_title: String,
    pub pending_job_id: Option<usize>,
    pub deep_search_swarm_count: usize,
    pub show_swarm_dropdown: bool,
    pub deep_search_running: bool,
    pub deep_search_progress: String,
    pub deep_search_added_total: usize,
    pub deep_search_gen: u64,
    pub deep_search_cancel: Option<Arc<AtomicBool>>,
    pub deep_search_rx: Option<std::sync::mpsc::Receiver<DeepSearchUpdate>>,
}

impl Default for LosslessPickerState {
    fn default() -> Self {
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        Self {
            is_open: false,
            candidates: Vec::new(),
            all_peer_files: Vec::new(),
            selected_idx: 0,
            list_state,
            filter_text: String::new(),
            is_filtering: false,
            show_manual_entry_modal: false,
            manual_entry_artist: String::new(),
            manual_entry_album: String::new(),
            manual_entry_track: String::new(),
            manual_entry_focused_field: 0,
            download_entire_album: false,
            album_sort_mode: AlbumSortMode::default(),
            bypass_fake_warning: false,
            target_artist: String::new(),
            target_title: String::new(),
            pending_job_id: None,
            deep_search_swarm_count: 3,
            show_swarm_dropdown: false,
            deep_search_running: false,
            deep_search_progress: String::new(),
            deep_search_added_total: 0,
            deep_search_gen: 0,
            deep_search_cancel: None,
            deep_search_rx: None,
        }
    }
}

impl LosslessPickerState {
    /// Cancels any active deep swarm search and drops its channel/token.
    /// Returns `true` if a running deep search was stopped.
    pub fn stop_deep_search(&mut self) -> bool {
        self.deep_search_gen = self.deep_search_gen.wrapping_add(1);
        if let Some(ref flag) = self.deep_search_cancel {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let was_running = self.deep_search_running;
        if was_running {
            self.deep_search_running = false;
            self.deep_search_progress.clear();
        }
        self.deep_search_cancel = None;
        self.deep_search_rx = None;
        was_running
    }

    /// Closes the picker and clears all transient modal/filter/dropdown flags.
    pub fn close(&mut self) {
        self.stop_deep_search();
        self.is_open = false;
        self.is_filtering = false;
        self.show_manual_entry_modal = false;
        self.show_swarm_dropdown = false;
        self.bypass_fake_warning = false;
    }

    /// Closes the picker and wipes all candidate lists, filters, and pending job IDs.
    pub fn clear_stale_data(&mut self) {
        self.close();
        self.candidates.clear();
        self.all_peer_files.clear();
        self.filter_text.clear();
        self.pending_job_id = None;
        self.selected_idx = 0;
        self.list_state.select(Some(0));
    }
}

/// Unified Search & Download modal fields.
pub struct AdvancedSearchState {
    pub is_open: bool,
    pub artist: String,
    pub track: String,
    pub album: String,
    pub target_engine: SearchTargetEngine,
    pub focused_field: usize,
}

impl Default for AdvancedSearchState {
    fn default() -> Self {
        Self {
            is_open: false,
            artist: String::new(),
            track: String::new(),
            album: String::new(),
            target_engine: AcquisitionPolicy::LosslessOnly,
            focused_field: 0,
        }
    }
}

impl AdvancedSearchState {
    pub fn close(&mut self) {
        self.is_open = false;
        self.focused_field = 0;
    }
}

/// Dynamic seed-availability expansion modal state.
pub struct SeedExpansionState {
    pub target_seeds: usize,
    pub search_duration_secs: u64,
    pub duration_secs: u64,
    pub editing_time: bool,
    pub time_input: String,
    pub is_open: bool,
    pub found_count: usize,
    pub search_id: Option<String>,
    pub query: String,
    pub candidates: Vec<NicotineCandidate>,
    pub all_files: Vec<crate::harvest::slskd::SlskdFileResult>,
    pub job_id: Option<usize>,
}

impl Default for SeedExpansionState {
    fn default() -> Self {
        Self {
            target_seeds: 20,
            search_duration_secs: 30,
            duration_secs: 30,
            editing_time: false,
            time_input: "30".to_string(),
            is_open: false,
            found_count: 0,
            search_id: None,
            query: String::new(),
            candidates: Vec::new(),
            all_files: Vec::new(),
            job_id: None,
        }
    }
}

impl SeedExpansionState {
    pub fn close_and_clear(&mut self) {
        self.is_open = false;
        self.editing_time = false;
        self.search_id = None;
        self.candidates.clear();
        self.all_files.clear();
        self.job_id = None;
        self.found_count = 0;
    }
}

/// Dedicated 10-band EQ audition state inside the Downloader workspace.
pub struct DownloadEqState {
    pub selected_band: usize,
    pub band_gains: [f32; 10],
    pub hpf_30hz: bool,
    pub air_boost: bool,
    pub bypass: bool,
}

impl Default for DownloadEqState {
    fn default() -> Self {
        Self {
            selected_band: 5,
            band_gains: [0.0; 10],
            hpf_30hz: false,
            air_boost: false,
            bypass: false,
        }
    }
}

/// Download queue rows, selection state, monotonic ID counter, and tombstones.
pub struct BatchQueueState {
    pub jobs: Vec<DownloadJob>,
    pub selected_idx: usize,
    pub list_state: ListState,
    pub next_job_id: usize,
    pub deleted_job_ids: std::collections::HashSet<usize>,
}

impl Default for BatchQueueState {
    fn default() -> Self {
        let mut list_state = ListState::default();
        list_state.select(Some(0));
        Self {
            jobs: Vec::new(),
            selected_idx: 0,
            list_state,
            next_job_id: 1,
            deleted_job_ids: std::collections::HashSet::new(),
        }
    }
}

/// Completion message produced off-thread for whole-buffer editing / track merging.
pub(super) enum EditorPrepUpdate {
    LoadedTrack {
        path: std::path::PathBuf,
        title: String,
        samples: Vec<[f32; 2]>,
        sample_rate: f32,
    },
    MergedTracks {
        title: String,
        samples: Vec<[f32; 2]>,
        sample_rate: f32,
        track_count: usize,
        transition_label: String,
    },
    Failed(String),
}

pub struct DownloaderState {
    pub active_tab: DownloaderTab,
    pub input_text: String,
    pub selected_quality: Mp3Quality,
    pub selected_policy: AcquisitionPolicy,
    pub queue: BatchQueueState,
    pub focused_field: usize, // 0: Input, 1: Quality, 2: Policy, 3: Lyrics, 4: Convert
    pub is_editing_url: bool,
    pub download_lyrics: bool,
    pub active_soulseek_user: Option<String>,
    pub status_message: String,
    pub picker: LosslessPickerState,
    // Interactive Soulseek Query Override Modal State
    pub show_query_override_modal: bool,
    pub query_override_input: String,
    pub query_override_job_id: Option<usize>,
    pub eq: DownloadEqState,
    pub seed_expansion: SeedExpansionState,
    pub adv_search: AdvancedSearchState,
    pub library: LibraryState,
    pub editor: EditorState,
    pub export_modal: ExportModalState,
    pub active_lab_track: Option<std::path::PathBuf>,
    pub active_album_context: Option<(usize, usize)>,
    pub player: std::sync::Arc<crate::dsp::TrackPlayer>,
    pub live_spectrum: [f32; 32],
    pub hitboxes: DownloaderHitboxes,
    pub(super) editor_prep_rx: Option<std::sync::mpsc::Receiver<EditorPrepUpdate>>,
    pub(super) tx: Sender<(usize, JobPhase, f32, String, String, Option<String>)>,
    pub(super) rx: Receiver<(usize, JobPhase, f32, String, String, Option<String>)>,
}

impl DownloaderState {
    pub fn new() -> Self {
        let (tx, rx) = channel(64);
        let active_soulseek_user = crate::harvest::slskd::SlskdClient::detect_configured_username()
            .or_else(|| {
                crate::harvest::nicotine::NicotineConfig::detect_local().map(|c| c.username)
            });

        #[cfg_attr(test, allow(unused_mut))]
        let mut library = LibraryState::default();
        #[cfg(not(test))]
        library.scan_directory(&Self::downloads_directory());

        Self {
            active_tab: DownloaderTab::Queue,
            input_text: String::new(),
            selected_quality: Mp3Quality::Mp3_320k, // Default to MP3 320k per user request
            selected_policy: AcquisitionPolicy::StandardMp3,
            queue: BatchQueueState::default(),
            focused_field: 0,
            is_editing_url: false,
            download_lyrics: true,
            active_soulseek_user,
            status_message: "Ready · Click [ + Search & Download ] or press S to add music."
                .to_string(),
            picker: LosslessPickerState::default(),
            show_query_override_modal: false,
            query_override_input: String::new(),
            query_override_job_id: None,
            eq: DownloadEqState::default(),
            seed_expansion: SeedExpansionState::default(),
            adv_search: AdvancedSearchState::default(),
            library,
            editor: EditorState::default(),
            export_modal: ExportModalState::default(),
            active_lab_track: None,
            active_album_context: None,
            player: std::sync::Arc::new(crate::dsp::TrackPlayer::default()),
            live_spectrum: [0.0; 32],
            hitboxes: DownloaderHitboxes::default(),
            editor_prep_rx: None,
            tx,
            rx,
        }
    }

    /// Returns true if the downloader is actively capturing text input or has
    /// an interactive modal overlay open that must take exclusive precedence over global hotkeys.
    pub fn is_capturing_input(&self) -> bool {
        self.is_editing_url
            || self.picker.is_open
            || self.picker.show_manual_entry_modal
            || self.show_query_override_modal
            || self.seed_expansion.is_open
            || self.adv_search.is_open
            || self.export_modal.is_open
            || self.library.is_filtering
    }

    /// Deletes the currently selected search or download job from the queue.
    pub fn delete_selected_job(&mut self) {
        if self.queue.jobs.is_empty() {
            self.status_message = "No search or download jobs in queue to delete.".to_string();
            return;
        }

        let idx = self.queue.selected_idx.min(self.queue.jobs.len() - 1);
        let removed = self.queue.jobs.remove(idx);
        self.queue.deleted_job_ids.insert(removed.id);

        // If the deleted job was currently awaiting selection or seed expansion, dismiss the modal
        if self.picker.pending_job_id == Some(removed.id) {
            self.picker.clear_stale_data();
            self.picker.list_state.select(None);
        }
        if self.seed_expansion.job_id == Some(removed.id) {
            self.seed_expansion.close_and_clear();
        }
        if self.query_override_job_id == Some(removed.id) {
            self.show_query_override_modal = false;
            self.query_override_job_id = None;
        }

        // Adjust selected index
        if self.queue.jobs.is_empty() {
            self.queue.selected_idx = 0;
            self.queue.list_state.select(None);
        } else {
            self.queue.selected_idx = self.queue.selected_idx.min(self.queue.jobs.len() - 1);
            self.queue.list_state.select(Some(self.queue.selected_idx));
        }

        self.status_message = format!("Deleted job #{}: {}", removed.id, removed.display_name);
    }

    /// Locates the downloaded audio file associated with a job.
    pub fn find_audio_for_job(&self, job: &DownloadJob) -> Option<std::path::PathBuf> {
        if let Some(ref p) = job.output_path {
            if p.exists() {
                return Some(p.clone());
            }
        }
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let music_dir = std::path::PathBuf::from(home).join("Music");
        let clean_name = job.display_name.trim_start_matches("[ALBUM] ").trim();
        let is_url = job.display_name.starts_with("http://")
            || job.display_name.starts_with("https://")
            || job.source.starts_with("http://")
            || job.source.starts_with("https://");

        // If job originated from a YouTube URL, extract the video ID (e.g. ?v=... or youtu.be/...)
        let video_id_opt = if job.source.contains("watch?v=") {
            job.source
                .split("watch?v=")
                .nth(1)
                .and_then(|v| v.split('&').next())
                .filter(|id| !id.is_empty())
        } else if job.source.contains("youtu.be/") {
            job.source
                .split("youtu.be/")
                .nth(1)
                .and_then(|v| v.split('?').next())
                .filter(|id| !id.is_empty())
        } else {
            None
        };

        // 1. Check top-level Music dir
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() {
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                    if matches!(ext, "mp3" | "flac" | "m4a" | "wav" | "aac" | "opus") {
                        if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                            if let Some(vid) = video_id_opt {
                                if file_name.contains(vid) {
                                    return Some(p);
                                }
                            }
                            if !is_url {
                                if file_name
                                    .to_lowercase()
                                    .contains(&clean_name.to_lowercase())
                                    || clean_name
                                        .to_lowercase()
                                        .contains(&file_name.to_lowercase())
                                {
                                    return Some(p);
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2. Search subdirectories inside Music dir (and resolve album folders like `[ALBUM] K1 (2025)`)
        if let Ok(entries) = std::fs::read_dir(&music_dir) {
            let clean_lower = clean_name.to_lowercase();
            for entry in entries.flatten() {
                let sub_dir = entry.path();
                if sub_dir.is_dir() {
                    let dir_matches = !is_url
                        && sub_dir
                            .file_name()
                            .and_then(|s| s.to_str())
                            .map(|n| {
                                let nl = n.to_lowercase();
                                nl == clean_lower
                                    || (nl.len() >= 2
                                        && clean_lower.len() >= 2
                                        && (nl.contains(&clean_lower) || clean_lower.contains(&nl)))
                            })
                            .unwrap_or(false);
                    if let Ok(sub_entries) = std::fs::read_dir(&sub_dir) {
                        let mut sub_files: Vec<std::path::PathBuf> =
                            sub_entries.flatten().map(|e| e.path()).collect();
                        sub_files.sort();
                        for p in sub_files {
                            if is_audio_file(&p) {
                                if dir_matches {
                                    return Some(p);
                                }
                                if let Some(file_name) = p.file_name().and_then(|s| s.to_str()) {
                                    if let Some(vid) = video_id_opt {
                                        if file_name.contains(vid) {
                                            return Some(p);
                                        }
                                    }
                                    if !is_url {
                                        if file_name.to_lowercase().contains(&clean_lower)
                                            || clean_lower.contains(&file_name.to_lowercase())
                                        {
                                            return Some(p);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // 2b. Check spectral verdict for `"Album saved to <dir>"`
        if let Some(ref v) = job.spectral_verdict {
            if let Some(after) = v.strip_prefix("Album saved to ") {
                let dir_str = after.split(" (").next().unwrap_or(after).trim();
                let dir_path = std::path::PathBuf::from(dir_str);
                if dir_path.is_dir() {
                    if let Ok(entries) = std::fs::read_dir(&dir_path) {
                        let mut files: Vec<std::path::PathBuf> = entries
                            .flatten()
                            .map(|e| e.path())
                            .filter(|p| is_audio_file(p))
                            .collect();
                        files.sort();
                        if let Some(first) = files.into_iter().next() {
                            return Some(first);
                        }
                    }
                }
            }
        }

        // 3. Fallback: check if source is an existing file path
        let source_path = std::path::PathBuf::from(&job.source);
        if source_path.exists() && source_path.is_file() {
            return Some(source_path);
        }

        // 4. Fallback for URL-based jobs: scan newest audio file in ~/Music/
        if is_url {
            let mut recent_files: Vec<(std::time::SystemTime, std::path::PathBuf)> = Vec::new();
            if let Ok(entries) = std::fs::read_dir(&music_dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.is_file() {
                        let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
                        if matches!(ext, "flac" | "wav" | "mp3" | "m4a" | "aac" | "opus") {
                            if let Ok(meta) = p.metadata() {
                                if let Ok(mtime) = meta.modified() {
                                    recent_files.push((mtime, p));
                                }
                            }
                        }
                    }
                }
            }
            recent_files.sort_by(|a, b| b.0.cmp(&a.0));
            if let Some((_, newest_path)) = recent_files.first() {
                return Some(newest_path.clone());
            }
        }

        None
    }

    /// Loads the currently selected track from the Queue into the Audio Player in paused state (Option A).
    pub fn load_selected_track_into_player(&mut self) {
        if self.queue.jobs.is_empty() {
            self.status_message = "No jobs in queue to audition in Audio Player.".to_string();
            return;
        }

        let idx = self
            .queue
            .selected_idx
            .min(self.queue.jobs.len().saturating_sub(1));
        let job = &self.queue.jobs[idx];

        if let Some(path) = self.find_audio_for_job(job) {
            self.queue.jobs[idx].output_path = Some(path.clone());
            if self.queue.jobs[idx].display_name.starts_with("http://")
                || self.queue.jobs[idx].display_name.starts_with("https://")
            {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let cleaned = clean_title(stem);
                    self.queue.jobs[idx].display_name = if let Some(ref art) = cleaned.artist {
                        format!("{} - {}", art, cleaned.title)
                    } else {
                        cleaned.title
                    };
                }
            }
            let display_name = self.queue.jobs[idx].display_name.clone();
            // Decode off the UI thread on a cancellable worker directly into the bounded PCM ring.
            self.active_lab_track = Some(path.clone());
            self.active_album_context = self.library.find_album_track_context(&path);
            let _ = self.player.start_streaming_session(
                path,
                0.0,
                false,
                crate::dsp::PlaybackOwner::Library,
                0,
                0,
            );
            self.status_message = format!(
                "Audio Player: Loading '{}' in background (Paused). Press [Space] once ready.",
                display_name
            );
        } else {
            let display_name = self.queue.jobs[idx].display_name.clone();
            self.status_message = format!(
                "Cannot audition '{}': File not yet downloaded or not found on disk.",
                display_name
            );
        }
    }

    /// Groups search results into album release clusters by (peer, parent directory).
    pub fn album_release_clusters(&self) -> Vec<AlbumReleaseCluster> {
        use std::collections::BTreeMap;
        let mut groups: BTreeMap<
            (String, String),
            (
                Vec<crate::harvest::slskd::SlskdFileResult>,
                Vec<crate::harvest::slskd::SlskdFileResult>,
            ),
        > = BTreeMap::new();

        for file in &self.picker.all_peer_files {
            let clean = file.filename.replace('\\', "/");
            let parent_dir = if let Some((dir, _)) = clean.rsplit_once('/') {
                let leaf = dir.rsplit_once('/').map(|(_, d)| d).unwrap_or(dir);
                let leaf_lower = leaf.to_lowercase();
                let is_subfolder = leaf_lower.starts_with("cd")
                    || leaf_lower.starts_with("disc")
                    || leaf_lower.starts_with("disk")
                    || leaf_lower == "flac"
                    || leaf_lower == "wav"
                    || leaf_lower == "vinyl"
                    || leaf_lower == "scans"
                    || leaf_lower == "artwork";
                if is_subfolder && dir.contains('/') {
                    if let Some((grandparent, _)) = dir.rsplit_once('/') {
                        grandparent
                            .rsplit_once('/')
                            .map(|(_, d)| d)
                            .unwrap_or(grandparent)
                            .to_string()
                    } else {
                        leaf.to_string()
                    }
                } else {
                    leaf.to_string()
                }
            } else {
                "Root".to_string()
            };

            let entry = groups
                .entry((file.username.clone(), parent_dir))
                .or_insert_with(|| (Vec::new(), Vec::new()));
            let lower = clean.to_lowercase();
            if lower.ends_with(".flac") || lower.ends_with(".wav") {
                entry.0.push(file.clone());
            } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") || lower.ends_with(".png")
            {
                entry.1.push(file.clone());
            }
        }

        let target_lower = self.picker.target_title.trim().to_lowercase();

        let mut clusters: Vec<AlbumReleaseCluster> = groups
            .into_iter()
            .filter(|(_, (audio_tracks, _))| !audio_tracks.is_empty())
            .map(|((username, directory), (mut tracks, companion_images))| {
                tracks.sort_by(|a, b| a.filename.cmp(&b.filename));

                let total_size_bytes: u64 = tracks.iter().map(|t| t.size).sum::<u64>()
                    + companion_images.iter().map(|img| img.size).sum::<u64>();

                let peer_match = self
                    .picker
                    .candidates
                    .iter()
                    .find(|c| c.username == username);
                let speed_kbps = peer_match.and_then(|c| c.speed_kbps).or_else(|| {
                    tracks
                        .iter()
                        .find_map(|t| t.upload_speed.map(|s| (s as f32) / 1024.0))
                });
                let in_queue = peer_match.map(|c| c.in_queue).unwrap_or_else(|| {
                    tracks
                        .iter()
                        .map(|t| t.queue_length as usize)
                        .max()
                        .unwrap_or(0)
                });

                let target_track_idx = if !target_lower.is_empty() {
                    tracks.iter().position(|t| {
                        let fn_clean = t.filename.replace('\\', "/").to_lowercase();
                        fn_clean.contains(&target_lower)
                    })
                } else {
                    None
                };

                AlbumReleaseCluster {
                    username,
                    directory,
                    tracks,
                    companion_images,
                    total_size_bytes,
                    speed_kbps,
                    in_queue,
                    target_track_idx,
                }
            })
            .collect();

        // Filter out loose single-track scraps from unrelated peers in Album mode unless it contains the target song or matches relevance
        clusters.retain(|c| {
            c.tracks.len() >= 2
                || c.target_track_idx.is_some()
                || c.relevance_score(&self.picker.target_artist, &self.picker.target_title)
                    >= 50_000
        });

        // Sort dynamically based on active AlbumSortMode
        match self.picker.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let sp_a = a.speed_kbps.unwrap_or(0.0);
                    let sp_b = b.speed_kbps.unwrap_or(0.0);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ShortestQueue => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| {
                            b.target_track_idx
                                .is_some()
                                .cmp(&a.target_track_idx.is_some())
                        })
                        .then_with(|| b.tracks.len().cmp(&a.tracks.len()))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::HighestQuality => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            b.max_bit_depth()
                                .unwrap_or(0)
                                .cmp(&a.max_bit_depth().unwrap_or(0))
                        })
                        .then_with(|| {
                            b.max_sample_rate()
                                .unwrap_or(0)
                                .cmp(&a.max_sample_rate().unwrap_or(0))
                        })
                        .then_with(|| {
                            b.max_bitrate()
                                .unwrap_or(0)
                                .cmp(&a.max_bitrate().unwrap_or(0))
                        })
                        .then_with(|| {
                            let sp_a = a.speed_kbps.unwrap_or(0.0);
                            let sp_b = b.speed_kbps.unwrap_or(0.0);
                            sp_b.partial_cmp(&sp_a).unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| a.in_queue.cmp(&b.in_queue))
                        .then_with(|| a.directory.cmp(&b.directory))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                clusters.sort_by(|a, b| {
                    let rel_a =
                        a.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        b.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| a.directory.to_lowercase().cmp(&b.directory.to_lowercase()))
                        .then_with(|| a.username.cmp(&b.username))
                });
            }
        }

        // Filter if active (Full-context search across album directory, username, and all track paths)
        let filter = self.picker.filter_text.trim().to_lowercase();
        if !filter.is_empty() {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            clusters.retain(|c| {
                let mut combined = format!("{} {} ", c.directory, c.username).to_lowercase();
                for t in &c.tracks {
                    combined.push_str(&t.filename.to_lowercase());
                    combined.push(' ');
                }
                let clean_combined: String = combined
                    .chars()
                    .map(|ch| {
                        if ch.is_alphanumeric() || ch.is_whitespace() {
                            ch
                        } else {
                            ' '
                        }
                    })
                    .collect();
                tokens.iter().all(|tok| {
                    let clean_tok: String = tok.chars().filter(|ch| ch.is_alphanumeric()).collect();
                    (!clean_tok.is_empty() && clean_combined.contains(&clean_tok))
                        || combined.contains(tok)
                })
            });
        }

        clusters
    }

    /// Calculates audio quality score for a candidate to enable deterministic sorting.
    pub fn audio_candidate_quality_score(c: &NicotineCandidate) -> u64 {
        let mut score = 0u64;

        let lower = c.filename.to_lowercase();
        if lower.ends_with(".flac") || lower.ends_with(".wav") {
            score += 50_000;
        } else if lower.ends_with(".aiff") || lower.ends_with(".aif") || lower.ends_with(".alac") {
            score += 45_000;
        } else if lower.ends_with(".ape") {
            score += 40_000;
        } else if lower.ends_with(".mp3") {
            score += 10_000;
        } else {
            score += 20_000;
        }

        let bit_depth = c.bit_depth.unwrap_or(16) as u64;
        score += bit_depth * 1_000;

        let sample_rate = c.sample_rate.unwrap_or(44100) as u64;
        score += (sample_rate / 1000) * 100;

        let br = c.bitrate_kbps.unwrap_or(0) as u64;
        score += br.min(9999);

        match c.evaluate_authenticity() {
            crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(khz) => {
                score += 100_000 + (khz as u64 * 1_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(_, _) => {
                score += 80_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::GenuineCD => {
                score += 40_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::PlausibleLossless => {
                score += 30_000;
            }
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(_) => {
                score = score.saturating_sub(50_000);
            }
            crate::harvest::nicotine::AuthenticityBadge::ProbedFake(_) => {
                score = score.saturating_sub(100_000);
            }
        }

        score
    }

    /// Returns the indices of candidates/clusters that match the active filter query, sorted by active sort mode.
    pub fn filtered_lossless_indices(&self) -> Vec<usize> {
        if self.picker.download_entire_album {
            return (0..self.album_release_clusters().len()).collect();
        }

        let filter = self.picker.filter_text.trim().to_lowercase();
        let mut indices: Vec<usize> = if filter.is_empty() {
            (0..self.picker.candidates.len()).collect()
        } else {
            let tokens: Vec<&str> = filter.split_whitespace().collect();
            self.picker
                .candidates
                .iter()
                .enumerate()
                .filter(|(_, c)| {
                    let combined = format!("{} {} {}", c.filename, c.directory_name(), c.username)
                        .to_lowercase();
                    let clean_combined: String = combined
                        .chars()
                        .map(|ch| {
                            if ch.is_alphanumeric() || ch.is_whitespace() {
                                ch
                            } else {
                                ' '
                            }
                        })
                        .collect();
                    tokens.iter().all(|t| {
                        let clean_t: String = t.chars().filter(|ch| ch.is_alphanumeric()).collect();
                        (!clean_t.is_empty() && clean_combined.contains(&clean_t))
                            || combined.contains(t)
                    })
                })
                .map(|(idx, _)| idx)
                .collect()
        };

        match self.picker.album_sort_mode {
            AlbumSortMode::FastestPeer => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let speed_a = ca.speed_kbps.unwrap_or(0.0);
                    let speed_b = cb.speed_kbps.unwrap_or(0.0);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            speed_b
                                .partial_cmp(&speed_a)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                });
            }
            AlbumSortMode::HighestQuality => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b.cmp(&rel_a).then_with(|| {
                        Self::audio_candidate_quality_score(cb)
                            .cmp(&Self::audio_candidate_quality_score(ca))
                    })
                });
            }
            AlbumSortMode::ShortestQueue => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| ca.in_queue.cmp(&cb.in_queue))
                        .then_with(|| {
                            let speed_a = ca.speed_kbps.unwrap_or(0.0);
                            let speed_b = cb.speed_kbps.unwrap_or(0.0);
                            speed_b
                                .partial_cmp(&speed_a)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                });
            }
            AlbumSortMode::TargetAndTrackCount => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| {
                            cb.score
                                .partial_cmp(&ca.score)
                                .unwrap_or(std::cmp::Ordering::Equal)
                        })
                        .then_with(|| ca.filename.len().cmp(&cb.filename.len()))
                });
            }
            AlbumSortMode::ReleaseTitle => {
                indices.sort_by(|&a, &b| {
                    let ca = &self.picker.candidates[a];
                    let cb = &self.picker.candidates[b];
                    let rel_a =
                        ca.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    let rel_b =
                        cb.relevance_score(&self.picker.target_artist, &self.picker.target_title);
                    rel_b
                        .cmp(&rel_a)
                        .then_with(|| ca.filename.to_lowercase().cmp(&cb.filename.to_lowercase()))
                });
            }
        }

        indices
    }

    pub fn open_search_modal(&mut self) {
        self.active_tab = DownloaderTab::Queue;
        self.adv_search.is_open = true;
        self.adv_search.focused_field = 0;
        self.adv_search.target_engine = self.selected_policy;
        self.status_message =
            "Search & Download: paste a link or enter song details, then press Enter.".to_string();
    }

    pub fn open_search_modal_with_text(&mut self, text: &str) {
        self.active_tab = DownloaderTab::Queue;
        self.adv_search.is_open = true;
        self.adv_search.focused_field = 0;
        self.adv_search.artist.clear();
        self.adv_search.track.clear();
        self.adv_search.album.clear();
        self.input_text = text.trim().to_string();
        self.adv_search.target_engine = self.selected_policy;
        self.status_message = format!(
            "Ready to download: {} · Press Enter to start.",
            self.input_text
        );
    }

    pub fn downloads_directory() -> std::path::PathBuf {
        let home = std::env::var("HOME")
            .or_else(|_| std::env::var("USERPROFILE"))
            .unwrap_or_else(|_| ".".to_string());
        std::path::PathBuf::from(home).join("Music")
    }

    /// Returns `(filename, peer_username)` for the currently selected Release Picker entry.
    pub fn selected_lossless_info(&self) -> Option<(String, String)> {
        if self.picker.download_entire_album {
            let clusters = self.album_release_clusters();
            clusters.get(self.picker.selected_idx).map(|c| {
                let fname = c
                    .tracks
                    .first()
                    .map(|t| t.filename.clone())
                    .unwrap_or_else(|| c.directory.clone());
                (fname, c.username.clone())
            })
        } else {
            let filtered = self.filtered_lossless_indices();
            filtered
                .get(self.picker.selected_idx)
                .and_then(|&idx| self.picker.candidates.get(idx))
                .map(|c| (c.filename.clone(), c.username.clone()))
        }
    }

    pub fn block_selected_lossless_peer(&mut self) -> Option<String> {
        let (_, peer) = self.selected_lossless_info()?;
        SoulseekOrchestrator::global()
            .guard()
            .blacklist_peer(&peer, "Blocked by user from Release Picker");
        self.picker.candidates.retain(|c| c.username != peer);
        self.picker.all_peer_files.retain(|f| f.username != peer);
        let remaining = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if remaining == 0 {
            self.picker.selected_idx = 0;
            self.picker.list_state.select(None);
        } else {
            self.picker.selected_idx = self.picker.selected_idx.min(remaining - 1);
            self.picker
                .list_state
                .select(Some(self.picker.selected_idx));
        }
        self.status_message = format!("Blocked peer @{} and hid their files.", peer);
        Some(peer)
    }

    pub fn delete_job_at(&mut self, idx: usize) {
        if idx < self.queue.jobs.len() {
            self.queue.selected_idx = idx;
            self.queue.list_state.select(Some(idx));
            self.delete_selected_job();
        }
    }

    pub fn open_picker_for_job(&mut self, idx: usize) -> bool {
        if let Some(job) = self.queue.jobs.get(idx).cloned() {
            if let JobPhase::AwaitingSelection(ref cands, ref all_files) = job.phase {
                self.stop_deep_swarm_search();
                self.picker.show_swarm_dropdown = false;
                self.queue.selected_idx = idx;
                self.queue.list_state.select(Some(idx));
                self.picker.candidates = cands.clone();
                self.picker.all_peer_files = all_files.clone();
                self.picker.selected_idx = 0;
                self.picker.list_state.select(Some(0));
                self.picker.pending_job_id = Some(job.id);
                let cleaned = clean_title(&job.display_name);
                self.picker.target_artist = cleaned.artist.unwrap_or_default();
                self.picker.target_title = cleaned.title;
                self.picker.is_open = true;
                self.status_message = format!(
                    "Opened Pick a Download ({} files found).",
                    self.picker.candidates.len()
                );
                return true;
            }
        }
        false
    }

    pub fn picker_row_at(&self, col: u16, row: u16) -> Option<usize> {
        let area = self.hitboxes.picker_list_area;
        if !crate::ui::keybinds_modal::rect_contains(area, col, row) {
            return None;
        }
        let item_h = self.hitboxes.picker_list_item_height.max(1) as usize;
        let rel_y = row.saturating_sub(area.y) as usize;
        let idx = self.picker.list_state.offset() + (rel_y / item_h);
        let count = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if idx < count {
            Some(idx)
        } else {
            None
        }
    }

    pub fn picker_album_track_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.picker_album_track_rows {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    /// Switches from Single Track picker to Full Album picker and focuses the matching album cluster.
    pub fn jump_to_matching_album_for_selected_track(&mut self) -> bool {
        let matching = self.filtered_lossless_indices();
        let selected = matching
            .get(self.picker.selected_idx)
            .and_then(|&idx| self.picker.candidates.get(idx))
            .cloned();
        let clusters = self.album_release_clusters();
        if clusters.is_empty() {
            self.status_message = "No full album folders found for this search yet.".to_string();
            return false;
        }
        let target_idx = if let Some(cand) = selected {
            let dir = cand.directory_name();
            clusters
                .iter()
                .position(|c| c.username == cand.username && c.directory.eq_ignore_ascii_case(&dir))
                .or_else(|| {
                    clusters
                        .iter()
                        .position(|c| c.directory.eq_ignore_ascii_case(&dir))
                })
                .unwrap_or(0)
        } else {
            0
        };
        self.picker.download_entire_album = true;
        self.picker.selected_idx = target_idx;
        self.picker.list_state.select(Some(target_idx));
        self.picker.bypass_fake_warning = false;
        self.status_message = format!("Viewing full album: {}", clusters[target_idx].directory);
        true
    }

    /// Downloads a single track directly when double-clicked inside the Full Album tracklist.
    pub fn download_single_track_from_selected_album(&mut self, track_idx: usize) -> bool {
        let clusters = self.album_release_clusters();
        let Some(cluster) = clusters.get(self.picker.selected_idx) else {
            return false;
        };
        let Some(track) = cluster.tracks.get(track_idx) else {
            return false;
        };

        let existing_pos = self
            .picker
            .candidates
            .iter()
            .position(|c| c.username == cluster.username && c.filename == track.filename);
        let cand_idx = if let Some(pos) = existing_pos {
            pos
        } else {
            let new_cand = NicotineCandidate {
                username: cluster.username.clone(),
                filename: track.filename.clone(),
                size_bytes: track.size,
                bitrate_kbps: track.bitrate,
                bit_depth: track.bit_depth,
                sample_rate: track.sample_rate,
                speed_kbps: track.upload_speed.map(|s| s as f32 / 1024.0),
                in_queue: track.queue_length as usize,
                score: 100.0,
                probed_verdict: track.probed_verdict.clone(),
            };
            self.picker.candidates.push(new_cand);
            self.picker.candidates.len() - 1
        };

        self.picker.download_entire_album = false;
        self.picker.filter_text.clear();
        self.picker.is_filtering = false;
        let filtered = self.filtered_lossless_indices();
        let disp_idx = filtered.iter().position(|&i| i == cand_idx).unwrap_or(0);
        self.picker.selected_idx = disp_idx;
        self.picker.list_state.select(Some(disp_idx));
        self.confirm_lossless_selection();
        true
    }

    pub fn queue_row_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.queue_row_rects {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn scroll_lossless_picker(&mut self, delta: i32) {
        let count = if self.picker.download_entire_album {
            self.album_release_clusters().len()
        } else {
            self.filtered_lossless_indices().len()
        };
        if count == 0 {
            return;
        }
        self.picker.bypass_fake_warning = false;
        let next = (self.picker.selected_idx as i32 + delta).clamp(0, (count - 1) as i32) as usize;
        self.picker.selected_idx = next;
        self.picker.list_state.select(Some(next));
    }

    pub fn scroll_queue(&mut self, delta: i32) {
        if self.queue.jobs.is_empty() {
            return;
        }
        let next = (self.queue.selected_idx as i32 + delta)
            .clamp(0, (self.queue.jobs.len() - 1) as i32) as usize;
        self.queue.selected_idx = next;
        self.queue.list_state.select(Some(next));
    }

    pub fn lib_row_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.hitboxes.lib_row_rects {
            if crate::ui::keybinds_modal::rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn load_path_into_player(&mut self, path: &std::path::Path, autoplay: bool) -> bool {
        if !path.exists() {
            self.status_message =
                format!("Failed to load '{}': File does not exist", path.display());
            return false;
        }
        self.active_lab_track = Some(path.to_path_buf());
        self.active_album_context = self.library.find_album_track_context(path);
        let title = path.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
        let _ = self.player.start_streaming_session(
            path.to_path_buf(),
            0.0,
            autoplay,
            crate::dsp::PlaybackOwner::Library,
            0,
            0,
        );
        self.status_message = format!(
            "{}: '{}'...",
            if autoplay {
                "Loading & playing"
            } else {
                "Loading"
            },
            title
        );
        true
    }

    pub fn send_path_to_eq_lab(&mut self, path: &std::path::Path) {
        if self.load_path_into_player(path, false) {
            self.active_tab = DownloaderTab::Eq;
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("track");
            self.status_message = format!(
                "EQ Lab: Loading '{}'. Press [Space] to audition, [X] to export EQ version.",
                name
            );
        }
    }

    pub fn send_path_to_editor(&mut self, path: &std::path::Path) {
        if !path.exists() {
            self.status_message = format!("Editor: File does not exist: '{}'", path.display());
            return;
        }
        let path_owned = path.to_path_buf();
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Track")
            .to_string();
        let target_sr = self.player.sample_rate().round() as u32;
        let (tx, rx) = std::sync::mpsc::channel();
        self.editor_prep_rx = Some(rx);
        self.active_tab = DownloaderTab::Editor;
        self.status_message = format!("Editor: Decoding '{}' into editing buffer...", title);
        std::thread::spawn(move || {
            match crate::dsp::player::decode_whole_file(&path_owned, target_sr) {
                Ok((samples, info)) => {
                    let _ = tx.send(EditorPrepUpdate::LoadedTrack {
                        path: path_owned,
                        title,
                        samples,
                        sample_rate: info.sample_rate as f32,
                    });
                }
                Err(e) => {
                    let _ = tx.send(EditorPrepUpdate::Failed(format!(
                        "Editor decode failed: {}",
                        e
                    )));
                }
            }
        });
    }

    pub fn add_path_to_merge_queue(&mut self, path: &std::path::Path) {
        let track = crate::ui::downloader::library::inspect_audio_track(path, None, 0);
        let dur = track.duration_secs.unwrap_or(0.0);
        self.editor
            .add_to_merge_queue(path.to_path_buf(), track.filename(), dur);
        self.status_message = format!(
            "Added '{}' to Editor Merge Queue ({} tracks queued).",
            track.filename(),
            self.editor.merge_queue.len()
        );
    }

    pub fn sync_editor_to_player(&mut self, keep_playing: bool) {
        if !self.editor.has_buffer() {
            return;
        }
        let sr = self.editor.sample_rate as u32;
        let info = crate::dsp::TrackInfo {
            file_path: self
                .editor
                .source_path
                .clone()
                .unwrap_or_else(|| std::path::PathBuf::from("edited_buffer.flac")),
            title: self.editor.track_title.clone(),
            artist: "Orchestria Editor".to_string(),
            duration_secs: self.editor.duration_secs(),
            sample_rate: sr,
            channels: 2,
            format: "PCM".to_string(),
        };
        self.player.load_pcm_buffer_for_session(
            self.editor.samples.clone(),
            info,
            crate::dsp::PlaybackOwner::Editor,
            0,
            0,
        );
        if self.editor.loop_preview {
            if let Some((s, e)) = self.editor.selected_range() {
                self.player.set_loop_region(true, s, e);
            }
        }
        if keep_playing {
            self.player.play();
        }
    }

    pub fn bake_merge_queue(&mut self) {
        if self.editor.merge_queue.len() < 2 {
            self.status_message =
                "Add at least 2 tracks to Merge Queue (press [+] in Library).".to_string();
            return;
        }
        let target_sr = self.player.sample_rate();
        let target_sr_u32 = target_sr.round() as u32;
        let entries: Vec<(std::path::PathBuf, String)> = self
            .editor
            .merge_queue
            .iter()
            .map(|e| (e.path.clone(), e.title.clone()))
            .collect();
        let transition = self.editor.merge_transition;
        let transition_label = transition.label().to_string();
        let count = entries.len();
        let (tx, rx) = std::sync::mpsc::channel();
        self.editor_prep_rx = Some(rx);
        self.status_message = format!("Editor: Decoding & merging {} tracks off-thread...", count);
        std::thread::spawn(move || {
            let mut buffers: Vec<Vec<[f32; 2]>> = Vec::with_capacity(entries.len());
            let mut first_title = String::new();
            for (i, (path, title)) in entries.into_iter().enumerate() {
                match crate::dsp::player::decode_whole_file(&path, target_sr_u32) {
                    Ok((pcm, _)) => {
                        if i == 0 {
                            first_title = title;
                        }
                        buffers.push(pcm);
                    }
                    Err(e) => {
                        let _ = tx.send(EditorPrepUpdate::Failed(format!(
                            "Merge failed decoding '{}': {}",
                            title, e
                        )));
                        return;
                    }
                }
            }
            if buffers.len() < 2 {
                let _ = tx.send(EditorPrepUpdate::Failed(
                    "Merge aborted: fewer than 2 readable tracks.".to_string(),
                ));
                return;
            }
            let merged = crate::dsp::editor_dsp::merge_buffers(&buffers, transition, target_sr);
            let title = format!("{} + {} more (Merged)", first_title, buffers.len() - 1);
            let _ = tx.send(EditorPrepUpdate::MergedTracks {
                title,
                samples: merged,
                sample_rate: target_sr,
                track_count: buffers.len(),
                transition_label,
            });
        });
    }

    pub fn play_adjacent_library_track(&mut self, delta: isize) -> bool {
        let Some((ai, ti)) = self.active_album_context else {
            return false;
        };
        let Some(album) = self.library.albums.get(ai) else {
            return false;
        };
        if album.tracks.is_empty() {
            return false;
        }
        let next_ti = ti as isize + delta;
        if next_ti < 0 || next_ti >= album.tracks.len() as isize {
            return false;
        }
        let next_path = album.tracks[next_ti as usize].path.clone();
        self.load_path_into_player(&next_path, true)
    }

    pub fn open_export_modal_for_context(&mut self) {
        let root = Self::downloads_directory();
        match self.active_tab {
            DownloaderTab::Editor => {
                if !self.editor.has_buffer() {
                    self.status_message = "Load a track into Editor before exporting.".to_string();
                    return;
                }
                self.export_modal.open_for_editor(
                    &self.editor.track_title,
                    self.editor.source_path.as_deref(),
                    &root,
                );
            }
            DownloaderTab::Library => {
                if let Some(row) = self.library.selected_row_item() {
                    match row {
                        super::library::LibraryRow::AlbumHeader(ai) => {
                            if let Some(alb) = self.library.albums.get(ai) {
                                self.export_modal.open_for_album(
                                    ai,
                                    &alb.name,
                                    alb.dir_path.clone(),
                                    alb.tracks.len(),
                                );
                            }
                        }
                        _ => {
                            if let Some(p) = self.library.selected_track_path() {
                                self.active_lab_track = Some(p.clone());
                                self.export_modal.open_for_eq(p, &root);
                            }
                        }
                    }
                }
            }
            _ => {
                let target = self.active_lab_track.clone().or_else(|| {
                    self.queue
                        .jobs
                        .get(self.queue.selected_idx)
                        .and_then(|j| self.find_audio_for_job(j))
                });
                if let Some(p) = target {
                    self.export_modal.open_for_eq(p, &root);
                } else {
                    self.status_message =
                        "Select a downloaded track in [2] Library first to export.".to_string();
                }
            }
        }
    }

    pub fn start_export(&mut self) {
        if self.export_modal.is_exporting {
            return;
        }
        let Some(source) = self.export_modal.source.clone() else {
            return;
        };
        let root = Self::downloads_directory();
        let format = self.export_modal.format;
        let apply_eq = self.export_modal.apply_eq;
        let apply_restoration = self.export_modal.apply_restoration;
        let apply_limiter = self.export_modal.apply_limiter;
        let preserve_tags = self.export_modal.preserve_tags;
        let eq_gains = self.eq.band_gains;
        let hpf_30hz = self.eq.hpf_30hz;
        let air_boost = self.eq.air_boost;
        let save_to_exports = self.export_modal.save_to_exports_dir;
        let sr = self.player.sample_rate();

        let (tx, rx) = std::sync::mpsc::channel::<ExportUpdate>();
        self.export_modal.rx = Some(rx);
        self.export_modal.is_exporting = true;
        self.export_modal.progress_msg = "Rendering audio...".to_string();

        match source {
            ExportSource::EditorBuffer => {
                let samples = self.editor.samples.clone();
                let source_path = self.editor.source_path.clone();
                let out_path = self.export_modal.resolved_output_path(&root);
                std::thread::spawn(move || {
                    let cfg = crate::dsp::editor_dsp::ExportConfig {
                        output_path: out_path,
                        source_path,
                        format,
                        apply_eq,
                        eq_gains,
                        hpf_30hz,
                        air_boost,
                        apply_restoration,
                        apply_limiter,
                        preserve_tags,
                        title_suffix: Some(if apply_eq {
                            "(EQ + Edited)".into()
                        } else {
                            "(Edited)".into()
                        }),
                    };
                    match crate::dsp::editor_dsp::export_processed_audio(&samples, sr, &cfg) {
                        Ok(p) => {
                            let _ = tx.send(ExportUpdate::Completed(p, TrackOrigin::EditorExport));
                        }
                        Err(e) => {
                            let _ = tx.send(ExportUpdate::Failed(e));
                        }
                    }
                });
            }
            ExportSource::EqLabTrack(path) => {
                let out_path = self.export_modal.resolved_output_path(&root);
                std::thread::spawn(move || {
                    let decoder = crate::dsp::TrackPlayer::new(sr);
                    if let Err(e) = decoder.load_file(&path) {
                        let _ = tx.send(ExportUpdate::Failed(format!("Decode failed: {}", e)));
                        return;
                    }
                    let Some((samples, decoded_sr)) = decoder.clone_samples() else {
                        let _ = tx.send(ExportUpdate::Failed("Decoded zero samples.".to_string()));
                        return;
                    };
                    let cfg = crate::dsp::editor_dsp::ExportConfig {
                        output_path: out_path,
                        source_path: Some(path),
                        format,
                        apply_eq,
                        eq_gains,
                        hpf_30hz,
                        air_boost,
                        apply_restoration,
                        apply_limiter,
                        preserve_tags,
                        title_suffix: Some("(EQ)".to_string()),
                    };
                    match crate::dsp::editor_dsp::export_processed_audio(
                        &samples,
                        decoded_sr as f32,
                        &cfg,
                    ) {
                        Ok(p) => {
                            let _ = tx.send(ExportUpdate::Completed(p, TrackOrigin::EqExport));
                        }
                        Err(e) => {
                            let _ = tx.send(ExportUpdate::Failed(e));
                        }
                    }
                });
            }
            ExportSource::AlbumBatch(album_idx) => {
                let Some(album) = self.library.albums.get(album_idx) else {
                    self.export_modal.is_exporting = false;
                    self.status_message = "Album no longer exists in Library.".to_string();
                    return;
                };
                let tracks: Vec<std::path::PathBuf> =
                    album.tracks.iter().map(|t| t.path.clone()).collect();
                let album_name = album.name.clone();
                let out_dir = if save_to_exports {
                    root.join("Orchestria Exports")
                        .join(format!("{} (EQ)", album_name))
                } else {
                    album.dir_path.join("EQ Export")
                };
                std::thread::spawn(move || {
                    let decoder = crate::dsp::TrackPlayer::new(sr);
                    let mut saved = Vec::new();
                    let total = tracks.len();
                    for (i, src) in tracks.into_iter().enumerate() {
                        let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("track");
                        let _ = tx.send(ExportUpdate::Progress(format!(
                            "Exporting {}/{}: {}",
                            i + 1,
                            total,
                            stem
                        )));
                        if decoder.load_file(&src).is_err() {
                            continue;
                        }
                        let Some((samples, decoded_sr)) = decoder.clone_samples() else {
                            continue;
                        };
                        let out_path = out_dir.join(format!("{} (EQ).{}", stem, format.ext()));
                        let cfg = crate::dsp::editor_dsp::ExportConfig {
                            output_path: out_path,
                            source_path: Some(src),
                            format,
                            apply_eq,
                            eq_gains,
                            hpf_30hz,
                            air_boost,
                            apply_restoration,
                            apply_limiter,
                            preserve_tags,
                            title_suffix: Some("(EQ)".to_string()),
                        };
                        if let Ok(p) = crate::dsp::editor_dsp::export_processed_audio(
                            &samples,
                            decoded_sr as f32,
                            &cfg,
                        ) {
                            saved.push(p);
                        }
                    }
                    let _ = tx.send(ExportUpdate::BatchCompleted(saved, album_name));
                });
            }
        }
    }
}
