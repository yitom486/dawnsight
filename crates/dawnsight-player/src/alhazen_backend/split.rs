//! A pair of direct HTTP resources, not a DASH manifest. Both tracks enter
//! Alhazen's normal packet pipeline and share its audio clock and seek generation.
use super::network::{probe, Direct};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use alhazen_core::{
    audio::AudioOutputConfig,
    backend::Registry,
    demux::{Demuxer, Packet, StreamInfo, StreamKind},
    Error, Player, PlayerConfig,
};

use crate::{PlayerError, PlayerErrorCode};

const VIDEO: u32 = 1;
const AUDIO: u32 = 2;

pub(super) fn open(
    video: Direct,
    audio: Direct,
    registry: &Arc<Registry>,
    config: PlayerConfig,
) -> Result<Player, PlayerError> {
    let (video, audio) = open_tracks(video, audio, registry)?;
    let seekable = video.seekable && audio.seekable;
    let demuxer = Pair::new(video, audio);
    let require_audio = !matches!(config.audio_output, AudioOutputConfig::Disabled);
    let player =
        Player::open_with_demuxer(Box::new(demuxer), seekable, config).map_err(map_error)?;
    // Alhazen can open a video even if creating its audio decoder or device failed.
    if require_audio && !player.has_audio() {
        return Err(PlayerError::new(
            PlayerErrorCode::PlaybackError,
            "无法播放在线音轨，请检查音频输出或切换清晰度",
            None,
        ));
    }
    Ok(player)
}

// Network errors can contain signed request targets. Never copy them to IPC or logs.
fn map_error(error: Error) -> PlayerError {
    match error {
        Error::Unsupported(_) | Error::UnsupportedContainer | Error::UnsupportedCodec { .. } => {
            PlayerError::unsupported(Some("unsupported split stream"))
        }
        _ => PlayerError::load(Some("split stream unavailable")),
    }
}

fn open_tracks(
    video: Direct,
    audio: Direct,
    registry: &Arc<Registry>,
) -> Result<(Track, Track), PlayerError> {
    let deadline = Instant::now() + crate::service::REMOTE_DEMUX_TIMEOUT;
    let (send, recv) = mpsc::channel();
    for (source, kind) in [(video, StreamKind::Video), (audio, StreamKind::Audio)] {
        let registry = registry.clone();
        probe::launch(send.clone(), move || {
            Track::open(source, kind, &registry).map_err(map_error)
        })?;
    }
    drop(send);
    let first = probe::receive(&recv, deadline)?;
    let second = probe::receive(&recv, deadline)?;
    if first.info.kind == StreamKind::Video {
        Ok((first, second))
    } else {
        Ok((second, first))
    }
}

struct Track {
    input: Box<dyn Demuxer>,
    info: StreamInfo,
    seekable: bool,
    pending: Option<Packet>,
    ended: bool,
}

impl Track {
    fn open(source: Direct, kind: StreamKind, registry: &Registry) -> alhazen_core::Result<Self> {
        let (input, seekable) = source.demuxer(registry)?;
        let info = input
            .streams()
            .iter()
            .find(|s| s.kind == kind && registry.can_decode(s))
            .cloned()
            .ok_or(Error::Unsupported("missing or undecodable split track"))?;
        let mut track = Self {
            input,
            info,
            seekable,
            pending: None,
            ended: false,
        };
        if track.peek()?.is_none() {
            return Err(Error::Unsupported("empty split track"));
        }
        Ok(track)
    }

    // Keep one packet per resource. Never reorder frames within a video stream
    // (decode order may differ from presentation order for B-frames).
    fn peek(&mut self) -> alhazen_core::Result<Option<Duration>> {
        while self.pending.is_none() && !self.ended {
            match self.input.next_packet()? {
                None => self.ended = true,
                Some(packet) if packet.stream == self.info.id => self.pending = Some(packet),
                Some(_) => continue,
            }
        }
        Ok(self.pending.as_ref().map(|p| p.pts))
    }

    fn take(&mut self, stream: u32) -> Option<Packet> {
        let mut packet = self.pending.take()?;
        packet.stream = stream;
        Some(packet)
    }

    fn seek(&mut self, target: Duration) -> alhazen_core::Result<Duration> {
        self.pending = None;
        self.ended = false;
        self.input.seek(target)
    }
}

struct Pair {
    video: Track,
    audio: Track,
    streams: [StreamInfo; 2],
}

impl Pair {
    fn new(video: Track, audio: Track) -> Self {
        // Separate files frequently both use track 1. Header and packet IDs must match.
        let mut streams = [video.info.clone(), audio.info.clone()];
        streams[0].id = VIDEO;
        streams[1].id = AUDIO;
        Self {
            video,
            audio,
            streams,
        }
    }
}

impl Demuxer for Pair {
    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn next_packet(&mut self) -> alhazen_core::Result<Option<Packet>> {
        let video = self.video.peek()?;
        let audio = self.audio.peek()?;
        Ok(match (video, audio) {
            (None, None) => None,
            (Some(v), Some(a)) if a <= v => self.audio.take(AUDIO),
            (Some(_), _) => self.video.take(VIDEO),
            (None, Some(_)) => self.audio.take(AUDIO),
        })
    }

    fn seek(&mut self, target: Duration) -> alhazen_core::Result<Duration> {
        // Alhazen has already subtracted audio pre-roll and will discard samples
        // before the requested time. A failed seek on either leg stops the pipeline.
        let keyframe = self.video.seek(target)?;
        self.audio.seek(target)?;
        Ok(keyframe)
    }

    fn video_seek_floor(&self, stream: u32, target: Duration) -> Option<Duration> {
        if stream != VIDEO {
            return None;
        }
        self.video
            .input
            .video_seek_floor(self.video.info.id, target)
    }
}

#[cfg(test)]
mod tests;
