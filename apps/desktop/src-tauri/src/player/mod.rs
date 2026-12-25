//! App compat: player implementation lives in `dawnsight-player`
//! (player-crate migration).
//!
//! Existing `crate::player::…` paths keep working through this re-export.

pub use dawnsight_player::{
    error, model, service, source, MediaSource, MediaSourceKind, PlayerError, PlayerErrorCode,
    PlayerEvent, PlayerService, PlayerSnapshot, PlayerState,
};

/// Tauri/native-bound mpv glue stays in app (L2 player-crate audit §5).
pub mod mpv;
#[cfg(feature = "alhazen")]
pub mod underlay;

/// Unified desktop video surface (either `alhazen` GPU underlay or legacy `mpv` child window).
pub enum DesktopSurface {
    Mpv(mpv::window::VideoSurface),
    #[cfg(feature = "alhazen")]
    Underlay(underlay::UnderlaySurface),
}

impl DesktopSurface {
    pub fn set_bounds(
        &self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        scale: f64,
    ) -> Result<(), PlayerError> {
        match self {
            DesktopSurface::Mpv(surface) => {
                let to_px = |value: f64| (value * scale).round() as i32;
                surface.set_bounds(to_px(x), to_px(y), to_px(width), to_px(height))
            }
            #[cfg(feature = "alhazen")]
            DesktopSurface::Underlay(surface) => surface.set_bounds(x, y, width, height, scale),
        }
    }

    pub fn shutdown(&self) {
        match self {
            DesktopSurface::Mpv(_) => {}
            #[cfg(feature = "alhazen")]
            DesktopSurface::Underlay(surface) => surface.shutdown(),
        }
    }
}
