//! Adapt libmpv to the shared playback port.
use super::LibMpvPlayer;
use crate::backend::{NetworkPlaybackOpts, PlaybackBackend, Subtitle, Tracks};
use crate::PlayerError;
use dawnsight_core::media_source::FileRevision;

impl PlaybackBackend for LibMpvPlayer {
    fn open_media(
        &self,
        target: &str,
        audio_url: Option<&str>,
        network: NetworkPlaybackOpts,
    ) -> Result<(), PlayerError> {
        LibMpvPlayer::open_media(self, target, audio_url, network)
    }

    fn play(&self) -> Result<(), PlayerError> {
        LibMpvPlayer::play(self)
    }

    fn pause(&self) -> Result<(), PlayerError> {
        LibMpvPlayer::pause(self)
    }

    fn stop(&self) -> Result<(), PlayerError> {
        LibMpvPlayer::stop(self)
    }

    fn seek_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        LibMpvPlayer::seek_ms(self, position_ms)
    }

    fn seek_exact_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        LibMpvPlayer::seek_exact_ms(self, position_ms)
    }

    fn set_volume(&self, volume: f64) -> Result<(), PlayerError> {
        LibMpvPlayer::set_volume(self, volume)
    }

    fn set_rate(&self, rate: f64) -> Result<(), PlayerError> {
        LibMpvPlayer::set_rate(self, rate)
    }

    fn duration_ms(&self) -> Result<u64, PlayerError> {
        LibMpvPlayer::duration_ms(self)
    }

    fn position_ms(&self) -> Result<u64, PlayerError> {
        LibMpvPlayer::position_ms(self)
    }

    fn waiting(&self) -> Result<bool, PlayerError> {
        LibMpvPlayer::waiting(self)
    }

    fn paused(&self) -> Result<bool, PlayerError> {
        LibMpvPlayer::paused(self)
    }

    fn playback_rate(&self) -> Result<f64, PlayerError> {
        LibMpvPlayer::playback_rate(self)
    }

    fn eof_reached(&self) -> Result<bool, PlayerError> {
        LibMpvPlayer::eof_reached(self)
    }

    fn drain_diagnostic_events(&self) -> bool {
        LibMpvPlayer::drain_diagnostic_events(self)
    }

    fn clear_subtitle(&self) -> Result<(), PlayerError> {
        LibMpvPlayer::clear_subtitle(self)
    }

    fn set_embedded_subtitle(&self, stream_index: i64) -> Result<(), PlayerError> {
        LibMpvPlayer::set_embedded_subtitle(self, stream_index)
    }

    fn set_external_subtitle(&self, path: &str) -> Result<(), PlayerError> {
        LibMpvPlayer::set_external_subtitle(self, path)
    }

    fn set_embedded_audio(&self, stream_index: i64) -> Result<(), PlayerError> {
        LibMpvPlayer::set_embedded_audio(self, stream_index)
    }

    fn apply_subtitle_margin(&self, fullscreen: bool) -> Result<(), PlayerError> {
        LibMpvPlayer::apply_subtitle_margin(self, fullscreen)
    }

    fn set_surface_mode(&self, fullscreen: bool) -> Result<(), PlayerError> {
        LibMpvPlayer::set_surface_mode(self, fullscreen)
    }

    fn forward_surface_event(&self, phase: &str, x: i32, y: i32) -> Result<(), PlayerError> {
        LibMpvPlayer::forward_surface_event(self, phase, x, y)
    }

    fn load_episode(&self, file: &FileRevision, at: u64) -> Result<(), PlayerError> {
        LibMpvPlayer::load_episode(self, file, at)
    }

    fn episode_ready(&self, file: &FileRevision) -> bool {
        LibMpvPlayer::episode_ready(self, file)
    }

    fn replay_tracks(&self) -> Result<Tracks, PlayerError> {
        LibMpvPlayer::replay_tracks(self)
    }

    fn restore_tracks(&self, tracks: &Tracks) -> Result<(), PlayerError> {
        LibMpvPlayer::restore_tracks(self, tracks)
    }

    fn select_replay_subtitle(&self, subtitle: &Subtitle) -> Result<(), PlayerError> {
        LibMpvPlayer::select_replay_subtitle(self, subtitle)
    }

    fn shutdown(self: Box<Self>) {
        #[cfg(target_os = "linux")]
        {
            (*self).terminate();
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = LibMpvPlayer::stop(&self);
            LibMpvPlayer::quit(&self);
        }
    }
}
