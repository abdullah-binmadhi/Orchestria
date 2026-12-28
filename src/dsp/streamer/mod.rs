//! Cross-Platform Low-Latency Audio Streamer in pure Rust.
//!
//! Bridges desktop audio into Orchestria's 64-bit DSP pipeline and physical DAC:
//! - macOS HAL v2: Zero-Dot POSIX Shared Memory (`/orchestria_audio_shm`, zero CoreAudio input streams).
//! - Windows: Isolated virtual audio endpoint + WASAPI capture & playback (zero echo).
//! - Linux: User-space PipeWire/PulseAudio null-sink (`Orchestria_Audio.monitor`, zero echo, zero sudo).

pub mod callback;
mod health;
mod platform;
mod types;

#[cfg(test)]
mod tests;

pub use platform::{
    get_macos_default_output_id, get_macos_device_id_by_keyword, restore_system_output,
    set_macos_system_output_to_blackhole, set_macos_system_output_to_device_id,
    set_macos_system_output_to_hardware,
};
pub use types::{
    is_external_usb_dac_name, AudioEngineType, AudioHealthState, AudioSourcePriority,
    CaptureBackendKind, IpcListenerStatus, NegotiatedFormat, SyncMode, TestToneMode,
};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{Device, Stream, StreamConfig};

use super::analysis_worker::AnalysisWorker;
use super::callback_metrics::{create_snapshot_channel, CallbackMetrics, SnapshotReader};
use super::servo::{create_servo_ring_buffer, ServoControl, ServoWriter};
use super::shm_capture::ShmCaptureHandle;
use super::{
    create_param_slot_channel, AudioPipeline, DiagnosticSnapshot, ParamSlotProducer,
    TelemetrySnapshot,
};
use types::{now_epoch_ms, score_output_device_name};

pub struct AudioStreamer {
    pub sync_mode: SyncMode,
    pub engine_type: AudioEngineType,
    pub is_running: Arc<AtomicBool>,
    pub want_running: Arc<AtomicBool>,
    pub is_paused: Arc<AtomicBool>,
    pub test_tone_active: Arc<AtomicBool>,
    pub test_tone_mode: Arc<AtomicU8>,
    pub needs_rebuild: Arc<AtomicBool>,
    pub last_callback_epoch_ms: Arc<AtomicU64>,
    pub dsp_load_per_mille: Arc<AtomicU32>,
    pub active_hw_buffer_frames: Arc<AtomicUsize>,
    pub captured_frames_total: Arc<AtomicU64>,
    pub rendered_frames_total: Arc<AtomicU64>,
    pub system_volume_bits: Arc<AtomicU32>,
    pub pipeline: Arc<Mutex<AudioPipeline>>,
    pub player: Arc<super::player::TrackPlayer>,
    pub selected_input_name: Option<String>,
    pub selected_output_name: Option<String>,
    pub user_pinned_output: bool,
    known_output_devices: Vec<String>,
    last_hotplug_probe_ms: u64,
    last_retry_ms: u64,
    retry_backoff_ms: u64,
    pub saved_physical_output_id: Option<u32>,
    pub ipc_server: Option<Arc<super::transport::IpcAudioServer>>,
    pub ipc_listener_status: IpcListenerStatus,
    pub negotiated_format: NegotiatedFormat,
    pub input_capture_enabled: Arc<AtomicBool>,
    pub chip_profile: Arc<Mutex<super::hardware_detect::HardwareChipProfile>>,
    pub(super) input_stream: Option<Stream>,
    pub(super) output_stream: Option<Stream>,
    servo_control: Option<ServoControl>,
    writer_handle: Option<Arc<Mutex<ServoWriter>>>,
    param_tx: Mutex<Option<ParamSlotProducer>>,
    param_sync_dirty: AtomicBool,
    telemetry_reader: SnapshotReader<TelemetrySnapshot>,
    callback_metrics: Arc<CallbackMetrics>,
    analysis_worker: Option<AnalysisWorker>,
    health_state: AudioHealthState,
    pending_health_notice: Option<String>,
    started_at_epoch_ms: u64,
    fast_boot_retries: u8,
    last_underrun_sample: (u64, u64),
    recent_underrun_buckets: [(u64, u64); 5],
    recent_underrun_cursor: usize,
    recent_underruns_10s: u64,
    last_overflow_sample: (u64, u64),
    recent_overflows_4s: u64,
    last_streamed_frames_sample: u64,
    pub(super) shm_capture: Option<ShmCaptureHandle>,
    pub(super) active_capture_backend: CaptureBackendKind,
    pub(super) platform: platform::PlatformState,
}

