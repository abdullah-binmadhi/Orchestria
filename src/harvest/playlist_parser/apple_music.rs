use super::{
    decode_html_entities, extract_html_title, extract_script_by_id, ParsedPlaylist, ParsedTrack,
    PlaylistParser, StreamingService,
};

impl PlaylistParser {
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
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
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
    let v: serde_json::Value =
        serde_json::from_str(json_str).map_err(|e| format!("iTunes lookup JSON error: {}", e))?;

    let results = v
        .get("results")
        .and_then(|r| r.as_array())
        .ok_or_else(|| "Missing results array in iTunes response".to_string())?;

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

        let title = item
            .get("trackName")
            .and_then(|s| s.as_str())
            .unwrap_or("Unknown Title")
            .to_string();
        let artist = item
            .get("artistName")
            .and_then(|s| s.as_str())
            .unwrap_or("Unknown Artist")
            .to_string();
        let album = item
            .get("collectionName")
            .and_then(|s| s.as_str())
            .unwrap_or(&playlist_name)
            .to_string();
        let duration_secs = item
            .get("trackTimeMillis")
            .and_then(|m| m.as_u64())
            .map(|ms| ms / 1000);
        let track_number = item
            .get("trackNumber")
            .and_then(|n| n.as_u64())
            .map(|n| n as u32)
            .unwrap_or((i + 1) as u32);
        let cover_art_url = item
            .get("artworkUrl100")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string());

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
    if total > 0 {
        Some(total)
    } else {
        None
    }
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
                    if let Some(t) = map
                        .get("title")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                    {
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
                    if let Some(raw_title) = map
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    {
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
        let Some((_, after_gt)) = block.split_once('>') else {
            continue;
        };
        let Some((json_str, _)) = after_gt.split_once("</script>") else {
            continue;
        };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(json_str.trim()) else {
            continue;
        };

        let ty = v.get("@type").and_then(|t| t.as_str()).unwrap_or("");
        if ty == "MusicPlaylist" || ty == "MusicAlbum" {
            if let Some(name) = v
                .get("name")
                .and_then(|n| n.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                playlist_name = decode_html_entities(name.trim());
            }
            let default_artist = v
                .pointer("/byArtist/name")
                .or_else(|| v.pointer("/byArtist/0/name"))
                .and_then(|a| a.as_str())
                .unwrap_or("Unknown Artist");

            if let Some(arr) = v.get("track").and_then(|t| t.as_array()) {
                for (i, item) in arr.iter().enumerate() {
                    let Some(title) = item
                        .get("name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let artist = item
                        .pointer("/byArtist/name")
                        .or_else(|| item.pointer("/byArtist/0/name"))
                        .or_else(|| {
                            item.get("byArtist")
                                .and_then(|a| a.as_str())
                                .map(|_| item.get("byArtist").unwrap())
                        })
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
                        source_url: item
                            .get("url")
                            .and_then(|u| u.as_str())
                            .map(|s| s.to_string()),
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
        let track_title =
            if let Some((_, r)) = block.split_once("class=\"songs-list-row__song-name\">") {
                r.split_once('<')
                    .map(|(s, _)| decode_html_entities(s.trim()))
                    .unwrap_or_default()
            } else {
                continue;
            };

        if track_title.is_empty() {
            continue;
        }

        let artist_name =
            if let Some((_, r)) = block.split_once("class=\"songs-list-row__by-line\">") {
                r.split_once('<')
                    .map(|(s, _)| decode_html_entities(s.trim()))
                    .unwrap_or_else(|| "Unknown Artist".to_string())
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
