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
use std::process::Command;
use std::time::UNIX_EPOCH;

const STREAM_CACHE_MAX_BYTES: u64 = 500 * 1024 * 1024;
pub const STREAM_CACHE_PROBE_SCHEMA_VERSION: u32 = 2;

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

/// Measured media properties extracted directly from audio file headers/streams.
/// Never inferred from file size; unavailable properties remain `None` and display as `Unknown`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaProperties {
    pub codec: Option<String>,
    pub container: Option<String>,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub bitrate_kbps: Option<u32>,
    pub channels: Option<u8>,
    pub duration_secs: Option<u64>,
    pub is_lossless: Option<bool>,
}

impl MediaProperties {
    pub fn has_any_measurement(&self) -> bool {
        self.codec.is_some()
            || self.sample_rate_hz.is_some()
            || self.bit_depth.is_some()
            || self.bitrate_kbps.is_some()
    }

    pub fn quality_tier(&self) -> AudioQualityTier {
        let codec_up = self.codec.as_deref().unwrap_or("").to_ascii_uppercase();
        if self.is_lossless == Some(true) || matches!(codec_up.as_str(), "FLAC" | "ALAC" | "PCM") {
            if self.bit_depth.unwrap_or(0) >= 24 || self.sample_rate_hz.unwrap_or(0) >= 88_200 {
                return AudioQualityTier::HiResFlac24;
            }
            if self.bit_depth == Some(16) {
                return AudioQualityTier::CdFlac16;
            }
            return AudioQualityTier::Unknown;
        }
        match codec_up.as_str() {
            "MP3" => match self.bitrate_kbps {
                Some(kbps) if kbps >= 256 => AudioQualityTier::StudioLossy320,
                _ => AudioQualityTier::Unknown,
            },
            "OPUS" => AudioQualityTier::CloudOpus160,
            "AAC" => AudioQualityTier::CloudAac128,
            _ => AudioQualityTier::Unknown,
        }
    }

    fn format_sample_rate(hz: u32) -> String {
        if hz % 1000 == 0 {
            format!("{} kHz", hz / 1000)
        } else {
            format!("{:.1} kHz", hz as f64 / 1000.0)
        }
    }

    /// Canonical, duration-independent label built strictly from measured properties.
    /// Shows `Unknown` for unavailable properties instead of guessing.
    pub fn format_label(&self) -> String {
        if !self.has_any_measurement() {
            return "Unknown".to_string();
        }
        let codec = self.codec.as_deref().unwrap_or("Unknown");
        let rate_str = self
            .sample_rate_hz
            .map(Self::format_sample_rate)
            .unwrap_or_else(|| "Unknown rate".to_string());

        if self.is_lossless == Some(true) {
            let depth_str = self
                .bit_depth
                .map(|b| format!("{}-bit", b))
                .unwrap_or_else(|| "Unknown-bit".to_string());
            format!("{} {} · {}", codec, depth_str, rate_str)
        } else {
            let br_str = self
                .bitrate_kbps
                .map(|b| format!("{} kbps", b))
                .unwrap_or_else(|| "Unknown kbps".to_string());
            format!("{} {} · {}", codec, br_str, rate_str)
        }
    }

    /// Compact measured media badge for Now Playing panels.
    pub fn short_label(&self) -> String {
        if !self.has_any_measurement() {
            return "Unknown".to_string();
        }
        let codec = self.codec.as_deref().unwrap_or("Unknown");
        if self.is_lossless == Some(true) {
            match (self.bit_depth, self.sample_rate_hz) {
                (Some(b), Some(sr)) => {
                    format!("{} {}-bit · {}", codec, b, Self::format_sample_rate(sr))
                }
                (Some(b), None) => format!("{} {}-bit", codec, b),
                (None, Some(sr)) => format!("{} {}", codec, Self::format_sample_rate(sr)),
                (None, None) => codec.to_string(),
            }
        } else {
            match self.bitrate_kbps {
                Some(br) => format!("{} {} kbps", codec, br),
                None => format!("{} (Unknown kbps)", codec),
            }
        }
    }
}

fn container_from_extension(path: &Path) -> Option<String> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "flac" => Some("FLAC".to_string()),
        "mp3" => Some("MP3".to_string()),
        "m4a" => Some("M4A".to_string()),
        "mp4" => Some("MP4".to_string()),
        "aac" => Some("AAC".to_string()),
        "opus" => Some("Ogg".to_string()),
        "ogg" | "oga" => Some("Ogg".to_string()),
        "webm" => Some("WebM".to_string()),
        "mkv" | "mka" => Some("Matroska".to_string()),
        "wav" => Some("WAV".to_string()),
        "aif" | "aiff" => Some("AIFF".to_string()),
        _ => None,
    }
}

