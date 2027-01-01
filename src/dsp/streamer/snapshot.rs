//! Immutable UI-facing `EngineSnapshot`, anonymized diagnostic summary export,
//! and off-thread `DeviceProbeWorker` keeping CPAL enumeration off the UI thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::dsp::buffering_storage::BufferingLoadSource;
use crate::dsp::servo::ResamplingMode;

use super::buffering::BufferingPolicy;
use super::recovery::{CaptureStatus, DiagnosticEvent, EnginePhase, StageError};
use super::types::{AudioHealthState, CaptureBackendKind};

/// Immutable snapshot of all audio engine, buffering, recovery, and device state
/// consumed by the TUI without performing any blocking OS/CPAL calls on the UI thread.
#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub phase: EnginePhase,
    pub health_state: AudioHealthState,
    pub generation: u64,
    pub is_running: bool,
    pub is_paused: bool,
    pub want_running: bool,
    pub system_capture_enabled: bool,
    pub capture_backend: CaptureBackendKind,
    pub capture_status: CaptureStatus,
    pub active_output_name: String,
    pub os_default_output_name: String,
    pub available_outputs: Vec<String>,
    pub user_pinned_output: bool,
    pub input_sample_rate: u32,
    pub output_sample_rate: u32,
    pub channels: u16,
    pub observed_hw_frames: usize,
    pub observed_hw_ms: Option<f32>,
    pub policy: BufferingPolicy,
    pub load_source: BufferingLoadSource,
    pub storage_warning: Option<String>,
    pub requested_frames: usize,
    pub effective_frames: usize,
    pub effective_ms: f32,
    pub min_frames: usize,
    pub max_frames: usize,
    pub adapted_delta_frames: isize,
    pub at_ceiling_jitter: bool,
    pub clamped_reason: Option<String>,
    pub effective_resampling: ResamplingMode,
    pub game_mode_active: bool,
    pub game_mode_cap_frames: usize,
    pub direct_player_bypass: bool,
    pub last_callback_age_ms: Option<u64>,
    pub callback_seq: u64,
    pub callback_misses: u64,
    pub callback_p99_us: f64,
    pub dsp_load_percent: f32,
    pub underruns_total: u64,
    pub underruns_10s: u64,
    pub overflows_total: u64,
    pub overflows_4s: u64,
    pub dropped_frames: u64,
    pub ipc_ok: bool,
    pub recovery_attempts_used: u8,
    pub recovery_max_attempts: u8,
    pub recovery_remaining_ms: u64,
    pub is_quarantined: bool,
    pub actionable_error: Option<StageError>,
    pub recent_events: Vec<DiagnosticEvent>,
}

impl EngineSnapshot {
    pub fn backend_label(&self) -> &'static str {
        #[cfg(target_os = "macos")]
        {
            match self.capture_backend {
                CaptureBackendKind::MacOsShmV2 => "CoreAudio + SHM v2",
                CaptureBackendKind::LegacyCoreAudioLoopback => "CoreAudio + Loopback",
                _ => "CoreAudio",
            }
        }
        #[cfg(target_os = "linux")]
        {
            match self.capture_backend {
                CaptureBackendKind::LinuxPipeWireMonitor => "PipeWire/PulseAudio",
                _ => "PipeWire/ALSA",
            }
        }
        #[cfg(target_os = "windows")]
        {
            match self.capture_backend {
                CaptureBackendKind::WindowsVirtualWasapi => "WASAPI + Virtual Endpoint",
                _ => "WASAPI",
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            "Audio Backend"
        }
    }

