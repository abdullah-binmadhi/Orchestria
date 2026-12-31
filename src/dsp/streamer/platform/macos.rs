//! macOS CoreAudio and Zero-Dot POSIX Shared Memory backend for `AudioStreamer`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::DeviceTrait;
use cpal::{Device, StreamConfig};

use super::super::callback::open_cpal_output_stream;
use super::super::types::{CaptureBackendKind, SyncMode};
use super::super::AudioStreamer;
use crate::dsp::servo::{ServoControl, ServoWriter};
use crate::dsp::shm_capture::ShmCaptureHandle;

#[repr(C)]
#[allow(non_snake_case)]
struct AudioObjectPropertyAddress {
    mSelector: u32,
    mScope: u32,
    mElement: u32,
}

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

pub fn get_macos_default_output_id() -> Option<u32> {
    crate::driver::get_default_output_device_id()
}

pub fn get_macos_device_id_by_keyword(keyword: &str) -> Option<u32> {
    crate::driver::get_device_id_by_name(keyword)
}

pub fn set_macos_system_output_to_device_id(target_id: u32) -> Result<(), String> {
    crate::driver::set_default_output_device_id(target_id)?;
    unsafe {
        let addr_set = AudioObjectPropertyAddress {
            mSelector: 0x734f7574, // 'sOut' (System Alert Output)
            mScope: 0x676c6f62,    // 'glob'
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

pub fn set_macos_system_output_to_blackhole() -> Result<String, String> {
    let bh_id = get_macos_device_id_by_keyword("blackhole")
        .ok_or_else(|| "BlackHole 2ch device not found in CoreAudio".to_string())?;
    set_macos_system_output_to_device_id(bh_id)?;
    Ok("macOS Default Output set to BlackHole 2ch (Speakers Muted)".to_string())
}

pub fn set_macos_system_output_to_hardware() -> Result<String, String> {
    let hw_id = crate::driver::first_physical_output_device_id()
        .ok_or_else(|| "No hardware output device found in CoreAudio".to_string())?;
    set_macos_system_output_to_device_id(hw_id)?;
    crate::driver::auto_heal_device_volume_and_mute(hw_id);
    let name = crate::driver::get_device_name(hw_id).unwrap_or_else(|| format!("ID {}", hw_id));
    Ok(format!(
        "macOS Default Output restored to hardware ({})",
        name
    ))
}

/// Output device that was the system default before Orchestria routed system audio to its virtual device (0 = none).
static OUTPUT_BEFORE_LOOPBACK: AtomicU32 = AtomicU32::new(0);

fn remember_output_before_loopback(device_id: u32) {
    if let Some(name) = crate::driver::get_device_name(device_id) {
        if !crate::driver::is_virtual_audio_device_name(&name) {
            OUTPUT_BEFORE_LOOPBACK.store(device_id, Ordering::SeqCst);
        }
    }
}

/// Puts system output back on the real hardware device it had before virtual routing, if Orchestria changed it.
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

#[derive(Default)]
pub(crate) struct PlatformState {
    last_volume_poll_ms: u64,
}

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

pub(crate) fn augment_available_inputs(list: &mut Vec<String>) {
    if crate::driver::installed_driver_version()
        .map(|v| v >= crate::driver::bundle::EXPECTED_DRIVER_BUNDLE_VERSION)
        .unwrap_or(false)
        && crate::driver::get_device_id_by_name("Orchestria Audio").is_some()
    {
        list.insert(0, "Orchestria Audio (Zero-Dot SHM v2)".to_string());
    }
}

pub(crate) fn preferred_platform_outputs() -> Option<Vec<String>> {
    None
}

pub(crate) fn physical_output_device_id(streamer: &AudioStreamer) -> Option<u32> {
    let out_name = streamer.active_output_name();
    if !crate::driver::is_virtual_audio_device_name(&out_name) {
        if let Some(id) = crate::driver::get_device_id_by_name(&out_name) {
            return Some(id);
        }
    }
    crate::driver::first_physical_output_device_id()
}

pub(crate) fn live_os_default_output_name() -> Option<String> {
    let id = get_macos_default_output_id()?;
    let name = crate::driver::get_device_name(id)?;
    if name.trim().is_empty() {
        None
    } else {
        Some(name)
    }
}

pub(crate) fn resolved_output_name(_streamer: &AudioStreamer) -> Option<String> {
    None
}

pub(crate) fn before_start() {}

pub(crate) fn prepare_output_device(streamer: &AudioStreamer, out_dev: &Device) {
    let init_vol = if streamer.is_input_capture_enabled() {
        get_macos_device_id_by_keyword("orchestria")
            .and_then(crate::driver::get_device_volume)
            .unwrap_or_else(|| {
                f32::from_bits(streamer.system_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
            })
    } else {
        streamer
            .physical_output_device_id()
            .and_then(crate::driver::get_device_volume)
            .unwrap_or_else(|| {
                f32::from_bits(streamer.system_volume_bits.load(Ordering::Relaxed)).clamp(0.0, 1.0)
            })
    };
    streamer
        .system_volume_bits
        .store(init_vol.to_bits(), Ordering::Relaxed);

    if let Ok(dev_name) = out_dev.name() {
        if let Some(id) = crate::driver::get_device_id_by_name(&dev_name) {
            let _ = crate::driver::unmute_device(id);
            let _ = crate::driver::set_device_volume(id, init_vol);
        }
    }
}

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

pub(crate) fn after_start_without_capture() {
    restore_system_output();
}

pub(crate) fn has_active_platform_capture(_streamer: &AudioStreamer) -> bool {
    false
}

pub(crate) fn activate_capture(
    streamer: &mut AudioStreamer,
    writer_arc: Arc<Mutex<ServoWriter>>,
    servo_ctrl: ServoControl,
) -> Result<CaptureBackendKind, String> {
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
                            streamer.saved_physical_output_id = Some(current_id);
                            remember_output_before_loopback(current_id);
                        }
                    }
                } else if streamer.saved_physical_output_id.is_none() {
                    streamer.saved_physical_output_id = streamer.physical_output_device_id();
                }
            }

            let out_rate = streamer.active_sample_rate() as u32;
            let _ = set_macos_system_output_to_device_id(target_id);
            let _ = crate::driver::unmute_device(target_id);
            let shm_handle = ShmCaptureHandle::start(
                writer_arc,
                servo_ctrl,
                out_rate,
                Arc::clone(&streamer.system_volume_bits),
                Arc::clone(&streamer.is_paused),
                Arc::clone(&streamer.captured_frames_total),
                true,
            )?;
            streamer.shm_capture = Some(shm_handle);
            streamer.active_capture_backend = CaptureBackendKind::MacOsShmV2;
            return Ok(CaptureBackendKind::MacOsShmV2);
        }
    }

    // Tier 2: Legacy CoreAudio loopback (BlackHole 2ch or un-upgraded v1 HAL).
    if let Some(in_stream) = streamer.build_input_stream_internal() {
        let loopback_id = orchestria_id.or_else(|| get_macos_device_id_by_keyword("blackhole"));
        if let Some(target_id) = loopback_id {
            if let Some(current_id) = get_macos_default_output_id() {
                if current_id != target_id {
                    if let Some(name) = crate::driver::get_device_name(current_id) {
                        if !crate::driver::is_virtual_audio_device_name(&name) {
                            streamer.saved_physical_output_id = Some(current_id);
                            remember_output_before_loopback(current_id);
                        }
                    }
                } else if streamer.saved_physical_output_id.is_none() {
                    streamer.saved_physical_output_id = streamer.physical_output_device_id();
                }
            }
            let _ = set_macos_system_output_to_device_id(target_id);
        }
        streamer.input_stream = Some(in_stream);
        streamer.active_capture_backend = CaptureBackendKind::LegacyCoreAudioLoopback;
        return Ok(CaptureBackendKind::LegacyCoreAudioLoopback);
    }

    Err("No Orchestria Audio driver or loopback device installed (run :setup or F12).".to_string())
}

