//! Observations come from playback, never a requested seek or saved resume point.
use dawnsight_core::media_source::FileRevision;
use std::{sync::Arc, time::Instant};

use super::PlayerService;

#[derive(Debug, Clone)]
pub struct PlayedSpan {
    pub media: Arc<FileRevision>,
    pub replay: bool,
    pub start_ms: u64,
    pub end_ms: u64,
}

struct Sample {
    at: Instant,
    position: u64,
    rate: f64,
    replay: bool,
}

#[derive(Default)]
pub(super) struct Tracker {
    media: Option<Arc<FileRevision>>,
    frames: Option<crate::AlhazenFrameSource>,
    last: Option<Sample>,
    pub(super) preview: bool,
    pending: Vec<PlayedSpan>,
}

impl Tracker {
    pub(super) fn bind(&mut self, revision: Option<FileRevision>) {
        self.clear_visual();
        self.preview = false;
        self.media = revision.map(Arc::new);
        self.interrupt();
    }

    pub(super) fn clear_visual(&self) {
        if let Some(frames) = &self.frames {
            frames.track_visual(false);
        }
    }

    pub(super) fn interrupt(&mut self) {
        self.last = None;
    }

    pub(super) fn active(&self) -> bool {
        self.media.is_some() && !self.preview
    }

    pub(super) fn observe(&mut self, now: Instant, position: u64, rate: f64, replay: bool) {
        let Some(media) = &self.media else { return };
        let Some(prev) = self.last.replace(Sample {
            at: now,
            position,
            rate,
            replay,
        }) else {
            return;
        };
        let elapsed = now.saturating_duration_since(prev.at);
        // A sleeping ticker, dropped sample or unexpected jump cannot establish
        // continuous viewing. Allow one frame of timestamp quantisation.
        if prev.replay != replay
            || prev.rate != rate
            || !rate.is_finite()
            || rate <= 0.0
            || elapsed.is_zero()
            || elapsed.as_millis() > 750
            || position <= prev.position
            || (position - prev.position) as f64 > elapsed.as_secs_f64() * 1000.0 * rate + 55.0
        {
            return;
        }
        if let Some(frames) = &self.frames {
            frames.track_visual(!replay && !self.preview);
        }
        if let Some(last) = self.pending.last_mut() {
            if Arc::ptr_eq(&last.media, media)
                && last.replay == replay
                && last.end_ms == prev.position
            {
                last.end_ms = position;
                return;
            }
        }
        self.pending.push(PlayedSpan {
            media: media.clone(),
            replay,
            start_ms: prev.position,
            end_ms: position,
        });
    }
}

impl PlayerService {
    /// The host opts in when attaching a native surface. Only confirmed
    /// normal playback can start a history, never a seek or a replay.
    pub fn track_presented_frames(&mut self, source: Option<crate::AlhazenFrameSource>) {
        self.watch.clear_visual();
        self.watch.frames = source;
    }

    pub fn visual_epoch(&self) -> Option<crate::alhazen_backend::VisualEpoch> {
        if !self.watch.active() || self.replaying() || self.local_media().is_none() {
            return None;
        }
        self.watch.frames.as_ref()?.visual_epoch()
    }

    /// A slider may own playback for many ticks before it submits a seek.
    /// Reject a late start from a prior seek or media generation.
    pub fn set_seek_preview(&mut self, revision: u64, active: bool) {
        if self.snapshot.revision == revision {
            self.watch.interrupt();
            self.watch.clear_visual();
            self.watch.preview = active;
            if active {
                if let Some(backend) = &self.backend {
                    backend.suspend_ass();
                }
            }
        }
    }

    pub fn watch_revision(&self) -> Option<Arc<FileRevision>> {
        self.replay_origin()
            .cloned()
            .map(Arc::new)
            .or_else(|| self.watch.media.clone())
    }

    /// The host drains a compact batch under the player lock, then writes it
    /// outside that lock. Do not reset the continuity sample across flushes.
    pub fn take_played_spans(&mut self) -> Vec<PlayedSpan> {
        std::mem::take(&mut self.watch.pending)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn tracker() -> Tracker {
        let mut tracker = Tracker::default();
        tracker.bind(Some(
            FileRevision::read(
                &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"),
            )
            .unwrap(),
        ));
        tracker
    }

    #[test]
    fn stale_drag_cannot_suspend_a_new_position() {
        let mut p = PlayerService::new();
        p.watch = tracker();
        let rev = p.snapshot().revision;
        p.set_seek_preview(rev, true);
        assert!(!p.watch.active());
        p.set_seek_preview(rev, false);
        assert!(p.watch.active());
        p.take_over();
        p.set_seek_preview(rev, true);
        assert!(p.watch.active());
        p.set_seek_preview(p.snapshot().revision, true);
        p.take_over();
        assert!(p.watch.active());
    }

    #[test]
    fn discontinuities_and_reverse_seeks_never_fill_holes() {
        let mut t = tracker();
        let start = Instant::now();
        for (time, position) in [
            (0, 500),
            (200, 700),
            (400, 900),
            (600, 9500),
            (800, 9700),
            (1000, 1000),
            (1200, 1200),
            (2600, 1400),
        ] {
            t.observe(start + Duration::from_millis(time), position, 1.0, false);
        }
        assert_eq!(
            t.pending
                .iter()
                .map(|s| (s.start_ms, s.end_ms))
                .collect::<Vec<_>>(),
            [(500, 900), (9500, 9700), (1000, 1200)]
        );
    }

    #[test]
    fn pause_buffer_rate_change_replay_and_switch_break_continuity() {
        let mut t = tracker();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        t.observe(start, 0, 1.0, false);
        t.interrupt();
        t.observe(at(200), 150, 1.0, false);
        t.observe(at(400), 550, 2.0, false);
        t.observe(at(600), 950, 2.0, false);
        t.observe(at(800), 1100, 2.0, true);
        t.observe(at(1000), 1500, 2.0, true);
        t.bind(None);
        t.observe(at(1200), 1900, 2.0, true);
        assert_eq!(t.pending.len(), 2);
        assert_eq!(t.pending[0].start_ms, 550);
        assert!(!t.pending[0].replay);
        assert!(t.pending[1].replay);
        assert_eq!(t.pending[1].end_ms, 1500);
    }
}
