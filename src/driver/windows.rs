//! Windows WASAPI Virtual Audio Endpoint discovery, native Win32 COM `IMMDeviceEnumerator` +
//! `IPolicyConfig` endpoint switching, 1-click guided VB-Cable UAC setup, and 3010
//! (`ERROR_SUCCESS_REBOOT_REQUIRED`) reboot handling.

#![cfg_attr(not(target_os = "windows"), allow(dead_code))]

use super::DriverInstallOutcome;
use std::path::PathBuf;
#[cfg(target_os = "windows")]
use std::process::Command;

/// Official VB-Audio Virtual Cable download URL (Microsoft WHQL-signed driver).
pub const VBCABLE_OFFICIAL_ZIP_URL: &str =
    "https://download.vb-audio.com/Download_CABLE/VBCABLE_Driver_Pack45.zip";

/// Headless GitHub Actions `windows-latest` runners lack audio hardware and throw COM access
/// violations when probing WASAPI endpoints. Local user desktops always return `false`.
pub fn is_headless_windows_ci() -> bool {
    std::env::var_os("CI").is_some() || std::env::var_os("GITHUB_ACTIONS").is_some()
}

/// Identifies virtual loopback/cable endpoints so Orchestria never outputs back into itself (avoiding echo).
pub fn is_virtual_windows_endpoint(name: &str) -> bool {
    let low = name.to_lowercase();
    low.contains("orchestria")
        || low.contains("vb-audio")
        || low.contains("cable input")
        || low.contains("cable output")
        || low.contains("voicemeeter")
        || low.contains("virtual audio")
}

/// Priority score for selecting the best virtual playback sink on Windows (`0` = highest priority).
fn virtual_sink_priority(name: &str) -> Option<u8> {
    let low = name.to_lowercase();
    if low.contains("orchestria") {
        Some(0)
    } else if low.contains("cable input")
        || (low.contains("vb-audio") && !low.contains("voicemeeter"))
    {
        Some(1)
    } else if low.contains("voicemeeter") {
        Some(2)
    } else if low.contains("virtual audio") {
        Some(3)
    } else {
        None
    }
}

/// Pure selector picking the highest-priority virtual playback endpoint from a list of endpoint names.
pub fn select_best_virtual_endpoint(devices: &[String]) -> Option<String> {
    devices
        .iter()
        .filter_map(|name| virtual_sink_priority(name).map(|prio| (prio, name)))
        .min_by_key(|(prio, _)| *prio)
        .map(|(_, name)| name.clone())
}

/// Pure selector picking the best physical playback endpoint (USB DAC > Headphones > Speakers > Other).
pub fn select_best_physical_endpoint(devices: &[String]) -> Option<String> {
    devices
        .iter()
        .filter(|name| !name.trim().is_empty() && !is_virtual_windows_endpoint(name))
        .min_by_key(|name| {
            let low = name.to_lowercase();
            if low.contains("dac")
                || low.contains("ibasso")
                || low.contains("fiio")
                || low.contains("schiit")
                || low.contains("chord")
                || low.contains("ifi")
                || low.contains("topping")
                || low.contains("usb")
            {
                0u8
            } else if low.contains("headphone")
                || low.contains("headset")
                || low.contains("earphone")
            {
                1u8
            } else if low.contains("speaker") || low.contains("realtek") {
                2u8
            } else {
                3u8
            }
        })
        .cloned()
}

/// Maps a Windows driver installer / `pnputil` / VB-Cable exit code to an installation outcome.
pub fn parse_windows_driver_exit_code(code: i32) -> Result<DriverInstallOutcome, String> {
    match code {
        0 => Ok(DriverInstallOutcome::ActivatedImmediate(
            "Windows Virtual Audio Endpoint installed and ready.".to_string(),
        )),
        3010 | 1641 => Ok(DriverInstallOutcome::RebootRequired(
            "Windows requires a one-time restart (exit 3010) to register the virtual audio endpoint."
                .to_string(),
        )),
        1223 | 1602 => {
            Err("Windows UAC administrator authorization was canceled by the user.".to_string())
        }
        other => Err(format!(
            "Windows virtual audio driver installer exited with code {}.",
            other
        )),
    }
}

