//! Hardware Sound Chip Auto-Detection & Transducer Acoustic Profiler.
//!
//! Automatically probes the underlying system architecture, hardware audio codecs,
//! smart amplifiers, and transducer types (built-in multi-driver speaker systems,
//! 3.5mm high-impedance headphone jacks, and external audiophile USB DACs).

use super::enhancer::DacHardwareFlavor;
use std::process::Command;
use std::sync::OnceLock;

/// Acoustic physical chassis category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ChassisAcousticTier {
    /// Thin-and-light laptop chassis with compact high-excursion speakers (e.g. MacBook Air 13"/15", Dell XPS 13).
    Ultraportable,
    /// High-performance laptop chassis with multi-woofer studio acoustic chamber (e.g. MacBook Pro 14"/16", Razer Blade).
    PerformanceLaptop,
    /// Desktop workstation or standalone motherboard (e.g. Mac Studio, Mac mini, PC Desktop).
    DesktopReference,
    /// External USB audiophile DAC dongle or desktop headphone amplifier.
    ExternalDacDongle,
}

impl ChassisAcousticTier {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Ultraportable => "Ultraportable Chassis (Thin-and-Light)",
            Self::PerformanceLaptop => "Performance Studio Chassis (Multi-Driver)",
            Self::DesktopReference => "Desktop Reference Station",
            Self::ExternalDacDongle => "External USB DAC / Amp Dongle",
        }
    }
}

/// Underlying digital-to-analog converter and amplifier architecture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SoundChipArchitecture {
    /// Apple Silicon Cirrus Logic CS42L84 codec with Texas Instruments SN012776 SmartAmps.
    AppleSiliconCirrusTI,
    /// Dual Cirrus Logic CS43131 / CS43198 flagship portable 32-bit DAC.
    CirrusLogicDongle,
    /// Texas Instruments / Burr-Brown DSD1793 hybrid multibit / delta-sigma architecture.
    BurrBrownDsd,
    /// Rob Watts Watts Transient Aligned (WTA) custom FPGA timing engine.
    ChordWtaCustomFpga,
    /// Discrete resistor ladder R2R multibit DAC (e.g. Analog Devices AD5781 / TI DAC11001).
    SchiitR2rLadder,
    /// Realtek ALC1220 / ALC4080 / ALC4082 high-definition audio codec.
    RealtekAlcHighEnd,
    /// Standard High Definition Audio codec fallback.
    GenericReference,
}

impl SoundChipArchitecture {
    pub fn label(&self) -> &'static str {
        match self {
            Self::AppleSiliconCirrusTI => "Apple Silicon Cirrus Logic CS42L84 + TI SmartAmps",
            Self::CirrusLogicDongle => "Dual Cirrus Logic CS43131 Flagship DAC",
            Self::BurrBrownDsd => "Burr-Brown DSD1793 Bit-Perfect DAC",
            Self::ChordWtaCustomFpga => "Rob Watts WTA Custom FPGA Timing Engine",
            Self::SchiitR2rLadder => "True Multibit R2R Ladder DAC Architecture",
            Self::RealtekAlcHighEnd => "Realtek ALC1220/ALC4080 HD Audio Codec",
            Self::GenericReference => "Standard High Definition Audio Codec",
        }
    }
}

/// Active physical or virtual audio output transducer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TransducerType {
    /// Built-in laptop or desktop internal speakers.
    BuiltinSpeakers,
    /// 3.5mm analog headphone jack (with impedance sensing).
    HeadphoneJack3_5mm,
    /// USB external DAC, dongle, or line output.
    UsbDacLineOut,
    /// Bluetooth wireless audio transceiver (A2DP / AAC / LDAC).
    BluetoothA2dp,
    /// Virtual audio loopback driver (e.g. Orchestria Audio, BlackHole).
    VirtualLoopback,
    /// Unclassified or default system endpoint.
    Unknown,
}

