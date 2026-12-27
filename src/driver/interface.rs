//! Narrow OS-agnostic traits for audio device discovery and system routing transitions.
//!
//! Platform backends (macOS CoreAudio, Linux PipeWire/PulseAudio, Windows WASAPI/VB-Cable)
//! sit behind [`DeviceDiscoveryBackend`] and [`AudioRoutingBackend`] so routing state
//! transitions, hotplug failover, and rollback can be tested deterministically with
//! [`FakeRoutingBackend`].

use super::is_virtual_audio_device_name;
use std::sync::Mutex;

/// Platform-neutral description of an OS audio output endpoint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioEndpoint {
    pub id: String,
    pub name: String,
    pub is_virtual: bool,
    pub is_default: bool,
    pub sample_rate_hz: Option<u32>,
}

/// Active system-wide routing lease recorded by [`RouteController`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RouteActivation {
    pub virtual_sink_id: String,
    pub physical_target_id: String,
    pub saved_previous_default: Option<String>,
}

/// Typed routing transition error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RouteError {
    NoPhysicalOutput,
    VirtualSinkUnavailable(String),
    SwitchFailed { target: String, reason: String },
    RestoreFailed(String),
}

impl std::fmt::Display for RouteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoPhysicalOutput => write!(f, "no physical audio output device available"),
            Self::VirtualSinkUnavailable(msg) => write!(f, "virtual sink unavailable: {}", msg),
            Self::SwitchFailed { target, reason } => {
                write!(
                    f,
                    "failed to switch default output to '{}': {}",
                    target, reason
                )
            }
            Self::RestoreFailed(msg) => write!(f, "failed to restore physical output: {}", msg),
        }
    }
}

impl std::error::Error for RouteError {}

/// Narrow interface for enumerating OS audio output endpoints.
pub trait DeviceDiscoveryBackend: Send + Sync {
    fn list_outputs(&self) -> Vec<AudioEndpoint>;
    fn default_output(&self) -> Option<AudioEndpoint>;

    /// Returns only real physical speakers/headphones/DACs, excluding virtual loopback sinks.
    fn physical_outputs(&self) -> Vec<AudioEndpoint> {
        self.list_outputs()
            .into_iter()
            .filter(|e| !e.is_virtual && !is_virtual_audio_device_name(&e.name))
            .collect()
    }
}

/// Narrow interface for OS system-wide audio routing control.
pub trait AudioRoutingBackend: DeviceDiscoveryBackend {
    fn ensure_virtual_sink(&self) -> Result<String, RouteError>;
    fn set_default_output(&self, endpoint_id: &str) -> Result<(), RouteError>;
    fn teardown_virtual_sink(&self) -> Result<(), RouteError>;
}

/// Stateful controller coordinating safe system-wide activation, hotplug recovery, and restore.
pub struct RouteController<B: AudioRoutingBackend> {
    backend: B,
    active_route: Option<RouteActivation>,
}

