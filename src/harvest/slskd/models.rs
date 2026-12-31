use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdFileResult {
    pub username: String,
    pub filename: String,
    pub size: u64,
    #[serde(alias = "bitRate")]
    pub bitrate: Option<u32>,
    pub sample_rate: Option<u32>,
    pub bit_depth: Option<u32>,
    #[serde(default)]
    pub upload_speed: Option<u64>,
    #[serde(default)]
    pub queue_length: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probed_verdict: Option<crate::harvest::spectral::SpectralAnalysisResult>,
}

impl SlskdFileResult {
    pub fn is_flac(&self) -> bool {
        self.filename.to_lowercase().ends_with(".flac")
    }

    pub fn is_wav(&self) -> bool {
        self.filename.to_lowercase().ends_with(".wav")
    }

    pub fn format_tag(&self) -> &'static str {
        let lower = self.filename.to_lowercase();
        if lower.ends_with(".flac") {
            "FLAC"
        } else if lower.ends_with(".wav") {
            "WAV"
        } else if lower.ends_with(".alac") || lower.ends_with(".m4a") {
            "ALAC"
        } else if lower.ends_with(".aiff") || lower.ends_with(".aif") {
            "AIFF"
        } else if lower.ends_with(".mp3") {
            "MP3"
        } else if lower.ends_with(".ogg") {
            "OGG"
        } else {
            "AUDIO"
        }
    }

    pub fn formatted_size(&self) -> String {
        let mb = (self.size as f64) / (1024.0 * 1024.0);
        format!("{:.1} MB", mb)
    }

    pub fn formatted_resolution(&self) -> String {
        let depth_str = match self.bit_depth {
            Some(d) if d > 0 => format!("{}-bit", d),
            _ => {
                if self.is_flac() || self.is_wav() {
                    "Lossless".to_string()
                } else {
                    "16-bit".to_string()
                }
            }
        };
        let rate_str = match self.sample_rate {
            Some(sr) if sr > 0 => {
                if sr % 1000 == 0 {
                    format!("{}kHz", sr / 1000)
                } else {
                    format!("{:.1}kHz", (sr as f32) / 1000.0)
                }
            }
            _ => "44.1kHz".to_string(),
        };
        format!("{}/{}", depth_str, rate_str)
    }

    pub fn formatted_bitrate(&self) -> String {
        match self.bitrate {
            Some(b) if b > 0 => format!("{} kbps", b),
            _ => {
                if self.is_flac() {
                    "VBR Lossless".to_string()
                } else if self.is_wav() {
                    "1411 kbps".to_string()
                } else {
                    "Lossless".to_string()
                }
            }
        }
    }

    pub fn evaluate_authenticity(&self) -> crate::harvest::nicotine::AuthenticityBadge {
        if let Some(ref probed) = self.probed_verdict {
            return match probed.verdict {
                crate::harvest::spectral::QualityVerdict::TrueLosslessHiRes
                | crate::harvest::spectral::QualityVerdict::TrueLosslessCD
                    if !probed.is_upsampled_hires =>
                {
                    crate::harvest::nicotine::AuthenticityBadge::ProbedAuthentic(
                        (probed.cutoff_freq_hz / 1000.0).round() as u32,
                    )
                }
                crate::harvest::spectral::QualityVerdict::FakeLossless(hz)
                    if probed.confidence
                        == crate::harvest::spectral::SpectralConfidence::ConfirmedFake =>
                {
                    crate::harvest::nicotine::AuthenticityBadge::ProbedFake(hz / 1000)
                }
                _ => crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(
                    probed.evidence_summary(),
                ),
            };
        }

        let lower_path = self.filename.to_lowercase();
        let suspect_tokens = [
            "transcode",
            "upscale",
            "upscaled",
            "lossy to flac",
            "youtube",
            "yt-dlp",
            "128k to flac",
            "converted",
            "webrip 128",
            "soundclick",
            "webrip",
            "spotify-rip",
            "spotdl",
            "aac2flac",
            "mp3toflac",
            "opus2flac",
            "fake flac",
            "fakeflac",
            "lossy-master",
            "rip from youtube",
            "re-encoded",
            "192k to flac",
            "256k to flac",
            "320k to flac",
        ];
        for token in suspect_tokens {
            if lower_path.contains(token) {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Path contains '{}'",
                    token
                ));
            }
        }

        let is_lossless = self.is_flac()
            || self.is_wav()
            || lower_path.ends_with(".alac")
            || lower_path.ends_with(".aiff")
            || lower_path.ends_with(".aif");

        let sample_rate = self.sample_rate.unwrap_or(44100);
        let bit_depth = self.bit_depth.unwrap_or(16);
        let br = self.bitrate.unwrap_or(0);
        let mb = (self.size as f64) / (1024.0 * 1024.0);

        if is_lossless {
            if (br == 128 || br == 160 || br == 192 || br == 256 || br == 320)
                && mb > 0.0
                && mb < 18.0
            {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Lossless container reports exact lossy bitrate of {} kbps",
                    br
                ));
            }
            if br > 0 && br < 500 && mb > 0.0 && mb < 15.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for true lossless audio",
                    br
                ));
            }
            if self.is_flac() && mb > 0.0 && mb < 4.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "File size ({:.1} MB) is too small to contain true lossless audio",
                    mb
                ));
            }
            if self.is_wav() && mb > 0.0 && mb < 8.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "WAV size ({:.1} MB) is too small for uncompressed PCM audio",
                    mb
                ));
            }
        }

        if bit_depth >= 24 || sample_rate >= 88200 {
            if br > 0 && br < 1200 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is implausibly low for genuine {}/{}",
                    br, bit_depth, sample_rate
                ));
            }
            return crate::harvest::nicotine::AuthenticityBadge::GenuineHiRes(
                bit_depth,
                sample_rate / 1000,
            );
        }

        if sample_rate == 44100 && bit_depth == 16 {
            if br > 0 && br < 400 && mb > 0.0 && mb < 12.0 {
                return crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(format!(
                    "Bitrate {} kbps is too low for Red Book CD FLAC",
                    br
                ));
            }
            return crate::harvest::nicotine::AuthenticityBadge::GenuineCD;
        }

        if is_lossless {
            crate::harvest::nicotine::AuthenticityBadge::PlausibleLossless
        } else {
            crate::harvest::nicotine::AuthenticityBadge::SuspectTranscode(
                "Lossy container format".to_string(),
            )
        }
    }

    pub fn evaluate_speed_tier(&self) -> crate::harvest::nicotine::SpeedTier {
        let speed_kb = self
            .upload_speed
            .map(|s| (s as f32) / 1024.0)
            .unwrap_or(0.0);
        let q = self.queue_length as usize;
        if q > 4 || (speed_kb > 0.0 && speed_kb < 300.0) {
            crate::harvest::nicotine::SpeedTier::CongestedQueue
        } else if speed_kb >= 1500.0 && q <= 1 {
            crate::harvest::nicotine::SpeedTier::HighSpeedPeer
        } else if speed_kb >= 400.0 && q <= 3 {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        } else if speed_kb > 0.0 {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        } else {
            crate::harvest::nicotine::SpeedTier::StandardPeer
        }
    }

    pub fn formatted_eta(&self) -> String {
        let speed_kbytes_sec = self
            .upload_speed
            .map(|s| (s as f64) / 1024.0)
            .unwrap_or(1000.0);
        let size_kb = (self.size as f64) / 1024.0;
        let secs = (size_kb / speed_kbytes_sec.max(1.0)).round() as u64;
        let base_eta = if secs <= 3 {
            "ETA: ~3s".to_string()
        } else if secs < 60 {
            format!("ETA: ~{}s", secs)
        } else {
            format!("ETA: ~{}m {}s", secs / 60, secs % 60)
        };

        if self.queue_length > 0 {
            format!("{} (Q:{})", base_eta, self.queue_length)
        } else {
            base_eta
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdTransferFile {
    pub username: String,
    pub filename: String,
    pub size: u64,
    pub state: String,
    pub bytes_transferred: u64,
    pub percent_complete: f32,
    pub average_speed: f64,
    pub remaining_time: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdDownloadStatus {
    pub username: String,
    pub filename: String,
    pub percent: f32,
    pub speed_bytes_per_sec: u64,
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdServerStatus {
    pub address: Option<String>,
    pub ip_end_point: Option<String>,
    pub state: Option<String>,
    #[serde(default)]
    pub is_connected: bool,
    #[serde(default)]
    pub is_connecting: bool,
    #[serde(default)]
    pub is_logged_in: bool,
    #[serde(default)]
    pub is_logging_in: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdApplicationInfo {
    pub user: Option<SlskdUserInfo>,
    pub server: Option<SlskdServerStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SoulseekLoginStatus {
    Valid,
    InvalidCredentials(String),
    Connecting,
    Offline,
}

impl SoulseekLoginStatus {
    pub fn is_valid(&self) -> bool {
        matches!(self, SoulseekLoginStatus::Valid)
    }

    pub fn display_badge(&self) -> &'static str {
        match self {
            SoulseekLoginStatus::Valid => "Verified",
            SoulseekLoginStatus::InvalidCredentials(_) => "Wrong Password",
            SoulseekLoginStatus::Connecting => "Connecting",
            SoulseekLoginStatus::Offline => "Offline",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlskdUserInfo {
    pub username: Option<String>,
}