/// Locates a bundled Windows virtual audio driver `.inf` or installer `.exe`/`.msi` beside `orchestria.exe`
/// or in Orchestria's user driver cache.
pub fn locate_windows_driver_installer() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            candidates.push(exe_dir.join("drivers").join("OrchestriaAudio.inf"));
            candidates.push(exe_dir.join("OrchestriaAudio.inf"));
            candidates.push(exe_dir.join("OrchestriaVirtualAudioSetup.exe"));
            candidates.push(exe_dir.join("OrchestriaVirtualAudio.msi"));
            candidates.push(exe_dir.join("VBCABLE_Setup_x64.exe"));
        }
    }
    let cache_dir = super::bundle::user_driver_cache_dir();
    candidates.push(cache_dir.join("OrchestriaAudio.inf"));
    candidates.push(
        cache_dir
            .join("drivers")
            .join("vbcable_pack")
            .join("VBCABLE_Setup_x64.exe"),
    );
    candidates.push(cache_dir.join("drivers").join("VBCABLE_Setup_x64.exe"));

    candidates.into_iter().find(|p| p.is_file())
}

#[cfg(target_os = "windows")]
#[allow(dead_code)]
mod win32_com {
    use std::ffi::c_void;
    use std::ptr;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct PropertyKey {
        fmtid: Guid,
        pid: u32,
    }

    #[repr(C)]
    struct PropVariant {
        vt: u16,
        reserved1: u16,
        reserved2: u16,
        reserved3: u16,
        data_ptr: *mut u16,
        _pad: usize,
    }

    const CLSCTX_ALL: u32 = 23;
    const COINIT_MULTITHREADED: u32 = 0x0;
    const RPC_E_CHANGED_MODE: i32 = -2147417850; // 0x80010106
    const E_RENDER: u32 = 0;
    const E_CONSOLE: u32 = 0;
    const E_MULTIMEDIA: u32 = 1;
    const E_COMMUNICATIONS: u32 = 2;
    const DEVICE_STATE_ACTIVE: u32 = 0x0000_0001;
    const STGM_READ: u32 = 0;
    const VT_LPWSTR: u16 = 31;

