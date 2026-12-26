//! Verify the replacement off-screen while the current stream remains attached.
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use super::{network, AlhazenBackend, EngineState, Player, PlayerError, Source};
use crate::backend::{FormatActivation, FormatLoader};

// Never discard a decoded picture for an unverified seek at activation.
// Leave time for network I/O, then hand over within one typical video frame.
const PREROLL: Duration = Duration::from_millis(350);
const MAX_SKEW: Duration = Duration::from_millis(40);

fn unavailable() -> PlayerError {
    PlayerError::playback(Some("quality switch unavailable"))
}

impl AlhazenBackend {
    pub(super) fn quality_loader(&self) -> Result<FormatLoader, PlayerError> {
        let previous = Arc::downgrade(&self.current_player()?);
        let inner = Arc::downgrade(&self.inner);
        let frames = self.frame_source.clone();
        let config = self.config(self.audio_output.clone());

        Ok(Box::new(move |target, audio_url, options| {
            // No local paths, playlists or implicit scheme changes in the direct-file picker.
            let source = Source::parse(target).map_err(|_| unavailable())?;
            if !matches!(source, Source::Http(_)) {
                return Err(unavailable());
            }
            let candidate = Arc::new(network::open(source, audio_url, options, config)?);
            let duration = candidate.duration().ok_or_else(unavailable)?;
            let (start, require_audio) = {
                let active = previous.upgrade().ok_or_else(unavailable)?;
                let at = active.position();
                let lead = match active.state() {
                    EngineState::Playing => PREROLL.mul_f64(active.speed()),
                    EngineState::Paused => Duration::ZERO,
                    _ => return Err(unavailable()),
                };
                let remaining = duration.checked_sub(at).ok_or_else(unavailable)?;
                candidate.set_speed(active.speed());
                (at + lead.min(remaining / 2), active.has_audio())
            };
            if !candidate.has_video()
                || !candidate.is_seekable()
                || start >= duration
                || require_audio && !candidate.has_audio()
            {
                return Err(unavailable());
            }
            if !start.is_zero() {
                candidate.seek(start);
            }
            wait_for_handoff(&candidate, &previous, start)?;
            let split_audio = audio_url.is_some() && candidate.has_audio();
            let activate: FormatActivation = Box::new(move |playing| {
                let inner = inner.upgrade().ok_or_else(unavailable)?;
                let mut guard = inner.lock().map_err(|_| unavailable())?;
                let active = previous.upgrade().ok_or_else(unavailable)?;
                let at = candidate.position();
                if !guard
                    .player
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &active))
                    || matches!(active.state(), EngineState::Ended | EngineState::Error(_))
                    || at >= duration
                    || candidate.state() != EngineState::Paused
                    || at.abs_diff(active.position()) > MAX_SKEW
                    || (require_audio || split_audio) && !candidate.has_audio()
                {
                    return Err(unavailable());
                }

                // Preserve the verified queue and the latest user settings.
                candidate.set_volume((guard.volume / 100.0) as f32);
                candidate.set_speed(guard.rate);
                let events = candidate.events();
                active.pause();
                frames.set_player(Some(candidate.clone()));
                guard.player = Some(candidate.clone());
                guard.require_split_audio = split_audio;
                guard.next_event = Some(Box::new(move || events.try_recv().ok()));
                if playing {
                    candidate.play();
                }
                Ok((at.as_millis() as u64, duration.as_millis() as u64))
            });
            Ok(activate)
        }))
    }
}

fn wait_for_handoff(
    candidate: &Player,
    previous: &Weak<Player>,
    start: Duration,
) -> Result<(), PlayerError> {
    let deadline = Instant::now() + crate::service::REMOTE_DEMUX_TIMEOUT;
    let events = candidate.events();
    while candidate.current_frame().is_none() {
        let left = deadline.saturating_duration_since(Instant::now());
        if candidate.state() != EngineState::Paused
            || left.is_zero()
            || events.recv_timeout(left).is_err()
        {
            return Err(unavailable());
        }
    }
    // The old stream remains audible and interactive. Never pause it to wait
    // for a slow replacement, and never seek again after decoding the picture.
    let at = candidate.position();
    if at.abs_diff(start) > MAX_SKEW {
        return Err(unavailable());
    }
    loop {
        let active = previous.upgrade().ok_or_else(unavailable)?;
        let now = active.position();
        if at.abs_diff(now) <= Duration::from_millis(10) || now >= at {
            return Ok(());
        }
        if active.state() != EngineState::Playing || Instant::now() >= deadline {
            return Err(unavailable());
        }
        drop(active);
        std::thread::sleep(Duration::from_millis(4));
    }
}
