//! App compat: player implementation lives in `dawnsight-player`.
//!
//! Existing `crate::player::…` paths keep working through this re-export.

pub use dawnsight_player::{
    error, model, service, source, AlhazenFrameSource, MediaSource, MediaSourceKind,
    NetworkPlaybackOpts, PlayerError, PlayerErrorCode, PlayerEvent, PlayerService, PlayerSnapshot,
    PlayerState,
};

pub mod underlay;

/// Desktop native GPU video surface powered by `alhazen-core` + `wgpu`.
pub struct DesktopSurface(underlay::UnderlaySurface);

impl DesktopSurface {
    pub fn from_underlay(surface: underlay::UnderlaySurface) -> Self {
        Self(surface)
    }

    pub(crate) fn visual_reader(&self) -> Option<underlay::VisualReader> {
        self.0.visual_reader()
    }

    pub fn set_bounds(
        &self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale: f64,
    ) -> Result<(), PlayerError> {
        self.0.set_bounds(x, y, width, height, scale)
    }

    pub fn shutdown(&self) {
        self.0.shutdown();
    }
}
