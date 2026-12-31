//! Linux PipeWire / PulseAudio user-space virtual sink routing (`Orchestria_Audio`).
//!
//! Creates an isolated user-space null sink (`Orchestria_Audio`) so desktop audio is routed
//! exclusively into `Orchestria_Audio.monitor` -> Orchestria 64-bit DSP -> physical speakers/DAC
//! with ZERO double-audio echo, ZERO `sudo`, and ZERO reboots.

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use super::DriverInstallOutcome;
use std::path::Path;
use std::process::Command;

pub const ORCHESTRIA_LINUX_SINK: &str = "Orchestria_Audio";

/// Diagnostic status of the Linux PipeWire / PulseAudio user-space audio stack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinuxAudioStackStatus {
    pub has_pactl: bool,
    pub has_pacat: bool,
    pub has_parec: bool,
    pub server_reachable: bool,
    pub server_name: Option<String>,
    pub missing_tools: Vec<String>,
    pub install_hint: Option<String>,
}

impl LinuxAudioStackStatus {
    pub fn is_system_wide_ready(&self) -> bool {
        self.has_pactl && self.has_pacat && self.has_parec && self.server_reachable
    }
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path)
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn command_exists_in_path(name: &str) -> bool {
    let Ok(path_var) = std::env::var("PATH") else {
        return false;
    };
    path_var
        .split(':')
        .any(|dir| !dir.is_empty() && is_executable_file(&Path::new(dir).join(name)))
}

/// Pure helper mapping `/etc/os-release` contents to the exact 1-line package install command
/// for PipeWire/PulseAudio user-space routing tools (`pactl`, `pacat`, `parec`).
pub fn distro_audio_install_hint(os_release: &str) -> &'static str {
    let mut id = String::new();
    let mut id_like = String::new();
    for line in os_release.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ID=") {
            id = rest
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase();
        } else if let Some(rest) = trimmed.strip_prefix("ID_LIKE=") {
            id_like = rest
                .trim_matches('"')
                .trim_matches('\'')
                .to_ascii_lowercase();
        }
    }
    let combined = format!("{} {}", id, id_like);
    if combined.contains("arch")
        || combined.contains("manjaro")
        || combined.contains("endeavour")
        || combined.contains("cachyos")
        || combined.contains("steamos")
    {
        "sudo pacman -S pipewire-pulse"
    } else if combined.contains("ubuntu")
        || combined.contains("debian")
        || combined.contains("pop")
        || combined.contains("mint")
        || combined.contains("kali")
    {
        "sudo apt update && sudo apt install -y pipewire-pulse pulseaudio-utils"
    } else if combined.contains("fedora")
        || combined.contains("rhel")
        || combined.contains("centos")
        || combined.contains("rocky")
        || combined.contains("alma")
        || combined.contains("nobara")
    {
        "sudo dnf install -y pipewire-pulseaudio pulseaudio-utils"
    } else if combined.contains("suse") || combined.contains("opensuse") {
        "sudo zypper install -y pipewire-pulseaudio pulseaudio-utils"
    } else if combined.contains("void") {
        "sudo xbps-install -S pipewire pulseaudio-utils"
    } else if combined.contains("alpine") {
        "sudo apk add pipewire-pulse pulseaudio-utils"
    } else if combined.contains("nixos") {
        "Enable services.pipewire.pulse.enable = true; and add pulseaudio to environment.systemPackages"
    } else {
        "Install 'pipewire-pulse' (or 'pulseaudio-utils') so pactl, pacat, and parec are available"
    }
}

/// Parses `clock.min-quantum` from `pw-metadata -n settings 0` output.
pub fn parse_pipewire_min_quantum(metadata_output: &str) -> Option<usize> {
    for line in metadata_output.lines() {
        if !line.contains("clock.min-quantum") {
            continue;
        }
        if let Some(idx) = line.find("value:'") {
            let rest = &line[idx + "value:'".len()..];
            if let Some(end) = rest.find('\'') {
                if let Ok(q) = rest[..end].trim().parse::<usize>() {
                    if q >= 64 {
                        return Some(q.clamp(64, 1024));
                    }
                }
            }
        }
    }
    None
}

