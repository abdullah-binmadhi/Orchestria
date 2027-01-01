//! Shared enums, health labels, monotonic liveness, and device scoring helpers for the audio streamer.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Instant;

static MONOTONIC_EPOCH: OnceLock<Instant> = OnceLock::new();

/// Process-local monotonic clock in milliseconds (always `>= 1` so `0` unambiguously means unset).
#[inline]
pub fn monotonic_ms() -> u64 {
    monotonic_ms_from(Instant::now())
}

/// Converts a captured `Instant` into process-local monotonic milliseconds (`>= 1`) without
/// issuing a second OS clock read on the real-time audio callback path.
#[inline]
pub fn monotonic_ms_from(now: Instant) -> u64 {
    let origin = *MONOTONIC_EPOCH.get_or_init(|| now);
    now.saturating_duration_since(origin)
        .as_millis()
        .min((u64::MAX - 1) as u128) as u64
        + 1
}

/// Generation-scoped, lock-free callback liveness tracker shared between one opened output
/// stream generation and the recovery watchdog.
///
/// Updated at callback entry BEFORE pause early-return so both silent tracks and paused streams
/// prove real hardware clocking for their exact stream generation.
#[derive(Debug)]
pub struct CallbackLiveness {
    pub generation: u64,
    callback_seq: AtomicU64,
    last_mono_ms: AtomicU64,
}

impl CallbackLiveness {
    pub fn new(generation: u64) -> Self {
        Self {
            generation,
            callback_seq: AtomicU64::new(0),
            last_mono_ms: AtomicU64::new(0),
        }
    }

    #[inline]
    pub fn record_callback(&self, now_mono_ms: u64) {
        self.last_mono_ms.store(now_mono_ms, Ordering::Release);
        self.callback_seq.fetch_add(1, Ordering::AcqRel);
    }

    #[inline]
    pub fn seq(&self) -> u64 {
        self.callback_seq.load(Ordering::Acquire)
    }

    #[inline]
    pub fn last_mono_ms(&self) -> u64 {
        self.last_mono_ms.load(Ordering::Acquire)
    }

    #[inline]
    pub fn has_started(&self) -> bool {
        self.seq() > 0
    }

    /// Snapshot as `(generation, callback_seq, last_mono_ms)`.
    #[inline]
    pub fn snapshot(&self) -> (u64, u64, u64) {
        let seq = self.callback_seq.load(Ordering::Acquire);
        let mono = self.last_mono_ms.load(Ordering::Acquire);
        (self.generation, seq, mono)
    }
}

/// Explicit audio source arbitration priority enforced on every output callback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioSourcePriority {
    /// Priority 1: Local in-app `TrackPlayer` (streaming ring or whole-buffer editor preview).
    LocalTrackPlayer,
    /// Priority 2: System-wide capture / IPC ring (`ServoReader`) when local player is inactive.
    SystemCaptureRing,
    /// Priority 3: Clean digital silence when neither player nor capture is active.
    Silence,
}

/// Active negotiated stream format recorded when opening the physical output device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NegotiatedFormat {
    pub output_sample_rate: u32,
    pub input_sample_rate: u32,
    pub channels: u16,
    pub requested_buffer_frames: Option<u32>,
    pub active_buffer_frames: usize,
    pub fell_back_to_default_buffer: bool,
}

/// Lifecycle state of the external IPC socket/TCP listeners (`IpcAudioServer`).
/// Local playback remains available even when listeners are `Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum IpcListenerStatus {
    #[default]
    Stopped,
    Running,
    Failed(String),
}

impl IpcListenerStatus {
    pub fn is_ok(&self) -> bool {
        matches!(self, Self::Running | Self::Stopped)
    }

    pub fn error_message(&self) -> Option<&str> {
        match self {
            Self::Failed(msg) => Some(msg.as_str()),
            _ => None,
        }
    }
}

/// Plain-English live sound engine health state shown in the top bar and Audio Output tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioHealthState {
    Connecting,
    Smooth,
    SmoothExtraCushion,
    JitterAtCeiling,
    Reconnecting,
    AppOnlyFallback(String),
    Unavailable(String),
}

impl AudioHealthState {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting...",
            Self::Smooth => "Smooth",
            Self::SmoothExtraCushion => "Smooth (Auto Cushion)",
            Self::JitterAtCeiling => "Jitter at Ceiling",
            Self::Reconnecting => "Recovering...",
            Self::AppOnlyFallback(_) => "App-Only EQ",
            Self::Unavailable(_) => "Output Unavailable",
        }
    }
}

