//! Zero-Authentication Streaming Playlist & Album Parser
//!
//! Extracts complete tracklists (title, artist, album, duration, ISRC)
//! from public Spotify, Apple Music, YouTube Music, and local M3U/CSV files
//! without requiring developer accounts or user passwords.

use serde::{Deserialize, Serialize};
use std::path::Path;

mod apple_music;
mod spotify;
mod youtube;

#[cfg(test)]
mod tests;

pub use apple_music::*;
pub use spotify::*;
pub use youtube::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StreamingService {
    Spotify,
    AppleMusic,
    YouTubeMusic,
    LocalM3u,
    #[default]
    Unknown,
}

impl StreamingService {
    pub fn detect(url: &str) -> Self {
        let trimmed = url.trim().to_lowercase();
        if trimmed.contains("spotify.com/playlist/")
            || trimmed.contains("spotify.com/album/")
            || trimmed.contains("spotify.com/track/")
            || trimmed.contains("spotify.link/")
            || trimmed.contains("spoti.fi/")
            || trimmed.starts_with("spotify:")
        {
            StreamingService::Spotify
        } else if trimmed.contains("music.apple.com/") || trimmed.contains("itunes.apple.com/") {
            StreamingService::AppleMusic
        } else if trimmed.contains("music.youtube.com/playlist")
            || trimmed.contains("music.youtube.com/browse/vl")
            || trimmed.contains("youtube.com/playlist")
            || ((trimmed.contains("youtube.com/watch")
                || trimmed.contains("music.youtube.com/watch"))
                && trimmed.contains("list="))
            || (trimmed.contains("youtu.be/") && trimmed.contains("list="))
            || trimmed.contains("youtu.be/")
        {
            StreamingService::YouTubeMusic
        } else if trimmed.ends_with(".m3u")
            || trimmed.ends_with(".m3u8")
            || trimmed.ends_with(".csv")
            || trimmed.starts_with("#extm3u")
        {
            StreamingService::LocalM3u
        } else {
            StreamingService::Unknown
        }
    }

    pub fn is_playlist_url(url: &str) -> bool {
        let trimmed = url.trim().to_lowercase();
        if trimmed.is_empty() {
            return false;
        }
        match Self::detect(url) {
            StreamingService::Spotify
            | StreamingService::AppleMusic
            | StreamingService::LocalM3u => true,
            StreamingService::YouTubeMusic => {
                trimmed.contains("list=")
                    || trimmed.contains("/playlist")
                    || trimmed.contains("/browse/vl")
            }
            StreamingService::Unknown => false,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            StreamingService::Spotify => "Spotify",
            StreamingService::AppleMusic => "Apple Music",
            StreamingService::YouTubeMusic => "YouTube Music",
            StreamingService::LocalM3u => "Local M3U / CSV",
            StreamingService::Unknown => "Unknown Source",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedTrack {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_secs: Option<u64>,
    pub isrc: Option<String>,
    pub track_number: Option<u32>,
    pub cover_art_url: Option<String>,
    pub source_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedPlaylist {
    pub name: String,
    pub description: Option<String>,
    pub service: StreamingService,
    pub tracks: Vec<ParsedTrack>,
}

pub struct PlaylistParser {
    client: reqwest::Client,
}

impl Default for PlaylistParser {
    fn default() -> Self {
        Self::new()
    }
}

const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

impl PlaylistParser {
    pub fn new() -> Self {
        Self {
            client: crate::harvest::http::shared_client().clone(),
        }
    }

    pub(super) fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.client
            .get(url)
            .timeout(std::time::Duration::from_secs(12))
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
    }

    pub(super) fn post(&self, url: &str) -> reqwest::RequestBuilder {
        self.client
            .post(url)
            .timeout(std::time::Duration::from_secs(12))
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
    }

    /// Extract playlist tracks from any supported public streaming URL or local file path.
    pub async fn parse_url_or_path(&self, input: &str) -> Result<ParsedPlaylist, String> {
        let service = StreamingService::detect(input);
        match service {
            StreamingService::Spotify => self.parse_spotify(input).await,
            StreamingService::AppleMusic => self.parse_apple_music(input).await,
            StreamingService::YouTubeMusic => self.parse_youtube_music(input).await,
            StreamingService::LocalM3u => self.parse_local_file(input),
            StreamingService::Unknown => {
                // If it exists as a local file, try parsing as M3U/CSV
                if Path::new(input.trim()).exists() {
                    self.parse_local_file(input)
                } else {
                    Err(format!("Unrecognized streaming URL or unsupported format: '{}'. Supported: Spotify, Apple Music, YouTube Music playlists, and .m3u8/.csv files.", input))
                }
            }
        }
    }

    /// Parse local M3U / M3U8 or CSV file.
    pub fn parse_local_file(&self, path_or_content: &str) -> Result<ParsedPlaylist, String> {
        let path = Path::new(path_or_content.trim());
        let content = if path.exists() {
            std::fs::read_to_string(path)
                .map_err(|e| format!("Failed to read local playlist file: {}", e))?
        } else {
            path_or_content.to_string()
        };

        if content.contains("#EXTM3U")
            || path_or_content.ends_with(".m3u")
            || path_or_content.ends_with(".m3u8")
        {
            parse_m3u_text(
                &content,
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Local Playlist"),
            )
        } else {
            parse_csv_text(
                &content,
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("CSV Playlist"),
            )
        }
    }
}

/// Extract inner text of a `<script ... id="...">...</script>` block.
pub(super) fn extract_script_by_id<'a>(html: &'a str, id_val: &str) -> Option<&'a str> {
    let patterns = [format!("id=\"{}\"", id_val), format!("id='{}'", id_val)];
    for pat in &patterns {
        if let Some((_, post)) = html.split_once(pat.as_str()) {
            if let Some((_, after_gt)) = post.split_once('>') {
                if let Some((body, _)) = after_gt.split_once("</script>") {
                    return Some(body.trim());
                }
            }
        }
    }
    None
}

/// Decodes basic HTML entities returned in page titles & metadata.
pub(super) fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x27;", "'")
}