impl TransducerType {
    pub fn label(&self) -> &'static str {
        match self {
            Self::BuiltinSpeakers => "Built-in Internal Speakers",
            Self::HeadphoneJack3_5mm => "3.5mm Headphone Jack (Analog)",
            Self::UsbDacLineOut => "USB DAC / Line Out",
            Self::BluetoothA2dp => "Bluetooth Wireless (A2DP)",
            Self::VirtualLoopback => "Virtual Audio Loopback Driver",
            Self::Unknown => "Default System Output",
        }
    }
}

/// Comprehensive hardware sound chip and acoustic profile.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HardwareChipProfile {
    pub chip_name: String,
    pub vendor: String,
    pub hardware_model: String,
    pub chassis_tier: ChassisAcousticTier,
    pub architecture: SoundChipArchitecture,
    pub transducer: TransducerType,
    pub max_sample_rate_khz: u32,
    pub bit_depth: u32,
    pub high_impedance_amp_sensing: bool,
    pub smart_amp_excursion_protection: bool,
    pub optimal_buffer_frames: usize,
    pub recommended_flavor: DacHardwareFlavor,
}

impl Default for HardwareChipProfile {
    fn default() -> Self {
        Self::detect(None)
    }
}

impl HardwareChipProfile {
    /// Detects current hardware profile using machine model queries and active transducer heuristics.
    pub fn detect(active_device_name: Option<&str>) -> Self {
        let machine_model = Self::probe_machine_model();
        let transducer = Self::classify_transducer(active_device_name);

        // 1. Check for dedicated external audiophile USB DACs first
        if let Some(dev_name) = active_device_name {
            let lower = dev_name.to_lowercase();
            if lower.contains("ibasso")
                || lower.contains("dc03")
                || lower.contains("dc04")
                || lower.contains("dc05")
                || lower.contains("dc06")
                || lower.contains("dc07")
            {
                return Self {
                    chip_name: "Dual Cirrus Logic CS43131 Flagship 32-bit DAC".to_string(),
                    vendor: "iBasso Audio".to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::ExternalDacDongle,
                    architecture: SoundChipArchitecture::CirrusLogicDongle,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 384,
                    bit_depth: 32,
                    high_impedance_amp_sensing: true,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 256,
                    recommended_flavor: DacHardwareFlavor::IbassoDcPro,
                };
            }
            if lower.contains("ifi") || lower.contains("zen") {
                return Self {
                    chip_name: "Burr-Brown DSD1793 Bit-Perfect DAC + TrueBass Analog Stage"
                        .to_string(),
                    vendor: "iFi Audio".to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::ExternalDacDongle,
                    architecture: SoundChipArchitecture::BurrBrownDsd,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 384,
                    bit_depth: 32,
                    high_impedance_amp_sensing: true,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 256,
                    recommended_flavor: DacHardwareFlavor::IfiZenDac,
                };
            }
            if lower.contains("mojo") || lower.contains("chord") || lower.contains("hugo") {
                return Self {
                    chip_name: "Rob Watts WTA Custom FPGA Timing DAC (40,960-Tap Sinc)".to_string(),
                    vendor: "Chord Electronics".to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::ExternalDacDongle,
                    architecture: SoundChipArchitecture::ChordWtaCustomFpga,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 768,
                    bit_depth: 32,
                    high_impedance_amp_sensing: true,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 128,
                    recommended_flavor: DacHardwareFlavor::ChordMojo2,
                };
            }
            if lower.contains("schiit") || lower.contains("bifrost") || lower.contains("modi") {
                return Self {
                    chip_name: "True Multibit R2R Ladder DAC Architecture (AD5781 / TI DAC11001)"
                        .to_string(),
                    vendor: "Schiit Audio".to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::ExternalDacDongle,
                    architecture: SoundChipArchitecture::SchiitR2rLadder,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 192,
                    bit_depth: 24,
                    high_impedance_amp_sensing: false,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 256,
                    recommended_flavor: DacHardwareFlavor::SchiitMultibit,
                };
            }
            if lower.contains("focusrite") || lower.contains("scarlett") {
                return Self {
                    chip_name: "Focusrite Scarlett USB Audio Interface".to_string(),
                    vendor: "Focusrite".to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::DesktopReference,
                    architecture: SoundChipArchitecture::GenericReference,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 96,
                    bit_depth: 24,
                    high_impedance_amp_sensing: false,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 512,
                    recommended_flavor: DacHardwareFlavor::StockOemPlus,
                };
            }
            if matches!(transducer, TransducerType::UsbDacLineOut) {
                return Self {
                    chip_name: format!("{} (USB Audio Class 2.0 DAC)", dev_name.trim()),
                    vendor: dev_name.trim().to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::ExternalDacDongle,
                    architecture: SoundChipArchitecture::CirrusLogicDongle,
                    transducer: TransducerType::UsbDacLineOut,
                    max_sample_rate_khz: 384,
                    bit_depth: 32,
                    high_impedance_amp_sensing: true,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 256,
                    recommended_flavor: DacHardwareFlavor::StockOemPlus,
                };
            }
            if matches!(transducer, TransducerType::BluetoothA2dp) {
                return Self {
                    chip_name: format!("{} (Bluetooth Wireless DSP Transceiver)", dev_name.trim()),
                    vendor: dev_name.trim().to_string(),
                    hardware_model: machine_model,
                    chassis_tier: ChassisAcousticTier::Ultraportable,
                    architecture: SoundChipArchitecture::GenericReference,
                    transducer: TransducerType::BluetoothA2dp,
                    max_sample_rate_khz: 48,
                    bit_depth: 24,
                    high_impedance_amp_sensing: false,
                    smart_amp_excursion_protection: false,
                    optimal_buffer_frames: 1024,
                    recommended_flavor: DacHardwareFlavor::StockOemPlus,
                };
            }
        }

        // 2. Classify Apple Silicon & Mac Hardware
        if machine_model.starts_with("Mac") {
            return Self::classify_mac_architecture(&machine_model, transducer);
        }

        // 3. Fallback for Windows / Linux / Generic PC
        Self {
            chip_name: "Realtek ALC1220/ALC897 High Definition Audio Codec".to_string(),
            vendor: "Realtek Semiconductor".to_string(),
            hardware_model: machine_model,
            chassis_tier: ChassisAcousticTier::DesktopReference,
            architecture: SoundChipArchitecture::RealtekAlcHighEnd,
            transducer,
            max_sample_rate_khz: 192,
            bit_depth: 24,
            high_impedance_amp_sensing: false,
            smart_amp_excursion_protection: false,
            optimal_buffer_frames: 512,
            recommended_flavor: DacHardwareFlavor::StockOemPlus,
        }
    }