fn probe_with_symphonia(path: &Path, props: &mut MediaProperties) {
    use symphonia::core::codecs::{
        CODEC_TYPE_AAC, CODEC_TYPE_ALAC, CODEC_TYPE_FLAC, CODEC_TYPE_MP3, CODEC_TYPE_NULL,
        CODEC_TYPE_OPUS, CODEC_TYPE_PCM_F32BE, CODEC_TYPE_PCM_F32LE, CODEC_TYPE_PCM_F64BE,
        CODEC_TYPE_PCM_F64LE, CODEC_TYPE_PCM_S16BE, CODEC_TYPE_PCM_S16LE, CODEC_TYPE_PCM_S24BE,
        CODEC_TYPE_PCM_S24LE, CODEC_TYPE_PCM_S32BE, CODEC_TYPE_PCM_S32LE, CODEC_TYPE_PCM_U8,
        CODEC_TYPE_VORBIS,
    };
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let Ok(file) = File::open(path) else {
        return;
    };
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    let Ok(probed) = symphonia::default::get_probe().format(
        &hint,
        mss,
        &FormatOptions::default(),
        &MetadataOptions::default(),
    ) else {
        return;
    };

    let Some(track) = probed
        .format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
    else {
        return;
    };

    let cp = &track.codec_params;
    let (codec_name, lossless) = match cp.codec {
        CODEC_TYPE_FLAC => (Some("FLAC"), Some(true)),
        CODEC_TYPE_ALAC => (Some("ALAC"), Some(true)),
        CODEC_TYPE_MP3 => (Some("MP3"), Some(false)),
        CODEC_TYPE_AAC => (Some("AAC"), Some(false)),
        CODEC_TYPE_OPUS => (Some("Opus"), Some(false)),
        CODEC_TYPE_VORBIS => (Some("Vorbis"), Some(false)),
        CODEC_TYPE_PCM_U8 | CODEC_TYPE_PCM_S16LE | CODEC_TYPE_PCM_S16BE | CODEC_TYPE_PCM_S24LE
        | CODEC_TYPE_PCM_S24BE | CODEC_TYPE_PCM_S32LE | CODEC_TYPE_PCM_S32BE
        | CODEC_TYPE_PCM_F32LE | CODEC_TYPE_PCM_F32BE | CODEC_TYPE_PCM_F64LE
        | CODEC_TYPE_PCM_F64BE => (Some("PCM"), Some(true)),
        _ => (None, None),
    };

    if let Some(c) = codec_name {
        props.codec = Some(c.to_string());
    }
    if let Some(l) = lossless {
        props.is_lossless = Some(l);
    }
    if let Some(sr) = cp.sample_rate {
        if sr > 0 {
            props.sample_rate_hz = Some(sr);
        }
    }
    if props.is_lossless == Some(true) {
        if let Some(bits) = cp.bits_per_sample.or(cp.bits_per_coded_sample) {
            if bits > 0 && bits <= 64 {
                props.bit_depth = Some(bits as u8);
            }
        }
    }
    if let Some(ch) = cp.channels {
        let cnt = ch.count();
        if cnt > 0 && cnt <= 255 {
            props.channels = Some(cnt as u8);
        }
    }
    if let (Some(n_frames), Some(sr)) = (cp.n_frames, cp.sample_rate) {
        if sr > 0 {
            props.duration_secs = Some(n_frames / sr as u64);
        }
    }
}