#[inline]
pub(super) fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Identifies dedicated external USB DAC/amp devices while avoiding false positives
/// on built-in speakers and wireless headphones containing "Pro" (e.g. "AirPods Pro",
/// "MacBook Pro Speakers").
pub fn is_external_usb_dac_name(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return false;
    }
    const EXCLUDED: &[&str] = &[
        "airpods",
        "macbook",
        "built-in",
        "headphone",
        "speaker",
        "studio display",
        "homepod",
        "beats",
    ];
    if EXCLUDED.iter().any(|k| n.contains(k)) {
        return false;
    }
    const USB_DAC_KEYWORDS: &[&str] = &[
        "ibasso",
        "dac",
        "fiio",
        "chord",
        "schiit",
        "ifi",
        "topping",
        "qudelix",
        "dragonfly",
        "moondrop",
        "usb audio",
        "hidizs",
        "shanling",
        "cayin",
        "questyle",
        "smsl",
        "focusrite",
        "motu",
        "rme",
        "universal audio",
        "audient",
    ];
    USB_DAC_KEYWORDS.iter().any(|k| n.contains(k))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioEngineType {
    PureRustIpc,    // Pure Rust Zero-Driver IPC Engine (/tmp/orchestria_audio.sock)
    DirectHardware, // Direct Hardware bit-perfect output with calibrated acoustic references
}

