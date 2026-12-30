//! Per-media text tracks. A separate demuxer keeps extraction off the playback cursor.
use super::{subtitle_error, DisplaySubtitle, FileRevision, PlayerError};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub(super) struct EmbeddedTracks {
    pub(super) file: FileRevision,
    tracks: Mutex<HashMap<i64, Arc<DisplaySubtitle>>>,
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

    pub(super) fn get(
        &self,
        index: i64,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Arc<DisplaySubtitle>, PlayerError> {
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
        let track = dawnsight_media::alhazen_probe::display_subtitle_cancellable(
            &self.file.canonical,
            ordinal,
            cancelled,
        )
        .map_err(subtitle_error)?
        .ok_or_else(unsupported)?;
        if !super::usable(&track) {
            return Err(subtitle_error("no usable embedded cues"));
        }
        self.check_file()?;
        let mut cache = lock()?;
        if cancelled() {
            return Err(PlayerError::new(
                crate::PlayerErrorCode::InvalidState,
                "播放内容或字幕选择已更改",
                None,
            ));
        }
        if cache.len() >= 4 && !cache.contains_key(&index) {
            if let Some(victim) = cache.keys().copied().next() {
                cache.remove(&victim);
            }
        }
        Ok(cache
            .entry(index)
            .or_insert_with(|| Arc::new(track))
            .clone())
    }
}