/// Best-effort cached probe of PipeWire's `clock.min-quantum` so Orchestria's lowest delay
/// preset never requests a servo cushion smaller than PipeWire's hardware minimum burst size.
#[cfg(not(test))]
pub fn detect_pipewire_min_quantum() -> Option<usize> {
    static CACHED: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    *CACHED.get_or_init(|| {
        let out = Command::new("pw-metadata")
            .args(["-n", "settings", "0"])
            .env("LC_ALL", "C")
            .stdin(std::process::Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        parse_pipewire_min_quantum(&String::from_utf8_lossy(&out.stdout))
    })
}

#[cfg(test)]
pub fn detect_pipewire_min_quantum() -> Option<usize> {
    None
}

/// Parses `Server Name: ...` from `pactl info` output.
pub fn parse_pactl_server_name(info_output: &str) -> Option<String> {
    for line in info_output.lines() {
        if let Some(rest) = line.trim().strip_prefix("Server Name:") {
            let val = rest.trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    None
}

/// Probes the local Linux PipeWire/PulseAudio stack (`pactl`, `pacat`, `parec`, and live daemon).
pub fn check_linux_audio_stack() -> LinuxAudioStackStatus {
    let has_pactl = command_exists_in_path("pactl");
    let has_pacat = command_exists_in_path("pacat");
    let has_parec = command_exists_in_path("parec");

    let mut missing_tools = Vec::new();
    if !has_pactl {
        missing_tools.push("pactl".to_string());
    }
    if !has_pacat {
        missing_tools.push("pacat".to_string());
    }
    if !has_parec {
        missing_tools.push("parec".to_string());
    }

    let (server_reachable, server_name) = if has_pactl {
        match pactl_cmd().arg("info").output() {
            Ok(out) if out.status.success() => {
                let text = String::from_utf8_lossy(&out.stdout);
                (true, parse_pactl_server_name(&text))
            }
            _ => (false, None),
        }
    } else {
        (false, None)
    };

    let install_hint = if !missing_tools.is_empty() || !server_reachable {
        let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let pkg_hint = distro_audio_install_hint(&os_release);
        if !missing_tools.is_empty() {
            Some(pkg_hint.to_string())
        } else {
            Some(format!(
                "PipeWire/PulseAudio daemon not reachable — try: systemctl --user restart pipewire pipewire-pulse (or {})",
                pkg_hint
            ))
        }
    } else {
        None
    };

    LinuxAudioStackStatus {
        has_pactl,
        has_pacat,
        has_parec,
        server_reachable,
        server_name,
        missing_tools,
        install_hint,
    }
}

/// If a previous hard kill (`SIGKILL`) left desktop audio stranded on `Orchestria_Audio`,
/// restores the highest-priority physical sink and returns its name.
pub fn rescue_stranded_virtual_sink() -> Option<String> {
    let cur = get_default_sink()?;
    if !is_virtual_linux_sink(&cur) && !is_internal_raw_linux_sink(&cur) {
        return None;
    }
    let target = list_physical_sinks().into_iter().next()?;
    teardown_virtual_sink(None, Some(&target));
    set_default_sink(&target).ok()?;
    Some(target)
}

fn pactl_cmd() -> Command {
    let mut cmd = Command::new("pactl");
    cmd.env("LC_ALL", "C").stdin(std::process::Stdio::null());
    cmd
}

/// Parses `pactl get-sink-volume <sink>` output into a perceptual volume scalar (`0.0..=1.5`).
pub fn parse_pactl_sink_volume_scalar(output: &str) -> Option<f32> {
    let mut sum = 0.0f32;
    let mut count = 0usize;
    for token in output.split_whitespace() {
        if let Some(pct_str) = token.strip_suffix('%') {
            if let Ok(pct) = pct_str.trim().parse::<f32>() {
                sum += (pct / 100.0).clamp(0.0, 1.5);
                count += 1;
            }
        }
    }
    if count > 0 {
        Some((sum / count as f32).clamp(0.0, 1.5))
    } else {
        None
    }
}

/// Reads the live PipeWire/PulseAudio volume scalar for a sink (safe no-op under tests).
#[cfg(not(test))]
pub fn get_sink_volume_scalar(sink_name: &str) -> Option<f32> {
    let target = if sink_name.trim().is_empty() {
        "@DEFAULT_SINK@"
    } else {
        sink_name.trim()
    };
    let out = pactl_cmd()
        .args(["get-sink-volume", target])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_pactl_sink_volume_scalar(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
pub fn get_sink_volume_scalar(_sink_name: &str) -> Option<f32> {
    None
}

/// Reads the live PipeWire/PulseAudio volume scalar for a source (safe no-op under tests).
#[cfg(not(test))]
pub fn get_source_volume_scalar(source_name: &str) -> Option<f32> {
    let target = source_name.trim();
    if target.is_empty() {
        return None;
    }
    let out = pactl_cmd()
        .args(["get-source-volume", target])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_pactl_sink_volume_scalar(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(test)]
pub fn get_source_volume_scalar(_source_name: &str) -> Option<f32> {
    None
}

/// Ensures `Orchestria_Audio` (and its `.monitor` capture source) are unmuted and not stuck at
/// 0% / -inf dB (e.g. from a stale WirePlumber `stream-properties` restore from an earlier session).
/// Safe no-op under unit tests.
#[cfg(not(test))]
pub fn ensure_virtual_sink_audible() {
    let _ = pactl_cmd()
        .args(["set-sink-mute", ORCHESTRIA_LINUX_SINK, "0"])
        .output();
    let sink_vol = get_sink_volume_scalar(ORCHESTRIA_LINUX_SINK);
    if sink_vol.map(|v| v < 0.05).unwrap_or(true) {
        let _ = pactl_cmd()
            .args(["set-sink-volume", ORCHESTRIA_LINUX_SINK, "100%"])
            .output();
    }

    let monitor = format!("{}.monitor", ORCHESTRIA_LINUX_SINK);
    let _ = pactl_cmd()
        .args(["set-source-mute", &monitor, "0"])
        .output();
    let mon_vol = get_source_volume_scalar(&monitor);
    if mon_vol.map(|v| v < 0.05).unwrap_or(true) {
        let _ = pactl_cmd()
            .args(["set-source-volume", &monitor, "100%"])
            .output();
    }
}

#[cfg(test)]
pub fn ensure_virtual_sink_audible() {}

/// Sets the PipeWire/PulseAudio sink volume manually (clamped to `5..=100%`, only called on explicit user action).
#[cfg(not(test))]
pub fn set_sink_volume_scalar(sink_name: &str, scalar: f32) -> Result<(), String> {
    let target = if sink_name.trim().is_empty() {
        "@DEFAULT_SINK@"
    } else {
        sink_name.trim()
    };
    let pct = (scalar.clamp(0.05, 1.0) * 100.0).round() as u32;
    let out = pactl_cmd()
        .args(["set-sink-volume", target, &format!("{}%", pct)])
        .output()
        .map_err(|e| format!("Failed to invoke pactl: {}", e))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("Could not set volume for '{}'.", target))
    }
}

#[cfg(test)]
pub fn set_sink_volume_scalar(_sink_name: &str, _scalar: f32) -> Result<(), String> {
    Ok(())
}

/// Parses `pactl list short sinks` output into sink names.
pub fn parse_pactl_sinks(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|line| {
            let mut cols = line.split_whitespace();
            let _idx = cols.next()?;
            let name = cols.next()?.trim();
            if name.is_empty() {
                None
            } else {
                Some(name.to_string())
            }
        })
        .collect()
}

pub fn is_virtual_linux_sink(name: &str) -> bool {
    let low = name.to_lowercase();
    low.contains("orchestria") || low.contains("null")
}

/// Internal hardware sinks (e.g. Asahi Linux `RawSpeakers` behind a speaker-safety convolver)
/// must never be chosen as the system default sink, or PipeWire/WirePlumber links fail to activate.
pub fn is_internal_raw_linux_sink(name: &str) -> bool {
    let low = name.to_lowercase();
    low.contains("rawspeakers") || low.contains("raw_speakers")
}

/// Priority tier for choosing a physical Linux output sink when no explicit default is active:
/// `0` = external USB DAC / dongle / Bluetooth / headset,
/// `1` = built-in headphone jack (IEMs / wired headphones),
/// `2` = built-in speakers / convolver / HDMI / other.
pub fn linux_sink_priority(name: &str) -> u8 {
    linux_sink_priority_with_port(name, None)
}

fn linux_sink_priority_with_port(name: &str, active_port: Option<&str>) -> u8 {
    let low = name.to_lowercase();
    let port_low = active_port.unwrap_or("").to_lowercase();
    let combined = format!("{} {}", low, port_low);
    let has_token = |needle: &str| {
        combined
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|tok| tok == needle)
    };

    if low.starts_with("usb-")
        || low.contains(".usb-")
        || low.contains("bluez_output")
        || has_token("dac")
        || has_token("schiit")
        || has_token("fiio")
        || has_token("focusrite")
        || has_token("scarlett")
        || has_token("motu")
        || has_token("rme")
        || has_token("topping")
        || has_token("chord")
        || has_token("ifi")
        || has_token("qudelix")
        || has_token("dragonfly")
        || has_token("dongle")
        || combined.contains("headset")
    {
        0
    } else if combined.contains("headphone") {
        1
    } else {
        2
    }
}

/// Selects the best physical Linux output sink given `available_sinks` (already sorted by
/// `(priority, state_rank)`), the current OS `live_default` sink, and `current_sink`.
///
/// - If `live_default` is a real available physical sink, honors it directly.
/// - Otherwise (e.g. while `Orchestria_Audio` is the system default), upgrades immediately
///   to a higher-priority newly plugged sink (such as plugging IEMs into the headphone jack
///   or attaching a USB DAC dongle) and falls back cleanly when the current sink is unplugged.
pub fn select_preferred_linux_sink(
    available_sinks: &[String],
    live_default: Option<&str>,
    current_sink: Option<&str>,
) -> Option<String> {
    if let Some(def) = live_default {
        if available_sinks.iter().any(|s| s == def) {
            return Some(def.to_string());
        }
    }

    let best = available_sinks.first()?;
    if let Some(cur) = current_sink {
        if available_sinks.iter().any(|s| s == cur) {
            if linux_sink_priority(best) < linux_sink_priority(cur) {
                return Some(best.clone());
            }
            return Some(cur.to_string());
        }
    }

    Some(best.clone())
}

pub fn get_default_sink() -> Option<String> {
    let out = pactl_cmd().args(["get-default-sink"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// Parses `pactl list sinks` output into available, user-facing physical sink names,
/// excluding virtual sinks, internal raw speaker nodes, and unplugged (`not available`) ports,
/// and prioritizing active (`RUNNING` / `IDLE`) sinks first.
pub fn parse_available_physical_sinks(output: &str) -> Vec<String> {
    struct SinkInfo {
        name: String,
        state_rank: u8, // 0 = RUNNING, 1 = IDLE, 2 = SUSPENDED/other
        active_port: Option<String>,
        unavailable_ports: Vec<String>,
    }

    let mut sinks: Vec<SinkInfo> = Vec::new();
    let mut current: Option<SinkInfo> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("Sink #") {
            if let Some(s) = current.take() {
                sinks.push(s);
            }
            current = Some(SinkInfo {
                name: String::new(),
                state_rank: 2,
                active_port: None,
                unavailable_ports: Vec::new(),
            });
            continue;
        }
        let Some(ref mut s) = current else {
            continue;
        };
        if let Some(rest) = trimmed.strip_prefix("Name:") {
            s.name = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("State:") {
            let st = rest.trim().to_uppercase();
            s.state_rank = if st == "RUNNING" {
                0
            } else if st == "IDLE" {
                1
            } else {
                2
            };
        } else if let Some(rest) = trimmed.strip_prefix("Active Port:") {
            s.active_port = Some(rest.trim().to_string());
        } else if trimmed.contains("not available)") {
            if let Some((port_name, _)) = trimmed.split_once(':') {
                s.unavailable_ports.push(port_name.trim().to_string());
            }
        }
    }
    if let Some(s) = current {
        sinks.push(s);
    }

    let mut filtered: Vec<(u8, u8, String)> = sinks
        .into_iter()
        .filter(|s| {
            !s.name.is_empty()
                && !is_virtual_linux_sink(&s.name)
                && !is_internal_raw_linux_sink(&s.name)
                && !s
                    .active_port
                    .as_ref()
                    .map(|ap| s.unavailable_ports.iter().any(|u| u == ap))
                    .unwrap_or(false)
        })
        .map(|s| {
            let prio = linux_sink_priority_with_port(&s.name, s.active_port.as_deref());
            (prio, s.state_rank, s.name)
        })
        .collect();

    filtered.sort_by_key(|(prio, rank, _)| (*prio, *rank));
    filtered.into_iter().map(|(_, _, name)| name).collect()
}

pub fn list_physical_sinks() -> Vec<String> {
    if let Ok(out) = pactl_cmd().args(["list", "sinks"]).output() {
        if out.status.success() {
            let avail = parse_available_physical_sinks(&String::from_utf8_lossy(&out.stdout));
            if !avail.is_empty() {
                return avail;
            }
        }
    }
    let Ok(out) = pactl_cmd().args(["list", "short", "sinks"]).output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    parse_pactl_sinks(&String::from_utf8_lossy(&out.stdout))
        .into_iter()
        .filter(|s| !is_virtual_linux_sink(s) && !is_internal_raw_linux_sink(s))
        .collect()
}

/// Ensures PipeWire/PulseAudio is pointing at a real user-facing sink (not a stranded
/// `Orchestria_Audio` null sink or an internal `RawSpeakers` node) before opening an ALSA stream.
pub fn ensure_valid_default_sink_before_open() {
    let needs_restore = match get_default_sink() {
        None => true,
        Some(cur) => is_virtual_linux_sink(&cur) || is_internal_raw_linux_sink(&cur),
    };
    if needs_restore {
        if let Some(first_phys) = list_physical_sinks().first() {
            let _ = set_default_sink(first_phys);
        }
    }
}

pub fn set_default_sink(sink_name: &str) -> Result<(), String> {
    let out = pactl_cmd()
        .args(["set-default-sink", sink_name])
        .output()
        .map_err(|e| format!("Failed to invoke pactl: {}", e))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("pactl set-default-sink '{}' failed", sink_name))
    }
}

/// Ensures the user-space `Orchestria_Audio` virtual sink exists, returning its PulseAudio module ID if newly created.
pub fn ensure_virtual_sink() -> Result<Option<u32>, String> {
    if let Ok(out) = pactl_cmd().args(["list", "short", "sinks"]).output() {
        if out.status.success() {
            let existing = parse_pactl_sinks(&String::from_utf8_lossy(&out.stdout));
            if existing.iter().any(|s| s == ORCHESTRIA_LINUX_SINK) {
                ensure_virtual_sink_audible();
                return Ok(None);
            }
        }
    }

    let out = pactl_cmd()
        .args([
            "load-module",
            "module-null-sink",
            &format!("sink_name={}", ORCHESTRIA_LINUX_SINK),
            "rate=48000",
            "channels=2",
            "sink_properties=device.description=Orchestria_Audio state.restore-props=false",
        ])
        .output()
        .map_err(|e| {
            format!(
                "Failed to execute pactl (install pipewire-pulse or pulseaudio-utils): {}",
                e
            )
        })?;

    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Failed to create virtual sink {}: {}",
            ORCHESTRIA_LINUX_SINK,
            err.trim()
        ));
    }

    let mod_id = String::from_utf8_lossy(&out.stdout)
        .trim()
        .parse::<u32>()
        .ok();
    ensure_virtual_sink_audible();
    Ok(mod_id)
}

