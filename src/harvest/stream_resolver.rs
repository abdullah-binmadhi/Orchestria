//! Cross-Platform Stream Resolver & Local Cache Engine
//!
//! Resolves Spotify, Apple Music, YouTube Music, and plain-text song queries
//! to high-bitrate Opus/AAC audio streams using zero-auth public lookups,
//! caching resolved video mappings locally in `~/.config/orchestria/stream_cache.json`
//! for instant sub-millisecond replay.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const STREAM_CACHE_MAX_BYTES: u64 = 500 * 1024 * 1024;

/// Returns the persistent stream cache directory (`~/.cache/orchestria/streams/` on Unix,
/// `%LOCALAPPDATA%/orchestria/streams/` on Windows).
pub fn stream_cache_dir() -> PathBuf {
    let dir = crate::harvest::yt_dlp::orchestria_cache_root().join("streams");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Evicts oldest `orchestria_stream_*` files in `dir` until total size is within `max_bytes`.
pub fn prune_stream_cache_in(dir: &Path, max_bytes: u64) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
    let mut total_bytes: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with("orchestria_stream_") {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        total_bytes = total_bytes.saturating_add(len);
        files.push((path, len, mtime));
    }

    if total_bytes <= max_bytes {
        return 0;
    }

    files.sort_by_key(|(_, _, mtime)| *mtime);
    let mut removed = 0usize;
    for (path, len, _) in files {
        if total_bytes <= max_bytes {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            total_bytes = total_bytes.saturating_sub(len);
            removed += 1;
        }
    }
    removed
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AudioQualityTier {
    HiResFlac24,
    CdFlac16,
    StudioLossy320,
    CloudOpus160,
    CloudAac128,
}

impl Default for AudioQualityTier {
    fn default() -> Self {
        AudioQualityTier::CloudOpus160
    }
}

impl AudioQualityTier {
    pub fn label(&self) -> &'static str {
        match self {
            AudioQualityTier::HiResFlac24 => "24-BIT HI-RES FLAC",
            AudioQualityTier::CdFlac16 => "16-BIT CD FLAC",
            AudioQualityTier::StudioLossy320 => "320K STUDIO MP3",
            AudioQualityTier::CloudOpus160 => "160K CLOUD OPUS",
            AudioQualityTier::CloudAac128 => "128K CLOUD AAC",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            AudioQualityTier::HiResFlac24 => "24-BIT FLAC",
            AudioQualityTier::CdFlac16 => "16-BIT FLAC",
            AudioQualityTier::StudioLossy320 => "320K MP3",
            AudioQualityTier::CloudOpus160 => "160K OPUS",
            AudioQualityTier::CloudAac128 => "128K AAC",
        }
    }

    pub fn is_lossless(&self) -> bool {
        matches!(self, AudioQualityTier::HiResFlac24 | AudioQualityTier::CdFlac16)
    }

    pub fn nominal_bitrate_kbps(&self) -> u32 {
        match self {
            AudioQualityTier::HiResFlac24 => 2304,
            AudioQualityTier::CdFlac16 => 920,
            AudioQualityTier::StudioLossy320 => 320,
            AudioQualityTier::CloudOpus160 => 160,
            AudioQualityTier::CloudAac128 => 128,
        }
    }

    pub fn sample_rate_hz(&self) -> u32 {
        match self {
            AudioQualityTier::HiResFlac24 => 96000,
            AudioQualityTier::CdFlac16 => 44100,
            AudioQualityTier::StudioLossy320 => 44100,
            AudioQualityTier::CloudOpus160 => 48000,
            AudioQualityTier::CloudAac128 => 44100,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedStreamEntry {
    pub query_key: String,
    pub video_id: String,
    pub title: String,
    pub artist: String,
    pub duration_secs: u32,
    pub format: String,
    #[serde(default)]
    pub quality_tier: AudioQualityTier,
    pub timestamp_secs: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct StreamCacheStore {
    pub entries: HashMap<String, CachedStreamEntry>,
}

impl StreamCacheStore {
    pub fn cache_file_path() -> PathBuf {
        #[cfg(test)]
        {
            return std::env::temp_dir().join(format!(
                "orchestria_test_stream_cache_{}_{:?}.json",
                std::process::id(),
                std::thread::current().id()
            ));
        }
        #[cfg(not(test))]
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(".config").join("orchestria").join("stream_cache.json")
        } else {
            PathBuf::from(".config/orchestria/stream_cache.json")
        }
    }

    pub fn load() -> Self {
        let path = Self::cache_file_path();
        if !path.exists() {
            return Self::default();
        }

        if let Ok(mut file) = File::open(&path) {
            let mut contents = String::new();
            if file.read_to_string(&mut contents).is_ok() {
                if let Ok(store) = serde_json::from_str::<StreamCacheStore>(&contents) {
                    return store;
                }
            }
        }

        Self::default()
    }

    pub fn save(&self) {
        let path = Self::cache_file_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Ok(mut file) = File::create(&path) {
                let _ = file.write_all(json.as_bytes());
            }
        }
    }

    pub fn get(&self, query_key: &str) -> Option<&CachedStreamEntry> {
        let norm = normalize_query(query_key);
        self.entries.get(&norm)
    }

    pub fn insert(&mut self, entry: CachedStreamEntry) {
        let norm = normalize_query(&entry.query_key);
        self.entries.insert(norm, entry);
        self.save();
    }
}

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
    /// Probes the local temporary cache to determine if audio for this track is already downloaded.
    /// Returns immediately without blocking or network access.
    pub fn find_cached_audio_file(query: &str, artist: &str, title: &str) -> Option<(PathBuf, AudioQualityTier, String)> {
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        let is_various = clean_artist.eq_ignore_ascii_case("various artists")
            || clean_artist.eq_ignore_ascii_case("unknown artist")
            || clean_artist.eq_ignore_ascii_case("unknown");

        let query_key = if !clean_artist.is_empty() && !is_various && !clean_title.is_empty() {
            format!("{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            query.to_string()
        };
        let temp_dir = std::env::temp_dir();
        let safe_name = crate::harvest::yt_dlp::sanitize_filename(&query_key);
        for ext in &["flac", "opus", "webm", "m4a", "mp3"] {
            let candidate = temp_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
            if candidate.exists() {
                if let Ok(meta) = fs::metadata(&candidate) {
                    if meta.len() > 50_000 {
                        let tier = if *ext == "flac" {
                            if meta.len() > 30_000_000 { AudioQualityTier::HiResFlac24 } else { AudioQualityTier::CdFlac16 }
                        } else if meta.len() > 6_000_000 {
                            AudioQualityTier::StudioLossy320
                        } else {
                            AudioQualityTier::CloudOpus160
                        };
                        return Some((candidate, tier, format!("{} (Instant Cache)", tier.label())));
                    }
                }
            }
        }
        None
    }

    /// Resolves and fetches an audio file for a track query or URL, returning local audio file path, quality tier, and label.
    pub fn resolve_and_fetch_audio(query: &str, artist: &str, title: &str) -> Result<(PathBuf, AudioQualityTier, String), String> {
        let mut cache = StreamCacheStore::load();
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        let is_various = clean_artist.eq_ignore_ascii_case("various artists")
            || clean_artist.eq_ignore_ascii_case("unknown artist")
            || clean_artist.eq_ignore_ascii_case("unknown");

        let query_key = if !clean_artist.is_empty() && !is_various && !clean_title.is_empty() {
            format!("{} - {}", clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            clean_title.to_string()
        } else {
            query.to_string()
        };

        let cache_dir = stream_cache_dir();
        let legacy_temp_dir = std::env::temp_dir();
        let safe_name = crate::harvest::yt_dlp::sanitize_filename(&query_key);
        let probe_dirs = [&cache_dir, &legacy_temp_dir];

        for probe_dir in probe_dirs {
            // Tier 1 & 2 Probe: Check local stream cache for verified FLAC
            let flac_file = probe_dir.join(format!("orchestria_stream_{}.flac", safe_name));
            if flac_file.exists() {
                if let Ok(meta) = fs::metadata(&flac_file) {
                    if meta.len() > 500_000 {
                        let tier = if meta.len() > 30_000_000 {
                            AudioQualityTier::HiResFlac24
                        } else {
                            AudioQualityTier::CdFlac16
                        };
                        return Ok((flac_file, tier, format!("{} (Lossless Cache)", tier.label())));
                    }
                }
            }

            // Tier 3 Probe: Check for local 320k MP3
            let mp3_file = probe_dir.join(format!("orchestria_stream_{}.mp3", safe_name));
            if mp3_file.exists() {
                if let Ok(meta) = fs::metadata(&mp3_file) {
                    if meta.len() > 200_000 {
                        return Ok((mp3_file, AudioQualityTier::StudioLossy320, "320K STUDIO MP3 (Local Cache)".to_string()));
                    }
                }
            }

            // Tier 4 Probe: Check for cached native streams (opus, webm, m4a, mp3, flac)
            for ext in &["opus", "webm", "m4a", "mp3", "flac"] {
                let cached_file = probe_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
                if cached_file.exists() {
                    if let Ok(meta) = fs::metadata(&cached_file) {
                        if meta.len() > 100_000 {
                            let tier = if *ext == "flac" {
                                if meta.len() > 30_000_000 { AudioQualityTier::HiResFlac24 } else { AudioQualityTier::CdFlac16 }
                            } else if meta.len() > 6_000_000 {
                                AudioQualityTier::StudioLossy320
                            } else {
                                AudioQualityTier::CloudOpus160
                            };
                            return Ok((cached_file, tier, format!("{} (Cached Stream)", tier.label())));
                        }
                    }
                }
            }
        }

        // Direct Cloud Ingestion via yt-dlp: Native Opus 256k / Highest Bitrate Audio
        let is_direct_streamable_url = (query.starts_with("http://") || query.starts_with("https://"))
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
                "-f", "bestaudio[acodec=opus]/bestaudio[ext=webm]/bestaudio[ext=m4a]/bestaudio",
                "--no-playlist",
                "--no-warnings",
                "--no-part",
                "-N", "16",
                "--concurrent-fragments", "16",
                "--buffer-size", "64K",
                "-o", output_template.to_string_lossy().as_ref(),
            ]);
            if with_cookies {
                if let Some(zen_profile) = crate::harvest::library_sync::LibrarySyncEngine::detect_zen_browser_profiles() {
                    cmd.args(["--cookies-from-browser", &format!("firefox:{}", zen_profile.to_string_lossy())]);
                }
            }
            cmd.arg(q);
            cmd.output().map_err(|e| format!("yt-dlp execution failed: {}", e))
        };

        let run_with_cookie_fallback = |q: &str| -> Result<std::process::Output, String> {
            let anon_out = execute_ytdlp(q, false)?;
            if anon_out.status.success() {
                return Ok(anon_out);
            }
            if crate::harvest::library_sync::LibrarySyncEngine::detect_zen_browser_profiles().is_some() {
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
                if is_direct_streamable_url && !clean_artist.is_empty() && !is_various && !clean_title.is_empty() {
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
        for ext in &["opus", "webm", "m4a", "ogg", "mp3", "flac"] {
            let candidate = cache_dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
            if candidate.exists() {
                if let Ok(meta) = fs::metadata(&candidate) {
                    if meta.len() > 50_000 {
                        resolved_file = Some(candidate);
                        break;
                    }
                }
            }
        }

        let _ = prune_stream_cache_in(&cache_dir, STREAM_CACHE_MAX_BYTES);

        let final_path = match resolved_file {
            Some(p) => p,
            None => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let first_line = stderr
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Stream download error")
                    .trim();
                let clean_err = if first_line.contains("[PYI-") || first_line.contains("Failed to extract") {
                    "Stream helper temp extraction failed — retry or check disk space".to_string()
                } else {
                    first_line.to_string()
                };
                return Err(clean_err);
            }
        };

        let resolved_tier = if let Ok(meta) = fs::metadata(&final_path) {
            let size = meta.len();
            if final_path.extension().and_then(|e| e.to_str()) == Some("flac") {
                if size > 30_000_000 { AudioQualityTier::HiResFlac24 } else { AudioQualityTier::CdFlac16 }
            } else if size > 6_000_000 {
                AudioQualityTier::StudioLossy320
            } else {
                AudioQualityTier::CloudOpus160
            }
        } else {
            AudioQualityTier::CloudOpus160
        };

        // Cache resolution entry
        let entry = CachedStreamEntry {
            query_key: query_key.clone(),
            video_id: safe_name.clone(),
            title: title.to_string(),
            artist: artist.to_string(),
            duration_secs: 0,
            format: resolved_tier.label().to_string(),
            quality_tier: resolved_tier,
            timestamp_secs: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        };
        cache.insert(entry);

        Ok((final_path, resolved_tier, format!("{} (Direct CDN)", resolved_tier.label())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_normalize_query() {
        assert_eq!(normalize_query("  The Weeknd - Blinding Lights!  "), "the weeknd - blinding lights");
        assert_eq!(normalize_query("Daft Punk / Voyager (Official)"), "daft punk voyager official");
    }

    #[test]
    fn test_cache_store_in_memory() {
        let mut store = StreamCacheStore::default();
        let entry = CachedStreamEntry {
            query_key: "Daft Punk - One More Time".to_string(),
            video_id: "FGBhQbmPwH8".to_string(),
            title: "One More Time".to_string(),
            artist: "Daft Punk".to_string(),
            duration_secs: 320,
            format: "Opus 256k".to_string(),
            quality_tier: AudioQualityTier::CloudOpus160,
            timestamp_secs: 1000,
        };

        store.insert(entry);
        let found = store.get("daft punk - one more time");
        assert!(found.is_some());
        assert_eq!(found.unwrap().video_id, "FGBhQbmPwH8");
        assert_eq!(found.unwrap().quality_tier, AudioQualityTier::CloudOpus160);
    }

    #[test]
    fn test_audio_quality_tier_hierarchy_and_properties() {
        assert!(AudioQualityTier::HiResFlac24.is_lossless());
        assert!(AudioQualityTier::CdFlac16.is_lossless());
        assert!(!AudioQualityTier::StudioLossy320.is_lossless());
        assert!(!AudioQualityTier::CloudOpus160.is_lossless());
        assert!(!AudioQualityTier::CloudAac128.is_lossless());

        assert_eq!(AudioQualityTier::HiResFlac24.sample_rate_hz(), 96000);
        assert_eq!(AudioQualityTier::CloudOpus160.sample_rate_hz(), 48000);
        assert_eq!(AudioQualityTier::StudioLossy320.nominal_bitrate_kbps(), 320);
        assert_eq!(AudioQualityTier::CloudOpus160.nominal_bitrate_kbps(), 160);

        assert!(AudioQualityTier::HiResFlac24 < AudioQualityTier::CdFlac16);
        assert!(AudioQualityTier::CdFlac16 < AudioQualityTier::StudioLossy320);
        assert!(AudioQualityTier::StudioLossy320 < AudioQualityTier::CloudOpus160);
    }

    #[test]
    fn test_v1_2_1_stream_cache_dir_and_lru_prune() {
        let dir = stream_cache_dir();
        assert!(dir.ends_with("streams"));
        assert!(dir.exists());

        let unique = format!(
            "orchestria_lru_test_{}",
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let test_dir = std::env::temp_dir().join(unique);
        fs::create_dir_all(&test_dir).unwrap();

        let f1 = test_dir.join("orchestria_stream_old.opus");
        let f2 = test_dir.join("orchestria_stream_mid.opus");
        let f3 = test_dir.join("orchestria_stream_new.opus");
        fs::write(&f1, vec![1u8; 60]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
        fs::write(&f2, vec![2u8; 60]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(15));
        fs::write(&f3, vec![3u8; 60]).unwrap();

        // Total = 180 bytes, max = 120 bytes -> oldest (f1) must be evicted
        let evicted = prune_stream_cache_in(&test_dir, 120);
        assert_eq!(evicted, 1);
        assert!(!f1.exists());
        assert!(f2.exists());
        assert!(f3.exists());

        let _ = fs::remove_dir_all(&test_dir);
    }
}
