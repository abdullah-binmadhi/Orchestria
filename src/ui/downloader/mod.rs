//! Multi-source audio downloader, lossless swarm picker, queue, EQ, and visualizer tabs.

mod input;
mod render_main;
mod render_modals;
mod state;
mod submit;
mod types;
mod worker;

#[cfg(test)]
mod tests;

pub use state::DownloaderState;
pub use types::*;
