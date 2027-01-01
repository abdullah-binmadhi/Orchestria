//! Rendering for Audio Output routing, AutoEQ & Gear browser, and Braille telemetry curves,
//! split by visible panel:
//! - [`audio_output`]: Tab [3] Audio Output routing, devices, health & delay presets
//! - [`autoeq_browser`]: Tab [4] Presets & Gear browser and acoustic profile dropdown
//! - [`curves`]: Shared Unicode Braille waveform/telemetry curve plotters

mod audio_output;
mod autoeq_browser;
mod curves;
pub(super) mod layout;

pub(crate) use curves::render_braille_curve;
