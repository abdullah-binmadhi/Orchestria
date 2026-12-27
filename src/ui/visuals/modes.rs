//! Visual mode catalog, families, tile-fit metadata, and cycling helpers.
//! Contains 44 total modes: 12 colorful Visual Art showcase modes + 32 audiophile monitoring modes.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualFamily {
    Art,
    Spectral,
    Spatial,
    Dynamics,
    Waveform,
    Hardware,
}

pub const ALL_FAMILIES: [VisualFamily; 6] = [
    VisualFamily::Art,
    VisualFamily::Spectral,
    VisualFamily::Spatial,
    VisualFamily::Dynamics,
    VisualFamily::Waveform,
    VisualFamily::Hardware,
];

impl VisualFamily {
    pub fn label(self) -> &'static str {
        match self {
            VisualFamily::Art => "Visual Art",
            VisualFamily::Spectral => "Spectral",
            VisualFamily::Spatial => "Spatial",
            VisualFamily::Dynamics => "Dynamics",
            VisualFamily::Waveform => "Waveform",
            VisualFamily::Hardware => "Hardware",
        }
    }

    pub fn count(self) -> usize {
        modes_in_family(self).len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TileFit {
    Wide,
    Square,
    Tall,
    Any,
}

impl TileFit {
    pub fn badge(self) -> &'static str {
        match self {
            TileFit::Wide => "[Wide]",
            TileFit::Square => "[Sq]",
            TileFit::Tall => "[Tall]",
            TileFit::Any => "[Any]",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualGraphMode {
    // Visual Art Showcase Family (12)
    MirrorHorizonSpectrum,
    AuroraWaveRibbon,
    NeonMandalaBloom,
    CosmicWarpStarfield,
    SynthwaveSunsetGrid,
    ChromaticPlasmaField,
    PrismRidge3D,
    SolarEclipseRing,
    BioluminescentJellyWaves,
    FireflyGalaxyPulse,
    CyberMatrixEqualizer,
    KaleidoscopePrismTunnel,

    // Family A: Spectral & Frequency Domain (8)
    Spectrum32,
    Spectrum64,
    Spectrum128,
    SpectrogramWaterfall,
    IsometricWaterfall,
    SpectralCentroid,
    OctaveBands,
    SpectralFlatness,

    // Family B: Stereo & Spatial (6)
    PhaseLissajous,
    PolarSoundstage,
    StereoCorrelation,
    MidSideRatio,
    BinauralAperture,
    DiamondVectorScope,

    // Family C: Dynamics & Loudness (6)
    AnalogVu,
    EbuR128Radar,
    DynamicCrestHistory,
    LimiterGrScope,
    DynamicHistogram,
    InterSamplePeakGuard,

    // Family D: Time Domain & Waveforms (5)
    ZeroCrossingScope,
    RadialAudioRing,
    EnvelopeRibbon,
    PitchTracker,
    TransientAttackDetector,

    // Family E: Hardware Diagnostics, Bits & DSP (7)
    BitActivityMatrix,
    BitScopeHex,
    ClockServoDrift,
    RingBufferTank,
    ThdDistortionAnalyzer,
    DeEsserClampScope,
    DspSignalFlow,
}

pub const ALL_MODES: [VisualGraphMode; 44] = [
    // Visual Art Showcase (12)
    VisualGraphMode::MirrorHorizonSpectrum,
    VisualGraphMode::AuroraWaveRibbon,
    VisualGraphMode::NeonMandalaBloom,
    VisualGraphMode::CosmicWarpStarfield,
    VisualGraphMode::SynthwaveSunsetGrid,
    VisualGraphMode::ChromaticPlasmaField,
    VisualGraphMode::PrismRidge3D,
    VisualGraphMode::SolarEclipseRing,
    VisualGraphMode::BioluminescentJellyWaves,
    VisualGraphMode::FireflyGalaxyPulse,
    VisualGraphMode::CyberMatrixEqualizer,
    VisualGraphMode::KaleidoscopePrismTunnel,
    // Spectral (8)
    VisualGraphMode::Spectrum32,
    VisualGraphMode::Spectrum64,
    VisualGraphMode::Spectrum128,
    VisualGraphMode::SpectrogramWaterfall,
    VisualGraphMode::IsometricWaterfall,
    VisualGraphMode::SpectralCentroid,
    VisualGraphMode::OctaveBands,
    VisualGraphMode::SpectralFlatness,
    // Spatial (6)
    VisualGraphMode::PhaseLissajous,
    VisualGraphMode::PolarSoundstage,
    VisualGraphMode::StereoCorrelation,
    VisualGraphMode::MidSideRatio,
    VisualGraphMode::BinauralAperture,
    VisualGraphMode::DiamondVectorScope,
    // Dynamics (6)
    VisualGraphMode::AnalogVu,
    VisualGraphMode::EbuR128Radar,
    VisualGraphMode::DynamicCrestHistory,
    VisualGraphMode::LimiterGrScope,
    VisualGraphMode::DynamicHistogram,
    VisualGraphMode::InterSamplePeakGuard,
    // Waveform (5)
    VisualGraphMode::ZeroCrossingScope,
    VisualGraphMode::RadialAudioRing,
    VisualGraphMode::EnvelopeRibbon,
    VisualGraphMode::PitchTracker,
    VisualGraphMode::TransientAttackDetector,
    // Hardware (7)
    VisualGraphMode::BitActivityMatrix,
    VisualGraphMode::BitScopeHex,
    VisualGraphMode::ClockServoDrift,
    VisualGraphMode::RingBufferTank,
    VisualGraphMode::ThdDistortionAnalyzer,
    VisualGraphMode::DeEsserClampScope,
    VisualGraphMode::DspSignalFlow,
];

pub fn modes_in_family(family: VisualFamily) -> Vec<VisualGraphMode> {
    ALL_MODES
        .iter()
        .copied()
        .filter(|m| m.family() == family)
        .collect()
}

impl VisualGraphMode {
    pub fn label(&self) -> &'static str {
        match self {
            VisualGraphMode::MirrorHorizonSpectrum => "Mirror Horizon Spectrum",
            VisualGraphMode::AuroraWaveRibbon => "Northern Lights Aurora",
            VisualGraphMode::NeonMandalaBloom => "Neon Mandala Bloom",
            VisualGraphMode::CosmicWarpStarfield => "Cosmic Warp Starfield",
            VisualGraphMode::SynthwaveSunsetGrid => "Synthwave Sunset & Grid",
            VisualGraphMode::ChromaticPlasmaField => "Chromatic Plasma Waves",
            VisualGraphMode::PrismRidge3D => "Prism Mountain Horizon",
            VisualGraphMode::SolarEclipseRing => "Solar Eclipse Corona",
            VisualGraphMode::BioluminescentJellyWaves => "Liquid Silk Ribbons",
            VisualGraphMode::FireflyGalaxyPulse => "Bass Ripple & Fireflies",
            VisualGraphMode::CyberMatrixEqualizer => "Prism Rain & Pulse Columns",
            VisualGraphMode::KaleidoscopePrismTunnel => "Infinite Prism Tunnel",
            VisualGraphMode::Spectrum32 => "32-Band FFT Spectrum Analyzer",
            VisualGraphMode::Spectrum64 => "64-Band High-Resolution Spectrum",
            VisualGraphMode::Spectrum128 => "128-Band Ultrasonic Spectrum",
            VisualGraphMode::SpectrogramWaterfall => "2D STFT Spectrogram Waterfall",
            VisualGraphMode::IsometricWaterfall => "3D Isometric Waterfall Landscape",
            VisualGraphMode::SpectralCentroid => "Spectral Centroid & Brightness Radar",
            VisualGraphMode::OctaveBands => "Octave Band Energy Meter (ANSI S1.11)",
            VisualGraphMode::SpectralFlatness => "Spectral Flatness & Tonality Scope",
            VisualGraphMode::PhaseLissajous => "Stereo Lissajous Phase Scope",
            VisualGraphMode::PolarSoundstage => "Polar Soundstage 360 Azimuth Orbit",
            VisualGraphMode::StereoCorrelation => "Stereo Phase Correlation History",
            VisualGraphMode::MidSideRatio => "Mid/Side (M/S) Energy Ratio Balance",
            VisualGraphMode::BinauralAperture => "3D Binaural Soundstage Aperture",
            VisualGraphMode::DiamondVectorScope => "Diamond VectorScope (45 deg Rotated)",
            VisualGraphMode::AnalogVu => "Dual Analog Stereo VU Meters",
            VisualGraphMode::EbuR128Radar => "EBU R128 Loudness Radar Scope",
            VisualGraphMode::DynamicCrestHistory => "Crest Factor & Dynamic Punch",
            VisualGraphMode::LimiterGrScope => "Brickwall Limiter Gain Reduction",
            VisualGraphMode::DynamicHistogram => "Peak Amplitude Distribution Histogram",
            VisualGraphMode::InterSamplePeakGuard => "ITU-R BS.1770-5 True-Peak Guard",
            VisualGraphMode::ZeroCrossingScope => "Wave Motion Scope (Illustrative)",
            VisualGraphMode::RadialAudioRing => "Radial Audio Ring (Illustrative)",
            VisualGraphMode::EnvelopeRibbon => "Level Envelope Ribbon (Illustrative)",
            VisualGraphMode::PitchTracker => "Dominant Spectral Band (Illustrative)",
            VisualGraphMode::TransientAttackDetector => "Level Activity Bar (Illustrative)",
            VisualGraphMode::BitActivityMatrix => "24-bit Level Scale (Peak-Derived)",
            VisualGraphMode::BitScopeHex => "Peak Float IEEE 754 Inspector",
            VisualGraphMode::ClockServoDrift => "Clock Servo Telemetry & Drift",
            VisualGraphMode::RingBufferTank => "Ring Buffer Occupancy & Drops",
            VisualGraphMode::ThdDistortionAnalyzer => "Harmonic Distortion (THD+N Test)",
            VisualGraphMode::DeEsserClampScope => "De-Esser & Sibilance Monitor",
            VisualGraphMode::DspSignalFlow => "DSP Signal Flow Topology",
        }
    }

    pub fn short_label(&self) -> &'static str {
        match self {
            VisualGraphMode::MirrorHorizonSpectrum => "Mirror Horizon",
            VisualGraphMode::AuroraWaveRibbon => "Northern Lights",
            VisualGraphMode::NeonMandalaBloom => "Neon Mandala",
            VisualGraphMode::CosmicWarpStarfield => "Cosmic Warp",
            VisualGraphMode::SynthwaveSunsetGrid => "Synthwave Sunset",
            VisualGraphMode::ChromaticPlasmaField => "Chromatic Plasma",
            VisualGraphMode::PrismRidge3D => "Prism Horizon",
            VisualGraphMode::SolarEclipseRing => "Solar Eclipse",
            VisualGraphMode::BioluminescentJellyWaves => "Liquid Silk",
            VisualGraphMode::FireflyGalaxyPulse => "Bass Ripples",
            VisualGraphMode::CyberMatrixEqualizer => "Prism Rain",
            VisualGraphMode::KaleidoscopePrismTunnel => "Prism Tunnel",
            VisualGraphMode::Spectrum32 => "32-Band Spectrum",
            VisualGraphMode::Spectrum64 => "64-Band Spectrum",
            VisualGraphMode::Spectrum128 => "128-Band Spectrum",
            VisualGraphMode::SpectrogramWaterfall => "Thermal Waterfall",
            VisualGraphMode::IsometricWaterfall => "Iso Waterfall",
            VisualGraphMode::SpectralCentroid => "Centroid Radar",
            VisualGraphMode::OctaveBands => "Octave Bands",
            VisualGraphMode::SpectralFlatness => "Flatness Scope",
            VisualGraphMode::PhaseLissajous => "Braille Phase",
            VisualGraphMode::PolarSoundstage => "Polar Stage",
            VisualGraphMode::StereoCorrelation => "Correlation",
            VisualGraphMode::MidSideRatio => "Mid/Side Ratio",
            VisualGraphMode::BinauralAperture => "Binaural Field",
            VisualGraphMode::DiamondVectorScope => "Diamond Scope",
            VisualGraphMode::AnalogVu => "Analog VU",
            VisualGraphMode::EbuR128Radar => "EBU R128 Radar",
            VisualGraphMode::DynamicCrestHistory => "Crest History",
            VisualGraphMode::LimiterGrScope => "Limiter GR",
            VisualGraphMode::DynamicHistogram => "Peak Histogram",
            VisualGraphMode::InterSamplePeakGuard => "True Peak Guard",
            VisualGraphMode::ZeroCrossingScope => "Wave (Illust.)",
            VisualGraphMode::RadialAudioRing => "Radial (Illust.)",
            VisualGraphMode::EnvelopeRibbon => "Envelope (Illust.)",
            VisualGraphMode::PitchTracker => "Dominant Band",
            VisualGraphMode::TransientAttackDetector => "Level Activity",
            VisualGraphMode::BitActivityMatrix => "Level Scale",
            VisualGraphMode::BitScopeHex => "Peak Hex",
            VisualGraphMode::ClockServoDrift => "Clock Servo",
            VisualGraphMode::RingBufferTank => "Ring Buffer",
            VisualGraphMode::ThdDistortionAnalyzer => "THD+N (Test)",
            VisualGraphMode::DeEsserClampScope => "De-Esser GR",
            VisualGraphMode::DspSignalFlow => "DSP Signal Flow",
        }
    }

    pub fn family(&self) -> VisualFamily {
        match self {
            VisualGraphMode::MirrorHorizonSpectrum
            | VisualGraphMode::AuroraWaveRibbon
            | VisualGraphMode::NeonMandalaBloom
            | VisualGraphMode::CosmicWarpStarfield
            | VisualGraphMode::SynthwaveSunsetGrid
            | VisualGraphMode::ChromaticPlasmaField
            | VisualGraphMode::PrismRidge3D
            | VisualGraphMode::SolarEclipseRing
            | VisualGraphMode::BioluminescentJellyWaves
            | VisualGraphMode::FireflyGalaxyPulse
            | VisualGraphMode::CyberMatrixEqualizer
            | VisualGraphMode::KaleidoscopePrismTunnel => VisualFamily::Art,

            VisualGraphMode::Spectrum32
            | VisualGraphMode::Spectrum64
            | VisualGraphMode::Spectrum128
            | VisualGraphMode::SpectrogramWaterfall
            | VisualGraphMode::IsometricWaterfall
            | VisualGraphMode::SpectralCentroid
            | VisualGraphMode::OctaveBands
            | VisualGraphMode::SpectralFlatness => VisualFamily::Spectral,

            VisualGraphMode::PhaseLissajous
            | VisualGraphMode::PolarSoundstage
            | VisualGraphMode::StereoCorrelation
            | VisualGraphMode::MidSideRatio
            | VisualGraphMode::BinauralAperture
            | VisualGraphMode::DiamondVectorScope => VisualFamily::Spatial,

            VisualGraphMode::AnalogVu
            | VisualGraphMode::EbuR128Radar
            | VisualGraphMode::DynamicCrestHistory
            | VisualGraphMode::LimiterGrScope
            | VisualGraphMode::DynamicHistogram
            | VisualGraphMode::InterSamplePeakGuard => VisualFamily::Dynamics,

            VisualGraphMode::ZeroCrossingScope
            | VisualGraphMode::RadialAudioRing
            | VisualGraphMode::EnvelopeRibbon
            | VisualGraphMode::PitchTracker
            | VisualGraphMode::TransientAttackDetector => VisualFamily::Waveform,

            VisualGraphMode::BitActivityMatrix
            | VisualGraphMode::BitScopeHex
            | VisualGraphMode::ClockServoDrift
            | VisualGraphMode::RingBufferTank
            | VisualGraphMode::ThdDistortionAnalyzer
            | VisualGraphMode::DeEsserClampScope
            | VisualGraphMode::DspSignalFlow => VisualFamily::Hardware,
        }
    }

    pub fn tile_fit(&self) -> TileFit {
        match self {
            VisualGraphMode::MirrorHorizonSpectrum
            | VisualGraphMode::AuroraWaveRibbon
            | VisualGraphMode::SynthwaveSunsetGrid
            | VisualGraphMode::PrismRidge3D
            | VisualGraphMode::Spectrum32
            | VisualGraphMode::Spectrum64
            | VisualGraphMode::Spectrum128
            | VisualGraphMode::IsometricWaterfall
            | VisualGraphMode::DspSignalFlow => TileFit::Wide,

            VisualGraphMode::NeonMandalaBloom
            | VisualGraphMode::SolarEclipseRing
            | VisualGraphMode::FireflyGalaxyPulse
            | VisualGraphMode::PhaseLissajous
            | VisualGraphMode::PolarSoundstage
            | VisualGraphMode::DiamondVectorScope
            | VisualGraphMode::RadialAudioRing => TileFit::Square,

            VisualGraphMode::BioluminescentJellyWaves
            | VisualGraphMode::CyberMatrixEqualizer
            | VisualGraphMode::OctaveBands => TileFit::Tall,

            _ => TileFit::Any,
        }
    }

    pub fn palette_summary(&self) -> &'static str {
        match self {
            VisualGraphMode::MirrorHorizonSpectrum => {
                "Violet -> Hot Pink -> Gold -> Emerald -> Cyan -> Ice Blue"
            }
            VisualGraphMode::AuroraWaveRibbon => {
                "Emerald -> Mint -> Aurora Cyan -> Ultraviolet -> Rose"
            }
            VisualGraphMode::NeonMandalaBloom => {
                "Gold Core -> Hot Pink -> Electric Violet -> Neon Cyan"
            }
            VisualGraphMode::CosmicWarpStarfield => {
                "Ice White -> Neon Cyan -> Magenta Streaks -> Gold"
            }
            VisualGraphMode::SynthwaveSunsetGrid => {
                "Gold -> Tangerine -> Hot Pink Sun / Cyan-Magenta Grid"
            }
            VisualGraphMode::ChromaticPlasmaField => {
                "Cycling Prism: Magenta, Violet, Turquoise, Gold, Cyan"
            }
            VisualGraphMode::PrismRidge3D => "Neon Cyan & Hot Pink Peaks -> Ultraviolet -> Indigo",
            VisualGraphMode::SolarEclipseRing => {
                "White-Gold Core -> Amber -> Crimson-Magenta -> Violet"
            }
            VisualGraphMode::BioluminescentJellyWaves => {
                "Cobalt -> Electric Aqua -> Turquoise -> Magenta & Pearl"
            }
            VisualGraphMode::FireflyGalaxyPulse => {
                "Amber-Gold, Coral-Pink, Mint-Emerald & Sky-Cyan"
            }
            VisualGraphMode::CyberMatrixEqualizer => {
                "Cyber Prism: Emerald, Cyan, Violet, Pink & Gold Leads"
            }
            VisualGraphMode::KaleidoscopePrismTunnel => {
                "Cycling Rainbow Rings: Cyan -> Mint -> Gold -> Pink"
            }
            VisualGraphMode::SpectrogramWaterfall => {
                "Thermal Ramp: Cobalt -> Cyan -> Emerald -> Gold -> Pink"
            }
            VisualGraphMode::PhaseLissajous => "High-Res Braille Trail with Reference Rings",
            VisualGraphMode::AnalogVu => "Dual Meters + Peak Hold + Braille Loudness Ribbon",
            _ => "Adaptive Theme Palette (Transparent RGB)",
        }
    }

    pub fn next(&self) -> Self {
        let idx = ALL_MODES.iter().position(|m| m == self).unwrap_or(0);
        ALL_MODES[(idx + 1) % ALL_MODES.len()]
    }

    pub fn prev(&self) -> Self {
        let idx = ALL_MODES.iter().position(|m| m == self).unwrap_or(0);
        ALL_MODES[(idx + ALL_MODES.len() - 1) % ALL_MODES.len()]
    }
}
