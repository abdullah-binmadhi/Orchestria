//! Owned stream files, eviction, persisted measurements and cache lookup.

use super::{
    normalize_query, probe_media, AudioQualityTier, MediaProperties, StreamResolver,
    STREAM_CACHE_PROBE_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Returns the persistent stream cache directory (`~/.cache/orchestria/streams/` on Unix,
/// `%LOCALAPPDATA%/orchestria/streams/` on Windows). Uses a private isolated directory under
/// `#[cfg(test)]` so tests never pollute or race with a live Orchestria session's cache.
pub fn stream_cache_dir() -> PathBuf {
    #[cfg(test)]
    let dir = std::env::temp_dir()
        .join(format!(
            "orchestria_test_cache_{}_{:?}",
            std::process::id(),
            std::thread::current().id()
        ))
        .join("streams");
    #[cfg(not(test))]
    let dir = crate::harvest::yt_dlp::orchestria_cache_root().join("streams");
    let _ = fs::create_dir_all(&dir);
    dir
}

/// Returns `true` strictly when `path` is a regular (non-symlink) `orchestria_stream_*` file
/// whose canonical path resides directly inside `cache_dir`.
pub fn is_app_owned_cache_file_in(path: &Path, cache_dir: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !name.starts_with("orchestria_stream_") {
        return false;
    }
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() {
        return false;
    }
    let (Ok(canon_file), Ok(canon_dir)) = (fs::canonicalize(path), fs::canonicalize(cache_dir))
    else {
        return false;
    };
    canon_file.parent() == Some(canon_dir.as_path())
}

/// Returns `true` when `path` refers to an `orchestria_stream_*` path directly inside `cache_dir`,
/// even if the file itself was already evicted or deleted from disk (used to clear stale cache
/// pointers on `MissingFile` without deleting anything).
pub fn is_app_owned_cache_path_in(path: &Path, cache_dir: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if !name.starts_with("orchestria_stream_") {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let (Ok(canon_parent), Ok(canon_dir)) = (fs::canonicalize(parent), fs::canonicalize(cache_dir))
    else {
        return false;
    };
    canon_parent == canon_dir
}

/// Returns `true` strictly when `path` is a confirmed Orchestria-owned stream cache entry.
pub fn is_app_owned_cache_file(path: &Path) -> bool {
    #[cfg(test)]
    {
        is_app_owned_cache_file_in(path, &stream_cache_dir())
    }
    #[cfg(not(test))]
    {
        let cache_dir = stream_cache_dir();
        let legacy_temp = std::env::temp_dir();
        is_app_owned_cache_file_in(path, &cache_dir)
            || is_app_owned_cache_file_in(path, &legacy_temp)
    }
}

/// Returns `true` when `path` points into Orchestria's own stream cache directory (even if evicted).
pub fn is_app_owned_cache_path(path: &Path) -> bool {
    #[cfg(test)]
    {
        is_app_owned_cache_path_in(path, &stream_cache_dir())
    }
    #[cfg(not(test))]
    {
        let cache_dir = stream_cache_dir();
        let legacy_temp = std::env::temp_dir();
        is_app_owned_cache_path_in(path, &cache_dir)
            || is_app_owned_cache_path_in(path, &legacy_temp)
    }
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
    #[serde(default)]
    pub probe_schema_version: u32,
    #[serde(default)]
    pub media: Option<MediaProperties>,
    pub timestamp_secs: u64,
}

impl CachedStreamEntry {
    pub fn has_verified_probe(&self) -> bool {
        self.probe_schema_version >= STREAM_CACHE_PROBE_SCHEMA_VERSION && self.media.is_some()
    }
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
            PathBuf::from(home)
                .join(".config")
                .join("orchestria")
                .join("stream_cache.json")
        } else {
            PathBuf::from(".config/orchestria/stream_cache.json")
        }
    }

    pub fn load() -> Self {
        Self::load_from_path(&Self::cache_file_path())
    }

    pub fn load_from_path(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }

        if let Ok(mut file) = File::open(path) {
            let mut contents = String::new();
            if file.read_to_string(&mut contents).is_ok() {
                if let Ok(mut store) = serde_json::from_str::<StreamCacheStore>(&contents) {
                    store.invalidate_legacy_inferred();
                    return store;
                }
            }
        }

        Self::default()
    }

    /// Invalidates pre-v2 cache entries whose format/tier were guessed from file size
    /// so they are lazily re-probed from the actual media file before display.
    pub fn invalidate_legacy_inferred(&mut self) -> usize {
        let mut invalidated = 0usize;
        for entry in self.entries.values_mut() {
            if !entry.has_verified_probe() {
                entry.media = None;
                entry.quality_tier = AudioQualityTier::Unknown;
                entry.format = "Unknown".to_string();
                entry.probe_schema_version = 0;
                invalidated += 1;
            }
        }
        invalidated
    }

    /// Returns verified measured properties for `query_key`, lazily re-probing `file_path`
    /// if the cache entry is missing or had invalidated pre-v2 inferred values.
    pub fn get_or_reprobe(&mut self, query_key: &str, file_path: &Path) -> Option<MediaProperties> {
        let norm = normalize_query(query_key);
        if let Some(existing) = self.entries.get(&norm) {
            if existing.has_verified_probe() {
                return existing.media.clone();
            }
        }
        let probed = probe_media(file_path)?;
        let tier = probed.quality_tier();
        let label = probed.format_label();
        let dur = probed.duration_secs.unwrap_or(0) as u32;
        if let Some(entry) = self.entries.get_mut(&norm) {
            entry.media = Some(probed.clone());
            entry.quality_tier = tier;
            entry.format = label;
            if dur > 0 {
                entry.duration_secs = dur;
            }
            entry.probe_schema_version = STREAM_CACHE_PROBE_SCHEMA_VERSION;
        }
        Some(probed)
    }

    pub fn save(&self) {
        self.save_to_path(&Self::cache_file_path());
    }

    pub fn save_to_path(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }

        if let Ok(json) = serde_json::to_string_pretty(self) {
            if let Ok(mut file) = File::create(path) {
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

impl StreamResolver {
    /// Shared cache lookup used across current cache, legacy cache, and tests.
    /// Probes real media headers instead of classifying by file size.
    pub fn find_cached_audio_in_dirs(
        dirs: &[&Path],
        query: &str,
        artist: &str,
        title: &str,
    ) -> Option<(PathBuf, MediaProperties, AudioQualityTier, String)> {
        let query_key = Self::build_query_key(query, artist, title);
        let safe_name = crate::harvest::yt_dlp::sanitize_filename(&query_key);
        for dir in dirs {
            for ext in &["flac", "opus", "webm", "m4a", "mp3", "ogg", "wav"] {
                let candidate = dir.join(format!("orchestria_stream_{}.{}", safe_name, ext));
                if let Some(props) = probe_media(&candidate) {
                    let tier = props.quality_tier();
                    let label = props.format_label();
                    return Some((candidate, props, tier, label));
                }
            }
        }
        None
    }

    /// Probes both the current stream cache directory and legacy temp cache to determine
    /// if audio for this track is already downloaded, returning measured media properties.
    pub fn find_cached_audio_file(
        query: &str,
        artist: &str,
        title: &str,
    ) -> Option<(PathBuf, MediaProperties, AudioQualityTier, String)> {
        let cache_dir = stream_cache_dir();
        #[cfg(test)]
        {
            Self::find_cached_audio_in_dirs(&[&cache_dir], query, artist, title)
        }
        #[cfg(not(test))]
        {
            let legacy_temp_dir = std::env::temp_dir();
            Self::find_cached_audio_in_dirs(&[&cache_dir, &legacy_temp_dir], query, artist, title)
        }
    }
}
