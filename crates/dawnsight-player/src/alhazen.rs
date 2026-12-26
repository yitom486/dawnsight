//! Experimental local playback without a window or audio device.
//! This session never feeds the desktop watch tracker or replay queue.

use crate::{MediaSource, PlayerError, PlayerSnapshot, PlayerState};
use alhazen_core::{
    audio::AudioOutputConfig, subtitle::SubtitleTrack, Error, Player, PlayerConfig,
    PlayerState as EngineState, Source, VideoFrame,
};
use std::time::Duration;

pub struct AlhazenPlayer {
    engine: Player,
    source: MediaSource,
    track: Option<SubtitleTrack>,
}

impl AlhazenPlayer {
    /// Probing a local file is blocking. Call outside the UI thread.
    pub fn open(source: MediaSource, srt: Option<&[u8]>) -> Result<Self, PlayerError> {
        let MediaSource::Local { path } = &source else {
            return Err(PlayerError::unsupported(Some("local video required")));
        };
        source.validate()?;
        let config = PlayerConfig {
            audio_output: AudioOutputConfig::Disabled,
            autoplay: false,
            ..Default::default()
        };
        let engine = Player::open(Source::File(path.into()), config).map_err(|error| {
            let details = error.to_string();
            match error {
                Error::Unsupported(_)
                | Error::UnsupportedContainer
                | Error::UnsupportedCodec { .. } => PlayerError::unsupported(Some(&details)),
                _ => PlayerError::load(Some(&details)),
            }
        })?;
        if !engine.has_video() {
            return Err(PlayerError::unsupported(Some("no video track")));
        }
        Ok(Self {
            engine,
            source,
            track: srt.map(SubtitleTrack::from_srt_bytes),
        })
    }

    pub fn play(&self) {
        self.engine.play();
    }

    pub fn pause(&self) {
        self.engine.pause();
    }

    pub fn seek(&self, position_ms: u64) -> Result<(), PlayerError> {
        if !self.engine.is_seekable() {
            return Err(PlayerError::playback(Some("not seekable")));
        }
        let target = Duration::from_millis(position_ms);
        self.engine
            .seek(self.engine.duration().map_or(target, |end| target.min(end)));
        Ok(())
    }

    pub fn set_rate(&self, rate: f64) -> Result<(), PlayerError> {
        if !(0.25..=4.0).contains(&rate) {
            return Err(PlayerError::playback(Some("invalid playback rate")));
        }
        self.engine.set_speed(rate);
        Ok(())
    }

    /// Keep native frames on the Rust side. Polling also drains the frame queue.
    pub fn current_frame(&self) -> Option<VideoFrame> {
        self.engine.current_frame()
    }

    /// Use one clock reading for both the Dawnsight snapshot and every overlapping cue.
    /// Subtitle strings are untrusted plain text.
    pub fn sample(&self) -> (PlayerSnapshot, impl Iterator<Item = &str>) {
        let position = self.engine.position();
        let mut snapshot = PlayerSnapshot {
            current_file: Some(self.source.playback_target().to_owned()),
            media_id: Some(self.source.media_id()),
            source_kind: Some(self.source.kind()),
            current_time_ms: position.as_millis() as u64,
            duration_ms: self.engine.duration().unwrap_or_default().as_millis() as u64,
            rate: self.engine.speed(),
            volume: 0.0,
            ..PlayerSnapshot::idle()
        };
        snapshot.status = match self.engine.state() {
            EngineState::Loading | EngineState::Buffering => PlayerState::Loading,
            EngineState::Playing => PlayerState::Playing,
            EngineState::Paused => PlayerState::Paused,
            EngineState::Ended => PlayerState::Ended,
            EngineState::Error(error) => {
                snapshot.error = Some(PlayerError::playback(Some(&error.to_string())));
                PlayerState::Error
            }
        };
        let cues = self
            .track
            .iter()
            .flat_map(move |t| t.active_at(position))
            .map(|cue| cue.text.as_str());
        (snapshot, cues)
    }
}
