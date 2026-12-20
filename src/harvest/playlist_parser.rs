//! Zero-Authentication Streaming Playlist & Album Parser
//!
//! Extracts complete tracklists (title, artist, album, duration, ISRC)
//! from public Spotify, Apple Music, YouTube Music, and local M3U/CSV files
//! without requiring developer accounts or user passwords.

use serde::{Deserialize, Serialize};
use std::path::Path;
use crate::harvest::title_cleaner::clean_title;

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
            || ((trimmed.contains("youtube.com/watch") || trimmed.contains("music.youtube.com/watch"))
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
            StreamingService::Spotify | StreamingService::AppleMusic | StreamingService::LocalM3u => true,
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

    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        self.client
            .get(url)
            .timeout(std::time::Duration::from_secs(12))
            .header(reqwest::header::USER_AGENT, BROWSER_USER_AGENT)
    }

    fn post(&self, url: &str) -> reqwest::RequestBuilder {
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

    /// Parse Spotify public playlist, album, or track via redirect resolution, embed payload,
    /// public Web API pagination, and Pathfinder GraphQL fallback (zero login/app required).
    pub async fn parse_spotify(&self, url: &str) -> Result<ParsedPlaylist, String> {
        let trimmed = url.trim();
        let lower = trimmed.to_lowercase();
        let resolved_url = if lower.contains("spotify.link/") || lower.contains("spoti.fi/") {
            match self.get(trimmed).send().await {
                Ok(resp) => resp.url().as_str().to_string(),
                Err(e) => return Err(format!("Could not expand Spotify short link: {}", e)),
            }
        } else {
            trimmed.to_string()
        };

        let embed_url = to_spotify_embed_url(&resolved_url)?;
        let resp = self
            .get(&embed_url)
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .map_err(|e| format!("Spotify embed request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!("Spotify returned HTTP error status {}", resp.status()));
        }

        let html = resp.text().await.map_err(|e| format!("Failed to read Spotify response: {}", e))?;
        let (mut playlist, access_token) = parse_spotify_embed_html_with_token(&html)?;

        // For playlists, paginate via Web API first (most reliable), then Pathfinder fallback.
        // Always keep whichever source returns more tracks so embed tracks are never lost.
        if let (Some(token), Some((etype, eid))) = (access_token.as_deref(), extract_spotify_id_and_type(&resolved_url)) {
            if etype == "playlist" {
                let mut best_tracks = playlist.tracks.clone();
                if let Ok(web_tracks) = self.fetch_spotify_web_api_tracks(&eid, token, &playlist.name).await {
                    if web_tracks.len() > best_tracks.len() {
                        best_tracks = web_tracks;
                    }
                }
                if best_tracks.len() <= playlist.tracks.len() && playlist.tracks.len() >= 95 {
                    if let Ok(pf_tracks) = self.fetch_spotify_pathfinder_tracks(&eid, token).await {
                        if pf_tracks.len() > best_tracks.len() {
                            best_tracks = pf_tracks;
                        }
                    }
                }
                playlist.tracks = best_tracks;
            }
        }

        if playlist.tracks.is_empty() {
            return Err("No tracks found in this Spotify link. Make sure the playlist is Public.".to_string());
        }

        Ok(playlist)
    }

    /// Paginates all tracks of a public Spotify playlist via the official Web API endpoint
    /// using the anonymous session Bearer token from the embed page (no user login needed).
    pub async fn fetch_spotify_web_api_tracks(
        &self,
        playlist_id: &str,
        access_token: &str,
        fallback_album: &str,
    ) -> Result<Vec<ParsedTrack>, String> {
        let mut all_tracks = Vec::new();
        let mut next_url = Some(format!(
            "https://api.spotify.com/v1/playlists/{}/tracks?limit=100&offset=0",
            playlist_id
        ));
        let mut pages = 0usize;

        while let Some(url) = next_url.take() {
            pages += 1;
            if pages > 25 {
                break; // Cap at 2,500 tracks to keep scraping snappy
            }
            let resp = self
                .get(&url)
                .header("Authorization", format!("Bearer {}", access_token))
                .header("Accept", "application/json")
                .send()
                .await
                .map_err(|e| format!("Spotify Web API request failed: {}", e))?;

            if !resp.status().is_success() {
                return Err(format!("Spotify Web API returned HTTP {}", resp.status()));
            }

            let body = resp
                .text()
                .await
                .map_err(|e| format!("Failed to read Spotify Web API body: {}", e))?;
            let (mut page_tracks, next) =
                parse_spotify_web_api_tracks_json(&body, fallback_album, all_tracks.len())?;
            all_tracks.append(&mut page_tracks);
            next_url = next;
        }

        Ok(all_tracks)
    }

    /// Fetches all tracks for a Spotify playlist using Spotify Web Pathfinder GraphQL with automatic pagination.
    pub async fn fetch_spotify_pathfinder_tracks(
        &self,
        playlist_id: &str,
        access_token: &str,
    ) -> Result<Vec<ParsedTrack>, String> {
        let mut all_tracks = Vec::new();
        let mut offset = 0;
        let limit = 100;
        let sha256_hash = "7982b11e21535cd2594badc40030b745671b61a1fa66766e569d45e6364f3422";
        let endpoint = "https://api-partner.spotify.com/pathfinder/v1/query";

        loop {
            let payload = serde_json::json!({
                "variables": {
                    "uri": format!("spotify:playlist:{}", playlist_id),
                    "offset": offset,
                    "limit": limit,
                    "enableWatchFeedEntrypoint": false
                },
                "operationName": "fetchPlaylist",
                "extensions": {
                    "persistedQuery": {
                        "version": 1,
                        "sha256Hash": sha256_hash
                    }
                }
            });

            let resp = self
                .post(endpoint)
                .header("Authorization", format!("Bearer {}", access_token))
                .header("Content-Type", "application/json")
                .header("Origin", "https://open.spotify.com")
                .header("Referer", "https://open.spotify.com/")
                .json(&payload)
                .send()
                .await
                .map_err(|e| format!("Spotify Pathfinder request failed: {}", e))?;

            if !resp.status().is_success() {
                return Err(format!("Spotify Pathfinder returned HTTP {}", resp.status()));
            }

            let json_val: serde_json::Value = resp
                .json()
                .await
                .map_err(|e| format!("Failed to parse Spotify Pathfinder response: {}", e))?;

            let playlist_obj = json_val
                .pointer("/data/playlistV2")
                .ok_or_else(|| "Missing playlistV2 in Pathfinder response".to_string())?;

            let total_count = playlist_obj
                .pointer("/content/totalCount")
                .and_then(|t| t.as_u64())
                .unwrap_or(0);

            let items = playlist_obj
                .pointer("/content/items")
                .and_then(|i| i.as_array())
                .ok_or_else(|| "Missing items in Pathfinder response".to_string())?;

            if items.is_empty() {
                break;
            }

            for item in items {
                if let Some(t) = item.pointer("/itemV2/data") {
                    let title = t.get("name").and_then(|s| s.as_str()).unwrap_or("Unknown Title").to_string();
                    let artist = t
                        .pointer("/artists/items")
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|artist_item| artist_item.pointer("/profile/name").and_then(|n| n.as_str()))
                                .collect::<Vec<_>>()
                                .join(", ")
                        })
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Unknown Artist".to_string());

                    let album = t
                        .pointer("/albumOfTrack/name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("Spotify Playlist")
                        .to_string();

                    let duration_secs = t
                        .pointer("/trackDuration/totalMilliseconds")
                        .and_then(|d| d.as_u64())
                        .map(|ms| ms / 1000);

                    let track_number = t.get("trackNumber").and_then(|n| n.as_u64()).map(|n| n as u32);
                    let cover_art_url = t
                        .pointer("/albumOfTrack/coverArt/sources/0/url")
                        .and_then(|s| s.as_str())
                        .map(|s| s.to_string());
                    let source_url = t.get("uri").and_then(|s| s.as_str()).map(|s| s.to_string());

                    all_tracks.push(ParsedTrack {
                        title,
                        artist,
                        album,
                        duration_secs,
                        isrc: None,
                        track_number: track_number.or(Some((all_tracks.len() + 1) as u32)),
                        cover_art_url,
                        source_url,
                    });
                }
            }

            offset += items.len();
            if offset >= total_count as usize || items.len() < limit {
                break;
            }
        }

        Ok(all_tracks)
    }

    /// Parse Apple Music public playlist or album via multi-stage zero-app scraping:
    /// 1. Modern SSR JSON (`<script id="serialized-server-data">`)
    /// 2. Schema.org JSON-LD (`MusicPlaylist` / `MusicAlbum`)
    /// 3. iTunes Lookup API (for catalog albums & songs)
    /// 4. Legacy HTML row parser fallback
    pub async fn parse_apple_music(&self, url: &str) -> Result<ParsedPlaylist, String> {
        let is_playlist_url = url.to_lowercase().contains("/playlist/");

        // For album/song catalog links, fast iTunes Lookup API works great and returns exact track metadata
        if !is_playlist_url {
            if let Some(id) = extract_apple_music_id(url) {
                let lookup_url = format!("https://itunes.apple.com/lookup?id={}&entity=song", id);
                if let Ok(resp) = self.get(&lookup_url).send().await {
                    if resp.status().is_success() {
                        if let Ok(text) = resp.text().await {
                            if let Ok(parsed) = parse_itunes_lookup_json(&text) {
                                if !parsed.tracks.is_empty() {
                                    return Ok(parsed);
                                }
                            }
                        }
                    }
                }
            }
        }

        // Fetch public Apple Music web page (handles playlists pl.u-..., curated playlists, and albums)
        let resp = self
            .get(url.trim())
            .header("Accept", "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8")
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .map_err(|e| format!("Apple Music request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "Apple Music returned HTTP {}. Make sure the playlist is shared publicly.",
                resp.status()
            ));
        }

        let html = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read Apple Music response: {}", e))?;

        // Multi-stage HTML extraction (serialized-server-data -> JSON-LD -> legacy rows)
        if let Ok(parsed) = parse_apple_music_html(&html) {
            if !parsed.tracks.is_empty() {
                return Ok(parsed);
            }
        }

        // Last-resort iTunes Lookup if URL had a numeric catalog ID
        if let Some(id) = extract_apple_music_id(url) {
            let lookup_url = format!("https://itunes.apple.com/lookup?id={}&entity=song", id);
            if let Ok(resp) = self.get(&lookup_url).send().await {
                if resp.status().is_success() {
                    if let Ok(text) = resp.text().await {
                        if let Ok(parsed) = parse_itunes_lookup_json(&text) {
                            if !parsed.tracks.is_empty() {
                                return Ok(parsed);
                            }
                        }
                    }
                }
            }
        }

        Err("Could not extract tracks from Apple Music link. Make sure the playlist is Public (not Private).".to_string())
    }

    /// Parse YouTube or YouTube Music playlist anonymously (zero browser cookies, zero app needed):
    /// 1. Normalize watch/browse URLs to canonical playlist URL
    /// 2. Anonymous `yt-dlp --flat-playlist -J` (isolated `TMPDIR`)
    /// 3. Pure-HTTP `ytInitialData` JSON scraper fallback (works even without yt-dlp!)
    /// 4. Pure-HTTP YouTube Innertube `browse` API fallback (`VL<list_id>`)
    pub async fn parse_youtube_music(&self, url: &str) -> Result<ParsedPlaylist, String> {
        let canonical = normalize_youtube_playlist_url(url);

        // Stage 1: Anonymous yt-dlp (isolated TMPDIR, no browser cookie DB lockups!)
        let mut cmd = crate::harvest::yt_dlp::build_ytdlp_tokio_command();
        if let Ok(output) = cmd
            .arg("--flat-playlist")
            .arg("-J")
            .arg("--no-warnings")
            .arg("--no-playlist-reverse")
            .arg(&canonical)
            .output()
            .await
        {
            if output.status.success() {
                let json_text = String::from_utf8_lossy(&output.stdout);
                if let Ok(parsed) = parse_yt_dlp_json(&json_text) {
                    if !parsed.tracks.is_empty() {
                        return Ok(parsed);
                    }
                }
            }
        }

        // Stage 2: Pure-HTTP ytInitialData JSON scraper (zero external binary needed!)
        if let Ok(resp) = self
            .get(&canonical)
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cookie", "CONSENT=YES+cb.20230531-04-p0.en+FX+908")
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Ok(html) = resp.text().await {
                    if let Ok(parsed) = parse_youtube_initial_data_html(&html) {
                        if !parsed.tracks.is_empty() {
                            return Ok(parsed);
                        }
                    }
                }
            }
        }

        // Stage 3: Pure-HTTP YouTube Innertube browse fallback (`VL<list_id>`)
        if let Some(list_id) = extract_youtube_list_id(&canonical) {
            let browse_id = if list_id.starts_with("VL") {
                list_id
            } else {
                format!("VL{}", list_id)
            };
            let payload = serde_json::json!({
                "context": {
                    "client": {
                        "clientName": "WEB",
                        "clientVersion": "2.20250101.00.00",
                        "hl": "en",
                        "gl": "US"
                    }
                },
                "browseId": browse_id
            });
            if let Ok(resp) = self
                .post("https://www.youtube.com/youtubei/v1/browse")
                .header("Content-Type", "application/json")
                .header("Accept-Language", "en-US,en;q=0.9")
                .json(&payload)
                .send()
                .await
            {
                if resp.status().is_success() {
                    if let Ok(root) = resp.json::<serde_json::Value>().await {
                        if let Ok(parsed) = parse_youtube_initial_data_json(&root, "YouTube Playlist") {
                            if !parsed.tracks.is_empty() {
                                return Ok(parsed);
                            }
                        }
                    }
                }
            }
        }

        Err(
            "No public tracks found on this YouTube playlist. If it is Private, set it to 'Unlisted' or 'Public' in YouTube and paste again (no login needed!).".to_string(),
        )
    }

    /// Parse local M3U / M3U8 or CSV file.
    pub fn parse_local_file(&self, path_or_content: &str) -> Result<ParsedPlaylist, String> {
        let path = Path::new(path_or_content.trim());
        let content = if path.exists() {
            std::fs::read_to_string(path).map_err(|e| format!("Failed to read local playlist file: {}", e))?
        } else {
            path_or_content.to_string()
        };

        if content.contains("#EXTM3U") || path_or_content.ends_with(".m3u") || path_or_content.ends_with(".m3u8") {
            parse_m3u_text(&content, path.file_stem().and_then(|s| s.to_str()).unwrap_or("Local Playlist"))
        } else {
            parse_csv_text(&content, path.file_stem().and_then(|s| s.to_str()).unwrap_or("CSV Playlist"))
        }
    }
}