pub(crate) fn deactivate_capture(streamer: &mut AudioStreamer) {
    let should_restore_os_output = streamer.is_running.load(Ordering::SeqCst)
        || streamer.saved_physical_output_id.is_some()
        || get_macos_default_output_id()
            .and_then(crate::driver::get_device_name)
            .map(|n| crate::driver::is_virtual_audio_device_name(&n))
            .unwrap_or(false);
    if !should_restore_os_output {
        return;
    }

    let target_hw = streamer
        .saved_physical_output_id
        .take()
        .filter(|&id| {
            crate::driver::get_device_name(id)
                .map(|n| !crate::driver::is_virtual_audio_device_name(&n))
                .unwrap_or(false)
        })
        .or_else(|| streamer.physical_output_device_id())
        .or_else(crate::driver::first_physical_output_device_id);

    if let Some(hw_id) = target_hw {
        let _ = set_macos_system_output_to_device_id(hw_id);
        crate::driver::auto_heal_device_volume_and_mute(hw_id);
    } else {
        let _ = set_macos_system_output_to_hardware();
    }
    OUTPUT_BEFORE_LOOPBACK.store(0, Ordering::SeqCst);
}

pub(crate) fn stop_platform_streams(_streamer: &mut AudioStreamer) {}

pub(crate) fn terminate_platform(streamer: &mut AudioStreamer) {
    if let Some(saved_id) = streamer.saved_physical_output_id.take() {
        if let Some(name) = crate::driver::get_device_name(saved_id) {
            if !crate::driver::is_virtual_audio_device_name(&name) {
                let _ = set_macos_system_output_to_device_id(saved_id);
            }
        }
    }
    restore_system_output();
}

