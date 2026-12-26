//! Per-media text tracks. A separate demuxer keeps extraction off the playback cursor.
use super::{subtitle_error, FileRevision, PlayerError, SubtitleTrack};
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

        let ordinal = usize::try_from(index).map_err(|_| unsupported())?;
        let track = dawnsight_media::alhazen_probe::embedded_text(&self.file.canonical, ordinal)
            .map_err(subtitle_error)?
            .ok_or_else(unsupported)?;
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