pub fn silence_platform_audio_stderr() {
    platform::silence_audio_stderr();
}

impl AudioStreamer {
    pub fn new(mut pipeline: AudioPipeline) -> Self {
        platform::silence_audio_stderr();
        let sr = pipeline.sample_rate;
        let saved_flavor = crate::dsp::volume_storage::load_dac_flavor_setting();
        pipeline.set_dac_flavor(saved_flavor);
        let initial_outputs = Self::available_output_names();
        let default_output = initial_outputs.first().cloned();
        let initial_chip =
            super::hardware_detect::HardwareChipProfile::detect(default_output.as_deref());
        let now_ms = now_epoch_ms();
        Self {
            sync_mode: crate::dsp::volume_storage::load_sync_mode_setting(),
            engine_type: AudioEngineType::PureRustIpc,
            is_running: Arc::new(AtomicBool::new(false)),
            want_running: Arc::new(AtomicBool::new(false)),
            is_paused: Arc::new(AtomicBool::new(false)),
            test_tone_active: Arc::new(AtomicBool::new(false)),
            test_tone_mode: Arc::new(AtomicU8::new(TestToneMode::AcousticHarmonics.to_u8())),
            needs_rebuild: Arc::new(AtomicBool::new(false)),
            last_callback_epoch_ms: Arc::new(AtomicU64::new(0)),
            dsp_load_per_mille: Arc::new(AtomicU32::new(0)),
            active_hw_buffer_frames: Arc::new(AtomicUsize::new(512)),
            captured_frames_total: Arc::new(AtomicU64::new(0)),
            rendered_frames_total: Arc::new(AtomicU64::new(0)),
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
            last_retry_ms: 0,
            retry_backoff_ms: 2000,
            saved_physical_output_id: None,
            ipc_server: None,
            ipc_listener_status: IpcListenerStatus::Stopped,
            negotiated_format: NegotiatedFormat::default(),
            input_capture_enabled: Arc::new(AtomicBool::new(false)),
            chip_profile: Arc::new(Mutex::new(initial_chip)),
            input_stream: None,
            output_stream: None,
            servo_control: None,
            writer_handle: None,
            param_tx: Mutex::new(None),
            param_sync_dirty: AtomicBool::new(false),
            telemetry_reader: create_snapshot_channel(TelemetrySnapshot::default()).1,
            callback_metrics: Arc::new(CallbackMetrics::new()),
            analysis_worker: None,
            health_state: AudioHealthState::Connecting,
            pending_health_notice: None,
            started_at_epoch_ms: 0,
            fast_boot_retries: 0,
            last_underrun_sample: (0, 0),
            recent_underrun_buckets: [(0, 0); 5],
            recent_underrun_cursor: 0,
            recent_underruns_10s: 0,
            last_overflow_sample: (0, 0),
            recent_overflows_4s: 0,
            last_streamed_frames_sample: 0,
            shm_capture: None,
            active_capture_backend: CaptureBackendKind::None,
            platform: platform::PlatformState::default(),
        }
    }

    pub fn active_capture_backend(&self) -> CaptureBackendKind {
        self.active_capture_backend
    }

    #[cfg(test)]
    pub(crate) fn install_test_servo(&mut self, control: ServoControl) {
        self.servo_control = Some(control);
    }

    pub fn health_state(&self) -> AudioHealthState {
        self.health_state.clone()
    }

