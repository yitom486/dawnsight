//! PlayerService — domain API over PlaybackBackend (Alhazen).

mod attach;
mod quality;
pub use quality::{FormatSwitch, PreparedFormat};
pub mod replay;
mod watch;
use std::time::{Duration, Instant};
pub use watch::PlayedSpan;

use crate::backend::PlaybackBackend;
use crate::error::PlayerError;
use crate::model::{PlayerEvent, PlayerSnapshot, PlayerState};
use dawnsight_core::MediaSourceKind;

const VOLUME_MIN: f64 = 0.0;
const VOLUME_MAX: f64 = 100.0;
const RATE_MIN: f64 = 0.25;
const RATE_MAX: f64 = 4.0;
/// Bound remote stream probing and the wait for an initial demux result.
pub(crate) const REMOTE_DEMUX_TIMEOUT: Duration = Duration::from_secs(12);

/// Remembered subtitle choice for loadfile self-heal. `media_id` binds the
/// choice to the file it was picked for so reopening a different file never
/// re-applies a stale external track.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ActiveSubtitle {
    source: String,
    stream_index: Option<u32>,
    external_path: Option<String>,
    media_id: Option<String>,
}

/// Whether a remembered subtitle still belongs to the newly opened media.
fn subtitle_owner_matches(owner: Option<&str>, current: Option<&str>) -> bool {
    match (owner, current) {
        (Some(owner), Some(current)) => owner == current,
        (None, _) => true,
        (Some(_), None) => false,
    }
}

/// Only the request that still owns the selection may commit after disk I/O.
pub struct PreparedSubtitle {
    media_epoch: u64,
    request: std::sync::Weak<()>,
    index: u32,
}

pub struct PlayerService {
    snapshot: PlayerSnapshot,
    media_epoch: u64,
    watch: watch::Tracker,
    queue: Option<replay::Queue>,
    backend: Option<Box<dyn PlaybackBackend>>,
    shutdown: bool,
    /// When set, remote open is waiting for backend demux (duration/position).
    remote_demux_deadline: Option<Instant>,
    active_subtitle: Option<ActiveSubtitle>,
    // Only the service owns this token. Replacing it also stops in-flight scans.
    subtitle_request: std::sync::Arc<()>,
    format_request: Option<std::sync::Arc<()>>,
    last_subtitle: crate::model::SubtitleFrame,
    native_ass: bool,
    surface_fullscreen: bool,
}

impl PlayerService {
    pub fn new() -> Self {
        Self {
            snapshot: PlayerSnapshot::idle(),
            media_epoch: 0,
            watch: watch::Tracker::default(),
            queue: None,
            backend: None,
            shutdown: false,
            remote_demux_deadline: None,
            active_subtitle: None,
            subtitle_request: std::sync::Arc::new(()),
            format_request: None,
            last_subtitle: Default::default(),
            native_ass: false,
            surface_fullscreen: false,
        }
    }

    pub fn shutdown(&mut self) {
        self.change_media();
        self.track_presented_frames(None);
        self.shutdown = true;
        if let Some(backend) = self.backend.take() {
            backend.shutdown();
            tracing::info!("player backend dropped");
        }
    }

    pub fn is_shutdown(&self) -> bool {
        self.shutdown
    }

    /// Bind external controls to this load, including online URLs with query
    /// parameters. Replay can project the original file but must retain control.
    pub fn control_epoch(&self, media_path: &str) -> Option<u64> {
        (!self.shutdown
            && !self.replaying()
            && self.snapshot.current_file.as_deref() == Some(media_path))
        .then_some(self.media_epoch)
    }

    pub fn snapshot(&self) -> PlayerSnapshot {
        let mut snapshot = self.snapshot.clone();
        self.project_replay(&mut snapshot);
        snapshot.media_version = self.watch_revision().map(|file| file.version());
        snapshot
    }

    pub fn get_state(&self) -> PlayerState {
        self.snapshot.status
    }

    pub fn get_position(&self) -> u64 {
        self.snapshot.current_time_ms
    }

    pub fn get_duration(&self) -> u64 {
        self.snapshot.duration_ms
    }

