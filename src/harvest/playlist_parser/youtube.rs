use super::{extract_html_title, ParsedPlaylist, ParsedTrack, PlaylistParser, StreamingService};

impl PlaylistParser {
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
                        if let Ok(parsed) =
                            parse_youtube_initial_data_json(&root, "YouTube Playlist")
                        {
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
        let clean_id = after_vl
            .split(['?', '#', '/'])
            .next()
            .unwrap_or(after_vl)
            .trim();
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
        .find_map(|m| {
            html.split_once(m)
                .and_then(|(_, rest)| extract_balanced_json_object(rest))
        })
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
                (
                    art.trim_end_matches(" - Topic").to_string(),
                    raw_title.to_string(),
                )
            }
        } else if let Some(art) = explicit_artist.map(str::trim).filter(|s| !s.is_empty()) {
            (
                art.trim_end_matches(" - Topic").to_string(),
                raw_title.to_string(),
            )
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
                    let video_id = pvr_val
                        .get("videoId")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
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
                        .and_then(|v| {
                            v.as_str()
                                .and_then(|s| s.parse::<u64>().ok())
                                .or_else(|| v.as_u64())
                        })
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
    let v: serde_json::Value =
        serde_json::from_str(json_str).map_err(|e| format!("yt-dlp JSON parse error: {}", e))?;

    let name = v
        .get("title")
        .and_then(|s| s.as_str())
        .unwrap_or("YouTube Playlist")
        .to_string();

    let description = v
        .get("description")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());

    let mut tracks = Vec::new();
    if let Some(entries) = v.get("entries").and_then(|e| e.as_array()) {
        for (i, entry) in entries.iter().enumerate() {
            let full_title = entry
                .get("title")
                .and_then(|s| s.as_str())
                .unwrap_or("Unknown Title");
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
            let source_url = entry
                .get("url")
                .or_else(|| entry.get("webpage_url"))
                .and_then(|s| s.as_str())
                .map(|s| s.to_string());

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
