//! UI-independent playback queue domain model, sorting, and state transitions.
//!
//! This module owns [`StreamQueueItem`], stable entry identities, operation generation
//! guards, typed [`QueueCommand`] / [`QueueOutcome`] / [`QueueError`] transitions, and
//! deterministic sorting/deduplication without importing any terminal or UI types.

pub mod sort;

#[cfg(test)]
mod tests;

use crate::harvest::library_sync::{DividerPlatformPriority, DividerSubSort, TrackSortMode};
use crate::harvest::playlist_parser::StreamingService;
use crate::harvest::stream_resolver::{AudioQualityTier, MediaProperties};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

pub use sort::{
    compare_tracks, deduplicate_and_organize_tracks, normalized_dedup_key, sort_queue_items,
    sort_queue_items_custom, sort_tracks_custom, SortableTrack,
};

static NEXT_QUEUE_ENTRY_ID: AtomicU64 = AtomicU64::new(1);

/// Allocates a globally unique, monotonic, non-zero identity for a queue entry.
/// Duplicate songs in the same queue each receive independent identities.
pub fn next_queue_entry_id() -> u64 {
    NEXT_QUEUE_ENTRY_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamItemStatus {
    Queued,
    Resolving,
    Playing,
    Paused,
    Completed,
    Failed(String),
}

impl StreamItemStatus {
    pub fn label(&self) -> String {
        match self {
            StreamItemStatus::Queued => "[QUEUED]".to_string(),
            StreamItemStatus::Resolving => "[RESOLVING STREAM]".to_string(),
            StreamItemStatus::Playing => "[PLAYING ♫]".to_string(),
            StreamItemStatus::Paused => "[PAUSED]".to_string(),
            StreamItemStatus::Completed => "[FINISHED]".to_string(),
            StreamItemStatus::Failed(err) => format!("[ERR: {}]", err),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StreamQueueItem {
    pub entry_id: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<u32>,
    pub quality_tier: AudioQualityTier,
    pub media_info: Option<MediaProperties>,
    pub service: StreamingService,
    pub source_query: String,
    pub status: StreamItemStatus,
    pub audio_file_path: Option<PathBuf>,
    pub library_name: String,
    pub added_order: u64,
    pub active_op_id: Option<u64>,
}

impl Default for StreamQueueItem {
    fn default() -> Self {
        Self {
            entry_id: next_queue_entry_id(),
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            duration_secs: None,
            quality_tier: AudioQualityTier::Unknown,
            media_info: None,
            service: StreamingService::Unknown,
            source_query: String::new(),
            status: StreamItemStatus::Queued,
            audio_file_path: None,
            library_name: String::new(),
            added_order: 0,
            active_op_id: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamOperationKind {
    Play,
    Prefetch,
}

#[derive(Debug, Clone)]
pub struct StreamWorkerEvent {
    pub operation_id: u64,
    pub queue_generation: u64,
    pub entry_id: u64,
    pub kind: StreamOperationKind,
    pub outcome: Result<(PathBuf, MediaProperties, AudioQualityTier, String), String>,
}

pub type StreamWorkerResult = StreamWorkerEvent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    Off,
    Single,
    All,
}

impl LoopMode {
    pub fn label(&self) -> &'static str {
        match self {
            LoopMode::Off => "OFF",
            LoopMode::Single => "1 (REPEAT ONE)",
            LoopMode::All => "ALL (REPEAT QUEUE)",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            LoopMode::Off => "Off",
            LoopMode::Single => "One",
            LoopMode::All => "All",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            LoopMode::Off => LoopMode::Single,
            LoopMode::Single => LoopMode::All,
            LoopMode::All => LoopMode::Off,
        }
    }
}

/// Typed commands accepted by [`QueueEngine::apply`].
#[derive(Debug, Clone)]
pub enum QueueCommand {
    Enqueue {
        items: Vec<StreamQueueItem>,
        deduplicate: bool,
    },
    ReplaceAll {
        items: Vec<StreamQueueItem>,
    },
    RemoveByIndex(usize),
    RemoveById(u64),
    Clear,
    Select(usize),
    Sort {
        mode: TrackSortMode,
        platform_priority: DividerPlatformPriority,
        sub_sort: DividerSubSort,
        deduplicate: bool,
    },
    Deduplicate,
    BeginPlay(usize),
    BeginPrefetch {
        index: usize,
    },
    ApplyWorkerEvent(StreamWorkerEvent),
    AdvanceNext {
        shuffle_seed: usize,
    },
    AdvancePrevious,
    TrackFinished {
        shuffle_seed: usize,
    },
    CycleLoopMode,
    SetShuffle(bool),
}

/// Reasons a late or superseded worker event was safely ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerIgnoredReason {
    StaleQueueGeneration,
    EntryRemoved,
    StaleOperationId,
    StaleActivePlayOperation,
}

/// Typed outcome returned by [`QueueEngine::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueOutcome {
    Enqueued {
        added_ids: Vec<u64>,
        skipped_duplicates: usize,
    },
    Replaced {
        queue_generation: u64,
        count: usize,
    },
    Removed {
        entry_id: u64,
        was_playing: bool,
    },
    Cleared {
        queue_generation: u64,
    },
    Selected {
        index: usize,
        entry_id: u64,
    },
    Sorted {
        mode: TrackSortMode,
        count: usize,
        deduplicated: usize,
    },
    Deduplicated {
        removed: usize,
    },
    OperationStarted {
        operation_id: u64,
        queue_generation: u64,
        entry_id: u64,
        index: usize,
        kind: StreamOperationKind,
    },
    WorkerResolved {
        entry_id: u64,
        index: usize,
        kind: StreamOperationKind,
        should_start_playback: bool,
        path: PathBuf,
        format_label: String,
    },
    WorkerFailed {
        entry_id: u64,
        index: usize,
        kind: StreamOperationKind,
        error: String,
    },
    WorkerIgnored {
        reason: WorkerIgnoredReason,
    },
    Advanced {
        index: usize,
        entry_id: u64,
    },
    LoopSingle {
        index: usize,
        entry_id: u64,
    },
    QueueEnded,
    LoopModeChanged(LoopMode),
    ShuffleChanged(bool),
}

/// Typed errors returned by [`QueueEngine::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QueueError {
    EmptyQueue,
    IndexOutOfBounds { index: usize, len: usize },
    EntryNotFound(u64),
    OperationAlreadyInFlight { entry_id: u64, operation_id: u64 },
}

impl std::fmt::Display for QueueError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            QueueError::EmptyQueue => write!(f, "queue is empty"),
            QueueError::IndexOutOfBounds { index, len } => {
                write!(f, "queue index {} out of bounds (len {})", index, len)
            }
            QueueError::EntryNotFound(id) => write!(f, "queue entry id {} not found", id),
            QueueError::OperationAlreadyInFlight {
                entry_id,
                operation_id,
            } => write!(
                f,
                "entry {} already has operation {} in flight",
                entry_id, operation_id
            ),
        }
    }
}

