//! Real-Time Modular Tiling Visuals Studio for Orchestria TUI.
//!
//! Features 44 visuals across 6 families (12 colorful Visual Art showcase modes + 32
//! audiophile monitoring modes), 11 dynamic layouts, 6 curated one-click showcases,
//! 100% full-height rendering (no bottom keybind strip), smooth AGC auto-gain,
//! decaying peak-hold ballistics, wall-clock animation, and right-click interaction.

mod art_cosmic;
mod art_waves;
pub mod canvas;
mod dynamics;
mod hardware;
pub mod layouts;
pub mod modes;
pub mod picker;
mod spatial;
mod spectral;
mod waveform;

#[cfg(test)]
mod tests;

use std::time::Instant;

use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, Borders};

use crate::dsp::DiagnosticSnapshot;
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::theme::ThemePalette;

pub(super) fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub use layouts::{DashboardLayout, VisualShowcase, ALL_LAYOUTS, ALL_SHOWCASES};
pub use modes::{TileFit, VisualFamily, VisualGraphMode, ALL_FAMILIES, ALL_MODES};
pub use picker::{VisualPickerAction, VisualPickerModal, VisualPickerTab};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileSlot {
    pub visual: VisualGraphMode,
}

struct TileFrame<'a> {
    theme: &'a ThemePalette,
    spectrum: &'a [f32; 32],
    peak_l: f32,
    peak_r: f32,
    phase: f32,
    eq_gains: &'a [f32; 10],
}

pub struct VisualsDashboard {
    pub layout: DashboardLayout,
    pub focused_tile: usize,
    pub tiles: [TileSlot; 8],
    pub is_zoomed: bool,
    pub mode: VisualGraphMode,
    pub last_tile_rects: Vec<(Rect, usize)>,
    pub picker: VisualPickerModal,

    // Real-time animation & audio ballistics state
    pub anim_phase: f64,
    last_tick: Instant,
    pub agc_ceiling: f32,
    pub beat_pulse: f32,
    prev_bass_energy: f32,
    pub peak_hold_32: [f32; 32],
    pub peak_l_hold: f32,
    pub peak_r_hold: f32,
    lissajous_trail: Vec<(f32, f32)>,
    ripples: Vec<(f32, f32)>,

    // Rolling histories
    waterfall_history: Vec<Vec<f32>>,
    loudness_history: Vec<f32>,
    crest_history: Vec<f32>,
    correlation_history: Vec<f32>,
    gr_history: Vec<f32>,
    /// Latest unified timestamped diagnostic snapshot supplied by `AudioStreamer`.
    pub(super) last_diag: Option<DiagnosticSnapshot>,
}

impl Default for VisualsDashboard {
    fn default() -> Self {
        Self::new()
    }
}

impl VisualsDashboard {
    pub fn new() -> Self {
        let showcase = VisualShowcase::NeonStage;
        let mode_arr = showcase.tile_modes();
        let tiles = [
            TileSlot {
                visual: mode_arr[0],
            },
            TileSlot {
                visual: mode_arr[1],
            },
            TileSlot {
                visual: mode_arr[2],
            },
            TileSlot {
                visual: mode_arr[3],
            },
            TileSlot {
                visual: mode_arr[4],
            },
            TileSlot {
                visual: mode_arr[5],
            },
            TileSlot {
                visual: mode_arr[6],
            },
            TileSlot {
                visual: mode_arr[7],
            },
        ];
        Self {
            layout: showcase.layout(),
            focused_tile: 0,
            tiles,
            is_zoomed: false,
            mode: mode_arr[0],
            last_tile_rects: Vec::new(),
            picker: VisualPickerModal::new(),
            anim_phase: 0.0,
            last_tick: Instant::now(),
            agc_ceiling: -12.0,
            beat_pulse: 0.0,
            prev_bass_energy: 0.0,
            peak_hold_32: [-60.0; 32],
            peak_l_hold: -60.0,
            peak_r_hold: -60.0,
            lissajous_trail: Vec::new(),
            ripples: Vec::new(),
            waterfall_history: Vec::new(),
            loudness_history: Vec::new(),
            crest_history: Vec::new(),
            correlation_history: Vec::new(),
            gr_history: Vec::new(),
            last_diag: None,
        }
    }