fn probe_with_lofty(path: &Path, props: &mut MediaProperties) {
    use lofty::file::{FileType, TaggedFileExt};
    use lofty::prelude::AudioFile;
    use lofty::probe::Probe;

    let Ok(probe) = Probe::open(path) else {
        return;
    };
    let Ok(tagged) = probe.read() else {
        return;
    };

    let (container, inferred_codec, inferred_lossless) = match tagged.file_type() {
        FileType::Flac => (Some("FLAC"), Some("FLAC"), Some(true)),
        FileType::Mpeg => (Some("MP3"), Some("MP3"), Some(false)),
        FileType::Mp4 => (Some("M4A"), None, None), // M4A can contain AAC or ALAC
        FileType::Opus => (Some("Ogg"), Some("Opus"), Some(false)),
        FileType::Vorbis => (Some("Ogg"), Some("Vorbis"), Some(false)),
        FileType::Wav => (Some("WAV"), Some("PCM"), Some(true)),
        FileType::Aiff => (Some("AIFF"), Some("PCM"), Some(true)),
        FileType::Aac => (Some("AAC"), Some("AAC"), Some(false)),
        _ => (None, None, None),
    };

    if props.container.is_none() {
        props.container = container.map(str::to_string);
    }
    if props.codec.is_none() {
        props.codec = inferred_codec.map(str::to_string);
    }
    if props.is_lossless.is_none() {
        props.is_lossless = inferred_lossless;
    }

    let ap = tagged.properties();
    if props.sample_rate_hz.is_none() {
        if let Some(sr) = ap.sample_rate() {
            if sr > 0 {
                props.sample_rate_hz = Some(sr);
            }
        }
    }
    if props.is_lossless == Some(true) && props.bit_depth.is_none() {
        if let Some(bd) = ap.bit_depth() {
            if bd > 0 {
                props.bit_depth = Some(bd);
            }
        }
    }
    if props.bitrate_kbps.is_none() {
        if let Some(br) = ap.audio_bitrate().or_else(|| ap.overall_bitrate()) {
            if br > 0 {
                props.bitrate_kbps = Some(br);
            }
        }
    }
    if props.channels.is_none() {
        if let Some(ch) = ap.channels() {
            if ch > 0 {
                props.channels = Some(ch);
            }
        }
    }
    if props.duration_secs.is_none() {
        let secs = ap.duration().as_secs();
        if secs > 0 {
            props.duration_secs = Some(secs);
        }
    }
}

fn probe_with_ffprobe(path: &Path, props: &mut MediaProperties) {
    let Ok(output) = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a:0",
            "-show_entries",
            "format=format_name,bit_rate,duration:stream=codec_name,sample_rate,bits_per_raw_sample,bits_per_sample,bit_rate,channels",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&output.stdout) else {
        return;
    };

    let stream = json
        .get("streams")
        .and_then(|s| s.as_array())
        .and_then(|a| a.first());
    let format = json.get("format");

    if let Some(st) = stream {
        if props.codec.is_none() {
            if let Some(cn) = st.get("codec_name").and_then(|v| v.as_str()) {
                let lower = cn.to_ascii_lowercase();
                let (norm, lossless) = match lower.as_str() {
                    "flac" => ("FLAC", Some(true)),
                    "alac" => ("ALAC", Some(true)),
                    "mp3" => ("MP3", Some(false)),
                    "aac" => ("AAC", Some(false)),
                    "opus" => ("Opus", Some(false)),
                    "vorbis" => ("Vorbis", Some(false)),
                    s if s.starts_with("pcm_") => ("PCM", Some(true)),
                    other => (other, None),
                };
                props.codec = Some(norm.to_string());
                if props.is_lossless.is_none() {
                    props.is_lossless = lossless;
                }
            }
        }
        if props.sample_rate_hz.is_none() {
            if let Some(sr) = st
                .get("sample_rate")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u32>().ok())
            {
                if sr > 0 {
                    props.sample_rate_hz = Some(sr);
                }
            }
        }
        if props.is_lossless == Some(true) && props.bit_depth.is_none() {
            let raw_bits = st
                .get("bits_per_raw_sample")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u8>().ok())
                .filter(|&b| b > 0);
            let sample_bits = st
                .get("bits_per_sample")
                .and_then(|v| v.as_u64())
                .and_then(|b| (b > 0 && b <= 64).then_some(b as u8));
            props.bit_depth = raw_bits.or(sample_bits);
        }
        if props.bitrate_kbps.is_none() {
            let st_br = st
                .get("bit_rate")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&b| b > 0);
            let fmt_br = format
                .and_then(|f| f.get("bit_rate"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<u64>().ok())
                .filter(|&b| b > 0);
            if let Some(bps) = st_br.or(fmt_br) {
                props.bitrate_kbps = Some(((bps + 500) / 1000) as u32);
            }
        }
        if props.channels.is_none() {
            if let Some(ch) = st.get("channels").and_then(|v| v.as_u64()) {
                if ch > 0 && ch <= 255 {
                    props.channels = Some(ch as u8);
                }
            }
        }
    }

    if props.container.is_none() {
        if let Some(fname) = format
            .and_then(|f| f.get("format_name"))
            .and_then(|v| v.as_str())
        {
            let first = fname.split(',').next().unwrap_or(fname).trim();
            let lower = first.to_ascii_lowercase();
            let norm = match lower.as_str() {
                "flac" => "FLAC",
                "mp3" => "MP3",
                "mov" | "mp4" | "m4a" => "M4A",
                "ogg" => "Ogg",
                "matroska" | "webm" => "WebM",
                "wav" => "WAV",
                "aiff" => "AIFF",
                other => other,
            };
            props.container = Some(norm.to_string());
        }
    }
    if props.duration_secs.is_none() {
        if let Some(dur) = format
            .and_then(|f| f.get("duration"))
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<f64>().ok())
        {
            if dur >= 0.0 {
                props.duration_secs = Some(dur.floor() as u64);
            }
        }
    }
}

