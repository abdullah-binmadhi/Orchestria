use super::bundle::EXPECTED_DRIVER_BUNDLE_VERSION;
use super::{DriverInstallOutcome, SystemAudioHealth};

pub struct DriverStatus {
    pub installed: bool,
    pub loaded: bool,
    pub orchestria_device_id: Option<u32>,
    pub current_default_device_id: Option<u32>,
    pub current_default_device_name: Option<String>,
}

pub fn check_status() -> DriverStatus {
    #[cfg(target_os = "linux")]
    {
        let stack = super::linux::check_linux_audio_stack();
        let loaded = stack.is_system_wide_ready() && super::linux::is_virtual_sink_ready();
        let default_name = super::linux::get_default_sink();
        return DriverStatus {
            installed: stack.is_system_wide_ready(),
            loaded,
            orchestria_device_id: None,
            current_default_device_id: None,
            current_default_device_name: default_name,
        };
    }
    #[cfg(target_os = "windows")]
    {
        let present = super::windows::detect_virtual_sink_present();
        let default_name = super::windows::get_default_playback_device_name();
        return DriverStatus {
            installed: present,
            loaded: present,
            orchestria_device_id: None,
            current_default_device_id: None,
            current_default_device_name: default_name,
        };
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    DriverStatus {
        installed: false,
        loaded: false,
        orchestria_device_id: None,
        current_default_device_id: None,
        current_default_device_name: None,
    }
}

pub fn check_system_audio_health() -> SystemAudioHealth {
    #[cfg(target_os = "linux")]
    {
        let stack = super::linux::check_linux_audio_stack();
        let stack_ready = stack.is_system_wide_ready();
        let loaded = stack_ready && super::linux::is_virtual_sink_ready();
        let phys = if stack.has_pactl {
            super::linux::list_physical_sinks().into_iter().next()
        } else {
            None
        };
        let def = if stack.has_pactl {
            super::linux::get_default_sink()
        } else {
            None
        };
        return SystemAudioHealth {
            driver_installed: stack_ready,
            driver_loaded: loaded,
            driver_version: if stack_ready {
                Some(EXPECTED_DRIVER_BUNDLE_VERSION)
            } else {
                None
            },
            expected_version: EXPECTED_DRIVER_BUNDLE_VERSION,
            needs_upgrade: false,
            zero_dot_shm_ready: stack_ready,
            physical_output_name: phys,
            default_output_name: def,
            missing_system_packages: stack.missing_tools,
            fix_hint: stack.install_hint,
            audio_server_name: stack.server_name,
        };
    }
    #[cfg(target_os = "windows")]
    {
        let virtual_sink = super::windows::detect_virtual_sink_name();
        let present = virtual_sink.is_some();
        let def = super::windows::get_default_playback_device_name();
        let phys = super::windows::list_physical_playback_device_names()
            .into_iter()
            .next()
            .or_else(|| {
                def.clone()
                    .filter(|d| !super::windows::is_virtual_windows_endpoint(d))
            });
        return SystemAudioHealth {
            driver_installed: present,
            driver_loaded: present,
            driver_version: if present {
                Some(EXPECTED_DRIVER_BUNDLE_VERSION)
            } else {
                None
            },
            expected_version: EXPECTED_DRIVER_BUNDLE_VERSION,
            needs_upgrade: false,
            zero_dot_shm_ready: present,
            physical_output_name: phys,
            default_output_name: def,
            missing_system_packages: Vec::new(),
            fix_hint: if present {
                None
            } else {
                Some("Launch `orchestria` and press [Enter] (or run `orchestria driver install-gui`) for 1-click guided VB-Cable setup".to_string())
            },
            audio_server_name: Some("Windows WASAPI + Native COM".to_string()),
        };
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    SystemAudioHealth {
        driver_installed: false,
        driver_loaded: false,
        driver_version: None,
        expected_version: EXPECTED_DRIVER_BUNDLE_VERSION,
        needs_upgrade: false,
        zero_dot_shm_ready: false,
        physical_output_name: None,
        default_output_name: None,
        missing_system_packages: Vec::new(),
        fix_hint: None,
        audio_server_name: None,
    }
}

pub fn installed_driver_version() -> Option<u32> {
    Some(EXPECTED_DRIVER_BUNDLE_VERSION)
}

pub fn list_physical_output_devices() -> Vec<(u32, String)> {
    Vec::new()
}

pub fn first_physical_output_device_id() -> Option<u32> {
    None
}

pub fn get_default_output_device_id() -> Option<u32> {
    None
}

pub fn set_default_output_device_id(_device_id: u32) -> Result<(), String> {
    Ok(())
}

pub fn get_device_name(_device_id: u32) -> Option<String> {
    None
}

pub fn get_device_id_by_name(_name_substr: &str) -> Option<u32> {
    None
}

pub fn get_device_volume(_device_id: u32) -> Option<f32> {
    None
}

pub fn set_device_volume(_device_id: u32, _volume: f32) -> Result<(), String> {
    Ok(())
}

pub fn unmute_device(_device_id: u32) -> Result<(), String> {
    Ok(())
}

pub fn auto_heal_device_volume_and_mute(_device_id: u32) {}

pub fn auto_heal_physical_output(_keyword: &str) {}

pub fn install_driver_gui() -> Result<DriverInstallOutcome, String> {
    #[cfg(target_os = "linux")]
    {
        return super::linux::install_driver_gui();
    }
    #[cfg(target_os = "windows")]
    {
        return super::windows::install_driver_gui();
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    Ok(DriverInstallOutcome::ActivatedImmediate(
        "Native system audio routing ready.".to_string(),
    ))
}

pub fn uninstall_driver_gui() -> Result<String, String> {
    #[cfg(target_os = "linux")]
    {
        super::linux::teardown_virtual_sink(None, None);
        return Ok("Removed Linux user-space virtual sink.".to_string());
    }
    #[cfg(not(target_os = "linux"))]
    Ok("No virtual driver removed.".to_string())
}

pub fn install_driver() -> Result<(), Box<dyn std::error::Error>> {
    match install_driver_gui() {
        Ok(DriverInstallOutcome::ActivatedImmediate(m))
        | Ok(DriverInstallOutcome::RebootRequired(m)) => {
            println!("[Orchestria] {}", m);
            Ok(())
        }
        Err(e) => Err(e.into()),
    }
}

pub fn uninstall_driver() -> Result<(), Box<dyn std::error::Error>> {
    let msg = uninstall_driver_gui()?;
    println!("[Orchestria] {}", msg);
    Ok(())
}

pub fn trigger_system_reboot() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        return super::windows::trigger_system_reboot();
    }
    #[cfg(not(target_os = "windows"))]
    Err("System reboot is not required on this platform.".to_string())
}
