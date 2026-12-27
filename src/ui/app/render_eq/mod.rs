//! Rendering for the EQ & Sound Enhancer workspace split by visible panel:
//! - [`graphic_eq`]: 10-band ISO graphic equalizer rails
//! - [`mastering`]: 4-category Sound Enhancer workbench & controls

mod graphic_eq;
mod mastering;

pub(crate) use mastering::mastering_controls_for_category;
