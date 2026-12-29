//! Atomic file staging, Soulseek single/album transfer orchestration, direct CDN ingest,
//! and multi-swarm deep search workers.

use super::events::DownloadEventReporter;
use super::verification::{verify_downloaded_file_size, FileIntegrityVerdict};
use crate::ui::downloader::state::DownloaderState;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

mod album;
mod cdn;
mod search;
mod single;

/// Atomically copies `src` to `dest` via a temporary `.part` file, checking `cancel`
/// and verifying byte integrity before renaming into place. On cancellation or error,
/// the temporary file is removed so no partial save is ever left at `dest`.
pub fn atomic_stage_and_commit(
    src: &Path,
    dest: &Path,
    expected_bytes: u64,
    cancel: &AtomicBool,
    stage_token: u64,
) -> Result<PathBuf, String> {
    if cancel.load(Ordering::Acquire) {
        return Err("transfer cancelled before staging".to_string());
    }

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create destination dir: {}", e))?;
    }

    let file_name = dest
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("download.bin");
    let part_path = dest.with_file_name(format!(
        ".{}.part.{}.{}",
        file_name,
        std::process::id(),
        stage_token
    ));

    if let Err(e) = std::fs::copy(src, &part_path) {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("failed to stage file: {}", e));
    }

    if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&part_path);
        return Err("transfer cancelled during staging".to_string());
    }

    match verify_downloaded_file_size(&part_path, expected_bytes)? {
        FileIntegrityVerdict::Empty => {
            let _ = std::fs::remove_file(&part_path);
            return Err("staged file is empty (0 bytes)".to_string());
        }
        FileIntegrityVerdict::Truncated {
            expected_bytes,
            actual_bytes,
        } => {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!(
                "staged file truncated (expected {} bytes, got {} bytes)",
                expected_bytes, actual_bytes
            ));
        }
        FileIntegrityVerdict::Valid { .. } => {}
    }

    if cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&part_path);
        return Err("transfer cancelled before commit".to_string());
    }

    if let Err(e) = std::fs::rename(&part_path, dest) {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("failed to commit staged file: {}", e));
    }

    Ok(dest.to_path_buf())
}

impl DownloaderState {
    pub fn confirm_lossless_selection(&mut self) {
        self.stop_deep_swarm_search();
        self.picker.show_swarm_dropdown = false;
        let entire_album = self.picker.download_entire_album;
        let job_id = self.picker.pending_job_id;
        let reporter = DownloadEventReporter::new(self.tx.clone());

        if entire_album {
            self.confirm_album_selection(job_id, reporter);
        } else {
            self.confirm_single_selection(job_id, reporter);
        }
    }
}
