//! Player domain: PlayerService, libmpv playback, playback state machine.
//!
//! The optional alhazen module is for standalone local playback tests. Online
//! playback targets, Cookie files, and yt-dlp runtime paths are assembled by
//! `dawnsight-app` and passed in via [`NetworkPlaybackOpts`]; Tauri windows,
//! native surfaces, resource lookup, and commands stay in the app.

#[cfg(feature = "alhazen")]
pub mod alhazen;
#[cfg(feature = "alhazen")]
pub mod alhazen_backend;
pub(crate) mod backend;
pub mod error;
pub mod model;
pub mod mpv;
pub mod service;
pub mod source;

#[cfg(feature = "alhazen")]
pub use alhazen_backend::AlhazenFrameSource;
pub use backend::NetworkPlaybackOpts;
pub use error::{PlayerError, PlayerErrorCode};
pub use model::{PlayerEvent, PlayerSnapshot, PlayerState};
pub use service::PlayerService;
pub use source::{MediaSource, MediaSourceKind};
