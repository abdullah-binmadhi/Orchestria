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
    WeakBassThin,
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
    #[serde(default)]
    pub id: String,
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
    #[serde(default)]
    pub linked_device: Option<String>,
}

impl Default for AcousticGearProfile {
    fn default() -> Self {
        Self {
            id: "universal_reference".to_string(),
            name: "Universal Reference Gear".to_string(),
            form_factor: GearFormFactor::OverEar,
            enclosure: GearEnclosure::OpenBack,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::DesktopSolidState,
            speaker_placement: SpeakerPlacement::DeskSurface,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
            linked_device: None,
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
        let name = format!("{} Built-in Speakers", model);
        let mut profile = Self {
            id: String::new(),
            name,
            form_factor: GearFormFactor::BuiltinLaptopSpeakers,
            enclosure: GearEnclosure::OpenBack,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::DesktopSolidState,
            speaker_placement: SpeakerPlacement::DeskSurface,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
            linked_device: None,
        };
        profile.ensure_id();
        profile
    }

    pub fn default_bookshelf_speakers() -> Self {
        Self {
            id: "desktop_bookshelf_monitors".to_string(),
            name: "Desktop Bookshelf Monitors".to_string(),
            form_factor: GearFormFactor::DesktopBookshelfSpeakers,
            enclosure: GearEnclosure::PortedRear,
            drivers: [true, false, false, false, false, false],
            coupling: GearCoupling::OpenAir,
            tonal_balance: GearTonalBalance::NeutralStudio,
            source_amp: GearSourceAmp::ActivePoweredMonitors,
            speaker_placement: SpeakerPlacement::ElevatedStand,
            speaker_target: SpeakerCalibrationTarget::FlatReference,
            linked_device: None,
        }
    }

    /// Ensures this profile has a stable slug identifier for storage & dropdown selection.
    pub fn ensure_id(&mut self) {
        if !self.id.trim().is_empty() {
            return;
        }
        let slug: String = self
            .name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let trimmed = slug
            .split('_')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("_");
        self.id = if trimmed.is_empty() {
            format!("{:?}", self.form_factor).to_lowercase()
        } else {
            trimmed
        };
    }

    /// Maps the gear form factor to a safe starting Hearing Safety drive profile.
    pub fn recommended_hearing_drive_profile(
        &self,
    ) -> crate::dsp::hearing_safety::GearDriveProfile {
        match self.form_factor {
            GearFormFactor::InEar | GearFormFactor::Earbuds => {
                crate::dsp::hearing_safety::GearDriveProfile::EasyToDrive
            }
            GearFormFactor::BuiltinLaptopSpeakers | GearFormFactor::DesktopBookshelfSpeakers => {
                crate::dsp::hearing_safety::GearDriveProfile::Speakers
            }
            GearFormFactor::OverEar | GearFormFactor::OnEar | GearFormFactor::BoneConduction => {
                crate::dsp::hearing_safety::GearDriveProfile::Standard
            }
        }
    }

    /// Plain-English summary of the real DSP adjustments this profile applies.
    pub fn dsp_effect_summary(&self) -> String {
        let mut notes: Vec<&'static str> = Vec::new();
        match self.form_factor {
            GearFormFactor::InEar => notes.push("Sub-bass focus & ear-canal smoothing"),
            GearFormFactor::Earbuds => notes.push("Sub-bass seal recovery & gentle blend"),
            GearFormFactor::OverEar => match self.enclosure {
                GearEnclosure::ClosedBack | GearEnclosure::Anc => {
                    notes.push("Wider soundstage & boxiness relief")
                }
                _ => notes.push("Gentle sub-bass depth & natural stage"),
            },
            GearFormFactor::OnEar => notes.push("Pad-leak bass support & smooth highs"),
            GearFormFactor::BoneConduction => notes.push("Air clarity & punchy transients"),
            GearFormFactor::BuiltinLaptopSpeakers => notes.push("Wider stereo & 45Hz bass guard"),
            GearFormFactor::DesktopBookshelfSpeakers => {
                notes.push("Near-field imaging & 35Hz guard")
            }
        }
        match self.tonal_balance {
            GearTonalBalance::NeutralStudio => {}
            GearTonalBalance::AnalyticalBright => notes.push("Softens sharp treble"),
            GearTonalBalance::DarkWarm => notes.push("Adds vocal air & sparkle"),
            GearTonalBalance::BassHeavy => notes.push("Trims muddy bass"),
            GearTonalBalance::WeakBassThin => notes.push("Adds warm low end"),
            GearTonalBalance::VShaped => notes.push("Brings forward recessed vocals"),
        }
        notes.join(" · ")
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
        if self.drivers[0] {
            parts.push("DD");
        }
        if self.drivers[1] {
            parts.push("Planar");
        }
        if self.drivers[2] {
            parts.push("BA");
        }
        if self.drivers[3] {
            parts.push("EST");
        }
        if self.drivers[4] {
            parts.push("Piezo");
        }
        if self.drivers[5] {
            parts.push("Bone");
        }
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
            GearTonalBalance::AnalyticalBright => "Bright",
            GearTonalBalance::DarkWarm => "Warm",
            GearTonalBalance::BassHeavy => "Bass-Heavy",
            GearTonalBalance::WeakBassThin => "Thin / Weak Bass",
            GearTonalBalance::VShaped => "V-Shaped",
            GearTonalBalance::NeutralStudio => "Neutral",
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
        format!(
            "\"{}\" [{} | {} | {} | {}]",
            self.name,
            self.form_factor_label(),
            self.enclosure_label(),
            self.driver_summary(),
            self.tonal_label()
        )
    }
}
