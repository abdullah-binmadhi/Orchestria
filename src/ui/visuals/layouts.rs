//! Dynamic multi-tile layouts (11) and curated one-click showcases (6) for Visuals Studio.

use ratatui::layout::{Constraint, Direction, Layout, Rect};

use super::modes::VisualGraphMode;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardLayout {
    StudioStage,
    CinemaSplit,
    TriptychFocus,
    MasterConsole,
    HeroPlusThree,
    Quad2x2,
    SideBySide,
    Stacked,
    SixGrid3x2,
    EightGrid4x2,
    FullSingle,
}

pub const ALL_LAYOUTS: [DashboardLayout; 11] = [
    DashboardLayout::StudioStage,
    DashboardLayout::CinemaSplit,
    DashboardLayout::TriptychFocus,
    DashboardLayout::MasterConsole,
    DashboardLayout::HeroPlusThree,
    DashboardLayout::Quad2x2,
    DashboardLayout::SideBySide,
    DashboardLayout::Stacked,
    DashboardLayout::SixGrid3x2,
    DashboardLayout::EightGrid4x2,
    DashboardLayout::FullSingle,
];

impl DashboardLayout {
    pub fn label(&self) -> &'static str {
        match self {
            DashboardLayout::StudioStage => "Studio Stage (62% Hero + 3 Stack)",
            DashboardLayout::CinemaSplit => "Cinema Split (68% Wide + 2 Bottom)",
            DashboardLayout::TriptychFocus => "Triptych (24% | 52% | 24%)",
            DashboardLayout::MasterConsole => "Master Console (Hero + 4 Bottom)",
            DashboardLayout::HeroPlusThree => "Hero (55%) + 3 Bottom Tiles",
            DashboardLayout::Quad2x2 => "Quad 2x2 Grid (4 Equal Tiles)",
            DashboardLayout::SideBySide => "Side-by-Side Dual Split (50% / 50%)",
            DashboardLayout::Stacked => "Stacked Dual Split (50% / 50%)",
            DashboardLayout::SixGrid3x2 => "6-Tile Grid (3 Columns x 2 Rows)",
            DashboardLayout::EightGrid4x2 => "8-Tile Grid (4 Columns x 2 Rows)",
            DashboardLayout::FullSingle => "Full-Screen Single Hero Tile (100%)",
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            DashboardLayout::StudioStage => {
                "Wide hero showcase on the left with 3 stacked art tiles on the right."
            }
            DashboardLayout::CinemaSplit => {
                "Panoramic concert stage on top with 2 balanced widescreen tiles below."
            }
            DashboardLayout::TriptychFocus => {
                "Tall left and right ribbons framing a wide centerpiece stage."
            }
            DashboardLayout::MasterConsole => {
                "Panoramic horizon hero above 4 compact monitoring and art tiles."
            }
            DashboardLayout::HeroPlusThree => {
                "Full-width top hero with 3 side-by-side panels underneath."
            }
            DashboardLayout::Quad2x2 => "Four equal square-friendly tiles for symmetric galleries.",
            DashboardLayout::SideBySide => "Two tall side-by-side panels.",
            DashboardLayout::Stacked => "Two wide stacked widescreen panels.",
            DashboardLayout::SixGrid3x2 => "Dense 3x2 gallery wall.",
            DashboardLayout::EightGrid4x2 => "Full 4x2 wall showing 8 simultaneous visuals.",
            DashboardLayout::FullSingle => "Single immersive edge-to-edge canvas.",
        }
    }

    pub fn tile_count(&self) -> usize {
        match self {
            DashboardLayout::FullSingle => 1,
            DashboardLayout::SideBySide | DashboardLayout::Stacked => 2,
            DashboardLayout::CinemaSplit | DashboardLayout::TriptychFocus => 3,
            DashboardLayout::StudioStage
            | DashboardLayout::HeroPlusThree
            | DashboardLayout::Quad2x2 => 4,
            DashboardLayout::MasterConsole => 5,
            DashboardLayout::SixGrid3x2 => 6,
            DashboardLayout::EightGrid4x2 => 8,
        }
    }

    pub fn next(&self) -> Self {
        let idx = ALL_LAYOUTS.iter().position(|l| l == self).unwrap_or(0);
        ALL_LAYOUTS[(idx + 1) % ALL_LAYOUTS.len()]
    }

    pub fn prev(&self) -> Self {
        let idx = ALL_LAYOUTS.iter().position(|l| l == self).unwrap_or(0);
        ALL_LAYOUTS[(idx + ALL_LAYOUTS.len() - 1) % ALL_LAYOUTS.len()]
    }

    pub fn compute_rects(&self, grid_area: Rect) -> Vec<Rect> {
        match self {
            DashboardLayout::FullSingle => vec![grid_area],
            DashboardLayout::SideBySide => {
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(grid_area);
                vec![cols[0], cols[1]]
            }
            DashboardLayout::Stacked => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(grid_area);
                vec![rows[0], rows[1]]
            }
            DashboardLayout::StudioStage => {
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
                    .split(grid_area);
                let right_stack = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                    ])
                    .split(cols[1]);
                vec![cols[0], right_stack[0], right_stack[1], right_stack[2]]
            }
            DashboardLayout::CinemaSplit => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Percentage(62), Constraint::Percentage(38)])
                    .split(grid_area);
                let btm = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(rows[1]);
                vec![rows[0], btm[0], btm[1]]
            }
            DashboardLayout::TriptychFocus => {
                let cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Percentage(24),
                        Constraint::Percentage(52),
                        Constraint::Percentage(24),
                    ])
                    .split(grid_area);
                vec![cols[0], cols[1], cols[2]]
            }
            DashboardLayout::MasterConsole => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Percentage(52), Constraint::Percentage(48)])
                    .split(grid_area);
                let btm = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                    ])
                    .split(rows[1]);
                vec![rows[0], btm[0], btm[1], btm[2], btm[3]]
            }
            DashboardLayout::Quad2x2 => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(grid_area);
                let top_cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(rows[0]);
                let btm_cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(rows[1]);
                vec![top_cols[0], top_cols[1], btm_cols[0], btm_cols[1]]
            }
            DashboardLayout::HeroPlusThree => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                    .split(grid_area);
                let btm_cols = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                    ])
                    .split(rows[1]);
                vec![rows[0], btm_cols[0], btm_cols[1], btm_cols[2]]
            }
            DashboardLayout::SixGrid3x2 => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(grid_area);
                let r1 = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                    ])
                    .split(rows[0]);
                let r2 = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                        Constraint::Ratio(1, 3),
                    ])
                    .split(rows[1]);
                vec![r1[0], r1[1], r1[2], r2[0], r2[1], r2[2]]
            }
            DashboardLayout::EightGrid4x2 => {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Ratio(1, 2), Constraint::Ratio(1, 2)])
                    .split(grid_area);
                let r1 = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                    ])
                    .split(rows[0]);
                let r2 = Layout::default()
                    .direction(Direction::Horizontal)
                    .constraints([
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                        Constraint::Ratio(1, 4),
                    ])
                    .split(rows[1]);
                vec![r1[0], r1[1], r1[2], r1[3], r2[0], r2[1], r2[2], r2[3]]
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualShowcase {
    NeonStage,
    SynthwaveCinema,
    KaleidoscopeGallery,
    AuroraTriptych,
    MasterConsole,
    AudiophileStudio,
}