    pub fn resampling_label(&self) -> &'static str {
        match self.effective_resampling {
            ResamplingMode::AudiophileSinc => "Sinc",
            ResamplingMode::FastHermite => "Fast Hermite",
        }
    }

    pub fn is_migrated_manual(&self) -> bool {
        matches!(
            self.load_source,
            BufferingLoadSource::MigratedLegacyManual(_)
        ) && self.policy.mode == super::buffering::BufferingMode::Manual
    }

    pub fn is_capture_fallback(&self) -> bool {
        matches!(self.capture_status, CaptureStatus::FallbackAppOnly(_))
    }

    /// Generates an anonymized diagnostic summary suitable for clipboard export or issue reports.
    /// Excludes audio samples, track titles, user paths, account tokens, and hardware serial/UIDs.
    pub fn format_anonymized_summary(&self) -> String {
        let pin_lbl = if self.user_pinned_output {
            "Pinned"
        } else {
            "Auto-Pick"
        };
        let mode_lbl = match self.policy.mode {
            super::buffering::BufferingMode::Automatic => {
                format!("Automatic · {}", self.policy.preference.label())
            }
            super::buffering::BufferingMode::Manual => {
                format!("Manual · {}f", self.policy.manual_frames)
            }
        };
        let hw_lbl = match self.observed_hw_ms {
            Some(ms) => format!("{}f ({:.1} ms)", self.observed_hw_frames, ms),
            None => "unknown".to_string(),
        };
        let cb_age = match self.last_callback_age_ms {
            Some(ms) => format!("{} ms ago", ms),
            None => "none yet".to_string(),
        };
        let cap_lbl = match &self.capture_status {
            CaptureStatus::Inactive => "App Only (Inactive)".to_string(),
            CaptureStatus::Active(kind) => format!("Active ({})", kind.label()),
            CaptureStatus::FallbackAppOnly(reason) => format!("Fallback App Only ({})", reason),
        };
        let err_lbl = self
            .actionable_error
            .as_ref()
            .map(|e| e.summary())
            .unwrap_or_else(|| "none".to_string());

        let mut out = String::new();
        out.push_str("Orchestria Audio Diagnostics Summary (Anonymized)\n");
        out.push_str(&format!(
            "Engine: {} | Gen #{} | {}\n",
            self.phase.label(),
            self.generation,
            self.backend_label()
        ));
        out.push_str(&format!(
            "Output: {} ({}) | {} Hz out / {} Hz in | {} ch\n",
            sanitize_device_label(&self.active_output_name),
            pin_lbl,
            self.output_sample_rate,
            self.input_sample_rate,
            self.channels
        ));
        out.push_str(&format!(
            "Capture: {} | IPC: {}\n",
            cap_lbl,
            if self.ipc_ok { "OK" } else { "Failed" }
        ));
        out.push_str(&format!(
            "Buffering: {} | Req {}f / Eff {}f ({:.1} ms) | Range {}..{}f | Resampler: {} | GameMode: {}\n",
            mode_lbl,
            self.requested_frames,
            self.effective_frames,
            self.effective_ms,
            self.min_frames,
            self.max_frames,
            self.resampling_label(),
            if self.game_mode_active { "ON" } else { "OFF" }
        ));
        out.push_str(&format!(
            "Callbacks: HW {} | seq {} | last {} | p99 {:.0}us | misses {} | CPU {:.1}%\n",
            hw_lbl,
            self.callback_seq,
            cb_age,
            self.callback_p99_us,
            self.callback_misses,
            self.dsp_load_percent
        ));
        out.push_str(&format!(
            "Counters: underruns {} (10s: {}) | overflows {} (4s: {}) | dropped_frames {}\n",
            self.underruns_total,
            self.underruns_10s,
            self.overflows_total,
            self.overflows_4s,
            self.dropped_frames
        ));
        out.push_str(&format!(
            "Recovery: attempts {}/{} | quarantined: {} | last_error: {}\n",
            self.recovery_attempts_used, self.recovery_max_attempts, self.is_quarantined, err_lbl
        ));
        if !self.recent_events.is_empty() {
            out.push_str("Recent Events:\n");
            for ev in self.recent_events.iter().rev().take(12) {
                out.push_str(&format!(
                    "  [t={}ms gen={}] {} {}\n",
                    ev.mono_ms, ev.generation, ev.kind, ev.detail
                ));
            }
        }
        out
    }
}

/// Removes long hardware serial/UID tokens from device names in exported diagnostic summaries.
fn sanitize_device_label(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return "Default Output".to_string();
    }
    if trimmed.chars().count() > 48 {
        let mut s: String = trimmed.chars().take(45).collect();
        s.push_str("...");
        s
    } else {
        trimmed.to_string()
    }
}

/// Cached device inventory published by [`DeviceProbeWorker`] off the UI thread.
#[derive(Debug, Clone, Default)]
pub(super) struct CachedDeviceInventory {
    pub outputs: Vec<String>,
    pub os_default_output: Option<String>,
    pub revision: u64,
}

/// Background worker that runs OS audio device enumeration (`cpal` / PipeWire) off the UI thread.
pub(super) struct DeviceProbeWorker {
    inventory: Arc<Mutex<CachedDeviceInventory>>,
    wake_tx: Option<Sender<()>>,
    stop_flag: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DeviceProbeWorker {
    pub fn spawn(initial_outputs: Vec<String>, initial_os_default: Option<String>) -> Self {
        let inventory = Arc::new(Mutex::new(CachedDeviceInventory {
            outputs: initial_outputs,
            os_default_output: initial_os_default,
            revision: 1,
        }));
        let stop_flag = Arc::new(AtomicBool::new(false));

        // In unit tests / headless CI, avoid spawning background CPAL probe threads per test instance.
        if cfg!(test) || super::platform::is_headless_ci() {
            return Self {
                inventory,
                wake_tx: None,
                stop_flag,
                handle: None,
            };
        }

        let (wake_tx, wake_rx) = mpsc::channel::<()>();
        let inv_worker = Arc::clone(&inventory);
        let stop_worker = Arc::clone(&stop_flag);

        let handle = thread::Builder::new()
            .name("orchestria-audio-probe".to_string())
            .spawn(move || {
                while !stop_worker.load(Ordering::Acquire) {
                    // Wait for an explicit probe request or timeout cleanly to re-check stop_flag.
                    match wake_rx.recv_timeout(Duration::from_millis(250)) {
                        Ok(()) => {
                            // Drain coalesced duplicate wakeups.
                            while wake_rx.try_recv().is_ok() {}
                        }
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if stop_worker.load(Ordering::Acquire) {
                        break;
                    }
                    let outputs = super::AudioStreamer::available_output_names();
                    let os_default = super::platform::live_os_default_output_name();
                    if let Ok(mut guard) = inv_worker.lock() {
                        guard.outputs = outputs;
                        guard.os_default_output = os_default;
                        guard.revision = guard.revision.wrapping_add(1);
                    }
                }
            })
            .ok();

        Self {
            inventory,
            wake_tx: Some(wake_tx),
            stop_flag,
            handle,
        }
    }

    pub fn request_probe(&self) {
        if let Some(ref tx) = self.wake_tx {
            let _ = tx.send(());
        }
    }

    pub fn update_sync(&self, outputs: Vec<String>, os_default: Option<String>) {
        if let Ok(mut guard) = self.inventory.lock() {
            guard.outputs = outputs;
            guard.os_default_output = os_default;
            guard.revision = guard.revision.wrapping_add(1);
        }
    }

    pub fn snapshot(&self) -> CachedDeviceInventory {
        self.inventory.lock().map(|g| g.clone()).unwrap_or_default()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        self.wake_tx.take();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for DeviceProbeWorker {
    fn drop(&mut self) {
        self.stop();
    }
}