impl AudioEngineType {
    pub fn label(&self) -> &'static str {
        match self {
            AudioEngineType::PureRustIpc => "Orchestria System-Wide Sound Engine",
            AudioEngineType::DirectHardware => "Direct Hardware DAC (Bit-Perfect)",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            AudioEngineType::PureRustIpc => AudioEngineType::DirectHardware,
            AudioEngineType::DirectHardware => AudioEngineType::PureRustIpc,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackendKind {
    None,
    MacOsShmV2,
    LegacyCoreAudioLoopback,
    WindowsVirtualWasapi,
    LinuxPipeWireMonitor,
}

impl CaptureBackendKind {
    pub fn label(&self) -> &'static str {
        match self {
            Self::None => "App-Only Direct Hardware",
            Self::MacOsShmV2 => "Zero-Dot SHM HAL v2",
            Self::LegacyCoreAudioLoopback => "Legacy CoreAudio Loopback",
            Self::WindowsVirtualWasapi => "Windows Virtual Endpoint (Zero-Echo)",
            Self::LinuxPipeWireMonitor => "PipeWire/PulseAudio Virtual Sink (Zero-Echo)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SyncMode {
    Extreme,  // 256f ring + 128f HW quantum (~8.0ms total) + Fast Hermite
    Ultra,    // 512f ring + 256f HW quantum (~16.0ms total) + 16-Pt Sinc
    Balanced, // 1024f ring + 512f HW quantum (~32.0ms total) + 16-Pt Sinc
    Stable,   // 2048f ring + Auto OS Default HW quantum (~64ms+) + 16-Pt Sinc
}

impl SyncMode {
    /// Aligns 1:1 with the displayed ring buffer cushion (256 / 512 / 1024 / 2048 frames).
    pub fn target_frames(&self) -> usize {
        match self {
            SyncMode::Extreme => 256,
            SyncMode::Ultra => 512,
            SyncMode::Balanced => 1024,
            SyncMode::Stable => 2048,
        }
    }

    /// Hardware buffer negotiation is OS-managed (`cpal::BufferSize::Default`) across all platforms.
    pub fn hardware_buffer_frames(&self) -> Option<u32> {
        None
    }

    pub fn next_smoother(&self) -> Option<SyncMode> {
        match self {
            SyncMode::Extreme => Some(SyncMode::Ultra),
            SyncMode::Ultra => Some(SyncMode::Balanced),
            SyncMode::Balanced => Some(SyncMode::Stable),
            SyncMode::Stable => None,
        }
    }

    pub fn friendly_label(&self) -> &'static str {
        match self {
            SyncMode::Extreme => "Instant",
            SyncMode::Ultra => "Fast",
            SyncMode::Balanced => "Balanced",
            SyncMode::Stable => "Extra Smooth",
        }
    }

    pub fn recommended_resampler(&self) -> crate::dsp::servo::ResamplingMode {
        match self {
            SyncMode::Extreme => crate::dsp::servo::ResamplingMode::FastHermite,
            SyncMode::Ultra | SyncMode::Balanced | SyncMode::Stable => {
                crate::dsp::servo::ResamplingMode::AudiophileSinc
            }
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            SyncMode::Extreme => "EXTREME",
            SyncMode::Ultra => "ULTRA",
            SyncMode::Balanced => "BALANCED",
            SyncMode::Stable => "STABLE",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            SyncMode::Extreme => SyncMode::Ultra,
            SyncMode::Ultra => SyncMode::Balanced,
            SyncMode::Balanced => SyncMode::Stable,
            SyncMode::Stable => SyncMode::Extreme,
        }
    }

    pub fn prev(&self) -> Self {
        match self {
            SyncMode::Extreme => SyncMode::Stable,
            SyncMode::Ultra => SyncMode::Extreme,
            SyncMode::Balanced => SyncMode::Ultra,
            SyncMode::Stable => SyncMode::Balanced,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestToneMode {
    AcousticHarmonics,
    PinkNoise,
    Sine1k,
    FrequencySweep,
}

impl TestToneMode {
    pub fn to_u8(self) -> u8 {
        match self {
            TestToneMode::AcousticHarmonics => 0,
            TestToneMode::PinkNoise => 1,
            TestToneMode::Sine1k => 2,
            TestToneMode::FrequencySweep => 3,
        }
    }

    pub fn from_u8(raw: u8) -> Self {
        match raw {
            0 => TestToneMode::AcousticHarmonics,
            1 => TestToneMode::PinkNoise,
            2 => TestToneMode::Sine1k,
            3 => TestToneMode::FrequencySweep,
            _ => TestToneMode::AcousticHarmonics,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            TestToneMode::AcousticHarmonics => "Acoustic Harmonics (Chords)",
            TestToneMode::PinkNoise => "Calibrated Pink Noise",
            TestToneMode::Sine1k => "1.0 kHz Reference Sine (-7.96 dBFS)",
            TestToneMode::FrequencySweep => "20Hz-20kHz Log Sweep",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            TestToneMode::AcousticHarmonics => "Multi-octave harmonic chord (55Hz-12kHz) for real-time EQ auditioning",
            TestToneMode::PinkNoise => "Gardner -3dB/oct pink noise for acoustic response calibration",
            TestToneMode::Sine1k => "1,000 Hz -7.96 dBFS (0.4 amplitude before processing) reference sine for level & phase matching",
            TestToneMode::FrequencySweep => "20Hz - 20kHz continuous-phase logarithmic sweep (-9.12 dBFS) for resonant peak detection",
        }
    }

    pub fn next(&self) -> Self {
        match self {
            TestToneMode::AcousticHarmonics => TestToneMode::PinkNoise,
            TestToneMode::PinkNoise => TestToneMode::Sine1k,
            TestToneMode::Sine1k => TestToneMode::FrequencySweep,
            TestToneMode::FrequencySweep => TestToneMode::AcousticHarmonics,
        }
    }
}

pub(in crate::dsp::streamer) fn is_raw_alsa_pcm_name(n: &str) -> bool {
    n.contains("card=")
        || n.starts_with("hw:")
        || n.starts_with("plughw:")
        || n.starts_with("sysdefault:")
        || n.starts_with("front:")
        || n.starts_with("dmix:")
        || n.starts_with("dsnoop:")
        || n.starts_with("iec958:")
        || n.starts_with("surround")
}

pub(super) fn score_output_device_name(name: &str) -> u8 {
    let n = name.trim().to_lowercase();
    if cfg!(target_os = "linux") {
        if n == "pipewire" {
            return 0;
        }
        if n == "default" || n == "pulse" {
            return 1;
        }
        if is_raw_alsa_pcm_name(&n) {
            return 7;
        }
    }
    if n.contains("ibasso")
        || n.contains("dac")
        || n.contains("fiio")
        || n.contains("chord")
        || n.contains("schiit")
    {
        2
    } else if n.contains("headphone") {
        3
    } else if n.contains("airpods") || n.contains("bluetooth") || n.contains("beats") {
        4
    } else if n.contains("speaker") || n.contains("built-in") || n.contains("macbook") {
        5
    } else {
        6
    }
}