pub const ALL_SHOWCASES: [VisualShowcase; 6] = [
    VisualShowcase::NeonStage,
    VisualShowcase::SynthwaveCinema,
    VisualShowcase::KaleidoscopeGallery,
    VisualShowcase::AuroraTriptych,
    VisualShowcase::MasterConsole,
    VisualShowcase::AudiophileStudio,
];

impl VisualShowcase {
    pub fn label(self) -> &'static str {
        match self {
            VisualShowcase::NeonStage => "Neon Stage (Default)",
            VisualShowcase::SynthwaveCinema => "Synthwave Cinema",
            VisualShowcase::KaleidoscopeGallery => "Kaleidoscope Gallery",
            VisualShowcase::AuroraTriptych => "Aurora Triptych",
            VisualShowcase::MasterConsole => "Master Console",
            VisualShowcase::AudiophileStudio => "Audiophile Studio",
        }
    }

    pub fn vibe(self) -> &'static str {
        match self {
            VisualShowcase::NeonStage => "Balanced showcase with maximum color & motion on launch.",
            VisualShowcase::SynthwaveCinema => {
                "Widescreen retro-futuristic sunset, mirror spectrum & eclipse."
            }
            VisualShowcase::KaleidoscopeGallery => {
                "Hypnotic 4-tile symmetry: mandala, tunnel, plasma & ripples."
            }
            VisualShowcase::AuroraTriptych => {
                "Flowing vertical silk & prism rain framing a wide aurora."
            }
            VisualShowcase::MasterConsole => {
                "3D prism horizon paired with crisp monitoring & eclipse."
            }
            VisualShowcase::AudiophileStudio => "Unclipped precision meters with zero dead space.",
        }
    }

    pub fn layout(self) -> DashboardLayout {
        match self {
            VisualShowcase::NeonStage => DashboardLayout::StudioStage,
            VisualShowcase::SynthwaveCinema => DashboardLayout::CinemaSplit,
            VisualShowcase::KaleidoscopeGallery => DashboardLayout::Quad2x2,
            VisualShowcase::AuroraTriptych => DashboardLayout::TriptychFocus,
            VisualShowcase::MasterConsole => DashboardLayout::MasterConsole,
            VisualShowcase::AudiophileStudio => DashboardLayout::StudioStage,
        }
    }

    pub fn tile_modes(self) -> [VisualGraphMode; 8] {
        use VisualGraphMode::*;
        match self {
            VisualShowcase::NeonStage => [
                MirrorHorizonSpectrum,
                NeonMandalaBloom,
                AuroraWaveRibbon,
                CosmicWarpStarfield,
                SynthwaveSunsetGrid,
                SolarEclipseRing,
                PrismRidge3D,
                KaleidoscopePrismTunnel,
            ],
            VisualShowcase::SynthwaveCinema => [
                SynthwaveSunsetGrid,
                MirrorHorizonSpectrum,
                SolarEclipseRing,
                CosmicWarpStarfield,
                PrismRidge3D,
                ChromaticPlasmaField,
                AuroraWaveRibbon,
                FireflyGalaxyPulse,
            ],
            VisualShowcase::KaleidoscopeGallery => [
                NeonMandalaBloom,
                KaleidoscopePrismTunnel,
                ChromaticPlasmaField,
                FireflyGalaxyPulse,
                SolarEclipseRing,
                CosmicWarpStarfield,
                MirrorHorizonSpectrum,
                AuroraWaveRibbon,
            ],
            VisualShowcase::AuroraTriptych => [
                BioluminescentJellyWaves,
                AuroraWaveRibbon,
                CyberMatrixEqualizer,
                MirrorHorizonSpectrum,
                ChromaticPlasmaField,
                NeonMandalaBloom,
                CosmicWarpStarfield,
                SolarEclipseRing,
            ],
            VisualShowcase::MasterConsole => [
                PrismRidge3D,
                AnalogVu,
                PhaseLissajous,
                SolarEclipseRing,
                SpectrogramWaterfall,
                OctaveBands,
                ClockServoDrift,
                BitActivityMatrix,
            ],
            VisualShowcase::AudiophileStudio => [
                Spectrum32,
                AnalogVu,
                PhaseLissajous,
                SpectrogramWaterfall,
                OctaveBands,
                EbuR128Radar,
                ClockServoDrift,
                BitActivityMatrix,
            ],
        }
    }
}
