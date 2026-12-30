//! Shared playback port. Concrete engines implement it in their own modules.
use crate::error::PlayerError;
use dawnsight_core::media_source::FileRevision;

/// Request metadata of one resolver result. Never send to IPC or diagnostics.
#[derive(Clone, Default)]
pub struct NetworkPlaybackOpts {
    pub page_url: Option<String>,
    pub referrer: Option<String>,
    pub user_agent: Option<String>,
    pub audio_referrer: Option<String>,
    pub audio_user_agent: Option<String>,
    pub cookies_file: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subtitle {
    Embedded(i64),
    Sidecar(FileRevision),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tracks {
    pub(crate) audio: Option<i64>,
    pub(crate) subtitle: Option<Subtitle>,
    pub(crate) visible: bool,
}

/// Optional disk work that the host runs outside its PlayerService mutex.
pub(crate) type SubtitlePreload =
    Box<dyn FnOnce(&dyn Fn() -> bool) -> Result<(), PlayerError> + Send>;

/// Probing runs outside the control mutex. The short activation reads the
/// current clock only after the host has revalidated the page and request.
pub(crate) type FormatActivation = Box<dyn FnOnce(bool) -> Result<(u64, u64), PlayerError> + Send>;
pub(crate) type FormatLoader = Box<
    dyn FnOnce(&str, Option<&str>, NetworkPlaybackOpts) -> Result<FormatActivation, PlayerError>
        + Send,
>;

pub(crate) trait PlaybackBackend: Send + Sync {
    fn format_loader(&self) -> Result<FormatLoader, PlayerError>;
    fn open_media(
        &self,
        target: &str,
        audio_url: Option<&str>,
        network: NetworkPlaybackOpts,
    ) -> Result<(), PlayerError>;
    fn play(&self) -> Result<(), PlayerError>;
    fn pause(&self) -> Result<(), PlayerError>;
    fn stop(&self) -> Result<(), PlayerError>;
    fn seek_ms(&self, position_ms: u64) -> Result<(), PlayerError>;
    fn seek_exact_ms(&self, position_ms: u64) -> Result<(), PlayerError>;
    fn set_volume(&self, volume: f64) -> Result<(), PlayerError>;
    fn set_rate(&self, rate: f64) -> Result<(), PlayerError>;
    fn duration_ms(&self) -> Result<u64, PlayerError>;
    fn position_ms(&self) -> Result<u64, PlayerError>;
    fn waiting(&self) -> Result<bool, PlayerError>;
    fn paused(&self) -> Result<bool, PlayerError>;
    fn playback_rate(&self) -> Result<f64, PlayerError>;
    fn eof_reached(&self) -> Result<bool, PlayerError>;
    fn remote_playback_failed(&self) -> bool;
    fn drain_diagnostic_events(&self) -> bool;

    fn clear_subtitle(&self) -> Result<(), PlayerError>;
    fn preload_embedded(&self, _index: i64) -> Result<Option<SubtitlePreload>, PlayerError> {
        Ok(None)
    }
    fn suspend_ass(&self) {}
    fn set_embedded_subtitle(&self, stream_index: i64) -> Result<(), PlayerError>;
    fn set_external_subtitle(&self, path: &str) -> Result<(), PlayerError>;
    fn set_embedded_audio(&self, stream_index: i64) -> Result<(), PlayerError>;
    fn apply_subtitle_margin(&self, fullscreen: bool) -> Result<(), PlayerError>;
    fn set_surface_mode(&self, fullscreen: bool) -> Result<(), PlayerError>;
    fn forward_surface_event(&self, phase: &str, x: i32, y: i32) -> Result<(), PlayerError>;

    fn load_episode(&self, file: &FileRevision, at: u64) -> Result<(), PlayerError>;
    fn episode_ready(&self, file: &FileRevision) -> bool;
    fn replay_tracks(&self) -> Result<Tracks, PlayerError>;
    fn restore_tracks(&self, tracks: &Tracks) -> Result<(), PlayerError>;
    fn select_replay_subtitle(&self, subtitle: &Subtitle) -> Result<(), PlayerError>;

    /// Whether this backend renders beneath a transparent WebView (React draws overlays).
    fn is_underlay(&self) -> bool {
        false
    }

    /// Active subtitle lines sampled from the backend's playback clock (Underlay mode).
    fn subtitle_frame(&self, _delay_ms: i32, _native: bool) -> crate::model::SubtitleFrame {
        Default::default()
    }

    #[cfg(test)]
    fn active_subtitle_lines(&self, delay_ms: i32) -> Vec<String> {
        self.subtitle_frame(delay_ms, false).lines
    }

    fn shutdown(self: Box<Self>);
}