fn find_sink_index(sink_name: &str) -> Option<String> {
    let out = pactl_cmd().args(["list", "short", "sinks"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let mut cols = line.split_whitespace();
        let idx = cols.next()?;
        let name = cols.next()?;
        if name == sink_name {
            return Some(idx.to_string());
        }
    }
    None
}

pub fn teardown_virtual_sink(module_id: Option<u32>, saved_sink: Option<&str>) {
    let orch_sink_idx = find_sink_index(ORCHESTRIA_LINUX_SINK);
    let default_is_orch = get_default_sink()
        .as_deref()
        .map(is_virtual_linux_sink)
        .unwrap_or(false);

    // Do not disturb desktop audio if Orchestria's virtual sink was never active.
    if module_id.is_none() && orch_sink_idx.is_none() && !default_is_orch {
        return;
    }

    let physical = list_physical_sinks();
    let restore_target = saved_sink
        .filter(|s| physical.iter().any(|p| p == s))
        .map(|s| s.to_string())
        .or_else(|| physical.into_iter().next());

    if let Some(ref sink) = restore_target {
        if default_is_orch || module_id.is_some() {
            let _ = set_default_sink(sink);
        }
        // Only move desktop apps currently routed through `Orchestria_Audio` back onto the physical sink.
        if let Some(ref idx) = orch_sink_idx {
            move_user_sink_inputs_from_sink(std::process::id(), idx, sink);
        }
    }

    if let Some(id) = module_id {
        let _ = pactl_cmd()
            .args(["unload-module", &id.to_string()])
            .output();
    }
}

pub fn is_virtual_sink_ready() -> bool {
    let Ok(out) = pactl_cmd().args(["list", "short", "sinks"]).output() else {
        return false;
    };
    if !out.status.success() {
        return false;
    }
    parse_pactl_sinks(&String::from_utf8_lossy(&out.stdout))
        .iter()
        .any(|s| s == ORCHESTRIA_LINUX_SINK)
}

#[derive(Debug, Default)]
struct ParsedSinkInput {
    id: String,
    sink_field: String,
    muted: bool,
    volume_scalar: Option<f32>,
    is_orchestria: bool,
    is_internal_filter: bool,
}

fn parse_sink_inputs(text: &str, pid: u32) -> Vec<ParsedSinkInput> {
    let pid_needle = format!("application.process.id = \"{}\"", pid);
    let mut out = Vec::new();
    let mut current: Option<ParsedSinkInput> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            if let Some(prev) = current.take() {
                out.push(prev);
            }
            current = Some(ParsedSinkInput {
                id: rest.trim().to_string(),
                ..Default::default()
            });
            continue;
        }
        let Some(ref mut cur) = current else {
            continue;
        };
        if let Some(rest) = trimmed.strip_prefix("Sink:") {
            cur.sink_field = rest.trim().to_string();
        } else if let Some(rest) = trimmed.strip_prefix("Mute:") {
            cur.muted = rest.trim().eq_ignore_ascii_case("yes");
        } else if trimmed.starts_with("Volume:") {
            cur.volume_scalar = parse_pactl_sink_volume_scalar(trimmed);
        } else if trimmed == pid_needle
            || trimmed.contains("PipeWire ALSA [orchestria]")
            || trimmed == "application.name = \"Orchestria\""
            || trimmed == "node.name = \"Orchestria\""
            || trimmed == "media.name = \"Orchestria DSP Output\""
        {
            cur.is_orchestria = true;
        } else if trimmed.contains("effect_output.")
            || trimmed.contains("audio_effect.")
            || trimmed.to_ascii_lowercase().contains("convolver")
        {
            cur.is_internal_filter = true;
        }
    }
    if let Some(prev) = current {
        out.push(prev);
    }
    out
}

