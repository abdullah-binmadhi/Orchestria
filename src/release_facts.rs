//! Single source of truth for current Orchestria release facts.
//!
//! Derives package version, build SHA, mastering presets, bundled EQ profiles,
//! visual modes, DAC flavors, and HAL ABI version directly from the compiled crate
//! so documentation, release notes, and qualification checks stay synchronized.

use crate::autoeq::get_bundled_profiles;
use crate::dsp::enhancer::{DacHardwareFlavor, MasteringPreset};
use crate::dsp::shm_capture::ORCHESTRIA_SHM_VERSION;
use crate::harvest::updater::current_build_sha;
use crate::ui::visuals::ALL_FAMILIES;
use serde::{Deserialize, Serialize};

/// Canonical snapshot of current build and capability counts generated from one source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseFacts {
    pub crate_name: String,
    pub version: String,
    pub build_sha: String,
    pub mastering_preset_count: usize,
    pub bundled_eq_profile_count: usize,
    pub visual_style_count: usize,
    pub dac_flavor_count: usize,
    pub hal_shm_version: u32,
}

impl ReleaseFacts {
    pub fn current() -> Self {
        Self {
            crate_name: env!("CARGO_PKG_NAME").to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            build_sha: current_build_sha().to_string(),
            mastering_preset_count: MasteringPreset::all().len(),
            bundled_eq_profile_count: get_bundled_profiles(48_000.0).len(),
            visual_style_count: ALL_FAMILIES.iter().map(|f| f.count()).sum(),
            dac_flavor_count: DacHardwareFlavor::all().len(),
            hal_shm_version: ORCHESTRIA_SHM_VERSION,
        }
    }

    pub fn to_markdown_summary(&self) -> String {
        format!(
            "- **Version:** `v{}` (build `{}`)\n\
             - **Mastering Presets:** {}\n\
             - **Bundled EQ Profiles:** {}\n\
             - **Visual Modes:** {}\n\
             - **DAC Hardware Flavors:** {}\n\
             - **macOS HAL SHM ABI:** v{}\n",
            self.version,
            self.build_sha,
            self.mastering_preset_count,
            self.bundled_eq_profile_count,
            self.visual_style_count,
            self.dac_flavor_count,
            self.hal_shm_version,
        )
    }
}
