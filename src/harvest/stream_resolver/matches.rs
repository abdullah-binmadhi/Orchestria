//! Playback source labels and alternative recording search results.

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Selectable recording candidate returned when a user asks for another playback match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamMatchCandidate {
    pub id: String,
    pub title: String,
    pub uploader: String,
    pub duration_secs: Option<u32>,
    pub url: String,
    pub source_label: String,
}

/// Distinguishes where the *audio bytes* came from (`playback_source`) versus the playlist
/// origin service (Spotify, Apple Music, etc.), plus a human-readable `matched_recording`.
pub fn describe_playback_source(query: &str, path: &Path, from_cache: bool) -> (String, String) {
    let file_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Unknown")
        .strip_prefix("orchestria_stream_")
        .unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Unknown")
        })
        .to_string();
    let lower_q = query.to_ascii_lowercase();
    let base_source = if lower_q.starts_with("http://") || lower_q.starts_with("https://") {
        if lower_q.contains("youtube.com") || lower_q.contains("youtu.be") {
            "YouTube Audio (yt-dlp)"
        } else {
            "Direct Stream URL (yt-dlp)"
        }
    } else if !lower_q.is_empty() {
        "YouTube Search (yt-dlp)"
    } else {
        "Local File"
    };
    let source = if from_cache {
        format!("{} · local cache", base_source)
    } else {
        base_source.to_string()
    };
    (source, file_stem)
}

/// Parses newline-delimited JSON objects emitted by `yt-dlp --dump-json --flat-playlist`.
pub fn parse_ytdlp_search_json_lines(stdout: &str) -> Vec<StreamMatchCandidate> {
    let mut out = Vec::new();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let id = v
            .get("id")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let title = v
            .get("title")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if title.is_empty() {
            continue;
        }
        let uploader = v
            .get("uploader")
            .or_else(|| v.get("channel"))
            .and_then(|x| x.as_str())
            .unwrap_or("Unknown uploader")
            .trim()
            .to_string();
        let duration_secs = v
            .get("duration")
            .and_then(|x| x.as_f64())
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| d.round() as u32);
        let url = v
            .get("webpage_url")
            .or_else(|| v.get("url"))
            .and_then(|x| x.as_str())
            .map(|s| {
                if s.starts_with("http://") || s.starts_with("https://") {
                    s.to_string()
                } else {
                    format!("https://www.youtube.com/watch?v={}", s)
                }
            })
            .filter(|u| !u.is_empty())
            .or_else(|| {
                if id.is_empty() {
                    None
                } else {
                    Some(format!("https://www.youtube.com/watch?v={}", id))
                }
            });
        let Some(url) = url else {
            continue;
        };
        out.push(StreamMatchCandidate {
            id,
            title,
            uploader,
            duration_secs,
            url,
            source_label: "YouTube Audio (yt-dlp)".to_string(),
        });
    }
    out
}
