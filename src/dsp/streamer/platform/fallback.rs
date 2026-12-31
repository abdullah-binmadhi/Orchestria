//! Fallback audio backend for unsupported operating systems.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use cpal::{Device, StreamConfig};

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

pub fn restore_system_output() {}

#[derive(Default)]
pub(crate) struct PlatformState;

pub(crate) fn is_headless_ci() -> bool {
    false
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
    None
}

pub(crate) fn resolved_output_name(_streamer: &AudioStreamer) -> Option<String> {
    None
}

pub(crate) fn before_start() {}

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
    _streamer: &mut AudioStreamer,
    writer_arc: Arc<Mutex<ServoWriter>>,
    servo_ctrl: ServoControl,
) -> Result<CaptureBackendKind, String> {
    let _ = (writer_arc, servo_ctrl);
    Err("System-wide capture not supported on this OS".to_string())
}

pub(crate) fn deactivate_capture(_streamer: &mut AudioStreamer) {}

pub(crate) fn stop_platform_streams(_streamer: &mut AudioStreamer) {}

pub(crate) fn terminate_platform(_streamer: &mut AudioStreamer) {}

pub(crate) fn heal_routing_platform(_streamer: &mut AudioStreamer) {}

pub(crate) fn poll_platform_health(_streamer: &mut AudioStreamer, _now_ms: u64) {}

pub(crate) fn sync_master_volume(_streamer: &AudioStreamer, _safe_vol: f32) {}

pub(crate) fn silence_audio_stderr() {}