    const CLSID_MM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xBCDE_0395,
        data2: 0xE52F,
        data3: 0x467C,
        data4: [0x8E, 0x3D, 0xC4, 0x57, 0x92, 0x91, 0x69, 0x2E],
    };

    const IID_IMM_DEVICE_ENUMERATOR: Guid = Guid {
        data1: 0xA956_64D2,
        data2: 0x9614,
        data3: 0x4F35,
        data4: [0xA7, 0x46, 0xDE, 0x8D, 0xB6, 0x36, 0x17, 0xE6],
    };

    const PKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
        fmtid: Guid {
            data1: 0xA45C_254E,
            data2: 0xDF1C,
            data3: 0x4EFD,
            data4: [0x80, 0x20, 0x67, 0xD1, 0x46, 0xA8, 0x50, 0xE0],
        },
        pid: 14,
    };

    const CLSID_POLICY_CONFIG_CLIENT: Guid = Guid {
        data1: 0x870A_F99C,
        data2: 0x171D,
        data3: 0x4F9E,
        data4: [0xAF, 0x0D, 0xE6, 0x3D, 0xF4, 0x0C, 0x2B, 0xC9],
    };

    const IID_IPOLICY_CONFIG: Guid = Guid {
        data1: 0xF867_9F50,
        data2: 0x850A,
        data3: 0x41CF,
        data4: [0x9C, 0x72, 0x43, 0x0F, 0x29, 0x02, 0x90, 0xC8],
    };

    #[repr(C)]
    struct IUnknownVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IMMDeviceEnumeratorVtbl {
        base: IUnknownVtbl,
        enum_audio_endpoints: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            u32,
            u32,
            *mut *mut IMMDeviceCollection,
        ) -> i32,
        get_default_audio_endpoint: unsafe extern "system" fn(
            *mut IMMDeviceEnumerator,
            u32,
            u32,
            *mut *mut IMMDevice,
        ) -> i32,
    }

    #[repr(C)]
    struct IMMDeviceEnumerator {
        lp_vtbl: *const IMMDeviceEnumeratorVtbl,
    }

    #[repr(C)]
    struct IMMDeviceCollectionVtbl {
        base: IUnknownVtbl,
        get_count: unsafe extern "system" fn(*mut IMMDeviceCollection, *mut u32) -> i32,
        item: unsafe extern "system" fn(*mut IMMDeviceCollection, u32, *mut *mut IMMDevice) -> i32,
    }

    #[repr(C)]
    struct IMMDeviceCollection {
        lp_vtbl: *const IMMDeviceCollectionVtbl,
    }

    #[repr(C)]
    struct IMMDeviceVtbl {
        base: IUnknownVtbl,
        activate: *const c_void,
        open_property_store:
            unsafe extern "system" fn(*mut IMMDevice, u32, *mut *mut IPropertyStore) -> i32,
        get_id: unsafe extern "system" fn(*mut IMMDevice, *mut *mut u16) -> i32,
    }

    #[repr(C)]
    struct IMMDevice {
        lp_vtbl: *const IMMDeviceVtbl,
    }

    #[repr(C)]
    struct IPropertyStoreVtbl {
        base: IUnknownVtbl,
        get_count: *const c_void,
        get_at: *const c_void,
        get_value: unsafe extern "system" fn(
            *mut IPropertyStore,
            *const PropertyKey,
            *mut PropVariant,
        ) -> i32,
    }

    #[repr(C)]
    struct IPropertyStore {
        lp_vtbl: *const IPropertyStoreVtbl,
    }

    #[repr(C)]
    struct IPolicyConfigVtbl {
        base: IUnknownVtbl,
        _slot3_get_mix_format: *const c_void,
        _slot4_get_device_format: *const c_void,
        _slot5_reset_device_format: *const c_void,
        _slot6_set_device_format: *const c_void,
        _slot7_get_processing_period: *const c_void,
        _slot8_set_processing_period: *const c_void,
        _slot9_get_share_mode: *const c_void,
        _slot10_set_share_mode: *const c_void,
        _slot11_get_property_value: *const c_void,
        _slot12_set_property_value: *const c_void,
        set_default_endpoint: unsafe extern "system" fn(*mut IPolicyConfig, *const u16, u32) -> i32,
    }

    #[repr(C)]
    struct IPolicyConfig {
        lp_vtbl: *const IPolicyConfigVtbl,
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoInitializeEx(pv_reserved: *mut c_void, dw_co_init: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            rclsid: *const Guid,
            p_unk_outer: *mut c_void,
            dw_cls_context: u32,
            riid: *const Guid,
            ppv: *mut *mut c_void,
        ) -> i32;
        fn CoTaskMemFree(pv: *mut c_void);
        fn PropVariantClear(pvar: *mut PropVariant) -> i32;
    }

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init() -> Result<Self, i32> {
            let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) };
            if hr >= 0 {
                Ok(Self {
                    should_uninit: true,
                })
            } else if hr == RPC_E_CHANGED_MODE {
                // Thread already initialized as STA — safe to proceed without uninitializing.
                Ok(Self {
                    should_uninit: false,
                })
            } else {
                Err(hr)
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    unsafe fn wide_ptr_to_string(ptr: *const u16) -> Option<String> {
        if ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *ptr.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        Some(String::from_utf16_lossy(slice))
    }

    unsafe fn release_com(ptr: *mut c_void) {
        if !ptr.is_null() {
            let vtbl = *(ptr as *const *const IUnknownVtbl);
            ((*vtbl).release)(ptr);
        }
    }

    unsafe fn device_friendly_name(dev: *mut IMMDevice) -> Option<String> {
        let mut store: *mut IPropertyStore = ptr::null_mut();
        let hr = ((*(*dev).lp_vtbl).open_property_store)(dev, STGM_READ, &mut store);
        if hr < 0 || store.is_null() {
            return None;
        }
        let mut pv = PropVariant {
            vt: 0,
            reserved1: 0,
            reserved2: 0,
            reserved3: 0,
            data_ptr: ptr::null_mut(),
            _pad: 0,
        };
        let hr_val = ((*(*store).lp_vtbl).get_value)(store, &PKEY_DEVICE_FRIENDLY_NAME, &mut pv);
        let name = if hr_val >= 0 && pv.vt == VT_LPWSTR {
            wide_ptr_to_string(pv.data_ptr)
        } else {
            None
        };
        let _ = PropVariantClear(&mut pv);
        release_com(store as *mut c_void);
        name
    }

    unsafe fn device_id_wide(dev: *mut IMMDevice) -> Option<Vec<u16>> {
        let mut id_ptr: *mut u16 = ptr::null_mut();
        let hr = ((*(*dev).lp_vtbl).get_id)(dev, &mut id_ptr);
        if hr < 0 || id_ptr.is_null() {
            return None;
        }
        let mut len = 0usize;
        while *id_ptr.add(len) != 0 && len < 1024 {
            len += 1;
        }
        let mut vec = std::slice::from_raw_parts(id_ptr, len + 1).to_vec();
        if vec.last().copied() != Some(0) {
            vec.push(0);
        }
        CoTaskMemFree(id_ptr as *mut c_void);
        Some(vec)
    }

    unsafe fn create_enumerator() -> Option<*mut IMMDeviceEnumerator> {
        let mut raw: *mut c_void = ptr::null_mut();
        let hr = CoCreateInstance(
            &CLSID_MM_DEVICE_ENUMERATOR,
            ptr::null_mut(),
            CLSCTX_ALL,
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut raw,
        );
        if hr >= 0 && !raw.is_null() {
            Some(raw as *mut IMMDeviceEnumerator)
        } else {
            None
        }
    }

    /// Returns `(device_id_utf16_nul, friendly_name)` for every active Windows playback endpoint.
    pub fn list_render_endpoints() -> Vec<(Vec<u16>, String)> {
        let Ok(_com) = ComGuard::init() else {
            return Vec::new();
        };
        unsafe {
            let Some(enumerator) = create_enumerator() else {
                return Vec::new();
            };
            let mut collection: *mut IMMDeviceCollection = ptr::null_mut();
            let hr = ((*(*enumerator).lp_vtbl).enum_audio_endpoints)(
                enumerator,
                E_RENDER,
                DEVICE_STATE_ACTIVE,
                &mut collection,
            );
            let mut results = Vec::new();
            if hr >= 0 && !collection.is_null() {
                let mut count = 0u32;
                if ((*(*collection).lp_vtbl).get_count)(collection, &mut count) >= 0 {
                    for i in 0..count {
                        let mut dev: *mut IMMDevice = ptr::null_mut();
                        if ((*(*collection).lp_vtbl).item)(collection, i, &mut dev) >= 0
                            && !dev.is_null()
                        {
                            if let (Some(id), Some(name)) =
                                (device_id_wide(dev), device_friendly_name(dev))
                            {
                                results.push((id, name));
                            }
                            release_com(dev as *mut c_void);
                        }
                    }
                }
                release_com(collection as *mut c_void);
            }
            release_com(enumerator as *mut c_void);
            results
        }
    }

    /// Returns the friendly name of the current Windows default playback endpoint.
    pub fn get_default_render_endpoint_name() -> Option<String> {
        let _com = ComGuard::init().ok()?;
        unsafe {
            let enumerator = create_enumerator()?;
            let mut dev: *mut IMMDevice = ptr::null_mut();
            let hr = ((*(*enumerator).lp_vtbl).get_default_audio_endpoint)(
                enumerator,
                E_RENDER,
                E_MULTIMEDIA,
                &mut dev,
            );
            let name = if hr >= 0 && !dev.is_null() {
                let n = device_friendly_name(dev);
                release_com(dev as *mut c_void);
                n
            } else {
                None
            };
            release_com(enumerator as *mut c_void);
            name
        }
    }

    /// Switches Windows default playback endpoint (Console + Multimedia + Communications) via `IPolicyConfig`.
    pub fn set_default_render_endpoint_by_name(needle: &str) -> Result<String, String> {
        let needle_low = needle.trim().to_lowercase();
        if needle_low.is_empty() {
            return Err("Empty Windows endpoint name.".to_string());
        }
        let endpoints = list_render_endpoints();
        let matched = endpoints
            .iter()
            .find(|(_, name)| name.eq_ignore_ascii_case(needle.trim()))
            .or_else(|| {
                endpoints
                    .iter()
                    .find(|(_, name)| name.to_lowercase().contains(&needle_low))
            })
            .ok_or_else(|| format!("Windows playback endpoint matching '{}' not found.", needle))?;

        let _com = ComGuard::init()
            .map_err(|hr| format!("CoInitializeEx failed with HRESULT 0x{:08X}", hr))?;

        unsafe {
            let mut raw: *mut c_void = ptr::null_mut();
            let hr = CoCreateInstance(
                &CLSID_POLICY_CONFIG_CLIENT,
                ptr::null_mut(),
                CLSCTX_ALL,
                &IID_IPOLICY_CONFIG,
                &mut raw,
            );
            if hr < 0 || raw.is_null() {
                return Err(format!(
                    "Could not instantiate IPolicyConfig (HRESULT 0x{:08X})",
                    hr
                ));
            }
            let policy = raw as *mut IPolicyConfig;
            let mut ok_any = false;
            for role in [E_CONSOLE, E_MULTIMEDIA, E_COMMUNICATIONS] {
                let r =
                    ((*(*policy).lp_vtbl).set_default_endpoint)(policy, matched.0.as_ptr(), role);
                if r >= 0 {
                    ok_any = true;
                }
            }
            release_com(raw);
            if ok_any {
                Ok(matched.1.clone())
            } else {
                Err(format!(
                    "IPolicyConfig::SetDefaultEndpoint failed for '{}'",
                    matched.1
                ))
            }
        }
    }
}

