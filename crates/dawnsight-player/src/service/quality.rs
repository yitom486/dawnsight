//! Two-phase online quality changes. A resolution is only a candidate until
//! its first picture is ready and the original session still owns playback.
use std::sync::{Arc, Weak};

use super::{MediaSourceKind, PlayerError, PlayerService, PlayerSnapshot, PlayerState};
use crate::backend::{FormatActivation, FormatLoader, NetworkPlaybackOpts};

pub struct FormatSwitch {
    page: String,
    format_id: String,
    request: Weak<()>,
    revision: u64,
    load: FormatLoader,
}

pub struct PreparedFormat {
    format_id: String,
    request: Weak<()>,
    revision: u64,
    activate: FormatActivation,
}

impl FormatSwitch {
    pub fn page_url(&self) -> &str {
        &self.page
    }

    /// Run on a worker with no service or UI lock held.
    pub fn prepare(
        self,
        video_url: &str,
        audio_url: Option<&str>,
        mut network: NetworkPlaybackOpts,
    ) -> Result<PreparedFormat, PlayerError> {
        // Cancel work superseded while the resolver was choosing a format.
        if self.request.strong_count() == 0 {
            return Err(PlayerError::playback(Some("stale quality switch")));
        }
        network.page_url = Some(self.page);
        let activate = (self.load)(video_url, audio_url, network)?;
        Ok(PreparedFormat {
            format_id: self.format_id,
            request: self.request,
            revision: self.revision,
            activate,
        })
    }
}

impl PlayerService {
    pub fn begin_format_switch(
        &mut self,
        format_id: &str,
    ) -> Result<Option<FormatSwitch>, PlayerError> {
        let snap = &self.snapshot;
        if snap.source_kind != Some(MediaSourceKind::Remote)
            || format_id.trim().is_empty()
            || !matches!(snap.status, PlayerState::Paused | PlayerState::Playing)
        {
            return Err(PlayerError::playback(Some("no active online playback")));
        }
        self.format_request = None;
        if snap.playback_format_id.as_deref() == Some(format_id) {
            return Ok(None);
        }
        let page = snap
            .current_file
            .clone()
            .ok_or_else(|| PlayerError::playback(Some("missing page")))?;
        let load = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)?
            .format_loader()?;
        // Only this service keeps the request alive. Two independent sessions
        // may have identical page URLs, format ids and snapshot revisions.
        let owner = Arc::new(());
        let request = Arc::downgrade(&owner);
        self.format_request = Some(owner);
        Ok(Some(FormatSwitch {
            page,
            format_id: format_id.to_owned(),
            request,
            revision: snap.revision,
            load,
        }))
    }

    pub fn finish_format_switch(
        &mut self,
        ready: PreparedFormat,
    ) -> Result<PlayerSnapshot, PlayerError> {
        let snap = &mut self.snapshot;
        if self.shutdown
            || !self
                .format_request
                .as_ref()
                .is_some_and(|owner| ready.request.ptr_eq(&Arc::downgrade(owner)))
            || ready.revision != snap.revision
            || snap.source_kind != Some(MediaSourceKind::Remote)
            || !matches!(snap.status, PlayerState::Paused | PlayerState::Playing)
        {
            return Err(PlayerError::playback(Some("stale quality switch")));
        }
        self.format_request = None;
        let (position, duration) = (ready.activate)(snap.status == PlayerState::Playing)?;
        snap.current_time_ms = position;
        snap.duration_ms = duration;
        snap.playback_format_id = Some(ready.format_id);
        snap.revision += 1;
        self.remote_demux_deadline = None;
        Ok(self.snapshot())
    }
}