    pub fn take_health_notice(&mut self) -> Option<String> {
        self.pending_health_notice.take()
    }

    pub fn ipc_listener_status(&self) -> &IpcListenerStatus {
        &self.ipc_listener_status
    }

    pub fn negotiated_format(&self) -> NegotiatedFormat {
        self.negotiated_format
    }

    /// Prepares all biquad and enhancer filter coefficients OFF-THREAD on the control thread
    /// and publishes them via a preallocated slot into the lock-free `rtrb` parameter ring,
    /// reclaiming any retired slots returned by the audio thread.
    pub fn publish_pipeline_params(&self) {
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            if let Some(tx) = tx_guard.as_mut() {
                tx.reclaim();
                let gen = tx.next_generation();
                let bank = match self.pipeline.lock() {
                    Ok(pipe) => pipe.prepare_param_bank(gen),
                    Err(_) => {
                        self.param_sync_dirty.store(true, Ordering::Release);
                        return;
                    }
                };
                if tx.publish(bank).is_err() {
                    self.param_sync_dirty.store(true, Ordering::Release);
                } else {
                    self.param_sync_dirty.store(false, Ordering::Release);
                }
            }
        } else {
            self.param_sync_dirty.store(true, Ordering::Release);
        }
    }

    /// Reclaims retired parameter slots and retired `TrackPlayer` PCM buffers on the control thread.
    pub fn reclaim_retired_resources(&self) {
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            if let Some(tx) = tx_guard.as_mut() {
                tx.reclaim();
            }
        }
        self.player.reclaim_retired();
    }

    /// Returns the latest non-blocking meter snapshot published by the audio thread,
    /// enriched with the off-thread visualization worker's calibrated 32-band spectrum.
    pub fn telemetry_snapshot(&self) -> TelemetrySnapshot {
        self.diagnostic_snapshot().audio
    }

    /// Returns the unified, timestamped diagnostic snapshot for all UI views.
    pub fn diagnostic_snapshot(&self) -> DiagnosticSnapshot {
        let mut audio = self.telemetry_reader.load();
        let mut thd_n_percent = None;
        let mut thd_n_db = None;
        let mut thd_n_stimulus_active = false;
        let mut analysis_dropped_blocks = 0u64;

        if let Some(ref worker) = self.analysis_worker {
            let a_snap = worker.snapshot();
            analysis_dropped_blocks = worker.dropped_blocks();
            if a_snap.fft_frames_analyzed > 0 && !audio.is_idle_silent {
                audio.calibrated_spectrum_32 = a_snap.calibrated_spectrum_32;
                audio.spectrum_32 = a_snap.spectrum_32;
            }
            thd_n_percent = a_snap.thd_n_percent;
            thd_n_db = a_snap.thd_n_db;
            thd_n_stimulus_active = a_snap.thd_n_stimulus_active;
        }

        let (servo_avail, servo_target, servo_cap, drift_ppm, acct, servo_active) =
            if let Some(ref ctrl) = self.servo_control {
                let (a, t, d) = ctrl.pll_telemetry();
                (
                    a,
                    t,
                    ctrl.capacity_frames(),
                    d,
                    ctrl.frame_accounting(),
                    true,
                )
            } else {
                (
                    0,
                    self.sync_mode.target_frames(),
                    0,
                    0.0,
                    super::servo::FrameAccountingSnapshot {
                        rendered_frames: self.rendered_frames_total.load(Ordering::Relaxed),
                        ..Default::default()
                    },
                    false,
                )
            };

        let ipc_telem = self
            .ipc_server
            .as_ref()
            .map(|s| s.telemetry())
            .unwrap_or_default();
        let cb_snap = self.callback_metrics.snapshot();
        let latency = self.latency_breakdown();

        DiagnosticSnapshot {
            audio,
            thd_n_percent,
            thd_n_db,
            thd_n_stimulus_active,
            servo_available_frames: servo_avail,
            servo_target_frames: servo_target,
            servo_capacity_frames: servo_cap,
            drift_ppm,
            servo_active,
            frames_requested: acct.requested_frames,
            frames_accepted: acct.accepted_frames,
            frames_dropped: acct.dropped_frames,
            frames_rendered: self
                .rendered_frames_total
                .load(Ordering::Relaxed)
                .max(acct.rendered_frames),
            ring_overflow_events: acct.overflow_events,
            ring_underrun_events: acct.underrun_events,
            player_starvation_events: self.player.starvation_events(),
            analysis_dropped_blocks,
            ipc_listener_ok: self.ipc_listener_status.is_ok(),
            ipc_active_clients: ipc_telem.active_clients,
            ipc_sequence_gaps: ipc_telem.sequence_gaps,
            ipc_rejected_packets: ipc_telem.rejected_packets,
            callback: cb_snap,
            latency,
            timestamp_epoch_ms: audio.timestamp_epoch_ms,
        }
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
        if platform::is_headless_ci() {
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
        platform::augment_available_inputs(&mut list);
        list.push("Pure Rust IPC Transport (/tmp/orchestria_audio.sock)".to_string());
        list.sort_by_key(|name| {
            let n = name.to_lowercase();
            if n.contains("orchestria") {
                0
            } else if n.contains("blackhole")
                || n.contains("vb-audio")
                || n.contains("cable")
                || n.contains("voicemeeter")
            {
                1
            } else {
                2
            }
        });
        list
    }

    pub fn available_output_names() -> Vec<String> {
        if platform::is_headless_ci() {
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
            let low = name.trim().to_ascii_lowercase();
            let is_generic = low == "pipewire" || low == "default" || low == "pulse";
            if !is_generic {
                let live = Self::available_output_names();
                if live.is_empty() || live.iter().any(|n| n == name) {
                    return name.clone();
                }
            }
        }
        if let Some(resolved) = platform::resolved_output_name(self) {
            return resolved;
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
        if platform::is_headless_ci() {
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
                if self.is_running.load(Ordering::SeqCst)
                    || self.want_running.load(Ordering::SeqCst)
                {
                    let _ = self.restart();
                }
                return (target, true);
            }
        }

        (current, false)
    }

    pub fn physical_output_device_id(&self) -> Option<u32> {
        platform::physical_output_device_id(self)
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
        if platform::is_headless_ci() {
            return (None, None);
        }

        let host = cpal::default_host();
        let mut in_dev = None;
        let mut out_dev = None;

        // 1. Resolve virtual capture device (microphones strictly forbidden)
        let in_devs: Vec<Device> = host
            .input_devices()
            .map(|iter| iter.collect())
            .unwrap_or_default();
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
                    if (n.contains("blackhole")
                        || n.contains("vb-audio")
                        || n.contains("cable")
                        || n.contains("voicemeeter")
                        || n.contains(".monitor"))
                        && !n.contains("mic")
                    {
                        in_dev = Some(dev.clone());
                        break;
                    }
                }
            }
        }

        // 2. Resolve physical output playback device (NEVER select a virtual loopback as physical output)
        let out_devs: Vec<Device> = host
            .output_devices()
            .map(|iter| iter.collect())
            .unwrap_or_default();
        if let Some(ref target) = self.selected_output_name {
            out_dev = out_devs
                .iter()
                .find(|d| {
                    d.name()
                        .map(|n| {
                            n == target.as_str() && !crate::driver::is_virtual_audio_device_name(&n)
                        })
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
        let keep_wanted =
            self.want_running.load(Ordering::SeqCst) || self.is_running.load(Ordering::SeqCst);
        self.stop_internal();
        if keep_wanted {
            self.want_running.store(true, Ordering::SeqCst);
        }
        self.start()
    }

    pub fn toggle_test_tone(&self) -> bool {
        let current = self.test_tone_active.load(Ordering::SeqCst);
        let next = !current;
        self.test_tone_active.store(next, Ordering::SeqCst);
        next
    }

    pub fn cycle_test_tone_mode(&self) -> TestToneMode {
        let cur = TestToneMode::from_u8(self.test_tone_mode.load(Ordering::Relaxed));
        let next = cur.next();
        self.test_tone_mode.store(next.to_u8(), Ordering::Release);
        next
    }

    pub fn is_test_tone_active(&self) -> bool {
        self.test_tone_active.load(Ordering::SeqCst)
    }

    pub fn current_test_tone_mode(&self) -> TestToneMode {
        TestToneMode::from_u8(self.test_tone_mode.load(Ordering::Relaxed))
    }

    pub fn toggle_pause(&self) -> bool {
        let next = !self.is_paused.load(Ordering::SeqCst);
        self.is_paused.store(next, Ordering::SeqCst);
        if next {
            self.player.pause();
        } else {
            self.player.play();
            // Seed with current time on resume so poll_health grants a fresh startup grace
            // window instead of treating last_cb == 0 as a never-started stall.
            self.last_callback_epoch_ms
                .store(now_epoch_ms(), Ordering::SeqCst);
        }
        next
    }

    pub fn is_paused(&self) -> bool {
        self.is_paused.load(Ordering::SeqCst)
    }

    pub fn is_input_capture_enabled(&self) -> bool {
        self.input_capture_enabled.load(Ordering::SeqCst)
    }

    pub(super) fn activate_system_capture_streams(&mut self) -> Result<CaptureBackendKind, String> {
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
        if self.input_stream.is_some() || platform::has_active_platform_capture(self) {
            return Ok(self.active_capture_backend);
        }

        let Some(writer_arc) = self.writer_handle.as_ref().cloned() else {
            return Err("Audio servo writer not initialized".to_string());
        };
        let Some(servo_ctrl) = self.servo_control.as_ref().cloned() else {
            return Err("Audio servo control not initialized".to_string());
        };

        platform::activate_capture(self, writer_arc, servo_ctrl)
    }

    fn deactivate_system_capture_streams(&mut self) {
        if let Some(mut shm) = self.shm_capture.take() {
            shm.stop();
        }
        if let Some(s) = self.input_stream.take() {
            let _ = s.pause();
            drop(s);
        }
        self.active_capture_backend = CaptureBackendKind::None;
        platform::deactivate_capture(self);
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
                    (false, format!("System-Wide EQ: [OFF] ({})", reason))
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

    /// Queries the live OS Default Audio Output name dynamically across macOS, Linux, and Windows.
    pub fn live_os_default_output_name(&self) -> String {
        if let Some(name) = platform::live_os_default_output_name() {
            return name;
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
        self.system_volume_bits
            .store(safe_vol.to_bits(), Ordering::Relaxed);
        platform::sync_master_volume(self, safe_vol);
    }

    /// Start native real-time audio output stream and (only if `input_capture_enabled`) system capture.
    pub fn start(&mut self) -> Result<(), String> {
        if self.is_running.load(Ordering::SeqCst) {
            self.want_running.store(true, Ordering::SeqCst);
            return Ok(());
        }
        self.want_running.store(true, Ordering::SeqCst);

        platform::before_start();

        let (_in_dev, out_dev) = self.find_devices();
        let out_dev = out_dev.ok_or_else(|| "No output playback device found".to_string())?;

        platform::prepare_output_device(self, &out_dev);

        if let Ok(dev_name) = out_dev.name() {
            let detected = super::hardware_detect::HardwareChipProfile::detect(Some(&dev_name));
            self.update_chip_profile(detected);
        }

        let dev_name_lower = out_dev
            .name()
            .map(|n| n.trim().to_lowercase())
            .unwrap_or_default();
        let is_linux_pipewire = cfg!(target_os = "linux")
            && (dev_name_lower == "pipewire"
                || dev_name_lower == "default"
                || dev_name_lower == "pulse");

        let sample_rate = if is_linux_pipewire {
            let supports_48k = out_dev
                .supported_output_configs()
                .map(|mut it| {
                    it.any(|r| r.min_sample_rate().0 <= 48000 && r.max_sample_rate().0 >= 48000)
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

        let mut audio_pipe = if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.set_sample_rate(sample_rate as f32);
            pipe.clone()
        } else {
            AudioPipeline::new(sample_rate as f32)
        };
        // Offload 2,048-point visualization FFT off the real-time audio callback to AnalysisWorker.
        audio_pipe.telemetry.defer_spectrum_fft = true;
        let initial_bank = audio_pipe.prepare_param_bank(0);

        // Keep the in-memory TrackPlayer locked to the active hardware DAC sample rate
        // so song playback speed, duration, and waveform timeline match wall-clock time 1:1.
        self.player.set_target_sample_rate(sample_rate);

        let effective_target = self
            .sync_mode
            .target_frames()
            .max(platform::min_safe_target_frames());
        let (writer, mut reader) = create_servo_ring_buffer(32768, effective_target);
        let initial_resampler = if self.is_game_mode_enabled() {
            crate::dsp::servo::ResamplingMode::FastHermite
        } else {
            self.sync_mode.recommended_resampler()
        };
        let servo_ctrl = reader.control();
        let initial_max_auto = if self.is_game_mode_enabled() {
            512.max(effective_target)
        } else {
            2048
        };
        let start_now = now_epoch_ms();
        servo_ctrl.set_user_target_frames(effective_target, initial_max_auto, start_now);
        servo_ctrl.start_grace_window(start_now, 3_500);
        reader.set_resampling_mode(initial_resampler);
        self.servo_control = Some(servo_ctrl.clone());

        let (param_tx, param_rx) = create_param_slot_channel(32, initial_bank);
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            *tx_guard = Some(param_tx);
        }

        if let Some(mut old_worker) = self.analysis_worker.take() {
            old_worker.stop();
        }
        let (analysis_worker, analysis_tx) = AnalysisWorker::spawn(sample_rate, 64);
        self.analysis_worker = Some(analysis_worker);
        self.callback_metrics.reset();

        if let Some(old_ipc) = self.ipc_server.take() {
            old_ipc.stop();
        }
        let ipc = Arc::new(super::transport::IpcAudioServer::new_with_config(
            writer,
            sample_rate,
            super::transport::IpcSampleRatePolicy::ConvertToTarget,
        ));
        let writer_arc = ipc.writer();
        self.writer_handle = Some(writer_arc);
        match ipc.start() {
            Ok(()) => {
                self.ipc_listener_status = IpcListenerStatus::Running;
            }
            Err(err) => {
                let reason = ipc
                    .last_start_error()
                    .unwrap_or_else(|| format!("IPC listener failed to bind: {}", err));
                self.ipc_listener_status = IpcListenerStatus::Failed(reason.clone());
                self.pending_health_notice = Some(format!(
                    "Local playback is ready, but external IPC listener failed to start ({})",
                    reason
                ));
            }
        }
        self.ipc_server = Some(ipc);

        let out_name = out_dev.name().unwrap_or_default();
        let out_is_external_dac = is_external_usb_dac_name(&out_name);
        let callback_sr = sample_rate.max(8000) as f64;
        let needs_rebuild_out = Arc::clone(&self.needs_rebuild);

        let (telemetry_tx, telemetry_rx) = create_snapshot_channel(TelemetrySnapshot::default());
        let factory = callback::OutputCallbackFactory {
            reader_handoff: Arc::new(Mutex::new(Some(reader))),
            pipe_handoff: Arc::new(Mutex::new(Some(audio_pipe))),
            param_rx_handoff: Arc::new(Mutex::new(Some(param_rx))),
            analysis_tx_handoff: Arc::new(Mutex::new(Some(analysis_tx))),
            servo_control: Some(servo_ctrl),
            telemetry_tx_handoff: Arc::new(Mutex::new(Some(telemetry_tx))),
            callback_metrics: Arc::clone(&self.callback_metrics),
            test_active: Arc::clone(&self.test_tone_active),
            test_mode_atomic: Arc::clone(&self.test_tone_mode),
            is_paused_out: Arc::clone(&self.is_paused),
            player_arc: Arc::clone(&self.player),
            last_cb_arc: Arc::clone(&self.last_callback_epoch_ms),
            dsp_load_arc: Arc::clone(&self.dsp_load_per_mille),
            hw_buf_arc: Arc::clone(&self.active_hw_buffer_frames),
            rendered_frames_arc: Arc::clone(&self.rendered_frames_total),
            sys_vol_arc: Arc::clone(&self.system_volume_bits),
            out_is_external_dac,
            callback_sr,
            promote_rt_thread: !cfg!(test),
        };
        let make_pcm_cb = move || factory.build_cb();

        platform::open_output_stream(
            self,
            out_dev,
            &mut config,
            sample_rate,
            is_linux_pipewire,
            requested_hw_frames,
            needs_rebuild_out,
            make_pcm_cb,
        )?;
        self.telemetry_reader = telemetry_rx;

        self.negotiated_format = NegotiatedFormat {
            output_sample_rate: sample_rate,
            input_sample_rate: sample_rate,
            channels,
            requested_buffer_frames: requested_hw_frames,
            active_buffer_frames: self.active_hw_buffer_frames.load(Ordering::Relaxed),
            fell_back_to_default_buffer: requested_hw_frames.is_some()
                && matches!(config.buffer_size, cpal::BufferSize::Default),
        };

        self.is_running.store(true, Ordering::SeqCst);
        self.started_at_epoch_ms = now_epoch_ms();
        self.reset_underrun_window();
        self.health_state = AudioHealthState::Connecting;

        // Strictly honor `input_capture_enabled`: ONLY switch OS default output & capture when armed.
        if self.is_input_capture_enabled() {
            self.engine_type = AudioEngineType::PureRustIpc;
            if let Err(reason) = self.activate_system_capture_streams() {
                self.input_capture_enabled.store(false, Ordering::SeqCst);
                self.engine_type = AudioEngineType::DirectHardware;
                self.deactivate_system_capture_streams();
                self.health_state = AudioHealthState::AppOnlyFallback(reason);
            } else if let Some(ctrl) = &self.servo_control {
                // Start the 3.5s grace window AFTER capture streams finish attaching
                // so startup prefill / PipeWire routing never counts as user-facing hiccups.
                ctrl.start_grace_window(now_epoch_ms(), 3_500);
                self.reset_underrun_window();
            }
        } else {
            self.engine_type = AudioEngineType::DirectHardware;
            self.active_capture_backend = CaptureBackendKind::None;
            // Ensure macOS isn't left stranded on an unread virtual device from an earlier session.
            platform::after_start_without_capture();
        }

        Ok(())
    }

    pub fn stop(&mut self) {
        self.want_running.store(false, Ordering::SeqCst);
        let _ = self.player.cancel_decode();
        self.stop_internal();
    }

    fn stop_internal(&mut self) {
        self.is_running.store(false, Ordering::SeqCst);
        if let Some(mut shm) = self.shm_capture.take() {
            shm.stop();
        }
        if let Some(ipc) = self.ipc_server.take() {
            ipc.stop();
        }
        self.ipc_listener_status = IpcListenerStatus::Stopped;
        if let Some(mut worker) = self.analysis_worker.take() {
            worker.stop();
        }
        platform::stop_platform_streams(self);
        if let Some(s) = self.output_stream.take() {
            let _ = s.pause();
        }
        if let Some(s) = self.input_stream.take() {
            let _ = s.pause();
        }
        if let Some(ctrl) = self.servo_control.take() {
            ctrl.shutdown_resampler_worker();
        }
        self.active_capture_backend = CaptureBackendKind::None;
        self.writer_handle = None;
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            *tx_guard = None;
        }
        self.started_at_epoch_ms = 0;
    }

    /// Full termination on application exit: stops audio streams and restores OS default output cleanly.
    pub fn terminate(&mut self) {
        self.stop();
        platform::terminate_platform(self);
    }
}

impl Drop for AudioStreamer {
    fn drop(&mut self) {
        self.terminate();
    }
}