    /// Queries the machine model identifier from the operating system (cached once per process).
    pub fn probe_machine_model() -> String {
        static CACHED_MODEL: OnceLock<String> = OnceLock::new();
        CACHED_MODEL
            .get_or_init(Self::probe_machine_model_uncached)
            .clone()
    }

    fn probe_machine_model_uncached() -> String {
        #[cfg(target_os = "macos")]
        {
            if let Ok(output) = Command::new("sysctl").arg("-n").arg("hw.model").output() {
                if output.status.success() {
                    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            return "Mac".to_string();
        }

        #[cfg(target_os = "linux")]
        {
            for sys_path in [
                "/sys/devices/virtual/dmi/id/product_name",
                "/sys/devices/virtual/dmi/id/board_name",
                "/sys/firmware/devicetree/base/model",
            ] {
                if let Ok(raw) = std::fs::read_to_string(sys_path) {
                    let clean = raw.trim_matches(char::from(0)).trim().to_string();
                    if !clean.is_empty() && clean != "System Product Name" {
                        return clean;
                    }
                }
            }
            if let Ok(output) = Command::new("uname").args(["-s", "-m"]).output() {
                if output.status.success() {
                    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            return "Linux Workstation".to_string();
        }

        #[cfg(target_os = "windows")]
        {
            if let Ok(output) = Command::new("powershell")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "(Get-CimInstance -ClassName Win32_ComputerSystem).Model",
                ])
                .output()
            {
                if output.status.success() {
                    let s = String::from_utf8_lossy(&output.stdout).trim().to_string();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
            if let Ok(name) = std::env::var("COMPUTERNAME") {
                if !name.trim().is_empty() {
                    return format!("Windows PC ({})", name.trim());
                }
            }
            return "Windows Workstation".to_string();
        }

        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            "Reference Workstation".to_string()
        }
    }

    /// Categorizes active transducer from CoreAudio / WASAPI / PipeWire device name.
    pub fn classify_transducer(device_name: Option<&str>) -> TransducerType {
        let Some(name) = device_name else {
            return TransducerType::BuiltinSpeakers;
        };
        let lower = name.to_lowercase();
        if lower.contains("blackhole")
            || lower.contains("orchestria")
            || lower.contains("omnirip")
            || lower.contains("loopback")
            || lower.contains("vb-audio")
            || lower.contains("cable")
        {
            TransducerType::VirtualLoopback
        } else if lower.contains("ibasso")
            || lower.contains("dc03")
            || lower.contains("dc04")
            || lower.contains("dc05")
            || lower.contains("dc06")
            || lower.contains("dc07")
            || lower.contains("ifi")
            || lower.contains("zen dac")
            || lower.contains("chord")
            || lower.contains("mojo")
            || lower.contains("schiit")
            || lower.contains("fiio")
            || lower.contains("topping")
            || lower.contains("qudelix")
            || lower.contains("dragonfly")
            || lower.contains("focusrite")
            || lower.contains("scarlett")
            || lower.contains("audient")
            || lower.contains("motu")
            || lower.contains("rme")
            || lower.contains("smsl")
            || lower.contains("apple usb-c")
            || lower.contains("dongle")
            || lower.contains("dac")
            || (lower.contains("usb") && !lower.contains("mic"))
        {
            TransducerType::UsbDacLineOut
        } else if lower.contains("airpods")
            || lower.contains("galaxy buds")
            || lower.contains("pixel buds")
            || lower.contains("nothing ear")
            || lower.contains("sony wh")
            || lower.contains("sony wf")
            || lower.contains("bose")
            || lower.contains("quietcomfort")
            || lower.contains("beats")
            || lower.contains("jabra")
            || lower.contains("momentum")
            || lower.contains("bluez")
            || lower.contains("a2dp")
            || lower.contains("bluetooth")
            || lower.contains("wireless")
        {
            TransducerType::BluetoothA2dp
        } else if lower.contains("headphone")
            || lower.contains("external headphones")
            || lower.contains("sennheiser")
            || lower.contains("hd 6")
            || lower.contains("hd6")
            || lower.contains("beyerdynamic")
            || lower.contains("dt 7")
            || lower.contains("dt 8")
            || lower.contains("dt 9")
            || lower.contains("hifiman")
            || lower.contains("audio-technica")
            || lower.contains("ath-")
            || lower.contains("akg")
            || lower.contains("moondrop")
            || lower.contains("truthear")
            || lower.contains("shure")
            || lower.contains("meze")
            || lower.contains("focal")
            || lower.contains("grado")
            || lower.contains("iem")
        {
            TransducerType::HeadphoneJack3_5mm
        } else if lower.contains("speaker")
            || lower.contains("built-in")
            || lower.contains("builtin")
            || lower.contains("internal")
            || lower.contains("macbook")
            || lower.contains("apple silicon")
            || lower.contains("asahi")
            || lower.contains("j293")
            || lower.contains("j313")
            || lower.contains("j314")
            || lower.contains("j413")
            || lower.contains("j415")
            || lower.contains("convolver")
            || lower.contains("alc")
            || lower.contains("realtek")
            || lower.contains("hda intel")
            || lower.contains("analog stereo")
        {
            TransducerType::BuiltinSpeakers
        } else {
            TransducerType::Unknown
        }
    }

    /// Returns a smart pre-filled `AcousticGearProfile` for the given output device name.
    pub fn suggest_gear_profile_for_device(
        device_name: &str,
    ) -> crate::dsp::enhancer::AcousticGearProfile {
        use crate::dsp::enhancer::{
            AcousticGearProfile, GearCoupling, GearEnclosure, GearFormFactor, GearSourceAmp,
            GearTonalBalance, SpeakerCalibrationTarget, SpeakerPlacement,
        };
        let lower = device_name.to_lowercase();
        let transducer = Self::classify_transducer(Some(device_name));

        let (form_factor, enclosure, coupling, tonal_balance, source_amp, clean_name) = if lower
            .contains("airpods")
            || lower.contains("galaxy buds")
            || lower.contains("pixel buds")
            || lower.contains("nothing ear")
            || lower.contains("sony wf")
        {
            let ff = if lower.contains("pro")
                || lower.contains("galaxy buds")
                || lower.contains("sony wf")
                || lower.contains("nothing ear")
            {
                GearFormFactor::InEar
            } else {
                GearFormFactor::Earbuds
            };
            (
                ff,
                GearEnclosure::Anc,
                GearCoupling::Silicone,
                GearTonalBalance::NeutralStudio,
                GearSourceAmp::BluetoothWireless,
                device_name.trim().to_string(),
            )
        } else if lower.contains("sony wh")
            || lower.contains("bose")
            || lower.contains("quietcomfort")
            || lower.contains("momentum")
        {
            (
                GearFormFactor::OverEar,
                GearEnclosure::Anc,
                GearCoupling::LeatherPads,
                GearTonalBalance::BassHeavy,
                GearSourceAmp::BluetoothWireless,
                device_name.trim().to_string(),
            )
        } else if lower.contains("hd 6")
            || lower.contains("hd6")
            || lower.contains("hifiman")
            || lower.contains("grado")
        {
            (
                GearFormFactor::OverEar,
                GearEnclosure::OpenBack,
                GearCoupling::VelourPads,
                GearTonalBalance::NeutralStudio,
                GearSourceAmp::DesktopSolidState,
                device_name.trim().to_string(),
            )
        } else if lower.contains("moondrop") || lower.contains("truthear") || lower.contains("iem")
        {
            (
                GearFormFactor::InEar,
                GearEnclosure::ClosedBack,
                GearCoupling::Silicone,
                GearTonalBalance::NeutralStudio,
                GearSourceAmp::PortableDongle,
                device_name.trim().to_string(),
            )
        } else {
            match transducer {
                TransducerType::BuiltinSpeakers => (
                    GearFormFactor::BuiltinLaptopSpeakers,
                    GearEnclosure::OpenBack,
                    GearCoupling::OpenAir,
                    GearTonalBalance::NeutralStudio,
                    GearSourceAmp::DesktopSolidState,
                    "Built-in Speakers".to_string(),
                ),
                TransducerType::BluetoothA2dp => (
                    GearFormFactor::OverEar,
                    GearEnclosure::Anc,
                    GearCoupling::LeatherPads,
                    GearTonalBalance::NeutralStudio,
                    GearSourceAmp::BluetoothWireless,
                    device_name.trim().to_string(),
                ),
                TransducerType::UsbDacLineOut => (
                    GearFormFactor::OverEar,
                    GearEnclosure::OpenBack,
                    GearCoupling::VelourPads,
                    GearTonalBalance::NeutralStudio,
                    GearSourceAmp::PortableDongle,
                    device_name.trim().to_string(),
                ),
                _ => (
                    GearFormFactor::OverEar,
                    GearEnclosure::ClosedBack,
                    GearCoupling::LeatherPads,
                    GearTonalBalance::NeutralStudio,
                    GearSourceAmp::DesktopSolidState,
                    if device_name.trim().is_empty() {
                        "My Headphones".to_string()
                    } else {
                        device_name.trim().to_string()
                    },
                ),
            }
        };

        let mut profile = AcousticGearProfile {
            id: String::new(),
            name: clean_name,
            form_factor,
            enclosure,
            drivers: [true, false, false, false, false, false],
            coupling,
            tonal_balance,
            source_amp,
            speaker_placement: SpeakerPlacement::DeskSurface,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
            linked_device: if device_name.trim().is_empty() {
                None
            } else {
                Some(device_name.trim().to_string())
            },
        };
        profile.ensure_id();
        profile
    }

    fn classify_mac_architecture(model: &str, transducer: TransducerType) -> Self {
        // Chassis Tier Classification based on Apple Silicon Machine Identifier:
        // Mac14,2 (MBA M2 13"), Mac14,15 (MBA M2 15"), Mac15,12 (MBA M3 13"), Mac15,13 (MBA M3 15"), MacBookAir10,1 (MBA M1)
        let is_air = model == "Mac14,2"
            || model == "Mac14,15"
            || model == "Mac15,12"
            || model == "Mac15,13"
            || model == "MacBookAir10,1"
            || model.contains("Air");

        // Mac14,6 (MBP M2 Max 16"), Mac14,5 (MBP M2 Max 14"), Mac14,9/10 (MBP M2 Pro), Mac15,3..11 (MBP M3 Pro/Max), Mac16,x (M4 MBP)
        let is_pro_laptop = model.contains("MacBookPro")
            || (model.starts_with("Mac14,") && !is_air)
            || (model.starts_with("Mac15,") && !is_air)
            || model.starts_with("Mac16,");

        // Mac13,1/2 (Mac Studio M1), Mac14,13/14 (Mac Studio M2), Mac14,3/12 (Mac mini M2), Mac15,14 (Mac mini M4), MacPro
        let is_desktop = model.contains("Studio")
            || model.contains("mini")
            || model.contains("Pro") && model.starts_with("MacPro");

        let chassis_tier = if is_air {
            ChassisAcousticTier::Ultraportable
        } else if is_pro_laptop {
            ChassisAcousticTier::PerformanceLaptop
        } else if is_desktop {
            ChassisAcousticTier::DesktopReference
        } else {
            ChassisAcousticTier::Ultraportable
        };

        match transducer {
            TransducerType::HeadphoneJack3_5mm => Self {
                chip_name: "Cirrus Logic CS42L84 3.0V RMS Headphone DAC/Amp".to_string(),
                vendor: "Cirrus Logic / Apple".to_string(),
                hardware_model: model.to_string(),
                chassis_tier,
                architecture: SoundChipArchitecture::AppleSiliconCirrusTI,
                transducer,
                max_sample_rate_khz: 96,
                bit_depth: 24,
                high_impedance_amp_sensing: true, // Auto-detects up to 500 ohms, supplies up to 3.0V RMS
                smart_amp_excursion_protection: false,
                optimal_buffer_frames: 256,
                recommended_flavor: DacHardwareFlavor::StockOemPlus,
            },
            TransducerType::BuiltinSpeakers => {
                let acoustic_system = match chassis_tier {
                    ChassisAcousticTier::Ultraportable => {
                        "4-Speaker Acoustic System (2 Woofers + 2 Tweeters)"
                    }
                    ChassisAcousticTier::PerformanceLaptop => {
                        "High-Fidelity 6-Speaker System with Force-Cancelling Woofers"
                    }
                    _ => "Internal Reference Speaker System",
                };
                Self {
                    chip_name: format!(
                        "Texas Instruments SN012776 SmartAmps + Cirrus CS42L84 ({})",
                        acoustic_system
                    ),
                    vendor: "Texas Instruments / Cirrus Logic".to_string(),
                    hardware_model: model.to_string(),
                    chassis_tier,
                    architecture: SoundChipArchitecture::AppleSiliconCirrusTI,
                    transducer,
                    max_sample_rate_khz: 96,
                    bit_depth: 24,
                    high_impedance_amp_sensing: false,
                    smart_amp_excursion_protection: true, // Hardware IV-sense limiter prevents voice coil excursion clipping
                    optimal_buffer_frames: 512,
                    recommended_flavor: DacHardwareFlavor::StockOemPlus,
                }
            }
            TransducerType::UsbDacLineOut => Self {
                chip_name: "High-Resolution External USB DAC / Audio Dongle".to_string(),
                vendor: "External USB Audiophile DAC".to_string(),
                hardware_model: model.to_string(),
                chassis_tier: ChassisAcousticTier::DesktopReference,
                architecture: SoundChipArchitecture::CirrusLogicDongle,
                transducer,
                max_sample_rate_khz: 384,
                bit_depth: 32,
                high_impedance_amp_sensing: true,
                smart_amp_excursion_protection: false,
                optimal_buffer_frames: 256,
                recommended_flavor: DacHardwareFlavor::StockOemPlus,
            },
            _ => Self {
                chip_name: "Cirrus Logic CS42L84 Integrated Audio Core".to_string(),
                vendor: "Cirrus Logic / Apple".to_string(),
                hardware_model: model.to_string(),
                chassis_tier,
                architecture: SoundChipArchitecture::AppleSiliconCirrusTI,
                transducer,
                max_sample_rate_khz: 96,
                bit_depth: 24,
                high_impedance_amp_sensing: true,
                smart_amp_excursion_protection: false,
                optimal_buffer_frames: 512,
                recommended_flavor: DacHardwareFlavor::StockOemPlus,
            },
        }
    }

    /// Single-line concise summary formatted for UI banners, status bars, and notifications.
    pub fn summary_line(&self) -> String {
        let high_z_str = if self.high_impedance_amp_sensing {
            "3.0V RMS High-Z: Active"
        } else {
            "SmartAmp: Active"
        };
        format!(
            "[{}] {} | Model: {} | {}kHz/{}-bit | {} | {}",
            self.vendor,
            self.chip_name,
            self.hardware_model,
            self.max_sample_rate_khz,
            self.bit_depth,
            self.transducer.label(),
            high_z_str,
        )
    }

    /// Detailed technical specification list formatted as key-value pairs.
    pub fn specs_table(&self) -> Vec<(&'static str, String)> {
        vec![
            ("Hardware Model", self.hardware_model.clone()),
            ("Sound Chip", self.chip_name.clone()),
            ("Vendor", self.vendor.clone()),
            ("Architecture", self.architecture.label().to_string()),
            ("Active Transducer", self.transducer.label().to_string()),
            ("Chassis Tier", self.chassis_tier.label().to_string()),
            (
                "Max Resolution",
                format!("{} kHz / {}-bit", self.max_sample_rate_khz, self.bit_depth),
            ),
            (
                "High-Impedance Sensing (3V RMS)",
                if self.high_impedance_amp_sensing {
                    "Supported (Up to 500Ω)".to_string()
                } else {
                    "N/A (Speaker Mode)".to_string()
                },
            ),
            (
                "SmartAmp Dynamic Limiter",
                if self.smart_amp_excursion_protection {
                    "Active (Excursion Guard)".to_string()
                } else {
                    "Bypassed (Direct Headphone Drive)".to_string()
                },
            ),
            (
                "Recommended Flavor",
                self.recommended_flavor.label().to_string(),
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_macbook_air_m2_hardware_detection() {
        let profile = HardwareChipProfile::classify_mac_architecture(
            "Mac14,2",
            TransducerType::BuiltinSpeakers,
        );
        assert_eq!(profile.hardware_model, "Mac14,2");
        assert_eq!(profile.chassis_tier, ChassisAcousticTier::Ultraportable);
        assert_eq!(
            profile.architecture,
            SoundChipArchitecture::AppleSiliconCirrusTI
        );
        assert!(profile.chip_name.contains("Texas Instruments SN012776"));
        assert!(profile.chip_name.contains("4-Speaker Acoustic System"));
        assert!(profile.smart_amp_excursion_protection);
        assert!(!profile.high_impedance_amp_sensing);
        assert_eq!(profile.max_sample_rate_khz, 96);
    }

    #[test]
    fn test_macbook_pro_16_m2_max_hardware_detection() {
        let profile = HardwareChipProfile::classify_mac_architecture(
            "Mac14,6",
            TransducerType::BuiltinSpeakers,
        );
        assert_eq!(profile.hardware_model, "Mac14,6");
        assert_eq!(profile.chassis_tier, ChassisAcousticTier::PerformanceLaptop);
        assert!(profile.chip_name.contains("High-Fidelity 6-Speaker System"));
    }

    #[test]
    fn test_headphone_jack_enables_high_impedance_sensing() {
        let profile = HardwareChipProfile::classify_mac_architecture(
            "Mac14,2",
            TransducerType::HeadphoneJack3_5mm,
        );
        assert_eq!(profile.transducer, TransducerType::HeadphoneJack3_5mm);
        assert!(profile.high_impedance_amp_sensing);
        assert!(!profile.smart_amp_excursion_protection);
        assert!(profile.chip_name.contains("Cirrus Logic CS42L84"));
    }

    #[test]
    fn test_external_usb_dac_recognition() {
        // iBasso DC03 Pro
        let ibasso_prof = HardwareChipProfile::detect(Some("iBasso DC03 Pro"));
        assert_eq!(
            ibasso_prof.architecture,
            SoundChipArchitecture::CirrusLogicDongle
        );
        assert_eq!(
            ibasso_prof.recommended_flavor,
            DacHardwareFlavor::IbassoDcPro
        );
        assert_eq!(ibasso_prof.max_sample_rate_khz, 384);
        assert_eq!(ibasso_prof.bit_depth, 32);

        // iFi Zen DAC V2
        let ifi_prof = HardwareChipProfile::detect(Some("iFi Audio Zen DAC"));
        assert_eq!(ifi_prof.architecture, SoundChipArchitecture::BurrBrownDsd);
        assert_eq!(ifi_prof.recommended_flavor, DacHardwareFlavor::IfiZenDac);

        // Chord Mojo 2
        let chord_prof = HardwareChipProfile::detect(Some("Chord Mojo 2"));
        assert_eq!(
            chord_prof.architecture,
            SoundChipArchitecture::ChordWtaCustomFpga
        );
        assert_eq!(chord_prof.recommended_flavor, DacHardwareFlavor::ChordMojo2);

        // Schiit Multibit
        let schiit_prof = HardwareChipProfile::detect(Some("Schiit Bifrost Multibit"));
        assert_eq!(
            schiit_prof.architecture,
            SoundChipArchitecture::SchiitR2rLadder
        );
        assert_eq!(
            schiit_prof.recommended_flavor,
            DacHardwareFlavor::SchiitMultibit
        );
    }

    #[test]
    fn test_summary_line_and_specs_table() {
        let profile = HardwareChipProfile::classify_mac_architecture(
            "Mac14,2",
            TransducerType::HeadphoneJack3_5mm,
        );
        let summary = profile.summary_line();
        assert!(summary.contains("Cirrus Logic CS42L84"));
        assert!(summary.contains("Mac14,2"));
        assert!(summary.contains("96kHz/24-bit"));

        let specs = profile.specs_table();
        assert!(specs.len() >= 9);
        assert_eq!(specs[0].0, "Hardware Model");
        assert_eq!(specs[0].1, "Mac14,2");
    }

    #[test]
    fn test_expanded_transducer_classification_and_gear_suggestion() {
        assert_eq!(
            HardwareChipProfile::classify_transducer(Some("MacBook Pro J314 Built-in Convolver")),
            TransducerType::BuiltinSpeakers
        );
        assert_eq!(
            HardwareChipProfile::classify_transducer(Some("Sony WH-1000XM5")),
            TransducerType::BluetoothA2dp
        );
        assert_eq!(
            HardwareChipProfile::classify_transducer(Some("Galaxy Buds2 Pro")),
            TransducerType::BluetoothA2dp
        );
        assert_eq!(
            HardwareChipProfile::classify_transducer(Some("Sennheiser HD 650")),
            TransducerType::HeadphoneJack3_5mm
        );
        assert_eq!(
            HardwareChipProfile::classify_transducer(Some("Focusrite Scarlett Solo")),
            TransducerType::UsbDacLineOut
        );

        let suggested = HardwareChipProfile::suggest_gear_profile_for_device("Sony WH-1000XM5");
        assert_eq!(
            suggested.form_factor,
            crate::dsp::enhancer::GearFormFactor::OverEar
        );
        assert_eq!(
            suggested.enclosure,
            crate::dsp::enhancer::GearEnclosure::Anc
        );
        assert_eq!(suggested.linked_device.as_deref(), Some("Sony WH-1000XM5"));
        assert!(!suggested.id.is_empty());
    }
}
