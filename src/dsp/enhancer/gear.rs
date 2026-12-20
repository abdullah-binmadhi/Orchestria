//! Acoustic transducer profile types and enums.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CrossfeedMode {
    Off,
    Subtle,
    Standard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GearFormFactor {
    OverEar,
    OnEar,
    InEar,
    Earbuds,
    BoneConduction,
    BuiltinLaptopSpeakers,
    DesktopBookshelfSpeakers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GearEnclosure {
    OpenBack,
    SemiOpen,
    ClosedBack,
    Anc,
    PortedRear,
    PortedFront,
    SealedSuspension,
    PassiveRadiator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GearCoupling {
    Silicone,
    MemoryFoam,
    CustomMolded,
    OpenAir,
    VelourPads,
    LeatherPads,
    HybridPads,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GearTonalBalance {
    AnalyticalBright,
    DarkWarm,
    BassHeavy,
    VShaped,
    NeutralStudio,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum GearSourceAmp {
    PortableDongle,
    DesktopSolidState,
    TubeAmp,
    BluetoothWireless,
    ActivePoweredMonitors,
    PassiveWithStereoAmp,
    BalancedAudioInterface,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpeakerPlacement {
    #[default]
    DeskSurface,
    ElevatedStand,
    SoftSurfaceOrLap,
    NearWallCorner,
    FreeField,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum SpeakerCalibrationTarget {
    #[default]
    VocalClarity,
    SpatialExpansion,
    BassProtection,
    FlatReference,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct AcousticGearProfile {
    pub name: String,
    pub form_factor: GearFormFactor,
    pub enclosure: GearEnclosure,
    pub drivers: [bool; 6], // [Dynamic, Planar, BalancedArmature, Electrostatic, Piezo, BoneConduction]
    pub coupling: GearCoupling,
    pub tonal_balance: GearTonalBalance,
    pub source_amp: GearSourceAmp,
    #[serde(default)]
    pub speaker_placement: SpeakerPlacement,
    #[serde(default)]
    pub speaker_target: SpeakerCalibrationTarget,
}

impl Default for AcousticGearProfile {
    fn default() -> Self {
        Self {
            name: "Universal Reference Gear".to_string(),
            form_factor: GearFormFactor::OverEar,
            enclosure: GearEnclosure::OpenBack,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::DesktopSolidState,
            speaker_placement: SpeakerPlacement::DeskSurface,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
        }
    }
}

impl AcousticGearProfile {
    pub fn form_factor_label(&self) -> &'static str {
        match self.form_factor {
            GearFormFactor::OverEar => "Over-Ear",
            GearFormFactor::OnEar => "On-Ear",
            GearFormFactor::InEar => "In-Ear (IEM)",
            GearFormFactor::Earbuds => "Earbuds",
            GearFormFactor::BoneConduction => "Bone Conduction",
            GearFormFactor::BuiltinLaptopSpeakers => "Built-in Laptop Speakers",
            GearFormFactor::DesktopBookshelfSpeakers => "Desktop Bookshelf Speakers",
        }
    }

    pub fn default_builtin_speakers(model: &str) -> Self {
        Self {
            name: format!("{} Built-in Speakers", model),
            form_factor: GearFormFactor::BuiltinLaptopSpeakers,
            enclosure: GearEnclosure::OpenBack,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::DesktopSolidState,
            speaker_placement: SpeakerPlacement::DeskSurface,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
        }
    }

    pub fn default_bookshelf_speakers() -> Self {
        Self {
            name: "Desktop Bookshelf Monitors".to_string(),
            form_factor: GearFormFactor::DesktopBookshelfSpeakers,
            enclosure: GearEnclosure::PortedRear,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::ActivePoweredMonitors,
            speaker_placement: SpeakerPlacement::ElevatedStand,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
        }
    }

    pub fn enclosure_label(&self) -> &'static str {
        match self.enclosure {
            GearEnclosure::OpenBack => "Open-Back",
            GearEnclosure::SemiOpen => "Semi-Open",
            GearEnclosure::ClosedBack => "Closed-Back",
            GearEnclosure::Anc => "ANC Chamber",
            GearEnclosure::PortedRear => "Rear-Ported",
            GearEnclosure::PortedFront => "Front-Ported",
            GearEnclosure::SealedSuspension => "Sealed Acoustic",
            GearEnclosure::PassiveRadiator => "Passive Radiator",
        }
    }

    pub fn driver_summary(&self) -> String {
        let mut parts = Vec::new();
        if self.drivers[0] { parts.push("DD"); }
        if self.drivers[1] { parts.push("Planar"); }
        if self.drivers[2] { parts.push("BA"); }
        if self.drivers[3] { parts.push("EST"); }
        if self.drivers[4] { parts.push("Piezo"); }
        if self.drivers[5] { parts.push("Bone"); }
        if parts.is_empty() {
            "Standard".to_string()
        } else if parts.len() > 1 {
            format!("Hybrid ({})", parts.join("+"))
        } else {
            parts[0].to_string()
        }
    }

    pub fn tonal_label(&self) -> &'static str {
        match self.tonal_balance {
            GearTonalBalance::AnalyticalBright => "Bright/Analytical",
            GearTonalBalance::DarkWarm => "Dark/Warm",
            GearTonalBalance::BassHeavy => "Bass-Heavy",
            GearTonalBalance::VShaped => "V-Shaped",
            GearTonalBalance::NeutralStudio => "Studio Neutral",
        }
    }

    pub fn coupling_label(&self) -> &'static str {
        match self.coupling {
            GearCoupling::Silicone => "Silicone Tips",
            GearCoupling::MemoryFoam => "Memory Foam",
            GearCoupling::CustomMolded => "Custom Molded",
            GearCoupling::OpenAir => "Open-Air",
            GearCoupling::VelourPads => "Velour Pads",
            GearCoupling::LeatherPads => "Leather Pads",
            GearCoupling::HybridPads => "Hybrid Pads",
        }
    }

    pub fn speaker_placement_label(&self) -> &'static str {
        match self.speaker_placement {
            SpeakerPlacement::DeskSurface => "Desk Surface",
            SpeakerPlacement::ElevatedStand => "Elevated Stand",
            SpeakerPlacement::SoftSurfaceOrLap => "Lap/Soft Surface",
            SpeakerPlacement::NearWallCorner => "Near Wall/Corner",
            SpeakerPlacement::FreeField => "Free-Field",
        }
    }

    pub fn speaker_target_label(&self) -> &'static str {
        match self.speaker_target {
            SpeakerCalibrationTarget::VocalClarity => "Vocal Clarity",
            SpeakerCalibrationTarget::SpatialExpansion => "Spatial Expansion",
            SpeakerCalibrationTarget::BassProtection => "Bass Protection",
            SpeakerCalibrationTarget::FlatReference => "Flat Reference",
        }
    }

    pub fn source_amp_label(&self) -> &'static str {
        match self.source_amp {
            GearSourceAmp::PortableDongle => "Portable Dongle",
            GearSourceAmp::DesktopSolidState => "Desktop Solid-State",
            GearSourceAmp::TubeAmp => "Vacuum Tube",
            GearSourceAmp::BluetoothWireless => "Bluetooth Wireless",
            GearSourceAmp::ActivePoweredMonitors => "Active Powered",
            GearSourceAmp::PassiveWithStereoAmp => "Passive + Stereo Amp",
            GearSourceAmp::BalancedAudioInterface => "Balanced Studio Interface",
        }
    }

    pub fn summary_badge(&self) -> String {
        format!("\"{}\" [{} | {} | {} | {}]", self.name, self.form_factor_label(), self.enclosure_label(), self.driver_summary(), self.tonal_label())
    }
}