impl<B: AudioRoutingBackend> RouteController<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            active_route: None,
        }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn active_route(&self) -> Option<&RouteActivation> {
        self.active_route.as_ref()
    }

    /// Activates system-wide routing via the virtual sink while guaranteeing that any
    /// activation failure leaves the prior physical output active (never stranded).
    pub fn activate_system_wide(
        &mut self,
        preferred_physical: Option<&str>,
    ) -> Result<RouteActivation, RouteError> {
        let physicals = self.backend.physical_outputs();
        if physicals.is_empty() {
            return Err(RouteError::NoPhysicalOutput);
        }

        let current_default_physical = self
            .backend
            .default_output()
            .filter(|e| !e.is_virtual && !is_virtual_audio_device_name(&e.name))
            .map(|e| e.id);

        let physical_target = preferred_physical
            .and_then(|pref| {
                physicals
                    .iter()
                    .find(|e| e.id == pref || e.name.eq_ignore_ascii_case(pref))
                    .map(|e| e.id.clone())
            })
            .or_else(|| current_default_physical.clone())
            .unwrap_or_else(|| physicals[0].id.clone());

        let virtual_sink_id = self.backend.ensure_virtual_sink()?;
        if let Err(err) = self.backend.set_default_output(&virtual_sink_id) {
            // Roll back to physical output so audio is never stranded on a broken sink.
            let _ = self.backend.set_default_output(&physical_target);
            let _ = self.backend.teardown_virtual_sink();
            return Err(err);
        }

        let activation = RouteActivation {
            virtual_sink_id,
            physical_target_id: physical_target,
            saved_previous_default: current_default_physical,
        };
        self.active_route = Some(activation.clone());
        Ok(activation)
    }

    /// Evaluates current physical devices after a hotplug event (e.g., USB DAC unplugged).
    /// Returns `Ok(Some(new_target_id))` when the physical target switched, `Ok(None)` if
    /// unchanged, or tears down system-wide routing cleanly if no physical output remains.
    pub fn reconcile_hotplug(&mut self) -> Result<Option<String>, RouteError> {
        let Some(ref mut route) = self.active_route else {
            return Ok(None);
        };
        let physicals = self.backend.physical_outputs();
        if physicals.iter().any(|e| e.id == route.physical_target_id) {
            return Ok(None);
        }
        if let Some(replacement) = physicals.first() {
            route.physical_target_id = replacement.id.clone();
            Ok(Some(replacement.id.clone()))
        } else {
            let _ = self.backend.teardown_virtual_sink();
            self.active_route = None;
            Err(RouteError::NoPhysicalOutput)
        }
    }

    /// Restores the saved physical default output (or highest-priority available physical
    /// output if the original was unplugged) and tears down the virtual sink.
    pub fn restore_physical_output(&mut self) -> Result<String, RouteError> {
        let physicals = self.backend.physical_outputs();
        let saved = self
            .active_route
            .as_ref()
            .and_then(|r| r.saved_previous_default.clone());
        let fallback_target = self
            .active_route
            .as_ref()
            .map(|r| r.physical_target_id.clone());

        let restore_id = saved
            .filter(|id| physicals.iter().any(|e| &e.id == id))
            .or_else(|| fallback_target.filter(|id| physicals.iter().any(|e| &e.id == id)))
            .or_else(|| physicals.first().map(|e| e.id.clone()))
            .ok_or(RouteError::NoPhysicalOutput)?;

        self.backend
            .set_default_output(&restore_id)
            .map_err(|e| RouteError::RestoreFailed(e.to_string()))?;
        let _ = self.backend.teardown_virtual_sink();
        self.active_route = None;
        Ok(restore_id)
    }
}

/// Production adapter delegating [`DeviceDiscoveryBackend`] / [`AudioRoutingBackend`]
/// calls to the host OS driver layer.
pub struct SystemRoutingBackend;

impl DeviceDiscoveryBackend for SystemRoutingBackend {
    fn list_outputs(&self) -> Vec<AudioEndpoint> {
        #[cfg(target_os = "macos")]
        {
            let default_id = super::get_default_output_device_id();
            super::list_physical_output_devices()
                .into_iter()
                .map(|(id, name)| AudioEndpoint {
                    id: id.to_string(),
                    is_virtual: is_virtual_audio_device_name(&name),
                    is_default: default_id == Some(id),
                    name,
                    sample_rate_hz: None,
                })
                .collect()
        }
        #[cfg(target_os = "linux")]
        {
            let default_sink = super::linux::get_default_sink();
            super::linux::list_physical_sinks()
                .into_iter()
                .map(|id| AudioEndpoint {
                    is_virtual: is_virtual_audio_device_name(&id),
                    is_default: default_sink.as_deref() == Some(id.as_str()),
                    name: id.clone(),
                    id,
                    sample_rate_hz: None,
                })
                .collect()
        }
        #[cfg(target_os = "windows")]
        {
            let default_dev = super::windows::get_default_playback_device_name();
            default_dev
                .into_iter()
                .map(|name| AudioEndpoint {
                    id: name.clone(),
                    is_virtual: is_virtual_audio_device_name(&name),
                    is_default: true,
                    name,
                    sample_rate_hz: None,
                })
                .collect()
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Vec::new()
        }
    }

    fn default_output(&self) -> Option<AudioEndpoint> {
        self.list_outputs().into_iter().find(|e| e.is_default)
    }
}

