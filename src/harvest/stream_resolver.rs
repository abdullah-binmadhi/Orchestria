//! Cross-Platform Stream Resolver & Local Cache Engine
//!
//! Resolves Spotify, Apple Music, YouTube Music, and plain-text song queries
//! to high-bitrate Opus/AAC audio streams using zero-auth public lookups,
//! caching resolved video mappings locally in `~/.config/orchestria/stream_cache.json`
//! for instant sub-millisecond replay.

mod cache;
mod matches;
mod probe;

use std::path::PathBuf;

pub use cache::{
    is_app_owned_cache_file, is_app_owned_cache_file_in, is_app_owned_cache_path,
    is_app_owned_cache_path_in, prune_stream_cache_in, stream_cache_dir, CachedStreamEntry,
    StreamCacheStore,
};
pub use matches::{describe_playback_source, parse_ytdlp_search_json_lines, StreamMatchCandidate};
pub(crate) use probe::symphonia_duration_secs;
pub use probe::{probe_media, AudioQualityTier, MediaProperties};

const STREAM_CACHE_MAX_BYTES: u64 = 500 * 1024 * 1024;
pub const STREAM_CACHE_PROBE_SCHEMA_VERSION: u32 = 3;

pub fn normalize_query(query: &str) -> String {
    query
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-')
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub struct StreamResolver;

impl StreamResolver {
    fn build_query_key(query: &str, artist: &str, title: &str) -> String {
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        let is_various = clean_artist.eq_ignore_ascii_case("various artists")
            || clean_artist.eq_ignore_ascii_case("unknown artist")
            || clean_artist.eq_ignore_ascii_case("unknown");

        if !clean_artist.is_empty() && !is_various && !clean_title.is_empty() {
            format!("{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            query.to_string()
        }
    }

    /// Resolves and fetches an audio file for a track query or URL, returning local audio file path,
    /// measured `MediaProperties`, derived `AudioQualityTier`, and canonical format label.
    pub fn resolve_and_fetch_audio(
        query: &str,
        artist: &str,
        title: &str,
    ) -> Result<(PathBuf, MediaProperties, AudioQualityTier, String), String> {
        let mut cache = StreamCacheStore::load();
        let clean_artist = artist.trim();
        let is_various = clean_artist.eq_ignore_ascii_case("various artists")
            || clean_artist.eq_ignore_ascii_case("unknown artist")
            || clean_artist.eq_ignore_ascii_case("unknown");

        let query_key = Self::build_query_key(query, artist, title);
        let cache_dir = stream_cache_dir();
        let legacy_temp_dir = std::env::temp_dir();
        let safe_name = crate::harvest::yt_dlp::sanitize_filename(&query_key);

        if let Some((cached_path, props, tier, label)) =
            Self::find_cached_audio_in_dirs(&[&cache_dir, &legacy_temp_dir], query, artist, title)
        {
            // Lazily refresh any missing or invalidated pre-v2 cache metadata entry.
            let needs_update = cache
                .get(&query_key)
                .map(|e| !e.has_verified_probe() || e.media.as_ref() != Some(&props))
                .unwrap_or(true);
            if needs_update {
                cache.insert(CachedStreamEntry {
                    query_key: query_key.clone(),
                    video_id: safe_name.clone(),
                    title: title.to_string(),
                    artist: artist.to_string(),
                    duration_secs: props.duration_secs.unwrap_or(0) as u32,
                    format: label.clone(),
                    quality_tier: tier,
                    probe_schema_version: STREAM_CACHE_PROBE_SCHEMA_VERSION,
                    media: Some(props.clone()),
                    timestamp_secs: std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_secs())
                        .unwrap_or(0),
                });
            }
            return Ok((cached_path, props, tier, label));
        }

        // Direct Cloud Ingestion via yt-dlp: Native Opus 256k / Highest Bitrate Audio
        let is_direct_streamable_url = (query.starts_with("http://")
            || query.starts_with("https://"))
            && !query.contains("/playlist")
            && !query.contains("list=")
            && !query.contains("spotify.com")
            && !query.contains("apple.com")
            && !query.contains("deezer.com")
            && !query.contains("tidal.com");

        let clean_artist = artist.trim();
        let clean_title = title.trim();

        let primary_query = if is_direct_streamable_url {
            query.to_string()
        } else if !clean_artist.is_empty() && !is_various && !clean_title.is_empty() {
            format!("ytsearch1:{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            format!("ytsearch1:{}", clean_title)
        } else if !clean_artist.is_empty() && !is_various {
            format!("ytsearch1:{}", clean_artist)
        } else {
            format!("ytsearch1:{}", query.trim())
        };

        let output_template = cache_dir.join(format!("orchestria_stream_{}.%(ext)s", safe_name));

        let execute_ytdlp = |q: &str, with_cookies: bool| -> Result<std::process::Output, String> {
            let mut cmd = crate::harvest::yt_dlp::build_ytdlp_command();
            cmd.args([
                "-f",
                "bestaudio[acodec=opus]/bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
                "--no-playlist",
                "--no-warnings",
                "--no-part",
                "-N",
                "16",
                "--concurrent-fragments",
                "16",
                "--buffer-size",
                "64K",
                "-o",
                output_template.to_string_lossy().as_ref(),
            ]);
            if with_cookies {
                if let Some(zen_profile) =
                    crate::harvest::library_sync::LibrarySyncEngine::detect_zen_browser_profiles()
                {
                    cmd.args([
                        "--cookies-from-browser",
                        &format!("firefox:{}", zen_profile.to_string_lossy()),
                    ]);
                }
            }
            cmd.arg(q);
            cmd.output()
                .map_err(|e| format!("yt-dlp execution failed: {}", e))
        };

        let run_with_cookie_fallback = |q: &str| -> Result<std::process::Output, String> {
            let anon_out = execute_ytdlp(q, false)?;
            if anon_out.status.success() {
                return Ok(anon_out);
            }
            if crate::harvest::library_sync::LibrarySyncEngine::detect_zen_browser_profiles()
                .is_some()
            {
                if let Ok(cookie_out) = execute_ytdlp(q, true) {
                    if cookie_out.status.success() {
                        return Ok(cookie_out);
                    }
                }
            }
            Ok(anon_out)
        };

        let output = match run_with_cookie_fallback(&primary_query) {
            Ok(out) if out.status.success() => out,
            Ok(failed_out) => {
                // If primary query failed and was a direct URL or specific query, attempt clean fallback search
                if is_direct_streamable_url
                    && !clean_artist.is_empty()
                    && !is_various
                    && !clean_title.is_empty()
                {
                    let fallback_q = format!("ytsearch1:{} - {}", clean_artist, clean_title);
                    run_with_cookie_fallback(&fallback_q).unwrap_or(failed_out)
                } else if is_direct_streamable_url && !clean_title.is_empty() {
                    let fallback_q = format!("ytsearch1:{}", clean_title);
                    run_with_cookie_fallback(&fallback_q).unwrap_or(failed_out)
                } else {
                    failed_out
                }
            }
            Err(e) => return Err(e),
        };

        let mut resolved_file = None;
        for ext in &["flac", "opus", "webm", "m4a", "ogg", "mp3", "wav"] {
            let candidate = cache_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
            if let Some(props) = probe_media(&candidate) {
                resolved_file = Some((candidate, props));
                break;
            }
        }

        let _ = prune_stream_cache_in(&cache_dir, STREAM_CACHE_MAX_BYTES);

        let (final_path, probed_media) = match resolved_file {
            Some(pair) => pair,
            None => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let first_line = stderr
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Stream download error")
                    .trim();
                let clean_err = if first_line.contains("[PYI-")
                    || first_line.contains("Failed to extract")
                {
                    "Stream helper temp extraction failed — retry or check disk space".to_string()
                } else {
                    first_line.to_string()
                };
                return Err(clean_err);
            }
        };

        let resolved_tier = probed_media.quality_tier();
        let format_label = probed_media.format_label();

        // Cache resolution entry with measured properties (schema v2)
        let entry = CachedStreamEntry {
            query_key: query_key.clone(),
            video_id: safe_name.clone(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_secs: probed_media.duration_secs.unwrap_or(0) as u32,
            format: format_label.clone(),
            quality_tier: resolved_tier,
            probe_schema_version: STREAM_CACHE_PROBE_SCHEMA_VERSION,
            media: Some(probed_media.clone()),
            timestamp_secs: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        cache.insert(entry);

        Ok((final_path, probed_media, resolved_tier, format_label))
    }

    /// Queries `yt-dlp` on demand for selectable alternative recordings matching `(artist, title)`.
    pub fn search_alternative_matches(
        artist: &str,
        title: &str,
        limit: usize,
    ) -> Result<Vec<StreamMatchCandidate>, String> {
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        let raw_query = if !clean_artist.is_empty()
            && !clean_artist.eq_ignore_ascii_case("search query")
            && !clean_title.is_empty()
        {
            format!("{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            return Err("No track query available to search alternative matches.".to_string());
        };
        Self::search_alternative_matches_query(&raw_query, limit)
    }

    /// Queries `yt-dlp` on demand for selectable alternative recordings matching an arbitrary
    /// user-refined query (or direct stream URL).
    pub fn search_alternative_matches_query(
        raw_query: &str,
        limit: usize,
    ) -> Result<Vec<StreamMatchCandidate>, String> {
        let count = limit.clamp(1, 12);
        let trimmed = raw_query.trim();
        if trimmed.is_empty() {
            return Err("Enter a search query to find alternative matches.".to_string());
        }
        let search_expr = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("ytsearch{}:{}", count, trimmed)
        };
        let mut cmd = crate::harvest::yt_dlp::build_ytdlp_command();
        cmd.args([
            "--dump-json",
            "--flat-playlist",
            "--no-playlist",
            "--no-warnings",
            &search_expr,
        ]);
        let output = cmd
            .output()
            .map_err(|e| format!("Could not run yt-dlp helper: {}", e))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let msg = stderr
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Alternative match search failed")
                .trim();
            return Err(msg.to_string());
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        let matches = parse_ytdlp_search_json_lines(&stdout);
        if matches.is_empty() {
            return Err("No alternative recordings found for this query.".to_string());
        }
        Ok(matches)
    }

    /// Resolves a user-selected explicit recording URL using a URL-keyed cache slot so it
    /// never collides with the default `artist - title` cache entry.
    pub fn resolve_and_fetch_direct_url(
        url: &str,
        artist: &str,
        title: &str,
    ) -> Result<(PathBuf, MediaProperties, AudioQualityTier, String), String> {
        let trimmed = url.trim();
        if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
            return Err("Selected match does not have a valid stream URL.".to_string());
        }
        let cache_dir = stream_cache_dir();
        let url_key = format!("url:{}", trimmed);
        let safe_name = crate::harvest::yt_dlp::sanitize_filename(&url_key);
        for ext in &["flac", "opus", "webm", "m4a", "ogg", "mp3", "wav"] {
            let candidate = cache_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
            if let Some(props) = probe_media(&candidate) {
                let tier = props.quality_tier();
                let label = props.format_label();
                return Ok((candidate, props, tier, label));
            }
        }
        let output_template = cache_dir.join(format!("orchestria_stream_{}.%(ext)s", safe_name));
        let mut cmd = crate::harvest::yt_dlp::build_ytdlp_command();
        cmd.args([
            "-f",
            "bestaudio[acodec=opus]/bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
            "--no-playlist",
            "--no-warnings",
            "--no-part",
            "-o",
            output_template.to_string_lossy().as_ref(),
            trimmed,
        ]);
        let output = cmd
            .output()
            .map_err(|e| format!("yt-dlp execution failed: {}", e))?;
        let mut resolved = None;
        for ext in &["flac", "opus", "webm", "m4a", "ogg", "mp3", "wav"] {
            let candidate = cache_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
            if let Some(props) = probe_media(&candidate) {
                resolved = Some((candidate, props));
                break;
            }
        }
        let _ = prune_stream_cache_in(&cache_dir, STREAM_CACHE_MAX_BYTES);
        let Some((final_path, props)) = resolved else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let msg = stderr
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("Stream download error")
                .trim();
            return Err(msg.to_string());
        };
        let tier = props.quality_tier();
        let label = props.format_label();
        let mut cache = StreamCacheStore::load();
        cache.insert(CachedStreamEntry {
            query_key: url_key,
            video_id: safe_name,
            title: title.to_string(),
            artist: artist.to_string(),
            duration_secs: props.duration_secs.unwrap_or(0) as u32,
            format: label.clone(),
            quality_tier: tier,
            probe_schema_version: STREAM_CACHE_PROBE_SCHEMA_VERSION,
            media: Some(props.clone()),
            timestamp_secs: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        });
        Ok((final_path, props, tier, label))
    }
}

#[cfg(test)]
mod tests;
