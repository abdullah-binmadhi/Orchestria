//! Linux PipeWire/PulseAudio backend for `AudioStreamer`.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::StreamTrait;
use cpal::{Device, Stream, StreamConfig};

use super::super::callback::open_cpal_output_stream;
use super::super::types::{CaptureBackendKind, SyncMode};
use super::super::AudioStreamer;
use crate::dsp::servo::{ServoControl, ServoWriter};

pub fn get_macos_default_output_id() -> Option<u32> {
    None
}

pub fn get_macos_device_id_by_keyword(_keyword: &str) -> Option<u32> {
    None
}

pub fn set_macos_system_output_to_device_id(_target_id: u32) -> Result<(), String> {
    Ok(())
}

pub fn set_macos_system_output_to_blackhole() -> Result<String, String> {
    Ok("Non-macOS platform".to_string())
}

pub fn set_macos_system_output_to_hardware() -> Result<String, String> {
    Ok("Non-macOS platform".to_string())
}

pub fn restore_system_output() {
    crate::driver::linux::teardown_virtual_sink(None, None);
}

struct LinuxOutputStream {
    stop_flag: Arc<AtomicBool>,
    stop_tx: Option<std::sync::mpsc::Sender<()>>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LinuxOutputStream {
    /// Streams real-time DSP output directly to a specific PipeWire/PulseAudio physical sink via `pacat`.
    /// Bypasses ALSA's `libasound_module_pcm_pipewire.so` (which can deadlock in `snd_pcm_prepare`
    /// on Asahi Linux / multi-channel convolver graphs) and pins output straight to the hardware sink
    /// so `Orchestria_Audio` capture never feeds back.
    ///
    /// Runs at a consistent low-jitter 256-frame (~5.3ms) transport block with a drift-free
    /// monotonic burst-limiter pacer:
    /// - During steady state, `stdin.write_all()` blocks on PipeWire's hardware clock, so the pacer
    ///   re-anchors on every write with zero sleep and zero drift.
    /// - During cold start or PipeWire burst drains (when the 16 KiB pipe + `tlength` would accept
    ///   4,000+ frames in <1ms), the burst limiter caps consumption to ~1x real-time so `pacat`
    ///   never sucks the `ServoRingBuffer` dry.
    fn start_pacat<F>(
        sample_rate: u32,
        _sync_mode: SyncMode,
        target_sink: Option<&str>,
        needs_rebuild: Arc<AtomicBool>,
        mut render_block: F,
    ) -> Result<Self, String>
    where
        F: FnMut(&mut [f32]) + Send + 'static,
    {
        use std::io::Write;
        use std::process::{Command, Stdio};
        use std::time::{Duration, Instant};

        const PACAT_LATENCY_MS: u32 = 16;
        const PACAT_PROCESS_MS: u32 = 5;
        const BLOCK_FRAMES: usize = 256;

        let rate = sample_rate.max(8000);
        let mut cmd = Command::new("pacat");
        cmd.args([
            "--playback",
            "--format=float32le",
            &format!("--rate={}", rate),
            "--channels=2",
            &format!("--latency-msec={}", PACAT_LATENCY_MS),
            &format!("--process-time-msec={}", PACAT_PROCESS_MS),
            "--volume=65536",
            "--client-name=Orchestria",
            "--stream-name=Orchestria DSP Output",
            "--property=state.restore-props=false",
            "--property=state.restore-target=false",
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
        let block_dur = Duration::from_secs_f64(BLOCK_FRAMES as f64 / rate as f64);

        let thread = std::thread::Builder::new()
            .name("orchestria-linux-pacat".to_string())
            .spawn(move || {
                let mut pcm = vec![0.0f32; BLOCK_FRAMES * 2];
                let mut bytes = vec![0u8; BLOCK_FRAMES * 2 * 4];
                // Allow a 1-block burst budget so steady-state PipeWire wakes never wait on software timers,
                // while preventing startup/drain bursts from emptying ServoRingBuffer in <1ms.
                let mut next_deadline = Instant::now();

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

                    next_deadline += block_dur;
                    let now = Instant::now();
                    if now >= next_deadline {
                        // Hardware clock paced this write; re-anchor so zero software drift accumulates.
                        next_deadline = now;
                    } else {
                        let ahead = next_deadline.duration_since(now);
                        if ahead > block_dur {
                            let sleep_for = ahead.saturating_sub(block_dur);
                            if sleep_for >= Duration::from_millis(1) {
                                std::thread::sleep(sleep_for);
                            }
                        }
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

    fn open_with_timeout<F>(timeout: std::time::Duration, build_and_play: F) -> Result<Self, String>
    where
        F: FnOnce() -> Result<Stream, String> + Send + 'static,
    {
        static HUNG_OPEN_QUARANTINED: AtomicBool = AtomicBool::new(false);
        if HUNG_OPEN_QUARANTINED.load(Ordering::Acquire) {
            return Err(
                "HUNG_OPEN: Previous PipeWire/ALSA open is still hung; restart Orchestria or audio service."
                    .to_string(),
            );
        }

        let (ready_tx, ready_rx) = std::sync::mpsc::sync_channel::<Result<(), String>>(1);
        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let timed_out = Arc::new(AtomicBool::new(false));
        let timed_out_worker = Arc::clone(&timed_out);

        let thread = std::thread::Builder::new()
            .name("orchestria-linux-output".to_string())
            .spawn(move || match build_and_play() {
                Ok(stream) => {
                    if timed_out_worker.load(Ordering::Acquire) {
                        // Quarantined late completion: drop immediately and release quarantine.
                        let _ = stream.pause();
                        drop(stream);
                        HUNG_OPEN_QUARANTINED.store(false, Ordering::Release);
                        return;
                    }
                    let _ = ready_tx.send(Ok(()));
                    let _ = stop_rx.recv();
                    let _ = stream.pause();
                    drop(stream);
                }
                Err(e) => {
                    if timed_out_worker.load(Ordering::Acquire) {
                        HUNG_OPEN_QUARANTINED.store(false, Ordering::Release);
                        return;
                    }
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
                timed_out.store(true, Ordering::Release);
                HUNG_OPEN_QUARANTINED.store(true, Ordering::Release);
                drop(stop_tx);
                Err(
                    "HUNG_OPEN: Audio output open timed out (PipeWire/ALSA backend did not respond in 1.5s)"
                        .to_string(),
                )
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

impl Drop for LinuxOutputStream {
    fn drop(&mut self) {
        self.stop();
    }
}

struct LinuxCaptureHandle {
    stop_flag: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl LinuxCaptureHandle {
    fn start(
        sample_rate: u32,
        _sync_mode: SyncMode,
        writer: Arc<Mutex<ServoWriter>>,
        is_paused: Arc<AtomicBool>,
        captured_frames_total: Arc<AtomicU64>,
        needs_rebuild: Arc<AtomicBool>,
    ) -> Result<Self, String> {
        use std::io::Read;
        use std::process::{Command, Stdio};

        const PAREC_LATENCY_MS: u32 = 12;
        const PAREC_PROCESS_MS: u32 = 4;

        let mut child = Command::new("parec")
            .args([
                "-d",
                &format!("{}.monitor", crate::driver::linux::ORCHESTRIA_LINUX_SINK),
                "--format=float32le",
                &format!("--rate={}", sample_rate),
                "--channels=2",
                &format!("--latency-msec={}", PAREC_LATENCY_MS),
                &format!("--process-time-msec={}", PAREC_PROCESS_MS),
                "--volume=65536",
                "--client-name=Orchestria",
                "--stream-name=Orchestria System Capture",
                "--property=state.restore-props=false",
                "--property=state.restore-target=false",
            ])
            .stdin(Stdio::null())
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
                let mut byte_buf = [0u8; 2048]; // 256 stereo f32 frames — matches pacat transport block
                let mut frames = [[0.0f32, 0.0f32]; 256];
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
                                let l =
                                    f32::from_le_bytes([carry[0], carry[1], carry[2], carry[3]]);
                                let r =
                                    f32::from_le_bytes([carry[4], carry[5], carry[6], carry[7]]);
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
                                captured_frames_total
                                    .fetch_add(total_frames as u64, Ordering::Relaxed);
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

#[derive(Default)]
pub(crate) struct PlatformState {
    saved_linux_sink: Option<String>,
    active_linux_sink: Option<String>,
    last_linux_sink_poll_ms: u64,
    linux_null_sink_module: Option<u32>,
    linux_capture: Option<LinuxCaptureHandle>,
    linux_output: Option<LinuxOutputStream>,
}

pub(crate) fn is_headless_ci() -> bool {
    false
}

pub(crate) fn should_probe_hotplug() -> bool {
    false
}

/// On Linux PipeWire/PulseAudio, `pacat` and `parec` run continuously at a fixed low-jitter
/// 256-frame transport block, so switching delay presets adjusts `ServoRingBuffer` lock-free
/// in place with zero stream teardown or audio dropout.
#[cfg(test)]
pub(crate) fn requires_restart_on_sync_mode_change(_prev: SyncMode, _next: SyncMode) -> bool {
    false
}

/// Respect PipeWire's `clock.min-quantum` floor so `Instant` (256f) never starves on hosts
/// configured with `clock.min-quantum = 512`.
pub(crate) fn min_safe_target_frames() -> usize {
    crate::driver::linux::detect_pipewire_min_quantum().unwrap_or(256)
}

pub(crate) fn augment_available_inputs(_list: &mut Vec<String>) {}

pub(crate) fn preferred_platform_outputs() -> Option<Vec<String>> {
    let sinks = crate::driver::linux::list_physical_sinks();
    (!sinks.is_empty()).then_some(sinks)
}

pub(crate) fn physical_output_device_id(_streamer: &AudioStreamer) -> Option<u32> {
    None
}

pub(crate) fn live_os_default_output_name() -> Option<String> {
    let sink = crate::driver::linux::get_default_sink()?;
    if sink.trim().is_empty() {
        None
    } else {
        Some(sink)
    }
}

pub(crate) fn resolved_output_name(streamer: &AudioStreamer) -> Option<String> {
    streamer
        .platform
        .active_linux_sink
        .clone()
        .filter(|s| !s.trim().is_empty())
}

pub(crate) fn before_start() {
    // Do NOT flip the OS default sink away from `Orchestria_Audio` here: on Linux PipeWire,
    // `pacat` connects directly to the resolved physical sink (`--device`), and restoring the
    // default sink before `start()` + re-setting `Orchestria_Audio` inside `activate_capture()`
    // caused an automatic ping-pong loop between the hardware interface and `Orchestria_Audio`.
    // The raw ALSA `cpal` fallback in `open_output_stream()` handles default-sink rescue itself.
}

pub(crate) fn prepare_output_device(_streamer: &AudioStreamer, _out_dev: &Device) {}

pub(crate) fn open_output_stream<F, Cb>(
    streamer: &mut AudioStreamer,
    out_dev: Device,
    config: &mut StreamConfig,
    sample_rate: u32,
    is_linux_pipewire: bool,
    requested_hw_frames: Option<u32>,
    needs_rebuild_out: Arc<AtomicBool>,
    make_pcm_cb: F,
) -> Result<(), String>
where
    F: Fn() -> Cb + Send + 'static,
    Cb: FnMut(&mut [f32]) + Send + 'static,
{
    let available_sinks = crate::driver::linux::list_physical_sinks();
    let live_default = crate::driver::linux::get_default_sink();
    let explicit_sink = streamer.selected_output_name.as_deref().filter(|s| {
        let low = s.trim().to_ascii_lowercase();
        !low.is_empty()
            && low != "pipewire"
            && low != "default"
            && low != "pulse"
            && available_sinks.iter().any(|cand| cand == s)
    });
    // Prefer an explicitly pinned physical sink; otherwise honor the live OS default if physical,
    // or pick the highest-priority plugged-in output (USB DAC/interface > headphones > speakers).
    let target_sink = explicit_sink.map(ToOwned::to_owned).or_else(|| {
        crate::driver::linux::select_preferred_linux_sink(
            &available_sinks,
            live_default.as_deref(),
            streamer.platform.saved_linux_sink.as_deref(),
        )
    });

    let mut local_config = config.clone();
    let sync_mode = streamer.sync_mode;
    let selected_is_raw_alsa = streamer
        .selected_output_name
        .as_deref()
        .map(|s| super::super::types::is_raw_alsa_pcm_name(&s.trim().to_ascii_lowercase()))
        .unwrap_or(false);
    let use_pacat = is_linux_pipewire || (target_sink.is_some() && !selected_is_raw_alsa);
    let linux_out = if use_pacat {
        match LinuxOutputStream::start_pacat(
            sample_rate,
            sync_mode,
            target_sink.as_deref(),
            Arc::clone(&needs_rebuild_out),
            make_pcm_cb(),
        ) {
            Ok(out) => {
                streamer
                    .active_hw_buffer_frames
                    .store(256, Ordering::Relaxed);
                out
            }
            Err(_) => {
                crate::driver::linux::ensure_valid_default_sink_before_open();
                LinuxOutputStream::open_with_timeout(
                    std::time::Duration::from_millis(1500),
                    move || {
                        open_cpal_output_stream(
                            &out_dev,
                            &mut local_config,
                            requested_hw_frames,
                            needs_rebuild_out,
                            make_pcm_cb,
                        )
                    },
                )?
            }
        }
    } else {
        crate::driver::linux::ensure_valid_default_sink_before_open();
        LinuxOutputStream::open_with_timeout(std::time::Duration::from_millis(1500), move || {
            open_cpal_output_stream(
                &out_dev,
                &mut local_config,
                requested_hw_frames,
                needs_rebuild_out,
                make_pcm_cb,
            )
        })?
    };
    if let Some(ref sink) = target_sink {
        streamer.platform.saved_linux_sink = Some(sink.clone());
        streamer.platform.active_linux_sink = Some(sink.clone());
        let detected = crate::dsp::hardware_detect::HardwareChipProfile::detect(Some(sink));
        streamer.update_chip_profile(detected);
    }
    streamer.platform.linux_output = Some(linux_out);
    Ok(())
}

pub(crate) fn after_start_without_capture() {}

pub(crate) fn has_active_platform_capture(streamer: &AudioStreamer) -> bool {
    streamer.platform.linux_capture.is_some()
}

pub(crate) fn activate_capture(
    streamer: &mut AudioStreamer,
    writer_arc: Arc<Mutex<ServoWriter>>,
    servo_ctrl: ServoControl,
) -> Result<CaptureBackendKind, String> {
    if let Some(cur) = crate::driver::linux::get_default_sink() {
        if !crate::driver::linux::is_virtual_linux_sink(&cur)
            && !crate::driver::linux::is_internal_raw_linux_sink(&cur)
        {
            streamer.platform.saved_linux_sink = Some(cur);
        }
    }
    match crate::driver::linux::ensure_virtual_sink() {
        Ok(mod_id) => {
            if mod_id.is_some() {
                streamer.platform.linux_null_sink_module = mod_id;
            }
            let _ =
                crate::driver::linux::set_default_sink(crate::driver::linux::ORCHESTRIA_LINUX_SINK);
            crate::driver::linux::ensure_virtual_sink_audible();
        }
        Err(e) => return Err(e),
    }
    if let Some(ref saved_sink) = streamer.platform.saved_linux_sink {
        crate::driver::linux::route_pid_sink_inputs(std::process::id(), saved_sink);
    }
    // Route any already-playing desktop media streams (browsers, mpv, etc.) into
    // `Orchestria_Audio` while leaving Orchestria's own `pacat` stream and PipeWire
    // internal convolvers untouched.
    crate::driver::linux::move_user_sink_inputs(
        std::process::id(),
        crate::driver::linux::ORCHESTRIA_LINUX_SINK,
    );
    let out_rate = streamer.active_sample_rate() as u32;
    servo_ctrl.set_nominal_ratio(1.0);
    match LinuxCaptureHandle::start(
        out_rate,
        streamer.sync_mode,
        writer_arc,
        Arc::clone(&streamer.is_paused),
        Arc::clone(&streamer.captured_frames_total),
        Arc::clone(&streamer.needs_rebuild),
    ) {
        Ok(handle) => {
            streamer.platform.linux_capture = Some(handle);
            streamer.active_capture_backend = CaptureBackendKind::LinuxPipeWireMonitor;
            Ok(CaptureBackendKind::LinuxPipeWireMonitor)
        }
        Err(parec_err) => {
            if let Some(in_stream) = streamer.build_input_stream_internal() {
                streamer.input_stream = Some(in_stream);
                streamer.active_capture_backend = CaptureBackendKind::LinuxPipeWireMonitor;
                Ok(CaptureBackendKind::LinuxPipeWireMonitor)
            } else {
                crate::driver::linux::teardown_virtual_sink(
                    streamer.platform.linux_null_sink_module.take(),
                    streamer.platform.saved_linux_sink.as_deref(),
                );
                Err(parec_err)
            }
        }
    }
}

pub(crate) fn deactivate_capture(streamer: &mut AudioStreamer) {
    if let Some(mut lc) = streamer.platform.linux_capture.take() {
        lc.stop();
    }
    let should_restore_os_output = streamer.is_running.load(Ordering::SeqCst)
        || streamer.saved_physical_output_id.is_some()
        || streamer.platform.saved_linux_sink.is_some();
    if !should_restore_os_output {
        return;
    }
    crate::driver::linux::teardown_virtual_sink(
        streamer.platform.linux_null_sink_module.take(),
        streamer.platform.saved_linux_sink.as_deref(),
    );
}

pub(crate) fn stop_platform_streams(streamer: &mut AudioStreamer) {
    if let Some(mut lc) = streamer.platform.linux_capture.take() {
        lc.stop();
    }
    if let Some(mut lo) = streamer.platform.linux_output.take() {
        lo.stop();
    }
}

pub(crate) fn terminate_platform(streamer: &mut AudioStreamer) {
    crate::driver::linux::teardown_virtual_sink(
        streamer.platform.linux_null_sink_module.take(),
        streamer.platform.saved_linux_sink.as_deref(),
    );
}

pub(crate) fn heal_routing_platform(streamer: &mut AudioStreamer) {
    if streamer.is_input_capture_enabled() && crate::driver::linux::is_virtual_sink_ready() {
        crate::driver::linux::ensure_virtual_sink_audible();
    }
    streamer.platform.last_linux_sink_poll_ms = 0;
    reconcile_active_linux_sink(streamer);
}

#[cfg(not(test))]
fn reconcile_active_linux_sink(streamer: &mut AudioStreamer) {
    if streamer.platform.linux_output.is_none() {
        return;
    }
    let available_sinks = crate::driver::linux::list_physical_sinks();
    if available_sinks.is_empty() {
        return;
    }
    let live_default = crate::driver::linux::get_default_sink();
    let pinned = if streamer.user_pinned_output {
        streamer
            .selected_output_name
            .as_deref()
            .filter(|s| available_sinks.iter().any(|cand| cand == s))
            .map(ToOwned::to_owned)
    } else {
        None
    };
    let preferred = pinned.or_else(|| {
        crate::driver::linux::select_preferred_linux_sink(
            &available_sinks,
            live_default.as_deref(),
            streamer.platform.active_linux_sink.as_deref(),
        )
    });
    if let Some(new_sink) = preferred {
        let changed = streamer.platform.active_linux_sink.as_deref() != Some(new_sink.as_str());
        if changed {
            crate::driver::linux::route_pid_sink_inputs(std::process::id(), &new_sink);
            streamer.platform.active_linux_sink = Some(new_sink.clone());
            streamer.platform.saved_linux_sink = Some(new_sink.clone());
            let detected =
                crate::dsp::hardware_detect::HardwareChipProfile::detect(Some(&new_sink));
            streamer.update_chip_profile(detected);
        } else {
            // Even when the selected sink name did not change, WirePlumber/pipewire-pulse can
            // initially land `pacat` on `Orchestria_Audio` (default sink) instead of `target.object`
            // (notably on `pro-audio` interfaces with `aux0..auxN` maps), causing a feedback loop.
            let _ =
                crate::driver::linux::ensure_pid_sink_inputs_routed(std::process::id(), &new_sink);
        }
        // Only pull the OS default sink back to `Orchestria_Audio` when system-wide capture
        // is actively enabled AND the virtual sink is actually present in PipeWire.
        if streamer.is_input_capture_enabled()
            && streamer.platform.linux_capture.is_some()
            && crate::driver::linux::is_virtual_sink_ready()
            && live_default
                .as_deref()
                .map(|s| !crate::driver::linux::is_virtual_linux_sink(s))
                .unwrap_or(false)
        {
            let _ =
                crate::driver::linux::set_default_sink(crate::driver::linux::ORCHESTRIA_LINUX_SINK);
            crate::driver::linux::move_user_sink_inputs(
                std::process::id(),
                crate::driver::linux::ORCHESTRIA_LINUX_SINK,
            );
        }
    }
}

#[cfg(test)]
fn reconcile_active_linux_sink(_streamer: &mut AudioStreamer) {}

pub(crate) fn poll_platform_health(streamer: &mut AudioStreamer, now_ms: u64) {
    if now_ms.saturating_sub(streamer.platform.last_linux_sink_poll_ms) < 1500 {
        return;
    }
    streamer.platform.last_linux_sink_poll_ms = now_ms;
    reconcile_active_linux_sink(streamer);
}

pub(crate) fn sync_master_volume(_streamer: &AudioStreamer, _safe_vol: f32) {}

/// Silences ALSA's stderr noise (e.g. `ALSA lib pcm_dmix.c:1000` / `pcm_dsnoop.c:572`
/// emitted when cpal enumerates virtual PCM plugins on PipeWire/Arch Linux).
/// Installs both the legacy `snd_lib_error_set_handler` and (when present in
/// `alsa-lib >= 1.2.15`) the newer `snd_lib_log_set_handler` resolved via `dlsym`.
pub(crate) fn silence_audio_stderr() {
    use std::ffi::c_void;
    use std::os::raw::{c_char, c_int};

    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        extern "C" fn noop_error_handler(
            _file: *const c_char,
            _line: c_int,
            _function: *const c_char,
            _errcode: c_int,
            _fmt: *const c_char,
        ) {
        }

        extern "C" fn noop_log_handler(
            _prio: c_int,
            _interface: c_int,
            _file: *const c_char,
            _line: c_int,
            _function: *const c_char,
            _errcode: c_int,
            _fmt: *const c_char,
            _arg: *mut c_void,
        ) {
        }

        type ErrorHandlerFn =
            extern "C" fn(*const c_char, c_int, *const c_char, c_int, *const c_char);
        type LogHandlerFn = extern "C" fn(
            c_int,
            c_int,
            *const c_char,
            c_int,
            *const c_char,
            c_int,
            *const c_char,
            *mut c_void,
        );
        type SetLogHandlerFn = unsafe extern "C" fn(Option<LogHandlerFn>) -> Option<LogHandlerFn>;

        #[link(name = "asound")]
        extern "C" {
            fn snd_lib_error_set_handler(handler: Option<ErrorHandlerFn>) -> c_int;
        }

        extern "C" {
            fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        }

        const RTLD_DEFAULT: *mut c_void = std::ptr::null_mut();
        const SYM_LOG_SET_HANDLER: &[u8] = b"snd_lib_log_set_handler\0";

        unsafe {
            let _ = snd_lib_error_set_handler(Some(noop_error_handler));
            let sym = dlsym(RTLD_DEFAULT, SYM_LOG_SET_HANDLER.as_ptr() as *const c_char);
            if !sym.is_null() {
                let set_log: SetLogHandlerFn = std::mem::transmute(sym);
                let _ = set_log(Some(noop_log_handler));
            }
        }
    });
}