/// Inspects the first several MPEG audio frames of an MP3 file. If all sampled frames share
/// the same standard MPEG bitrate (CBR, including LAME `Info`-tagged CBR files where container
/// byte/duration division over-reports on short clips), returns that exact frame bitrate in kbps.
/// Returns `None` for VBR files so the caller keeps the average bitrate.
fn probe_mp3_cbr_bitrate(path: &Path) -> Option<u32> {
    const MPEG1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const MPEG2_L3: [u32; 16] = [
        0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
    ];
    const MPEG1_SR: [u32; 4] = [44100, 48000, 32000, 0];
    const MPEG2_SR: [u32; 4] = [22050, 24000, 16000, 0];
    const MPEG25_SR: [u32; 4] = [11025, 12000, 8000, 0];

    let mut file = File::open(path).ok()?;
    let mut buf = vec![0u8; 65_536];
    let n = file.read(&mut buf).ok()?;
    buf.truncate(n);

    // Skip ID3v2 tag if present at start of file
    let mut pos = 0usize;
    if buf.len() >= 10 && &buf[0..3] == b"ID3" {
        let size = (((buf[6] & 0x7F) as usize) << 21)
            | (((buf[7] & 0x7F) as usize) << 14)
            | (((buf[8] & 0x7F) as usize) << 7)
            | ((buf[9] & 0x7F) as usize);
        pos = 10 + size;
    }

    let mut sampled_bitrates = Vec::with_capacity(8);
    let mut scan = pos;
    while scan + 4 <= buf.len() && sampled_bitrates.len() < 8 {
        if buf[scan] == 0xFF && (buf[scan + 1] & 0xE0) == 0xE0 {
            let version_bits = (buf[scan + 1] >> 3) & 0x03;
            let layer_bits = (buf[scan + 1] >> 1) & 0x03;
            let br_idx = ((buf[scan + 2] >> 4) & 0x0F) as usize;
            let sr_idx = ((buf[scan + 2] >> 2) & 0x03) as usize;
            let pad = ((buf[scan + 2] >> 1) & 0x01) as usize;
            if version_bits != 1 && layer_bits == 1 && br_idx > 0 && br_idx < 15 && sr_idx < 3 {
                let (kbps, sr, coeff) = match version_bits {
                    3 => (MPEG1_L3[br_idx], MPEG1_SR[sr_idx], 144usize),
                    2 => (MPEG2_L3[br_idx], MPEG2_SR[sr_idx], 72usize),
                    0 => (MPEG2_L3[br_idx], MPEG25_SR[sr_idx], 72usize),
                    _ => (0, 0, 0),
                };
                if kbps > 0 && sr > 0 {
                    let frame_len = (coeff * (kbps as usize) * 1000) / (sr as usize) + pad;
                    if frame_len >= 24 && scan + frame_len <= buf.len() {
                        // Skip Xing/Info metadata frame (only sample real audio frames)
                        let frame_slice = &buf[scan..scan + frame_len];
                        let is_meta_frame =
                            frame_slice.windows(4).any(|w| w == b"Xing" || w == b"Info");
                        if !is_meta_frame {
                            sampled_bitrates.push(kbps);
                        }
                        scan += frame_len;
                        continue;
                    }
                }
            }
        }
        scan += 1;
    }

    let first = *sampled_bitrates.first()?;
    if sampled_bitrates.len() >= 2 && sampled_bitrates.iter().all(|&b| b == first) {
        Some(first)
    } else {
        None
    }
}