impl std::error::Error for QueueError {}

/// Pure, terminal-free queue state machine with stable identities and generation guards.
#[derive(Debug, Clone)]
pub struct QueueEngine {
    pub items: Vec<StreamQueueItem>,
    pub selected_idx: usize,
    pub currently_playing_idx: Option<usize>,
    pub queue_generation: u64,
    pub next_op_id: u64,
    pub active_play_op_id: Option<u64>,
    pub loop_mode: LoopMode,
    pub shuffle: bool,
    pub shuffle_history: Vec<u64>,
    pub sort_mode: TrackSortMode,
    pub divider_platform_priority: DividerPlatformPriority,
    pub divider_sub_sort: DividerSubSort,
}

impl Default for QueueEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl QueueEngine {
    pub fn new() -> Self {
        Self {
            items: Vec::new(),
            selected_idx: 0,
            currently_playing_idx: None,
            queue_generation: 0,
            next_op_id: 0,
            active_play_op_id: None,
            loop_mode: LoopMode::Off,
            shuffle: false,
            shuffle_history: Vec::new(),
            sort_mode: TrackSortMode::LatestAdded,
            divider_platform_priority: DividerPlatformPriority::default(),
            divider_sub_sort: DividerSubSort::default(),
        }
    }

    pub fn ensure_unique_entry_ids(&mut self) {
        let mut seen = HashSet::with_capacity(self.items.len());
        for item in &mut self.items {
            if item.entry_id == 0 || !seen.insert(item.entry_id) {
                let fresh = next_queue_entry_id();
                item.entry_id = fresh;
                seen.insert(fresh);
            }
        }
    }

