//! Measure media from the file itself, independent of stream resolution and caching.

use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;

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

/// Computes exact track duration in seconds from Symphonia `CodecParameters`.
/// Always prefers `time_base.calc_time(n_frames)` because containers like Matroska/WebM
/// (where `time_base` is typically 1/1000 s) and MP4 (`mdhd.timescale`) express `n_frames`
/// in `time_base` ticks rather than `sample_rate` audio frames.
pub(crate) fn symphonia_duration_secs(
    cp: &symphonia::core::codecs::CodecParameters,
) -> Option<f64> {
    let n_frames = cp.n_frames.filter(|&n| n > 0)?;
    if let Some(tb) = cp.time_base {
        let time = tb.calc_time(n_frames);
        let secs = time.seconds as f64 + time.frac;
        if secs.is_finite() && secs > 0.0 {
            return Some(secs);
        }
    }
    let sr = cp.sample_rate.filter(|&r| r > 0)?;
    let secs = n_frames as f64 / sr as f64;
    if secs.is_finite() && secs > 0.0 {
        Some(secs)
    } else {
        None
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
    if let Some(dur_f) = symphonia_duration_secs(cp) {
        if dur_f >= 1.0 {
            props.duration_secs = Some(dur_f.round() as u64);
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
    let lofty_secs = ap.duration().as_secs();
    if lofty_secs > 0 {
        let should_upgrade = match props.duration_secs {
            None | Some(0) => true,
            Some(existing) => existing < 15 && lofty_secs >= existing.saturating_mul(2),
        };
        if should_upgrade {
            props.duration_secs = Some(lofty_secs);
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
            "format=format_name,bit_rate,duration:stream=codec_name,sample_rate,bits_per_raw_sample,bits_per_sample,bit_rate,channels,duration",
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
    let ff_dur = format
        .and_then(|f| f.get("duration"))
        .and_then(|v| v.as_str())
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d >= 0.0)
        .or_else(|| {
            stream
                .and_then(|st| st.get("duration"))
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d >= 0.0)
        });
    if let Some(dur) = ff_dur {
        let secs = if dur >= 1.0 { dur.round() as u64 } else { 0 };
        let should_upgrade = match props.duration_secs {
            None | Some(0) => true,
            Some(existing) => {
                (existing < 15 && secs >= existing.saturating_mul(2))
                    || (props.is_lossless != Some(true) && secs > existing.saturating_add(2))
            }
        };
        if should_upgrade {
            props.duration_secs = Some(secs);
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

    let duration_missing_or_suspect = props.duration_secs.is_none()
        || props.duration_secs == Some(0)
        || (props.is_lossless != Some(true)
            && meta.len() > 64 * 1024
            && props.duration_secs.unwrap_or(0) < 15);
    let needs_ffprobe = props.codec.is_none()
        || props.sample_rate_hz.is_none()
        || duration_missing_or_suspect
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
