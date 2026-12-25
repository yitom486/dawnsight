//! Per-media text tracks. A separate demuxer keeps extraction off the playback cursor.
use super::{subtitle_error, FileRevision, PlayerError, SubtitleTrack};
use alhazen_core::{
    demux::{probe, ContainerFormat, Demuxer, MatroskaDemuxer, Mp4Demuxer},
    source::FileSource,
    subtitle::{extract_track, SubtitleTrackInfo},
};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(super) struct EmbeddedTracks {
    file: FileRevision,
    tracks: Mutex<HashMap<i64, Arc<SubtitleTrack>>>,
}

pub(super) fn unsupported() -> PlayerError {
    PlayerError::new(
        crate::PlayerErrorCode::UnsupportedMedia,
        "无法使用所选内嵌字幕，请选择其他文本字幕",
        None,
    )
}

impl EmbeddedTracks {
    pub(super) fn new(file: FileRevision) -> Self {
        Self {
            file,
            tracks: Mutex::default(),
        }
    }

    fn check_file(&self) -> Result<(), PlayerError> {
        if FileRevision::read(&self.file.canonical).map_err(subtitle_error)? != self.file {
            return Err(subtitle_error("media changed during subtitle selection"));
        }
        Ok(())
    }

    pub(super) fn get(&self, index: i64) -> Result<Arc<SubtitleTrack>, PlayerError> {
        self.check_file()?;
        let lock = || {
            self.tracks
                .lock()
                .map_err(|_| PlayerError::internal(Some("subtitle cache poisoned")))
        };
        if let Some(track) = lock()?.get(&index).cloned() {
            return Ok(track);
        }

        let mut source = FileSource::open(&self.file.canonical).map_err(subtitle_error)?;
        let mut demuxer: Box<dyn Demuxer> = match probe(&mut source).map_err(subtitle_error)? {
            Some(ContainerFormat::Matroska) => {
                Box::new(MatroskaDemuxer::open(Box::new(source)).map_err(subtitle_error)?)
            }
            Some(ContainerFormat::Mp4) => {
                Box::new(Mp4Demuxer::open(Box::new(source)).map_err(subtitle_error)?)
            }
            _ => return Err(unsupported()),
        };
        // The desktop selects an ordinal among ALL streams, including audio and video.
        // Only the demuxer's own id may be used to match packets.
        let streams = demuxer.streams();
        let info = usize::try_from(index)
            .ok()
            .and_then(|i| streams.get(i))
            .and_then(SubtitleTrackInfo::from_stream)
            .filter(|info| info.is_text())
            .ok_or_else(unsupported)?;
        if streams.iter().filter(|s| s.id == info.id).count() != 1 {
            return Err(unsupported());
        }
        let track = extract_track(demuxer.as_mut(), info.id)
            .map_err(subtitle_error)?
            .ok_or_else(unsupported)?
            .track;
        if track.cues().is_empty() {
            return Err(subtitle_error("no usable embedded cues"));
        }
        self.check_file()?;
        Ok(lock()?
            .entry(index)
            .or_insert_with(|| Arc::new(track))
            .clone())
    }
}
