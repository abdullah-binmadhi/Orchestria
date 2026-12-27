//! Metadata resolution, synced lyrics lookup, cover-art embedding, and tag writing
//! for completed single-track and album downloads.

use crate::harvest::lyrics::resolve_and_save_lyrics;
use crate::harvest::musicbrainz::{fetch_cover_art_archive, lookup_metadata};
use crate::harvest::tagger::{write_tags, AudioTrackInfo};
use crate::harvest::title_cleaner::clean_title;
use std::path::{Path, PathBuf};

/// Produces a clean `"Artist - Title"` display label from a raw peer filename.
pub fn clean_display_title_from_filename(filename: &str) -> String {
    let clean_fname = filename.replace('\\', "/");
    let leaf = clean_fname
        .rsplit_once('/')
        .map(|(_, l)| l)
        .unwrap_or(&clean_fname);
    let raw_stem = Path::new(leaf)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(leaf);
    let cleaned = clean_title(raw_stem);
    if let Some(ref art) = cleaned.artist {
        format!("{} - {}", art, cleaned.title)
    } else {
        cleaned.title
    }
}

/// Resolves MusicBrainz tags and cover art for a single downloaded file and writes them in place.
pub async fn enrich_and_tag_single_track(
    file_path: &Path,
    fallback_title: &str,
    write_companion_jpg: bool,
) {
    let target_str = file_path.to_string_lossy().to_string();
    let raw_stem = file_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(fallback_title);
    let cleaned = clean_title(raw_stem);

    let mut tag_info = AudioTrackInfo {
        title: Some(cleaned.title.clone()),
        artist: cleaned.artist.clone(),
        ..Default::default()
    };

    if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
        tag_info.title = Some(mb.title);
        tag_info.artist = Some(mb.artist);
        tag_info.album = mb.album;
        tag_info.year = mb.year;
        tag_info.track_number = mb.track_number;
        if let Some(ref mbid) = mb.release_mbid {
            if let Some(art_bytes) = fetch_cover_art_archive(mbid).await {
                if write_companion_jpg {
                    let companion_art = file_path.with_extension("jpg");
                    let _ = std::fs::write(&companion_art, &art_bytes);
                }
                tag_info.cover_art = Some(art_bytes);
            }
        }
    }

    let _ = write_tags(&target_str, &tag_info);
}

/// Resolves cover art, synced `.lrc` lyrics, and embedded audio tags for an album directory.
pub async fn enrich_and_tag_album_tracks(
    dest_album_dir: &Path,
    album_dir_name: &str,
    audio_paths: &[PathBuf],
    peer_cover_path: Option<&Path>,
) {
    let mut cover_bytes = peer_cover_path.and_then(|cp| std::fs::read(cp).ok());

    if cover_bytes.is_none() {
        if let Some(first_track) = audio_paths.first() {
            let stem = first_track
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("");
            let cleaned = clean_title(stem);
            if let Ok(mb) = lookup_metadata(cleaned.artist.as_deref(), &cleaned.title).await {
                if let Some(ref mbid) = mb.release_mbid {
                    if let Some(art) = fetch_cover_art_archive(mbid).await {
                        let _ = std::fs::write(dest_album_dir.join("cover.jpg"), &art);
                        cover_bytes = Some(art);
                    }
                }
            }
        }
    }

    for audio_path in audio_paths {
        let path_str = audio_path.to_string_lossy().to_string();
        let stem = audio_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let cleaned = clean_title(stem);
        let artist = cleaned
            .artist
            .clone()
            .unwrap_or_else(|| "Unknown".to_string());
        let title = cleaned.title.clone();

        let _ =
            resolve_and_save_lyrics(&artist, &title, Some(album_dir_name), None, audio_path).await;

        let tag_info = AudioTrackInfo {
            title: Some(title),
            artist: Some(artist),
            album: Some(album_dir_name.to_string()),
            cover_art: cover_bytes.clone(),
            ..Default::default()
        };
        let _ = write_tags(&path_str, &tag_info);
    }
}
