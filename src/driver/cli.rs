#[cfg(target_os = "linux")]
use super::linux;
#[cfg(target_os = "windows")]
use super::windows;
#[cfg(target_os = "macos")]
use super::{
    auto_heal_device_volume_and_mute, first_physical_output_device_id, get_device_name,
    list_physical_output_devices, set_default_output_device_id,
};
use super::{
    check_system_audio_health, install_driver, install_driver_gui, is_virtual_audio_device_name,
    uninstall_driver, uninstall_driver_gui, DriverInstallOutcome, SystemAudioHealth,
};

/// CLI runner for driver commands.
pub fn run_driver_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("status");
    match sub {
        "status" => {
            let health = check_system_audio_health();
            println!("--- Orchestria Audio Driver Status ---");
            println!(
                "Installed: {}",
                if health.driver_installed { "Yes" } else { "No" }
            );
            println!(
                "Loaded in OS Audio: {}",
                if health.driver_loaded { "Yes" } else { "No" }
            );
            if let Some(v) = health.driver_version {
                println!(
                    "Driver Version: v{} (expected v{})",
                    v, health.expected_version
                );
            }
            println!(
                "Zero-Dot / Zero-Echo Ready: {}",
                if health.zero_dot_shm_ready {
                    "Yes"
                } else {
                    "No"
                }
            );
            if let Some(name) = health.default_output_name {
                println!("Current Default Output: {}", name);
            }
            if let Some(phys) = health.physical_output_name {
                println!("Detected Physical Output: {}", phys);
            }
        }
        "install" => {
            install_driver()?;
        }
        "install-gui" => match install_driver_gui() {
            Ok(DriverInstallOutcome::ActivatedImmediate(msg))
            | Ok(DriverInstallOutcome::RebootRequired(msg)) => println!("[Orchestria] {}", msg),
            Err(e) => return Err(e.into()),
        },
        "uninstall" => {
            uninstall_driver()?;
        }
        "uninstall-gui" => {
            let msg = uninstall_driver_gui()?;
            println!("[Orchestria] {}", msg);
        }
        _ => {
            eprintln!("Usage: orchestria driver [status | install | install-gui | uninstall | uninstall-gui]");
            std::process::exit(1);
        }
    }
    Ok(())
}