    /// Returns the latest diagnostic snapshot ONLY if present and not stale (`<= TELEMETRY_STALE_MS`).
    pub(super) fn fresh_diag(&self) -> Option<&DiagnosticSnapshot> {
        let now = now_epoch_ms();
        self.last_diag.as_ref().filter(|d| !d.is_stale(now))
    }

    pub fn tile_modes(&self) -> [VisualGraphMode; 8] {
        [
            self.tiles[0].visual,
            self.tiles[1].visual,
            self.tiles[2].visual,
            self.tiles[3].visual,
            self.tiles[4].visual,
            self.tiles[5].visual,
            self.tiles[6].visual,
            self.tiles[7].visual,
        ]
    }

    pub fn apply_showcase(&mut self, showcase: VisualShowcase) {
        self.layout = showcase.layout();
        let modes = showcase.tile_modes();
        for (i, m) in modes.into_iter().enumerate() {
            self.tiles[i].visual = m;
        }
        if self.focused_tile >= self.layout.tile_count() {
            self.focused_tile = 0;
        }
        self.mode = self.tiles[self.focused_tile].visual;
    }

    pub fn reset_defaults(&mut self) {
        self.is_zoomed = false;
        self.focused_tile = 0;
        self.apply_showcase(VisualShowcase::NeonStage);
    }

    pub fn focus_tile(&mut self, idx: usize) {
        let max_tiles = self.layout.tile_count();
        if idx < max_tiles {
            self.focused_tile = idx;
            self.mode = self.tiles[idx].visual;
        }
    }

    pub fn set_tile_visual(&mut self, idx: usize, mode: VisualGraphMode) {
        if idx < self.tiles.len() {
            self.tiles[idx].visual = mode;
            if idx == self.focused_tile {
                self.mode = mode;
            }
        }
    }

    pub fn open_picker_visuals(&mut self, tile_idx: usize) {
        let idx = tile_idx.min(self.layout.tile_count().saturating_sub(1));
        self.focus_tile(idx);
        let cur = self.tiles[idx].visual;
        self.picker
            .open_visuals(idx, cur, self.layout, self.tile_modes());
    }

    pub fn open_picker_layouts(&mut self) {
        let idx = self
            .focused_tile
            .min(self.layout.tile_count().saturating_sub(1));
        let cur = self.tiles[idx].visual;
        self.picker
            .open_layouts(idx, cur, self.layout, self.tile_modes());
    }

    pub fn apply_picker_action(&mut self, action: VisualPickerAction) -> Option<String> {
        match action {
            VisualPickerAction::None => None,
            VisualPickerAction::PreviewMode(tile, mode) => {
                self.set_tile_visual(tile, mode);
                None
            }
            VisualPickerAction::PreviewShowcase(sc) => {
                self.apply_showcase(sc);
                None
            }
            VisualPickerAction::PreviewLayout(layout) => {
                self.layout = layout;
                if self.focused_tile >= self.layout.tile_count() {
                    self.focused_tile = 0;
                }
                self.mode = self.tiles[self.focused_tile].visual;
                None
            }
            VisualPickerAction::Apply => Some(format!(
                "Applied {} on Tile {}.",
                self.tiles[self.focused_tile].visual.short_label(),
                self.focused_tile + 1
            )),
            VisualPickerAction::Cancel {
                target_tile,
                original_mode,
                original_layout,
                original_tiles,
            } => {
                self.layout = original_layout;
                for (i, m) in original_tiles.into_iter().enumerate() {
                    self.tiles[i].visual = m;
                }
                self.set_tile_visual(target_tile, original_mode);
                Some("Cancelled Visuals Picker.".to_string())
            }
        }
    }

    pub fn tile_at(&self, col: u16, row: u16) -> Option<usize> {
        for &(rect, idx) in &self.last_tile_rects {
            if rect_contains(rect, col, row) {
                return Some(idx);
            }
        }
        None
    }