/// Extracts Spotify entity type ("playlist", "album", "track") and ID from URL or URI.
pub fn extract_spotify_id_and_type(url: &str) -> Option<(String, String)> {
    let clean = url.split('?').next().unwrap_or(url).trim();
    if clean.starts_with("spotify:") {
        let parts: Vec<&str> = clean.split(':').collect();
        if parts.len() >= 3 {
            return Some((parts[1].to_string(), parts[2].to_string()));
        }
    }
    if let Some((_, rest)) = clean.split_once("spotify.com/") {
        let parts: Vec<&str> = rest.split('/').filter(|p| !p.is_empty()).collect();
        let offset = if parts.first().map(|p| p.starts_with("intl-")).unwrap_or(false) { 1 } else { 0 };
        if parts.len() >= offset + 2 {
            return Some((parts[offset].to_string(), parts[offset + 1].to_string()));
        }
    }
    None
}

/// Helper to convert standard Spotify playlist/album URLs into embed URLs.
pub fn to_spotify_embed_url(url: &str) -> Result<String, String> {
    if let Some((entity_type, id)) = extract_spotify_id_and_type(url) {
        return Ok(format!("https://open.spotify.com/embed/{}/{}", entity_type, id));
    }

    let clean = url.split('?').next().unwrap_or(url).trim();
    if clean.contains("/embed/") {
        return Ok(clean.to_string());
    }

    Err(format!("Could not extract Spotify entity ID from URL: {}", url))
}