/// Pure parser selecting Orchestria's own sink-input IDs that are muted or at near-zero volume
/// (e.g. when WirePlumber left a `pacat` stream at 0% / -inf dB).
pub fn parse_inaudible_orchestria_sink_input_ids(text: &str, pid: u32) -> Vec<String> {
    parse_sink_inputs(text, pid)
        .into_iter()
        .filter(|s| {
            !s.id.is_empty()
                && s.is_orchestria
                && (s.muted || s.volume_scalar.map(|v| v < 0.05).unwrap_or(false))
        })
        .map(|s| s.id)
        .collect()
}

/// Pure parser selecting Orchestria's own sink-input IDs (both ALSA and `pacat` child streams).
pub fn parse_orchestria_sink_input_ids(text: &str, pid: u32) -> Vec<String> {
    parse_sink_inputs(text, pid)
        .into_iter()
        .filter(|s| !s.id.is_empty() && s.is_orchestria)
        .map(|s| s.id)
        .collect()
}

/// Pure parser selecting Orchestria's own sink-input IDs that landed on any sink other than
/// `target_sink_idx` (for example, when PipeWire/WirePlumber overrides `pacat --device` and
/// routes Orchestria back into `Orchestria_Audio`, causing a silent feedback loop).
pub fn parse_misrouted_orchestria_sink_input_ids(
    text: &str,
    pid: u32,
    target_sink_idx: &str,
) -> Vec<String> {
    parse_sink_inputs(text, pid)
        .into_iter()
        .filter(|s| !s.id.is_empty() && s.is_orchestria && s.sink_field != target_sink_idx)
        .map(|s| s.id)
        .collect()
}