    pub fn cycle_layout(&mut self) {
        self.layout = self.layout.next();
        let max_tiles = self.layout.tile_count();
        if self.focused_tile >= max_tiles {
            self.focused_tile = 0;
        }
        self.mode = self.tiles[self.focused_tile].visual;
    }

    pub fn cycle_mode(&mut self) {
        self.tiles[self.focused_tile].visual = self.tiles[self.focused_tile].visual.next();
        self.mode = self.tiles[self.focused_tile].visual;
    }

    pub fn cycle_mode_prev(&mut self) {
        self.tiles[self.focused_tile].visual = self.tiles[self.focused_tile].visual.prev();
        self.mode = self.tiles[self.focused_tile].visual;
    }

    pub fn toggle_zoom(&mut self) {
        self.is_zoomed = !self.is_zoomed;
    }

    pub fn handle_key(&mut self, code: KeyCode) {
        let max_tiles = self.layout.tile_count();
        match code {
            KeyCode::Tab | KeyCode::Right => {
                self.focused_tile = (self.focused_tile + 1) % max_tiles;
                self.mode = self.tiles[self.focused_tile].visual;
            }
            KeyCode::BackTab | KeyCode::Left => {
                self.focused_tile = (self.focused_tile + max_tiles - 1) % max_tiles;
                self.mode = self.tiles[self.focused_tile].visual;
            }
            KeyCode::Char('v') | KeyCode::Char('V') | KeyCode::Enter => {
                self.cycle_mode();
            }
            KeyCode::Char('b') | KeyCode::Char('B') => {
                self.cycle_mode_prev();
            }
            KeyCode::Char('l') | KeyCode::Char('L') => {
                self.cycle_layout();
            }
            KeyCode::Char('p') | KeyCode::Char('P') => {
                self.open_picker_visuals(self.focused_tile);
            }
            KeyCode::Char('r') | KeyCode::Char('R') => {
                self.reset_defaults();
            }
            KeyCode::Char('z') | KeyCode::Char('Z') => {
                self.toggle_zoom();
            }
            _ => {}
        }
    }

    pub(super) fn agc_norm_db(&self, db: f32) -> f32 {
        const FLOOR: f32 = -58.0;
        let ceiling = self.agc_ceiling.max(FLOOR + 12.0);
        ((db - FLOOR) / (ceiling - FLOOR)).clamp(0.0, 1.0)
    }

    pub(super) fn agc_norm_spectrum(&self, spectrum: &[f32; 32]) -> [f32; 32] {
        let mut out = [0.0f32; 32];
        for (i, &db) in spectrum.iter().enumerate() {
            out[i] = self.agc_norm_db(db);
        }
        out
    }

    pub(super) fn band_energy(&self, norm: &[f32; 32], start: usize, end: usize) -> f32 {
        if start >= end || start >= 32 {
            return 0.0;
        }
        let end = end.min(32);
        let sum: f32 = norm[start..end].iter().copied().sum();
        (sum / (end - start) as f32).clamp(0.0, 1.0)
    }