/// Lists all active Windows playback endpoint friendly names (via native COM).
pub fn list_playback_device_names() -> Vec<String> {
    if is_headless_windows_ci() {
        return Vec::new();
    }
    #[cfg(target_os = "windows")]
    {
        return win32_com::list_render_endpoints()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
    }
    #[cfg(not(target_os = "windows"))]
    Vec::new()
}

/// Lists all active physical (non-virtual) Windows playback endpoints, prioritized best-first.
pub fn list_physical_playback_device_names() -> Vec<String> {
    let mut devices: Vec<String> = list_playback_device_names()
        .into_iter()
        .filter(|name| !is_virtual_windows_endpoint(name))
        .collect();
    devices.sort_by_key(|name| {
        let low = name.to_lowercase();
        if low.contains("dac")
            || low.contains("usb")
            || low.contains("ibasso")
            || low.contains("fiio")
        {
            0u8
        } else if low.contains("headphone") || low.contains("headset") {
            1u8
        } else if low.contains("speaker") {
            2u8
        } else {
            3u8
        }
    });
    devices
}

/// Returns the exact friendly name of the best available virtual playback endpoint
/// (`Orchestria` > `CABLE Input (VB-Audio)` > `VoiceMeeter`), if installed and active.
pub fn detect_virtual_sink_name() -> Option<String> {
    if is_headless_windows_ci() {
        return None;
    }
    #[cfg(target_os = "windows")]
    {
        let com_devices = list_playback_device_names();
        if let Some(best) = select_best_virtual_endpoint(&com_devices) {
            return Some(best);
        }
        // Secondary fallback via CIM in case an endpoint is installed but temporarily disabled.
        let script = "Get-CimInstance Win32_SoundDevice | Where-Object { $_.Status -eq 'OK' -and ($_.Name -match 'Orchestria|VB-Audio|Virtual Audio|CABLE') } | Select-Object -First 1 -ExpandProperty Name";
        if let Ok(out) = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", script])
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                if !s.is_empty() {
                    return Some(s);
                }
            }
        }
    }
    None
}

