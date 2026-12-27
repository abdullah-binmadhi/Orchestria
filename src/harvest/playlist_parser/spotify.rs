use super::{extract_script_by_id, ParsedPlaylist, ParsedTrack, PlaylistParser, StreamingService};
use crate::harvest::title_cleaner::clean_title;

impl PlaylistParser {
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
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "en-US,en;q=0.9")
            .send()
            .await
            .map_err(|e| format!("Spotify embed request failed: {}", e))?;

        if !resp.status().is_success() {
            return Err(format!(
                "Spotify returned HTTP error status {}",
                resp.status()
            ));
        }

        let html = resp
            .text()
            .await
            .map_err(|e| format!("Failed to read Spotify response: {}", e))?;
        let (mut playlist, access_token) = parse_spotify_embed_html_with_token(&html)?;

        // For playlists, paginate via Web API first (most reliable), then Pathfinder fallback.
        // Always keep whichever source returns more tracks so embed tracks are never lost.
        if let (Some(token), Some((etype, eid))) = (
            access_token.as_deref(),
            extract_spotify_id_and_type(&resolved_url),
        ) {
            if etype == "playlist" {
                let mut best_tracks = playlist.tracks.clone();
                if let Ok(web_tracks) = self
                    .fetch_spotify_web_api_tracks(&eid, token, &playlist.name)
                    .await
                {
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
            return Err(
                "No tracks found in this Spotify link. Make sure the playlist is Public."
                    .to_string(),
            );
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
                return Err(format!(
                    "Spotify Pathfinder returned HTTP {}",
                    resp.status()
                ));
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
                    let title = t
                        .get("name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("Unknown Title")
                        .to_string();
                    let artist = t
                        .pointer("/artists/items")
                        .and_then(|a| a.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|artist_item| {
                                    artist_item
                                        .pointer("/profile/name")
                                        .and_then(|n| n.as_str())
                                })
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

                    let track_number = t
                        .get("trackNumber")
                        .and_then(|n| n.as_u64())
                        .map(|n| n as u32);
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
        let offset = if parts
            .first()
            .map(|p| p.starts_with("intl-"))
            .unwrap_or(false)
        {
            1
        } else {
            0
        };
        if parts.len() >= offset + 2 {
            return Some((parts[offset].to_string(), parts[offset + 1].to_string()));
        }
    }
    None
}

/// Helper to convert standard Spotify playlist/album URLs into embed URLs.
pub fn to_spotify_embed_url(url: &str) -> Result<String, String> {
    if let Some((entity_type, id)) = extract_spotify_id_and_type(url) {
        return Ok(format!(
            "https://open.spotify.com/embed/{}/{}",
            entity_type, id
        ));
    }

    let clean = url.split('?').next().unwrap_or(url).trim();
    if clean.contains("/embed/") {
        return Ok(clean.to_string());
    }

    Err(format!(
        "Could not extract Spotify entity ID from URL: {}",
        url
    ))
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

/// returning both the parsed playlist and the anonymous session access token (if available).
pub fn parse_spotify_embed_html_with_token(
    html: &str,
) -> Result<(ParsedPlaylist, Option<String>), String> {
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
    let v: serde_json::Value =
        serde_json::from_str(json_str).map_err(|e| format!("Spotify JSON parse error: {}", e))?;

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

    let description = entity
        .get("description")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());

    let mut tracks = Vec::new();
    if let Some(track_list) = entity.get("trackList").and_then(|t| t.as_array()) {
        for (i, item) in track_list.iter().enumerate() {
            let raw_title = item
                .get("title")
                .and_then(|s| s.as_str())
                .unwrap_or("Unknown Title")
                .trim();

            let artist_from_arr = item
                .get("artists")
                .and_then(|arr| arr.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .filter(|s| !s.is_empty());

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

            let duration_secs = item
                .get("duration")
                .and_then(|d| d.as_u64())
                .map(|ms| ms / 1000);
            let isrc = item
                .get("isrc")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());
            let source_url = item
                .get("uri")
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());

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
            .or_else(|| {
                entity
                    .get("subtitle")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string())
            })
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let duration_secs = entity
            .get("duration")
            .and_then(|d| d.as_u64())
            .map(|ms| ms / 1000);
        let source_url = entity
            .get("uri")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());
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