pub(crate) fn heal_routing_platform(streamer: &mut AudioStreamer) {
    if streamer.is_input_capture_enabled() {
        if let Some(loopback_id) = get_macos_device_id_by_keyword("orchestria")
            .or_else(|| get_macos_device_id_by_keyword("blackhole"))
        {
            let _ = set_macos_system_output_to_device_id(loopback_id);
        }
    } else if let Some(hw_id) = streamer
        .saved_physical_output_id
        .or_else(|| streamer.physical_output_device_id())
        .or_else(crate::driver::first_physical_output_device_id)
    {
        let _ = set_macos_system_output_to_device_id(hw_id);
    }

    let out_name = streamer.active_output_name();
    if let Some(id) = crate::driver::get_device_id_by_name(&out_name) {
        crate::driver::auto_heal_device_volume_and_mute(id);
    }
    if let Some(phys_id) = crate::driver::first_physical_output_device_id() {
        crate::driver::auto_heal_device_volume_and_mute(phys_id);
    }
}

pub(crate) fn poll_platform_health(streamer: &mut AudioStreamer, now_ms: u64) {
    if now_ms.saturating_sub(streamer.platform.last_volume_poll_ms) >= 250 {
        streamer.platform.last_volume_poll_ms = now_ms;
        let target_id = if streamer.is_input_capture_enabled() {
            get_macos_device_id_by_keyword("orchestria")
                .or_else(|| get_macos_device_id_by_keyword("blackhole"))
                .or_else(get_macos_default_output_id)
        } else {
            streamer
                .physical_output_device_id()
                .or_else(get_macos_default_output_id)
        };
        if let Some(id) = target_id {
            if let Some(vol) = crate::driver::get_device_volume(id) {
                streamer
                    .system_volume_bits
                    .store(vol.to_bits(), Ordering::Relaxed);
                if streamer.is_input_capture_enabled() {
                    if let Some(phys_id) = streamer.physical_output_device_id() {
                        if phys_id != id {
                            let current_phys =
                                crate::driver::get_device_volume(phys_id).unwrap_or(-1.0);
                            if (current_phys - vol).abs() > 0.005 {
                                let _ = crate::driver::set_device_volume(phys_id, vol);
                            }
                        }
                    }
                }
            }
        }
    }
}

pub(crate) fn sync_master_volume(streamer: &AudioStreamer, safe_vol: f32) {
    let loopback_id = get_macos_device_id_by_keyword("orchestria")
        .or_else(|| get_macos_device_id_by_keyword("blackhole"))
        .or_else(get_macos_default_output_id);
    if let Some(id) = loopback_id {
        let _ = crate::driver::set_device_volume(id, safe_vol);
    }
    if let Some(phys_id) = streamer.physical_output_device_id() {
        let _ = crate::driver::set_device_volume(phys_id, safe_vol);
    }
}

pub(crate) fn silence_audio_stderr() {}
