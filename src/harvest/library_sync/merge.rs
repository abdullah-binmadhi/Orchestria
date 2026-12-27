use super::{
    DiscoveredTrackItem, DividerPlatformPriority, DividerSubSort, LibrarySyncEngine,
    TrackSortMode,
};
use crate::harvest::playlist_parser::StreamingService;
use crate::queue::{self, SortableTrack, StreamQueueItem};

impl SortableTrack for DiscoveredTrackItem {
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
}

impl LibrarySyncEngine {
    /// In-place sorting for discovered track items in modal with customizable platform priority & section sub-sort.
    pub fn sort_track_items_custom(
        items: &mut [DiscoveredTrackItem],
        mode: TrackSortMode,
        platform_priority: DividerPlatformPriority,
        sub_sort: DividerSubSort,
    ) {
        queue::sort_tracks_custom(items, mode, platform_priority, sub_sort);
    }

    pub fn sort_track_items(items: &mut [DiscoveredTrackItem], mode: TrackSortMode) {
        Self::sort_track_items_custom(
            items,
            mode,
            DividerPlatformPriority::default(),
            DividerSubSort::default(),
        );
    }

    /// In-place sorting for streaming queue items with customizable platform priority & section sub-sort.
    pub fn sort_queue_items_custom(
        items: &mut [StreamQueueItem],
        mode: TrackSortMode,
        platform_priority: DividerPlatformPriority,
        sub_sort: DividerSubSort,
    ) {
        queue::sort_queue_items_custom(items, mode, platform_priority, sub_sort);
    }

    /// In-place sorting for streaming queue items.
    pub fn sort_queue_items(items: &mut [StreamQueueItem], mode: TrackSortMode) {
        queue::sort_queue_items(items, mode);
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
        queue::deduplicate_and_organize_tracks(tracks, deduplicate, sort_mode)
    }
}
