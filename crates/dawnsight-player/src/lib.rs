//! Player domain: PlayerService, Alhazen playback backend, playback state machine.
//!
//! Online playback targets, scoped cookie files, and request headers are assembled by
//! `dawnsight-app` and passed in via [`NetworkPlaybackOpts`]; Tauri windows,
//! native surfaces, resource lookup, and commands stay in the app.

pub mod alhazen;
pub mod alhazen_backend;
pub(crate) mod backend;
pub mod error;
pub mod model;
pub mod service;
pub mod source;

pub use alhazen_backend::AlhazenFrameSource;
pub use backend::NetworkPlaybackOpts;
pub use error::{PlayerError, PlayerErrorCode};
pub use model::{PlayerEvent, PlayerSnapshot, PlayerState};
pub use service::PlayerService;
pub use source::{MediaSource, MediaSourceKind};