/// Extracts the clean page title from HTML `<title>` tag.
pub(super) fn extract_html_title(html: &str, default_title: &str) -> String {
    if let Some((_, r)) = html.split_once("<title>") {
        if let Some((t, _)) = r.split_once("</title>") {
            let cleaned = decode_html_entities(t.trim())
                .replace(" - Apple Music", "")
                .replace(" on Apple Music", "")
                .replace("‎", "")
                .trim()
                .to_string();
            if !cleaned.is_empty() {
                return cleaned;
            }
        }
    }
    default_title.to_string()
}

/// Parse standard extended M3U text (`#EXTM3U`, `#EXTINF:seconds,Artist - Title`).
pub fn parse_m3u_text(content: &str, playlist_name: &str) -> Result<ParsedPlaylist, String> {
    let mut tracks = Vec::new();
    let mut current_duration = None;
    let mut current_artist = String::new();
    let mut current_title = String::new();

    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("#EXTM3U") {
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix("#EXTINF:") {
            if let Some((dur_str, meta)) = rest.split_once(',') {
                current_duration = dur_str
                    .trim()
                    .parse::<i64>()
                    .ok()
                    .filter(|&d| d > 0)
                    .map(|d| d as u64);
                if let Some((artist, title)) = meta.split_once(" - ") {
                    current_artist = artist.trim().to_string();
                    current_title = title.trim().to_string();
                } else {
                    current_artist = "Unknown Artist".to_string();
                    current_title = meta.trim().to_string();
                }
            }
        } else if !trimmed.starts_with('#') {
            // File line
            let title = if current_title.is_empty() {
                Path::new(trimmed)
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(trimmed)
                    .to_string()
            } else {
                current_title.clone()
            };
            let artist = if current_artist.is_empty() {
                "Unknown Artist".to_string()
            } else {
                current_artist.clone()
            };

            tracks.push(ParsedTrack {
                title,
                artist,
                album: playlist_name.to_string(),
                duration_secs: current_duration,
                isrc: None,
                track_number: Some((tracks.len() + 1) as u32),
                cover_art_url: None,
                source_url: Some(trimmed.to_string()),
            });

            current_duration = None;
            current_artist.clear();
            current_title.clear();
        }
    }

    if tracks.is_empty() {
        return Err("No tracks found in M3U content.".to_string());
    }

    Ok(ParsedPlaylist {
        name: playlist_name.to_string(),
        description: None,
        service: StreamingService::LocalM3u,
        tracks,
    })
}

/// Parse basic CSV text (`Title,Artist,Album` or `Track,Artist,Album`).
pub fn parse_csv_text(content: &str, playlist_name: &str) -> Result<ParsedPlaylist, String> {
    let mut tracks = Vec::new();
    let mut lines = content.lines();

    // Check header
    let first_line = lines.next().unwrap_or("");
    let is_header =
        first_line.to_lowercase().contains("title") || first_line.to_lowercase().contains("artist");

    let data_lines: Box<dyn Iterator<Item = &str>> = if is_header {
        Box::new(lines)
    } else {
        Box::new(std::iter::once(first_line).chain(lines))
    };

    for line in data_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let parts: Vec<&str> = trimmed
            .split(',')
            .map(|s| s.trim().trim_matches('"'))
            .collect();
        if parts.is_empty() {
            continue;
        }

        let (title, artist, album) = match parts.len() {
            1 => (
                parts[0].to_string(),
                "Unknown Artist".to_string(),
                playlist_name.to_string(),
            ),
            2 => (
                parts[0].to_string(),
                parts[1].to_string(),
                playlist_name.to_string(),
            ),
            _ => (
                parts[0].to_string(),
                parts[1].to_string(),
                parts[2].to_string(),
            ),
        };

        tracks.push(ParsedTrack {
            title,
            artist,
            album,
            duration_secs: None,
            isrc: None,
            track_number: Some((tracks.len() + 1) as u32),
            cover_art_url: None,
            source_url: None,
        });
    }

    if tracks.is_empty() {
        return Err("No tracks found in CSV content.".to_string());
    }

    Ok(ParsedPlaylist {
        name: playlist_name.to_string(),
        description: None,
        service: StreamingService::LocalM3u,
        tracks,
    })
}
