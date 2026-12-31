//! Windows WASAPI virtual-endpoint backend for `AudioStreamer`.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use cpal::{Device, StreamConfig};

use super::super::callback::open_cpal_output_stream;
use super::super::types::{CaptureBackendKind, SyncMode};
use super::super::AudioStreamer;
use crate::dsp::servo::{ServoControl, ServoWriter};

static OUTPUT_BEFORE_LOOPBACK: Mutex<Option<String>> = Mutex::new(None);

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

/// Panic-safe & exit-safe Windows audio restoration: if Orchestria switched Windows default
/// playback to a virtual cable (`Orchestria Virtual` / `CABLE Input`), restores the user's real
/// speakers/headphones cleanly.
pub fn restore_system_output() {
    if crate::driver::windows::is_headless_windows_ci() {
        return;
    }
    let saved = OUTPUT_BEFORE_LOOPBACK
        .lock()
        .ok()
        .and_then(|mut g| g.take());
    if let Some(ref target) = saved {
        if crate::driver::windows::set_default_playback_device_by_name(target).is_ok() {
            return;
        }
    }
    let _ = crate::driver::windows::rescue_stranded_virtual_output();
}

#[derive(Default)]
pub(crate) struct PlatformState {
    saved_windows_output_name: Option<String>,
    active_virtual_sink_name: Option<String>,
}

pub(crate) fn is_headless_ci() -> bool {
    crate::driver::windows::is_headless_windows_ci()
}

pub(crate) fn should_probe_hotplug() -> bool {
    true
}

pub(crate) fn requires_restart_on_sync_mode_change(prev: SyncMode, next: SyncMode) -> bool {
    prev.hardware_buffer_frames() != next.hardware_buffer_frames()
}

pub(crate) fn min_safe_target_frames() -> usize {
    256
}

pub(crate) fn augment_available_inputs(_list: &mut Vec<String>) {}

pub(crate) fn preferred_platform_outputs() -> Option<Vec<String>> {
    None
}

pub(crate) fn physical_output_device_id(_streamer: &AudioStreamer) -> Option<u32> {
    None
}

pub(crate) fn live_os_default_output_name() -> Option<String> {
    if crate::driver::windows::is_headless_windows_ci() {
        return None;
    }
    let dev = crate::driver::windows::get_default_playback_device_name()?;
    if dev.trim().is_empty() {
        None
    } else {
        Some(dev)
    }
}

pub(crate) fn resolved_output_name(_streamer: &AudioStreamer) -> Option<String> {
    None
}

pub(crate) fn before_start() {
    if !crate::driver::windows::is_headless_windows_ci() {
        let _ = crate::driver::windows::rescue_stranded_virtual_output();
    }
}

pub(crate) fn prepare_output_device(_streamer: &AudioStreamer, _out_dev: &Device) {}

pub(crate) fn open_output_stream<F, Cb>(
    streamer: &mut AudioStreamer,
    out_dev: Device,
    config: &mut StreamConfig,
    _sample_rate: u32,
    _is_linux_pipewire: bool,
    requested_hw_frames: Option<u32>,
    needs_rebuild_out: Arc<AtomicBool>,
    make_pcm_cb: F,
) -> Result<(), String>
where
    F: Fn() -> Cb + Send + 'static,
    Cb: FnMut(&mut [f32]) + Send + 'static,
{
    let out_stream = open_cpal_output_stream(
        &out_dev,
        config,
        requested_hw_frames,
        needs_rebuild_out,
        make_pcm_cb,
    )?;
    streamer.output_stream = Some(out_stream);
    Ok(())
}

pub(crate) fn after_start_without_capture() {}

pub(crate) fn has_active_platform_capture(_streamer: &AudioStreamer) -> bool {
    false
}

