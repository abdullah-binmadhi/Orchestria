use super::{
    DiscoveredTrackItem, DividerPlatformPriority, DividerSubSort, LibrarySyncEngine,
    TrackSortMode,
};
use crate::harvest::title_cleaner::clean_title;
use crate::ui::streaming_hub::StreamQueueItem;
use std::collections::HashSet;

impl LibrarySyncEngine {
    /// In-place sorting for discovered track items in modal with customizable platform priority & section sub-sort
    pub fn sort_track_items_custom(
        items: &mut [DiscoveredTrackItem],
        mode: TrackSortMode,
        platform_priority: DividerPlatformPriority,
        sub_sort: DividerSubSort,
    ) {
        match mode {
            TrackSortMode::LatestAdded => {
                items.sort_by_key(|t| std::cmp::Reverse(t.added_order));
            }
            TrackSortMode::OldestAdded => {
                items.sort_by_key(|t| t.added_order);
            }
            TrackSortMode::TitleAZ => {
                items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
            }
            TrackSortMode::TitleZA => {
                items.sort_by(|a, b| b.title.to_lowercase().cmp(&a.title.to_lowercase()));
            }
            TrackSortMode::ArtistAZ => {
                items.sort_by(|a, b| {
                    let cmp = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                    if cmp != std::cmp::Ordering::Equal {
                        return cmp;
                    }
                    a.title.to_lowercase().cmp(&b.title.to_lowercase())
                });
            }
            TrackSortMode::ArtistZA => {
                items.sort_by(|a, b| {
                    let cmp = b.artist.to_lowercase().cmp(&a.artist.to_lowercase());
                    if cmp != std::cmp::Ordering::Equal {
                        return cmp;
                    }
                    b.title.to_lowercase().cmp(&a.title.to_lowercase())
                });
            }
            TrackSortMode::DurationShortest => {
                items.sort_by_key(|t| t.duration_secs.unwrap_or(u32::MAX));
            }
            TrackSortMode::DurationLongest => {
                items.sort_by_key(|t| std::cmp::Reverse(t.duration_secs.unwrap_or(0)));
            }
            TrackSortMode::PlatformDividers => {
                items.sort_by(|a, b| {
                    let s_cmp = platform_priority.rank(a.service).cmp(&platform_priority.rank(b.service));
                    if s_cmp != std::cmp::Ordering::Equal {
                        return s_cmp;
                    }
                    let lib_cmp = a.library_name.to_lowercase().cmp(&b.library_name.to_lowercase());
                    if lib_cmp != std::cmp::Ordering::Equal {
                        return lib_cmp;
                    }
                    match sub_sort {
                        DividerSubSort::LatestAdded => std::cmp::Reverse(a.added_order).cmp(&std::cmp::Reverse(b.added_order)),
                        DividerSubSort::OldestAdded => a.added_order.cmp(&b.added_order),
                        DividerSubSort::TitleAZ => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                        DividerSubSort::ArtistAZ => {
                            let cmp = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                            if cmp != std::cmp::Ordering::Equal {
                                cmp
                            } else {
                                a.title.to_lowercase().cmp(&b.title.to_lowercase())
                            }
                        }
                        DividerSubSort::DurationShortest => a.duration_secs.unwrap_or(u32::MAX).cmp(&b.duration_secs.unwrap_or(u32::MAX)),
                        DividerSubSort::DurationLongest => std::cmp::Reverse(a.duration_secs.unwrap_or(0)).cmp(&std::cmp::Reverse(b.duration_secs.unwrap_or(0))),
                    }
                });
            }
        }
    }

    pub fn sort_track_items(items: &mut [DiscoveredTrackItem], mode: TrackSortMode) {
        Self::sort_track_items_custom(items, mode, DividerPlatformPriority::default(), DividerSubSort::default());
    }