impl AudioRoutingBackend for SystemRoutingBackend {
    fn ensure_virtual_sink(&self) -> Result<String, RouteError> {
        #[cfg(target_os = "linux")]
        {
            super::linux::ensure_virtual_sink()
                .map(|_| super::linux::ORCHESTRIA_LINUX_SINK.to_string())
                .map_err(RouteError::VirtualSinkUnavailable)
        }
        #[cfg(target_os = "macos")]
        {
            super::get_device_id_by_name("Orchestria Audio")
                .map(|id| id.to_string())
                .ok_or_else(|| {
                    RouteError::VirtualSinkUnavailable(
                        "OrchestriaAudio.driver not loaded".to_string(),
                    )
                })
        }
        #[cfg(target_os = "windows")]
        {
            super::windows::detect_virtual_sink_name().ok_or_else(|| {
                RouteError::VirtualSinkUnavailable("No virtual cable detected".to_string())
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Err(RouteError::VirtualSinkUnavailable(
                "Unsupported OS".to_string(),
            ))
        }
    }

    fn set_default_output(&self, endpoint_id: &str) -> Result<(), RouteError> {
        #[cfg(target_os = "linux")]
        {
            super::linux::set_default_sink(endpoint_id).map_err(|reason| RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason,
            })
        }
        #[cfg(target_os = "macos")]
        {
            let id: u32 = endpoint_id.parse().map_err(|_| RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason: "invalid CoreAudio device id".to_string(),
            })?;
            super::set_default_output_device_id(id).map_err(|reason| RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason,
            })
        }
        #[cfg(target_os = "windows")]
        {
            super::windows::set_default_playback_device_by_name(endpoint_id).map_err(|reason| {
                RouteError::SwitchFailed {
                    target: endpoint_id.to_string(),
                    reason,
                }
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            Err(RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason: "Unsupported OS".to_string(),
            })
        }
    }

    fn teardown_virtual_sink(&self) -> Result<(), RouteError> {
        #[cfg(target_os = "linux")]
        {
            super::linux::teardown_virtual_sink(None, None);
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        {
            Ok(())
        }
    }
}

/// Deterministic in-memory fake OS audio stack for testing device discovery, hotplug,
/// failure rollback, and virtual-device filtering without touching host audio hardware.
#[derive(Debug, Default)]
struct FakeAudioState {
    endpoints: Vec<AudioEndpoint>,
    virtual_sink_created: bool,
    fail_next_switch: Option<String>,
    teardown_count: usize,
}

pub struct FakeRoutingBackend {
    state: Mutex<FakeAudioState>,
}

impl FakeRoutingBackend {
    pub fn new(endpoints: Vec<AudioEndpoint>) -> Self {
        Self {
            state: Mutex::new(FakeAudioState {
                endpoints,
                virtual_sink_created: false,
                fail_next_switch: None,
                teardown_count: 0,
            }),
        }
    }

    pub fn inject_switch_failure(&self, reason: impl Into<String>) {
        self.state.lock().unwrap().fail_next_switch = Some(reason.into());
    }

    pub fn unplug_device(&self, endpoint_id: &str) {
        let mut st = self.state.lock().unwrap();
        st.endpoints.retain(|e| e.id != endpoint_id);
    }

    pub fn teardown_count(&self) -> usize {
        self.state.lock().unwrap().teardown_count
    }
}

impl DeviceDiscoveryBackend for FakeRoutingBackend {
    fn list_outputs(&self) -> Vec<AudioEndpoint> {
        self.state.lock().unwrap().endpoints.clone()
    }

    fn default_output(&self) -> Option<AudioEndpoint> {
        self.state
            .lock()
            .unwrap()
            .endpoints
            .iter()
            .find(|e| e.is_default)
            .cloned()
    }
}

impl AudioRoutingBackend for FakeRoutingBackend {
    fn ensure_virtual_sink(&self) -> Result<String, RouteError> {
        let mut st = self.state.lock().unwrap();
        let sink_id = "Orchestria_Audio".to_string();
        if !st.endpoints.iter().any(|e| e.id == sink_id) {
            st.endpoints.push(AudioEndpoint {
                id: sink_id.clone(),
                name: "Orchestria Audio".to_string(),
                is_virtual: true,
                is_default: false,
                sample_rate_hz: Some(48_000),
            });
        }
        st.virtual_sink_created = true;
        Ok(sink_id)
    }

