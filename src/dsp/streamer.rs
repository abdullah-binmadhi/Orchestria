//! Cross-Platform Low-Latency Audio Streamer in pure Rust.
//!
//! Bridges desktop audio into Orchestria's 64-bit DSP pipeline and physical DAC:
//! - macOS HAL v2: Zero-Dot POSIX Shared Memory (`/orchestria_audio_shm`, zero CoreAudio input streams).
//! - Windows: Isolated virtual audio endpoint + WASAPI capture & playback (zero echo).
//! - Linux: User-space PipeWire/PulseAudio null-sink (`Orchestria_Audio.monitor`, zero echo, zero sudo).

use super::servo::{create_servo_ring_buffer, ServoControl, ServoReader, ServoWriter};
use super::shm_capture::ShmCaptureHandle;
use super::{AudioPipeline, PipelineParams, TelemetrySnapshot};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, Stream, StreamConfig};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Plain-English live sound engine health state shown in the top bar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioHealthState {
    Connecting,
    Smooth,
    SmoothExtraCushion,
    Reconnecting,
    AppOnlyFallback(String),
}

impl AudioHealthState {
    pub fn short_label(&self) -> &'static str {
        match self {
            Self::Connecting => "Connecting...",
            Self::Smooth => "Smooth",
            Self::SmoothExtraCushion => "Smooth (Extra Cushion)",
            Self::Reconnecting => "Reconnecting...",
            Self::AppOnlyFallback(_) => "App-Only EQ",
        }
    }
}

