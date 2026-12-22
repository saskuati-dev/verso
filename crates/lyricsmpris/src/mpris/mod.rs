//! Leitura do player: MPRIS no Linux, API de mídia do sistema no Windows.

#[cfg(unix)]
pub mod connection;
#[cfg(unix)]
pub mod events;
#[cfg(unix)]
pub mod metadata;
#[cfg(unix)]
pub mod playback;
#[cfg(unix)]
pub mod proxies;
pub mod track;
#[cfg(windows)]
pub mod windows;

// Re-export main API for use across the crate
#[cfg(unix)]
#[allow(unused_imports)]
pub use connection::{PlaybackPriority, find_active_service, find_best_active_service};
#[cfg(unix)]
pub use events::MprisEventHandler;
#[cfg(unix)]
pub use metadata::get_metadata;
pub use track::TrackMetadata;
#[cfg(unix)]
pub use playback::{get_playback_status, get_position};
#[cfg(windows)]
pub use windows::{MprisEventHandler, find_active_service, get_metadata, get_playback_status, get_position};