    fn set_default_output(&self, endpoint_id: &str) -> Result<(), RouteError> {
        let mut st = self.state.lock().unwrap();
        if let Some(reason) = st.fail_next_switch.take() {
            return Err(RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason,
            });
        }
        if !st.endpoints.iter().any(|e| e.id == endpoint_id) {
            return Err(RouteError::SwitchFailed {
                target: endpoint_id.to_string(),
                reason: "endpoint not found".to_string(),
            });
        }
        for ep in &mut st.endpoints {
            ep.is_default = ep.id == endpoint_id;
        }
        Ok(())
    }

    fn teardown_virtual_sink(&self) -> Result<(), RouteError> {
        let mut st = self.state.lock().unwrap();
        st.virtual_sink_created = false;
        st.teardown_count += 1;
        st.endpoints.retain(|e| e.id != "Orchestria_Audio");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_endpoints() -> Vec<AudioEndpoint> {
        vec![
            AudioEndpoint {
                id: "dac_usb".to_string(),
                name: "iBasso DC07Pro USB DAC".to_string(),
                is_virtual: false,
                is_default: true,
                sample_rate_hz: Some(48_000),
            },
            AudioEndpoint {
                id: "speakers".to_string(),
                name: "Built-in Speakers".to_string(),
                is_virtual: false,
                is_default: false,
                sample_rate_hz: Some(48_000),
            },
            AudioEndpoint {
                id: "blackhole".to_string(),
                name: "BlackHole 2ch".to_string(),
                is_virtual: false, // Even if OS misflags it, virtual name filter catches it!
                is_default: false,
                sample_rate_hz: Some(48_000),
            },
        ]
    }

    #[test]
    fn fake_device_activation_hotplug_and_restore_transitions() {
        let backend = FakeRoutingBackend::new(sample_endpoints());
        let mut ctrl = RouteController::new(backend);

        // Virtual devices filtered out by discovery interface.
        let phys = ctrl.backend().physical_outputs();
        assert_eq!(phys.len(), 2);
        assert!(phys.iter().all(|e| e.id != "blackhole"));

        // Activate system-wide -> default becomes Orchestria_Audio, physical target stays dac_usb.
        let lease = ctrl.activate_system_wide(None).unwrap();
        assert_eq!(lease.virtual_sink_id, "Orchestria_Audio");
        assert_eq!(lease.physical_target_id, "dac_usb");
        assert_eq!(
            ctrl.backend().default_output().map(|e| e.id),
            Some("Orchestria_Audio".to_string())
        );

        // Unplug USB DAC -> hotplug reconciler seamlessly moves target to Built-in Speakers.
        ctrl.backend().unplug_device("dac_usb");
        let switched = ctrl.reconcile_hotplug().unwrap();
        assert_eq!(switched, Some("speakers".to_string()));
        assert_eq!(
            ctrl.active_route().map(|r| r.physical_target_id.as_str()),
            Some("speakers")
        );

        // Restore physical output -> falls back to remaining speakers and tears down virtual sink.
        let restored = ctrl.restore_physical_output().unwrap();
        assert_eq!(restored, "speakers");
        assert_eq!(
            ctrl.backend().default_output().map(|e| e.id),
            Some("speakers".to_string())
        );
        assert_eq!(ctrl.backend().teardown_count(), 1);
    }

    #[test]
    fn failed_route_switch_rolls_back_and_never_strands_audio() {
        let backend = FakeRoutingBackend::new(sample_endpoints());
        backend.inject_switch_failure("CoreAudio busy");
        let mut ctrl = RouteController::new(backend);

        let err = ctrl.activate_system_wide(None).unwrap_err();
        assert!(matches!(err, RouteError::SwitchFailed { .. }));
        assert!(ctrl.active_route().is_none());
        assert_eq!(
            ctrl.backend().default_output().map(|e| e.id),
            Some("dac_usb".to_string()),
            "Failed route activation must leave physical default intact"
        );
        assert_eq!(ctrl.backend().teardown_count(), 1);
    }
}