    pub fn find_index_by_entry_id(&self, entry_id: u64) -> Option<usize> {
        if entry_id == 0 {
            return None;
        }
        self.items.iter().position(|it| it.entry_id == entry_id)
    }

    pub fn allocate_operation_id(&mut self) -> u64 {
        self.next_op_id = self.next_op_id.wrapping_add(1).max(1);
        self.next_op_id
    }

    pub fn compute_next_index(&self, shuffle_seed: usize) -> Option<usize> {
        if self.items.is_empty() {
            return None;
        }
        if self.shuffle {
            let total = self.items.len();
            if total == 1 {
                return Some(0);
            }
            let mut candidates: Vec<usize> = (0..total)
                .filter(|&i| {
                    Some(i) != self.currently_playing_idx
                        && !self.shuffle_history.contains(&self.items[i].entry_id)
                })
                .collect();
            if candidates.is_empty() {
                candidates = (0..total)
                    .filter(|&i| Some(i) != self.currently_playing_idx)
                    .collect();
            }
            candidates
                .get(shuffle_seed % candidates.len().max(1))
                .copied()
        } else {
            match self.currently_playing_idx {
                Some(curr) => {
                    if curr + 1 < self.items.len() {
                        Some(curr + 1)
                    } else if self.loop_mode == LoopMode::All {
                        Some(0)
                    } else {
                        None
                    }
                }
                None => Some(0),
            }
        }
    }