/// One shared media probe used across fresh downloads, current cache, legacy cache, and tagger.
/// Reads real audio stream headers via Symphonia and Lofty, falling back to `ffprobe` only when
/// essential fields (codec, sample rate, lossless bit depth, or lossy bitrate) are unavailable.
/// Never classifies media from file size.
pub fn probe_media(path: &Path) -> Option<MediaProperties> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }

    let mut props = MediaProperties::default();
    probe_with_symphonia(path, &mut props);
    probe_with_lofty(path, &mut props);
    if props.codec.as_deref() == Some("MP3") {
        if let Some(cbr_kbps) = probe_mp3_cbr_bitrate(path) {
            props.bitrate_kbps = Some(cbr_kbps);
        }
    }

    let needs_ffprobe = props.codec.is_none()
        || props.sample_rate_hz.is_none()
        || (props.is_lossless == Some(true) && props.bit_depth.is_none())
        || (props.is_lossless == Some(false) && props.bitrate_kbps.is_none());
    if needs_ffprobe {
        probe_with_ffprobe(path, &mut props);
    }

    if props.container.is_none() {
        props.container = container_from_extension(path);
    }

    if props.has_any_measurement() {
        Some(props)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum AudioQualityTier {
    HiResFlac24,
    CdFlac16,
    StudioLossy320,
    CloudOpus160,
    CloudAac128,
    Unknown,
}

impl Default for AudioQualityTier {
    fn default() -> Self {
        AudioQualityTier::Unknown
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
            AudioQualityTier::Unknown => "UNKNOWN",
        }
    }

    pub fn short_badge(&self) -> &'static str {
        match self {
            AudioQualityTier::HiResFlac24 => "24-BIT FLAC",
            AudioQualityTier::CdFlac16 => "16-BIT FLAC",
            AudioQualityTier::StudioLossy320 => "320K MP3",
            AudioQualityTier::CloudOpus160 => "160K OPUS",
            AudioQualityTier::CloudAac128 => "128K AAC",
            AudioQualityTier::Unknown => "UNKNOWN",
        }
    }

    pub fn is_lossless(&self) -> bool {
        matches!(
            self,
            AudioQualityTier::HiResFlac24 | AudioQualityTier::CdFlac16
        )
    }

    pub fn nominal_bitrate_kbps(&self) -> u32 {
        match self {
            AudioQualityTier::HiResFlac24 => 2304,
            AudioQualityTier::CdFlac16 => 920,
            AudioQualityTier::StudioLossy320 => 320,
            AudioQualityTier::CloudOpus160 => 160,
            AudioQualityTier::CloudAac128 => 128,
            AudioQualityTier::Unknown => 0,
        }
    }

    pub fn sample_rate_hz(&self) -> u32 {
        match self {
            AudioQualityTier::HiResFlac24 => 96000,
            AudioQualityTier::CdFlac16 => 44100,
            AudioQualityTier::StudioLossy320 => 44100,
            AudioQualityTier::CloudOpus160 => 48000,
            AudioQualityTier::CloudAac128 => 44100,
            AudioQualityTier::Unknown => 0,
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
        .unwrap_or_else(|| path.file_stem().and_then(|s| s.to_str()).unwrap_or("Unknown"))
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
        let count = limit.clamp(1, 10);
        let clean_artist = artist.trim();
        let clean_title = title.trim();
        let search_expr = if !clean_artist.is_empty()
            && !clean_artist.eq_ignore_ascii_case("search query")
            && !clean_title.is_empty()
        {
            format!("ytsearch{}:{} - {}", count, clean_artist, clean_title)
        } else if !clean_title.is_empty() {
            format!("ytsearch{}:{}", count, clean_title)
        } else {
            return Err("No track query available to search alternative matches.".to_string());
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
            return Err("No alternative recordings found for this track.".to_string());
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
mod tests {
    use super::*;

    #[test]
    fn test_normalize_query() {
        assert_eq!(
            normalize_query("  The Weeknd - Blinding Lights!  "),
            "the weeknd - blinding lights"
        );
        assert_eq!(
            normalize_query("Daft Punk / Voyager (Official)"),
            "daft punk voyager official"
        );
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
            format: "Opus 160 kbps · 48 kHz".to_string(),
            quality_tier: AudioQualityTier::CloudOpus160,
            probe_schema_version: STREAM_CACHE_PROBE_SCHEMA_VERSION,
            media: Some(MediaProperties {
                codec: Some("Opus".to_string()),
                container: Some("Ogg".to_string()),
                sample_rate_hz: Some(48000),
                bit_depth: None,
                bitrate_kbps: Some(160),
                channels: Some(2),
                duration_secs: Some(320),
                is_lossless: Some(false),
            }),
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

    fn has_ffmpeg_and_ffprobe() -> bool {
        Command::new("ffmpeg")
            .arg("-version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
            && Command::new("ffprobe")
                .arg("-version")
                .output()
                .map(|o| o.status.success())
                .unwrap_or(false)
    }

    fn ffprobe_json(path: &Path) -> serde_json::Value {
        let out = Command::new("ffprobe")
            .args([
                "-v",
                "error",
                "-select_streams",
                "a:0",
                "-show_entries",
                "format=format_name,bit_rate:stream=codec_name,sample_rate,bits_per_raw_sample,bits_per_sample,bit_rate,channels",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .expect("ffprobe must run");
        assert!(out.status.success(), "ffprobe failed on {:?}", path);
        serde_json::from_slice(&out.stdout).expect("valid ffprobe json")
    }

    #[test]
    fn test_media_probe_matches_ffprobe_across_four_mislabeled_fixtures_and_cache_paths() {
        if !has_ffmpeg_and_ffprobe() {
            return;
        }

        let unique = format!(
            "orchestria_media_probe_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        let current_cache = root.join("current_cache");
        let legacy_cache = root.join("legacy_cache");
        fs::create_dir_all(&current_cache).unwrap();
        fs::create_dir_all(&legacy_cache).unwrap();

        // 1. Long 16-bit 44.1 kHz FLAC strictly > 30 MB (baseline falsely called it 24-BIT HI-RES FLAC).
        // Independent stereo white noise is incompressible so ~190s at 44.1 kHz s16 exceeds 33 MB.
        let long16_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Long 16bit");
        let long16_path = current_cache.join(format!("orchestria_stream_{}.flac", long16_name));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=d=195:c=white:r=44100:a=0.8:s=11",
                "-f",
                "lavfi",
                "-i",
                "anoisesrc=d=195:c=white:r=44100:a=0.8:s=29",
                "-filter_complex",
                "[0:a][1:a]amerge=inputs=2[a]",
                "-map",
                "[a]",
                "-sample_fmt",
                "s16",
                "-compression_level",
                "0",
            ])
            .arg(&long16_path)
            .status()
            .expect("ffmpeg long 16-bit flac");
        assert!(st.success());
        let long16_size = fs::metadata(&long16_path).unwrap().len();
        assert!(
            long16_size > 30_000_000,
            "fixture must exceed 30 MB to exercise the old size heuristic (got {} bytes)",
            long16_size
        );

        // Short 16-bit 44.1 kHz FLAC in legacy cache to verify identical label across duration & cache path
        let short16_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 16bit");
        let short16_path = legacy_cache.join(format!("orchestria_stream_{}.flac", short16_name));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:sample_rate=44100:duration=1",
                "-ac",
                "2",
                "-sample_fmt",
                "s16",
            ])
            .arg(&short16_path)
            .status()
            .expect("ffmpeg short 16-bit flac");
        assert!(st.success());

        // 2. Short 24-bit 96 kHz FLAC strictly < 30 MB (baseline falsely called it 16-BIT CD FLAC)
        let short24_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 24bit");
        let short24_path = legacy_cache.join(format!("orchestria_stream_{}.flac", short24_name));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=96000:duration=2",
                "-ac",
                "2",
                "-sample_fmt",
                "s32",
                "-bits_per_raw_sample",
                "24",
            ])
            .arg(&short24_path)
            .status()
            .expect("ffmpeg short 24-bit flac");
        assert!(st.success());
        assert!(fs::metadata(&short24_path).unwrap().len() < 30_000_000);

        // 3. Short 320 kbps MP3 (< 6 MB; baseline falsely called it 160K CLOUD OPUS)
        let mp3_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 320 MP3");
        let mp3_path = current_cache.join(format!("orchestria_stream_{}.mp3", mp3_name));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=44100:duration=2",
                "-ac",
                "2",
                "-c:a",
                "libmp3lame",
                "-b:a",
                "320k",
            ])
            .arg(&mp3_path)
            .status()
            .expect("ffmpeg 320k mp3");
        assert!(st.success());
        assert!(fs::metadata(&mp3_path).unwrap().len() < 6_000_000);

        // 4. 128 kbps AAC in M4A (baseline falsely called it 160K CLOUD OPUS)
        let aac_name = crate::harvest::yt_dlp::sanitize_filename("Probe Artist - Short 128 AAC");
        let aac_path = legacy_cache.join(format!("orchestria_stream_{}.m4a", aac_name));
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=1000:sample_rate=44100:duration=2",
                "-ac",
                "2",
                "-c:a",
                "aac",
                "-b:a",
                "128k",
            ])
            .arg(&aac_path)
            .status()
            .expect("ffmpeg 128k aac");
        assert!(st.success());

        let dirs = [current_cache.as_path(), legacy_cache.as_path()];

        // Verify Long 16-bit FLAC (> 30 MB) against FFprobe
        let (_, p_long16, tier_long16, lbl_long16) =
            StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Long 16bit")
                .expect("must locate long 16-bit FLAC");
        let ff_long16 = ffprobe_json(&long16_path);
        assert_eq!(ff_long16["streams"][0]["codec_name"], "flac");
        assert_eq!(ff_long16["streams"][0]["bits_per_raw_sample"], "16");
        assert_eq!(p_long16.codec.as_deref(), Some("FLAC"));
        assert_eq!(p_long16.container.as_deref(), Some("FLAC"));
        assert_eq!(p_long16.bit_depth, Some(16));
        assert_eq!(p_long16.sample_rate_hz, Some(44100));
        assert_eq!(tier_long16, AudioQualityTier::CdFlac16);
        assert_eq!(lbl_long16, "FLAC 16-bit · 44.1 kHz");

        // Verify identical label across different durations and cache paths (current vs legacy)
        let (_, p_short16, tier_short16, lbl_short16) =
            StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 16bit")
                .expect("must locate short 16-bit FLAC in legacy cache");
        assert_eq!(tier_short16, tier_long16);
        assert_eq!(lbl_short16, lbl_long16);
        assert_eq!(p_short16.short_label(), p_long16.short_label());

        // Verify Short 24-bit FLAC (< 30 MB) against FFprobe
        let (_, p_short24, tier_short24, lbl_short24) =
            StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 24bit")
                .expect("must locate short 24-bit FLAC");
        let ff_short24 = ffprobe_json(&short24_path);
        assert_eq!(ff_short24["streams"][0]["codec_name"], "flac");
        assert_eq!(ff_short24["streams"][0]["bits_per_raw_sample"], "24");
        assert_eq!(p_short24.codec.as_deref(), Some("FLAC"));
        assert_eq!(p_short24.bit_depth, Some(24));
        assert_eq!(p_short24.sample_rate_hz, Some(96000));
        assert_eq!(tier_short24, AudioQualityTier::HiResFlac24);
        assert_eq!(lbl_short24, "FLAC 24-bit · 96 kHz");

        // Verify Short 320 kbps MP3 against FFprobe
        let (_, p_mp3, tier_mp3, lbl_mp3) =
            StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 320 MP3")
                .expect("must locate short 320k MP3");
        let ff_mp3 = ffprobe_json(&mp3_path);
        assert_eq!(ff_mp3["streams"][0]["codec_name"], "mp3");
        assert_eq!(p_mp3.codec.as_deref(), Some("MP3"));
        assert_eq!(p_mp3.bit_depth, None);
        assert_eq!(p_mp3.sample_rate_hz, Some(44100));
        assert_eq!(p_mp3.bitrate_kbps, Some(320));
        assert_eq!(tier_mp3, AudioQualityTier::StudioLossy320);
        assert_eq!(lbl_mp3, "MP3 320 kbps · 44.1 kHz");

        // Verify 128 kbps AAC against FFprobe
        let (_, p_aac, tier_aac, lbl_aac) =
            StreamResolver::find_cached_audio_in_dirs(&dirs, "", "Probe Artist", "Short 128 AAC")
                .expect("must locate 128k AAC");
        let ff_aac = ffprobe_json(&aac_path);
        assert_eq!(ff_aac["streams"][0]["codec_name"], "aac");
        let ff_aac_kbps = ff_aac["streams"][0]["bit_rate"]
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .map(|b| ((b + 500) / 1000) as u32)
            .unwrap_or(128);
        assert_eq!(p_aac.codec.as_deref(), Some("AAC"));
        assert_eq!(p_aac.container.as_deref(), Some("M4A"));
        assert_eq!(p_aac.bit_depth, None);
        assert_eq!(p_aac.sample_rate_hz, Some(44100));
        let measured_aac_kbps = p_aac.bitrate_kbps.expect("AAC bitrate must be measured");
        assert!(
            measured_aac_kbps.abs_diff(ff_aac_kbps) <= 12,
            "AAC bitrate {} kbps should match ffprobe {} kbps",
            measured_aac_kbps,
            ff_aac_kbps
        );
        assert_eq!(tier_aac, AudioQualityTier::CloudAac128);
        assert!(lbl_aac.starts_with("AAC ") && lbl_aac.contains("44.1 kHz"));

        // Verify tagger shares the exact same probe values
        let tag_info = crate::harvest::tagger::read_tags(&short24_path).expect("tagger read_tags");
        assert_eq!(tag_info.codec.as_deref(), Some("FLAC"));
        assert_eq!(tag_info.bit_depth, Some(24));
        assert_eq!(tag_info.sample_rate, Some(96000));

        // Verify legacy pre-v2 inferred cache invalidation and lazy re-probing
        let cache_json_path = root.join("legacy_stream_cache.json");
        let legacy_json = serde_json::json!({
            "entries": {
                "probe artist - long 16bit": {
                    "query_key": "Probe Artist - Long 16bit",
                    "video_id": long16_name,
                    "title": "Long 16bit",
                    "artist": "Probe Artist",
                    "duration_secs": 0,
                    "format": "24-BIT HI-RES FLAC",
                    "quality_tier": "HiResFlac24",
                    "timestamp_secs": 12345
                }
            }
        });
        fs::write(
            &cache_json_path,
            serde_json::to_string_pretty(&legacy_json).unwrap(),
        )
        .unwrap();

        let mut loaded = StreamCacheStore::load_from_path(&cache_json_path);
        let stale = loaded.get("Probe Artist - Long 16bit").unwrap();
        assert!(
            !stale.has_verified_probe(),
            "Legacy inferred entry must be invalidated on load"
        );
        assert_eq!(stale.quality_tier, AudioQualityTier::Unknown);
        assert_eq!(stale.format, "Unknown");
        assert!(stale.media.is_none());

        let reprobed = loaded
            .get_or_reprobe("Probe Artist - Long 16bit", &long16_path)
            .expect("lazy re-probe must succeed");
        assert_eq!(reprobed.bit_depth, Some(16));
        let refreshed = loaded.get("Probe Artist - Long 16bit").unwrap();
        assert!(refreshed.has_verified_probe());
        assert_eq!(refreshed.quality_tier, AudioQualityTier::CdFlac16);
        assert_eq!(refreshed.format, "FLAC 16-bit · 44.1 kHz");

        // Verify unavailable properties display as Unknown
        let empty = MediaProperties::default();
        assert_eq!(empty.format_label(), "Unknown");
        assert_eq!(empty.short_label(), "Unknown");
        assert_eq!(empty.quality_tier(), AudioQualityTier::Unknown);

        let partial = MediaProperties {
            codec: Some("Opus".to_string()),
            is_lossless: Some(false),
            ..Default::default()
        };
        assert_eq!(partial.format_label(), "Opus Unknown kbps · Unknown rate");
        assert_eq!(partial.short_label(), "Opus (Unknown kbps)");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn describe_playback_source_and_parse_alt_matches() {
        let p = Path::new("/tmp/orchestria_stream_daft_punk_one_more_time.opus");
        let (src_live, rec_live) =
            describe_playback_source("Daft Punk - One More Time", p, false);
        assert_eq!(src_live, "YouTube Search (yt-dlp)");
        assert_eq!(rec_live, "daft_punk_one_more_time");

        let (src_cache, _) =
            describe_playback_source("https://www.youtube.com/watch?v=abc123", p, true);
        assert_eq!(src_cache, "YouTube Audio (yt-dlp) · local cache");

        let sample_json = concat!(
            r#"{"id":"vid1","title":"Song (Album)","uploader":"Official","duration":210.4,"webpage_url":"https://www.youtube.com/watch?v=vid1"}"#,
            "\n",
            "not json\n",
            r#"{"id":"vid2","title":"Song (Live)","channel":"LiveCh","duration":245,"url":"vid2"}"#,
        );
        let parsed = parse_ytdlp_search_json_lines(sample_json);
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].id, "vid1");
        assert_eq!(parsed[0].duration_secs, Some(210));
        assert_eq!(parsed[1].url, "https://www.youtube.com/watch?v=vid2");
        assert_eq!(parsed[1].uploader, "LiveCh");
    }
}
