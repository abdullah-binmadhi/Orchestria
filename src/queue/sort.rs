//! UI-independent sorting and deduplication for queue entries and discovered tracks.
//!
//! Implementing [`SortableTrack`] lets any track collection share one canonical sort
//! implementation so adding a new [`TrackSortMode`] touches only this module and the
//! enum definition — never platform providers or UI widgets.

use crate::harvest::library_sync::{DividerPlatformPriority, DividerSubSort, TrackSortMode};
use crate::harvest::playlist_parser::StreamingService;
use crate::harvest::title_cleaner::clean_title;
use crate::queue::StreamQueueItem;
use std::cmp::Ordering;
use std::collections::HashSet;

/// Minimal metadata view required to sort any track-like record deterministically.
pub trait SortableTrack {
    fn sort_title(&self) -> &str;
    fn sort_artist(&self) -> &str;
    fn sort_album(&self) -> &str;
    fn sort_duration_secs(&self) -> Option<u32>;
    fn sort_service(&self) -> StreamingService;
    fn sort_library_name(&self) -> &str;
    fn sort_added_order(&self) -> u64;
    /// Whether artist sorting breaks ties by album before title.
    fn sort_artist_by_album(&self) -> bool {
        false
    }
}

impl SortableTrack for StreamQueueItem {
    fn sort_title(&self) -> &str {
        &self.title
    }
    fn sort_artist(&self) -> &str {
        &self.artist
    }
    fn sort_album(&self) -> &str {
        &self.album
    }
    fn sort_duration_secs(&self) -> Option<u32> {
        self.duration_secs
    }
    fn sort_service(&self) -> StreamingService {
        self.service
    }
    fn sort_library_name(&self) -> &str {
        &self.library_name
    }
    fn sort_added_order(&self) -> u64 {
        self.added_order
    }
    fn sort_artist_by_album(&self) -> bool {
        true
    }
}

/// Canonical comparator for any [`SortableTrack`] slice.
pub fn compare_tracks<T: SortableTrack>(
    a: &T,
    b: &T,
    mode: TrackSortMode,
    platform_priority: DividerPlatformPriority,
    sub_sort: DividerSubSort,
) -> Ordering {
    match mode {
        TrackSortMode::LatestAdded => b.sort_added_order().cmp(&a.sort_added_order()),
        TrackSortMode::OldestAdded => a.sort_added_order().cmp(&b.sort_added_order()),
        TrackSortMode::TitleAZ => a
            .sort_title()
            .to_lowercase()
            .cmp(&b.sort_title().to_lowercase()),
        TrackSortMode::TitleZA => b
            .sort_title()
            .to_lowercase()
            .cmp(&a.sort_title().to_lowercase()),
        TrackSortMode::ArtistAZ => {
            let cmp = a
                .sort_artist()
                .to_lowercase()
                .cmp(&b.sort_artist().to_lowercase());
            if cmp != Ordering::Equal {
                return cmp;
            }
            if a.sort_artist_by_album() {
                let alb = a
                    .sort_album()
                    .to_lowercase()
                    .cmp(&b.sort_album().to_lowercase());
                if alb != Ordering::Equal {
                    return alb;
                }
            }
            a.sort_title()
                .to_lowercase()
                .cmp(&b.sort_title().to_lowercase())
        }
        TrackSortMode::ArtistZA => {
            let cmp = b
                .sort_artist()
                .to_lowercase()
                .cmp(&a.sort_artist().to_lowercase());
            if cmp != Ordering::Equal {
                return cmp;
            }
            if a.sort_artist_by_album() {
                let alb = b
                    .sort_album()
                    .to_lowercase()
                    .cmp(&a.sort_album().to_lowercase());
                if alb != Ordering::Equal {
                    return alb;
                }
            }
            b.sort_title()
                .to_lowercase()
                .cmp(&a.sort_title().to_lowercase())
        }
        TrackSortMode::DurationShortest => a
            .sort_duration_secs()
            .unwrap_or(u32::MAX)
            .cmp(&b.sort_duration_secs().unwrap_or(u32::MAX)),
        TrackSortMode::DurationLongest => b
            .sort_duration_secs()
            .unwrap_or(0)
            .cmp(&a.sort_duration_secs().unwrap_or(0)),
        TrackSortMode::PlatformDividers => {
            let s_cmp = platform_priority
                .rank(a.sort_service())
                .cmp(&platform_priority.rank(b.sort_service()));
            if s_cmp != Ordering::Equal {
                return s_cmp;
            }
            let lib_cmp = a
                .sort_library_name()
                .to_lowercase()
                .cmp(&b.sort_library_name().to_lowercase());
            if lib_cmp != Ordering::Equal {
                return lib_cmp;
            }
            match sub_sort {
                DividerSubSort::LatestAdded => b.sort_added_order().cmp(&a.sort_added_order()),
                DividerSubSort::OldestAdded => a.sort_added_order().cmp(&b.sort_added_order()),
                DividerSubSort::TitleAZ => a
                    .sort_title()
                    .to_lowercase()
                    .cmp(&b.sort_title().to_lowercase()),
                DividerSubSort::ArtistAZ => {
                    let cmp = a
                        .sort_artist()
                        .to_lowercase()
                        .cmp(&b.sort_artist().to_lowercase());
                    if cmp != Ordering::Equal {
                        return cmp;
                    }
                    if a.sort_artist_by_album() {
                        let alb = a
                            .sort_album()
                            .to_lowercase()
                            .cmp(&b.sort_album().to_lowercase());
                        if alb != Ordering::Equal {
                            return alb;
                        }
                    }
                    a.sort_title()
                        .to_lowercase()
                        .cmp(&b.sort_title().to_lowercase())
                }
                DividerSubSort::DurationShortest => a
                    .sort_duration_secs()
                    .unwrap_or(u32::MAX)
                    .cmp(&b.sort_duration_secs().unwrap_or(u32::MAX)),
                DividerSubSort::DurationLongest => b
                    .sort_duration_secs()
                    .unwrap_or(0)
                    .cmp(&a.sort_duration_secs().unwrap_or(0)),
            }
        }
    }
}

