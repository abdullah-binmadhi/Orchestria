//! Multi-source audio downloader, lossless swarm picker, queue, EQ, and visualizer tabs.

mod editor;
mod input;
mod library;
mod render_editor;
mod render_library;
mod render_main;
mod render_modals;
mod render_picker;
mod state;
mod submit;
mod types;
mod worker;

#[cfg(test)]
mod tests;

pub use editor::{
    EditorState, ExportModalState, ExportSource, ExportUpdate, MergeEntry, TimelineVisualStyle,
};
pub use library::{LibraryAlbum, LibraryRow, LibraryState, LibraryTrack, TrackOrigin};
pub use state::{
    AdvancedSearchState, BatchQueueState, DownloadEqState, DownloaderState, LosslessPickerState,
    SeedExpansionState,
};
pub use types::*;
pub use worker::policy::{DownloadJobPolicy, JobPolicyError, JobRunToken};