    pub fn open(
        &mut self,
        path: String,
    ) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        let source = match dawnsight_core::MediaSource::parse(&path) {
            Ok(source) => source,
            Err(error) => {
                self.change_media();
                self.snapshot.current_file = Some(path);
                self.snapshot.media_id = None;
                self.snapshot.source_kind = None;
                let error = PlayerError::from(error);
                self.fail(error.clone());
                return Err(error);
            }
        };
        self.open_source(source, None, None, None, None, false)
    }

    /// Open a validated source. `playback_override` is a resolved stream URL for
    /// remote pages; `current_file` / `media_id` stay tied to `source`.
    /// `audio_url` pairs a separate audio stream (DASH). Rate is always restored.
    pub fn open_source(
        &mut self,
        source: dawnsight_core::MediaSource,
        playback_override: Option<String>,
        playback_format_id: Option<String>,
        audio_url: Option<String>,
        resume_ms: Option<u64>,
        resume_paused: bool,
    ) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        self.open_source_with_network(
            source,
            playback_override,
            playback_format_id,
            audio_url,
            resume_ms,
            resume_paused,
            None,
            crate::backend::NetworkPlaybackOpts::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_source_with_network(
        &mut self,
        source: dawnsight_core::MediaSource,
        playback_override: Option<String>,
        playback_format_id: Option<String>,
        audio_url: Option<String>,
        resume_ms: Option<u64>,
        resume_paused: bool,
        duration_hint_ms: Option<u64>,
        network: crate::backend::NetworkPlaybackOpts,
    ) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        if self.snapshot.status == PlayerState::Loading {
            return Err(PlayerError::invalid_state("open", self.snapshot.status));
        }

        self.change_media();
        let display_path = source.playback_target().to_string();
        let mut network = network;
        // Only the original page is a trust boundary. A resolver may suggest a
        // different Referer, but cannot grant access to that site's login.
        if network.page_url.is_some() || network.cookies_file.is_some() {
            network.page_url =
                (source.kind() == MediaSourceKind::Remote).then(|| display_path.clone());
        }
        let media_id = source.media_id();
        let source_kind = source.kind();
        let playback_target = playback_override
            .as_ref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| display_path.clone());

        if let Err(error) = source.validate() {
            self.snapshot.current_file = Some(display_path);
            self.snapshot.media_id = Some(media_id);
            self.snapshot.source_kind = Some(source_kind);
            self.snapshot.playback_format_id = None;
            let error = PlayerError::from(error);
            self.fail(error.clone());
            return Err(error);
        }

        if self.backend.is_none() {
            self.snapshot.current_file = Some(display_path);
            self.snapshot.media_id = Some(media_id);
            self.snapshot.source_kind = Some(source_kind);
            self.snapshot.playback_format_id = None;
            let err = PlayerError::backend_missing();
            self.fail(err.clone());
            return Err(err);
        }

        // Replace previous file on the same backend instance — no second backend.
        if matches!(
            self.snapshot.status,
            PlayerState::Ready | PlayerState::Playing | PlayerState::Paused | PlayerState::Ended
        ) {
            if let Some(backend) = self.backend.as_ref() {
                if let Err(error) = backend.stop() {
                    tracing::warn!(%error, "stop before open failed; continuing");
                }
            }
        }

        self.snapshot.status = PlayerState::Loading;
        self.snapshot.current_file = Some(display_path.clone());
        self.snapshot.media_id = Some(media_id);
        self.snapshot.source_kind = Some(source_kind);
        self.snapshot.playback_format_id = playback_format_id.clone();
        self.snapshot.current_time_ms = 0;
        // Never treat yt-dlp hint as demux-ready duration (that triggers premature seek).
        self.snapshot.duration_ms = 0;
        self.snapshot.duration_hint_ms = duration_hint_ms.filter(|ms| *ms > 0);
        self.snapshot.error = None;
        self.remote_demux_deadline = if source_kind == MediaSourceKind::Remote {
            Some(Instant::now() + REMOTE_DEMUX_TIMEOUT)
        } else {
            None
        };
        tracing::info!(
            ?source_kind,
            ?playback_format_id,
            resume_ms,
            duration_hint_ms,
            "open"
        );

        if source_kind == MediaSourceKind::Local && playback_target == display_path {
            let revision = dawnsight_core::media_source::FileRevision::read(std::path::Path::new(
                &display_path,
            ));
            if let Err(error) = &revision {
                tracing::warn!(%error, "local watch identity unavailable");
            }
            self.watch.bind(revision.ok());
        }
        let open_result = self
            .backend
            .as_ref()
            .map(|backend| backend.open_media(&playback_target, audio_url.as_deref(), network))
            .unwrap_or_else(|| Err(PlayerError::backend_missing()));

        if let Err(error) = open_result {
            self.fail(error.clone());
            return Err(error);
        }

        let mut duration_ms = 0;
        if let Some(backend) = self.backend.as_ref() {
            if let Ok(duration) = backend.duration_ms() {
                if duration > 0 {
                    duration_ms = duration;
                    self.snapshot.duration_ms = duration;
                }
            }
            let _ = backend.set_volume(self.snapshot.volume);
            let _ = backend.set_rate(self.snapshot.rate);
            // Options survive loadfile, but re-assert so windowed subtitles
            // never sit under the HTML bar after a reopen.
            if let Err(error) = backend.apply_subtitle_margin(self.surface_fullscreen) {
                tracing::warn!(%error, "re-apply sub-margin-y after open failed");
            }
        }

        self.reapply_active_subtitle();
        self.last_subtitle = Default::default();

        let mut events = vec![
            PlayerEvent::FileLoaded {
                path: display_path,
                duration_ms,
            },
            PlayerEvent::DurationChanged { duration_ms },
        ];

        // Seek requires a playable state — mark Playing before resume seek.
        self.snapshot.revision += 1;
        self.snapshot.status = PlayerState::Playing;

        if let Some(position_ms) = resume_ms.filter(|ms| *ms > 0) {
            match self.seek(position_ms) {
                Ok((_, seek_events)) => events.extend(seek_events),
                Err(error) => tracing::warn!(%error, position_ms, "resume seek after open failed"),
            }
        }

        if resume_paused {
            match self.pause() {
                Ok((_, pause_events)) => events.extend(pause_events),
                Err(error) => {
                    tracing::warn!(%error, "resume pause after open failed");
                    events.push(PlayerEvent::StateChanged {
                        status: PlayerState::Playing,
                    });
                }
            }
        } else {
            events.push(PlayerEvent::StateChanged {
                status: PlayerState::Playing,
            });
        }

        self.push_subtitle_delta(&mut events);
        tracing::info!(?source_kind, duration_ms, "file opened");
        Ok((self.snapshot(), events))
    }

    pub fn play(&mut self) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        if self.snapshot.status == PlayerState::Playing {
            return Ok((self.snapshot(), Vec::new()));
        }
        self.require(
            &[PlayerState::Ready, PlayerState::Paused, PlayerState::Ended],
            "play",
        )?;
        tracing::info!("play");
        let result = self
            .backend
            .as_ref()
            .ok_or_else(PlayerError::backend_missing)
            .and_then(|backend| {
                if self.holding_seek() {
                    Ok(())
                } else {
                    backend.play()
                }
            });
        if let Err(error) = result {
            self.fail(error.clone());
            return Err(error);
        }
        self.snapshot.revision += 1;
        self.snapshot.status = PlayerState::Playing;
        if self.replaying() {
            let event = self.replay_event(None);
            return Ok((self.snapshot(), vec![event]));
        }
        Ok((
            self.snapshot(),
            vec![PlayerEvent::StateChanged {
                status: PlayerState::Playing,
            }],
        ))
    }

    pub fn toggle_play_pause(&mut self) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        if self.snapshot.status == PlayerState::Playing {
            self.pause()
        } else {
            self.play()
        }
    }

    pub fn pause(&mut self) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        self.require(&[PlayerState::Playing], "pause")?;
        self.watch.interrupt();
        tracing::info!("pause");
        let result = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)
            .and_then(PlaybackBackend::pause);
        if let Err(error) = result {
            self.fail(error.clone());
            return Err(error);
        }
        self.snapshot.revision += 1;
        self.snapshot.status = PlayerState::Paused;
        // The last periodic sample can be one tick behind the paused frame.
        // Do not use a pending seek's old position or credit the missing span.
        let mut events = Vec::new();
        if !self.holding_seek() {
            if let Some(position_ms) = self.backend.as_ref().and_then(|backend| {
                if backend.waiting().ok()? {
                    return None;
                }
                backend.position_ms().ok()
            }) {
                if position_ms != self.snapshot.current_time_ms {
                    self.snapshot.current_time_ms = position_ms;
                    events.push(PlayerEvent::PositionChanged { position_ms });
                }
            }
        }
        if self.replaying() {
            let event = self.replay_event(None);
            return Ok((self.snapshot(), vec![event]));
        }
        events.push(PlayerEvent::StateChanged {
            status: PlayerState::Paused,
        });
        Ok((self.snapshot(), events))
    }

    pub fn stop(&mut self) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        self.require(
            &[
                PlayerState::Ready,
                PlayerState::Playing,
                PlayerState::Paused,
                PlayerState::Ended,
            ],
            "stop",
        )?;
        self.change_media();
        tracing::info!("stop");
        let result = self
            .backend
            .as_deref()
            .ok_or_else(PlayerError::backend_missing)
            .and_then(PlaybackBackend::stop);
        if let Err(error) = result {
            self.fail(error.clone());
            return Err(error);
        }
        self.snapshot.status = PlayerState::Idle;
        self.snapshot.current_time_ms = 0;
        let mut events = vec![PlayerEvent::StateChanged {
            status: PlayerState::Idle,
        }];
        if self.last_subtitle != Default::default() {
            self.last_subtitle = Default::default();
            events.push(PlayerEvent::SubtitlesChanged {
                lines: Vec::new(),
                ass: None,
                native: None,
            });
        }
        Ok((self.snapshot(), events))
    }

    pub fn seek(
        &mut self,
        position_ms: u64,
    ) -> Result<(PlayerSnapshot, Vec<PlayerEvent>), PlayerError> {
        self.require(
            &[
                PlayerState::Ready,
                PlayerState::Playing,
                PlayerState::Paused,
                PlayerState::Ended,
            ],
            "seek",
        )?;
        let resume_after_seek = self.holding_seek() && self.snapshot.status == PlayerState::Playing;
        self.adopt_episode()?;
        let was_replaying = self.take_over();
        tracing::info!(position_ms, "seek");
        let result = self
            .backend
            .as_ref()
            .ok_or_else(PlayerError::backend_missing)
            .and_then(|backend| {
                backend.seek_ms(position_ms)?;
                if resume_after_seek {
                    backend.play()?;
                }
                Ok(())
            });
        if let Err(error) = result {
            // Seek can fail transiently (demux not ready after open/resume).
            // Do not hard-fault the whole session into Error.
            tracing::warn!(%error, position_ms, "seek failed");
            return Err(error);
        }
        self.snapshot.current_time_ms = position_ms;
        // Refresh duration — often still 0 right after open until demux catches up.
        if let Some(backend) = self.backend.as_ref() {
            if let Ok(duration_ms) = backend.duration_ms() {
                if duration_ms > 0 {
                    self.snapshot.duration_ms = duration_ms;
                }
            }
        }
        let event = if was_replaying {
            self.replay_event(None)
        } else {
            PlayerEvent::PositionChanged { position_ms }
        };
        let mut events = vec![event];
        self.push_subtitle_delta(&mut events);
        Ok((self.snapshot(), events))
    }

    pub fn set_volume(&mut self, volume: f64) -> Result<PlayerSnapshot, PlayerError> {
        if !(VOLUME_MIN..=VOLUME_MAX).contains(&volume) {
            let msg = format!("volume out of range {VOLUME_MIN}–{VOLUME_MAX}: {volume}");
            return Err(PlayerError::playback(Some(&msg)));
        }
        tracing::info!(volume, "set_volume");
        self.snapshot.volume = volume;
        if let Some(backend) = self.backend.as_ref() {
            backend.set_volume(volume)?;
        }
        Ok(self.snapshot())
    }

    pub fn set_rate(&mut self, rate: f64) -> Result<PlayerSnapshot, PlayerError> {
        if !(RATE_MIN..=RATE_MAX).contains(&rate) {
            let msg = format!("rate out of range {RATE_MIN}–{RATE_MAX}: {rate}");
            return Err(PlayerError::playback(Some(&msg)));
        }
        self.watch.interrupt();
        tracing::info!(rate, "set_rate");
        self.snapshot.revision += 1;
        self.snapshot.rate = rate;
        if let Some(backend) = self.backend.as_ref() {
            backend.set_rate(rate)?;
        }
        Ok(self.snapshot())
    }

    /// Best-effort native-surface event forward to the custom OSC script.
    /// Missing backends are a no-op; failures only emit `debug`.
    pub fn forward_surface_event(&self, phase: &str, x: i32, y: i32) {
        let Some(backend) = self.backend.as_ref() else {
            return;
        };
        if let Err(error) = backend.forward_surface_event(phase, x, y) {
            tracing::debug!(%error, phase, "forward surface event failed");
        }
    }

    pub fn set_surface_mode(&mut self, fullscreen: bool) -> Result<(), PlayerError> {
        self.surface_fullscreen = fullscreen;
        let Some(backend) = self.backend.as_ref() else {
            return Ok(());
        };
        backend.set_surface_mode(fullscreen)
    }

    /// Re-assert `sub-margin-y` for the current mode. Called from the existing
    /// surface bounds path so resizes never leave windowed subtitles under
    /// the HTML bar. Missing backend is a no-op.
    pub fn refresh_subtitle_margin(&self) -> Result<(), PlayerError> {
        let Some(backend) = self.backend.as_ref() else {
            return Ok(());
        };
        backend.apply_subtitle_margin(self.surface_fullscreen)
    }

    /// Periodic poll from the event ticker (~100–250ms). Does not log position.
    pub fn poll_tick(&mut self) -> Vec<PlayerEvent> {
        if self.queue.is_some() {
            let mut events = self.poll_replay();
            self.push_subtitle_delta(&mut events);
            return events;
        }
        let mut events = Vec::new();
        let Some(backend) = self.backend.as_ref() else {
            return events;
        };

        // Remote load/extractor failures are asynchronous. Drain before polling
        // properties so the diagnostic that caused a 0:00 black screen is kept.
        if backend.drain_diagnostic_events() {
            self.watch.interrupt();
        }
        if self.snapshot.source_kind == Some(MediaSourceKind::Remote)
            && matches!(
                self.snapshot.status,
                PlayerState::Playing | PlayerState::Paused
            )
            && backend.remote_playback_failed()
        {
            // A failed seek on either split track invalidates the shared timeline.
            let _ = backend.stop();
            self.remote_demux_deadline = None;
            let error = PlayerError::new(
                crate::PlayerErrorCode::PlaybackError,
                "在线播放中断，请重试或选择其他清晰度",
                None,
            );
            self.fail(error.clone());
            return vec![
                PlayerEvent::Error { error },
                PlayerEvent::StateChanged {
                    status: PlayerState::Error,
                },
            ];
        }

        if matches!(
            self.snapshot.status,
            PlayerState::Loading | PlayerState::Ready | PlayerState::Playing | PlayerState::Paused
        ) {
            if let Ok(duration_ms) = backend.duration_ms() {
                if duration_ms > 0 && duration_ms != self.snapshot.duration_ms {
                    self.snapshot.duration_ms = duration_ms;
                    self.remote_demux_deadline = None;
                    events.push(PlayerEvent::DurationChanged { duration_ms });
                }
            }
        }

        if matches!(
            self.snapshot.status,
            PlayerState::Playing | PlayerState::Paused
        ) {
            let position = backend.position_ms();
            if self.watch.active() && self.snapshot.status == PlayerState::Playing {
                if let (Ok(&at), Ok(false), Ok(false), Ok(rate)) = (
                    position.as_ref(),
                    backend.waiting(),
                    backend.paused(),
                    backend.playback_rate(),
                ) {
                    if at <= self.snapshot.duration_ms && self.snapshot.duration_ms > 0 {
                        self.watch.observe(Instant::now(), at, rate, false);
                    } else {
                        self.watch.interrupt();
                    }
                } else {
                    self.watch.interrupt();
                }
            }
            if let Ok(position_ms) = position {
                if position_ms != self.snapshot.current_time_ms {
                    self.snapshot.current_time_ms = position_ms;
                    if position_ms > 0 {
                        self.remote_demux_deadline = None;
                    }
                    events.push(PlayerEvent::PositionChanged { position_ms });
                }
            }
        }

        if self.snapshot.status == PlayerState::Playing {
            match backend.eof_reached() {
                Ok(true) => {
                    self.watch.interrupt();
                    self.snapshot.status = PlayerState::Ended;
                    self.remote_demux_deadline = None;
                    tracing::info!("playback ended");
                    events.push(PlayerEvent::StateChanged {
                        status: PlayerState::Ended,
                    });
                    events.push(PlayerEvent::Ended);
                }
                Ok(false) => {}
                Err(_) => {}
            }
        }

        self.push_subtitle_delta(&mut events);

        if let Some(deadline) = self.remote_demux_deadline {
            if Instant::now() >= deadline
                && self.snapshot.source_kind == Some(MediaSourceKind::Remote)
                && self.snapshot.duration_ms == 0
                && self.snapshot.current_time_ms == 0
                && matches!(
                    self.snapshot.status,
                    PlayerState::Playing | PlayerState::Paused | PlayerState::Loading
                )
            {
                self.remote_demux_deadline = None;
                let error = PlayerError::new(
                    crate::PlayerErrorCode::LoadError,
                    "无法拉取在线视频流，请更新登录态后重试",
                    Some("remote demux timeout".into()),
                );
                tracing::warn!(
                    details = error.details.as_deref().unwrap_or(""),
                    "remote stream stall"
                );
                self.fail(error.clone());
                events.push(PlayerEvent::Error { error });
                events.push(PlayerEvent::StateChanged {
                    status: PlayerState::Error,
                });
            }
        }

        events
    }

    /// The returned work runs on the host worker without holding the player mutex.
    pub fn prepare_embedded_subtitle(
        &mut self,
        index: u32,
    ) -> Result<impl FnOnce() -> Result<PreparedSubtitle, PlayerError> + Send + 'static, PlayerError>
    {
        self.check_subtitle_change()?;
        self.subtitle_request = std::sync::Arc::new(());
        let prepared = PreparedSubtitle {
            media_epoch: self.media_epoch,
            request: std::sync::Arc::downgrade(&self.subtitle_request),
            index,
        };
        let job = self
            .backend
            .as_ref()
            .ok_or_else(PlayerError::backend_missing)?
            .preload_embedded(i64::from(index))?;
        Ok(move || {
            let cancelled = || prepared.request.strong_count() == 0;
            if let Some(job) = job.filter(|_| !cancelled()) {
                let result = job(&cancelled);
                // Keep stale work on the existing InvalidState path in apply.
                if !cancelled() {
                    result?;
                }
            }
            Ok(prepared)
        })
    }

    pub fn apply_embedded_subtitle(
        &mut self,
        prepared: PreparedSubtitle,
    ) -> Result<PlayerSnapshot, PlayerError> {
        if prepared.media_epoch != self.media_epoch
            || !prepared
                .request
                .ptr_eq(&std::sync::Arc::downgrade(&self.subtitle_request))
        {
            return Err(PlayerError::new(
                crate::PlayerErrorCode::InvalidState,
                "播放内容或字幕选择已更改",
                None,
            ));
        }
        self.set_subtitle("Embedded", Some(prepared.index), None)
    }

    fn check_subtitle_change(&self) -> Result<(), PlayerError> {
        if self.episode_replaying() {
            return Err(PlayerError::new(
                crate::PlayerErrorCode::InvalidState,
                "请在跨集回看结束后切换轨道",
                None,
            ));
        }
        Ok(())
    }

    /// Select, replace or clear the active subtitle.
    pub fn set_subtitle(
        &mut self,
        source: &str,
        stream_index: Option<u32>,
        external_path: Option<&str>,
    ) -> Result<PlayerSnapshot, PlayerError> {
        self.check_subtitle_change()?;
        self.subtitle_request = std::sync::Arc::new(());
        let backend = self
            .backend
            .as_ref()
            .ok_or_else(PlayerError::backend_missing)?;

        match source {
            "None" => {
                backend.clear_subtitle()?;
            }
            "Embedded" => {
                let index = stream_index.ok_or_else(|| {
                    PlayerError::playback(Some("embedded subtitle missing streamIndex"))
                })?;
                backend.set_embedded_subtitle(i64::from(index))?;
            }
            "Sidecar" => {
                let path = external_path.ok_or_else(|| {
                    PlayerError::playback(Some("sidecar subtitle missing file path"))
                })?;
                backend.set_external_subtitle(path)?;
            }
            other => {
                let msg = format!("unknown subtitle source: {other}");
                return Err(PlayerError::playback(Some(&msg)));
            }
        }

        if source == "None" {
            self.active_subtitle = None;
        } else {
            self.active_subtitle = Some(ActiveSubtitle {
                source: source.to_string(),
                stream_index,
                external_path: external_path.map(str::to_string),
                media_id: self.snapshot.media_id.clone(),
            });
        }
        tracing::info!(source, "subtitle selection recorded");

        Ok(self.snapshot())
    }

    /// Re-apply the remembered subtitle after `loadfile` (which drops
    /// `sub-add` tracks). Same backend path as `set_subtitle`, never a new
    /// loader. Stale choices for a different media are dropped. Failures only
    /// warn so reopen never fails because subtitles did.
    fn reapply_active_subtitle(&mut self) {
        let Some(selection) = self.active_subtitle.clone() else {
            return;
        };
        if !subtitle_owner_matches(
            selection.media_id.as_deref(),
            self.snapshot.media_id.as_deref(),
        ) {
            tracing::info!("dropping stale subtitle selection for previous media");
            self.active_subtitle = None;
            return;
        }
        let Some(backend) = self.backend.as_ref() else {
            return;
        };
        let result = match selection.source.as_str() {
            "Embedded" => match selection.stream_index {
                Some(index) => backend.set_embedded_subtitle(i64::from(index)),
                None => Err(PlayerError::playback(Some(
                    "embedded subtitle missing streamIndex",
                ))),
            },
            "Sidecar" => match selection.external_path.as_deref() {
                Some(path) => backend.set_external_subtitle(path),
                None => Err(PlayerError::playback(Some(
                    "sidecar subtitle missing file path",
                ))),
            },
            _ => Ok(()),
        };
        match result {
            Ok(()) => {
                tracing::info!(source = %selection.source, "re-applied active subtitle after open");
            }
            Err(error) => {
                tracing::warn!(%error, source = %selection.source, "re-apply active subtitle after open failed");
            }
        }
    }

    /// Select embedded audio by ffprobe stream index.
    pub fn set_audio_track(&mut self, stream_index: u32) -> Result<PlayerSnapshot, PlayerError> {
        if self.episode_replaying() {
            return Err(PlayerError::new(
                crate::PlayerErrorCode::InvalidState,
                "请在跨集回看结束后切换轨道",
                None,
            ));
        }
        let backend = self
            .backend
            .as_ref()
            .ok_or_else(PlayerError::backend_missing)?;
        backend.set_embedded_audio(i64::from(stream_index))?;
        Ok(self.snapshot())
    }

    pub fn set_subtitle_track(&mut self, id: i64) -> Result<PlayerSnapshot, PlayerError> {
        let index = u32::try_from(id)
            .map_err(|_| PlayerError::unsupported(Some("invalid subtitle stream index")))?;
        self.set_subtitle("Embedded", Some(index), None)
    }

    pub fn set_subtitle_delay(&mut self, revision: u64, delay_ms: i32) -> Result<i32, PlayerError> {
        self.check_subtitle_change()?;
        if self.snapshot.revision != revision || self.snapshot.current_file.is_none() {
            return Err(PlayerError::playback(Some("stale subtitle adjustment")));
        }
        if self.snapshot.underlay != Some(true) || !(-10000..=10000).contains(&delay_ms) {
            return Err(PlayerError::unsupported(Some("unsupported subtitle delay")));
        }
        if let Some(b) = &self.backend {
            b.suspend_ass();
        }
        self.snapshot.subtitle_delay_ms = delay_ms;
        Ok(delay_ms)
    }

    /// One-way display preference. Text timelines and evidence permissions are unaffected.
    pub fn set_native_ass(&mut self, enabled: bool) {
        self.native_ass = enabled;
        if !enabled {
            if let Some(b) = &self.backend {
                b.suspend_ass();
            }
        }
    }

    fn push_subtitle_delta(&mut self, events: &mut Vec<PlayerEvent>) {
        let Some(backend) = self.backend.as_deref() else {
            return;
        };
        if !backend.is_underlay() {
            return;
        }
        let frame = self.subtitle_frame();
        if frame != self.last_subtitle {
            self.last_subtitle = frame.clone();
            events.push(PlayerEvent::SubtitlesChanged {
                lines: frame.lines,
                ass: frame.ass,
                native: frame.native.then_some(true),
            });
        }
    }

    pub fn active_subtitle_lines(&self) -> Vec<String> {
        self.subtitle_frame().lines
    }

    fn subtitle_frame(&self) -> crate::model::SubtitleFrame {
        // Withhold lines while a replay seek or episode identity is unverified.
        if self.holding_seek()
            || self
                .snapshot
                .replay
                .as_ref()
                .is_some_and(|s| s.restore_failed)
        {
            if let Some(b) = &self.backend {
                b.suspend_ass();
            }
            return Default::default();
        }
        self.backend
            .as_deref()
            .map(|backend| {
                let delay_ms = if self.episode_replaying() {
                    0
                } else {
                    self.snapshot.subtitle_delay_ms
                };
                backend.subtitle_frame(delay_ms, self.native_ass && !self.watch.preview)
            })
            .unwrap_or_default()
    }

    fn require(&self, allowed: &[PlayerState], operation: &str) -> Result<(), PlayerError> {
        if allowed.contains(&self.snapshot.status) {
            Ok(())
        } else {
            Err(PlayerError::invalid_state(operation, self.snapshot.status))
        }
    }

    fn fail(&mut self, error: PlayerError) {
        tracing::error!(code = ?error.code, message = %error.message, "player error");
        self.snapshot.status = PlayerState::Error;
        self.snapshot.error = Some(error);
    }
}

