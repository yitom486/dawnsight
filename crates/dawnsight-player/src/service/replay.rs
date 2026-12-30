//! A queue is owned by one loaded media instance. All backend operations and
//! observations are serialized by the same PlayerService as ordinary playback.
mod episode;
#[cfg(test)]
mod native_episode;
use super::*;
use crate::{model::ReplayStatus, MediaSource, PlayerErrorCode};
pub use episode::{EpisodeAnchor, EpisodeClip, Subtitle};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplayAction {
    Return,
    Question,
    Continue,
    TakeOver,
}

pub struct Ticket {
    revision: u64,
    at: u64,
    paused: bool,
    rate: f64,
}

pub(super) struct Queue {
    ticket: Ticket,
    anchor: u64,
    ranges: Vec<(u64, u64)>,
    journey: Option<episode::Journey>,
    pending: Option<(u64, Instant)>,
    interrupted: bool,
    last_position_event: Instant,
}

/// Old EOF and position samples can survive submission of an exact seek.
/// Never advance on a clock tick alone, even if the old position is past end.
fn landed(target: u64, waiting: bool, position: Option<u64>) -> Option<u64> {
    position.filter(|at| !waiting && at.abs_diff(target) <= 100)
}

fn unavailable() -> PlayerError {
    PlayerError::new(
        PlayerErrorCode::InvalidState,
        "当前播放已变化，请重新选择原片",
        None,
    )
}

impl PlayerService {
    pub fn local_media(&self) -> Option<(u64, MediaSource)> {
        if self.shutdown
            || self.snapshot.source_kind != Some(MediaSourceKind::Local)
            || !matches!(
                self.snapshot.status,
                PlayerState::Playing | PlayerState::Paused
            )
        {
            return None;
        }
        Some((
            self.media_epoch,
            MediaSource::Local {
                path: self.snapshot.current_file.clone()?,
            },
        ))
    }

    pub(super) fn change_media(&mut self) {
        self.subtitle_request = std::sync::Arc::new(());
        self.watch.bind(None);
        self.media_epoch += 1;
        self.snapshot.subtitle_delay_ms = 0;
        self.take_over();
    }

    pub(super) fn take_over(&mut self) -> bool {
        self.format_request = None;
        self.set_seek_preview(self.snapshot.revision, false);
        self.snapshot.revision += 1;
        self.snapshot.replay = None;
        self.queue.take().is_some()
    }

    pub(super) fn holding_seek(&self) -> bool {
        self.queue.as_ref().is_some_and(|q| q.pending.is_some())
    }

    pub fn native_seek_takeover(&mut self) -> Option<PlayerEvent> {
        if !self.surface_fullscreen {
            return None;
        }
        self.watch.clear_visual();
        self.watch.interrupt();
        if let Some(id) = self.snapshot.replay.as_ref().map(|s| s.id) {
            return self.control_replay(id, ReplayAction::TakeOver).ok();
        }
        self.snapshot.revision += 1;
        None
    }

