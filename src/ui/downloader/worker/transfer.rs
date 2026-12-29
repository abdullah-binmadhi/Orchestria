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

    // Only clean up files created by this attempt. Another job may have
    // the same destination and stage token.
    let mut source =
        std::fs::File::open(src).map_err(|e| format!("failed to open download: {e}"))?;
    let mut part = std::fs::File::create_new(&part_path)
        .map_err(|e| format!("failed to create staging file: {e}"))?;
    let result = (|| {
        std::io::copy(&mut source, &mut part).map_err(|e| format!("failed to stage file: {e}"))?;
        drop(part);
        drop(source);
        if cancel.load(Ordering::Acquire) {
            return Err("transfer cancelled during staging".to_string());
        }
        match verify_downloaded_file_size(&part_path, expected_bytes)? {
            FileIntegrityVerdict::Empty => {
                return Err("staged file is empty (0 bytes)".to_string());
            }
            FileIntegrityVerdict::Truncated {
                expected_bytes,
                actual_bytes,
            } => {
                return Err(format!(
                    "staged file truncated (expected {} bytes, got {} bytes)",
                    expected_bytes, actual_bytes
                ));
            }
            FileIntegrityVerdict::Valid { .. } => {}
        }

        if cancel.load(Ordering::Acquire) {
            return Err("transfer cancelled before commit".to_string());
        }

        if let Err(e) = std::fs::rename(&part_path, dest) {
            return Err(format!("failed to commit staged file: {}", e));
        }

        Ok(dest.to_path_buf())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part_path);
    }
    result
}

fn remote_leaf(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

fn transfer_matches(filename: &str, requested: &str) -> bool {
    if filename.contains(['/', '\\']) && requested.contains(['/', '\\']) {
        filename.split(['/', '\\']).eq(requested.split(['/', '\\']))
    } else {
        remote_leaf(filename) == remote_leaf(requested)
    }
}

fn transfer_failed(state: &str) -> bool {
    let lower = state.to_ascii_lowercase();
    [
        "cancelled",
        "canceled",
        "errored",
        "timedout",
        "rejected",
        "failed",
    ]
    .iter()
    .any(|status| lower.contains(status))
}

fn transfer_succeeded(state: &str) -> bool {
    matches!(
        state.trim().to_ascii_lowercase().as_str(),
        "completed" | "succeeded" | "completed, succeeded"
    )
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::downloader::types::find_file_recursive;
    use crate::ui::downloader::worker::policy::select_best_peer_for_track;

    #[test]
    fn transfer_identity_and_terminal_states_are_unambiguous() {
        assert!(transfer_matches("A/song.flac", r"A\song.flac"));
        assert!(transfer_matches("song.flac", r"A\song.flac"));
        assert!(!transfer_matches("B/song.flac", r"A\song.flac"));
        assert!(!transfer_matches("longsong.flac", "song.flac"));
        assert!(transfer_succeeded("Completed, Succeeded"));
        for state in [
            "Completed, TimedOut",
            "Completed, Rejected: succeeded previously",
            "Completed, Errored",
        ] {
            assert!(!transfer_succeeded(state));
            assert!(transfer_failed(state));
        }
    }

    #[test]
    fn album_requires_safe_directory_and_unique_audio_destinations() {
        let mut files = vec![("peer".into(), "disc1/song.flac".into(), 100, true)];
        for name in ["..", ".", "../album", r"C:\album"] {
            assert!(album::validate_album(name, &files).is_err());
        }
        assert!(album::validate_album("Album", &files).is_ok());
        files.push(("other".into(), "disc2/Song.flac".into(), 120, true));
        assert!(album::validate_album("Album", &files).is_err());
        assert!(album::validate_album("Album", &[]).is_err());
    }

    #[test]
    fn faster_album_peer_supplies_its_own_size() {
        let track: crate::harvest::slskd::SlskdFileResult =
            serde_json::from_value(serde_json::json!({
                "username":"original","filename":"song.flac","size":120000,"queueLength":3
            }))
            .unwrap();
        let mut alt = track.clone();
        alt.username = "faster".into();
        alt.size = 110000;
        alt.queue_length = 0;
        let (peer, _, size) = select_best_peer_for_track("original", &track, &[alt], |_| false);
        assert_eq!(peer, "faster");
        assert_eq!(size, 110000);
    }

    #[test]
    fn staging_errors_preserve_existing_library_and_concurrent_download() {
        let dir = std::env::temp_dir().join(format!("orch-review-stage-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let src = dir.join("longsong.flac");
        std::fs::write(&src, b"short").unwrap();
        assert!(find_file_recursive(&dir, "song.flac").is_none());
        let dest = dir.join("song.flac");
        std::fs::write(&dest, b"original").unwrap();
        let active = AtomicBool::new(false);
        assert!(atomic_stage_and_commit(&src, &dest, 50000, &active, 1).is_err());
        let part = dir.join(format!(".song.flac.part.{}.1", std::process::id()));
        assert!(!part.exists());
        std::fs::write(&part, b"other worker").unwrap();
        assert!(atomic_stage_and_commit(&src, &dest, 0, &active, 1).is_err());
        assert_eq!(std::fs::read(&dest).unwrap(), b"original");
        assert_eq!(std::fs::read(&part).unwrap(), b"other worker");
        assert_eq!(find_file_recursive(&dir, "song.flac"), Some(dest));
        let nested = dir.join("nested");
        std::fs::create_dir(&nested).unwrap();
        std::fs::write(nested.join("song.flac"), b"duplicate").unwrap();
        assert!(find_file_recursive(&dir, "song.flac").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