impl Default for PlayerService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::PlayerErrorCode;
    use crate::model::{PlayerEvent, PlayerState};

    #[test]
    fn play_from_idle_is_invalid() {
        let mut player = PlayerService::new();
        let err = player.play().expect_err("idle cannot play");
        assert_eq!(err.code, PlayerErrorCode::InvalidState);
        assert!(err.message.contains("空闲"));
        assert!(err.message.contains("播放"));
    }

    #[test]
    fn open_without_backend_goes_error() {
        let mut player = PlayerService::new();
        let err = player
            .open(r"C:\video.mp4".into())
            .expect_err("missing path");
        assert_eq!(err.code, PlayerErrorCode::LoadError);
        assert!(err
            .message
            .chars()
            .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        assert_eq!(player.get_state(), PlayerState::Error);
        assert_eq!(
            player.snapshot().current_file.as_deref(),
            Some(r"C:\video.mp4")
        );
    }

    #[test]
    fn open_existing_file_without_backend_is_internal() {
        let dir = std::env::temp_dir();
        let path = dir.join("dawnsight-m8-probe.bin");
        if std::fs::write(&path, b"not-a-video").is_err() {
            return;
        }
        let path_str = path.to_string_lossy().to_string();
        let mut player = PlayerService::new();
        let err = player.open(path_str.clone()).expect_err("backend missing");
        let _ = std::fs::remove_file(&path);
        assert_eq!(err.code, PlayerErrorCode::InternalError);
        assert_eq!(err.message, "内部错误，请重试");
        assert_eq!(player.get_state(), PlayerState::Error);
        assert_eq!(
            player.snapshot().current_file.as_deref(),
            Some(path_str.as_str())
        );
    }

    #[test]
    fn open_remote_url_without_backend_is_internal() {
        let mut player = PlayerService::new();
        let url = "https://www.youtube.com/watch?v=dQw4w9WgXcQ".to_string();
        let err = player.open(url.clone()).expect_err("backend missing");
        assert_eq!(err.code, PlayerErrorCode::InternalError);
        assert_eq!(player.get_state(), PlayerState::Error);
        assert_eq!(
            player.snapshot().current_file.as_deref(),
            Some(url.as_str())
        );
        assert_eq!(
            player.snapshot().media_id.as_deref(),
            Some("youtube:dQw4w9WgXcQ")
        );
        assert_eq!(
            player.snapshot().source_kind,
            Some(crate::source::MediaSourceKind::Remote)
        );
    }

    #[test]
    fn open_source_override_keeps_page_identity() {
        let mut player = PlayerService::new();
        let source =
            crate::source::MediaSource::parse("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
                .unwrap();
        let err = player
            .open_source(
                source,
                Some("https://cdn.example/stream.mp4".into()),
                Some("22".into()),
                None,
                None,
                false,
            )
            .expect_err("backend missing");
        assert_eq!(err.code, PlayerErrorCode::InternalError);
        let snap = player.snapshot();
        assert_eq!(
            snap.current_file.as_deref(),
            Some("https://www.youtube.com/watch?v=dQw4w9WgXcQ")
        );
        assert_eq!(snap.media_id.as_deref(), Some("youtube:dQw4w9WgXcQ"));
        assert_eq!(
            snap.source_kind,
            Some(crate::source::MediaSourceKind::Remote)
        );
        // Format id is cleared when open fails before backend.
        assert!(snap.playback_format_id.is_none());
    }

    #[test]
    fn open_empty_path_is_load_error() {
        let mut player = PlayerService::new();
        let err = player.open("   ".into()).expect_err("empty path");
        assert_eq!(err.code, PlayerErrorCode::LoadError);
        assert_eq!(err.message, "无法打开该媒体文件");
        assert_eq!(err.details.as_deref(), Some("empty media path"));
        assert_eq!(player.get_state(), PlayerState::Error);
    }

    #[test]
    fn volume_and_rate_range() {
        let mut player = PlayerService::new();
        let vol_err = player.set_volume(101.0).expect_err("over max");
        assert_eq!(vol_err.code, PlayerErrorCode::PlaybackError);
        assert!(vol_err
            .details
            .as_deref()
            .is_some_and(|d| d.contains("volume")));
        assert!(player.set_volume(40.0).is_ok());
        let rate_err = player.set_rate(0.1).expect_err("under min");
        assert_eq!(rate_err.code, PlayerErrorCode::PlaybackError);
        assert!(rate_err
            .details
            .as_deref()
            .is_some_and(|d| d.contains("rate")));
        assert!(player.set_rate(1.25).is_ok());
        assert_eq!(player.snapshot().volume, 40.0);
        assert_eq!(player.snapshot().rate, 1.25);
    }

    #[test]
    fn pause_stop_seek_from_idle_are_invalid() {
        let mut player = PlayerService::new();
        assert_eq!(
            player.pause().unwrap_err().code,
            PlayerErrorCode::InvalidState
        );
        assert_eq!(
            player.stop().unwrap_err().code,
            PlayerErrorCode::InvalidState
        );
        assert_eq!(
            player.seek(1000).unwrap_err().code,
            PlayerErrorCode::InvalidState
        );
    }

    #[test]
    fn reserved_api_and_getters() {
        let mut player = PlayerService::new();
        assert_eq!(player.get_position(), 0);
        assert_eq!(player.get_duration(), 0);
        // Without backend, audio/subtitle apply fail as InternalError (backend missing).
        assert_eq!(
            player.set_audio_track(0).unwrap_err().code,
            PlayerErrorCode::InternalError
        );
        assert_eq!(
            player
                .set_subtitle("Embedded", Some(0), None)
                .unwrap_err()
                .code,
            PlayerErrorCode::InternalError
        );
    }

    #[test]
    fn control_epoch_binds_full_url_and_rejects_reopens_and_shutdown() {
        let mut player = PlayerService::new();
        let media = "https://example.com/watch?episode=1";
        player.snapshot.current_file = Some(media.into());
        let epoch = player.control_epoch(media).unwrap();
        assert_eq!(
            player.control_epoch("https://example.com/watch?episode=2"),
            None
        );
        player.change_media();
        assert_ne!(player.control_epoch(media), Some(epoch));
        player.shutdown();
        assert_eq!(player.control_epoch(media), None);
    }

    #[test]
    fn player_event_shapes_exist() {
        let _ = PlayerEvent::Ended;
        let _ = PlayerEvent::StateChanged {
            status: PlayerState::Idle,
        };
    }

    #[test]
    fn subtitle_owner_match_binds_reapply_to_same_media() {
        assert!(super::subtitle_owner_matches(
            Some("path:/a.mp4"),
            Some("path:/a.mp4")
        ));
        assert!(!super::subtitle_owner_matches(
            Some("path:/a.mp4"),
            Some("path:/b.mp4")
        ));
        assert!(super::subtitle_owner_matches(None, Some("path:/b.mp4")));
        assert!(!super::subtitle_owner_matches(Some("path:/a.mp4"), None));
    }

    #[test]
    fn surface_mode_and_margin_refresh_are_noop_without_backend() {
        let mut player = PlayerService::new();
        assert!(player.refresh_subtitle_margin().is_ok());
        player
            .set_surface_mode(true)
            .expect("mode without backend is noop");
        assert!(player.surface_fullscreen);
        assert!(player.refresh_subtitle_margin().is_ok());
        player
            .set_surface_mode(false)
            .expect("mode without backend is noop");
        assert!(!player.surface_fullscreen);
    }

    #[test]
    fn stale_subtitle_is_dropped_when_media_changes() {
        let mut player = PlayerService::new();
        player.active_subtitle = Some(super::ActiveSubtitle {
            source: "Sidecar".to_string(),
            stream_index: None,
            external_path: Some("/tmp/old.srt".to_string()),
            media_id: Some("path:/a.mp4".to_string()),
        });
        player.snapshot.media_id = Some("path:/b.mp4".to_string());
        player.reapply_active_subtitle();
        assert!(
            player.active_subtitle.is_none(),
            "stale choice for another file must be dropped"
        );
    }
}