/// Checks if a compatible virtual audio endpoint (Orchestria Virtual, VB-Cable, or VoiceMeeter) is present.
pub fn detect_virtual_sink_present() -> bool {
    detect_virtual_sink_name().is_some()
}

/// Downloads and extracts the official Microsoft-signed VB-Audio Virtual Cable installer
/// into Orchestria's user driver cache (`%APPDATA%\Orchestria\drivers\`).
#[cfg(target_os = "windows")]
fn download_and_stage_vbcable_installer() -> Result<PathBuf, String> {
    let driver_dir = super::bundle::user_driver_cache_dir().join("drivers");
    std::fs::create_dir_all(&driver_dir)
        .map_err(|e| format!("Failed to create driver cache directory: {}", e))?;

    let extract_dir = driver_dir.join("vbcable_pack");
    if let Some(cached_exe) = crate::harvest::bootstrap::ToolBootstrapper::find_extracted_binary(
        &extract_dir,
        "VBCABLE_Setup_x64.exe",
    ) {
        return Ok(cached_exe);
    }

    let zip_path = driver_dir.join("VBCABLE_Driver_Pack.zip");
    let _ = std::fs::remove_dir_all(&extract_dir);

    let url_escaped = VBCABLE_OFFICIAL_ZIP_URL.replace('\'', "''");
    let zip_escaped = zip_path.to_string_lossy().replace('\'', "''");
    let ext_escaped = extract_dir.to_string_lossy().replace('\'', "''");

    let ps_download = format!(
        "$ErrorActionPreference = 'Stop'; \
         try {{ [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 }} catch {{ [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12 }}; \
         Invoke-WebRequest -UseBasicParsing -Uri '{url_escaped}' -OutFile '{zip_escaped}'; \
         Expand-Archive -Path '{zip_escaped}' -DestinationPath '{ext_escaped}' -Force"
    );

    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &ps_download])
        .output()
        .map_err(|e| format!("Failed to download VB-Cable virtual audio driver: {}", e))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "Could not download VB-Audio Virtual Cable automatically ({}). You can install VB-Cable manually from vb-audio.com/Cable and press [R] to rescan.",
            stderr.trim()
        ));
    }

    let _ = std::fs::remove_file(&zip_path);
    let setup_exe = crate::harvest::bootstrap::ToolBootstrapper::find_extracted_binary(
        &extract_dir,
        "VBCABLE_Setup_x64.exe",
    )
    .ok_or_else(|| {
        "Downloaded VB-Cable archive did not contain VBCABLE_Setup_x64.exe.".to_string()
    })?;

    Ok(setup_exe)
}

