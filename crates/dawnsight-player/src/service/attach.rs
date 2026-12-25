//! Composition of native adapters. Playback and replay use PlaybackBackend.
use super::{PlayerError, PlayerService, PlayerState};
#[cfg(feature = "alhazen")]
use crate::backend::PlaybackBackend;
use crate::mpv::LibMpvPlayer;

impl PlayerService {
    #[cfg(feature = "alhazen")]
    pub fn attach_alhazen_backend(
        &mut self,
        true_underlay: bool,
    ) -> Result<crate::alhazen_backend::AlhazenFrameSource, PlayerError> {
        if self.shutdown {
            tracing::info!("skip alhazen init; app is shutting down");
            return Err(PlayerError::invalid_state("attach", self.snapshot.status));
        }
        let (backend, frame_source) = crate::alhazen_backend::AlhazenBackend::new();
        self.snapshot.underlay = Some(true_underlay && backend.is_underlay());
        self.backend = Some(Box::new(backend));
        if matches!(self.snapshot.status, PlayerState::Error | PlayerState::Idle) {
            self.snapshot.status = PlayerState::Idle;
            self.snapshot.error = None;
        }
        tracing::info!(true_underlay, "alhazen playback backend attached");
        Ok(frame_source)
    }

    pub fn set_underlay_active(&mut self, active: bool) {
        self.snapshot.underlay = Some(active);
    }

    pub fn attach_backend_with_wid(
        &mut self,
        wid: i64,
        script_path: Option<&str>,
    ) -> Result<(), PlayerError> {
        if self.shutdown {
            tracing::info!("skip libmpv init; app is shutting down");
            return Ok(());
        }
        if self.backend.is_some() {
            return Ok(());
        }

        match LibMpvPlayer::initialize_with_wid(wid, script_path) {
            Ok(backend) => {
                // New backend starts windowed; ensure subtitles clear the bar.
                if let Err(error) = backend.apply_subtitle_margin(self.surface_fullscreen) {
                    tracing::warn!(%error, "apply sub-margin-y after attach failed");
                }
                self.snapshot.underlay = Some(false);
                self.backend = Some(Box::new(backend));
                if matches!(self.snapshot.status, PlayerState::Error | PlayerState::Idle) {
                    self.snapshot.status = PlayerState::Idle;
                    self.snapshot.error = None;
                }
                Ok(())
            }
            Err(error) => {
                self.fail(error.clone());
                Err(error)
            }
        }
    }
}