    pub fn replay_ticket(&self, epoch: u64) -> Result<(Ticket, MediaSource), PlayerError> {
        let (current, source) = self.local_media().ok_or_else(unavailable)?;
        let backend = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)?;
        if current != epoch || self.queue.is_some() || backend.waiting()? {
            return Err(unavailable());
        }
        Ok((
            Ticket {
                revision: self.snapshot.revision,
                at: backend.position_ms()?,
                paused: backend.paused()?,
                rate: backend.playback_rate()?,
            },
            source,
        ))
    }

    pub fn start_replay(
        &mut self,
        ticket: Ticket,
        anchor: u64,
        ranges: Vec<(u64, u64)>,
    ) -> Result<PlayerEvent, PlayerError> {
        if ranges.iter().any(|&(_, end)| end > anchor) {
            return Err(unavailable());
        }
        self.begin_replay(ticket, anchor, ranges, None)
    }

    /// Rewatch may reach later dialogue only within a single recorded span.
    /// Never replace the question point with a later evidence boundary.
    pub fn start_verified_rewatch(
        &mut self,
        ticket: Ticket,
        anchor: u64,
        ranges: Vec<(u64, u64)>,
        watched: &[(u64, u64)],
    ) -> Result<PlayerEvent, PlayerError> {
        if !ranges
            .iter()
            .all(|&(start, end)| watched.iter().any(|&(a, b)| a <= start && end <= b))
        {
            return Err(unavailable());
        }
        self.begin_replay(ticket, anchor, ranges, None)
    }

    fn begin_replay(
        &mut self,
        ticket: Ticket,
        anchor: u64,
        ranges: Vec<(u64, u64)>,
        journey: Option<episode::Journey>,
    ) -> Result<PlayerEvent, PlayerError> {
        if ticket.revision != self.snapshot.revision
            || self.local_media().is_none()
            || self.queue.is_some()
            || ranges.is_empty()
            || anchor > self.snapshot.duration_ms
            || ranges.iter().any(|&(start, end)| {
                start >= end || (journey.is_none() && end > self.snapshot.duration_ms)
            })
        {
            return Err(unavailable());
        }
        if journey.is_some() {
            // Even a completed trip replaces the original media instance and its cache.
            self.subtitle_request = std::sync::Arc::new(());
        }
        self.watch.clear_visual();
        let target = ranges[0].0;
        self.snapshot.revision += 1;
        self.snapshot.replay = Some(ReplayStatus {
            id: self.snapshot.revision,
            index: 0,
            count: ranges.len(),
            return_ms: ticket.at,
            restore_failed: false,
            returning: false,
            archive_anchor: journey.as_ref().is_some_and(|j| j.archive_anchor),
            episode_label: None,
            episode_position_ms: None,
            episode_duration_ms: None,
        });
        self.queue = Some(Queue {
            ticket,
            anchor,
            ranges,
            journey,
            pending: None,
            interrupted: false,
            last_position_event: Instant::now(),
        });
        self.snapshot.status = PlayerState::Playing;
        if self.locate(target).is_err() {
            return Ok(self.restore(false, true));
        }
        Ok(self.replay_event(None))
    }

    pub fn control_replay(
        &mut self,
        id: u64,
        action: ReplayAction,
    ) -> Result<PlayerEvent, PlayerError> {
        if self.snapshot.replay.as_ref().is_none_or(|s| s.id != id) {
            return Err(unavailable());
        }
        match action {
            ReplayAction::Return | ReplayAction::Question => {
                Ok(self.restore(matches!(action, ReplayAction::Question), false))
            }
            ReplayAction::Continue | ReplayAction::TakeOver => {
                self.adopt_episode()?;
                let backend = self
                    .backend
                    .as_ref()
                    .ok_or_else(PlayerError::backend_missing)?;
                if matches!(action, ReplayAction::Continue)
                    || self.snapshot.status == PlayerState::Playing
                {
                    backend.play()?;
                    self.snapshot.status = PlayerState::Playing;
                }
                self.take_over();
                Ok(self.replay_event(None))
            }
        }
    }

    fn locate(&mut self, target: u64) -> Result<(), PlayerError> {
        self.watch.interrupt();
        let backend = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)?;
        backend.pause()?;
        let queue = self.queue.as_mut().ok_or_else(unavailable)?;
        if let Some(journey) = &mut queue.journey {
            journey.load(
                backend,
                self.snapshot.replay.as_mut().ok_or_else(unavailable)?,
                target,
            )?;
        } else {
            backend.seek_exact_ms(target)?;
        }
        queue.pending = Some((target, Instant::now()));
        Ok(())
    }

    fn restore(&mut self, question: bool, interrupted: bool) -> PlayerEvent {
        let Some(queue) = self.queue.as_mut() else {
            return self.replay_event(None);
        };
        let target = if question {
            queue.anchor
        } else {
            queue.ticket.at
        };
        queue.interrupted = interrupted;
        if let Some(status) = self.snapshot.replay.as_mut() {
            status.returning = true;
            status.restore_failed = false;
        }
        if self.locate(target).is_err() {
            return self.failed_restore();
        }
        self.replay_event(None)
    }

    fn failed_restore(&mut self) -> PlayerEvent {
        if let Some(backend) = self.backend.as_ref() {
            let _ = backend.pause();
        }
        self.snapshot.status = PlayerState::Paused;
        if let Some(status) = self.snapshot.replay.as_mut() {
            status.restore_failed = true;
            status.returning = false;
        }
        self.replay_event(Some("未能返回正片，请重试或从这里继续"))
    }

    pub(super) fn replay_event(&mut self, message: Option<&str>) -> PlayerEvent {
        self.snapshot.revision += 1;
        PlayerEvent::ReplayChanged {
            snapshot: Box::new(self.snapshot()),
            message: message.map(str::to_owned),
        }
    }

    // The active conversation, notes and session keep the origin timeline.
    // Only playback controls consume the temporary episode clock.
    pub(super) fn project_replay(&self, snapshot: &mut PlayerSnapshot) {
        let Some(queue) = &self.queue else { return };
        let Some(journey) = &queue.journey else {
            return;
        };
        let Some(status) = &mut snapshot.replay else {
            return;
        };
        if queue.pending.is_none() && !status.restore_failed {
            status.episode_position_ms = Some(snapshot.current_time_ms);
            status.episode_duration_ms = Some(snapshot.duration_ms);
        }
        snapshot.current_time_ms = queue.ticket.at;
        snapshot.duration_ms = journey.origin_duration;
    }

    pub(super) fn replay_origin(&self) -> Option<&dawnsight_core::media_source::FileRevision> {
        self.queue.as_ref()?.journey.as_ref().map(|j| &j.origin)
    }

    pub fn replaying(&self) -> bool {
        self.queue.is_some()
    }

    pub(super) fn poll_replay(&mut self) -> Vec<PlayerEvent> {
        match self.advance_replay() {
            Ok(event) => event.into_iter().collect(),
            Err(error) => {
                tracing::warn!(%error,"replay positioning failed");
                if self.snapshot.replay.as_ref().is_some_and(|s| s.returning) {
                    vec![self.failed_restore()]
                } else {
                    vec![self.restore(false, true)]
                }
            }
        }
    }

    fn advance_replay(&mut self) -> Result<Option<PlayerEvent>, PlayerError> {
        let backend = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)?;
        let queue = self.queue.as_mut().ok_or_else(unavailable)?;
        let status = self.snapshot.replay.as_mut().ok_or_else(unavailable)?;
        if status.restore_failed {
            return Ok(None);
        }
        if backend.drain_diagnostic_events() {
            self.watch.interrupt();
        }
        // A seek command only acknowledges submission. Ignore old positions/EOF
        // until the backend actually lands, allowing for a frame's rounding.
        if let Some((target, since)) = queue.pending {
            if since.elapsed() > Duration::from_secs(5) {
                return Err(unavailable());
            }
            if let Some(journey) = &mut queue.journey {
                if !journey.ready(backend, status, target)? {
                    return Ok(None);
                }
            }
            let Some(at) = landed(target, backend.waiting()?, backend.position_ms().ok()) else {
                return Ok(None);
            };
            if let Some(journey) = &queue.journey {
                journey.verify_landing(backend, status)?;
                self.snapshot.duration_ms = backend.duration_ms()?;
                self.watch.bind(Some(journey.target(status).clone()));
            }
            self.snapshot.current_time_ms = at;
            queue.pending = None;
            if status.returning {
                backend.set_rate(queue.ticket.rate)?;
                self.snapshot.rate = queue.ticket.rate;
                self.snapshot.status = if queue.ticket.paused {
                    backend.pause()?;
                    PlayerState::Paused
                } else {
                    backend.play()?;
                    PlayerState::Playing
                };
                let interrupted = queue.interrupted;
                self.take_over();
                return Ok(Some(
                    self.replay_event(interrupted.then_some("回看定位失败，已返回正片")),
                ));
            }
            if self.snapshot.status == PlayerState::Playing {
                backend.play()?;
            }
            return Ok(Some(self.replay_event(None)));
        }
        if backend.waiting()? {
            self.watch.interrupt();
            return Ok(None);
        }
        let eof = backend.eof_reached()?;
        // The native fullscreen OSC can toggle pause without a WebView command.
        if !eof {
            let paused = backend.paused()?;
            if paused != (self.snapshot.status == PlayerState::Paused) {
                self.watch.interrupt();
                self.snapshot.status = if paused {
                    PlayerState::Paused
                } else {
                    PlayerState::Playing
                };
                return Ok(Some(self.replay_event(None)));
            }
        }
        if self.snapshot.status != PlayerState::Playing {
            return Ok(None);
        }
        if !eof {
            let at = backend.position_ms()?;
            let (start, end) = queue.ranges[status.index];
            if (start..end).contains(&at) {
                self.watch
                    .observe(Instant::now(), at, self.snapshot.rate, true);
            } else {
                self.watch.interrupt();
            }
            if at < end {
                if at == self.snapshot.current_time_ms {
                    return Ok(None);
                }
                self.snapshot.current_time_ms = at;
                if queue.last_position_event.elapsed() < Duration::from_millis(150) {
                    return Ok(None);
                }
                queue.last_position_event = Instant::now();
                return Ok(Some(self.replay_event(None)));
            }
        }
        if status.index + 1 == queue.ranges.len() {
            return Ok(Some(self.restore(false, false)));
        }
        status.index += 1;
        let target = queue.ranges[status.index].0;
        self.locate(target)?;
        Ok(Some(self.replay_event(None)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;

    #[test]
    fn wait_for_current_seek_even_when_old_sample_is_past_end() {
        assert_eq!(landed(1000, true, Some(1000)), None);
        assert_eq!(landed(1000, false, Some(12000)), None);
        assert_eq!(landed(1000, false, None), None);
        assert_eq!(landed(1000, false, Some(1040)), Some(1040));
    }

    #[test]
    fn invalid_or_superseded_tickets_do_not_create_queues() {
        let mut player = PlayerService::new();
        player.snapshot.status = PlayerState::Paused;
        player.snapshot.duration_ms = 10000;
        player.snapshot.source_kind = Some(MediaSourceKind::Local);
        player.snapshot.current_file = Some("/test.mp4".into());
        for (revision, end) in [(0, 6001), (0, 1000), (1, 5000)] {
            let ticket = Ticket {
                revision,
                at: 9000,
                paused: true,
                rate: 1.0,
            };
            assert!(player
                .start_replay(ticket, 6000, vec![(1000, end)])
                .is_err());
            assert!(!player.replaying());
            assert_eq!(player.snapshot.status, PlayerState::Paused);
        }
    }

    pub(super) fn until(player: &mut PlayerService, done: impl Fn(&PlayerService) -> bool) {
        let start = Instant::now();
        loop {
            let events = player.poll_tick();
            assert!(!events.iter().any(|e| matches!(e, PlayerEvent::Ended)));
            if done(player) {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(7),
                "{:?}",
                player.snapshot
            );
            sleep(Duration::from_millis(15));
        }
    }

    pub(super) fn ticket(player: &PlayerService) -> Ticket {
        player.replay_ticket(player.media_epoch).unwrap().0
    }

    #[test]
    fn history_requires_normal_playback_and_expires_on_drag_replay_and_close() {
        let mut p = PlayerService::new();
        let source = p.attach_headless_alhazen_backend().unwrap();
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dual-audio.mkv");
        p.open(path.to_string_lossy().into_owned()).unwrap();
        until(&mut p, |p| {
            let _ = source.current_frame();
            p.get_position() > 150 && p.get_duration() >= 4000
        });
        assert!(source.visual_epoch().is_none());
        p.track_presented_frames(Some(source.clone()));
        until(&mut p, |p| p.visual_epoch().is_some());
        let epoch = p.visual_epoch().unwrap();
        p.pause().unwrap();
        assert!(epoch.matches(&p.visual_epoch().unwrap()));
        let rev = p.snapshot().revision;
        p.set_seek_preview(rev, true);
        assert!(source.visual_epoch().is_none());
        p.set_seek_preview(rev, false);
        p.play().unwrap();
        until(&mut p, |p| p.visual_epoch().is_some());
        assert!(!epoch.matches(&p.visual_epoch().unwrap()));
        p.start_replay(ticket(&p), 2600, vec![(500, 2000)]).unwrap();
        assert!(source.visual_epoch().is_none());
        p.shutdown();
        assert!(source.visual_epoch().is_none());
        assert!(p.visual_epoch().is_none());
    }

    #[test]
    #[ignore = "requires a local video >=4s via DAWNSIGHT_REPLAY_FIXTURE"]
    fn native_replay() {
        let path = std::env::var("DAWNSIGHT_REPLAY_FIXTURE").unwrap();
        let mut p = PlayerService::new();
        let frames = p.attach_headless_alhazen_backend().unwrap();
        p.open(path.clone()).unwrap();
        until(&mut p, |p| {
            let _ = frames.current_frame();
            p.get_position() > 250 && p.get_duration() >= 4000
        });
        p.pause().unwrap();
        let normal = p.take_played_spans();
        assert!(normal.iter().any(|s| !s.replay && s.end_ms > s.start_ms));
        p.set_rate(1.5).unwrap();
        p.backend.as_ref().unwrap().seek_exact_ms(3200).unwrap();
        until(&mut p, |p| {
            p.get_position().abs_diff(3200) < 90 && p.replay_ticket(p.media_epoch).is_ok()
        });
        let original = ticket(&p);
        let at = original.at;
        p.start_replay(original, 2600, vec![(1750, 2200), (400, 850)])
            .unwrap();
        let old = p.snapshot.replay.as_ref().unwrap().id;
        until(&mut p, |p| {
            p.get_position() < 2150 && p.get_position() >= 1750
        });
        p.pause().unwrap();
        sleep(Duration::from_millis(600));
        p.poll_tick();
        assert_eq!(p.snapshot.replay.as_ref().unwrap().index, 0);
        p.set_rate(2.0).unwrap();
        p.play().unwrap();
        until(&mut p, |p| {
            p.get_position() < 850 && p.snapshot.replay.as_ref().is_some_and(|r| r.index == 1)
        });
        until(&mut p, |p| !p.replaying());
        assert_eq!(p.get_state(), PlayerState::Paused);
        assert_eq!(p.snapshot.rate, 1.5);
        let replay = p.take_played_spans();
        assert!(!replay.is_empty());
        assert!(replay.iter().all(|s| s.replay
            && ((s.start_ms >= 1750 && s.end_ms <= 2200)
                || (s.start_ms >= 400 && s.end_ms <= 850))));
        assert!(p.get_position().abs_diff(at) < 100);
        p.play().unwrap();
        // Resuming a paused return seek may still be buffering. Exercise the
        // same readiness gate as the first ticket before starting a new queue.
        until(&mut p, |p| p.replay_ticket(p.media_epoch).is_ok());
        p.start_replay(ticket(&p), 2600, vec![(200, 2200)]).unwrap();
        assert!(p.control_replay(old, ReplayAction::Return).is_err());
        let id = p.snapshot.replay.as_ref().unwrap().id;
        until(&mut p, |p| p.get_position() < 1000);
        p.control_replay(id, ReplayAction::Return).unwrap();
        until(&mut p, |p| !p.replaying());
        assert!(p.get_position().abs_diff(at) < 150);
        assert_eq!(p.get_state(), PlayerState::Playing);
        p.pause().unwrap();
        p.start_replay(ticket(&p), 2600, vec![(300, 1800)]).unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        p.control_replay(id, ReplayAction::Question).unwrap();
        until(&mut p, |p| !p.replaying());
        assert!(p.get_position().abs_diff(2600) < 100);
        assert!(p
            .start_verified_rewatch(
                ticket(&p),
                1300,
                vec![(1750, 2200)],
                &[(1700, 1900), (1901, 2300)]
            )
            .is_err());
        p.start_verified_rewatch(ticket(&p), 1300, vec![(1750, 2200)], &[(1700, 2300)])
            .unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        p.control_replay(id, ReplayAction::Question).unwrap();
        until(&mut p, |p| !p.replaying());
        assert!(p.get_position().abs_diff(1300) < 100);
        p.backend.as_ref().unwrap().seek_exact_ms(2600).unwrap();
        until(&mut p, |p| {
            p.get_position().abs_diff(2600) < 90 && p.replay_ticket(p.media_epoch).is_ok()
        });
        // A seek timeout falls back to the click point. If that seek also
        // times out the retry is explicit and the original ticket stays live.
        p.start_replay(ticket(&p), 2600, vec![(400, 1700)]).unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        let expired = Instant::now() - Duration::from_secs(6);
        p.queue.as_mut().unwrap().pending = Some((400, expired));
        p.poll_tick();
        assert!(p.snapshot.replay.as_ref().unwrap().returning);
        p.queue.as_mut().unwrap().pending = Some((2600, expired));
        p.poll_tick();
        assert!(p.snapshot.replay.as_ref().unwrap().restore_failed);
        p.control_replay(id, ReplayAction::Return).unwrap();
        until(&mut p, |p| !p.replaying());
        assert!(p.get_position().abs_diff(2600) < 100);

        let end = p.get_duration();
        p.start_replay(ticket(&p), end, vec![(end - 500, end)])
            .unwrap();
        until(&mut p, |p| p.get_position() >= end - 550);
        until(&mut p, |p| !p.replaying());
        assert_eq!(p.get_state(), PlayerState::Paused);
        assert!(p.get_position().abs_diff(2600) < 100);

        p.start_replay(ticket(&p), 2600, vec![(400, 1700)]).unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        until(&mut p, |p| p.get_position() < 1000);
        p.control_replay(id, ReplayAction::Continue).unwrap();
        assert!(!p.replaying());
        assert_eq!(p.get_state(), PlayerState::Playing);
        assert!(p.get_position() < 1000);
        p.pause().unwrap();
        let stale = ticket(&p);
        p.start_replay(ticket(&p), 2600, vec![(400, 1700)]).unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        until(&mut p, |p| p.get_position() < 1200);
        p.seek(1200).unwrap();
        assert!(p.control_replay(id, ReplayAction::Return).is_err());
        assert!(p.start_replay(stale, 2600, vec![(400, 1700)]).is_err());
        until(&mut p, |p| p.replay_ticket(p.media_epoch).is_ok());
        let epoch = p.media_epoch;
        p.start_replay(ticket(&p), 2600, vec![(400, 1700)]).unwrap();
        let id = p.snapshot.replay.as_ref().unwrap().id;
        p.open(std::env::var("DAWNSIGHT_REPLAY_OTHER").unwrap_or(path))
            .unwrap();
        assert!(p.control_replay(id, ReplayAction::Return).is_err());
        assert!(p.replay_ticket(epoch).is_err());
        assert!(!p.replaying());
        if std::env::var_os("DAWNSIGHT_REPLAY_EPISODES").is_some() {
            super::native_episode::exercise(&mut p);
        }
        p.shutdown();
    }
}