/// Minimal zero-dependency RFC 4648 base64 decoder (used for Spotify `initial-state` embed fallback).
fn decode_base64_str(input: &str) -> Option<String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    String::from_utf8(out).ok()
}

/// Extract inner text of a `<script ... id="...">...</script>` block.
fn extract_script_by_id<'a>(html: &'a str, id_val: &str) -> Option<&'a str> {
    let patterns = [
        format!("id=\"{}\"", id_val),
        format!("id='{}'", id_val),
    ];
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

/// Parse Spotify embed HTML looking for `__NEXT_DATA__` or base64 `initial-state` payload,
/// returning both the parsed playlist and the anonymous session access token (if available).
pub fn parse_spotify_embed_html_with_token(html: &str) -> Result<(ParsedPlaylist, Option<String>), String> {
    if let Some(json_str) = extract_script_by_id(html, "__NEXT_DATA__") {
        let playlist = parse_spotify_embed_json(json_str)?;
        let token = serde_json::from_str::<serde_json::Value>(json_str)
            .ok()
            .and_then(|v| {
                v.pointer("/props/pageProps/state/settings/session/accessToken")
                    .or_else(|| v.pointer("/props/pageProps/session/accessToken"))
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string())
            });
        return Ok((playlist, token));
    }

    if let Some(b64_str) = extract_script_by_id(html, "initial-state") {
        if let Some(decoded) = decode_base64_str(b64_str) {
            let playlist = parse_spotify_embed_json(&decoded)?;
            let token = serde_json::from_str::<serde_json::Value>(&decoded)
                .ok()
                .and_then(|v| {
                    v.pointer("/settings/session/accessToken")
                        .or_else(|| v.pointer("/session/accessToken"))
                        .and_then(|t| t.as_str())
                        .map(|s| s.to_string())
                });
            return Ok((playlist, token));
        }
    }

    Err("Could not find Spotify embed JSON payload in page.".to_string())
}

/// Parse Spotify embed HTML looking for the `__NEXT_DATA__` or `initial-state` script tag.
pub fn parse_spotify_embed_html(html: &str) -> Result<ParsedPlaylist, String> {
    parse_spotify_embed_html_with_token(html).map(|(p, _)| p)
}

/// Parse one page of Spotify Web API `/v1/playlists/{id}/tracks` JSON.
pub fn parse_spotify_web_api_tracks_json(
    json_str: &str,
    fallback_album: &str,
    offset_start: usize,
) -> Result<(Vec<ParsedTrack>, Option<String>), String> {
    let v: serde_json::Value =
        serde_json::from_str(json_str).map_err(|e| format!("Spotify Web API JSON error: {}", e))?;
    let items = v
        .get("items")
        .and_then(|i| i.as_array())
        .ok_or_else(|| "Missing items array in Spotify Web API response".to_string())?;

    let mut tracks = Vec::new();
    for item in items {
        let Some(track_obj) = item.get("track").filter(|t| t.is_object()) else {
            continue;
        };
        let title = track_obj
            .get("name")
            .and_then(|s| s.as_str())
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or("Unknown Title")
            .to_string();
        let artist = track_obj
            .get("artists")
            .and_then(|a| a.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let album = track_obj
            .pointer("/album/name")
            .and_then(|s| s.as_str())
            .unwrap_or(fallback_album)
            .to_string();
        let duration_secs = track_obj
            .get("duration_ms")
            .and_then(|d| d.as_u64())
            .map(|ms| ms / 1000);
        let isrc = track_obj
            .pointer("/external_ids/isrc")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
        let cover_art_url = track_obj
            .pointer("/album/images/0/url")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
        let source_url = track_obj
            .pointer("/external_urls/spotify")
            .or_else(|| track_obj.get("uri"))
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());

        tracks.push(ParsedTrack {
            title,
            artist,
            album,
            duration_secs,
            isrc,
            track_number: Some((offset_start + tracks.len() + 1) as u32),
            cover_art_url,
            source_url,
        });
    }

    let next_url = v
        .get("next")
        .and_then(|n| n.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());

    Ok((tracks, next_url))
}

/// Parse Spotify JSON payload from embed script (`__NEXT_DATA__` or `initial-state`).
pub fn parse_spotify_embed_json(json_str: &str) -> Result<ParsedPlaylist, String> {
    let v: serde_json::Value = serde_json::from_str(json_str).map_err(|e| format!("Spotify JSON parse error: {}", e))?;

    let entity = v
        .pointer("/props/pageProps/state/data/entity")
        .or_else(|| v.pointer("/props/pageProps/data/entity"))
        .or_else(|| v.pointer("/props/pageProps/entity"))
        .or_else(|| v.pointer("/data/entity"))
        .ok_or_else(|| "Missing entity in Spotify payload".to_string())?;

    let name = entity
        .get("name")
        .or_else(|| entity.get("title"))
        .and_then(|s| s.as_str())
        .unwrap_or("Spotify Playlist")
        .to_string();

    let description = entity.get("description").and_then(|s| s.as_str()).map(|s| s.to_string());

    let mut tracks = Vec::new();
    if let Some(track_list) = entity.get("trackList").and_then(|t| t.as_array()) {
        for (i, item) in track_list.iter().enumerate() {
            let raw_title = item.get("title").and_then(|s| s.as_str()).unwrap_or("Unknown Title").trim();

            let artist_from_arr = item.get("artists").and_then(|arr| arr.as_array()).map(|arr| {
                arr.iter().filter_map(|a| a.get("name").and_then(|n| n.as_str())).collect::<Vec<_>>().join(", ")
            }).filter(|s| !s.is_empty());

            let artist_from_str = item
                .get("subtitle")
                .or_else(|| item.get("artist"))
                .and_then(|s| s.as_str())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("various artists"));

            let cleaned_meta = clean_title(raw_title);
            let (artist, title) = if let Some(a) = artist_from_arr {
                (a, cleaned_meta.title)
            } else if let Some(a) = artist_from_str {
                (a.to_string(), cleaned_meta.title)
            } else if let Some(ref a) = cleaned_meta.artist {
                (a.clone(), cleaned_meta.title)
            } else {
                ("Unknown Artist".to_string(), cleaned_meta.title)
            };

            let album = item
                .get("album")
                .and_then(|a| a.get("name").or_else(|| a.get("title")))
                .and_then(|s| s.as_str())
                .unwrap_or(&name)
                .to_string();

            let duration_secs = item.get("duration").and_then(|d| d.as_u64()).map(|ms| ms / 1000);
            let isrc = item.get("isrc").and_then(|s| s.as_str()).map(|s| s.to_string());
            let source_url = item.get("uri").and_then(|s| s.as_str()).map(|s| s.to_string());

            tracks.push(ParsedTrack {
                title,
                artist,
                album,
                duration_secs,
                isrc,
                track_number: Some((i + 1) as u32),
                cover_art_url: None,
                source_url,
            });
        }
    } else if entity.get("type").and_then(|t| t.as_str()) == Some("track") {
        // Support single Spotify /track/{id} embed links cleanly
        let artist = entity
            .get("artists")
            .and_then(|arr| arr.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .filter(|s| !s.is_empty())
            .or_else(|| entity.get("subtitle").and_then(|s| s.as_str()).map(|s| s.to_string()))
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let duration_secs = entity.get("duration").and_then(|d| d.as_u64()).map(|ms| ms / 1000);
        let source_url = entity.get("uri").and_then(|s| s.as_str()).map(|s| s.to_string());
        tracks.push(ParsedTrack {
            title: name.clone(),
            artist,
            album: name.clone(),
            duration_secs,
            isrc: None,
            track_number: Some(1),
            cover_art_url: None,
            source_url,
        });
    }

    Ok(ParsedPlaylist {
        name,
        description,
        service: StreamingService::Spotify,
        tracks,
    })
}

