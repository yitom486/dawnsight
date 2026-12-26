//! The origin remains the public session owner until a deliberate takeover.
//! Replacing mpv's input must never dispatch an ordinary FileLoaded event.
use super::*;
pub use crate::backend::Subtitle;
use crate::backend::Tracks;
use dawnsight_core::media_source::FileRevision;

pub enum EpisodeAnchor {
    Question(u64),
    Archive(u64),
}

pub struct EpisodeClip {
    pub file: FileRevision,
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub subtitle: Subtitle,
}

pub(super) struct Journey {
    pub(super) archive_anchor: bool,
    pub(super) origin: FileRevision,
    pub(super) origin_duration: u64,
    tracks: Tracks,
    clips: Vec<EpisodeClip>,
    loading: bool,
}

fn check(file: &FileRevision) -> Result<(), PlayerError> {
    if FileRevision::read(&file.canonical).as_ref().ok() != Some(file) {
        return Err(unavailable());
    }
    Ok(())
}

impl Journey {
    pub(super) fn target(&self, status: &ReplayStatus) -> &FileRevision {
        if status.returning {
            &self.origin
        } else {
            &self.clips[status.index].file
        }
    }

    pub(super) fn load(
        &mut self,
        backend: &dyn crate::backend::PlaybackBackend,
        status: &mut ReplayStatus,
        target: u64,
    ) -> Result<(), PlayerError> {
        let clip = &self.clips[status.index];
        status.episode_label = Some(format!("第{}季 第{}集", clip.season, clip.episode));
        let file = self.target(status);
        check(file)?;
        backend.load_episode(file, target)?;
        self.loading = true;
        Ok(())
    }

    pub(super) fn ready(
        &mut self,
        backend: &dyn crate::backend::PlaybackBackend,
        status: &ReplayStatus,
        target: u64,
    ) -> Result<bool, PlayerError> {
        if !self.loading {
            return Ok(true);
        }
        let file = self.target(status);
        if !backend.episode_ready(file) {
            return Ok(false);
        }
        check(file)?;
        if status.returning {
            backend.restore_tracks(&self.tracks)?;
        } else {
            let clip = &self.clips[status.index];
            if backend.duration_ms()? < clip.end_ms {
                return Err(unavailable());
            }
            backend.select_replay_subtitle(&clip.subtitle)?;
        }
        backend.seek_exact_ms(target)?;
        self.loading = false;
        Ok(false)
    }

    pub(super) fn verify_landing(
        &self,
        backend: &dyn crate::backend::PlaybackBackend,
        status: &ReplayStatus,
    ) -> Result<(), PlayerError> {
        check(self.target(status))?;
        let tracks = backend.replay_tracks()?;
        if status.returning {
            if tracks != self.tracks {
                return Err(unavailable());
            }
        } else if tracks.subtitle.as_ref() != Some(&self.clips[status.index].subtitle)
            || !tracks.visible
        {
            return Err(unavailable());
        }
        Ok(())
    }
}

impl PlayerService {
    pub fn start_episode_replay(
        &mut self,
        ticket: Ticket,
        anchor: EpisodeAnchor,
        clips: Vec<EpisodeClip>,
    ) -> Result<PlayerEvent, PlayerError> {
        if clips.is_empty() || clips.len() > 6 {
            return Err(unavailable());
        }
        let origin = self
            .watch_revision()
            .ok_or_else(unavailable)?
            .as_ref()
            .clone();
        check(&origin)?;
        for clip in &clips {
            if clip.start_ms >= clip.end_ms {
                return Err(unavailable());
            }
            check(&clip.file)?;
        }
        let ranges = clips.iter().map(|c| (c.start_ms, c.end_ms)).collect();
        let tracks = self
            .backend
            .as_ref()
            .ok_or_else(unavailable)?
            .replay_tracks()?;
        let (anchor, archive_anchor) = match anchor {
            EpisodeAnchor::Question(at) => (at, false),
            EpisodeAnchor::Archive(at) => (at, true),
        };
        self.begin_replay(
            ticket,
            anchor,
            ranges,
            Some(Journey {
                archive_anchor,
                origin,
                origin_duration: self.snapshot.duration_ms,
                tracks,
                clips,
                loading: false,
            }),
        )
    }

    pub(crate) fn episode_replaying(&self) -> bool {
        self.queue.as_ref().is_some_and(|q| q.journey.is_some())
    }

    // Explicit "continue here" or a seek transfers session ownership. A late
    // return command can no longer reopen the origin, even at the same time.
    pub(crate) fn adopt_episode(&mut self) -> Result<(), PlayerError> {
        let Some(journey) = self.queue.as_ref().and_then(|q| q.journey.as_ref()) else {
            return Ok(());
        };
        let status = self.snapshot.replay.as_ref().ok_or_else(unavailable)?;
        let file = journey.target(status);
        let backend = self.backend.as_ref().ok_or_else(unavailable)?;
        if !backend.episode_ready(file) {
            return Err(unavailable());
        }
        check(file)?;
        let at = backend.position_ms()?;
        let duration = backend.duration_ms()?;
        if file != &journey.origin {
            let path = file.canonical.to_str().ok_or_else(unavailable)?.to_owned();
            self.snapshot.media_id = Some(MediaSource::Local { path: path.clone() }.media_id());
            self.snapshot.current_file = Some(path);
            self.media_epoch += 1;
            self.active_subtitle = None;
        }
        self.watch.bind(Some(file.clone()));
        self.snapshot.current_time_ms = at;
        self.snapshot.duration_ms = duration;
        Ok(())
    }
}