#[inline]
fn now_epoch_ms() -> u64 {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    /// Preferred OS hardware audio callback quantum (`cpal::BufferSize::Fixed`), with automatic fallback to `Default`.
    pub fn hardware_buffer_frames(&self) -> Option<u32> {
        match self {
            SyncMode::Extreme => Some(128),
            SyncMode::Ultra => Some(256),
            SyncMode::Balanced => Some(512),
            SyncMode::Stable => None,
        }
    }

    pub fn recommended_resampler(&self) -> super::servo::ResamplingMode {
        match self {
            SyncMode::Extreme => super::servo::ResamplingMode::FastHermite,
            SyncMode::Ultra | SyncMode::Balanced | SyncMode::Stable => {
                super::servo::ResamplingMode::AudiophileSinc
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
    pub fn label(&self) -> &'static str {
        match self {
            TestToneMode::AcousticHarmonics => "Acoustic Harmonics (Chords)",
            TestToneMode::PinkNoise => "Calibrated Pink Noise",
            TestToneMode::Sine1k => "1.0 kHz Reference Sine",
            TestToneMode::FrequencySweep => "20Hz-20kHz Log Sweep",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            TestToneMode::AcousticHarmonics => "Multi-octave harmonic chord (55Hz-12kHz) for real-time EQ auditioning",
            TestToneMode::PinkNoise => "Gardner -3dB/oct pink noise for acoustic response calibration",
            TestToneMode::Sine1k => "1,000 Hz 0.0dBFS calibrated sine wave for level & phase matching",
            TestToneMode::FrequencySweep => "20Hz - 20kHz logarithmic acoustic sweep for resonant peak detection",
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

#[cfg(target_os = "macos")]
#[repr(C)]
#[allow(non_snake_case)]
struct AudioObjectPropertyAddress {
    mSelector: u32,
    mScope: u32,
    mElement: u32,
}

#[cfg(target_os = "macos")]
#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectSetPropertyData(
        inObjectID: u32,
        inAddress: *const AudioObjectPropertyAddress,
        inQualifierDataSize: u32,
        inQualifierData: *const std::ffi::c_void,
        inDataSize: u32,
        inData: *const std::ffi::c_void,
    ) -> i32;
}

#[cfg(target_os = "macos")]
pub fn get_macos_default_output_id() -> Option<u32> {
    crate::driver::get_default_output_device_id()
}

#[cfg(target_os = "macos")]
pub fn get_macos_device_id_by_keyword(keyword: &str) -> Option<u32> {
    crate::driver::get_device_id_by_name(keyword)
}

#[cfg(target_os = "macos")]
pub fn set_macos_system_output_to_device_id(target_id: u32) -> Result<(), String> {
    crate::driver::set_default_output_device_id(target_id)?;
    unsafe {
        let addr_set = AudioObjectPropertyAddress {
            mSelector: 0x734f7574, // 'sOut' (System Alert Output)
            mScope: 0x676c6f62,     // 'glob'
            mElement: 0,
        };
        let _ = AudioObjectSetPropertyData(
            1,
            &addr_set,
            0,
            std::ptr::null(),
            4,
            &target_id as *const _ as *const _,
        );
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn set_macos_system_output_to_blackhole() -> Result<String, String> {
    let bh_id = get_macos_device_id_by_keyword("blackhole")
        .ok_or_else(|| "BlackHole 2ch device not found in CoreAudio".to_string())?;
    set_macos_system_output_to_device_id(bh_id)?;
    Ok("macOS Default Output set to BlackHole 2ch (Speakers Muted)".to_string())
}

#[cfg(target_os = "macos")]
pub fn set_macos_system_output_to_hardware() -> Result<String, String> {
    let hw_id = crate::driver::first_physical_output_device_id()
        .ok_or_else(|| "No hardware output device found in CoreAudio".to_string())?;
    set_macos_system_output_to_device_id(hw_id)?;
    crate::driver::auto_heal_device_volume_and_mute(hw_id);
    let name = crate::driver::get_device_name(hw_id).unwrap_or_else(|| format!("ID {}", hw_id));
    Ok(format!("macOS Default Output restored to hardware ({})", name))
}

#[cfg(not(target_os = "macos"))]
pub fn get_macos_default_output_id() -> Option<u32> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn get_macos_device_id_by_keyword(_keyword: &str) -> Option<u32> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn set_macos_system_output_to_device_id(_target_id: u32) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "macos"))]
pub fn set_macos_system_output_to_blackhole() -> Result<String, String> {
    Ok("Non-macOS platform".to_string())
}

#[cfg(not(target_os = "macos"))]
pub fn set_macos_system_output_to_hardware() -> Result<String, String> {
    Ok("Non-macOS platform".to_string())
}

/// Output device that was the system default before Orchestria routed system audio to its virtual device (0 = none).
#[cfg(target_os = "macos")]
static OUTPUT_BEFORE_LOOPBACK: AtomicU32 = AtomicU32::new(0);

#[cfg(target_os = "macos")]
fn remember_output_before_loopback(device_id: u32) {
    if let Some(name) = crate::driver::get_device_name(device_id) {
        if !crate::driver::is_virtual_audio_device_name(&name) {
            OUTPUT_BEFORE_LOOPBACK.store(device_id, Ordering::SeqCst);
        }
    }
}

/// Puts system output back on the real hardware device it had before virtual routing, if Orchestria changed it.
#[cfg(target_os = "macos")]
pub fn restore_system_output() {
    let saved = OUTPUT_BEFORE_LOOPBACK.swap(0, Ordering::SeqCst);
    if saved != 0 {
        if let Some(name) = crate::driver::get_device_name(saved) {
            if !crate::driver::is_virtual_audio_device_name(&name) {
                if set_macos_system_output_to_device_id(saved).is_ok() {
                    crate::driver::auto_heal_device_volume_and_mute(saved);
                    return;
                }
            }
        }
    }
    // Fallback: if current default is still a virtual device, rescue onto any available physical output.
    if let Some(cur) = get_macos_default_output_id() {
        if let Some(name) = crate::driver::get_device_name(cur) {
            if crate::driver::is_virtual_audio_device_name(&name) {
                let _ = set_macos_system_output_to_hardware();
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn restore_system_output() {
    #[cfg(target_os = "linux")]
    crate::driver::linux::teardown_virtual_sink(None, None);
}

fn score_output_device_name(name: &str) -> u8 {
    let n = name.trim().to_lowercase();
    if n.contains("ibasso") || n.contains("dac") || n.contains("fiio") || n.contains("chord") || n.contains("schiit") {
        0
    } else if cfg!(target_os = "linux") && n == "pipewire" {
        1
    } else if cfg!(target_os = "linux") && (n == "default" || n == "pulse") {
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

pub struct AudioStreamer {
    pub sync_mode: SyncMode,
    pub engine_type: AudioEngineType,
    pub is_running: Arc<AtomicBool>,
    pub want_running: Arc<AtomicBool>,
    pub is_paused: Arc<AtomicBool>,
    pub test_tone_active: Arc<AtomicBool>,
    pub test_tone_mode: Arc<Mutex<TestToneMode>>,
    pub needs_rebuild: Arc<AtomicBool>,
    pub last_callback_epoch_ms: Arc<AtomicU64>,
    pub dsp_load_per_mille: Arc<AtomicU32>,
    pub active_hw_buffer_frames: Arc<std::sync::atomic::AtomicUsize>,
    pub captured_frames_total: Arc<AtomicU64>,
    pub system_volume_bits: Arc<AtomicU32>,
    pub pipeline: Arc<Mutex<AudioPipeline>>,
    pub player: Arc<super::player::TrackPlayer>,
    pub selected_input_name: Option<String>,
    pub selected_output_name: Option<String>,
    pub user_pinned_output: bool,
    known_output_devices: Vec<String>,
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    last_hotplug_probe_ms: u64,
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    last_volume_poll_ms: u64,
    last_retry_ms: u64,
    retry_backoff_ms: u64,
    pub saved_physical_output_id: Option<u32>,
    pub ipc_server: Option<Arc<super::transport::IpcAudioServer>>,
    pub input_capture_enabled: Arc<AtomicBool>,
    pub chip_profile: Arc<Mutex<super::hardware_detect::HardwareChipProfile>>,
    input_stream: Option<Stream>,
    output_stream: Option<Stream>,
    servo_control: Option<ServoControl>,
    writer_handle: Option<Arc<Mutex<ServoWriter>>>,
    param_tx: Mutex<Option<rtrb::Producer<PipelineParams>>>,
    param_sync_dirty: AtomicBool,
    telemetry_snapshot: Arc<Mutex<TelemetrySnapshot>>,
    health_state: AudioHealthState,
    pending_health_notice: Option<String>,
    started_at_epoch_ms: u64,
    fast_boot_retries: u8,
    last_underrun_sample: (u64, u64),
    shm_capture: Option<ShmCaptureHandle>,
    active_capture_backend: CaptureBackendKind,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    saved_linux_sink: Option<String>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    linux_null_sink_module: Option<u32>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    linux_capture: Option<LinuxCaptureHandle>,
    #[cfg(target_os = "linux")]
    linux_output: Option<LinuxOutputStream>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    saved_windows_output_name: Option<String>,
}

#[cfg(target_os = "linux")]
struct LinuxOutputStream {
    stop_flag: Arc<AtomicBool>,
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(target_os = "linux")]
impl LinuxOutputStream {
    /// Streams real-time DSP output directly to a specific PipeWire/PulseAudio physical sink via `pacat`.
    /// Bypasses ALSA's `libasound_module_pcm_pipewire.so` (which can deadlock in `snd_pcm_prepare`
    /// on Asahi Linux / multi-channel convolver graphs) and pins output straight to the hardware sink
    /// so `Orchestria_Audio` capture never feeds back.
    fn start_pacat<F>(
        sample_rate: u32,
        target_sink: Option<&str>,
        needs_rebuild: Arc<AtomicBool>,
        mut render_block: F,
    ) -> Result<Self, String>
    where
        F: FnMut(&mut [f32]) + Send + 'static,
    {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let mut cmd = Command::new("pacat");
        cmd.args([
            "--playback",
            "--format=float32le",
            &format!("--rate={}", sample_rate.max(8000)),
            "--channels=2",
            "--latency-msec=30",
            "--process-time-msec=10",
            "--client-name=Orchestria",
            "--stream-name=Orchestria DSP Output",
        ]);
        if let Some(sink) = target_sink {
            if !sink.is_empty() {
                cmd.args(["--device", sink]);
            }
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to spawn pacat playback backend: {}", e))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to open pacat stdin pipe".to_string())?;

        // Shrink the kernel pipe buffer to 16 KiB (1 page on 16K Apple Silicon / 4 pages on 4K x86)
        // so PipeWire's own hardware clock paces stdin.write_all() cleanly without software sleep drift.
        {
            use std::os::unix::io::AsRawFd;
            extern "C" {
                fn fcntl(fd: i32, cmd: i32, ...) -> i32;
            }
            const F_SETPIPE_SZ: i32 = 1031;
            unsafe {
                let _ = fcntl(stdin.as_raw_fd(), F_SETPIPE_SZ, 16384i32);
            }
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let child_arc = Arc::new(Mutex::new(Some(child)));

        let thread = std::thread::Builder::new()
            .name("orchestria-linux-pacat".to_string())
            .spawn(move || {
                const BLOCK_FRAMES: usize = 512;
                let mut pcm = [0.0f32; BLOCK_FRAMES * 2];
                let mut bytes = [0u8; BLOCK_FRAMES * 2 * 4];

                while !stop_clone.load(Ordering::Relaxed) {
                    pcm.fill(0.0);
                    render_block(&mut pcm);

                    for (i, &sample) in pcm.iter().enumerate() {
                        let clamped = if sample.is_finite() {
                            sample.clamp(-0.995, 0.995)
                        } else {
                            0.0
                        };
                        let b = clamped.to_le_bytes();
                        let off = i * 4;
                        bytes[off] = b[0];
                        bytes[off + 1] = b[1];
                        bytes[off + 2] = b[2];
                        bytes[off + 3] = b[3];
                    }

                    if stdin.write_all(&bytes).is_err() {
                        if !stop_clone.load(Ordering::Relaxed) {
                            needs_rebuild.store(true, Ordering::SeqCst);
                        }
                        break;
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn pacat playback thread: {}", e))?;

        Ok(Self {
            stop_flag,
            stop_tx: None,
            child: child_arc,
            thread: Some(thread),
        })
    }

    fn open_with_timeout<F>(
        timeout: std::time::Duration,
        build_and_play: F,
    ) -> Result<Self, String>
    where
        F: FnOnce() -> Result<Stream, String> + Send + 'static,
    {
        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();

        let thread = std::thread::Builder::new()
            .name("orchestria-linux-output".to_string())
            .spawn(move || match build_and_play() {
                Ok(stream) => {
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv();
                    let _ = stream.pause();
                    drop(stream);
                }
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                }
            })
            .map_err(|e| format!("Failed to spawn Linux output thread: {}", e))?;

        match ready_rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(Self {
                stop_flag: Arc::new(AtomicBool::new(false)),
                stop_tx: Some(stop_tx),
                child: Arc::new(Mutex::new(None)),
                thread: Some(thread),
            }),
            Ok(Err(e)) => {
                let _ = thread.join();
                Err(e)
            }
            Err(_) => {
                drop(stop_tx);
                Err("Audio output open timed out (PipeWire/ALSA backend did not respond in 1.5s)".to_string())
            }
        }
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.stop_tx.take();
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(target_os = "linux")]
impl Drop for LinuxOutputStream {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct LinuxCaptureHandle {
    stop_flag: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LinuxCaptureHandle {
    #[cfg(target_os = "linux")]
    fn start(
        sample_rate: u32,
        writer: Arc<Mutex<ServoWriter>>,
        is_paused: Arc<AtomicBool>,
        captured_frames_total: Arc<AtomicU64>,
        needs_rebuild: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        use std::io::Read;
        use std::process::{Command, Stdio};

        let mut child = Command::new("parec")
            .args([
                "-d",
                &format!("{}.monitor", crate::driver::linux::ORCHESTRIA_LINUX_SINK),
                "--format=float32le",
                &format!("--rate={}", sample_rate),
                "--channels=2",
                "--latency-msec=15",
                "--process-time-msec=5",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to spawn parec for Orchestria_Audio.monitor: {}", e))?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to capture parec stdout".to_string())?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let child_arc = Arc::new(Mutex::new(Some(child)));

        let thread = std::thread::Builder::new()
            .name("orchestria-linux-capture".to_string())
            .spawn(move || {
                let mut byte_buf = [0u8; 4096]; // 512 stereo f32 frames
                let mut frames = [[0.0f32, 0.0f32]; 512];
                let mut carry = [0u8; 8];
                let mut carry_len = 0usize;

                while !stop_clone.load(Ordering::Relaxed) {
                    match stdout.read(&mut byte_buf) {
                        Ok(0) => {
                            if !stop_clone.load(Ordering::Relaxed) {
                                needs_rebuild.store(true, Ordering::SeqCst);
                            }
                            break;
                        }
                        Ok(n) => {
                            if is_paused.load(Ordering::Relaxed) {
                                carry_len = 0;
                                continue;
                            }
                            let mut offset = 0usize;
                            let mut total_frames = 0usize;

                            if carry_len > 0 {
                                let need = 8 - carry_len;
                                if n < need {
                                    carry[carry_len..carry_len + n].copy_from_slice(&byte_buf[..n]);
                                    carry_len += n;
                                    continue;
                                }
                                carry[carry_len..8].copy_from_slice(&byte_buf[..need]);
                                let l = f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]);
                                let r = f32::from_le_bytes([carry[4], carry[5], carry[6], carry[7]]);
                                frames[0] = [l, r];
                                total_frames = 1;
                                offset = need;
                                carry_len = 0;
                            }

                            let rem = n - offset;
                            let whole = rem / 8;
                            for i in 0..whole {
                                if total_frames >= frames.len() {
                                    break;
                                }
                                let b = &byte_buf[offset + i * 8..offset + i * 8 + 8];
                                let l = f32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                                let r = f32::from_le_bytes([b[4], b[5], b[6], b[7]]);
                                frames[total_frames] = [l, r];
                                total_frames += 1;
                            }
                            let tail = rem % 8;
                            if tail > 0 {
                                carry[..tail].copy_from_slice(&byte_buf[n - tail..n]);
                                carry_len = tail;
                            }

                            if total_frames > 0 {
                                captured_frames_total.fetch_add(total_frames as u64, Ordering::Relaxed);
                                if let Ok(mut w) = writer.lock() {
                                    w.write(&frames[..total_frames]);
                                }
                            }
                        }
                        Err(_) => {
                            if !stop_clone.load(Ordering::Relaxed) {
                                needs_rebuild.store(true, Ordering::SeqCst);
                            }
                            break;
                        }
                    }
                }
            })
            .map_err(|e| format!("Failed to spawn Linux capture thread: {}", e))?;

        Ok(Self {
            stop_flag,
            child: child_arc,
            thread: Some(thread),
        })
    }

    fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock() {
            if let Some(mut c) = guard.take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl AudioStreamer {
    pub fn new(mut pipeline: AudioPipeline) -> Self {
        let sr = pipeline.sample_rate;
        let saved_flavor = crate::dsp::volume_storage::load_dac_flavor_setting();
        pipeline.set_dac_flavor(saved_flavor);
        let initial_outputs = Self::available_output_names();
        let default_output = initial_outputs.first().cloned();
        let initial_chip = super::hardware_detect::HardwareChipProfile::detect(default_output.as_deref());
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        Self {
            sync_mode: SyncMode::Balanced,
            engine_type: AudioEngineType::PureRustIpc,
            is_running: Arc::new(AtomicBool::new(false)),
            want_running: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            test_tone_active: Arc::new(AtomicBool::new(false)),
            test_tone_mode: Arc::new(Mutex::new(TestToneMode::AcousticHarmonics)),
            needs_rebuild: Arc::new(AtomicBool::new(false)),
            last_callback_epoch_ms: Arc::new(AtomicU64::new(0)),
            dsp_load_per_mille: Arc::new(AtomicU32::new(12)),
            active_hw_buffer_frames: Arc::new(std::sync::atomic::AtomicUsize::new(512)),
            captured_frames_total: Arc::new(AtomicU64::new(0)),
            system_volume_bits: {
                let (_, saved_scalar) = crate::dsp::volume_storage::load_volume_settings();
                Arc::new(AtomicU32::new(saved_scalar.to_bits()))
            },
            pipeline: Arc::new(Mutex::new(pipeline)),
            player: Arc::new(super::player::TrackPlayer::new(sr)),
            selected_input_name: None,
            selected_output_name: None,
            user_pinned_output: false,
            known_output_devices: initial_outputs,
            last_hotplug_probe_ms: now_ms,
            last_volume_poll_ms: 0,
            last_retry_ms: 0,
            retry_backoff_ms: 2000,
            saved_physical_output_id: None,
            ipc_server: None,
            input_capture_enabled: Arc::new(AtomicBool::new(false)),
            chip_profile: Arc::new(Mutex::new(initial_chip)),
            input_stream: None,
            output_stream: None,
            servo_control: None,
            writer_handle: None,
            param_tx: Mutex::new(None),
            param_sync_dirty: AtomicBool::new(false),
            telemetry_snapshot: Arc::new(Mutex::new(TelemetrySnapshot::default())),
            health_state: AudioHealthState::Connecting,
            pending_health_notice: None,
            started_at_epoch_ms: 0,
            fast_boot_retries: 0,
            last_underrun_sample: (0, 0),
            shm_capture: None,
            linux_capture: None,
            #[cfg(target_os = "linux")]
            linux_output: None,
            active_capture_backend: CaptureBackendKind::None,
            saved_linux_sink: None,
            linux_null_sink_module: None,
            saved_windows_output_name: None,
        }
    }

    pub fn active_capture_backend(&self) -> CaptureBackendKind {
        self.active_capture_backend
    }

    pub fn health_state(&self) -> AudioHealthState {
        self.health_state.clone()
    }

    pub fn take_health_notice(&mut self) -> Option<String> {
        self.pending_health_notice.take()
    }

    /// Snapshots the UI-side `AudioPipeline` configuration and pushes it over a lock-free
    /// `rtrb` queue to the audio-thread-owned pipeline without blocking live audio.
    pub fn publish_pipeline_params(&self) {
        let params = match self.pipeline.lock() {
            Ok(pipe) => pipe.snapshot_params(),
            Err(_) => {
                self.param_sync_dirty.store(true, Ordering::Release);
                return;
            }
        };
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            if let Some(tx) = tx_guard.as_mut() {
                if tx.push(params).is_err() {
                    self.param_sync_dirty.store(true, Ordering::Release);
                } else {
                    self.param_sync_dirty.store(false, Ordering::Release);
                }
            }
        } else {
            self.param_sync_dirty.store(true, Ordering::Release);
        }
    }

    /// Returns the latest non-blocking meter snapshot published by the audio thread.
    pub fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.telemetry_snapshot
            .lock()
            .map(|s| *s)
            .unwrap_or_default()
    }

    pub fn set_dac_flavor(&self, flavor: super::enhancer::DacHardwareFlavor) {
        if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.set_dac_flavor(flavor);
        }
        self.publish_pipeline_params();
        crate::dsp::volume_storage::save_dac_flavor_setting(flavor);
    }

    pub fn cycle_dac_flavor(&self) -> super::enhancer::DacHardwareFlavor {
        let new_flavor = if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.cycle_dac_flavor()
        } else {
            super::enhancer::DacHardwareFlavor::StockOemPlus
        };
        self.publish_pipeline_params();
        crate::dsp::volume_storage::save_dac_flavor_setting(new_flavor);
        new_flavor
    }

    pub fn cycle_dac_flavor_reverse(&self) -> super::enhancer::DacHardwareFlavor {
        let new_flavor = if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.dac_mimicker.cycle_flavor_reverse()
        } else {
            super::enhancer::DacHardwareFlavor::StockOemPlus
        };
        self.publish_pipeline_params();
        crate::dsp::volume_storage::save_dac_flavor_setting(new_flavor);
        new_flavor
    }

    pub fn current_dac_flavor(&self) -> super::enhancer::DacHardwareFlavor {
        if let Ok(pipe) = self.pipeline.lock() {
            pipe.current_dac_flavor()
        } else {
            super::enhancer::DacHardwareFlavor::StockOemPlus
        }
    }

    pub fn hardware_chip_profile(&self) -> super::hardware_detect::HardwareChipProfile {
        if let Ok(prof) = self.chip_profile.lock() {
            prof.clone()
        } else {
            super::hardware_detect::HardwareChipProfile::default()
        }
    }

    pub fn update_chip_profile(&self, profile: super::hardware_detect::HardwareChipProfile) {
        if let Ok(mut lock) = self.chip_profile.lock() {
            *lock = profile;
        }
    }

    pub fn available_input_names() -> Vec<String> {
        #[cfg(target_os = "windows")]
        if crate::driver::windows::is_headless_windows_ci() {
            return vec!["Pure Rust IPC Transport (/tmp/orchestria_audio.sock)".to_string()];
        }

        let mut list = Vec::new();
        let host = cpal::default_host();
        if let Ok(devs) = host.input_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    let n = name.to_lowercase();
                    // Only virtual loopback sources (never real microphones).
                    let is_virtual_source = crate::driver::is_virtual_audio_device_name(&name)
                        || n.contains(".monitor");
                    if is_virtual_source && !n.contains("mic") && !list.contains(&name) {
                        list.push(name);
                    }
                }
            }
        }
        #[cfg(target_os = "macos")]
        if crate::driver::installed_driver_version()
            .map(|v| v >= crate::driver::bundle::EXPECTED_DRIVER_BUNDLE_VERSION)
            .unwrap_or(false)
            && crate::driver::get_device_id_by_name("Orchestria Audio").is_some()
        {
            list.insert(0, "Orchestria Audio (Zero-Dot SHM v2)".to_string());
        }
        list.push("Pure Rust IPC Transport (/tmp/orchestria_audio.sock)".to_string());
        list.sort_by_key(|name| {
            let n = name.to_lowercase();
            if n.contains("orchestria") {
                0
            } else if n.contains("blackhole") || n.contains("vb-audio") || n.contains("cable") {
                1
            } else {
                2
            }
        });
        list
    }

    pub fn available_output_names() -> Vec<String> {
        #[cfg(target_os = "windows")]
        if crate::driver::windows::is_headless_windows_ci() {
            return vec!["Default Audio Output".to_string()];
        }

        let host = cpal::default_host();
        let mut list = Vec::new();
        if let Ok(devs) = host.output_devices() {
            for d in devs {
                if let Ok(name) = d.name() {
                    let n = name.to_lowercase();
                    // Include ALL real physical output devices (DACs, Headphones, AirPods/BT, Display/HDMI, Speakers)
                    // while excluding virtual loopback/cable endpoints and mics.
                    if !crate::driver::is_virtual_audio_device_name(&name)
                        && !n.contains("stream")
                        && !n.contains("mic")
                        && !list.contains(&name)
                    {
                        list.push(name);
                    }
                }
            }
        }
        list.sort_by_key(|name| score_output_device_name(name));
        list
    }

    pub fn cycle_input_device(&mut self) -> String {
        let inputs = Self::available_input_names();
        if inputs.is_empty() {
            return "No Inputs Found".to_string();
        }
        let current = self.active_input_name();
        let next_idx = inputs
            .iter()
            .position(|n| n == &current)
            .map(|i| (i + 1) % inputs.len())
            .unwrap_or(0);
        let chosen = inputs[next_idx].clone();
        self.selected_input_name = Some(chosen.clone());
        if self.is_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    pub fn cycle_output_device(&mut self) -> String {
        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return "No Outputs Found".to_string();
        }
        let current = self.active_output_name();
        let next_idx = outputs
            .iter()
            .position(|n| n == &current)
            .map(|i| (i + 1) % outputs.len())
            .unwrap_or(0);
        let chosen = outputs[next_idx].clone();
        self.selected_output_name = Some(chosen.clone());
        self.user_pinned_output = true;
        self.known_output_devices = outputs;
        let new_chip = super::hardware_detect::HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    /// Selects a specific connected physical output transducer by relative step (`-1` or `+1`)
    /// from the live Connected Output Transducers table without restarting the app.
    pub fn step_output_device(&mut self, delta: isize) -> String {
        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return "No Outputs Found".to_string();
        }
        let current = self.active_output_name();
        let cur_idx = outputs.iter().position(|n| n == &current).unwrap_or(0) as isize;
        let len = outputs.len() as isize;
        let next_idx = (cur_idx + delta).rem_euclid(len) as usize;
        let chosen = outputs[next_idx].clone();
        self.selected_output_name = Some(chosen.clone());
        self.user_pinned_output = true;
        self.known_output_devices = outputs;
        let new_chip = super::hardware_detect::HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    /// Directly selects a specific connected output device by name (e.g., from a mouse click).
    pub fn select_output_device_by_name(&mut self, name: &str) -> String {
        let outputs = Self::available_output_names();
        let chosen = if outputs.iter().any(|n| n == name) {
            name.to_string()
        } else if let Some(first) = outputs.first() {
            first.clone()
        } else {
            return "No Outputs Found".to_string();
        };
        self.selected_output_name = Some(chosen.clone());
        self.user_pinned_output = true;
        self.known_output_devices = outputs;
        let new_chip = super::hardware_detect::HardwareChipProfile::detect(Some(&chosen));
        self.update_chip_profile(new_chip);
        if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
        chosen
    }

    pub fn active_input_name(&self) -> String {
        if self.active_capture_backend == CaptureBackendKind::MacOsShmV2 {
            return "Orchestria Audio (Zero-Dot SHM v2)".to_string();
        }
        if let Some(ref name) = self.selected_input_name {
            name.clone()
        } else {
            let (in_dev, _) = self.find_devices();
            in_dev
                .and_then(|d| d.name().ok())
                .unwrap_or_else(|| "Default Input".to_string())
        }
    }

    pub fn active_output_name(&self) -> String {
        if let Some(ref name) = self.selected_output_name {
            let live = Self::available_output_names();
            if live.is_empty() || live.iter().any(|n| n == name) {
                return name.clone();
            }
        }
        let (_, out_dev) = self.find_devices();
        out_dev
            .and_then(|d| d.name().ok())
            .or_else(|| Self::available_output_names().into_iter().next())
            .unwrap_or_else(|| "Default Output".to_string())
    }

    /// Re-probes live physical audio outputs across CoreAudio / WASAPI / PipeWire.
    /// Automatically promotes any newly hot-plugged USB DAC/headphones when `!user_pinned_output`,
    /// or recovers cleanly if the previously active device was unplugged. Returns `(active_name, changed)`.
    pub fn rescan_output_devices(&mut self, force_auto_best: bool) -> (String, bool) {
        #[cfg(target_os = "windows")]
        if crate::driver::windows::is_headless_windows_ci() {
            return (self.active_output_name(), false);
        }

        let outputs = Self::available_output_names();
        if outputs.is_empty() {
            return (self.active_output_name(), false);
        }

        let current = self.active_output_name();
        let selected_missing = self
            .selected_output_name
            .as_ref()
            .map(|sel| !outputs.iter().any(|o| o == sel))
            .unwrap_or(false);

        let newly_added = outputs
            .iter()
            .find(|dev| !self.known_output_devices.iter().any(|prev| prev == *dev))
            .cloned();

        let best = outputs[0].clone();
        let new_target = if selected_missing || force_auto_best {
            if force_auto_best {
                self.user_pinned_output = false;
            }
            Some(best.clone())
        } else if let Some(ref plugged) = newly_added {
            // A brand-new device was just plugged into the system!
            if !self.user_pinned_output
                || score_output_device_name(plugged) <= score_output_device_name(&current)
            {
                self.user_pinned_output = false;
                Some(best.clone())
            } else {
                None
            }
        } else if !self.user_pinned_output && best != current {
            Some(best.clone())
        } else {
            None
        };

        self.known_output_devices = outputs;

        if let Some(target) = new_target {
            if target != current || selected_missing {
                self.selected_output_name = Some(target.clone());
                let new_chip = super::hardware_detect::HardwareChipProfile::detect(Some(&target));
                self.update_chip_profile(new_chip);
                if self.is_running.load(Ordering::SeqCst) || self.want_running.load(Ordering::SeqCst) {
                    let _ = self.restart();
                }
                return (target, true);
            }
        }

        (current, false)
    }

    #[cfg(target_os = "macos")]
    pub fn physical_output_device_id(&self) -> Option<u32> {
        let out_name = self.active_output_name();
        if !crate::driver::is_virtual_audio_device_name(&out_name) {
            if let Some(id) = crate::driver::get_device_id_by_name(&out_name) {
                return Some(id);
            }
        }
        crate::driver::first_physical_output_device_id()
    }

    #[cfg(not(target_os = "macos"))]
    pub fn physical_output_device_id(&self) -> Option<u32> {
        None
    }

    pub fn set_iem_exclusive_mode(&mut self) -> Result<String, String> {
        self.test_tone_active.store(false, Ordering::SeqCst);
        self.user_pinned_output = false;

        let outputs = Self::available_output_names();
        if let Some(first) = outputs.first() {
            self.selected_output_name = Some(first.clone());
            self.known_output_devices = outputs.clone();
            let new_chip = super::hardware_detect::HardwareChipProfile::detect(Some(first));
            self.update_chip_profile(new_chip);
        }

        self.restart()?;

        let out_name = self.active_output_name();
        Ok(format!(
            "AUTO-BEST DAC ACTIVE: Pure Rust Engine -> Orchestria EQ -> [{}]",
            out_name
        ))
    }

    /// Discover capture device (virtual loopback/monitor) and real physical output transducer.
    pub fn find_devices(&self) -> (Option<Device>, Option<Device>) {
        #[cfg(target_os = "windows")]
        if crate::driver::windows::is_headless_windows_ci() {
            return (None, None);
        }

        let host = cpal::default_host();
        let mut in_dev = None;
        let mut out_dev = None;

        // 1. Resolve virtual capture device (microphones strictly forbidden)
        let in_devs: Vec<Device> = host.input_devices().map(|iter| iter.collect()).unwrap_or_default();
        if let Some(ref target) = self.selected_input_name {
            in_dev = in_devs
                .iter()
                .find(|d| {
                    d.name()
                        .map(|name| !name.to_lowercase().contains("mic") && name == target.as_str())
                        .unwrap_or(false)
                })
                .cloned();
        }
        if in_dev.is_none() {
            for dev in &in_devs {
                if let Ok(name) = dev.name() {
                    let n = name.to_lowercase();
                    let is_virtual = crate::driver::is_virtual_audio_device_name(&name)
                        || n.contains(".monitor");
                    if is_virtual && !n.contains("mic") && n.contains("orchestria") {
                        in_dev = Some(dev.clone());
                        break;
                    }
                }
            }
        }
        if in_dev.is_none() {
            for dev in &in_devs {
                if let Ok(name) = dev.name() {
                    let n = name.to_lowercase();
                    if (n.contains("blackhole") || n.contains("vb-audio") || n.contains("cable") || n.contains(".monitor"))
                        && !n.contains("mic")
                    {
                        in_dev = Some(dev.clone());
                        break;
                    }
                }
            }
        }

        // 2. Resolve physical output playback device (NEVER select a virtual loopback as physical output)
        let out_devs: Vec<Device> = host.output_devices().map(|iter| iter.collect()).unwrap_or_default();
        if let Some(ref target) = self.selected_output_name {
            out_dev = out_devs
                .iter()
                .find(|d| {
                    d.name()
                        .map(|n| n == target.as_str() && !crate::driver::is_virtual_audio_device_name(&n))
                        .unwrap_or(false)
                })
                .cloned();
        }
        if out_dev.is_none() {
            let mut candidates: Vec<(u8, Device)> = out_devs
                .into_iter()
                .filter_map(|d| {
                    let name = d.name().ok()?;
                    let low = name.to_lowercase();
                    if crate::driver::is_virtual_audio_device_name(&name)
                        || low.contains("stream")
                        || low.contains("mic")
                    {
                        None
                    } else {
                        Some((score_output_device_name(&name), d))
                    }
                })
                .collect();
            candidates.sort_by_key(|(score, _)| *score);
            out_dev = candidates.into_iter().next().map(|(_, d)| d);
        }
        if out_dev.is_none() {
            if let Some(def) = host.default_output_device() {
                if let Ok(name) = def.name() {
                    if !crate::driver::is_virtual_audio_device_name(&name) {
                        out_dev = Some(def);
                    }
                }
            }
        }

        (in_dev, out_dev)
    }

    pub fn restart(&mut self) -> Result<(), String> {
        let keep_wanted = self.want_running.load(Ordering::SeqCst) || self.is_running.load(Ordering::SeqCst);
        self.stop_internal();
        self.want_running.store(keep_wanted, Ordering::SeqCst);
        self.start()
    }

    pub fn toggle_test_tone(&self) -> bool {
        let current = self.test_tone_active.load(Ordering::SeqCst);
        let new_state = !current;
        self.test_tone_active.store(new_state, Ordering::SeqCst);
        new_state
    }

    pub fn cycle_test_tone_mode(&self) -> TestToneMode {
        if let Ok(mut mode) = self.test_tone_mode.lock() {
            *mode = mode.next();
            *mode
        } else {
            TestToneMode::AcousticHarmonics
        }
    }

    pub fn is_test_tone_active(&self) -> bool {
        self.test_tone_active.load(Ordering::SeqCst)
    }

    pub fn current_test_tone_mode(&self) -> TestToneMode {
        self.test_tone_mode
            .lock()
            .map(|m| *m)
            .unwrap_or(TestToneMode::AcousticHarmonics)
    }

    pub fn toggle_pause(&self) -> bool {
        let current = self.is_paused.load(Ordering::SeqCst);
        let next = !current;
        self.is_paused.store(next, Ordering::SeqCst);
        if next {
            if let Some(ctrl) = &self.servo_control {
                ctrl.request_reset();
            }
        } else {
            // Give a fresh 2.5s grace window on resume instead of storing 0 (which could
            // falsely trigger `is_never_started_stall` when resuming long after boot).
            self.last_callback_epoch_ms.store(now_epoch_ms(), Ordering::SeqCst);
        }
        next
    }

    pub fn is_paused(&self) -> bool {
        self.is_paused.load(Ordering::SeqCst)
    }

    pub fn is_input_capture_enabled(&self) -> bool {
        self.input_capture_enabled.load(Ordering::SeqCst)
    }

    /// Internal builder for legacy CoreAudio / PipeWire / Windows WASAPI virtual-device input stream.
    fn build_input_stream_internal(&mut self) -> Option<Stream> {
        let (in_dev, _) = self.find_devices();
        let in_d = in_dev?;
        let writer_for_in = self
            .writer_handle
            .as_ref()
            .cloned()
            .or_else(|| self.ipc_server.as_ref().map(|s| s.writer()))?;
        let servo_ctrl = self.servo_control.as_ref()?.clone();

        let in_dev_name = in_d.name().unwrap_or_default();
        let needs_rebuild_in = Arc::clone(&self.needs_rebuild);
        let err_fn = move |_err| {
            needs_rebuild_in.store(true, Ordering::SeqCst);
        };

        let out_rate = self.active_sample_rate() as u32;
        let in_config = in_d
            .default_input_config()
            .map(|c| StreamConfig {
                channels: 2,
                sample_rate: c.sample_rate(),
                buffer_size: cpal::BufferSize::Default,
            })
            .unwrap_or_else(|_| StreamConfig {
                channels: 2,
                sample_rate: cpal::SampleRate(out_rate),
                buffer_size: cpal::BufferSize::Default,
            });

        let in_rate = in_config.sample_rate.0;
        servo_ctrl.set_nominal_ratio(in_rate as f64 / out_rate as f64);

        let is_paused_in = Arc::clone(&self.is_paused);
        let sys_vol_in = Arc::clone(&self.system_volume_bits);
        let captured_counter_in = Arc::clone(&self.captured_frames_total);
        let in_is_orchestria = in_dev_name.to_lowercase().contains("orchestria");
        let mut rt_promoted_in = false;
        let mut scratch = vec![[0.0f32, 0.0f32]; 2048];

        match in_d.build_input_stream(
            &in_config,
            move |data: &[f32], _: &_| {
                if !rt_promoted_in {
                    crate::dsp::rt_priority::promote_audio_thread_realtime(10.0);
                    rt_promoted_in = true;
                }

                if is_paused_in.load(Ordering::SeqCst) {
                    return;
                }

                let in_vol = f32::from_bits(sys_vol_in.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                let norm_factor = if in_is_orchestria && in_vol < 0.999 {
                    if in_vol > 0.001 {
                        1.0f32 / in_vol
                    } else {
                        0.0f32
                    }
                } else {
                    1.0f32
                };

                let total_frames = data.len() / 2;
                let mut offset = 0usize;
                while offset < total_frames {
                    let chunk = (total_frames - offset).min(2048);
                    let in_base = offset * 2;
                    for i in 0..chunk {
                        scratch[i] = [
                            data[in_base + i * 2] * norm_factor,
                            data[in_base + i * 2 + 1] * norm_factor,
                        ];
                    }

                    captured_counter_in.fetch_add(chunk as u64, Ordering::Relaxed);
                    if let Ok(mut w) = writer_for_in.try_lock() {
                        w.write(&scratch[..chunk]);
                    }
                    offset += chunk;
                }
            },
            err_fn,
            None,
        ) {
            Ok(stream) => {
                let _ = stream.play();
                Some(stream)
            }
            Err(_e) => None,
        }
    }

    fn activate_system_capture_streams(&mut self) -> Result<CaptureBackendKind, String> {
        let now_ms = now_epoch_ms();
        if let Some(ref h) = self.shm_capture {
            if h.is_healthy(now_ms) {
                return Ok(self.active_capture_backend);
            }
            if let Some(mut stale) = self.shm_capture.take() {
                stale.stop();
            }
            self.active_capture_backend = CaptureBackendKind::None;
        }
        if self.input_stream.is_some() || self.linux_capture.is_some() {
            return Ok(self.active_capture_backend);
        }

        let Some(writer_arc) = self.writer_handle.as_ref().cloned() else {
            return Err("Audio servo writer not initialized".to_string());
        };
        let Some(servo_ctrl) = self.servo_control.as_ref().cloned() else {
            return Err("Audio servo control not initialized".to_string());
        };

        #[cfg(target_os = "macos")]
        {
            let orchestria_id = get_macos_device_id_by_keyword("orchestria");
            let driver_ver = crate::driver::installed_driver_version().unwrap_or(0);
            let shm_ready_driver = orchestria_id.is_some()
                && driver_ver >= crate::driver::bundle::EXPECTED_DRIVER_BUNDLE_VERSION;

            // Tier 1: Output-Only HAL v2 + Zero-Dot POSIX Shared Memory (zero CoreAudio input streams).
            if let Some(target_id) = orchestria_id {
                if shm_ready_driver {
                    if let Some(current_id) = get_macos_default_output_id() {
                        if current_id != target_id {
                            if let Some(name) = crate::driver::get_device_name(current_id) {
                                if !crate::driver::is_virtual_audio_device_name(&name) {
                                    self.saved_physical_output_id = Some(current_id);
                                    remember_output_before_loopback(current_id);
                                }
                            }
                        } else if self.saved_physical_output_id.is_none() {
                            self.saved_physical_output_id = self.physical_output_device_id();
                        }
                    }

                    let out_rate = self.active_sample_rate() as u32;
                    let _ = set_macos_system_output_to_device_id(target_id);
                    let _ = crate::driver::unmute_device(target_id);
                    let shm_handle = ShmCaptureHandle::start(
                        writer_arc,
                        servo_ctrl,
                        out_rate,
                        Arc::clone(&self.system_volume_bits),
                        Arc::clone(&self.is_paused),
                        Arc::clone(&self.captured_frames_total),
                        true,
                    )?;
                    self.shm_capture = Some(shm_handle);
                    self.active_capture_backend = CaptureBackendKind::MacOsShmV2;
                    return Ok(CaptureBackendKind::MacOsShmV2);
                }
            }

            // Tier 2: Legacy CoreAudio loopback (BlackHole 2ch or un-upgraded v1 HAL).
            if let Some(in_stream) = self.build_input_stream_internal() {
                let loopback_id = orchestria_id.or_else(|| get_macos_device_id_by_keyword("blackhole"));
                if let Some(target_id) = loopback_id {
                    if let Some(current_id) = get_macos_default_output_id() {
                        if current_id != target_id {
                            if let Some(name) = crate::driver::get_device_name(current_id) {
                                if !crate::driver::is_virtual_audio_device_name(&name) {
                                    self.saved_physical_output_id = Some(current_id);
                                    remember_output_before_loopback(current_id);
                                }
                            }
                        } else if self.saved_physical_output_id.is_none() {
                            self.saved_physical_output_id = self.physical_output_device_id();
                        }
                    }
                    let _ = set_macos_system_output_to_device_id(target_id);
                }
                self.input_stream = Some(in_stream);
                self.active_capture_backend = CaptureBackendKind::LegacyCoreAudioLoopback;
                return Ok(CaptureBackendKind::LegacyCoreAudioLoopback);
            }

            Err("No Orchestria Audio driver or loopback device installed (run :setup or F12).".to_string())
        }

        #[cfg(target_os = "linux")]
        {
            if let Some(cur) = crate::driver::linux::get_default_sink() {
                if !crate::driver::linux::is_virtual_linux_sink(&cur)
                    && !crate::driver::linux::is_internal_raw_linux_sink(&cur)
                {
                    self.saved_linux_sink = Some(cur);
                }
            }
            match crate::driver::linux::ensure_virtual_sink() {
                Ok(mod_id) => {
                    if mod_id.is_some() {
                        self.linux_null_sink_module = mod_id;
                    }
                    let _ = crate::driver::linux::set_default_sink(
                        crate::driver::linux::ORCHESTRIA_LINUX_SINK,
                    );
                }
                Err(e) => return Err(e),
            }
            if let Some(ref saved_sink) = self.saved_linux_sink {
                crate::driver::linux::route_pid_sink_inputs(std::process::id(), saved_sink);
            }
            // Route any already-playing desktop media streams (browsers, mpv, etc.) into
            // `Orchestria_Audio` while leaving Orchestria's own `pacat` stream and PipeWire
            // internal convolvers untouched.
            crate::driver::linux::move_user_sink_inputs(
                std::process::id(),
                crate::driver::linux::ORCHESTRIA_LINUX_SINK,
            );
            let out_rate = self.active_sample_rate() as u32;
            servo_ctrl.set_nominal_ratio(1.0);
            match LinuxCaptureHandle::start(
                out_rate,
                writer_arc,
                Arc::clone(&self.is_paused),
                Arc::clone(&self.captured_frames_total),
                Arc::clone(&self.needs_rebuild),
            ) {
                Ok(handle) => {
                    self.linux_capture = Some(handle);
                    self.active_capture_backend = CaptureBackendKind::LinuxPipeWireMonitor;
                    Ok(CaptureBackendKind::LinuxPipeWireMonitor)
                }
                Err(parec_err) => {
                    if let Some(in_stream) = self.build_input_stream_internal() {
                        self.input_stream = Some(in_stream);
                        self.active_capture_backend = CaptureBackendKind::LinuxPipeWireMonitor;
                        Ok(CaptureBackendKind::LinuxPipeWireMonitor)
                    } else {
                        crate::driver::linux::teardown_virtual_sink(
                            self.linux_null_sink_module.take(),
                            self.saved_linux_sink.as_deref(),
                        );
                        Err(parec_err)
                    }
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let _ = (writer_arc, servo_ctrl);
            if crate::driver::windows::is_headless_windows_ci() {
                return Err("Headless Windows CI has no audio hardware".to_string());
            }
            if !crate::driver::windows::detect_virtual_sink_present() {
                return Err(
                    "Windows Virtual Audio Endpoint not installed yet (press F12 to set up)."
                        .to_string(),
                );
            }
            if let Some(cur) = crate::driver::windows::get_default_playback_device_name() {
                if !crate::driver::windows::is_virtual_windows_endpoint(&cur) {
                    self.saved_windows_output_name = Some(cur);
                }
            }
            let _ = crate::driver::windows::set_default_playback_device_by_name("Orchestria");
            if let Some(in_stream) = self.build_input_stream_internal() {
                self.input_stream = Some(in_stream);
                self.active_capture_backend = CaptureBackendKind::WindowsVirtualWasapi;
                Ok(CaptureBackendKind::WindowsVirtualWasapi)
            } else {
                if let Some(ref saved) = self.saved_windows_output_name {
                    let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
                }
                Err("Could not attach WASAPI capture stream to virtual endpoint.".to_string())
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            let _ = (writer_arc, servo_ctrl);
            Err("System-wide capture not supported on this OS".to_string())
        }
    }

    fn deactivate_system_capture_streams(&mut self) {
        if let Some(mut shm) = self.shm_capture.take() {
            shm.stop();
        }
        if let Some(mut lc) = self.linux_capture.take() {
            lc.stop();
        }
        if let Some(s) = self.input_stream.take() {
            let _ = s.pause();
            drop(s);
        }
        self.active_capture_backend = CaptureBackendKind::None;

        let should_restore_os_output = self.is_running.load(Ordering::SeqCst)
            || self.saved_physical_output_id.is_some()
            || self.saved_linux_sink.is_some()
            || self.saved_windows_output_name.is_some()
            || get_macos_default_output_id()
                .and_then(|id| crate::driver::get_device_name(id))
                .map(|n| crate::driver::is_virtual_audio_device_name(&n))
                .unwrap_or(false);
        if !should_restore_os_output {
            return;
        }

        #[cfg(target_os = "macos")]
        {
            let target_hw = self
                .saved_physical_output_id
                .take()
                .filter(|&id| {
                    crate::driver::get_device_name(id)
                        .map(|n| !crate::driver::is_virtual_audio_device_name(&n))
                        .unwrap_or(false)
                })
                .or_else(|| self.physical_output_device_id())
                .or_else(crate::driver::first_physical_output_device_id);

            if let Some(hw_id) = target_hw {
                let _ = set_macos_system_output_to_device_id(hw_id);
                crate::driver::auto_heal_device_volume_and_mute(hw_id);
            } else {
                let _ = set_macos_system_output_to_hardware();
            }
            OUTPUT_BEFORE_LOOPBACK.store(0, Ordering::SeqCst);
        }

        #[cfg(target_os = "linux")]
        {
            crate::driver::linux::teardown_virtual_sink(
                self.linux_null_sink_module.take(),
                self.saved_linux_sink.as_deref(),
            );
        }

        #[cfg(target_os = "windows")]
        {
            if let Some(ref saved) = self.saved_windows_output_name.take() {
                let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
            }
        }
    }

    /// Toggles System-Wide EQ capture (`X` key / `:mic` / `:syseq`).
    /// On macOS HAL v2, turning ON uses Zero-Dot POSIX SHM without opening any mic stream.
    /// Turning OFF safely restores the physical hardware endpoint so desktop sound never mutes,
    /// while Orchestria's internal Workstation 4 player keeps full 64-bit DSP & EQ.
    pub fn set_input_capture(&mut self, enable: bool) -> (bool, String) {
        if !enable {
            self.input_capture_enabled.store(false, Ordering::SeqCst);
            self.engine_type = AudioEngineType::DirectHardware;
            self.deactivate_system_capture_streams();
            let out_name = self.active_output_name();
            self.health_state = AudioHealthState::AppOnlyFallback(
                "App-Only EQ active; normal speakers untouched.".to_string(),
            );
            return (
                false,
                format!(
                    "System-Wide EQ: [OFF] (Direct Hardware -> [{}] • App EQ active)",
                    out_name
                ),
            );
        }

        // Before switching OS Default Output to Orchestria Audio, refresh active physical DAC
        // if the user has not pinned a specific output or if the pinned output was unplugged.
        if !self.user_pinned_output {
            if let Some(best_hw) = Self::available_output_names().into_iter().next() {
                self.selected_output_name = Some(best_hw);
            }
        }
        let best_out = self.active_output_name();
        if !best_out.is_empty() && !crate::driver::is_virtual_audio_device_name(&best_out) {
            let detected = super::hardware_detect::HardwareChipProfile::detect(Some(&best_out));
            self.update_chip_profile(detected);
        }

        self.input_capture_enabled.store(true, Ordering::SeqCst);
        self.engine_type = AudioEngineType::PureRustIpc;
        if self.is_running.load(Ordering::SeqCst) {
            match self.activate_system_capture_streams() {
                Ok(kind) => {
                    self.health_state = if self
                        .servo_control
                        .as_ref()
                        .map(|c| c.is_auto_cushion_bumped())
                        .unwrap_or(false)
                    {
                        AudioHealthState::SmoothExtraCushion
                    } else if self.last_callback_epoch_ms.load(Ordering::SeqCst) > 0 {
                        AudioHealthState::Smooth
                    } else {
                        AudioHealthState::Connecting
                    };
                    if kind == CaptureBackendKind::MacOsShmV2 {
                        (
                            true,
                            format!(
                                "System-Wide EQ: [ON] (Zero-Dot SHM -> 64-Bit DSP -> [{}])",
                                self.active_output_name()
                            ),
                        )
                    } else {
                        (
                            true,
                            format!(
                                "System-Wide EQ: [ON] ({} -> [{}])",
                                kind.label(),
                                self.active_output_name()
                            ),
                        )
                    }
                }
                Err(reason) => {
                    self.input_capture_enabled.store(false, Ordering::SeqCst);
                    self.engine_type = AudioEngineType::DirectHardware;
                    self.deactivate_system_capture_streams();
                    self.health_state = AudioHealthState::AppOnlyFallback(reason.clone());
                    self.pending_health_notice = Some(
                        "System-wide sound needs setup. Press F12 to finish, or keep listening with App-Only EQ."
                            .to_string(),
                    );
                    (
                        false,
                        format!("System-Wide EQ: [OFF] ({})", reason),
                    )
                }
            }
        } else {
            self.health_state = AudioHealthState::Connecting;
            (
                true,
                "System-Wide EQ: [ON] (Armed for Zero-Dot Sound Engine)".to_string(),
            )
        }
    }

    /// Explicit user toggle that persists the user's `X` preference across launches.
    /// Automatic fallback/error paths must use `set_input_capture(false)` instead so they
    /// never overwrite the saved preference.
    pub fn set_input_capture_user(&mut self, enable: bool) -> (bool, String) {
        crate::dsp::volume_storage::save_system_capture_setting(enable);
        self.set_input_capture(enable)
    }

    pub fn toggle_input_capture(&mut self) -> (bool, String) {
        let current = self.is_input_capture_enabled();
        self.set_input_capture_user(!current)
    }

    /// Toggles bidirectionally between `Orchestria System-Wide Sound Engine` (`PureRustIpc`)
    /// and `Direct Hardware DAC` (`DirectHardware`) when the user presses `[E]`.
    pub fn cycle_engine_mode(&mut self) -> (AudioEngineType, String) {
        if !self.is_running.load(Ordering::SeqCst) {
            let _ = self.start();
        }
        let target_system_wide = !self.is_input_capture_enabled();
        let (_, msg) = self.set_input_capture_user(target_system_wide);
        (self.engine_type, msg)
    }

    /// Hot-activates System-Wide EQ immediately (e.g. right after first-run driver installation).
    pub fn hot_activate_system_capture(&mut self) -> Result<String, String> {
        self.input_capture_enabled.store(true, Ordering::SeqCst);
        self.restart()?;
        if !self.is_input_capture_enabled() {
            return Err("System-Wide EQ capture could not activate after driver install.".to_string());
        }
        let out_name = self.active_output_name();
        Ok(format!(
            "Sound Engine ACTIVE ({}) -> DSP -> [{}]",
            self.active_capture_backend.label(),
            out_name
        ))
    }

    pub fn heal_routing(&mut self) {
        self.force_resync();

        #[cfg(target_os = "macos")]
        {
            if self.is_input_capture_enabled() {
                if let Some(loopback_id) = get_macos_device_id_by_keyword("orchestria")
                    .or_else(|| get_macos_device_id_by_keyword("blackhole"))
                {
                    let _ = set_macos_system_output_to_device_id(loopback_id);
                }
            } else if let Some(hw_id) = self
                .saved_physical_output_id
                .or_else(|| self.physical_output_device_id())
                .or_else(crate::driver::first_physical_output_device_id)
            {
                let _ = set_macos_system_output_to_device_id(hw_id);
            }

            let out_name = self.active_output_name();
            if let Some(id) = crate::driver::get_device_id_by_name(&out_name) {
                crate::driver::auto_heal_device_volume_and_mute(id);
            }
            if let Some(phys_id) = crate::driver::first_physical_output_device_id() {
                crate::driver::auto_heal_device_volume_and_mute(phys_id);
            }
        }
    }

    /// Polls audio stream health, retries transient OS audio resets, and watches for USB/Bluetooth hot-plugs.
    pub fn poll_health(&mut self) -> bool {
        let now_ms = now_epoch_ms();

        if self.param_sync_dirty.swap(false, Ordering::AcqRel) {
            self.publish_pipeline_params();
        }

        // 1. Self-heal retry if a transient OS device-reset stopped the engine while it should be running.
        // Uses fast boot retries (300ms -> 700ms -> 1500ms) then exponential backoff (2s -> 15s).
        if !self.is_running.load(Ordering::SeqCst) {
            if self.want_running.load(Ordering::SeqCst) {
                let effective_backoff = match self.fast_boot_retries {
                    0 => 300,
                    1 => 700,
                    2 => 1500,
                    _ => self.retry_backoff_ms,
                };
                if now_ms.saturating_sub(self.last_retry_ms) >= effective_backoff {
                    self.last_retry_ms = now_ms;
                    self.health_state = AudioHealthState::Reconnecting;
                    #[cfg(not(target_os = "linux"))]
                    let _ = self.rescan_output_devices(false);
                    if self.start().is_ok() {
                        self.retry_backoff_ms = 2000;
                        self.fast_boot_retries = 0;
                        return true;
                    } else {
                        self.fast_boot_retries = self.fast_boot_retries.saturating_add(1);
                        if self.fast_boot_retries >= 3 {
                            self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
                        }
                    }
                }
            }
            return false;
        }

        // 2. Poll for newly plugged or unplugged DACs / headphones every 2.5s without restarting the app.
        // Skipped on Linux because cpal ALSA enumeration opens every PCM device and hammers PipeWire/WirePlumber.
        #[cfg(not(target_os = "linux"))]
        if now_ms.saturating_sub(self.last_hotplug_probe_ms) >= 2500 {
            self.last_hotplug_probe_ms = now_ms;
            let (_, changed) = self.rescan_output_devices(false);
            if changed {
                self.health_state = AudioHealthState::Reconnecting;
                return true;
            }
        }

        // 3. Re-attach system-wide capture if OS audio topology reset left CaptureBackendKind::None
        //    or if the macOS SHM reader thread stopped pulsing its heartbeat.
        let shm_unhealthy = self.active_capture_backend == CaptureBackendKind::MacOsShmV2
            && self
                .shm_capture
                .as_ref()
                .map(|h| !h.is_healthy(now_ms))
                .unwrap_or(true);
        if self.is_input_capture_enabled()
            && (self.active_capture_backend == CaptureBackendKind::None || shm_unhealthy)
            && now_ms.saturating_sub(self.last_retry_ms) >= self.retry_backoff_ms
        {
            self.last_retry_ms = now_ms;
            self.health_state = AudioHealthState::Reconnecting;
            if let Some(ctrl) = &self.servo_control {
                ctrl.request_reset();
            }
            if self.activate_system_capture_streams().is_ok() {
                self.retry_backoff_ms = 2000;
                return true;
            } else {
                self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
            }
        }

        let last_cb = self.last_callback_epoch_ms.load(Ordering::SeqCst);
        let is_paused = self.is_paused.load(Ordering::SeqCst);
        let boot_retry_backoff = match self.fast_boot_retries {
            0 => 300,
            1 => 700,
            2 => 1500,
            _ => self.retry_backoff_ms,
        };
        let is_never_started_stall = self.want_running.load(Ordering::SeqCst)
            && !is_paused
            && last_cb == 0
            && self.started_at_epoch_ms > 0
            && now_ms.saturating_sub(self.started_at_epoch_ms) >= 1500
            && now_ms.saturating_sub(self.last_retry_ms) >= boot_retry_backoff;
        let is_stalled = (!is_paused
            && last_cb > 0
            && now_ms.saturating_sub(last_cb) > 2500
            && now_ms.saturating_sub(self.last_retry_ms) >= self.retry_backoff_ms)
            || is_never_started_stall;

        if self.needs_rebuild.load(Ordering::SeqCst) || is_stalled {
            self.needs_rebuild.store(false, Ordering::SeqCst);
            self.health_state = AudioHealthState::Reconnecting;
            if is_stalled {
                self.last_callback_epoch_ms.store(0, Ordering::SeqCst);
                self.last_retry_ms = now_ms;
                if is_never_started_stall {
                    self.fast_boot_retries = self.fast_boot_retries.saturating_add(1);
                    if self.fast_boot_retries >= 3 {
                        self.retry_backoff_ms = (self.retry_backoff_ms * 2).min(15_000);
                    }
                }
            }
            #[cfg(not(target_os = "linux"))]
            let _ = self.rescan_output_devices(false);
            self.heal_routing();
            if self.output_stream.is_some()
                || self.input_stream.is_some()
                || self.shm_capture.is_some()
                || self.linux_capture.is_some()
                || self.want_running.load(Ordering::SeqCst)
            {
                let _ = self.restart();
            }
            return true;
        }

        // 4. Update friendly status badge & quietly step cushion up after repeated underruns.
        if last_cb > 0 && !is_paused {
            self.fast_boot_retries = 0;
            self.retry_backoff_ms = 2000;
            if let Some(ctrl) = &self.servo_control {
                if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                    self.health_state = if ctrl.is_auto_cushion_bumped() {
                        AudioHealthState::SmoothExtraCushion
                    } else {
                        AudioHealthState::Smooth
                    };
                }
                let (prev_ms, prev_count) = self.last_underrun_sample;
                let current_count = ctrl.underrun_count();
                if prev_ms == 0 {
                    self.last_underrun_sample = (now_ms, current_count);
                } else if now_ms.saturating_sub(prev_ms) >= 2000 {
                    let delta = current_count.saturating_sub(prev_count);
                    self.last_underrun_sample = (now_ms, current_count);
                    if delta >= 3 {
                        if let Some(_next_frames) = ctrl.maybe_step_up_cushion(now_ms, delta) {
                            self.health_state = AudioHealthState::SmoothExtraCushion;
                            self.pending_health_notice = Some(
                                "Added a tiny extra cushion to keep audio crackle-free on this device. (Press R or D to change.)"
                                    .to_string(),
                            );
                        }
                    }
                }
            } else if !matches!(self.health_state, AudioHealthState::AppOnlyFallback(_)) {
                self.health_state = AudioHealthState::Smooth;
            }
        }

        #[cfg(target_os = "macos")]
        if now_ms.saturating_sub(self.last_volume_poll_ms) >= 250 {
            self.last_volume_poll_ms = now_ms;
            let target_id = if self.is_input_capture_enabled() {
                get_macos_device_id_by_keyword("orchestria")
                    .or_else(|| get_macos_device_id_by_keyword("blackhole"))
                    .or_else(get_macos_default_output_id)
            } else {
                self.physical_output_device_id().or_else(get_macos_default_output_id)
            };
            if let Some(id) = target_id {
                if let Some(vol) = crate::driver::get_device_volume(id) {
                    self.system_volume_bits.store(vol.to_bits(), Ordering::Relaxed);
                    if self.is_input_capture_enabled() {
                        if let Some(phys_id) = self.physical_output_device_id() {
                            if phys_id != id {
                                let current_phys = crate::driver::get_device_volume(phys_id).unwrap_or(-1.0);
                                if (current_phys - vol).abs() > 0.005 {
                                    let _ = crate::driver::set_device_volume(phys_id, vol);
                                }
                            }
                        }
                    }
                }
            }
        }

        false
    }

    pub fn set_sync_mode(&mut self, mode: SyncMode) {
        let prev_hw = self.sync_mode.hardware_buffer_frames();
        self.sync_mode = mode;
        let next_hw = mode.hardware_buffer_frames();
        let resampler = if self.is_game_mode_enabled() {
            crate::dsp::servo::ResamplingMode::FastHermite
        } else {
            mode.recommended_resampler()
        };

        let max_auto = if self.is_game_mode_enabled() {
            512
        } else {
            2048
        };
        if let Some(ctrl) = &self.servo_control {
            ctrl.set_user_target_frames(mode.target_frames(), max_auto, now_epoch_ms());
            ctrl.set_resampling_mode(resampler);
        }

        // Rebuild OS audio stream cleanly whenever hardware quantum changes so latency
        // changes immediately on CoreAudio / WASAPI / ALSA instead of remaining fixed at 512+.
        if prev_hw != next_hw && self.is_running.load(Ordering::SeqCst) {
            let _ = self.restart();
        }
    }

    pub fn cycle_sync_mode(&mut self, forward: bool) -> (SyncMode, String) {
        let target = if forward {
            self.sync_mode.next()
        } else {
            self.sync_mode.prev()
        };
        self.set_sync_mode(target);
        let msg = self.sync_mode_status_line();
        (target, msg)
    }

    pub fn sync_mode_status_line(&self) -> String {
        let (hw_ms, ring_ms, total_ms, hw_frames, _) = self.effective_latency_breakdown();
        let kernel = match self.effective_resampling_mode() {
            super::servo::ResamplingMode::FastHermite => "Fast Hermite",
            super::servo::ResamplingMode::AudiophileSinc => "16-Pt Sinc",
        };
        format!(
            "Sync Preset: {} ({:.1}ms total = {}f HW {:.1}ms + {}f Ring {:.1}ms • {})",
            self.sync_mode.label(),
            total_ms,
            hw_frames,
            hw_ms,
            self.sync_mode.target_frames(),
            ring_ms,
            kernel
        )
    }

    pub fn effective_resampling_mode(&self) -> super::servo::ResamplingMode {
        if let Some(ctrl) = &self.servo_control {
            return ctrl.resampling_mode();
        }
        if self.is_game_mode_enabled() {
            super::servo::ResamplingMode::FastHermite
        } else {
            self.sync_mode.recommended_resampler()
        }
    }

    /// Returns `(hw_ms, ring_ms, total_ms, hw_frames, underruns)` for live Routing UI telemetry.
    pub fn effective_latency_breakdown(&self) -> (f32, f32, f32, usize, u64) {
        let sr = self.active_sample_rate().max(8000.0);
        let hw_frames = self
            .active_hw_buffer_frames
            .load(Ordering::Relaxed)
            .max(64);
        let (ring_frames, underruns) = self
            .servo_control
            .as_ref()
            .map(|c| (c.pll_telemetry().0, c.underrun_count()))
            .unwrap_or_else(|| (self.sync_mode.target_frames(), 0));
        let hw_ms = (hw_frames as f32 * 1000.0) / sr;
        let ring_ms = (ring_frames as f32 * 1000.0) / sr;
        (hw_ms, ring_ms, hw_ms + ring_ms, hw_frames, underruns)
    }

    pub fn set_game_mode(&mut self, enabled: bool) -> (bool, String) {
        if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.enhancer.game_mode = enabled;
            if enabled {
                pipe.enhancer.radar_eq = true;
                pipe.enhancer.spike_shield = true;
                pipe.enhancer.tube_warmth = 0.0;
                pipe.enhancer.tape_emulation = false;
                pipe.enhancer.spatial_width = 1.20;
            } else {
                pipe.enhancer.radar_eq = false;
                pipe.enhancer.spike_shield = false;
            }
            pipe.enhancer.rebuild_filters();
        }
        self.publish_pipeline_params();
        if let Some(ctrl) = &self.servo_control {
            let now_ms = now_epoch_ms();
            if enabled {
                ctrl.set_user_target_frames(256, 512, now_ms);
                ctrl.set_resampling_mode(crate::dsp::servo::ResamplingMode::FastHermite);
            } else {
                ctrl.set_user_target_frames(self.sync_mode.target_frames(), 2048, now_ms);
                ctrl.set_resampling_mode(self.sync_mode.recommended_resampler());
            }
        }
        let msg = if enabled {
            "Low-Latency Esports Gaming Mode: [ON] (256f cushion, Fast Hermite resampler active)".to_string()
        } else {
            format!(
                "Low-Latency Esports Gaming Mode: [OFF] (Restored {} preset)",
                self.sync_mode.label()
            )
        };
        (enabled, msg)
    }

    pub fn toggle_game_mode(&mut self) -> (bool, String) {
        let current = self.is_game_mode_enabled();
        self.set_game_mode(!current)
    }

    pub fn is_game_mode_enabled(&self) -> bool {
        if let Ok(pipe) = self.pipeline.lock() {
            pipe.enhancer.game_mode
        } else {
            false
        }
    }

    pub fn telemetry(&self) -> (super::transport::IpcServerTelemetry, Option<(usize, usize, f32)>) {
        let ipc = self.ipc_server.as_ref().map(|s| s.telemetry()).unwrap_or_default();
        let pll = self.servo_control.as_ref().map(|c| c.pll_telemetry());
        (ipc, pll)
    }

    pub fn force_resync(&self) {
        if let Some(ctrl) = &self.servo_control {
            ctrl.request_reset();
        }
    }

    pub fn dsp_load_percent(&self) -> f32 {
        if !self.is_running.load(Ordering::SeqCst) || self.is_paused.load(Ordering::SeqCst) {
            return 0.0;
        }
        (self.dsp_load_per_mille.load(Ordering::Relaxed) as f32 / 10.0).clamp(0.1, 100.0)
    }

    pub fn total_streamed_frames(&self) -> u64 {
        let ipc_frames = self
            .ipc_server
            .as_ref()
            .map(|s| s.telemetry().total_frames)
            .unwrap_or(0);
        ipc_frames.saturating_add(self.captured_frames_total.load(Ordering::Relaxed))
    }

    /// Queries the live OS Default Audio Output name dynamically across macOS, Linux, and Windows.
    pub fn live_os_default_output_name(&self) -> String {
        #[cfg(target_os = "macos")]
        {
            if let Some(id) = get_macos_default_output_id() {
                if let Some(name) = crate::driver::get_device_name(id) {
                    if !name.trim().is_empty() {
                        return name;
                    }
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Some(sink) = crate::driver::linux::get_default_sink() {
                if !sink.trim().is_empty() {
                    return sink;
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            if !crate::driver::windows::is_headless_windows_ci() {
                if let Some(dev) = crate::driver::windows::get_default_playback_device_name() {
                    if !dev.trim().is_empty() {
                        return dev;
                    }
                }
            }
        }
        if self.is_input_capture_enabled() {
            "Orchestria Audio".to_string()
        } else {
            self.active_output_name()
        }
    }

    pub fn active_sample_rate(&self) -> f32 {
        if let Ok(pipe) = self.pipeline.lock() {
            pipe.sample_rate
        } else {
            48000.0
        }
    }

    pub fn set_master_volume(&mut self, volume: f32) {
        let safe_vol = volume.clamp(0.0, 1.0);
        let (player_pct, _) = crate::dsp::volume_storage::load_volume_settings();
        crate::dsp::volume_storage::save_volume_settings(player_pct, safe_vol);
        self.system_volume_bits.store(safe_vol.to_bits(), Ordering::Relaxed);

        #[cfg(target_os = "macos")]
        {
            let loopback_id = get_macos_device_id_by_keyword("orchestria")
                .or_else(|| get_macos_device_id_by_keyword("blackhole"))
                .or_else(get_macos_default_output_id);
            if let Some(id) = loopback_id {
                let _ = crate::driver::set_device_volume(id, safe_vol);
            }
            if let Some(phys_id) = self.physical_output_device_id() {
                let _ = crate::driver::set_device_volume(phys_id, safe_vol);
            }
        }
    }

    /// Start native real-time audio output stream and (only if `input_capture_enabled`) system capture.
    pub fn start(&mut self) -> Result<(), String> {
        if self.is_running.load(Ordering::SeqCst) {
            self.want_running.store(true, Ordering::SeqCst);
            return Ok(());
        }
        self.want_running.store(true, Ordering::SeqCst);

        // On Linux, ensure PipeWire/PulseAudio isn't stranded on a virtual null sink or
        // an internal RawSpeakers node from a prior crash before opening ALSA/PipeWire.
        #[cfg(target_os = "linux")]
        crate::driver::linux::ensure_valid_default_sink_before_open();

        let (_in_dev, out_dev) = self.find_devices();
        let out_dev = out_dev.ok_or_else(|| "No output playback device found".to_string())?;

        // Ensure active physical output endpoint is synchronized to volume and unmuted.
        #[cfg(target_os = "macos")]
        {
            let init_vol = if self.is_input_capture_enabled() {
                get_macos_device_id_by_keyword("orchestria")
                    .and_then(crate::driver::get_device_volume)
                    .unwrap_or_else(|| f32::from_bits(self.system_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0))
            } else {
                self.physical_output_device_id()
                    .and_then(crate::driver::get_device_volume)
                    .unwrap_or_else(|| f32::from_bits(self.system_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0))
            };
            self.system_volume_bits.store(init_vol.to_bits(), Ordering::Relaxed);

            if let Ok(dev_name) = out_dev.name() {
                if let Some(id) = crate::driver::get_device_id_by_name(&dev_name) {
                    let _ = crate::driver::unmute_device(id);
                    let _ = crate::driver::set_device_volume(id, init_vol);
                }
            }
        }

        if let Ok(dev_name) = out_dev.name() {
            let detected = super::hardware_detect::HardwareChipProfile::detect(Some(&dev_name));
            self.update_chip_profile(detected);
        }

        let dev_name_lower = out_dev.name().map(|n| n.trim().to_lowercase()).unwrap_or_default();
        let is_linux_pipewire = cfg!(target_os = "linux")
            && (dev_name_lower == "pipewire"
                || dev_name_lower == "default"
                || dev_name_lower == "pulse");

        let sample_rate = if is_linux_pipewire {
            let supports_48k = out_dev
                .supported_output_configs()
                .map(|mut it| {
                    it.any(|r| {
                        r.min_sample_rate().0 <= 48000 && r.max_sample_rate().0 >= 48000
                    })
                })
                .unwrap_or(false);
            if supports_48k {
                48000
            } else {
                out_dev
                    .default_output_config()
                    .map(|c| c.sample_rate().0)
                    .unwrap_or(48000)
            }
        } else {
            out_dev
                .default_output_config()
                .map(|c| c.sample_rate().0)
                .unwrap_or(48000)
        };
        let channels = 2;
        let requested_hw_frames = self.sync_mode.hardware_buffer_frames();
        let buffer_size = if is_linux_pipewire {
            cpal::BufferSize::Default
        } else {
            match requested_hw_frames {
                Some(frames) => cpal::BufferSize::Fixed(frames),
                None => cpal::BufferSize::Default,
            }
        };
        let mut config = StreamConfig {
            channels,
            sample_rate: cpal::SampleRate(sample_rate),
            buffer_size,
        };

        let audio_pipe = if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.set_sample_rate(sample_rate as f32);
            pipe.clone()
        } else {
            AudioPipeline::new(sample_rate as f32)
        };

        let (writer, mut reader) = create_servo_ring_buffer(32768, self.sync_mode.target_frames());
        let initial_resampler = if self.is_game_mode_enabled() {
            crate::dsp::servo::ResamplingMode::FastHermite
        } else {
            self.sync_mode.recommended_resampler()
        };
        let servo_ctrl = reader.control();
        let initial_max_auto = if self.is_game_mode_enabled() {
            512
        } else {
            2048
        };
        servo_ctrl.set_user_target_frames(
            self.sync_mode.target_frames(),
            initial_max_auto,
            now_epoch_ms(),
        );
        reader.set_resampling_mode(initial_resampler);
        self.servo_control = Some(servo_ctrl);

        let (param_tx, param_rx) = rtrb::RingBuffer::<PipelineParams>::new(32);
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            *tx_guard = Some(param_tx);
        }

        if let Some(old_ipc) = self.ipc_server.take() {
            old_ipc.stop();
        }
        let ipc = Arc::new(super::transport::IpcAudioServer::new(writer));
        let writer_arc = ipc.writer();
        self.writer_handle = Some(writer_arc);
        let _ = ipc.start();
        self.ipc_server = Some(ipc);

        // One-time handoff slots let `make_pcm_cb` be invoked more than once when
        // retrying from `BufferSize::Fixed` to `BufferSize::Default`, while keeping
        // the steady-state audio callback 100% free of mutexes on reader/pipeline.
        let reader_handoff: Arc<Mutex<Option<ServoReader>>> = Arc::new(Mutex::new(Some(reader)));
        let pipe_handoff: Arc<Mutex<Option<AudioPipeline>>> =
            Arc::new(Mutex::new(Some(audio_pipe)));
        let param_rx_handoff: Arc<Mutex<Option<rtrb::Consumer<PipelineParams>>>> =
            Arc::new(Mutex::new(Some(param_rx)));
        let telemetry_out = Arc::clone(&self.telemetry_snapshot);
        let test_active = Arc::clone(&self.test_tone_active);
        let test_mode_arc = Arc::clone(&self.test_tone_mode);
        let is_paused_out = Arc::clone(&self.is_paused);
        let player_arc = Arc::clone(&self.player);
        let last_cb_arc = Arc::clone(&self.last_callback_epoch_ms);
        let dsp_load_arc = Arc::clone(&self.dsp_load_per_mille);
        let hw_buf_arc = Arc::clone(&self.active_hw_buffer_frames);
        let needs_rebuild_out = Arc::clone(&self.needs_rebuild);
        let sys_vol_arc = Arc::clone(&self.system_volume_bits);
        let out_name = out_dev.name().unwrap_or_default();
        let out_is_external_dac = is_external_usb_dac_name(&out_name);
        let callback_sr = sample_rate.max(8000) as f64;
        let smoothed_gain = 1.0f32;

        let sample_idx: u64 = 0;
        let b0 = 0.0f32;
        let b1 = 0.0f32;
        let b2 = 0.0f32;
        let seed: u64 = 987654321;

        let make_pcm_cb = move || {
            let reader_handoff = Arc::clone(&reader_handoff);
            let pipe_handoff = Arc::clone(&pipe_handoff);
            let param_rx_handoff = Arc::clone(&param_rx_handoff);
            let telemetry_out = Arc::clone(&telemetry_out);
            let test_active = Arc::clone(&test_active);
            let test_mode_arc = Arc::clone(&test_mode_arc);
            let is_paused_out = Arc::clone(&is_paused_out);
            let player_arc = Arc::clone(&player_arc);
            let last_cb_arc = Arc::clone(&last_cb_arc);
            let dsp_load_arc = Arc::clone(&dsp_load_arc);
            let hw_buf_arc = Arc::clone(&hw_buf_arc);
            let sys_vol_arc = Arc::clone(&sys_vol_arc);
            let mut local_reader: Option<ServoReader> = None;
            let mut local_pipe: Option<AudioPipeline> = None;
            let mut local_param_rx: Option<rtrb::Consumer<PipelineParams>> = None;
            let mut scratch = vec![[0.0f32, 0.0f32]; 2048];
            let mut smoothed_gain = smoothed_gain;
            let mut sample_idx = sample_idx;
            let mut b0 = b0;
            let mut b1 = b1;
            let mut b2 = b2;
            let mut seed = seed;
            let mut rt_promoted = false;

            move |data: &mut [f32]| {
                if !rt_promoted {
                    crate::dsp::rt_priority::promote_audio_thread_realtime(10.0);
                    rt_promoted = true;
                }

                if local_reader.is_none() {
                    if let Ok(mut slot) = reader_handoff.lock() {
                        local_reader = slot.take();
                    }
                }
                if local_pipe.is_none() {
                    if let Ok(mut slot) = pipe_handoff.lock() {
                        local_pipe = slot.take();
                    }
                }
                if local_param_rx.is_none() {
                    if let Ok(mut slot) = param_rx_handoff.lock() {
                        local_param_rx = slot.take();
                    }
                }

                let total_frames = data.len() / 2;
                if total_frames > 0 {
                    hw_buf_arc.store(total_frames, Ordering::Relaxed);
                }

                // Drain queued UI parameter snapshots even while paused so rapid edits
                // never fill the ring or stall on resume.
                if let (Some(rx), Some(pipe)) = (local_param_rx.as_mut(), local_pipe.as_mut()) {
                    let mut latest = None;
                    while let Ok(p) = rx.pop() {
                        latest = Some(p);
                    }
                    if let Some(p) = latest {
                        pipe.apply_params(&p);
                    }
                }

                if is_paused_out.load(Ordering::SeqCst) {
                    data.fill(0.0);
                    return;
                }

                let cb_t0 = std::time::Instant::now();
                let v = f32::from_bits(sys_vol_arc.load(Ordering::Relaxed)).clamp(0.0, 1.0);
                let target_gain = if v <= 0.001 {
                    0.0f32
                } else if out_is_external_dac {
                    v * v * v
                } else {
                    1.0f32
                };

                // Process in 2,048-frame chunks so callbacks >2,048 frames never leave silent tails
                // and internal DSP scratch buffers never reallocate.
                let mut offset = 0usize;
                while offset < total_frames {
                    let chunk = (total_frames - offset).min(2048);
                    let slice = &mut scratch[..chunk];

                    let player_frames = if player_arc.is_playing() {
                        player_arc.read_frames(slice)
                    } else {
                        0
                    };

                    if player_frames == 0 {
                        if let Some(r) = local_reader.as_mut() {
                            r.read(slice);
                        } else {
                            slice.fill([0.0, 0.0]);
                        }
                    }

                    if test_active.load(Ordering::SeqCst) {
                        let current_mode = test_mode_arc
                            .try_lock()
                            .map(|m| *m)
                            .unwrap_or(TestToneMode::AcousticHarmonics);
                        let sr = callback_sr as f32;

                        for frame in slice.iter_mut() {
                            let t = sample_idx as f32 / sr;
                            let (sig_l, sig_r) = match current_mode {
                                TestToneMode::AcousticHarmonics => {
                                    let sub = 0.35 * (2.0 * std::f32::consts::PI * 55.0 * t).sin();
                                    let mid = 0.25 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
                                    let pres = 0.18 * (2.0 * std::f32::consts::PI * 880.0 * t).sin();
                                    let air = 0.12 * (2.0 * std::f32::consts::PI * 3520.0 * t).sin();
                                    let sheen = 0.06 * (2.0 * std::f32::consts::PI * 12000.0 * t).sin();
                                    let mono = sub + mid + pres + air + sheen;
                                    (mono * 0.7, (mono + 0.15 * air - 0.15 * pres) * 0.7)
                                }
                                TestToneMode::PinkNoise => {
                                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                                    let white = ((seed >> 32) as f32 / (u32::MAX as f32)) * 2.0 - 1.0;
                                    b0 = 0.99886 * b0 + white * 0.0555179;
                                    b1 = 0.99332 * b1 + white * 0.0750759;
                                    b2 = 0.96900 * b2 + white * 0.1538520;
                                    let pink = (b0 + b1 + b2 + white * 0.5362) * 0.12;
                                    (pink, pink)
                                }
                                TestToneMode::Sine1k => {
                                    let s = 0.4 * (2.0 * std::f32::consts::PI * 1000.0 * t).sin();
                                    (s, s)
                                }
                                TestToneMode::FrequencySweep => {
                                    let sweep_t = (t % 2.0) / 2.0;
                                    let f = 20.0 * (1000.0_f32).powf(sweep_t);
                                    let s = 0.35 * (2.0 * std::f32::consts::PI * f * t).sin();
                                    (s, s)
                                }
                            };

                            frame[0] += sig_l;
                            frame[1] += sig_r;
                            sample_idx = sample_idx.wrapping_add(1);
                        }
                    }

                    if let Some(pipe) = local_pipe.as_mut() {
                        pipe.process(slice);
                    }

                    for frame in slice.iter_mut() {
                        smoothed_gain += (target_gain - smoothed_gain) * 0.1f32;
                        frame[0] *= smoothed_gain;
                        frame[1] *= smoothed_gain;
                    }

                    let out_base = offset * 2;
                    for i in 0..chunk {
                        data[out_base + i * 2] = slice[i][0];
                        data[out_base + i * 2 + 1] = slice[i][1];
                    }

                    offset += chunk;
                }

                if let Some(pipe) = local_pipe.as_ref() {
                    if let Ok(mut snap) = telemetry_out.try_lock() {
                        *snap = pipe.telemetry.snapshot(pipe.is_idle_silent());
                    }
                }

                let budget_secs = (total_frames.max(1) as f64) / callback_sr;
                if budget_secs > 0.0 {
                    let used_per_mille = ((cb_t0.elapsed().as_secs_f64() / budget_secs) * 1000.0)
                        .clamp(2.0, 1000.0) as u32;
                    let prev = dsp_load_arc.load(Ordering::Relaxed);
                    let smoothed = ((prev * 7) + used_per_mille) / 8;
                    dsp_load_arc.store(smoothed.max(1), Ordering::Relaxed);
                }

                last_cb_arc.store(now_epoch_ms(), Ordering::SeqCst);
            }
        };

        #[cfg(target_os = "linux")]
        {
            let available_sinks = crate::driver::linux::list_physical_sinks();
            // Prefer the live OS default sink if it is an available physical sink (respects newly
            // plugged Bluetooth/USB DACs), falling back to saved_linux_sink or first physical sink.
            let target_sink = crate::driver::linux::get_default_sink()
                .filter(|s| available_sinks.iter().any(|a| a == s))
                .or_else(|| {
                    self.saved_linux_sink
                        .clone()
                        .filter(|s| available_sinks.iter().any(|a| a == s))
                })
                .or_else(|| available_sinks.into_iter().next());

            if let Some(ref sink) = target_sink {
                self.saved_linux_sink = Some(sink.clone());
            }

            let linux_out = if is_linux_pipewire {
                match LinuxOutputStream::start_pacat(
                    sample_rate,
                    target_sink.as_deref(),
                    Arc::clone(&needs_rebuild_out),
                    make_pcm_cb(),
                ) {
                    Ok(out) => out,
                    Err(_) => {
                        let err_cb = {
                            let needs_rebuild_out = Arc::clone(&needs_rebuild_out);
                            move |_err| {
                                needs_rebuild_out.store(true, Ordering::SeqCst);
                            }
                        };
                        LinuxOutputStream::open_with_timeout(
                            std::time::Duration::from_millis(1500),
                            move || {
                                let mut cb1 = make_pcm_cb();
                                let stream = match out_dev.build_output_stream(
                                    &config,
                                    move |d: &mut [f32], _: &_| cb1(d),
                                    err_cb.clone(),
                                    None,
                                ) {
                                    Ok(stream) => stream,
                                    Err(_) if requested_hw_frames.is_some() => {
                                        config.buffer_size = cpal::BufferSize::Default;
                                        let mut cb2 = make_pcm_cb();
                                        out_dev
                                            .build_output_stream(
                                                &config,
                                                move |d: &mut [f32], _: &_| cb2(d),
                                                err_cb,
                                                None,
                                            )
                                            .map_err(|e| format!("Failed to build output stream: {}", e))?
                                    }
                                    Err(e) => return Err(format!("Failed to build output stream: {}", e)),
                                };
                                stream
                                    .play()
                                    .map_err(|e| format!("Failed to play output stream: {}", e))?;
                                Ok(stream)
                            },
                        )?
                    }
                }
            } else {
                let err_cb = {
                    let needs_rebuild_out = Arc::clone(&needs_rebuild_out);
                    move |_err| {
                        needs_rebuild_out.store(true, Ordering::SeqCst);
                    }
                };
                LinuxOutputStream::open_with_timeout(
                    std::time::Duration::from_millis(1500),
                    move || {
                        let mut cb1 = make_pcm_cb();
                        let stream = match out_dev.build_output_stream(
                            &config,
                            move |d: &mut [f32], _: &_| cb1(d),
                            err_cb.clone(),
                            None,
                        ) {
                            Ok(stream) => stream,
                            Err(_) if requested_hw_frames.is_some() => {
                                config.buffer_size = cpal::BufferSize::Default;
                                let mut cb2 = make_pcm_cb();
                                out_dev
                                    .build_output_stream(
                                        &config,
                                        move |d: &mut [f32], _: &_| cb2(d),
                                        err_cb,
                                        None,
                                    )
                                    .map_err(|e| format!("Failed to build output stream: {}", e))?
                            }
                            Err(e) => return Err(format!("Failed to build output stream: {}", e)),
                        };
                        stream
                            .play()
                            .map_err(|e| format!("Failed to play output stream: {}", e))?;
                        Ok(stream)
                    },
                )?
            };
            self.linux_output = Some(linux_out);
        }

        #[cfg(not(target_os = "linux"))]
        {
            let out_stream = {
                let err_cb = {
                    let needs_rebuild_out = Arc::clone(&needs_rebuild_out);
                    move |_err| {
                        needs_rebuild_out.store(true, Ordering::SeqCst);
                    }
                };

                // Try the preset's Fixed hardware quantum first; fall back transparently to OS Default if
                // the active hardware driver (e.g. Bluetooth / shared WASAPI) refuses Fixed buffer sizes.
                let mut cb1 = make_pcm_cb();
                match out_dev.build_output_stream(
                    &config,
                    move |d: &mut [f32], _: &_| cb1(d),
                    err_cb.clone(),
                    None,
                ) {
                    Ok(stream) => stream,
                    Err(_) if requested_hw_frames.is_some() => {
                        config.buffer_size = cpal::BufferSize::Default;
                        let mut cb2 = make_pcm_cb();
                        out_dev
                            .build_output_stream(
                                &config,
                                move |d: &mut [f32], _: &_| cb2(d),
                                err_cb,
                                None,
                            )
                            .map_err(|e| format!("Failed to build output stream: {}", e))?
                    }
                    Err(e) => return Err(format!("Failed to build output stream: {}", e)),
                }
            };

            out_stream
                .play()
                .map_err(|e| format!("Failed to play output stream: {}", e))?;

            self.output_stream = Some(out_stream);
        }

        self.is_running.store(true, Ordering::SeqCst);
        self.started_at_epoch_ms = now_epoch_ms();
        self.last_underrun_sample = (0, 0);
        self.health_state = AudioHealthState::Connecting;

        // Strictly honor `input_capture_enabled`: ONLY switch OS default output & capture when armed.
        if self.is_input_capture_enabled() {
            self.engine_type = AudioEngineType::PureRustIpc;
            if let Err(reason) = self.activate_system_capture_streams() {
                self.input_capture_enabled.store(false, Ordering::SeqCst);
                self.engine_type = AudioEngineType::DirectHardware;
                self.deactivate_system_capture_streams();
                self.health_state = AudioHealthState::AppOnlyFallback(reason);
            }
        } else {
            self.engine_type = AudioEngineType::DirectHardware;
            self.active_capture_backend = CaptureBackendKind::None;
            // Ensure macOS isn't left stranded on an unread virtual device from an earlier session.
            #[cfg(target_os = "macos")]
            restore_system_output();
        }

        Ok(())
    }

    pub fn stop(&mut self) {
        self.want_running.store(false, Ordering::SeqCst);
        self.stop_internal();
    }

    fn stop_internal(&mut self) {
        self.is_running.store(false, Ordering::SeqCst);
        if let Some(mut shm) = self.shm_capture.take() {
            shm.stop();
        }
        if let Some(mut lc) = self.linux_capture.take() {
            lc.stop();
        }
        if let Some(ipc) = self.ipc_server.take() {
            ipc.stop();
        }
        #[cfg(target_os = "linux")]
        if let Some(mut lo) = self.linux_output.take() {
            lo.stop();
        }
        if let Some(s) = self.output_stream.take() {
            let _ = s.pause();
        }
        if let Some(s) = self.input_stream.take() {
            let _ = s.pause();
        }
        self.active_capture_backend = CaptureBackendKind::None;
        self.servo_control = None;
        self.writer_handle = None;
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            *tx_guard = None;
        }
        self.started_at_epoch_ms = 0;
    }

    /// Full termination on application exit: stops audio streams and restores OS default output cleanly.
    pub fn terminate(&mut self) {
        self.stop();

        #[cfg(target_os = "macos")]
        {
            if let Some(saved_id) = self.saved_physical_output_id.take() {
                if let Some(name) = crate::driver::get_device_name(saved_id) {
                    if !crate::driver::is_virtual_audio_device_name(&name) {
                        let _ = set_macos_system_output_to_device_id(saved_id);
                    }
                }
            }
            restore_system_output();
        }

        #[cfg(target_os = "linux")]
        {
            crate::driver::linux::teardown_virtual_sink(
                self.linux_null_sink_module.take(),
                self.saved_linux_sink.as_deref(),
            );
        }

        #[cfg(target_os = "windows")]
        {
            if let Some(ref saved) = self.saved_windows_output_name.take() {
                let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
            }
        }
    }
}

impl Drop for AudioStreamer {
    fn drop(&mut self) {
        self.terminate();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(target_os = "macos")]
    fn test_input_capture_toggle_and_mic_control() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        streamer.set_input_capture(false);
        assert!(!streamer.is_input_capture_enabled());
        assert_eq!(streamer.saved_physical_output_id, None);

        let (enabled, msg) = streamer.toggle_input_capture();
        assert!(enabled);
        assert!(streamer.is_input_capture_enabled());
        assert!(msg.contains("[ON]"));
        assert_eq!(
            streamer.saved_physical_output_id, None,
            "Toggle ON when stopped must not alter saved_physical_output_id"
        );

        let (enabled_off, msg_off) = streamer.toggle_input_capture();
        assert!(!enabled_off);
        assert!(!streamer.is_input_capture_enabled());
        assert!(msg_off.contains("[OFF]"));
        assert_eq!(
            streamer.saved_physical_output_id, None,
            "Toggle OFF when stopped must not alter saved_physical_output_id"
        );

        let (st, _) = streamer.set_input_capture(true);
        assert!(st);
        assert_eq!(streamer.saved_physical_output_id, None);
        let (st2, _) = streamer.set_input_capture(false);
        assert!(!st2);
        assert_eq!(streamer.saved_physical_output_id, None);
    }

    #[test]
    fn test_device_discovery() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        let inputs = AudioStreamer::available_input_names();
        let outputs = AudioStreamer::available_output_names();
        println!("Available Inputs: {:?}", inputs);
        println!("Available Outputs: {:?}", outputs);

        let in_name = streamer.active_input_name();
        let out_name = streamer.active_output_name();
        println!("Active Input: {}", in_name);
        println!("Active Output: {}", out_name);

        assert!(!out_name.to_lowercase().contains("blackhole"), "Output must not be BlackHole loopback");
        assert!(!out_name.to_lowercase().contains("orchestria"), "Output must not be Orchestria Stream virtual");

        for inp in &inputs {
            assert!(!inp.to_lowercase().contains("mic"), "Inputs must never contain microphones: {}", inp);
        }

        let cycled = streamer.cycle_output_device();
        println!("Cycled Output: {}", cycled);
    }

    #[test]
    fn test_output_scoring_prioritizes_dacs_and_allows_airpods_and_display() {
        assert!(score_output_device_name("iBasso DC03 Pro") < score_output_device_name("External Headphones"));
        assert!(score_output_device_name("External Headphones") < score_output_device_name("AirPods Pro"));
        assert!(score_output_device_name("AirPods Pro") < score_output_device_name("MacBook Pro Speakers"));
        assert!(score_output_device_name("MacBook Pro Speakers") < score_output_device_name("LG ULTRAGEAR"));
        #[cfg(target_os = "linux")]
        {
            assert!(score_output_device_name("pipewire") < score_output_device_name("default"));
            assert!(score_output_device_name("default") < score_output_device_name("sysdefault:CARD=AppleJ413"));
            let outputs = AudioStreamer::available_output_names();
            assert!(
                !outputs.iter().any(|o| o.eq_ignore_ascii_case("null")),
                "ALSA 'null' black-hole PCM must never appear in output devices: {:?}",
                outputs
            );
        }
    }

    #[test]
    fn test_transducer_priority_and_dynamic_resolution() {
        let pipe = AudioPipeline::new(48000.0);
        let _streamer = AudioStreamer::new(pipe);

        let outputs = AudioStreamer::available_output_names();
        if !outputs.is_empty() {
            let first = &outputs[0].to_lowercase();
            let has_dac = outputs.iter().any(|o| {
                let n = o.to_lowercase();
                n.contains("ibasso") || n.contains("dac") || n.contains("fiio")
            });
            if has_dac {
                assert!(
                    first.contains("ibasso") || first.contains("dac") || first.contains("fiio"),
                    "Top priority must be external DAC: {}",
                    first
                );
            }
        }
    }

    #[test]
    #[cfg(unix)]
    fn test_pure_rust_ipc_stream_and_telemetry() {
        use super::super::transport::IpcAudioClient;

        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        if streamer.start().is_ok() {
            let socket_path = std::path::Path::new(super::super::transport::ORCHESTRIA_SOCKET_PATH);
            let mut bound = false;
            for _ in 0..20 {
                if socket_path.exists() {
                    bound = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(bound, "Unix domain socket must be created after streamer.start()");

            let mut client_opt = None;
            for _ in 0..10 {
                if let Ok(c) = IpcAudioClient::connect() {
                    client_opt = Some(c);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }

            if let Some(mut client) = client_opt {
                let test_frames = vec![[0.1f32, 0.1f32]; 512];
                assert!(client.send_frames(&test_frames).is_ok());

                let mut telem_ok = false;
                for _ in 0..100 {
                    let (telem, _) = streamer.telemetry();
                    if telem.total_frames >= 512 || telem.total_packets >= 1 {
                        telem_ok = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                assert!(telem_ok, "Telemetry must reflect received frames within timeout");

                let (_, pll) = streamer.telemetry();
                assert!(pll.is_some());
            }

            streamer.stop();
            assert!(!streamer.is_running.load(Ordering::SeqCst));
        }
    }

    #[test]
    fn test_streamer_pause_and_heal_routing() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        assert!(!streamer.is_paused());
        let paused = streamer.toggle_pause();
        assert!(paused);
        assert!(streamer.is_paused());

        let resumed = streamer.toggle_pause();
        assert!(!resumed);
        assert!(!streamer.is_paused());

        streamer.toggle_pause();
        assert!(streamer.is_paused());
        streamer.heal_routing();
        assert!(streamer.is_paused());
    }

    #[test]
    fn test_poll_health_rebuild_and_stall_detection() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        assert!(!streamer.poll_health());

        streamer.is_running.store(true, Ordering::SeqCst);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        streamer.last_callback_epoch_ms.store(now, Ordering::SeqCst);
        assert!(!streamer.poll_health());

        streamer.needs_rebuild.store(true, Ordering::SeqCst);
        let healed = streamer.poll_health();
        assert!(healed);
        assert!(!streamer.needs_rebuild.load(Ordering::SeqCst));

        streamer.is_running.store(true, Ordering::SeqCst);
        streamer
            .last_callback_epoch_ms
            .store(now.saturating_sub(5000), Ordering::SeqCst);
        let healed_stall = streamer.poll_health();
        assert!(healed_stall);
    }

    #[test]
    fn test_is_external_usb_dac_name_excludes_pro_speakers_and_airpods() {
        assert!(!is_external_usb_dac_name("AirPods Pro"));
        assert!(!is_external_usb_dac_name("MacBook Pro Speakers"));
        assert!(!is_external_usb_dac_name("Built-in Output"));
        assert!(!is_external_usb_dac_name("Studio Display Speakers"));
        assert!(!is_external_usb_dac_name(""));
        assert!(is_external_usb_dac_name("iBasso DC04 Pro"));
        assert!(is_external_usb_dac_name("Schiit Modi DAC"));
        assert!(is_external_usb_dac_name("FiiO K7"));
        assert!(is_external_usb_dac_name("USB Audio Device"));
    }

    #[test]
    fn test_poll_health_detects_never_started_stall() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);
        streamer.is_running.store(true, Ordering::SeqCst);
        streamer.want_running.store(true, Ordering::SeqCst);
        streamer.last_callback_epoch_ms.store(0, Ordering::SeqCst);
        // Without started_at_epoch_ms set (legacy unit test setup), do not trip immediately.
        streamer.started_at_epoch_ms = 0;
        assert!(!streamer.poll_health());

        // When started > 1500ms ago with zero callbacks, recovery must fire.
        let now = now_epoch_ms();
        streamer.started_at_epoch_ms = now.saturating_sub(2500);
        streamer.last_retry_ms = now.saturating_sub(1000);
        assert!(streamer.poll_health());
    }

    #[test]
    fn test_unpause_does_not_trigger_false_never_started_stall() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);
        let now = now_epoch_ms();
        streamer.is_running.store(true, Ordering::SeqCst);
        streamer.want_running.store(true, Ordering::SeqCst);
        streamer.started_at_epoch_ms = now.saturating_sub(5000);
        streamer.last_callback_epoch_ms.store(now, Ordering::SeqCst);

        assert!(streamer.toggle_pause());
        assert!(!streamer.toggle_pause());
        assert!(!streamer.poll_health());
    }

    #[test]
    fn test_large_buffer_chunk_loop_no_silent_tail() {
        let mut pipe = AudioPipeline::new(48000.0);
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let input: Vec<[f32; 2]> = (0..6000)
            .map(|i| {
                let s = 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
                [s, s]
            })
            .collect();
        writer.write(&input);

        let total_frames = 4096usize;
        let mut data = vec![0.0f32; total_frames * 2];
        let mut scratch = vec![[0.0f32; 2]; 2048];
        let mut offset = 0usize;
        while offset < total_frames {
            let chunk = (total_frames - offset).min(2048);
            let slice = &mut scratch[..chunk];
            reader.read(slice);
            pipe.process(slice);
            for i in 0..chunk {
                data[(offset + i) * 2] = slice[i][0];
                data[(offset + i) * 2 + 1] = slice[i][1];
            }
            offset += chunk;
        }

        let tail_peak = data[2048 * 2..]
            .iter()
            .fold(0.0f32, |acc, &x| acc.max(x.abs()));
        assert!(
            tail_peak > 0.1,
            "Expected non-silent tail past 2048 frames, got peak {}",
            tail_peak
        );
    }

    #[test]
    fn test_lock_free_param_ring_zero_glitch_stress() {
        let (mut writer, mut reader) = create_servo_ring_buffer(16_384, 512);
        let ctrl = reader.control();
        let (mut tx, mut rx) = rtrb::RingBuffer::<PipelineParams>::new(32);
        let mut live_pipe = AudioPipeline::new(48000.0);

        let input: Vec<[f32; 2]> = (0..12_000)
            .map(|i| {
                let s = 0.35 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 48000.0).sin();
                [s, s]
            })
            .collect();
        writer.write(&input);

        let producer = std::thread::spawn(move || {
            let mut shadow = AudioPipeline::new(48000.0);
            let flavors = [
                crate::dsp::enhancer::DacHardwareFlavor::StockOemPlus,
                crate::dsp::enhancer::DacHardwareFlavor::IfiZenDac,
                crate::dsp::enhancer::DacHardwareFlavor::IbassoDcPro,
                crate::dsp::enhancer::DacHardwareFlavor::ChordMojo2,
                crate::dsp::enhancer::DacHardwareFlavor::SchiitMultibit,
            ];
            for i in 0..200usize {
                shadow.set_dac_flavor(flavors[i % flavors.len()]);
                shadow.bypass = i % 17 == 0;
                shadow.preamp_db = if i % 2 == 0 { -1.0 } else { 0.0 };
                let eq = vec![crate::dsp::biquad::BiquadFilter::new(
                    crate::dsp::biquad::BiquadFilterType::Peaking,
                    1000.0,
                    ((i % 5) as f32) - 2.0,
                    1.0,
                    48000.0,
                )];
                shadow.crossfader.update_filters(&eq, 48000.0);
                let _ = tx.push(shadow.snapshot_params());
                // Toggle target between 512 and 640 so the concurrent producer exercises atomic
                // cushion updates without triggering backlog trim below 32 * 256 frames.
                ctrl.set_target_frames(if i % 3 == 0 { 512 } else { 640 });
            }
        });

        let mut block = vec![[0.0f32; 2]; 256];
        let mut total_read = 0usize;
        for _ in 0..24 {
            // Keep producer fed slightly ahead of consumer just like a live capture thread.
            let extra = [[0.25f32, 0.25f32]; 256];
            writer.write(&extra);
            let mut latest = None;
            while let Ok(p) = rx.pop() {
                latest = Some(p);
            }
            if let Some(p) = latest {
                live_pipe.apply_params(&p);
            }
            let n = reader.read(&mut block);
            assert_eq!(n, 256);
            total_read += n;
            live_pipe.process(&mut block);
            for frame in &block {
                assert!(frame[0].is_finite() && frame[1].is_finite());
            }
        }
        assert_eq!(total_read, 24 * 256);
        let _ = producer.join();
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_macos_orchestria_loopback_discovery() {
        let orchestria_id = get_macos_device_id_by_keyword("orchestria");
        println!("Discovered Orchestria Audio Device ID: {:?}", orchestria_id);
        if orchestria_id.is_none() {
            println!("Skipping on headless CI: Orchestria Audio driver not installed in runner environment");
            return;
        }

        let default_id = get_macos_default_output_id();
        assert!(default_id.is_some(), "Default output device must be queryable");

        if let (Some(target_id), Some(orig_id)) = (orchestria_id, default_id) {
            let alt_id = if orig_id != target_id {
                orig_id
            } else {
                crate::driver::first_physical_output_device_id().unwrap_or(orig_id)
            };

            let _ = set_macos_system_output_to_device_id(target_id);
            let switched = get_macos_default_output_id();
            let _ = set_macos_system_output_to_device_id(alt_id);
            let restored = get_macos_default_output_id();
            let _ = set_macos_system_output_to_device_id(orig_id);
            assert_eq!(switched, Some(target_id), "macOS default output must switch to Orchestria Audio");
            assert_eq!(restored, Some(alt_id), "macOS default output must switch to alt device");
        }
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_streamer_live_device_resolution() {
        let pipe = AudioPipeline::new(48000.0);
        let streamer = AudioStreamer::new(pipe);

        let (in_dev, out_dev) = streamer.find_devices();
        let out_name = out_dev.as_ref().and_then(|d| d.name().ok());
        println!("Resolved in_dev: {:?}, out_dev: {:?}", in_dev.as_ref().and_then(|d| d.name().ok()), out_name);
        if out_dev.is_none() {
            println!("Skipping on headless CI: audio hardware devices unavailable");
            return;
        }
        assert!(out_dev.is_some(), "Must resolve output playback device");
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_streamer_full_start_and_stop() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);
        let original_output = get_macos_default_output_id();

        let start_res = streamer.start();
        println!("streamer.start() result: {:?}", start_res);
        if start_res.is_err() || streamer.output_stream.is_none() {
            println!("Skipping on headless CI: audio hardware output unavailable");
            return;
        }

        assert!(streamer.is_running.load(Ordering::SeqCst));
        assert!(streamer.output_stream.is_some());
        // Startup default has capture OFF so start() must NOT open an input stream or light the orange dot.
        assert!(!streamer.is_input_capture_enabled());
        assert!(streamer.input_stream.is_none());

        let has_capture_driver = crate::driver::get_device_id_by_name("Orchestria Audio").is_some()
            || crate::driver::get_device_id_by_name("BlackHole").is_some();
        let (enabled, _) = streamer.set_input_capture(true);
        assert_eq!(
            enabled, has_capture_driver,
            "Capture enables iff a virtual driver is installed"
        );
        if enabled && crate::driver::installed_driver_version().unwrap_or(0) >= 2 {
            assert_eq!(streamer.active_capture_backend(), CaptureBackendKind::MacOsShmV2);
            assert!(streamer.input_stream.is_none(), "Zero-Dot SHM v2 must NOT open CoreAudio input stream");
        }

        let (disabled, _) = streamer.set_input_capture(false);
        assert!(!disabled);
        assert_eq!(streamer.engine_type, AudioEngineType::DirectHardware);
        assert!(streamer.input_stream.is_none());
        assert!(streamer.shm_capture.is_none());
        assert_eq!(streamer.active_capture_backend(), CaptureBackendKind::None);

        // Verify [E] cycle_engine_mode() switches back and forth bidirectionally
        let (eng_on, _) = streamer.cycle_engine_mode();
        if has_capture_driver {
            assert_eq!(eng_on, AudioEngineType::PureRustIpc);
            assert!(streamer.is_input_capture_enabled());
        }
        let (eng_off, _) = streamer.cycle_engine_mode();
        assert_eq!(eng_off, AudioEngineType::DirectHardware);
        assert!(!streamer.is_input_capture_enabled());

        streamer.terminate();
        if let Some(id) = original_output {
            let _ = set_macos_system_output_to_device_id(id);
        }
    }

    #[test]
    fn test_sync_mode_specs_match_labels_and_resamplers() {
        assert_eq!(SyncMode::Extreme.target_frames(), 256);
        assert_eq!(SyncMode::Ultra.target_frames(), 512);
        assert_eq!(SyncMode::Balanced.target_frames(), 1024);
        assert_eq!(SyncMode::Stable.target_frames(), 2048);

        assert_eq!(SyncMode::Extreme.hardware_buffer_frames(), Some(128));
        assert_eq!(SyncMode::Ultra.hardware_buffer_frames(), Some(256));
        assert_eq!(SyncMode::Balanced.hardware_buffer_frames(), Some(512));
        assert_eq!(SyncMode::Stable.hardware_buffer_frames(), None);

        assert_eq!(
            SyncMode::Extreme.recommended_resampler(),
            crate::dsp::servo::ResamplingMode::FastHermite
        );
        assert_eq!(
            SyncMode::Ultra.recommended_resampler(),
            crate::dsp::servo::ResamplingMode::AudiophileSinc
        );
    }

    #[test]
    fn test_hotplug_rescan_and_disconnected_device_fallback() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);

        // If `selected_output_name` points to an unplugged USB DAC, `active_output_name()` and
        // `rescan_output_devices()` must cleanly fall back when real physical devices exist.
        streamer.selected_output_name = Some("Disconnected Imaginary USB DAC".to_string());
        streamer.user_pinned_output = true;
        let live_outputs = AudioStreamer::available_output_names();
        let (resolved, _) = streamer.rescan_output_devices(false);
        if !live_outputs.is_empty() {
            assert_ne!(resolved, "Disconnected Imaginary USB DAC");
            assert_eq!(streamer.active_output_name(), live_outputs[0]);
        }
        streamer.terminate();
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_hardware_volume_synchronization_parity() {
        let pipe = AudioPipeline::new(48000.0);
        let mut streamer = AudioStreamer::new(pipe);
        let phys_id = streamer.physical_output_device_id();
        println!("physical_output_device_id: {:?}", phys_id);
        if phys_id.is_none() {
            println!("Skipping on headless CI: no physical audio output device found");
            return;
        }

        let ran = streamer.poll_health();
        let vol_bits = streamer.system_volume_bits.load(Ordering::Relaxed);
        let vol = f32::from_bits(vol_bits);
        println!("poll_health ran: {}, synced volume: {}", ran, vol);
        assert!(vol >= 0.0 && vol <= 1.0, "Volume must be in valid scalar range [0.0, 1.0]");
    }
}