/// Installs the Windows virtual audio driver via a single native UAC / Windows Hello prompt (`-Verb RunAs`).
/// Automatically uses any local bundled `.inf`/`.exe` installer if present, or performs a 1-click guided
/// download and installation of Microsoft-signed VB-Audio Virtual Cable (`VBCABLE_Setup_x64.exe -i -h`).
pub fn install_driver_gui() -> Result<DriverInstallOutcome, String> {
    if let Some(existing) = detect_virtual_sink_name() {
        return Ok(DriverInstallOutcome::ActivatedImmediate(format!(
            "Windows Virtual Audio Endpoint '{}' already active (zero-echo routing ready).",
            existing
        )));
    }

    #[cfg(target_os = "windows")]
    {
        if is_headless_windows_ci() {
            return Err("Headless Windows CI runner has no audio hardware.".to_string());
        }

        let installer_path = match locate_windows_driver_installer() {
            Some(local) => local,
            None => download_and_stage_vbcable_installer()?,
        };

        let path_str = installer_path.to_string_lossy().replace('\'', "''");
        let work_dir_str = installer_path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .to_string_lossy()
            .replace('\'', "''");
        let file_name = installer_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_inf = file_name.ends_with(".inf");
        let is_vbcable = file_name.contains("vbcable");
        let is_msi = file_name.ends_with(".msi");

        let launch_expr = if is_inf {
            format!(
                "Start-Process -FilePath 'pnputil.exe' -ArgumentList @('/add-driver', '{}', '/install') -WorkingDirectory '{}' -Verb RunAs -Wait -PassThru",
                path_str, work_dir_str
            )
        } else if is_vbcable {
            // `-i -h` installs VB-Cable silently with a single native UAC elevation prompt;
            // WorkingDirectory must point to the extracted folder so it finds its sibling .inf/.sys files.
            format!(
                "Start-Process -FilePath '{}' -ArgumentList @('-i', '-h') -WorkingDirectory '{}' -Verb RunAs -Wait -PassThru",
                path_str, work_dir_str
            )
        } else if is_msi {
            format!(
                "Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', '{}', '/qn', '/norestart') -WorkingDirectory '{}' -Verb RunAs -Wait -PassThru",
                path_str, work_dir_str
            )
        } else {
            format!(
                "Start-Process -FilePath '{}' -ArgumentList '/S' -WorkingDirectory '{}' -Verb RunAs -Wait -PassThru",
                path_str, work_dir_str
            )
        };
        // Catch Win32Exception 1223 when the user clicks "No" on UAC so Rust maps it cleanly to cancellation.
        let ps_cmd = format!(
            "try {{ $p = {}; exit $p.ExitCode }} catch {{ if ($_.Exception.NativeErrorCode -eq 1223 -or $_.Exception.Message -match 'canceled by the user') {{ exit 1223 }}; throw }}",
            launch_expr
        );

        let out = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps_cmd])
            .output()
            .map_err(|e| format!("Failed to invoke Windows UAC prompt: {}", e))?;

        let code = out.status.code().unwrap_or(1);
        let outcome = parse_windows_driver_exit_code(code)?;
        if matches!(outcome, DriverInstallOutcome::ActivatedImmediate(_)) {
            for _ in 0..20 {
                std::thread::sleep(std::time::Duration::from_millis(500));
                if let Some(found) = detect_virtual_sink_name() {
                    return Ok(DriverInstallOutcome::ActivatedImmediate(format!(
                        "Windows Virtual Audio Endpoint '{}' installed and verified.",
                        found
                    )));
                }
            }
            return Ok(DriverInstallOutcome::RebootRequired(
                "Virtual Audio driver installed, but Windows needs a quick restart to register the new endpoint."
                    .to_string(),
            ));
        }
        Ok(outcome)
    }

    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows driver installer is only valid on Windows hosts.".to_string())
    }
}