/// Pure parser selecting normal desktop app sink-input IDs (e.g. Firefox, Chrome, mpv) while
/// strictly excluding Orchestria's own output and PipeWire internal filter/convolver nodes
/// (such as Asahi Linux's `effect_output.j413-convolver` speaker safety chain).
pub fn parse_movable_user_sink_input_ids(text: &str, pid: u32) -> Vec<String> {
    parse_sink_inputs(text, pid)
        .into_iter()
        .filter(|s| {
            !s.id.is_empty()
                && !s.is_orchestria
                && !s.is_internal_filter
                && s.sink_field != "4294967295"
        })
        .map(|s| s.id)
        .collect()
}

/// Moves any PipeWire/PulseAudio sink-inputs belonging to Orchestria (`pid`, ALSA, or `pacat`)
/// onto `target_sink` so Orchestria's own output never feeds back into `Orchestria_Audio`,
/// and heals any muted / 0% Orchestria output stream back to unity gain.
pub fn route_pid_sink_inputs(pid: u32, target_sink: &str) {
    let Ok(out) = pactl_cmd().args(["list", "sink-inputs"]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for id in parse_orchestria_sink_input_ids(&text, pid) {
        let _ = pactl_cmd()
            .args(["move-sink-input", &id, target_sink])
            .output();
    }
    for id in parse_inaudible_orchestria_sink_input_ids(&text, pid) {
        let _ = pactl_cmd().args(["set-sink-input-mute", &id, "0"]).output();
        let _ = pactl_cmd()
            .args(["set-sink-input-volume", &id, "100%"])
            .output();
    }
}

/// Verifies that Orchestria's own sink-input is actually attached to `target_sink` (not
/// stranded on `Orchestria_Audio` or another sink by WirePlumber stream-restore / pro-audio
/// channel-map mismatch), unmutes/heals any 0% Orchestria stream, and moves it only when
/// misrouted. Returns the number of streams moved.
pub fn ensure_pid_sink_inputs_routed(pid: u32, target_sink: &str) -> usize {
    if target_sink.is_empty() || is_virtual_linux_sink(target_sink) {
        return 0;
    }
    let Some(target_idx) = find_sink_index(target_sink) else {
        return 0;
    };
    let Ok(out) = pactl_cmd().args(["list", "sink-inputs"]).output() else {
        return 0;
    };
    if !out.status.success() {
        return 0;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut moved = 0;
    for id in parse_misrouted_orchestria_sink_input_ids(&text, pid, &target_idx) {
        if pactl_cmd()
            .args(["move-sink-input", &id, target_sink])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        {
            moved += 1;
        }
    }
    for id in parse_inaudible_orchestria_sink_input_ids(&text, pid) {
        let _ = pactl_cmd().args(["set-sink-input-mute", &id, "0"]).output();
        let _ = pactl_cmd()
            .args(["set-sink-input-volume", &id, "100%"])
            .output();
    }
    moved
}

/// Moves active user desktop app playback streams (e.g. already-playing browser/mpv videos)
/// onto `target_sink` without ever touching Orchestria's own output or PipeWire DSP convolvers.
pub fn move_user_sink_inputs(pid: u32, target_sink: &str) {
    let Ok(out) = pactl_cmd().args(["list", "sink-inputs"]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for id in parse_movable_user_sink_input_ids(&text, pid) {
        let _ = pactl_cmd()
            .args(["move-sink-input", &id, target_sink])
            .output();
    }
}

/// Moves only user sink-inputs currently attached to `from_sink_idx` onto `target_sink`.
fn move_user_sink_inputs_from_sink(pid: u32, from_sink_idx: &str, target_sink: &str) {
    let Ok(out) = pactl_cmd().args(["list", "sink-inputs"]).output() else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    for s in parse_sink_inputs(&text, pid) {
        if !s.id.is_empty()
            && !s.is_orchestria
            && !s.is_internal_filter
            && s.sink_field == from_sink_idx
        {
            let _ = pactl_cmd()
                .args(["move-sink-input", &s.id, target_sink])
                .output();
        }
    }
}

pub fn install_driver_gui() -> Result<DriverInstallOutcome, String> {
    let stack = check_linux_audio_stack();
    if !stack.is_system_wide_ready() {
        let missing = if stack.missing_tools.is_empty() {
            "PipeWire/PulseAudio daemon is not running".to_string()
        } else {
            format!(
                "Missing Linux audio tool(s): {}",
                stack.missing_tools.join(", ")
            )
        };
        let hint = stack
            .install_hint
            .unwrap_or_else(|| "Install pipewire-pulse / pulseaudio-utils".to_string());
        return Err(format!("{}. Run: {}", missing, hint));
    }
    ensure_virtual_sink()?;
    Ok(DriverInstallOutcome::ActivatedImmediate(
        "PipeWire/PulseAudio user-space virtual sink (Orchestria_Audio) activated with zero sudo."
            .to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pactl_short_sinks() {
        let sample = "\
42\talsa_output.pci-0000_00_1f.3.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tSUSPENDED
58\tOrchestria_Audio\tPipeWire\tfloat32le 2ch 48000Hz\tRUNNING
";
        let sinks = parse_pactl_sinks(sample);
        assert_eq!(
            sinks,
            vec![
                "alsa_output.pci-0000_00_1f.3.analog-stereo".to_string(),
                "Orchestria_Audio".to_string()
            ]
        );
        assert!(!is_virtual_linux_sink(&sinks[0]));
        assert!(is_virtual_linux_sink(&sinks[1]));
        assert!(is_internal_raw_linux_sink(
            "alsa_output.platform-sound.RawSpeakers"
        ));
        assert!(!is_internal_raw_linux_sink("audio_effect.j413-convolver"));
    }

    #[test]
    fn skips_unplugged_headphones_and_raw_speakers_when_selecting_sink() {
        let sample = "\
Sink #61
\tState: SUSPENDED
\tName: alsa_output.platform-sound.HiFi__Headphones__sink
\tPorts:
\t\t[Out] Headphones: Headphones (type: Headphones, priority: 300, availability group: Headphone, not available)
\tActive Port: [Out] Headphones

Sink #62
\tState: RUNNING
\tName: alsa_output.platform-sound.RawSpeakers

Sink #87
\tState: RUNNING
\tName: audio_effect.j413-convolver

Sink #123
\tState: SUSPENDED
\tName: Orchestria_Audio
";
        let avail = parse_available_physical_sinks(sample);
        assert_eq!(avail, vec!["audio_effect.j413-convolver".to_string()]);
    }

    #[test]
    fn plugged_in_headphones_outrank_running_speakers_and_hotplug_switches() {
        let sample = "\
Sink #64
\tState: SUSPENDED
\tName: alsa_output.platform-sound.HiFi__Headphones__sink
\tPorts:
\t\t[Out] Headphones: Headphones (type: Headphones, priority: 300, availability group: Headphone, available)
\tActive Port: [Out] Headphones

Sink #81
\tState: RUNNING
\tName: audio_effect.j413-convolver

Sink #458
\tState: RUNNING
\tName: Orchestria_Audio
";
        let avail = parse_available_physical_sinks(sample);
        assert_eq!(
            avail,
            vec![
                "alsa_output.platform-sound.HiFi__Headphones__sink".to_string(),
                "audio_effect.j413-convolver".to_string(),
            ]
        );

        // Plugging IEMs into headphone jack while Orchestria_Audio is default upgrades speakers -> headphones
        assert_eq!(
            select_preferred_linux_sink(
                &avail,
                Some("Orchestria_Audio"),
                Some("audio_effect.j413-convolver"),
            ),
            Some("alsa_output.platform-sound.HiFi__Headphones__sink".to_string())
        );

        // Unplugging headphones falls back cleanly to speakers
        let speakers_only = vec!["audio_effect.j413-convolver".to_string()];
        assert_eq!(
            select_preferred_linux_sink(
                &speakers_only,
                Some("Orchestria_Audio"),
                Some("alsa_output.platform-sound.HiFi__Headphones__sink"),
            ),
            Some("audio_effect.j413-convolver".to_string())
        );

        // Plugging in an external USB DAC upgrades headphones -> USB DAC
        let with_dac = vec![
            "alsa_output.usb-Apple__Inc_USB-C_to_3.5mm_Headphone_Jack_Adapter-00.analog-stereo"
                .to_string(),
            "alsa_output.platform-sound.HiFi__Headphones__sink".to_string(),
            "audio_effect.j413-convolver".to_string(),
        ];
        assert_eq!(
            select_preferred_linux_sink(
                &with_dac,
                Some("Orchestria_Audio"),
                Some("alsa_output.platform-sound.HiFi__Headphones__sink"),
            ),
            Some(
                "alsa_output.usb-Apple__Inc_USB-C_to_3.5mm_Headphone_Jack_Adapter-00.analog-stereo"
                    .to_string()
            )
        );

        // Explicit physical OS default is always honored directly
        assert_eq!(
            select_preferred_linux_sink(
                &avail,
                Some("audio_effect.j413-convolver"),
                Some("alsa_output.platform-sound.HiFi__Headphones__sink"),
            ),
            Some("audio_effect.j413-convolver".to_string())
        );
    }

    #[test]
    fn parses_orchestria_pacat_and_user_streams_excluding_convolver() {
        let sample = "\
Sink Input #86
\tSink: 4294967295
\t\tnode.name = \"effect_output.j413-convolver\"
\t\tmedia.name = \"MacBook Air J413 Speakers DSP Out\"

Sink Input #18502
\tSink: 64
\t\tapplication.process.id = \"207121\"
\t\tapplication.name = \"mpv\"
\t\tnode.name = \"mpv\"

Sink Input #19030
\tSink: 64
\t\tapplication.process.id = \"213877\"
\t\tapplication.name = \"Orchestria\"
\t\tnode.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"
";
        assert_eq!(
            parse_orchestria_sink_input_ids(sample, 99999),
            vec!["19030".to_string()]
        );
        assert_eq!(
            parse_movable_user_sink_input_ids(sample, 99999),
            vec!["18502".to_string()]
        );
    }

    #[test]
    fn test_parse_pactl_sink_volume_scalar() {
        let stereo = "Volume: front-left: 42598 /  65% / -11.24 dB,   front-right: 42598 /  65% / -11.24 dB\n        balance 0.00";
        assert!((parse_pactl_sink_volume_scalar(stereo).unwrap() - 0.65).abs() < 1e-4);

        let asymmetric =
            "Volume: front-left: 39321 /  60% / -13.31 dB,   front-right: 52428 /  80% / -5.81 dB";
        assert!((parse_pactl_sink_volume_scalar(asymmetric).unwrap() - 0.70).abs() < 1e-4);

        let mono = "Volume: mono: 65536 / 100% / 0.00 dB";
        assert!((parse_pactl_sink_volume_scalar(mono).unwrap() - 1.0).abs() < 1e-4);

        let muted = "Volume: front-left: 0 /   0% / -inf dB";
        assert!((parse_pactl_sink_volume_scalar(muted).unwrap() - 0.0).abs() < 1e-4);

        let boosted = "Volume: front-left: 78643 / 120% / 4.75 dB";
        assert!((parse_pactl_sink_volume_scalar(boosted).unwrap() - 1.2).abs() < 1e-4);

        assert!(parse_pactl_sink_volume_scalar("invalid output").is_none());
    }

    #[test]
    fn distro_audio_install_hint_matches_major_linux_distros() {
        assert!(distro_audio_install_hint("ID=arch\n").contains("pacman -S pipewire-pulse"));
        assert!(distro_audio_install_hint("ID=ubuntu\nID_LIKE=debian\n").contains("apt install"));
        assert!(distro_audio_install_hint("ID=debian\n").contains("apt install"));
        assert!(distro_audio_install_hint("ID=fedora\n").contains("dnf install"));
        assert!(distro_audio_install_hint("ID=opensuse-tumbleweed\n").contains("zypper install"));
        assert!(distro_audio_install_hint("ID=void\n").contains("xbps-install"));
        assert!(distro_audio_install_hint("ID=alpine\n").contains("apk add"));
        assert!(distro_audio_install_hint("ID=nixos\n").contains("services.pipewire.pulse.enable"));
        assert!(distro_audio_install_hint("").contains("pipewire-pulse"));
    }

    #[test]
    fn parse_pactl_server_name_extracts_pipewire_and_pulseaudio() {
        let pw = "User Name: user\nServer Name: PulseAudio (on PipeWire 1.2.7)\nServer Version: 15.0.0\n";
        assert_eq!(
            parse_pactl_server_name(pw).as_deref(),
            Some("PulseAudio (on PipeWire 1.2.7)")
        );
        assert!(parse_pactl_server_name("no server field here").is_none());
    }

    #[test]
    fn linux_audio_stack_requires_pactl_pacat_parec_and_server() {
        let mut status = LinuxAudioStackStatus {
            has_pactl: true,
            has_pacat: true,
            has_parec: true,
            server_reachable: true,
            server_name: Some("PulseAudio (on PipeWire 1.2.7)".to_string()),
            missing_tools: Vec::new(),
            install_hint: None,
        };
        assert!(status.is_system_wide_ready());

        status.has_pacat = false;
        assert!(!status.is_system_wide_ready());

        status.has_pacat = true;
        status.server_reachable = false;
        assert!(!status.is_system_wide_ready());
    }

    #[test]
    fn parses_pipewire_min_quantum_from_pw_metadata() {
        let sample = "\
Found \"settings\" metadata 32
update: id:0 key:'clock.rate' value:'48000' type:''
update: id:0 key:'clock.quantum' value:'1024' type:''
update: id:0 key:'clock.min-quantum' value:'512' type:''
update: id:0 key:'clock.max-quantum' value:'2048' type:''
";
        assert_eq!(parse_pipewire_min_quantum(sample), Some(512));
        assert_eq!(parse_pipewire_min_quantum("no metadata"), None);
    }

    #[test]
    fn detects_misrouted_orchestria_pacat_stream_on_virtual_sink() {
        let sample = "\
Sink Input #64589
\tSink: 59346
\tProperties:
\t\tapplication.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"
\t\tapplication.process.id = \"605213\"
\t\tapplication.process.binary = \"pacat\"
\t\ttarget.object = \"alsa_output.usb-Focusrite_Scarlett_18i6_USB_00006B46-00.pro-output-0\"
\t\tnode.name = \"Orchestria\"

Sink Input #64590
\tSink: 61969
\tProperties:
\t\tapplication.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"
\t\tapplication.process.id = \"605214\"
";
        assert_eq!(
            parse_misrouted_orchestria_sink_input_ids(sample, 581944, "61969"),
            vec!["64589".to_string()]
        );
        assert!(
            parse_misrouted_orchestria_sink_input_ids(sample, 581944, "59346")
                .contains(&"64590".to_string())
        );
    }

    #[test]
    fn detects_muted_or_zero_volume_orchestria_sink_inputs() {
        let sample = "\
Sink Input #40849
\tSink: 26465
\tMute: no
\tVolume: front-left: 0 /   0% / -inf dB,   front-right: 0 /   0% / -inf dB
\tProperties:
\t\tapplication.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"

Sink Input #40850
\tSink: 26465
\tMute: yes
\tVolume: front-left: 65536 / 100% / 0.00 dB,   front-right: 65536 / 100% / 0.00 dB
\tProperties:
\t\tapplication.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"

Sink Input #40851
\tSink: 26465
\tMute: no
\tVolume: front-left: 65536 / 100% / 0.00 dB,   front-right: 65536 / 100% / 0.00 dB
\tProperties:
\t\tapplication.name = \"Orchestria\"
\t\tmedia.name = \"Orchestria DSP Output\"

Sink Input #40852
\tSink: 26465
\tMute: yes
\tVolume: front-left: 0 /   0% / -inf dB,   front-right: 0 /   0% / -inf dB
\tProperties:
\t\tapplication.name = \"Firefox\"
";
        assert_eq!(
            parse_inaudible_orchestria_sink_input_ids(sample, 99999),
            vec!["40849".to_string(), "40850".to_string()]
        );
    }
}
