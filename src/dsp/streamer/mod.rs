//! Cross-Platform Low-Latency Audio Streamer in pure Rust.
//!
//! Bridges desktop audio into Orchestria's 64-bit DSP pipeline and physical DAC:
//! - macOS HAL v2: Zero-Dot POSIX Shared Memory (`/orchestria_audio_shm`, zero CoreAudio input streams).
//! - Windows: Isolated virtual audio endpoint + WASAPI capture & playback (zero echo).
//! - Linux: User-space PipeWire/PulseAudio null-sink (`Orchestria_Audio.monitor`, zero echo, zero sudo).

pub mod buffering;
pub mod callback;
mod capture;
mod devices;
mod health;
mod platform;
pub mod recovery;
pub mod snapshot;
mod types;

#[cfg(test)]
mod tests;

pub use buffering::{
    BufferingMode, BufferingPolicy, BufferingPreference, ResolvedTarget, RouteConstraints,
};
pub use platform::{
    get_macos_default_output_id, get_macos_device_id_by_keyword, restore_system_output,
    set_macos_system_output_to_blackhole, set_macos_system_output_to_device_id,
    set_macos_system_output_to_hardware,
};
pub use recovery::{
    CaptureStatus, DiagnosticEvent, EnginePhase, ErrorStage, RecoveryConfig, StageError,
};
pub use snapshot::EngineSnapshot;
pub use types::{
    is_external_usb_dac_name, monotonic_ms, AudioEngineType, AudioHealthState, AudioSourcePriority,
    CallbackLiveness, CaptureBackendKind, IpcListenerStatus, NegotiatedFormat, SyncMode,
    TestToneMode,
};

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{Stream, StreamConfig};

use super::analysis_worker::AnalysisWorker;
use super::buffering_storage::{load_buffering_policy, BufferingLoadSource};
use super::callback_metrics::{create_snapshot_channel, CallbackMetrics, SnapshotReader};
use super::servo::{create_servo_ring_buffer, ServoControl, ServoWriter};
use super::shm_capture::ShmCaptureHandle;
use super::{
    create_param_slot_channel, AudioPipeline, DiagnosticSnapshot, ParamSlotProducer,
    TelemetrySnapshot,
};

/// Transactional staging bundle built BEFORE replacing any live `AudioStreamer` state.
/// If stream open fails at any stage, `Drop` cleanly tears down the staged analysis worker
/// and resampler worker without touching the active route or leaking resources.
struct CandidateSession {
    committed: bool,
    generation: u64,
    sample_rate: u32,
    servo_ctrl: ServoControl,
    param_tx: Option<ParamSlotProducer>,
    analysis_worker: Option<AnalysisWorker>,
    ipc_server: Option<Arc<super::transport::IpcAudioServer>>,
    telemetry_rx: Option<SnapshotReader<TelemetrySnapshot>>,
    liveness: Arc<CallbackLiveness>,
}