pub(crate) fn activate_capture(
    streamer: &mut AudioStreamer,
    writer_arc: Arc<Mutex<ServoWriter>>,
    servo_ctrl: ServoControl,
) -> Result<CaptureBackendKind, String> {
    let _ = (writer_arc, servo_ctrl);
    if crate::driver::windows::is_headless_windows_ci() {
        return Err("Headless Windows CI has no audio hardware".to_string());
    }
    let Some(virtual_sink) = crate::driver::windows::detect_virtual_sink_name() else {
        return Err(
            "Windows Virtual Audio Endpoint not installed yet (press F12 for 1-click guided setup)."
                .to_string(),
        );
    };

    if let Some(cur) = crate::driver::windows::get_default_playback_device_name() {
        if !crate::driver::windows::is_virtual_windows_endpoint(&cur) {
            streamer.platform.saved_windows_output_name = Some(cur.clone());
            if let Ok(mut g) = OUTPUT_BEFORE_LOOPBACK.lock() {
                *g = Some(cur);
            }
        }
    }

    if let Err(e) = crate::driver::windows::set_default_playback_device_by_name(&virtual_sink) {
        return Err(format!(
            "Could not route Windows default playback to '{}': {}",
            virtual_sink, e
        ));
    }

    if let Some(in_stream) = streamer.build_input_stream_internal() {
        streamer.input_stream = Some(in_stream);
        streamer.platform.active_virtual_sink_name = Some(virtual_sink);
        streamer.active_capture_backend = CaptureBackendKind::WindowsVirtualWasapi;
        Ok(CaptureBackendKind::WindowsVirtualWasapi)
    } else {
        if let Some(ref saved) = streamer.platform.saved_windows_output_name.take() {
            let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
        } else {
            let _ = crate::driver::windows::rescue_stranded_virtual_output();
        }
        if let Ok(mut g) = OUTPUT_BEFORE_LOOPBACK.lock() {
            *g = None;
        }
        Err(format!(
            "Could not attach WASAPI capture stream to '{}'. Ensure its recording endpoint (e.g. CABLE Output) is enabled in Windows Sound Settings.",
            virtual_sink
        ))
    }
}

pub(crate) fn deactivate_capture(streamer: &mut AudioStreamer) {
    let should_restore_os_output = streamer
        .is_running
        .load(std::sync::atomic::Ordering::SeqCst)
        || streamer.saved_physical_output_id.is_some()
        || streamer.platform.saved_windows_output_name.is_some()
        || streamer.platform.active_virtual_sink_name.is_some();
    if !should_restore_os_output {
        return;
    }
    streamer.platform.active_virtual_sink_name = None;
    if let Some(ref saved) = streamer.platform.saved_windows_output_name.take() {
        let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
    } else {
        let _ = crate::driver::windows::rescue_stranded_virtual_output();
    }
    if let Ok(mut g) = OUTPUT_BEFORE_LOOPBACK.lock() {
        *g = None;
    }
}

pub(crate) fn stop_platform_streams(_streamer: &mut AudioStreamer) {}

pub(crate) fn terminate_platform(streamer: &mut AudioStreamer) {
    streamer.platform.active_virtual_sink_name = None;
    if let Some(ref saved) = streamer.platform.saved_windows_output_name.take() {
        let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
    } else {
        let _ = crate::driver::windows::rescue_stranded_virtual_output();
    }
    if let Ok(mut g) = OUTPUT_BEFORE_LOOPBACK.lock() {
        *g = None;
    }
}

pub(crate) fn heal_routing_platform(streamer: &mut AudioStreamer) {
    if crate::driver::windows::is_headless_windows_ci() {
        return;
    }
    if streamer.is_input_capture_enabled() {
        if let Some(ref sink) = streamer.platform.active_virtual_sink_name {
            let _ = crate::driver::windows::set_default_playback_device_by_name(sink);
        }
    } else if let Some(ref saved) = streamer.platform.saved_windows_output_name {
        let _ = crate::driver::windows::set_default_playback_device_by_name(saved);
    } else {
        let _ = crate::driver::windows::rescue_stranded_virtual_output();
    }
}

pub(crate) fn poll_platform_health(_streamer: &mut AudioStreamer, _now_ms: u64) {}

pub(crate) fn sync_master_volume(_streamer: &AudioStreamer, _safe_vol: f32) {}

pub(crate) fn silence_audio_stderr() {}