/// Checks if a stranded virtual loopback device is currently the OS default output while Orchestria is idle,
/// and if `fix` is true, restores the real physical speakers/headphones automatically.
fn check_or_rescue_stranded_default(health: &SystemAudioHealth, fix: bool) -> Option<String> {
    let def = health.default_output_name.as_deref()?;
    if !is_virtual_audio_device_name(def) {
        return None;
    }
    if !fix {
        return Some(format!(
            "Default output is currently stuck on virtual device '{}' while idle. Run `orchestria doctor --fix` to restore physical speakers/headphones.",
            def
        ));
    }

    #[cfg(target_os = "macos")]
    {
        if let Some(phys_id) = first_physical_output_device_id() {
            let _ = set_default_output_device_id(phys_id);
            auto_heal_device_volume_and_mute(phys_id);
            let name = get_device_name(phys_id).unwrap_or_else(|| "Physical Output".to_string());
            return Some(format!(
                "Restored default output to '{}' and unmuted.",
                name
            ));
        }
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(restored) = linux::rescue_stranded_virtual_sink() {
            return Some(format!("Restored default Linux sink to '{}'.", restored));
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(restored) = windows::rescue_stranded_virtual_output() {
            return Some(format!(
                "Restored default Windows playback device to '{}'.",
                restored
            ));
        }
    }
    Some("Could not locate a physical output to restore automatically.".to_string())
}

/// Runs `orchestria doctor [--fix] [--brief]` to diagnose installation, PATH, system-wide audio,
/// and media helper tools across macOS, Linux, and Windows.
pub fn run_doctor_cli(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    let fix = args.iter().any(|a| a == "--fix");
    let brief = args.iter().any(|a| a == "--brief");

    crate::harvest::bootstrap::ToolResolver::activate_user_tools_path();

    let mut health = check_system_audio_health();
    let rescue_note = check_or_rescue_stranded_default(&health, fix);
    if fix && rescue_note.is_some() {
        health = check_system_audio_health();
    }

    let ytdlp = crate::harvest::bootstrap::ToolResolver::probe_tool("yt-dlp");
    let ffmpeg = crate::harvest::bootstrap::ToolResolver::probe_tool("ffmpeg");
    let slskd = crate::harvest::bootstrap::ToolResolver::resolve_slskd();

    if brief {
        println!("  --- Sound & System Preflight ---");
        if let Some(ref srv) = health.audio_server_name {
            println!("  [ok] Audio Server   : {}", srv);
        }
        if health.driver_installed && !health.needs_upgrade {
            println!("  [ok] Sound Engine   : Ready for System-Wide EQ");
        } else if !health.missing_system_packages.is_empty() {
            println!(
                "  [!]  Audio Tools    : Missing {}",
                health.missing_system_packages.join(", ")
            );
            if let Some(ref hint) = health.fix_hint {
                println!("       Fix            : {}", hint);
            }
            println!("       Note           : App-Only Player, Stream Hub & EQ Lab already work without it.");
        } else if let Some(ref hint) = health.fix_hint {
            println!("  [o]  Sound Engine   : {}", hint);
        } else {
            println!("  [o]  Sound Engine   : Guided 1-click setup runs on first launch");
        }

        if let Some(ref phys) = health.physical_output_name {
            println!("  [ok] Physical Gear  : {}", phys);
        } else {
            println!("  [!]  Physical Gear  : No physical output detected yet");
        }

        if let Some(ref note) = rescue_note {
            println!("  [!]  Audio Routing  : {}", note);
        }

        let media_summary = match (ytdlp.is_installed, ffmpeg.is_installed) {
            (true, true) => "yt-dlp & ffmpeg ready".to_string(),
            (true, false) => "yt-dlp ready; ffmpeg auto-installs on first launch".to_string(),
            (false, true) => "ffmpeg ready; yt-dlp auto-installs on first launch".to_string(),
            (false, false) => "yt-dlp & ffmpeg auto-install on first launch".to_string(),
        };
        println!("  [o]  Media Helpers  : {}", media_summary);
        return Ok(());
    }

    let version_lbl = crate::harvest::updater::current_display_version_label();
    let exe_path = crate::harvest::updater::current_executable_display_path();
    let channel = crate::harvest::updater::detect_install_channel();
    let minisign_active = !crate::harvest::updater::UPDATE_PUBLIC_KEY.trim().is_empty();

    println!("=======================================================================");
    println!("  ORCHESTRIA AUDIO & INSTALL DOCTOR  ({})", version_lbl);
    println!("=======================================================================");
    println!();
    println!("  INSTALLATION");
    println!(
        "  [ok] Binary Path      : {} ({})",
        exe_path,
        channel.label()
    );
    println!(
        "  [ok] Update Security  : {}",
        if minisign_active {
            "SHA-256 + Minisign Ed25519 signatures active"
        } else {
            "SHA-256 checksum verification + native binary magic checks active"
        }
    );

    println!();
    println!("  SYSTEM-WIDE SOUND ENGINE");
    if let Some(ref srv) = health.audio_server_name {
        println!("  [ok] Audio Backend    : {}", srv);
    } else {
        println!("  [!]  Audio Backend    : Not reachable");
    }

    if health.driver_installed && !health.needs_upgrade {
        let ver_str = health
            .driver_version
            .map(|v| format!("v{}", v))
            .unwrap_or_else(|| "ready".to_string());
        println!(
            "  [ok] Driver / Bridge  : Installed ({}, loaded={})",
            ver_str,
            if health.driver_loaded {
                "active"
            } else {
                "on-demand"
            }
        );
    } else if health.needs_upgrade {
        println!(
            "  [!]  Driver / Bridge  : Upgrade available (v{} -> v{})",
            health.driver_version.unwrap_or(1),
            health.expected_version
        );
    } else {
        println!("  [!]  Driver / Bridge  : Not ready yet");
    }

    if !health.missing_system_packages.is_empty() {
        println!(
            "  [!]  Missing Tools    : {}",
            health.missing_system_packages.join(", ")
        );
    }
    if let Some(ref hint) = health.fix_hint {
        println!("       Recommended Fix  : {}", hint);
    }

    if let Some(ref def) = health.default_output_name {
        println!("  [ok] Default Output   : {}", def);
    } else {
        println!("  [o]  Default Output   : Unknown / headless");
    }

    if let Some(ref phys) = health.physical_output_name {
        println!("  [ok] Physical Output  : {}", phys);
    } else {
        println!("  [!]  Physical Output  : None detected");
    }

    if let Some(ref note) = rescue_note {
        println!("  [!]  Routing Rescue   : {}", note);
    }

    #[cfg(target_os = "macos")]
    {
        let shm_ok = crate::dsp::shm_capture::ShmRingReader::is_available();
        println!(
            "  [{}] Zero-Dot SHM     : {}",
            if shm_ok { "ok" } else { "o" },
            if shm_ok {
                "/orchestria_audio_shm live (zero orange mic dot)"
            } else {
                "Waiting for HAL v2 activation"
            }
        );
        let phys_list = list_physical_output_devices();
        if !phys_list.is_empty() {
            let names: Vec<String> = phys_list.into_iter().map(|(_, n)| n).collect();
            println!("  [ok] Physical Devices : {}", names.join(" | "));
        }
    }

    #[cfg(target_os = "linux")]
    {
        let sinks = linux::list_physical_sinks();
        if !sinks.is_empty() {
            println!("  [ok] Physical Sinks   : {}", sinks.join(" | "));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let devs = windows::list_physical_playback_device_names();
        if !devs.is_empty() {
            println!("  [ok] Physical Devices : {}", devs.join(" | "));
        }
    }

    println!();
    println!("  MEDIA & DOWNLOAD HELPERS");
    if ytdlp.is_installed {
        println!(
            "  [ok] yt-dlp           : {} ({})",
            ytdlp.version.as_deref().unwrap_or("installed"),
            ytdlp
                .resolved_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
    } else {
        println!("  [o]  yt-dlp           : Not installed yet (auto-downloads on first launch)");
    }

    if ffmpeg.is_installed {
        println!(
            "  [ok] ffmpeg           : {} ({})",
            ffmpeg.version.as_deref().unwrap_or("installed"),
            ffmpeg
                .resolved_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        );
    } else {
        println!("  [o]  ffmpeg           : Not installed yet (auto-downloads static binary on first launch)");
    }

    if let Some(ref p) = slskd {
        println!("  [ok] slskd            : {}", p.display());
    } else {
        println!("  [o]  slskd            : Auto-installs on first Lossless Swarm search");
    }

    println!();
    if health.driver_installed && !health.needs_upgrade && rescue_note.is_none() {
        println!("  Result: ALL CORE AUDIO CHECKS PASSED — Ready for zero-glitch playback!");
    } else if fix && rescue_note.is_some() && health.driver_installed {
        println!("  Result: AUDIO ROUTING REPAIRED — Ready for playback!");
    } else {
        println!("  Result: ACTION RECOMMENDED — Follow the fix hint above or launch `orchestria` (F12).");
    }
    Ok(())
}