    fn update_telemetry(&mut self, spectrum: &[f32; 32], peak_l: f32, peak_r: f32, phase: f32) {
        let now = Instant::now();
        let dt = now
            .saturating_duration_since(self.last_tick)
            .as_secs_f32()
            .min(0.25);
        self.last_tick = now;
        self.anim_phase = (self.anim_phase + dt as f64 * 1.45) % (std::f64::consts::TAU * 500.0);

        // Smooth Auto-Gain envelope so normal listening fills 75-90% of tile height
        let frame_max = spectrum.iter().copied().fold(-60.0f32, f32::max);
        let target_ceiling = (frame_max + 4.0).clamp(-30.0, 0.0);
        if target_ceiling > self.agc_ceiling {
            self.agc_ceiling += (target_ceiling - self.agc_ceiling) * (dt * 6.0).min(1.0);
        } else {
            self.agc_ceiling += (target_ceiling - self.agc_ceiling) * (dt * 0.55).min(1.0);
        }

        // True decaying peak-hold ballistics
        let decay_per_sec = 18.0 * dt;
        for (i, &db) in spectrum.iter().enumerate() {
            let clamped = db.clamp(-60.0, 0.0);
            if clamped >= self.peak_hold_32[i] {
                self.peak_hold_32[i] = clamped;
            } else {
                self.peak_hold_32[i] = (self.peak_hold_32[i] - decay_per_sec).max(clamped);
            }
        }
        let pl = peak_l.clamp(-60.0, 6.0);
        let pr = peak_r.clamp(-60.0, 6.0);
        self.peak_l_hold = if pl >= self.peak_l_hold {
            pl
        } else {
            (self.peak_l_hold - 14.0 * dt).max(pl)
        };
        self.peak_r_hold = if pr >= self.peak_r_hold {
            pr
        } else {
            (self.peak_r_hold - 14.0 * dt).max(pr)
        };

        // Bass onset beat detector for shockwave ripples & blooms
        let bass_energy = spectrum[0..6]
            .iter()
            .copied()
            .map(|d| self.agc_norm_db(d))
            .sum::<f32>()
            / 6.0;
        let onset = bass_energy - self.prev_bass_energy;
        if onset > 0.14 && bass_energy > 0.32 && self.beat_pulse < 0.45 {
            self.beat_pulse = 1.0;
            self.ripples.push((0.02, bass_energy.clamp(0.4, 1.0)));
            if self.ripples.len() > 6 {
                self.ripples.remove(0);
            }
        } else {
            self.beat_pulse = (self.beat_pulse - dt * 2.8).max(0.0);
        }
        self.prev_bass_energy = bass_energy;

        for (age, _) in &mut self.ripples {
            *age += dt * 0.65;
        }
        self.ripples.retain(|(age, _)| *age <= 1.15);

        // Lissajous phosphor trail update
        let amp = ((peak_l.max(peak_r) + 58.0) / 58.0).clamp(0.1, 1.0);
        let spread = (1.0 - phase * 0.4).clamp(0.2, 1.3);
        let lx = (self.anim_phase as f32 * 3.1).sin() * amp * spread;
        let ly = (self.anim_phase as f32 * 2.7 + phase * 1.57).cos() * amp;
        self.lissajous_trail.push((lx, ly));
        if self.lissajous_trail.len() > 48 {
            self.lissajous_trail.remove(0);
        }

        // Rolling history buffers
        self.waterfall_history.insert(0, spectrum.to_vec());
        if self.waterfall_history.len() > 96 {
            self.waterfall_history.truncate(96);
        }

        let current_level_db = self
            .fresh_diag()
            .map(|d| d.audio.lufs_momentary.clamp(-70.0, 0.0))
            .unwrap_or_else(|| peak_l.max(peak_r).clamp(-70.0, 0.0));
        self.loudness_history.insert(0, current_level_db);
        if self.loudness_history.len() > 140 {
            self.loudness_history.pop();
        }

        let crest = self
            .fresh_diag()
            .map(|d| d.audio.crest_factor_db.clamp(0.0, 30.0))
            .unwrap_or(0.0);
        self.crest_history.insert(0, crest);
        if self.crest_history.len() > 100 {
            self.crest_history.pop();
        }

        self.correlation_history.insert(0, phase);
        if self.correlation_history.len() > 100 {
            self.correlation_history.pop();
        }

        let gr = self
            .fresh_diag()
            .map(|d| d.audio.limiter_gr_db.abs())
            .unwrap_or(0.0);
        self.gr_history.insert(0, gr);
        if self.gr_history.len() > 100 {
            self.gr_history.pop();
        }
    }

    /// Renders the Visuals Studio driven by the single unified timestamped `DiagnosticSnapshot`.
    pub fn render_with_diagnostic(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        diag: &DiagnosticSnapshot,
        eq_gains: &[f32; 10],
    ) {
        self.last_diag = Some(*diag);
        self.render_inner(
            f,
            area,
            theme,
            &diag.audio.spectrum_32,
            diag.audio.peak_left_db,
            diag.audio.peak_right_db,
            diag.audio.phase_correlation,
            eq_gains,
        );
    }