    pub fn apply(&mut self, cmd: QueueCommand) -> Result<QueueOutcome, QueueError> {
        match cmd {
            QueueCommand::Enqueue { items, deduplicate } => {
                self.ensure_unique_entry_ids();
                let mut added_ids = Vec::new();
                let mut skipped_duplicates = 0;

                let mut existing_keys = HashSet::new();
                if deduplicate {
                    for item in &self.items {
                        existing_keys.insert(normalized_dedup_key(&item.artist, &item.title));
                    }
                }

                for mut item in items {
                    if deduplicate {
                        let key = normalized_dedup_key(&item.artist, &item.title);
                        if !existing_keys.insert(key) {
                            skipped_duplicates += 1;
                            continue;
                        }
                    }
                    if item.entry_id == 0 || self.find_index_by_entry_id(item.entry_id).is_some() {
                        item.entry_id = next_queue_entry_id();
                    }
                    added_ids.push(item.entry_id);
                    self.items.push(item);
                }

                Ok(QueueOutcome::Enqueued {
                    added_ids,
                    skipped_duplicates,
                })
            }
            QueueCommand::ReplaceAll { items } => {
                self.queue_generation = self.queue_generation.wrapping_add(1);
                self.active_play_op_id = None;
                self.currently_playing_idx = None;
                self.shuffle_history.clear();
                self.items = items;
                self.ensure_unique_entry_ids();
                self.selected_idx = 0;
                Ok(QueueOutcome::Replaced {
                    queue_generation: self.queue_generation,
                    count: self.items.len(),
                })
            }
            QueueCommand::RemoveByIndex(idx) => {
                if idx >= self.items.len() {
                    return Err(QueueError::IndexOutOfBounds {
                        index: idx,
                        len: self.items.len(),
                    });
                }
                let removed = self.items.remove(idx);
                let was_playing = self.currently_playing_idx == Some(idx);
                if was_playing {
                    self.currently_playing_idx = None;
                    self.active_play_op_id = None;
                } else if let Some(curr) = self.currently_playing_idx {
                    if curr > idx {
                        self.currently_playing_idx = Some(curr - 1);
                    }
                }
                self.shuffle_history.retain(|&id| id != removed.entry_id);
                if self.items.is_empty() {
                    self.selected_idx = 0;
                } else {
                    self.selected_idx = self.selected_idx.min(self.items.len() - 1);
                }
                Ok(QueueOutcome::Removed {
                    entry_id: removed.entry_id,
                    was_playing,
                })
            }
            QueueCommand::RemoveById(entry_id) => {
                let idx = self
                    .find_index_by_entry_id(entry_id)
                    .ok_or(QueueError::EntryNotFound(entry_id))?;
                self.apply(QueueCommand::RemoveByIndex(idx))
            }
            QueueCommand::Clear => {
                self.queue_generation = self.queue_generation.wrapping_add(1);
                self.items.clear();
                self.selected_idx = 0;
                self.currently_playing_idx = None;
                self.active_play_op_id = None;
                self.shuffle_history.clear();
                Ok(QueueOutcome::Cleared {
                    queue_generation: self.queue_generation,
                })
            }
            QueueCommand::Select(idx) => {
                if self.items.is_empty() {
                    return Err(QueueError::EmptyQueue);
                }
                if idx >= self.items.len() {
                    return Err(QueueError::IndexOutOfBounds {
                        index: idx,
                        len: self.items.len(),
                    });
                }
                self.selected_idx = idx;
                Ok(QueueOutcome::Selected {
                    index: idx,
                    entry_id: self.items[idx].entry_id,
                })
            }
            QueueCommand::Deduplicate => {
                let removed = self.deduplicate_in_place();
                Ok(QueueOutcome::Deduplicated { removed })
            }
            QueueCommand::Sort {
                mode,
                platform_priority,
                sub_sort,
                deduplicate,
            } => {
                self.sort_mode = mode;
                self.divider_platform_priority = platform_priority;
                self.divider_sub_sort = sub_sort;
                let deduplicated = if deduplicate {
                    self.deduplicate_in_place()
                } else {
                    0
                };
                self.ensure_unique_entry_ids();
                let play_id = self
                    .currently_playing_idx
                    .and_then(|i| self.items.get(i).map(|it| it.entry_id));
                let sel_id = self.items.get(self.selected_idx).map(|it| it.entry_id);

                sort_queue_items_custom(&mut self.items, mode, platform_priority, sub_sort);

                if let Some(pid) = play_id {
                    self.currently_playing_idx = self.find_index_by_entry_id(pid);
                }
                if let Some(sid) = sel_id {
                    if let Some(pos) = self.find_index_by_entry_id(sid) {
                        self.selected_idx = pos;
                    }
                }
                Ok(QueueOutcome::Sorted {
                    mode,
                    count: self.items.len(),
                    deduplicated,
                })
            }
            QueueCommand::BeginPlay(idx) => {
                if self.items.is_empty() {
                    return Err(QueueError::EmptyQueue);
                }
                if idx >= self.items.len() {
                    return Err(QueueError::IndexOutOfBounds {
                        index: idx,
                        len: self.items.len(),
                    });
                }
                self.ensure_unique_entry_ids();
                self.active_play_op_id = None;
                if let Some(prev) = self.currently_playing_idx {
                    if prev != idx {
                        if let Some(item) = self.items.get_mut(prev) {
                            if item.status == StreamItemStatus::Playing {
                                item.status = StreamItemStatus::Paused;
                            } else if item.status == StreamItemStatus::Resolving {
                                item.status = StreamItemStatus::Queued;
                            }
                            item.active_op_id = None;
                        }
                    }
                }
                let op_id = self.allocate_operation_id();
                let queue_gen = self.queue_generation;
                self.currently_playing_idx = Some(idx);
                self.selected_idx = idx;
                self.active_play_op_id = Some(op_id);
                let item = &mut self.items[idx];
                item.status = StreamItemStatus::Resolving;
                item.active_op_id = Some(op_id);
                Ok(QueueOutcome::OperationStarted {
                    operation_id: op_id,
                    queue_generation: queue_gen,
                    entry_id: item.entry_id,
                    index: idx,
                    kind: StreamOperationKind::Play,
                })
            }
            QueueCommand::BeginPrefetch { index } => {
                if self.items.is_empty() {
                    return Err(QueueError::EmptyQueue);
                }
                if index >= self.items.len() {
                    return Err(QueueError::IndexOutOfBounds {
                        index,
                        len: self.items.len(),
                    });
                }
                self.ensure_unique_entry_ids();
                if let Some(existing_op) = self.items[index].active_op_id {
                    return Err(QueueError::OperationAlreadyInFlight {
                        entry_id: self.items[index].entry_id,
                        operation_id: existing_op,
                    });
                }
                let op_id = self.allocate_operation_id();
                let queue_gen = self.queue_generation;
                let item = &mut self.items[index];
                item.active_op_id = Some(op_id);
                Ok(QueueOutcome::OperationStarted {
                    operation_id: op_id,
                    queue_generation: queue_gen,
                    entry_id: item.entry_id,
                    index,
                    kind: StreamOperationKind::Prefetch,
                })
            }
            QueueCommand::ApplyWorkerEvent(ev) => {
                if ev.queue_generation != self.queue_generation {
                    return Ok(QueueOutcome::WorkerIgnored {
                        reason: WorkerIgnoredReason::StaleQueueGeneration,
                    });
                }
                let Some(idx) = self.find_index_by_entry_id(ev.entry_id) else {
                    return Ok(QueueOutcome::WorkerIgnored {
                        reason: WorkerIgnoredReason::EntryRemoved,
                    });
                };
                if self.items[idx].active_op_id != Some(ev.operation_id) {
                    return Ok(QueueOutcome::WorkerIgnored {
                        reason: WorkerIgnoredReason::StaleOperationId,
                    });
                }
                if ev.kind == StreamOperationKind::Play
                    && self.active_play_op_id != Some(ev.operation_id)
                {
                    return Ok(QueueOutcome::WorkerIgnored {
                        reason: WorkerIgnoredReason::StaleActivePlayOperation,
                    });
                }

                self.items[idx].active_op_id = None;
                if ev.kind == StreamOperationKind::Play {
                    self.active_play_op_id = None;
                }

                match ev.outcome {
                    Ok((path, media_props, tier, format_label)) => {
                        self.items[idx].audio_file_path = Some(path.clone());
                        self.items[idx].media_info = Some(media_props);
                        self.items[idx].quality_tier = tier;
                        let should_start_playback = ev.kind == StreamOperationKind::Play;
                        if should_start_playback {
                            self.currently_playing_idx = Some(idx);
                            self.items[idx].status = StreamItemStatus::Playing;
                        }
                        Ok(QueueOutcome::WorkerResolved {
                            entry_id: ev.entry_id,
                            index: idx,
                            kind: ev.kind,
                            should_start_playback,
                            path,
                            format_label,
                        })
                    }
                    Err(error) => {
                        if ev.kind == StreamOperationKind::Play {
                            self.items[idx].status = StreamItemStatus::Failed(error.clone());
                        }
                        Ok(QueueOutcome::WorkerFailed {
                            entry_id: ev.entry_id,
                            index: idx,
                            kind: ev.kind,
                            error,
                        })
                    }
                }
            }
            QueueCommand::AdvanceNext { shuffle_seed } => {
                if self.items.is_empty() {
                    return Err(QueueError::EmptyQueue);
                }
                self.ensure_unique_entry_ids();
                if let Some(next_idx) = self.compute_next_index(shuffle_seed) {
                    if self.shuffle {
                        if let Some(curr) = self.currently_playing_idx {
                            if let Some(item) = self.items.get(curr) {
                                self.shuffle_history.push(item.entry_id);
                                if self.shuffle_history.len() > self.items.len() {
                                    self.shuffle_history.remove(0);
                                }
                            }
                        }
                    }
                    self.selected_idx = next_idx;
                    self.currently_playing_idx = Some(next_idx);
                    Ok(QueueOutcome::Advanced {
                        index: next_idx,
                        entry_id: self.items[next_idx].entry_id,
                    })
                } else {
                    Ok(QueueOutcome::QueueEnded)
                }
            }
            QueueCommand::AdvancePrevious => {
                if self.items.is_empty() {
                    return Err(QueueError::EmptyQueue);
                }
                if self.shuffle {
                    while let Some(prev_id) = self.shuffle_history.pop() {
                        if let Some(prev_idx) = self.find_index_by_entry_id(prev_id) {
                            self.selected_idx = prev_idx;
                            self.currently_playing_idx = Some(prev_idx);
                            return Ok(QueueOutcome::Advanced {
                                index: prev_idx,
                                entry_id: prev_id,
                            });
                        }
                    }
                }
                let prev_idx = match self.currently_playing_idx {
                    Some(curr) if curr > 0 => curr - 1,
                    _ => self.items.len() - 1,
                };
                self.selected_idx = prev_idx;
                self.currently_playing_idx = Some(prev_idx);
                Ok(QueueOutcome::Advanced {
                    index: prev_idx,
                    entry_id: self.items[prev_idx].entry_id,
                })
            }
            QueueCommand::TrackFinished { shuffle_seed } => {
                let Some(curr) = self.currently_playing_idx else {
                    return Ok(QueueOutcome::QueueEnded);
                };
                if curr >= self.items.len() {
                    return Ok(QueueOutcome::QueueEnded);
                }
                if self.loop_mode == LoopMode::Single {
                    return Ok(QueueOutcome::LoopSingle {
                        index: curr,
                        entry_id: self.items[curr].entry_id,
                    });
                }
                self.items[curr].status = StreamItemStatus::Completed;
                self.apply(QueueCommand::AdvanceNext { shuffle_seed })
            }
            QueueCommand::CycleLoopMode => {
                self.loop_mode = self.loop_mode.next();
                Ok(QueueOutcome::LoopModeChanged(self.loop_mode))
            }
            QueueCommand::SetShuffle(enabled) => {
                self.shuffle = enabled;
                if !enabled {
                    self.shuffle_history.clear();
                }
                Ok(QueueOutcome::ShuffleChanged(self.shuffle))
            }
        }
    }

    fn deduplicate_in_place(&mut self) -> usize {
        if self.items.is_empty() {
            return 0;
        }
        self.ensure_unique_entry_ids();
        let play_id = self
            .currently_playing_idx
            .and_then(|idx| self.items.get(idx).map(|item| item.entry_id));
        let sel_id = self.items.get(self.selected_idx).map(|item| item.entry_id);

        let initial_len = self.items.len();
        let mut seen = HashSet::new();
        self.items
            .retain(|item| seen.insert(normalized_dedup_key(&item.artist, &item.title)));

        if let Some(pid) = play_id {
            self.currently_playing_idx = self.find_index_by_entry_id(pid);
            if self.currently_playing_idx.is_none() {
                self.active_play_op_id = None;
            }
        }
        if let Some(sid) = sel_id {
            if let Some(pos) = self.find_index_by_entry_id(sid) {
                self.selected_idx = pos;
            } else if !self.items.is_empty() {
                self.selected_idx = self.selected_idx.min(self.items.len() - 1);
            } else {
                self.selected_idx = 0;
            }
        }

        initial_len.saturating_sub(self.items.len())
    }
}