/// Sorts any [`SortableTrack`] slice in place with custom divider configuration.
pub fn sort_tracks_custom<T: SortableTrack>(
    items: &mut [T],
    mode: TrackSortMode,
    platform_priority: DividerPlatformPriority,
    sub_sort: DividerSubSort,
) {
    items.sort_by(|a, b| compare_tracks(a, b, mode, platform_priority, sub_sort));
}

/// Sorts queue items in place with custom platform priority & divider sub-sort.
pub fn sort_queue_items_custom(
    items: &mut [StreamQueueItem],
    mode: TrackSortMode,
    platform_priority: DividerPlatformPriority,
    sub_sort: DividerSubSort,
) {
    sort_tracks_custom(items, mode, platform_priority, sub_sort);
}

/// Sorts queue items in place using default divider priority & sub-sort.
pub fn sort_queue_items(items: &mut [StreamQueueItem], mode: TrackSortMode) {
    sort_queue_items_custom(
        items,
        mode,
        DividerPlatformPriority::default(),
        DividerSubSort::default(),
    );
}

/// Normalizes `(artist, title)` into a stable deduplication key.
pub fn normalized_dedup_key(artist: &str, title: &str) -> (String, String) {
    (
        clean_title(artist).title.to_lowercase(),
        clean_title(title).title.to_lowercase(),
    )
}

/// Deduplicates and cleans a list of queue items, then sorts them by `sort_mode`.
pub fn deduplicate_and_organize_tracks(
    tracks: Vec<StreamQueueItem>,
    deduplicate: bool,
    sort_mode: TrackSortMode,
) -> Vec<StreamQueueItem> {
    let mut seen = HashSet::new();
    let mut clean_list: Vec<StreamQueueItem> = Vec::new();

    for mut item in tracks {
        if deduplicate {
            let key = normalized_dedup_key(&item.artist, &item.title);
            if !seen.insert(key) {
                continue;
            }
        }
        let cleaned = clean_title(&item.title).title;
        if !cleaned.is_empty() {
            item.title = cleaned;
        }
        clean_list.push(item);
    }

    sort_queue_items(&mut clean_list, sort_mode);
    clean_list
}
