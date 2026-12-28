//! Composition of native playback adapters. Playback and replay use PlaybackBackend.
use super::{PlayerError, PlayerService, PlayerState};
use crate::alhazen_backend::{AlhazenBackend, AlhazenFrameSource};
use crate::backend::PlaybackBackend;
use alhazen_core::audio::AudioOutputConfig;

impl PlayerService {
    pub fn attach_alhazen_backend(
        &mut self,
        true_underlay: bool,
    ) -> Result<AlhazenFrameSource, PlayerError> {
        self.attach_alhazen_with_audio(true_underlay, AudioOutputConfig::Default)
    }

    /// Headless backend with audio output disabled (for CI and offline integration gates).
    pub fn attach_headless_alhazen_backend(&mut self) -> Result<AlhazenFrameSource, PlayerError> {
        self.attach_alhazen_with_audio(false, AudioOutputConfig::Disabled)
    }

    /// Backend backed by an explicit `alhazen-core` audio output (e.g. `NullOutput` for PCM gates).
    pub fn attach_alhazen_with_audio(
        &mut self,
        true_underlay: bool,
        audio_output: AudioOutputConfig,
    ) -> Result<AlhazenFrameSource, PlayerError> {
        if self.shutdown {
            tracing::info!("skip alhazen init; app is shutting down");
            return Err(PlayerError::invalid_state("attach", self.snapshot.status));
        }
        let (backend, frame_source) = AlhazenBackend::with_audio_output(audio_output);
        self.track_presented_frames(None);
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
}
