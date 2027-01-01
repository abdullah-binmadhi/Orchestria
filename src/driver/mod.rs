//! Orchestria Cross-Platform Audio Driver Management, System Loopback Binding & OS Elevation.

pub mod bundle;
mod cli;
pub mod interface;
pub mod linux;
pub mod windows;

pub use cli::{run_doctor_cli, run_driver_cli};

/// Result of attempting to install or activate the OS System-Wide Sound Engine driver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverInstallOutcome {
    /// Driver installed and active immediately — no OS restart required.
    ActivatedImmediate(String),
    /// Driver installed, but the OS requires a one-time reboot (e.g. Windows 3010) before activation.
    RebootRequired(String),
}

/// Complete cross-platform diagnostic health snapshot for System-Wide EQ & Setup Gate.
#[derive(Debug, Clone)]
pub struct SystemAudioHealth {
    pub driver_installed: bool,
    pub driver_loaded: bool,
    pub driver_version: Option<u32>,
    pub expected_version: u32,
    pub needs_upgrade: bool,
    pub zero_dot_shm_ready: bool,
    pub physical_output_name: Option<String>,
    pub default_output_name: Option<String>,
    pub missing_system_packages: Vec<String>,
    pub fix_hint: Option<String>,
    pub audio_server_name: Option<String>,
}

/// Identifies virtual loopback/cable endpoints (and ALSA's silent `null`/plugin PCMs on Linux)
/// so Orchestria never mistakes them for physical speakers/DACs.
pub fn is_virtual_audio_device_name(name: &str) -> bool {
    let low = name.trim().to_lowercase();
    low == "null"
        || low.starts_with("null:")
        || low == "lavrate"
        || low == "samplerate"
        || low == "speexrate"
        || low == "upmix"
        || low == "vdownmix"
        || low == "oss"
        || low == "jack"
        || low.contains("orchestria")
        || low.contains("omnirip")
        || low.contains("blackhole")
        || low.contains("soundflower")
        || low.contains("loopback")
        || low.contains("vb-audio")
        || low.contains("cable input")
        || low.contains("cable output")
        || low.contains("virtual")
        || low.contains("background music")
        || low.contains("zoomaudiodevice")
        || low.contains("teams audio")
}

#[cfg(target_os = "macos")]
mod macos_driver;

#[cfg(target_os = "macos")]
pub use macos_driver::*;

#[cfg(not(target_os = "macos"))]
mod fallback_driver;

#[cfg(not(target_os = "macos"))]
pub use fallback_driver::*;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_driver_status_query() {
        let status = check_status();
        println!(
            "Driver status: installed={}, loaded={}",
            status.installed, status.loaded
        );
        if let Some(name) = status.current_default_device_name {
            println!("Default output device: {}", name);
            assert!(!name.is_empty());
        }
    }

    #[test]
    fn virtual_device_filter_rejects_loopbacks_and_keeps_bluetooth_dacs() {
        assert!(is_virtual_audio_device_name("Orchestria Audio"));
        assert!(is_virtual_audio_device_name("BlackHole 2ch"));
        assert!(is_virtual_audio_device_name(
            "CABLE Input (VB-Audio Virtual)"
        ));
        assert!(is_virtual_audio_device_name("null"));
        assert!(is_virtual_audio_device_name("null:CARD=0"));
        assert!(is_virtual_audio_device_name("lavrate"));
        assert!(!is_virtual_audio_device_name("pipewire"));
        assert!(!is_virtual_audio_device_name("default"));
        assert!(!is_virtual_audio_device_name("AirPods Pro"));
        assert!(!is_virtual_audio_device_name("LG ULTRAGEAR (DisplayPort)"));
        assert!(!is_virtual_audio_device_name("iBasso DC03 Pro"));
        assert!(!is_virtual_audio_device_name("MacBook Pro Speakers"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_get_default_output_device_id() {
        use cpal::traits::{DeviceTrait, HostTrait};
        let Some(id) = get_default_output_device_id() else {
            // Headless macOS runners may have no default device. Cross-check
            // independently so a broken lookup still fails on audio hosts.
            let output = cpal::default_host()
                .default_output_device()
                .and_then(|device| device.name().ok());
            assert!(
                output.is_none(),
                "Driver missed CPAL default output {output:?}"
            );
            return;
        };
        assert_ne!(id, 0);
        let name = get_device_name(id);
        assert!(name.is_some(), "Default output device must have a name");
        println!("Default audio device ID {}: {}", id, name.unwrap());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn test_auto_heal_physical_output_and_volume() {
        if let Some(id) = get_default_output_device_id() {
            let cur_vol = get_device_volume(id);
            println!(
                "Current physical volume on default device {}: {:?}",
                id, cur_vol
            );
            assert!(id > 0);
        }
    }

    #[test]
    fn test_volume_cubic_curve_calibration() {
        for tick in 0..=16 {
            let v = tick as f32 / 16.0f32;
            let stock_gain = v * v * v;
            let db = if stock_gain > 0.0001 {
                20.0 * stock_gain.log10()
            } else {
                -96.0
            };
            if tick == 1 {
                assert!((stock_gain - 0.00024414).abs() < 1e-6);
                assert!((db - (-72.24)).abs() < 0.1);
            } else if tick == 8 {
                assert!((stock_gain - 0.125).abs() < 1e-6);
                assert!((db - (-18.06)).abs() < 0.1);
            } else if tick == 16 {
                assert!((stock_gain - 1.0).abs() < 1e-6);
                assert!(db.abs() < 1e-4);
            }
        }
    }
}