/// Extracts numeric catalog ID from Apple Music URL (supports modern trailing numeric IDs, `?i=`, and legacy `/id`).
pub fn extract_apple_music_id(url: &str) -> Option<String> {
    // 1. Query param `?i=1702945792` or `&i=1702945792` (specific song in album)
    if let Some((_, query)) = url.split_once('?') {
        for pair in query.split('&') {
            if let Some(val) = pair.strip_prefix("i=") {
                let digits: String = val.chars().take_while(|c| c.is_ascii_digit()).collect();
                if digits.len() >= 5 {
                    return Some(digits);
                }
            }
        }
    }

    let clean = url.split('?').next().unwrap_or(url).trim_end_matches('/');
    // 2. Legacy `/id1234567890`
    if let Some((_, id_part)) = clean.rsplit_once("/id") {
        let digits: String = id_part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 5 {
            return Some(digits);
        }
    }
    // 3. Legacy `/i=1234567890`
    if let Some((_, id_part)) = clean.rsplit_once("/i=") {
        let digits: String = id_part.chars().take_while(|c| c.is_ascii_digit()).collect();
        if digits.len() >= 5 {
            return Some(digits);
        }
    }
    // 4. Modern Apple Music album/song URL: `https://music.apple.com/us/album/census-designated/1702945791`
    if let Some(last_seg) = clean.rsplit('/').next() {
        if last_seg.len() >= 5 && last_seg.chars().all(|c| c.is_ascii_digit()) {
            return Some(last_seg.to_string());
        }
    }
    None
}

/// Parses Apple Music / iTunes lookup JSON.
pub fn parse_itunes_lookup_json(json_str: &str) -> Result<ParsedPlaylist, String> {
    let v: serde_json::Value = serde_json::from_str(json_str).map_err(|e| format!("iTunes lookup JSON error: {}", e))?;

    let results = v.get("results").and_then(|r| r.as_array()).ok_or_else(|| "Missing results array in iTunes response".to_string())?;

    if results.is_empty() {
        return Err("No tracks found in iTunes lookup".to_string());
    }

    let playlist_name = results[0]
        .get("collectionName")
        .and_then(|s| s.as_str())
        .unwrap_or("Apple Music Collection")
        .to_string();

    let mut tracks = Vec::new();
    for (i, item) in results.iter().enumerate() {
        if item.get("wrapperType").and_then(|s| s.as_str()) == Some("collection") {
            continue;
        }

        let title = item.get("trackName").and_then(|s| s.as_str()).unwrap_or("Unknown Title").to_string();
        let artist = item.get("artistName").and_then(|s| s.as_str()).unwrap_or("Unknown Artist").to_string();
        let album = item.get("collectionName").and_then(|s| s.as_str()).unwrap_or(&playlist_name).to_string();
        let duration_secs = item.get("trackTimeMillis").and_then(|m| m.as_u64()).map(|ms| ms / 1000);
        let track_number = item.get("trackNumber").and_then(|n| n.as_u64()).map(|n| n as u32).unwrap_or((i + 1) as u32);
        let cover_art_url = item.get("artworkUrl100").and_then(|s| s.as_str()).map(|s| s.to_string());

        tracks.push(ParsedTrack {
            title,
            artist,
            album,
            duration_secs,
            isrc: None,
            track_number: Some(track_number),
            cover_art_url,
            source_url: None,
        });
    }

    Ok(ParsedPlaylist {
        name: playlist_name,
        description: None,
        service: StreamingService::AppleMusic,
        tracks,
    })
}

/// Decodes basic HTML entities returned in page titles & metadata.
fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#x27;", "'")
}

/// Extracts the clean page title from HTML `<title>` tag.
fn extract_html_title(html: &str, default_title: &str) -> String {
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

/// Parses ISO-8601 duration strings like `"PT4M12S"`, `"PT1H2M3S"`, `"PT45S"` into seconds.
fn parse_iso8601_duration_secs(dur: &str) -> Option<u64> {
    let s = dur.trim().strip_prefix("PT")?;
    let mut total = 0u64;
    let mut num = String::new();
    for ch in s.chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
        } else if let Ok(v) = num.parse::<u64>() {
            match ch {
                'H' | 'h' => total += v * 3600,
                'M' | 'm' => total += v * 60,
                'S' | 's' => total += v,
                _ => {}
            }
            num.clear();
        }
    }
    if total > 0 { Some(total) } else { None }
}

/// Stage 1 Apple Music parser: extracts tracks from modern `<script id="serialized-server-data">` SSR JSON.
pub fn parse_apple_music_serialized_server_data(html: &str) -> Result<ParsedPlaylist, String> {
    let json_str = extract_script_by_id(html, "serialized-server-data")
        .ok_or_else(|| "No serialized-server-data script in Apple Music page".to_string())?;
    let root: serde_json::Value = serde_json::from_str(json_str)
        .map_err(|e| format!("Apple Music serialized-server-data JSON error: {}", e))?;

    let mut playlist_name = extract_html_title(html, "Apple Music Playlist");
    let mut tracks: Vec<ParsedTrack> = Vec::new();
    let mut seen: std::collections::HashSet<(String, String)> = std::collections::HashSet::new();

    fn walk_apple_json(
        val: &serde_json::Value,
        playlist_name: &mut String,
        tracks: &mut Vec<ParsedTrack>,
        seen: &mut std::collections::HashSet<(String, String)>,
    ) {
        match val {
            serde_json::Value::Array(arr) => {
                for item in arr {
                    walk_apple_json(item, playlist_name, tracks, seen);
                }
            }
            serde_json::Value::Object(map) => {
                // Capture playlist/album header title when present
                let is_header = map
                    .get("itemKind")
                    .and_then(|v| v.as_str())
                    .map(|k| k == "playlistDetailHeader" || k == "albumDetailHeader")
                    .unwrap_or(false);
                if is_header {
                    if let Some(t) = map.get("title").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                        *playlist_name = t.trim().to_string();
                    }
                }

                // Detect modern Apple Music song lockup objects
                let item_kind = map.get("itemKind").and_then(|v| v.as_str()).unwrap_or("");
                let content_kind = val
                    .pointer("/contentDescriptor/kind")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let is_song_lockup = item_kind == "trackLockup"
                    || item_kind == "song"
                    || content_kind == "song"
                    || (map.contains_key("title")
                        && (map.contains_key("duration") || map.contains_key("durationInMillis"))
                        && (map.contains_key("artistName") || map.contains_key("subtitleLinks")));

                if is_song_lockup {
                    if let Some(raw_title) = map.get("title").and_then(|v| v.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty()) {
                        let artist = map
                            .get("artistName")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                map.get("subtitleLinks")
                                    .and_then(|v| v.as_array())
                                    .map(|arr| {
                                        arr.iter()
                                            .filter_map(|l| l.get("title").and_then(|t| t.as_str()))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    })
                                    .filter(|s| !s.is_empty())
                            })
                            .unwrap_or_else(|| "Unknown Artist".to_string());

                        let album = map
                            .get("albumName")
                            .and_then(|v| v.as_str())
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                map.get("tertiaryLinks")
                                    .and_then(|v| v.as_array())
                                    .and_then(|arr| arr.first())
                                    .and_then(|l| l.get("title"))
                                    .and_then(|t| t.as_str())
                                    .map(|s| s.trim().to_string())
                            })
                            .unwrap_or_else(|| playlist_name.clone());

                        let duration_secs = map
                            .get("durationInMillis")
                            .or_else(|| map.get("duration"))
                            .and_then(|d| d.as_u64())
                            .map(|d| if d > 10_000 { d / 1000 } else { d });

                        let key = (raw_title.to_lowercase(), artist.to_lowercase());
                        if seen.insert(key) {
                            tracks.push(ParsedTrack {
                                title: raw_title.to_string(),
                                artist,
                                album,
                                duration_secs,
                                isrc: None,
                                track_number: Some((tracks.len() + 1) as u32),
                                cover_art_url: None,
                                source_url: None,
                            });
                        }
                    }
                }

                for (_, v) in map {
                    walk_apple_json(v, playlist_name, tracks, seen);
                }
            }
            _ => {}
        }
    }

    walk_apple_json(&root, &mut playlist_name, &mut tracks, &mut seen);

    if tracks.is_empty() {
        return Err("No tracks found in Apple Music serialized-server-data".to_string());
    }

    Ok(ParsedPlaylist {
        name: playlist_name,
        description: None,
        service: StreamingService::AppleMusic,
        tracks,
    })
}

