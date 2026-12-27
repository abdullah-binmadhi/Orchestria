//! Studio Audiophile Sound Engine in pure Rust.
//!
//! Includes 10 Audiophile Mastering Processors:
//! 1. Sub-Bass Mono Consolidation (Elliptical Equalizer)
//! 2. Fletcher-Munson Dynamic Loudness Contour (ISO 226)
//! 3. Audiophile Headphone Crossfeed (Meier / Bauer HRTF)
//! 4. 1/2-Inch Analog Master Tape Emulation (Head Bump & Magnetic Glue)
//! 5. Transient Attack & Punch Shaper (Dual-Envelope Transient Designer)
//! 6. Mid/Side Spatial Tilt & Balance Matrix
//! 7. Dynamic Resonance Suppressor & De-Harshing Tamer
//! 8. Infrasonic DC Rumble Cut & Ultrasonic Boundary Filters
//! 9. Dual-Stage Mastering Bus Compressor (Opto Leveler + VCA Discrete Punch)
//! 10. Passive Pultec EQP-1A Velvet Air & Low-End Transformer Exciter
//!
//! Also provides 20 handcrafted audiophile and mood presets with integrated 10-band EQ
//! and dynamic acoustic gear adaptation.

mod dac_mimicker;
mod gear;
mod presets;
mod processor;

#[cfg(test)]
mod tests;

pub use dac_mimicker::{DacHardwareFlavor, DacMimickerEngine};
pub use gear::{
    AcousticGearProfile, CrossfeedMode, GearCoupling, GearEnclosure, GearFormFactor, GearSourceAmp,
    GearTonalBalance, SpeakerCalibrationTarget, SpeakerPlacement,
};
pub use presets::{MasteringPreset, SavedMasteringPreset};
pub use processor::{AudiophileEnhancer, EnhancerParams, PreparedEnhancerBank};