/// Switches Windows default playback endpoint natively via Win32 COM `IPolicyConfig`
/// (zero third-party PowerShell modules required).
pub fn set_default_playback_device_by_name(device_name: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        if is_headless_windows_ci() {
            return Ok(());
        }
        win32_com::set_default_render_endpoint_by_name(device_name).map(|_| ())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = device_name;
        Ok(())
    }
}

/// Returns the current Windows default playback endpoint name natively via Win32 COM `IMMDeviceEnumerator`.
pub fn get_default_playback_device_name() -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        if is_headless_windows_ci() {
            return None;
        }
        return win32_com::get_default_render_endpoint_name();
    }
    #[cfg(not(target_os = "windows"))]
    None
}

/// If Windows default playback is currently stranded on a virtual cable while idle, restores the
/// best physical speakers/headphones endpoint and returns its name.
pub fn rescue_stranded_virtual_output() -> Option<String> {
    let cur = get_default_playback_device_name()?;
    if !is_virtual_windows_endpoint(&cur) {
        return None;
    }
    let phys = list_physical_playback_device_names().into_iter().next()?;
    set_default_playback_device_by_name(&phys).ok()?;
    Some(phys)
}

pub fn trigger_system_reboot() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let status = Command::new("shutdown")
            .args(["/r", "/t", "2"])
            .status()
            .map_err(|e| format!("Failed to initiate Windows restart: {}", e))?;
        if status.success() {
            return Ok(());
        }
        return Err("Windows restart command returned a non-zero status.".to_string());
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err("Windows reboot helper called on non-Windows platform.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_exit_code_mapping_handles_success_reboot_and_cancel() {
        assert!(matches!(
            parse_windows_driver_exit_code(0),
            Ok(DriverInstallOutcome::ActivatedImmediate(_))
        ));
        assert!(matches!(
            parse_windows_driver_exit_code(3010),
            Ok(DriverInstallOutcome::RebootRequired(_))
        ));
        assert!(matches!(
            parse_windows_driver_exit_code(1641),
            Ok(DriverInstallOutcome::RebootRequired(_))
        ));
        assert!(parse_windows_driver_exit_code(1223).is_err());
        assert!(parse_windows_driver_exit_code(1602).is_err());
        assert!(parse_windows_driver_exit_code(5).is_err());
    }

    #[test]
    fn virtual_windows_endpoint_detection() {
        assert!(is_virtual_windows_endpoint("Orchestria Virtual Audio"));
        assert!(is_virtual_windows_endpoint(
            "CABLE Input (VB-Audio Virtual Cable)"
        ));
        assert!(is_virtual_windows_endpoint(
            "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)"
        ));
        assert!(!is_virtual_windows_endpoint("Speakers (Realtek(R) Audio)"));
        assert!(!is_virtual_windows_endpoint("iBasso DC03 Pro USB DAC"));
    }

    #[test]
    fn select_best_virtual_endpoint_prefers_orchestria_then_vbcable_then_voicemeeter() {
        let devices = vec![
            "Speakers (Realtek(R) Audio)".to_string(),
            "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)".to_string(),
            "CABLE Input (VB-Audio Virtual Cable)".to_string(),
        ];
        assert_eq!(
            select_best_virtual_endpoint(&devices).as_deref(),
            Some("CABLE Input (VB-Audio Virtual Cable)")
        );

        let mut with_orch = devices.clone();
        with_orch.push("Orchestria Virtual Audio".to_string());
        assert_eq!(
            select_best_virtual_endpoint(&with_orch).as_deref(),
            Some("Orchestria Virtual Audio")
        );

        let physical_only = vec!["Speakers (Realtek(R) Audio)".to_string()];
        assert!(select_best_virtual_endpoint(&physical_only).is_none());
    }

    #[test]
    fn select_best_physical_endpoint_skips_virtual_and_prefers_dac_and_headphones() {
        let devices = vec![
            "CABLE Input (VB-Audio Virtual Cable)".to_string(),
            "Speakers (Realtek(R) Audio)".to_string(),
            "Headphones (Sony WH-1000XM5)".to_string(),
        ];
        assert_eq!(
            select_best_physical_endpoint(&devices).as_deref(),
            Some("Headphones (Sony WH-1000XM5)")
        );

        let mut with_dac = devices;
        with_dac.push("iBasso DC04 Pro USB DAC".to_string());
        assert_eq!(
            select_best_physical_endpoint(&with_dac).as_deref(),
            Some("iBasso DC04 Pro USB DAC")
        );
    }
}