/// Stage 2 Apple Music parser: extracts tracks from `<script type="application/ld+json">` schema.org JSON-LD.
pub fn parse_apple_music_json_ld(html: &str) -> Result<ParsedPlaylist, String> {
    let mut tracks: Vec<ParsedTrack> = Vec::new();
    let mut playlist_name = extract_html_title(html, "Apple Music Playlist");

    for block in html.split("application/ld+json").skip(1) {
        let Some((_, after_gt)) = block.split_once('>') else { continue };
        let Some((json_str, _)) = after_gt.split_once("</script>") else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str.trim()) else { continue };

        let ty = v.get("@type").and_then(|t| t.as_str()).unwrap_or("");
        if ty == "MusicPlaylist" || ty == "MusicAlbum" {
            if let Some(name) = v.get("name").and_then(|n| n.as_str()).filter(|s| !s.trim().is_empty()) {
                playlist_name = decode_html_entities(name.trim());
            }
            let default_artist = v
                .pointer("/byArtist/name")
                .or_else(|| v.pointer("/byArtist/0/name"))
                .and_then(|a| a.as_str())
                .unwrap_or("Unknown Artist");

            if let Some(arr) = v.get("track").and_then(|t| t.as_array()) {
                for (i, item) in arr.iter().enumerate() {
                    let Some(title) = item.get("name").and_then(|n| n.as_str()).map(|s| s.trim()).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    let artist = item
                        .pointer("/byArtist/name")
                        .or_else(|| item.pointer("/byArtist/0/name"))
                        .or_else(|| item.get("byArtist").and_then(|a| a.as_str()).map(|_| item.get("byArtist").unwrap()))
                        .and_then(|a| a.as_str())
                        .unwrap_or(default_artist);
                    let album = item
                        .pointer("/inAlbum/name")
                        .and_then(|a| a.as_str())
                        .unwrap_or(&playlist_name);
                    let duration_secs = item
                        .get("duration")
                        .and_then(|d| d.as_str())
                        .and_then(parse_iso8601_duration_secs);
                    tracks.push(ParsedTrack {
                        title: decode_html_entities(title),
                        artist: decode_html_entities(artist),
                        album: decode_html_entities(album),
                        duration_secs,
                        isrc: None,
                        track_number: Some((i + 1) as u32),
                        cover_art_url: None,
                        source_url: item.get("url").and_then(|u| u.as_str()).map(|s| s.to_string()),
                    });
                }
            }
        }
    }

    if tracks.is_empty() {
        return Err("No tracks found in Apple Music JSON-LD".to_string());
    }

    Ok(ParsedPlaylist {
        name: playlist_name,
        description: None,
        service: StreamingService::AppleMusic,
        tracks,
    })
}

/// Multi-stage Apple Music HTML parser: serialized-server-data -> JSON-LD -> legacy songs-list-row.
pub fn parse_apple_music_html(html: &str) -> Result<ParsedPlaylist, String> {
    if let Ok(parsed) = parse_apple_music_serialized_server_data(html) {
        if !parsed.tracks.is_empty() {
            return Ok(parsed);
        }
    }
    if let Ok(parsed) = parse_apple_music_json_ld(html) {
        if !parsed.tracks.is_empty() {
            return Ok(parsed);
        }
    }

    let title = extract_html_title(html, "Apple Music Playlist");

    let mut tracks = Vec::new();
    let song_markers = html.split("class=\"songs-list-row\"");
    for (i, block) in song_markers.skip(1).enumerate() {
        let track_title = if let Some((_, r)) = block.split_once("class=\"songs-list-row__song-name\">") {
            r.split_once('<').map(|(s, _)| decode_html_entities(s.trim())).unwrap_or_default()
        } else {
            continue;
        };

        if track_title.is_empty() {
            continue;
        }

        let artist_name = if let Some((_, r)) = block.split_once("class=\"songs-list-row__by-line\">") {
            r.split_once('<').map(|(s, _)| decode_html_entities(s.trim())).unwrap_or_else(|| "Unknown Artist".to_string())
        } else {
            "Unknown Artist".to_string()
        };

        tracks.push(ParsedTrack {
            title: track_title,
            artist: artist_name,
            album: title.clone(),
            duration_secs: None,
            isrc: None,
            track_number: Some((i + 1) as u32),
            cover_art_url: None,
            source_url: None,
        });
    }

    if tracks.is_empty() {
        return Err("Could not extract any tracks from Apple Music page.".to_string());
    }

    Ok(ParsedPlaylist {
        name: title,
        description: None,
        service: StreamingService::AppleMusic,
        tracks,
    })
}

/// Normalizes YouTube / YouTube Music playlist URLs (`watch?v=...&list=...`, `youtu.be/...?list=...`,
/// `music.youtube.com/browse/VL...`) into canonical `https://www.youtube.com/playlist?list=<ID>`.
pub fn normalize_youtube_playlist_url(url: &str) -> String {
    let trimmed = url.trim();
    if let Some((_, query)) = trimmed.split_once('?') {
        for pair in query.split('&') {
            if let Some(list_id) = pair.strip_prefix("list=") {
                let clean_id = list_id.split('#').next().unwrap_or(list_id).trim();
                if !clean_id.is_empty() {
                    return format!("https://www.youtube.com/playlist?list={}", clean_id);
                }
            }
        }
    }
    if let Some((_, after_vl)) = trimmed.split_once("/browse/VL") {
        let clean_id = after_vl.split(['?', '#', '/']).next().unwrap_or(after_vl).trim();
        if !clean_id.is_empty() {
            return format!("https://www.youtube.com/playlist?list={}", clean_id);
        }
    }
    trimmed.to_string()
}

/// Extracts a balanced JSON object starting at the first `{` in `s`.
fn extract_balanced_json_object(s: &str) -> Option<&str> {
    let start = s.find('{')?;
    let bytes = s.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    for (i, &b) in bytes[start..].iter().enumerate() {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(&s[start..start + i + 1]);
                }
            }
            _ => {}
        }
    }
    None
}

/// Extracts the `list=` playlist ID from a YouTube or YouTube Music URL.
pub fn extract_youtube_list_id(url: &str) -> Option<String> {
    let idx = url.find("list=")?;
    let rest = &url[idx + 5..];
    let id = rest.split(['&', '#', '/', ' ']).next().unwrap_or("").trim();
    if id.is_empty() {
        None
    } else {
        Some(id.to_string())
    }
}

/// Stage 2 pure-HTTP YouTube playlist scraper: extracts tracks directly from `var ytInitialData = {...};`
/// without needing `yt-dlp` or any browser cookies.
pub fn parse_youtube_initial_data_html(html: &str) -> Result<ParsedPlaylist, String> {
    let markers = [
        "var ytInitialData =",
        "window[\"ytInitialData\"] =",
        "ytInitialData =",
    ];
    let json_slice = markers
        .iter()
        .find_map(|m| html.split_once(m).and_then(|(_, rest)| extract_balanced_json_object(rest)))
        .ok_or_else(|| "No ytInitialData payload found in YouTube page".to_string())?;

    let root: serde_json::Value =
        serde_json::from_str(json_slice).map_err(|e| format!("ytInitialData JSON error: {}", e))?;

    let fallback_title = extract_html_title(html, "YouTube Playlist").replace(" - YouTube", "");
    parse_youtube_initial_data_json(&root, &fallback_title)
}