    pub fn render(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
        peak_l: f32,
        peak_r: f32,
        phase: f32,
        eq_gains: &[f32; 10],
    ) {
        self.last_diag = None;
        self.render_inner(f, area, theme, spectrum, peak_l, peak_r, phase, eq_gains);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_inner(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        theme: &ThemePalette,
        spectrum: &[f32; 32],
        peak_l: f32,
        peak_r: f32,
        phase: f32,
        eq_gains: &[f32; 10],
    ) {
        if area.width < 10 || area.height < 6 {
            return;
        }

        self.update_telemetry(spectrum, peak_l, peak_r, phase);
        self.last_tile_rects.clear();
        let frame = TileFrame {
            theme,
            spectrum,
            peak_l,
            peak_r,
            phase,
            eq_gains,
        };

        // Maximized view fills 100% of area cleanly
        if self.is_zoomed {
            let visual = self.tiles[self.focused_tile].visual;
            self.last_tile_rects.push((area, self.focused_tile));
            let block = Block::default()
                .title(format!(
                    " [MAXIMIZED TILE {}: {}] ",
                    self.focused_tile + 1,
                    visual.label()
                ))
                .title_alignment(Alignment::Center)
                .borders(Borders::ALL)
                .border_style(
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD),
                );
            let inner = block.inner(area);
            f.render_widget(block, area);
            self.render_tile_content(f, inner, visual, &frame);
            return;
        }

        // Full 100% height for tiles — no bottom keybind strip!
        let tile_rects = self.layout.compute_rects(area);
        for (idx, &rect) in tile_rects.iter().enumerate() {
            self.last_tile_rects.push((rect, idx));
            let is_focus = idx == self.focused_tile;
            let visual = self.tiles[idx].visual;
            let border_color = if is_focus {
                theme.primary
            } else {
                theme.border
            };
            let title_str = format!(
                " [{}:{}{}] ",
                idx + 1,
                visual.short_label(),
                if is_focus { " (FOCUSED)" } else { "" }
            );
            let block = Block::default()
                .title(title_str)
                .borders(Borders::ALL)
                .border_style(Style::default().fg(border_color).add_modifier(if is_focus {
                    Modifier::BOLD
                } else {
                    Modifier::empty()
                }));
            let inner = block.inner(rect);
            f.render_widget(block, rect);
            self.render_tile_content(f, inner, visual, &frame);
        }
    }

    pub fn render_picker(&mut self, f: &mut ratatui::Frame, full_area: Rect, theme: &ThemePalette) {
        self.picker.render(f, full_area, theme);
    }