    /// In-place sorting for streaming queue items with customizable platform priority & section sub-sort
    pub fn sort_queue_items_custom(
        items: &mut [StreamQueueItem],
        mode: TrackSortMode,
        platform_priority: DividerPlatformPriority,
        sub_sort: DividerSubSort,
    ) {
        match mode {
            TrackSortMode::LatestAdded => {
                items.sort_by_key(|t| std::cmp::Reverse(t.added_order));
            }
            TrackSortMode::OldestAdded => {
                items.sort_by_key(|t| t.added_order);
            }
            TrackSortMode::TitleAZ => {
                items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
            }
            TrackSortMode::TitleZA => {
                items.sort_by(|a, b| b.title.to_lowercase().cmp(&a.title.to_lowercase()));
            }
            TrackSortMode::ArtistAZ => {
                items.sort_by(|a, b| {
                    let cmp = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                    if cmp != std::cmp::Ordering::Equal {
                        return cmp;
                    }
                    a.album.to_lowercase().cmp(&b.album.to_lowercase())
                        .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                });
            }
            TrackSortMode::ArtistZA => {
                items.sort_by(|a, b| {
                    let cmp = b.artist.to_lowercase().cmp(&a.artist.to_lowercase());
                    if cmp != std::cmp::Ordering::Equal {
                        return cmp;
                    }
                    b.album.to_lowercase().cmp(&a.album.to_lowercase())
                        .then_with(|| b.title.to_lowercase().cmp(&a.title.to_lowercase()))
                });
            }
            TrackSortMode::DurationShortest => {
                items.sort_by_key(|t| t.duration_secs.unwrap_or(u32::MAX));
            }
            TrackSortMode::DurationLongest => {
                items.sort_by_key(|t| std::cmp::Reverse(t.duration_secs.unwrap_or(0)));
            }
            TrackSortMode::PlatformDividers => {
                items.sort_by(|a, b| {
                    let s_cmp = platform_priority.rank(a.service).cmp(&platform_priority.rank(b.service));
                    if s_cmp != std::cmp::Ordering::Equal {
                        return s_cmp;
                    }
                    let lib_cmp = a.library_name.to_lowercase().cmp(&b.library_name.to_lowercase());
                    if lib_cmp != std::cmp::Ordering::Equal {
                        return lib_cmp;
                    }
                    match sub_sort {
                        DividerSubSort::LatestAdded => std::cmp::Reverse(a.added_order).cmp(&std::cmp::Reverse(b.added_order)),
                        DividerSubSort::OldestAdded => a.added_order.cmp(&b.added_order),
                        DividerSubSort::TitleAZ => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                        DividerSubSort::ArtistAZ => {
                            let cmp = a.artist.to_lowercase().cmp(&b.artist.to_lowercase());
                            if cmp != std::cmp::Ordering::Equal {
                                cmp
                            } else {
                                a.album.to_lowercase().cmp(&b.album.to_lowercase())
                                    .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                            }
                        }
                        DividerSubSort::DurationShortest => a.duration_secs.unwrap_or(u32::MAX).cmp(&b.duration_secs.unwrap_or(u32::MAX)),
                        DividerSubSort::DurationLongest => std::cmp::Reverse(a.duration_secs.unwrap_or(0)).cmp(&std::cmp::Reverse(b.duration_secs.unwrap_or(0))),
                    }
                });
            }
        }
    }

    /// In-place sorting for streaming queue items
    pub fn sort_queue_items(items: &mut [StreamQueueItem], mode: TrackSortMode) {
        Self::sort_queue_items_custom(items, mode, DividerPlatformPriority::default(), DividerSubSort::default());
    }

    /// Smart Deduplication & Logical Organization Engine:
    /// - Normalizes titles and artists (removes junk tags like "feat.", "(Official Video)", remasters)
    /// - Eliminates duplicates across platforms
    /// - Sorts logically by selected TrackSortMode
    pub fn deduplicate_and_organize_tracks(
        tracks: Vec<StreamQueueItem>,
        deduplicate: bool,
        sort_mode: TrackSortMode,
    ) -> Vec<StreamQueueItem> {
        let mut seen = HashSet::new();
        let mut clean_list: Vec<StreamQueueItem> = Vec::new();

        for mut item in tracks {
            if deduplicate {
                let norm_artist = clean_title(&item.artist).title.to_lowercase();
                let norm_title = clean_title(&item.title).title.to_lowercase();
                let key = format!("{}::{}", norm_artist, norm_title);

                if seen.contains(&key) {
                    continue; // Skip duplicate song
                }
                seen.insert(key);
            }

            // Clean up titles for intuitive presentation
            let cleaned = clean_title(&item.title).title;
            if !cleaned.is_empty() {
                item.title = cleaned;
            }

            clean_list.push(item);
        }

        Self::sort_queue_items(&mut clean_list, sort_mode);

        clean_list
    }
}