impl Drop for CandidateSession {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(mut worker) = self.analysis_worker.take() {
                worker.stop();
            }
            if let Some(ipc) = self.ipc_server.take() {
                ipc.stop();
            }
            self.servo_ctrl.shutdown_resampler_worker();
        }
    }
}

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
    active_output_label: String,
    last_hotplug_probe_ms: u64,
    last_retry_ms: u64,
    last_capture_retry_mono_ms: u64,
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
    active_liveness: Option<Arc<CallbackLiveness>>,
    route_generation: u64,
    recovery: recovery::RecoveryStateMachine,
    buffering: buffering::AdaptiveBufferingController,
    buffering_load_source: BufferingLoadSource,
    buffering_storage_warning: Option<String>,
    probe_worker: snapshot::DeviceProbeWorker,
    last_probe_revision: u64,
    last_health_tick_mono_ms: u64,
    last_obs_underruns: u64,
    last_obs_overflows: u64,
    last_obs_deadline_misses: u64,
    health_state: AudioHealthState,
    pending_health_notice: Option<String>,
    started_at_epoch_ms: u64,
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
        let sr_u32 = sr.round().max(8000.0) as u32;
        let saved_flavor = crate::dsp::volume_storage::load_dac_flavor_setting();
        pipeline.set_dac_flavor(saved_flavor);
        let initial_outputs = Self::available_output_names();
        let default_output = initial_outputs.first().cloned();
        let initial_os_default = platform::live_os_default_output_name();
        let active_output_label = default_output
            .clone()
            .unwrap_or_else(|| "Default Output".to_string());
        let initial_chip =
            super::hardware_detect::HardwareChipProfile::detect(default_output.as_deref());
        let now_mono = monotonic_ms();

        let loaded_buffering = load_buffering_policy();
        let initial_sync_mode = loaded_buffering.policy.approx_sync_mode();
        let initial_constraints = RouteConstraints {
            input_sample_rate: sr_u32,
            output_sample_rate: sr_u32,
            platform_floor_frames: platform::min_safe_target_frames(),
            observed_hw_frames: 512,
            producer_block_frames: 256,
            ring_capacity_frames: 32_768,
            game_mode_active: pipeline.enhancer.game_mode,
        };
        let buffering_ctrl = buffering::AdaptiveBufferingController::new(
            loaded_buffering.policy,
            initial_constraints,
            active_output_label.clone(),
            now_mono,
        );
        let pending_notice = loaded_buffering.warning.clone();

        Self {
            sync_mode: initial_sync_mode,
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
            known_output_devices: initial_outputs.clone(),
            active_output_label,
            last_hotplug_probe_ms: now_mono,
            last_retry_ms: 0,
            last_capture_retry_mono_ms: 0,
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
            active_liveness: None,
            route_generation: 0,
            recovery: recovery::RecoveryStateMachine::default(),
            buffering: buffering_ctrl,
            buffering_load_source: loaded_buffering.source,
            buffering_storage_warning: loaded_buffering.warning,
            probe_worker: snapshot::DeviceProbeWorker::spawn(initial_outputs, initial_os_default),
            last_probe_revision: 1,
            last_health_tick_mono_ms: now_mono,
            last_obs_underruns: 0,
            last_obs_overflows: 0,
            last_obs_deadline_misses: 0,
            health_state: AudioHealthState::Connecting,
            pending_health_notice: pending_notice,
            started_at_epoch_ms: 0,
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

    pub fn route_generation(&self) -> u64 {
        self.route_generation
    }

    pub fn buffering_policy(&self) -> BufferingPolicy {
        self.buffering.policy()
    }

    pub fn buffering_load_source(&self) -> &BufferingLoadSource {
        &self.buffering_load_source
    }

    pub fn request_device_refresh(&self) {
        self.probe_worker.request_probe();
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
                    self.buffering.current_target_frames(),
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

    /// Toggles pause cleanly without synthesizing fake callback timestamps.
    /// Real hardware callbacks update [`CallbackLiveness`] before pause early-return.
    pub fn toggle_pause(&self) -> bool {
        let next = !self.is_paused.load(Ordering::SeqCst);
        self.is_paused.store(next, Ordering::SeqCst);
        if next {
            self.player.pause();
        } else {
            self.player.play();
        }
        next
    }

    pub fn is_paused(&self) -> bool {
        self.is_paused.load(Ordering::SeqCst)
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

    /// Start native real-time audio output stream transactionally (building a `CandidateSession`
    /// and opening the OS stream BEFORE mutating active streamer state) and attach system capture
    /// only if `input_capture_enabled`.
    pub fn start(&mut self) -> Result<(), String> {
        if self.is_running.load(Ordering::SeqCst) {
            self.want_running.store(true, Ordering::SeqCst);
            return Ok(());
        }
        let now_mono = monotonic_ms();
        self.want_running.store(true, Ordering::SeqCst);

        let avail_snapshot = self.probe_worker.snapshot().outputs;
        let (gen, req_id) = match self.recovery.request_start(
            now_mono,
            self.selected_output_name.clone(),
            self.user_pinned_output,
            &avail_snapshot,
        ) {
            recovery::RecoveryAction::OpenCandidate {
                generation,
                request_id,
                ..
            } => (generation, request_id),
            recovery::RecoveryAction::EnterUnavailable { error }
            | recovery::RecoveryAction::QuarantineHungOpen { error, .. } => {
                self.health_state = AudioHealthState::Unavailable(error.summary());
                return Err(error.summary());
            }
            _ => (
                self.recovery.generation().max(self.route_generation + 1),
                self.recovery.request_id(),
            ),
        };

        match self.open_candidate_and_commit(now_mono, gen, req_id) {
            Ok(()) => Ok(()),
            Err(stage_err) => {
                let avail = self.probe_worker.snapshot().outputs;
                let act = self.recovery.on_open_failed(
                    monotonic_ms(),
                    gen,
                    req_id,
                    stage_err.clone(),
                    &avail,
                );
                match act {
                    recovery::RecoveryAction::EnterUnavailable { ref error }
                    | recovery::RecoveryAction::QuarantineHungOpen { ref error, .. } => {
                        self.health_state = AudioHealthState::Unavailable(error.summary());
                    }
                    _ => {
                        self.health_state = AudioHealthState::Reconnecting;
                    }
                }
                Err(stage_err.summary())
            }
        }
    }

    /// Internal transactional stream open used by both `start()` and bounded recovery attempts.
    pub(super) fn open_candidate_and_commit(
        &mut self,
        now_mono: u64,
        generation: u64,
        request_id: u64,
    ) -> Result<(), StageError> {
        platform::before_start();

        let (_in_dev, out_dev) = self.find_devices();
        let out_dev = out_dev.ok_or_else(|| {
            StageError::new(
                ErrorStage::Enumerate,
                "No output playback device found",
                true,
            )
        })?;

        platform::prepare_output_device(self, &out_dev);

        let out_name = out_dev.name().unwrap_or_default();
        let dev_name_lower = out_name.trim().to_lowercase();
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
        let channels = 2u16;

        // Always let the operating system negotiate the hardware buffer (`BufferSize::Default`).
        let mut config = StreamConfig {
            channels,
            sample_rate: cpal::SampleRate(sample_rate),
            buffer_size: cpal::BufferSize::Default,
        };

        // Clone pipeline at candidate sample rate WITHOUT mutating `self.pipeline` until open succeeds.
        let mut audio_pipe = if let Ok(pipe) = self.pipeline.lock() {
            let mut cloned = pipe.clone();
            cloned.set_sample_rate(sample_rate as f32);
            cloned
        } else {
            AudioPipeline::new(sample_rate as f32)
        };
        audio_pipe.telemetry.defer_spectrum_fft = true;
        let initial_bank = audio_pipe.prepare_param_bank(0);

        let route_constraints = RouteConstraints {
            input_sample_rate: sample_rate,
            output_sample_rate: sample_rate,
            platform_floor_frames: platform::min_safe_target_frames(),
            observed_hw_frames: self.active_hw_buffer_frames.load(Ordering::Relaxed).max(64),
            producer_block_frames: 256,
            ring_capacity_frames: 32_768,
            game_mode_active: self.is_game_mode_enabled(),
        };
        let resolved = buffering::resolve_policy_target(&self.buffering.policy(), &route_constraints)
            .map_err(|e| StageError::new(ErrorStage::Configure, e, false))?;

        let (writer, mut reader) = create_servo_ring_buffer(32_768, resolved.effective_frames);
        let servo_ctrl = reader.control();
        servo_ctrl.set_user_target_frames(resolved.effective_frames, resolved.max_frames, now_mono);
        servo_ctrl.start_grace_window(now_mono, buffering::TRANSITION_GRACE_MS);
        reader.set_resampling_mode(resolved.effective_resampling);

        let (param_tx, param_rx) = create_param_slot_channel(32, initial_bank);
        let (analysis_worker, analysis_tx) = AnalysisWorker::spawn(sample_rate, 64);
        let ipc = Arc::new(super::transport::IpcAudioServer::new_with_config(
            writer,
            sample_rate,
            super::transport::IpcSampleRatePolicy::ConvertToTarget,
        ));
        let (telemetry_tx, telemetry_rx) = create_snapshot_channel(TelemetrySnapshot::default());
        let liveness = Arc::new(CallbackLiveness::new(generation));

        let mut candidate = CandidateSession {
            committed: false,
            generation,
            sample_rate,
            servo_ctrl: servo_ctrl.clone(),
            param_tx: Some(param_tx),
            analysis_worker: Some(analysis_worker),
            ipc_server: Some(ipc),
            telemetry_rx: Some(telemetry_rx),
            liveness: Arc::clone(&liveness),
        };

        let out_is_external_dac = is_external_usb_dac_name(&out_name);
        let callback_sr = sample_rate.max(8000) as f64;
        let needs_rebuild_out = Arc::clone(&self.needs_rebuild);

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
        let cb_liveness = Arc::clone(&liveness);
        let make_pcm_cb = move || factory.build_cb_with_liveness(Arc::clone(&cb_liveness));

        // Open OS output stream BEFORE mutating active AudioStreamer resources.
        // On failure, `candidate` drops and cleans up its staged workers cleanly.
        if let Err(err_msg) = platform::open_output_stream(
            self,
            out_dev,
            &mut config,
            sample_rate,
            is_linux_pipewire,
            None,
            needs_rebuild_out,
            make_pcm_cb,
        ) {
            let stage = if err_msg.starts_with("HUNG_OPEN:") {
                ErrorStage::HungOpen
            } else if err_msg.contains("play") {
                ErrorStage::Play
            } else {
                ErrorStage::Build
            };
            let transient = stage != ErrorStage::HungOpen;
            return Err(StageError::new(stage, err_msg, transient));
        }

        // === COMMIT TRANSACTION ===
        candidate.committed = true;
        self.route_generation = candidate.generation;

        if let Ok(mut pipe) = self.pipeline.lock() {
            pipe.set_sample_rate(candidate.sample_rate as f32);
        }
        self.player.set_target_sample_rate(candidate.sample_rate);
        if !out_name.is_empty() {
            let detected = super::hardware_detect::HardwareChipProfile::detect(Some(&out_name));
            self.update_chip_profile(detected);
            self.active_output_label = out_name.clone();
        }

        // Retire previous workers cleanly before installing the committed ones.
        if let Some(mut old_worker) = self.analysis_worker.take() {
            old_worker.stop();
        }
        if let Some(old_ipc) = self.ipc_server.take() {
            old_ipc.stop();
        }
        if let Some(old_ctrl) = self.servo_control.take() {
            old_ctrl.shutdown_resampler_worker();
        }

        self.servo_control = Some(candidate.servo_ctrl.clone());
        if let Ok(mut tx_guard) = self.param_tx.lock() {
            *tx_guard = candidate.param_tx.take();
        }
        self.analysis_worker = candidate.analysis_worker.take();
        if let Some(rx) = candidate.telemetry_rx.take() {
            self.telemetry_reader = rx;
        }
        self.active_liveness = Some(Arc::clone(&candidate.liveness));
        self.last_callback_epoch_ms.store(0, Ordering::Release);
        self.callback_metrics.reset();

        if let Some(ipc) = candidate.ipc_server.take() {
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
                    let _ = self.recovery.on_open_failed(
                        monotonic_ms(),
                        generation,
                        request_id,
                        StageError::new(ErrorStage::IpcBind, reason.clone(), false),
                        &[],
                    );
                    self.pending_health_notice = Some(format!(
                        "Local playback is ready, but external IPC listener failed to start ({})",
                        reason
                    ));
                }
            }
            self.ipc_server = Some(ipc);
        }

        // Update buffering controller with the committed route & recall any volatile session hint.
        let committed_device = self.active_output_label.clone();
        self.buffering
            .on_route_changed(committed_device.clone(), route_constraints, now_mono);
        let hinted_target = self.buffering.current_target_frames();
        if let Some(ref ctrl) = self.servo_control {
            ctrl.set_target_frames_smooth(hinted_target);
            ctrl.set_auto_cushion_bumped(self.buffering.is_adapted_above_base());
        }

        self.negotiated_format = NegotiatedFormat {
            output_sample_rate: sample_rate,
            input_sample_rate: sample_rate,
            channels,
            requested_buffer_frames: None,
            active_buffer_frames: self.active_hw_buffer_frames.load(Ordering::Relaxed),
            fell_back_to_default_buffer: false,
        };

        self.is_running.store(true, Ordering::SeqCst);
        self.started_at_epoch_ms = types::now_epoch_ms();
        self.last_obs_underruns = 0;
        self.last_obs_overflows = 0;
        self.last_obs_deadline_misses = 0;
        self.reset_underrun_window();
        self.health_state = AudioHealthState::Connecting;

        self.recovery.on_open_succeeded(
            monotonic_ms(),
            generation,
            request_id,
            Some(committed_device),
        );

        // Strictly honor `input_capture_enabled`: ONLY switch OS default output & capture when armed.
        if self.is_input_capture_enabled() {
            self.engine_type = AudioEngineType::PureRustIpc;
            match self.activate_system_capture_streams() {
                Ok(kind) => {
                    self.recovery
                        .set_capture_status(CaptureStatus::Active(kind), monotonic_ms());
                    if let Some(ctrl) = &self.servo_control {
                        let now = monotonic_ms();
                        ctrl.start_grace_window(now, buffering::TRANSITION_GRACE_MS);
                        self.buffering.start_grace(now, buffering::TRANSITION_GRACE_MS);
                        self.reset_underrun_window();
                    }
                }
                Err(reason) => {
                    self.input_capture_enabled.store(false, Ordering::SeqCst);
                    self.engine_type = AudioEngineType::DirectHardware;
                    self.deactivate_system_capture_streams();
                    let _ = self.recovery.on_capture_failed(monotonic_ms(), reason.clone());
                    self.health_state = AudioHealthState::AppOnlyFallback(reason);
                }
            }
        } else {
            self.engine_type = AudioEngineType::DirectHardware;
            self.active_capture_backend = CaptureBackendKind::None;
            self.recovery
                .set_capture_status(CaptureStatus::Inactive, monotonic_ms());
            platform::after_start_without_capture();
        }

        Ok(())
    }

    pub fn stop(&mut self) {
        self.want_running.store(false, Ordering::SeqCst);
        self.recovery.request_stop(monotonic_ms());
        let _ = self.player.cancel_decode();
        self.stop_internal();
    }

    fn stop_internal(&mut self) {
        self.is_running.store(false, Ordering::SeqCst);
        self.active_liveness = None;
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

    /// Full termination on application exit: stops audio streams, probe worker, and restores OS default output cleanly.
    pub fn terminate(&mut self) {
        self.stop();
        self.probe_worker.stop();
        platform::terminate_platform(self);
    }
}

impl Drop for AudioStreamer {
    fn drop(&mut self) {
        self.terminate();
    }
}