    fn render_tile_content(
        &mut self,
        f: &mut ratatui::Frame,
        area: Rect,
        visual: VisualGraphMode,
        frame: &TileFrame<'_>,
    ) {
        let theme = frame.theme;
        let spectrum = frame.spectrum;
        let peak_l = frame.peak_l;
        let peak_r = frame.peak_r;
        let phase = frame.phase;
        let eq_gains = frame.eq_gains;
        match visual {
            // Visual Art Showcase (12)
            VisualGraphMode::MirrorHorizonSpectrum => {
                self.render_mirror_horizon_spectrum(f, area, spectrum)
            }
            VisualGraphMode::AuroraWaveRibbon => self.render_aurora_wave_ribbon(f, area, spectrum),
            VisualGraphMode::NeonMandalaBloom => self.render_neon_mandala_bloom(f, area, spectrum),
            VisualGraphMode::CosmicWarpStarfield => {
                self.render_cosmic_warp_starfield(f, area, spectrum)
            }
            VisualGraphMode::SynthwaveSunsetGrid => {
                self.render_synthwave_sunset_grid(f, area, spectrum)
            }
            VisualGraphMode::ChromaticPlasmaField => {
                self.render_chromatic_plasma_field(f, area, spectrum)
            }
            VisualGraphMode::PrismRidge3D => self.render_prism_ridge_3d(f, area, spectrum),
            VisualGraphMode::SolarEclipseRing => self.render_solar_eclipse_ring(f, area, spectrum),
            VisualGraphMode::BioluminescentJellyWaves => {
                self.render_bioluminescent_jelly_waves(f, area, spectrum, peak_l, peak_r)
            }
            VisualGraphMode::FireflyGalaxyPulse => {
                self.render_firefly_galaxy_pulse(f, area, spectrum)
            }
            VisualGraphMode::CyberMatrixEqualizer => {
                self.render_cyber_matrix_equalizer(f, area, spectrum)
            }
            VisualGraphMode::KaleidoscopePrismTunnel => {
                self.render_kaleidoscope_prism_tunnel(f, area, spectrum)
            }
            // Spectral (8)
            VisualGraphMode::Spectrum32 => self.render_spectrum_32(f, area, theme, spectrum),
            VisualGraphMode::Spectrum64 => self.render_spectrum_64(f, area, theme, spectrum),
            VisualGraphMode::Spectrum128 => self.render_spectrum_128(f, area, theme, spectrum),
            VisualGraphMode::SpectrogramWaterfall => {
                self.render_waterfall(f, area, theme, spectrum)
            }
            VisualGraphMode::IsometricWaterfall => {
                self.render_isometric_waterfall(f, area, theme, spectrum)
            }
            VisualGraphMode::SpectralCentroid => {
                self.render_spectral_centroid(f, area, theme, spectrum)
            }
            VisualGraphMode::OctaveBands => self.render_octave_bands(f, area, theme, spectrum),
            VisualGraphMode::SpectralFlatness => {
                self.render_spectral_flatness(f, area, theme, spectrum)
            }
            // Spatial (6)
            VisualGraphMode::PhaseLissajous => {
                self.render_phase_scope(f, area, theme, phase, peak_l, peak_r)
            }
            VisualGraphMode::PolarSoundstage => {
                self.render_polar_soundstage(f, area, theme, peak_l, peak_r, phase)
            }
            VisualGraphMode::StereoCorrelation => {
                self.render_stereo_correlation(f, area, theme, phase)
            }
            VisualGraphMode::MidSideRatio => {
                self.render_mid_side_ratio(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::BinauralAperture => {
                self.render_binaural_aperture(f, area, theme, phase)
            }
            VisualGraphMode::DiamondVectorScope => {
                self.render_diamond_vectorscope(f, area, theme, peak_l, peak_r, phase)
            }
            // Dynamics (6)
            VisualGraphMode::AnalogVu => self.render_analog_vu(f, area, theme, peak_l, peak_r),
            VisualGraphMode::EbuR128Radar => {
                self.render_ebu_r128_radar(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::DynamicCrestHistory => {
                self.render_dynamic_crest_history(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::LimiterGrScope => self.render_limiter_gr_scope(f, area, theme),
            VisualGraphMode::DynamicHistogram => {
                self.render_dynamic_histogram(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::InterSamplePeakGuard => {
                self.render_isp_guard(f, area, theme, peak_l, peak_r)
            }
            // Waveform (5)
            VisualGraphMode::ZeroCrossingScope => {
                self.render_zero_crossing_scope(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::RadialAudioRing => {
                self.render_radial_audio_ring(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::EnvelopeRibbon => {
                self.render_envelope_ribbon(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::PitchTracker => self.render_pitch_tracker(f, area, theme, spectrum),
            VisualGraphMode::TransientAttackDetector => {
                self.render_transient_attack(f, area, theme, peak_l, peak_r)
            }
            // Hardware (7)
            VisualGraphMode::BitActivityMatrix => {
                self.render_bit_activity_matrix(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::BitScopeHex => {
                self.render_bit_scope_hex(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::ClockServoDrift => self.render_clock_servo_drift(f, area, theme),
            VisualGraphMode::RingBufferTank => self.render_ring_buffer_tank(f, area, theme),
            VisualGraphMode::ThdDistortionAnalyzer => {
                self.render_thd_distortion(f, area, theme, peak_l, peak_r)
            }
            VisualGraphMode::DeEsserClampScope => {
                self.render_deesser_clamp_scope(f, area, theme, spectrum)
            }
            VisualGraphMode::DspSignalFlow => self.render_dsp_signal_flow(f, area, theme, eq_gains),
        }
    }
}
