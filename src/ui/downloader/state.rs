//! Downloader state, construction and input capture.

mod candidates;
mod editor_actions;
mod jobs;
mod picker;

use super::editor::{EditorState, ExportModalState};
use super::library::LibraryState;
use super::types::{
    AcquisitionPolicy, AlbumSortMode, DeepSearchUpdate, DownloadJob, DownloadScope, DownloadTarget,
    DownloaderHitboxes, DownloaderTab, Mp3Quality, SearchTargetEngine,
};
use super::worker::events::JobEvent;
use crate::harvest::nicotine::NicotineCandidate;
use ratatui::widgets::ListState;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use tokio::sync::mpsc::{channel, Receiver, Sender};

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
    pub(super) warned_file: Option<(String, String)>,
    pub target_artist: String,
    pub target_title: String,
    pub pending_job_id: Option<usize>,
    pub deep_search_swarm_count: usize,
    pub show_swarm_dropdown: bool,
    pub deep_search_running: bool,
    pub deep_search_progress: String,
    pub deep_search_added_total: usize,
    pub deep_search_gen: u64,
    pub(super) deep_search_attempt: Option<u64>,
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
            warned_file: None,
            target_artist: String::new(),
            target_title: String::new(),
            pending_job_id: None,
            deep_search_swarm_count: 3,
            show_swarm_dropdown: false,
            deep_search_running: false,
            deep_search_progress: String::new(),
            deep_search_added_total: 0,
            deep_search_gen: 0,
            deep_search_attempt: None,
            deep_search_cancel: None,
            deep_search_rx: None,
        }
    }
}

impl LosslessPickerState {
    pub(super) fn set_target(&mut self, target: &DownloadTarget) {
        self.target_artist.clone_from(&target.artist);
        self.target_title = target.title().to_owned();
        self.download_entire_album = target.scope == DownloadScope::Album;
    }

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
        self.deep_search_attempt = None;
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
        self.warned_file = None;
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
            job_id: None,
        }
    }
}

impl SeedExpansionState {
    pub fn close_and_clear(&mut self) {
        self.is_open = false;
        self.editing_time = false;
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

/// Download queue rows, selection state, and monotonic ID counter.
pub struct BatchQueueState {
    pub jobs: Vec<DownloadJob>,
    pub selected_id: Option<usize>,
    pub(super) foreground: Option<usize>,
    pub(super) last_click: Option<(std::time::Instant, usize, u16, u16)>,
    pub list_state: ListState,
    pub next_job_id: usize,
}

impl Default for BatchQueueState {
    fn default() -> Self {
        Self {
            jobs: Vec::new(),
            selected_id: None,
            foreground: None,
            last_click: None,
            list_state: ListState::default(),
            next_job_id: 1,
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
    pub(crate) soulseek: Arc<crate::harvest::soulseek::SoulseekOrchestrator>,
    pub details_job_id: Option<usize>,
    pub(super) details_scroll: u16,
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
    pub(super) tx: Sender<JobEvent>,
    pub(super) rx: Receiver<JobEvent>,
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
            soulseek: crate::harvest::soulseek::SoulseekOrchestrator::shared().clone(),
            details_job_id: None,
            details_scroll: 0,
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
        self.details_job_id.is_some()
            || self.is_editing_url
            || self.picker.is_open
            || self.picker.show_manual_entry_modal
            || self.show_query_override_modal
            || self.seed_expansion.is_open
            || self.adv_search.is_open
            || self.export_modal.is_open
            || self.library.is_filtering
    }

    pub fn open_search_modal(&mut self) {
        self.queue.foreground = None;
        self.active_tab = DownloaderTab::Queue;
        self.adv_search.is_open = true;
        self.adv_search.focused_field = 0;
        self.adv_search.target_engine = self.selected_policy;
        self.status_message =
            "Search & Download: paste a link or enter song details, then press Enter.".to_string();
    }

    pub fn open_search_modal_with_text(&mut self, text: &str) {
        self.queue.foreground = None;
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

    pub fn open_search_for_job(&mut self, id: usize) {
        let Some(job) = self.queue.job(id) else {
            return;
        };
        let request = job.request.clone();
        self.selected_policy = job.policy;
        self.selected_quality = job.quality;
        if request.kind == super::types::RequestKind::Fields {
            self.open_search_modal();
            self.input_text.clear();
            self.adv_search.artist = request.target.artist;
            self.adv_search.track = request.target.track;
            self.adv_search.album = request.target.album;
            self.adv_search.focused_field = 1;
        } else {
            self.open_search_modal_with_text(&request.source);
        }
    }
}