fn parse_youtube_duration_text(text: &str) -> Option<u64> {
    let parts: Vec<&str> = text.trim().split(':').collect();
    match parts.len() {
        2 => {
            let m = parts[0].parse::<u64>().ok()?;
            let s = parts[1].parse::<u64>().ok()?;
            Some(m * 60 + s)
        }
        3 => {
            let h = parts[0].parse::<u64>().ok()?;
            let m = parts[1].parse::<u64>().ok()?;
            let s = parts[2].parse::<u64>().ok()?;
            Some(h * 3600 + m * 60 + s)
        }
        _ => None,
    }
}

/// Extracts tracks from any YouTube or YouTube Music `ytInitialData` / Innertube `browse` JSON payload,
/// supporting `playlistVideoRenderer`, `playlistPanelVideoRenderer`, and `musicResponsiveListItemRenderer`.
pub fn parse_youtube_initial_data_json(
    root: &serde_json::Value,
    fallback_title: &str,
) -> Result<ParsedPlaylist, String> {
    let playlist_name = root
        .pointer("/metadata/playlistMetadataRenderer/title")
        .or_else(|| root.pointer("/header/playlistHeaderRenderer/title/simpleText"))
        .or_else(|| root.pointer("/header/pageHeaderRenderer/pageTitle"))
        .or_else(|| root.pointer("/header/musicDetailHeaderRenderer/title/runs/0/text"))
        .or_else(|| root.pointer("/header/musicResponsiveHeaderRenderer/title/runs/0/text"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title.to_string());

    let mut tracks: Vec<ParsedTrack> = Vec::new();
    let mut seen_ids: std::collections::HashSet<String> = std::collections::HashSet::new();

    fn push_yt_track(
        video_id: &str,
        raw_title: &str,
        explicit_artist: Option<&str>,
        duration_secs: Option<u64>,
        split_dash_title: bool,
        playlist_name: &str,
        tracks: &mut Vec<ParsedTrack>,
        seen_ids: &mut std::collections::HashSet<String>,
    ) {
        let raw_title = raw_title.trim();
        if raw_title.is_empty()
            || raw_title.eq_ignore_ascii_case("[Private video]")
            || raw_title.eq_ignore_ascii_case("[Deleted video]")
        {
            return;
        }
        let dedup_key = if !video_id.is_empty() {
            video_id.to_string()
        } else {
            raw_title.to_lowercase()
        };
        if !seen_ids.insert(dedup_key) {
            return;
        }
        let (artist, title) = if split_dash_title {
            if let Some((a, t)) = raw_title.split_once(" - ") {
                (a.trim().to_string(), t.trim().to_string())
            } else {
                let art = explicit_artist
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Unknown Artist");
                (art.trim_end_matches(" - Topic").to_string(), raw_title.to_string())
            }
        } else if let Some(art) = explicit_artist.map(str::trim).filter(|s| !s.is_empty()) {
            (art.trim_end_matches(" - Topic").to_string(), raw_title.to_string())
        } else if let Some((a, t)) = raw_title.split_once(" - ") {
            (a.trim().to_string(), t.trim().to_string())
        } else {
            ("Unknown Artist".to_string(), raw_title.to_string())
        };
        let source_url = if !video_id.is_empty() {
            Some(format!("https://www.youtube.com/watch?v={}", video_id))
        } else {
            None
        };
        tracks.push(ParsedTrack {
            title,
            artist,
            album: playlist_name.to_string(),
            duration_secs,
            isrc: None,
            track_number: Some((tracks.len() + 1) as u32),
            cover_art_url: None,
            source_url,
        });
    }

    fn walk_yt_json(
        val: &serde_json::Value,
        playlist_name: &str,
        tracks: &mut Vec<ParsedTrack>,
        seen_ids: &mut std::collections::HashSet<String>,
    ) {
        match val {
            serde_json::Value::Array(arr) => {
                for item in arr {
                    walk_yt_json(item, playlist_name, tracks, seen_ids);
                }
            }
            serde_json::Value::Object(map) => {
                if let Some(pvr_val) = map
                    .get("playlistVideoRenderer")
                    .or_else(|| map.get("playlistPanelVideoRenderer"))
                {
                    let video_id = pvr_val.get("videoId").and_then(|v| v.as_str()).unwrap_or("");
                    let raw_title = pvr_val
                        .pointer("/title/runs/0/text")
                        .or_else(|| pvr_val.pointer("/title/simpleText"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let uploader = pvr_val
                        .pointer("/shortBylineText/runs/0/text")
                        .or_else(|| pvr_val.pointer("/longBylineText/runs/0/text"))
                        .and_then(|v| v.as_str());
                    let duration_secs = pvr_val
                        .get("lengthSeconds")
                        .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()))
                        .or_else(|| {
                            pvr_val
                                .pointer("/lengthText/simpleText")
                                .and_then(|v| v.as_str())
                                .and_then(parse_youtube_duration_text)
                        });
                    push_yt_track(
                        video_id,
                        raw_title,
                        uploader,
                        duration_secs,
                        true,
                        playlist_name,
                        tracks,
                        seen_ids,
                    );
                } else if let Some(mrlir) = map.get("musicResponsiveListItemRenderer") {
                    let video_id = mrlir
                        .pointer("/playlistItemData/videoId")
                        .or_else(|| {
                            mrlir.pointer("/overlay/musicItemThumbnailOverlayRenderer/content/musicPlayButtonRenderer/playNavigationEndpoint/watchEndpoint/videoId")
                        })
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let raw_title = mrlir
                        .pointer("/flexColumns/0/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let artist = mrlir
                        .pointer("/flexColumns/1/musicResponsiveListItemFlexColumnRenderer/text/runs/0/text")
                        .and_then(|v| v.as_str());
                    let duration_secs = mrlir
                        .pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/runs/0/text")
                        .or_else(|| mrlir.pointer("/fixedColumns/0/musicResponsiveListItemFixedColumnRenderer/text/simpleText"))
                        .and_then(|v| v.as_str())
                        .and_then(parse_youtube_duration_text);
                    if !video_id.is_empty() && !raw_title.is_empty() {
                        push_yt_track(
                            video_id,
                            raw_title,
                            artist,
                            duration_secs,
                            false,
                            playlist_name,
                            tracks,
                            seen_ids,
                        );
                    }
                }
                for (_, v) in map {
                    walk_yt_json(v, playlist_name, tracks, seen_ids);
                }
            }
            _ => {}
        }
    }

    walk_yt_json(root, &playlist_name, &mut tracks, &mut seen_ids);

    if tracks.is_empty() {
        return Err("No tracks found in YouTube ytInitialData".to_string());
    }

    Ok(ParsedPlaylist {
        name: playlist_name,
        description: None,
        service: StreamingService::YouTubeMusic,
        tracks,
    })
}

/// Parse yt-dlp JSON dump for a playlist or album.
pub fn parse_yt_dlp_json(json_str: &str) -> Result<ParsedPlaylist, String> {
    let v: serde_json::Value = serde_json::from_str(json_str).map_err(|e| format!("yt-dlp JSON parse error: {}", e))?;

    let name = v
        .get("title")
        .and_then(|s| s.as_str())
        .unwrap_or("YouTube Playlist")
        .to_string();

    let description = v.get("description").and_then(|s| s.as_str()).map(|s| s.to_string());

    let mut tracks = Vec::new();
    if let Some(entries) = v.get("entries").and_then(|e| e.as_array()) {
        for (i, entry) in entries.iter().enumerate() {
            let full_title = entry.get("title").and_then(|s| s.as_str()).unwrap_or("Unknown Title");
            let uploader = entry
                .get("uploader")
                .or_else(|| entry.get("channel"))
                .and_then(|s| s.as_str())
                .unwrap_or("Unknown Artist");

            // Split "Artist - Title" if present
            let (artist, title) = if let Some((a, t)) = full_title.split_once(" - ") {
                (a.trim().to_string(), t.trim().to_string())
            } else {
                (uploader.to_string(), full_title.to_string())
            };

            let duration_secs = entry.get("duration").and_then(|d| d.as_u64());
            let source_url = entry.get("url").or_else(|| entry.get("webpage_url")).and_then(|s| s.as_str()).map(|s| s.to_string());

            tracks.push(ParsedTrack {
                title,
                artist,
                album: name.clone(),
                duration_secs,
                isrc: None,
                track_number: Some((i + 1) as u32),
                cover_art_url: None,
                source_url,
            });
        }
    }

    Ok(ParsedPlaylist {
        name,
        description,
        service: StreamingService::YouTubeMusic,
        tracks,
    })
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
                current_duration = dur_str.trim().parse::<i64>().ok().filter(|&d| d > 0).map(|d| d as u64);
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
                Path::new(trimmed).file_stem().and_then(|s| s.to_str()).unwrap_or(trimmed).to_string()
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
    let is_header = first_line.to_lowercase().contains("title") || first_line.to_lowercase().contains("artist");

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

        let parts: Vec<&str> = trimmed.split(',').map(|s| s.trim().trim_matches('"')).collect();
        if parts.is_empty() {
            continue;
        }

        let (title, artist, album) = match parts.len() {
            1 => (parts[0].to_string(), "Unknown Artist".to_string(), playlist_name.to_string()),
            2 => (parts[0].to_string(), parts[1].to_string(), playlist_name.to_string()),
            _ => (parts[0].to_string(), parts[1].to_string(), parts[2].to_string()),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_streaming_service_detection() {
        assert_eq!(
            StreamingService::detect("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M"),
            StreamingService::Spotify
        );
        assert_eq!(
            StreamingService::detect("https://open.spotify.com/album/4yP0hdKO0Pip5AN2EbtmDp"),
            StreamingService::Spotify
        );
        assert_eq!(
            StreamingService::detect("https://music.apple.com/us/playlist/todays-hits/pl.f4d106fed2bd41149aaacabb233eb5eb"),
            StreamingService::AppleMusic
        );
        assert_eq!(
            StreamingService::detect("https://music.youtube.com/playlist?list=RDCLAK5uy_kfdjh8k7"),
            StreamingService::YouTubeMusic
        );
        assert_eq!(
            StreamingService::detect("/path/to/my_library.m3u8"),
            StreamingService::LocalM3u
        );
        assert_eq!(
            StreamingService::detect("https://example.com/unknown"),
            StreamingService::Unknown
        );
    }

    #[test]
    fn test_to_spotify_embed_url() {
        let input = "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=12345";
        let embed = to_spotify_embed_url(input).unwrap();
        assert_eq!(embed, "https://open.spotify.com/embed/playlist/37i9dQZF1DXcBWIGoYBM5M");

        // Test with international locale path
        let intl = "https://open.spotify.com/intl-ja/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
        let embed_intl = to_spotify_embed_url(intl).unwrap();
        assert_eq!(embed_intl, "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ");

        // Test with Spotify URI
        let uri = "spotify:playlist:3xxIH8OGgk1aBQgUmlJVqZ";
        let embed_uri = to_spotify_embed_url(uri).unwrap();
        assert_eq!(embed_uri, "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ");

        // Test with user's specific URL
        let user_url = "https://open.spotify.com/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
        let embed_user = to_spotify_embed_url(user_url).unwrap();
        assert_eq!(embed_user, "https://open.spotify.com/embed/playlist/3xxIH8OGgk1aBQgUmlJVqZ");
    }

    #[test]
    fn test_parse_spotify_embed_json() {
        let sample_json = r#"{
            "props": {
                "pageProps": {
                    "state": {
                        "data": {
                            "entity": {
                                "name": "Synthwave Chill",
                                "description": "Relaxing retro electronic beats",
                                "trackList": [
                                    {
                                        "title": "Midnight City",
                                        "subtitle": "M83",
                                        "duration": 243000,
                                        "isrc": "FR01A1100360",
                                        "uri": "spotify:track:123"
                                    },
                                    {
                                        "title": "Resonance",
                                        "subtitle": "HOME",
                                        "duration": 212000,
                                        "isrc": "USHM81400010",
                                        "uri": "spotify:track:456"
                                    }
                                ]
                            }
                        }
                    }
                }
            }
        }"#;

        let parsed = parse_spotify_embed_json(sample_json).unwrap();
        assert_eq!(parsed.name, "Synthwave Chill");
        assert_eq!(parsed.service, StreamingService::Spotify);
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].title, "Midnight City");
        assert_eq!(parsed.tracks[0].artist, "M83");
        assert_eq!(parsed.tracks[0].duration_secs, Some(243));
        assert_eq!(parsed.tracks[0].isrc.as_deref(), Some("FR01A1100360"));
        assert_eq!(parsed.tracks[1].title, "Resonance");
    }

    #[test]
    fn test_parse_m3u_text() {
        let m3u = "#EXTM3U\n#EXTINF:215,Daft Punk - Get Lucky\n/music/daft_punk.mp3\n#EXTINF:180,The Weeknd - Blinding Lights\n/music/blinding_lights.flac\n";
        let parsed = parse_m3u_text(m3u, "French Touch").unwrap();
        assert_eq!(parsed.name, "French Touch");
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].artist, "Daft Punk");
        assert_eq!(parsed.tracks[0].title, "Get Lucky");
        assert_eq!(parsed.tracks[0].duration_secs, Some(215));
        assert_eq!(parsed.tracks[1].artist, "The Weeknd");
        assert_eq!(parsed.tracks[1].title, "Blinding Lights");
    }

    #[test]
    fn test_parse_csv_text() {
        let csv = "Title,Artist,Album\n\"Starboy\",\"The Weeknd\",\"Starboy\"\n\"Get Lucky\",\"Daft Punk\",\"RAM\"";
        let parsed = parse_csv_text(csv, "Top Hits").unwrap();
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].title, "Starboy");
        assert_eq!(parsed.tracks[0].artist, "The Weeknd");
        assert_eq!(parsed.tracks[0].album, "Starboy");
    }

    #[tokio::test]
    #[ignore = "live network test hitting open.spotify.com (subject to CI datacenter IP rate limits)"]
    async fn test_spotify_playlist_pathfinder_full_pagination() {
        let parser = PlaylistParser::new();
        let url = "https://open.spotify.com/playlist/3xxIH8OGgk1aBQgUmlJVqZ?si=7a4f531d8d1f4622";
        let res = parser.parse_spotify(url).await;
        if let Ok(playlist) = res {
            assert!(playlist.tracks.len() > 200, "Should have fetched full playlist (> 200 tracks), got {}", playlist.tracks.len());
            assert_eq!(playlist.name, "My Playlist ");
            assert_eq!(playlist.tracks[0].title, "Lose It");
            assert_eq!(playlist.tracks[0].artist, "Ken Carson");
        }
    }

    #[test]
    fn test_v1_1_zero_app_url_detection_and_normalization() {
        assert_eq!(StreamingService::detect("https://spotify.link/abc123"), StreamingService::Spotify);
        assert_eq!(StreamingService::detect("https://spoti.fi/3XYZ"), StreamingService::Spotify);
        assert_eq!(
            StreamingService::detect("https://www.youtube.com/watch?v=dQw4w9WgXcQ&list=PLtest123"),
            StreamingService::YouTubeMusic
        );
        assert_eq!(
            StreamingService::detect("https://music.youtube.com/browse/VLPLmusic456"),
            StreamingService::YouTubeMusic
        );
        assert!(StreamingService::is_playlist_url("https://www.youtube.com/watch?v=abc&list=PL123"));
        assert!(StreamingService::is_playlist_url("https://music.apple.com/us/playlist/vibes/pl.u-123"));
        assert!(!StreamingService::is_playlist_url("jane remover backseat girl"));

        assert_eq!(
            normalize_youtube_playlist_url("https://www.youtube.com/watch?v=xyz&list=PLabc999&index=3"),
            "https://www.youtube.com/playlist?list=PLabc999"
        );
        assert_eq!(
            normalize_youtube_playlist_url("https://music.youtube.com/browse/VLPLmusic456?feature=share"),
            "https://www.youtube.com/playlist?list=PLmusic456"
        );
        assert_eq!(
            extract_apple_music_id("https://music.apple.com/us/album/census-designated/1702945791"),
            Some("1702945791".to_string())
        );
        assert_eq!(
            extract_apple_music_id("https://music.apple.com/us/album/census-designated/1702945791?i=1702945795"),
            Some("1702945795".to_string())
        );
    }

    #[test]
    fn test_v1_1_apple_music_serialized_server_data_and_json_ld() {
        let ssr_html = r#"<html><head><title>Late Night Drive - Apple Music</title></head><body>
        <script type="application/json" id="serialized-server-data">
        [{"data":{"sections":[
            {"items":[{"itemKind":"playlistDetailHeader","title":"Late Night Drive"}]},
            {"items":[
                {"itemKind":"trackLockup","title":"Backseat Girl","artistName":"Jane Remover","albumName":"Census Designated","duration":252000},
                {"itemKind":"trackLockup","title":"Lips","subtitleLinks":[{"title":"Jane Remover"}],"tertiaryLinks":[{"title":"Census Designated"}],"durationInMillis":195000}
            ]}
        ]}}]
        </script></body></html>"#;

        let parsed = parse_apple_music_html(ssr_html).expect("SSR Apple Music parse must succeed");
        assert_eq!(parsed.name, "Late Night Drive");
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].title, "Backseat Girl");
        assert_eq!(parsed.tracks[0].artist, "Jane Remover");
        assert_eq!(parsed.tracks[0].duration_secs, Some(252));
        assert_eq!(parsed.tracks[1].title, "Lips");
        assert_eq!(parsed.tracks[1].artist, "Jane Remover");
        assert_eq!(parsed.tracks[1].duration_secs, Some(195));

        let ld_html = r#"<html><head><script type="application/ld+json">
        {"@type":"MusicPlaylist","name":"Gym Mix","track":[
            {"@type":"MusicRecording","name":"Fling","byArtist":{"name":"Jane Remover"},"duration":"PT3M44S"}
        ]}</script></head></html>"#;
        let ld_parsed = parse_apple_music_html(ld_html).expect("JSON-LD Apple Music parse must succeed");
        assert_eq!(ld_parsed.name, "Gym Mix");
        assert_eq!(ld_parsed.tracks.len(), 1);
        assert_eq!(ld_parsed.tracks[0].title, "Fling");
        assert_eq!(ld_parsed.tracks[0].artist, "Jane Remover");
        assert_eq!(ld_parsed.tracks[0].duration_secs, Some(224));
    }

    #[test]
    fn test_v1_1_spotify_initial_state_base64_and_web_api_pagination_json() {
        // Base64 of {"data":{"entity":{"name":"Base64 Mix","trackList":[{"title":"Video","subtitle":"Jane Remover","duration":268000}]}}}
        let b64_json = "eyJkYXRhIjp7ImVudGl0eSI6eyJuYW1lIjoiQmFzZTY0IE1peCIsInRyYWNrTGlzdCI6W3sidGl0bGUiOiJWaWRlbyIsInN1YnRpdGxlIjoiSmFuZSBSZW1vdmVyIiwiZHVyYXRpb24iOjI2ODAwMH1dfX19";
        let html = format!(r#"<html><script id="initial-state" type="text/plain">{}</script></html>"#, b64_json);
        let parsed = parse_spotify_embed_html(&html).expect("initial-state base64 Spotify parse must succeed");
        assert_eq!(parsed.name, "Base64 Mix");
        assert_eq!(parsed.tracks.len(), 1);
        assert_eq!(parsed.tracks[0].title, "Video");
        assert_eq!(parsed.tracks[0].artist, "Jane Remover");
        assert_eq!(parsed.tracks[0].duration_secs, Some(268));

        let web_api_json = r#"{
            "items": [
                {"track": {"name": "Holding a Leech", "duration_ms": 210000, "artists": [{"name": "Jane Remover"}], "album": {"name": "Census Designated"}, "external_urls": {"spotify": "https://open.spotify.com/track/abc"}}},
                {"track": null}
            ],
            "next": "https://api.spotify.com/v1/playlists/123/tracks?offset=100&limit=100"
        }"#;
        let (tracks, next) = parse_spotify_web_api_tracks_json(web_api_json, "Fallback", 0).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].title, "Holding a Leech");
        assert_eq!(tracks[0].artist, "Jane Remover");
        assert_eq!(tracks[0].duration_secs, Some(210));
        assert!(next.is_some());
    }

    #[test]
    fn test_v1_1_youtube_pure_http_initial_data_scraper() {
        let yt_html = r#"<html><head><title>Lo-Fi Mix - YouTube</title></head><body><script>
        var ytInitialData = {
            "metadata": {"playlistMetadataRenderer": {"title": "Lo-Fi Focus Beats"}},
            "contents": {"items": [
                {"playlistVideoRenderer": {
                    "videoId": "vid001",
                    "title": {"runs": [{"text": "Nujabes - Feather"}]},
                    "shortBylineText": {"runs": [{"text": "Nujabes - Topic"}]},
                    "lengthSeconds": "175"
                }},
                {"playlistVideoRenderer": {
                    "videoId": "vid002",
                    "title": {"simpleText": "[Private video]"},
                    "shortBylineText": {"runs": [{"text": "Unknown"}]}
                }},
                {"playlistVideoRenderer": {
                    "videoId": "vid003",
                    "title": {"runs": [{"text": "Aruarian Dance"}]},
                    "shortBylineText": {"runs": [{"text": "Nujabes - Topic"}]},
                    "lengthSeconds": "250"
                }}
            ]}
        };
        </script></body></html>"#;

        let parsed = parse_youtube_initial_data_html(yt_html).expect("ytInitialData parse must succeed");
        assert_eq!(parsed.name, "Lo-Fi Focus Beats");
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].artist, "Nujabes");
        assert_eq!(parsed.tracks[0].title, "Feather");
        assert_eq!(parsed.tracks[0].duration_secs, Some(175));
        assert_eq!(parsed.tracks[0].source_url.as_deref(), Some("https://www.youtube.com/watch?v=vid001"));
        assert_eq!(parsed.tracks[1].artist, "Nujabes");
        assert_eq!(parsed.tracks[1].title, "Aruarian Dance");
    }

    #[test]
    fn test_v1_2_1_youtube_music_multi_renderer_and_list_id() {
        assert_eq!(
            extract_youtube_list_id("https://music.youtube.com/playlist?list=OLAK5uy_abc123&si=xyz"),
            Some("OLAK5uy_abc123".to_string())
        );

        let ytm_json = serde_json::json!({
            "header": {
                "musicDetailHeaderRenderer": {
                    "title": { "runs": [{ "text": "Midnight Synths" }] }
                }
            },
            "contents": {
                "items": [
                    {
                        "musicResponsiveListItemRenderer": {
                            "playlistItemData": { "videoId": "ytm001" },
                            "flexColumns": [
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Nightcall" }] } } },
                                { "musicResponsiveListItemFlexColumnRenderer": { "text": { "runs": [{ "text": "Kavinsky" }] } } }
                            ],
                            "fixedColumns": [
                                { "musicResponsiveListItemFixedColumnRenderer": { "text": { "runs": [{ "text": "4:18" }] } } }
                            ]
                        }
                    },
                    {
                        "playlistPanelVideoRenderer": {
                            "videoId": "ytm002",
                            "title": { "runs": [{ "text": "Resonance" }] },
                            "shortBylineText": { "runs": [{ "text": "HOME - Topic" }] },
                            "lengthText": { "simpleText": "3:32" }
                        }
                    }
                ]
            }
        });

        let parsed = parse_youtube_initial_data_json(&ytm_json, "Fallback").expect("YTM parse must succeed");
        assert_eq!(parsed.name, "Midnight Synths");
        assert_eq!(parsed.tracks.len(), 2);
        assert_eq!(parsed.tracks[0].title, "Nightcall");
        assert_eq!(parsed.tracks[0].artist, "Kavinsky");
        assert_eq!(parsed.tracks[0].duration_secs, Some(258));
        assert_eq!(parsed.tracks[1].title, "Resonance");
        assert_eq!(parsed.tracks[1].artist, "HOME");
        assert_eq!(parsed.tracks[1].duration_secs, Some(212));
    }
}
