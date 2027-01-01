//! Production-oriented `PlaybackBackend` implementation powered by `alhazen-core`.
//!
//! Decouples the 60/120fps GPU frame consumer (`AlhazenFrameSource`) from
//! `PlayerService`'s control mutex so rendering never stalls on IPC commands.

mod ass;
mod captions;
mod embedded;
pub use ass::{AssBitmap, AssRenderer};
use dawnsight_media::alhazen_probe::DisplaySubtitle;
#[cfg(any(target_os = "macos", test))]
mod macos;
mod network;
mod quality;
mod split;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alhazen_core::{
    audio::AudioOutputConfig, Error as EngineError, FrameFormat, Player, PlayerConfig,
    PlayerEvent as EngineEvent, PlayerState as EngineState, Source, VideoFrame,
};
use dawnsight_core::media_source::FileRevision;

use crate::backend::{NetworkPlaybackOpts, PlaybackBackend, Subtitle, Tracks};
use crate::error::PlayerError;

fn texture_formats() -> Vec<FrameFormat> {
    vec![
        // The Linux presenter tone maps HDR before reducing samples to 8 bits.
        #[cfg(target_os = "linux")]
        FrameFormat::Yuv10,
        FrameFormat::Yuv,
        FrameFormat::Bgra,
    ]
}

/// A new identity for each uninterrupted local viewing session. It contains
/// neither a decoder handle nor a path. Allocation identity survives pauses.
#[derive(Clone)]
pub struct VisualEpoch(Arc<()>);

impl VisualEpoch {
    pub fn matches(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

struct FrameSlot {
    ass: Option<Arc<ass::Session>>,
    visual: Option<VisualEpoch>,
    #[cfg(target_os = "linux")]
    importer: Option<alhazen_core::dmabuf::DmaBufImporter>,
    #[cfg(target_os = "linux")]
    nvdec: Option<alhazen_core::nvdec::NvdecOutput>,
    player: Option<Arc<Player>>,
    max_output_size: Option<(u32, u32)>,
}

/// Lock-light handle passed to the native GPU presenter thread.
#[derive(Clone)]
pub struct AlhazenFrameSource {
    slot: Arc<Mutex<FrameSlot>>,
}

impl AlhazenFrameSource {
    pub(crate) fn new() -> Self {
        Self {
            slot: Arc::new(Mutex::new(FrameSlot {
                ass: None,
                visual: None,
                #[cfg(target_os = "linux")]
                importer: None,
                #[cfg(target_os = "linux")]
                nvdec: None,
                player: None,
                max_output_size: None,
            })),
        }
    }

    pub fn visual_epoch(&self) -> Option<VisualEpoch> {
        self.slot.lock().ok()?.visual.clone()
    }

    pub(crate) fn track_visual(&self, enabled: bool) {
        if let Ok(mut slot) = self.slot.lock() {
            if enabled && slot.player.is_some() {
                slot.visual.get_or_insert_with(|| VisualEpoch(Arc::new(())));
            } else {
                slot.visual = None;
            }
        }
    }

    /// Return the frame due right now by the audio master clock.
    pub fn current_frame(&self) -> Option<VideoFrame> {
        let player = self.slot.lock().ok()?.player.clone()?;
        player.current_frame()
    }

    /// True while active playback expects continuous frame updates.
    pub fn is_playing(&self) -> bool {
        let Ok(guard) = self.slot.lock() else {
            return false;
        };
        let Some(player) = guard.player.as_ref() else {
            return false;
        };
        matches!(
            player.state(),
            EngineState::Playing | EngineState::Buffering | EngineState::Loading
        )
    }

    /// True when a media instance is currently attached (even if paused).
    pub fn has_media(&self) -> bool {
        self.slot
            .lock()
            .ok()
            .is_some_and(|guard| guard.player.is_some())
    }

    /// Update the desired max render dimensions in physical pixels so decoders
    /// scale down before upload when possible.
    pub fn set_max_output_size(&self, size: Option<(u32, u32)>) {
        if let Ok(mut guard) = self.slot.lock() {
            guard.max_output_size = size;
            if let Some(player) = guard.player.as_ref() {
                player.set_max_output_size(size);
            }
        }
    }

    /// Only request Linux shared pictures when the active presenter can import them.
    #[cfg(target_os = "linux")]
    pub fn set_gpu_outputs(
        &self,
        importer: Option<alhazen_core::dmabuf::DmaBufImporter>,
        nvdec: Option<alhazen_core::nvdec::NvdecOutput>,
    ) {
        if let Ok(mut slot) = self.slot.lock() {
            slot.importer = importer;
            slot.nvdec = nvdec;
        }
    }

    #[cfg(target_os = "linux")]
    fn configure_gpu_outputs(&self, config: &mut PlayerConfig) {
        let Ok((importer, nvdec)) = self
            .slot
            .lock()
            .map(|slot| (slot.importer.clone(), slot.nvdec.clone()))
        else {
            return;
        };
        if importer.is_none() && nvdec.is_none() {
            return;
        }
        let mut registry = config.registry.as_deref().cloned().unwrap_or_else(|| {
            alhazen_core::backend::Registry::with_options(&config.ffmpeg, config.prefer_hardware)
        });
        if let Some(output) = nvdec {
            registry.set_nvdec_output(output);
            config.frame_formats.insert(0, FrameFormat::Native);
        }
        if let Some(importer) = importer {
            registry.set_dmabuf_importer(importer);
            config.frame_formats.insert(0, FrameFormat::DmaBuf);
        }
        config.registry = Some(Arc::new(registry));
    }

    fn set_player(&self, player: Option<Arc<Player>>) {
        if let Ok(mut guard) = self.slot.lock() {
            if let (Some(p), Some(size)) = (player.as_ref(), guard.max_output_size) {
                p.set_max_output_size(Some(size));
            }
            guard.visual = None;
            guard.ass = None;
            guard.player = player;
        }
    }

    fn max_output_size(&self) -> Option<(u32, u32)> {
        self.slot.lock().ok().and_then(|g| g.max_output_size)
    }
}

struct AlhazenInner {
    player: Option<Arc<Player>>,
    next_event: Option<Box<dyn Fn() -> Option<EngineEvent> + Send>>,
    current_path: Option<String>,
    require_split_audio: bool,
    subtitle: Option<LoadedSubtitle>,
    embedded: Option<Arc<embedded::EmbeddedTracks>>,
    volume: f64,
    rate: f64,
}

pub(crate) struct AlhazenBackend {
    inner: Arc<Mutex<AlhazenInner>>,
    frame_source: AlhazenFrameSource,
    audio_output: AudioOutputConfig,
}

impl AlhazenBackend {
    #[cfg(test)]
    pub(crate) fn new() -> (Self, AlhazenFrameSource) {
        Self::with_audio_output(AudioOutputConfig::Disabled)
    }

    pub(crate) fn with_audio_output(audio_output: AudioOutputConfig) -> (Self, AlhazenFrameSource) {
        let frame_source = AlhazenFrameSource::new();
        let backend = Self {
            audio_output,
            inner: Arc::new(Mutex::new(AlhazenInner {
                player: None,
                next_event: None,
                current_path: None,
                require_split_audio: false,
                subtitle: None,
                embedded: None,
                volume: 100.0,
                rate: 1.0,
            })),
            frame_source: frame_source.clone(),
        };
        (backend, frame_source)
    }

    fn config(&self, audio_output: AudioOutputConfig) -> PlayerConfig {
        let max_output_size = self.frame_source.max_output_size();
        let config = PlayerConfig {
            autoplay: false,
            audio_output,
            prefer_hardware: true,
            auto_fallback: true,
            max_output_size,
            // Prefer planar YUV (GPU shader converts directly with 3x lower bandwidth),
            // falling back to BGRA automatically when needed.
            frame_formats: texture_formats(),
            ..Default::default()
        };

        #[cfg(target_os = "linux")]
        let config = {
            let mut config = config;
            self.frame_source.configure_gpu_outputs(&mut config);
            config
        };
        #[cfg(target_os = "macos")]
        let config = macos::prefer_native_small_vp9(config);
        config
    }

    fn open_source_inner(
        &self,
        target: &str,
        autoplay: bool,
        start_ms: Option<u64>,
    ) -> Result<(), PlayerError> {
        self.open_target(
            target,
            None,
            NetworkPlaybackOpts::default(),
            autoplay,
            start_ms,
        )
    }

    fn open_target(
        &self,
        target: &str,
        audio_url: Option<&str>,
        network: NetworkPlaybackOpts,
        autoplay: bool,
        start_ms: Option<u64>,
    ) -> Result<(), PlayerError> {
        let source = if target.split_once("://").is_some_and(|(scheme, _)| {
            scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")
        }) {
            Source::parse(target).map_err(|_| PlayerError::load(Some("invalid remote source")))?
        } else {
            Source::File(PathBuf::from(target))
        };

        let embedded = match &source {
            Source::File(path) => FileRevision::read(path)
                .ok()
                .map(embedded::EmbeddedTracks::new)
                .map(Arc::new),
            _ => None,
        };
        let remote = !matches!(source, Source::File(_));
        let config = self.config(self.audio_output.clone());
        let player = if remote || audio_url.is_some() {
            network::open(source, audio_url, network, config)?
        } else {
            match Player::open(source.clone(), config) {
                Ok(player) => player,
                Err(primary_err) => {
                    tracing::warn!(
                        error = %primary_err,
                        "alhazen open with audio failed; retrying with audio disabled"
                    );
                    Player::open(source, self.config(AudioOutputConfig::Disabled))
                        .map_err(map_engine_error)?
                }
            }
        };

        let events = player.events();
        let player = Arc::new(player);

        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        player.set_volume((guard.volume / 100.0).clamp(0.0, 1.0) as f32);
        player.set_speed(guard.rate.clamp(0.25, 4.0));
        if let Some(ms) = start_ms.filter(|ms| *ms > 0) {
            if player.is_seekable() {
                player.seek(Duration::from_millis(ms));
            }
        }
        if autoplay {
            player.play();
        }
        let stats = player.stats();
        tracing::info!(
            remote,
            split_audio = audio_url.is_some(),
            backend = ?stats.video_backend,
            has_video = player.has_video(),
            has_audio = player.has_audio(),
            duration_ms = player.duration().map(|d| d.as_millis() as u64).unwrap_or(0),
            "alhazen media opened"
        );
        self.frame_source.set_player(Some(player.clone()));
        guard.player = Some(player);
        guard.next_event = Some(Box::new(move || events.try_recv().ok()));
        guard.current_path = (!remote).then(|| target.to_string());
        guard.require_split_audio =
            audio_url.is_some() && !matches!(self.audio_output, AudioOutputConfig::Disabled);
        guard.embedded = embedded;
        // A new media instance must explicitly select its own track, including replay loads.
        guard.subtitle = None;
        Ok(())
    }

    fn embedded(&self) -> Result<Arc<embedded::EmbeddedTracks>, PlayerError> {
        self.inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?
            .embedded
            .clone()
            .ok_or_else(embedded::unsupported)
    }

    fn install_subtitle(&self, selection: Subtitle) -> Result<(), PlayerError> {
        let player = self.current_player()?;
        let track = match &selection {
            Subtitle::Sidecar(revision) => Arc::new(load_sidecar(revision)?),
            Subtitle::Embedded(index) => self.embedded()?.get(*index, &|| false)?,
        };
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        if !guard
            .player
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &player))
        {
            return Err(PlayerError::playback(Some(
                "media changed during subtitle loading",
            )));
        }
        self.suspend_ass();
        guard.subtitle = Some(LoadedSubtitle { selection, track });
        Ok(())
    }

    fn current_player(&self) -> Result<Arc<Player>, PlayerError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        guard
            .player
            .clone()
            .ok_or_else(|| PlayerError::playback(Some("alhazen player not loaded")))
    }
}

fn map_engine_error(error: EngineError) -> PlayerError {
    let details = error.to_string();
    match error {
        EngineError::Unsupported(_)
        | EngineError::UnsupportedContainer
        | EngineError::UnsupportedCodec { .. } => PlayerError::unsupported(Some(&details)),
        _ => PlayerError::load(Some(&details)),
    }
}

/// Keep the revision of the bytes we parsed, even if the path is replaced later.
struct LoadedSubtitle {
    selection: Subtitle,
    track: Arc<DisplaySubtitle>,
}

fn subtitle_error(details: impl ToString) -> PlayerError {
    PlayerError::new(
        crate::PlayerErrorCode::PlaybackError,
        "无法加载字幕，请检查文件是否有效",
        Some(details.to_string()),
    )
}

fn usable(track: &DisplaySubtitle) -> bool {
    !track.text().cues().is_empty() || ass::has_drawing(track)
}

fn load_sidecar(revision: &FileRevision) -> Result<DisplaySubtitle, PlayerError> {
    let path = &revision.canonical;
    let check = || {
        if FileRevision::read(path).map_err(subtitle_error)? != *revision {
            return Err(subtitle_error("subtitle revision changed"));
        }
        Ok(())
    };
    check()?;
    let bytes = std::fs::read(path).map_err(subtitle_error)?;
    check()?;
    let track = DisplaySubtitle::sidecar(bytes);
    if !usable(&track) {
        return Err(subtitle_error("no usable subtitle cues"));
    }
    Ok(track)
}

impl PlaybackBackend for AlhazenBackend {
    fn format_loader(&self) -> Result<crate::backend::FormatLoader, PlayerError> {
        self.quality_loader()
    }

    fn open_media(
        &self,
        target: &str,
        audio_url: Option<&str>,
        network: NetworkPlaybackOpts,
    ) -> Result<(), PlayerError> {
        self.open_target(target, audio_url, network, true, None)
    }

    fn play(&self) -> Result<(), PlayerError> {
        self.current_player()?.play();
        Ok(())
    }

    fn pause(&self) -> Result<(), PlayerError> {
        self.current_player()?.pause();
        Ok(())
    }

    fn stop(&self) -> Result<(), PlayerError> {
        self.frame_source.set_player(None);
        if let Ok(mut guard) = self.inner.lock() {
            guard.player = None;
            guard.next_event = None;
            guard.current_path = None;
            guard.require_split_audio = false;
            guard.embedded = None;
            guard.subtitle = None;
        }
        Ok(())
    }

    fn seek_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        let player = self.current_player()?;
        if !player.is_seekable() {
            return Err(PlayerError::playback(Some("source is not seekable")));
        }
        let target = Duration::from_millis(position_ms);
        self.suspend_ass();
        self.frame_source.track_visual(false);
        player.seek(player.duration().map_or(target, |end| target.min(end)));
        Ok(())
    }

    fn seek_exact_ms(&self, position_ms: u64) -> Result<(), PlayerError> {
        self.seek_ms(position_ms)
    }

    fn set_volume(&self, volume: f64) -> Result<(), PlayerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        guard.volume = volume.clamp(0.0, 100.0);
        if let Some(player) = guard.player.as_ref() {
            player.set_volume((guard.volume / 100.0) as f32);
        }
        Ok(())
    }

    fn set_rate(&self, rate: f64) -> Result<(), PlayerError> {
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        guard.rate = rate.clamp(0.25, 4.0);
        if let Some(player) = guard.player.as_ref() {
            player.set_speed(guard.rate);
        }
        Ok(())
    }

    fn duration_ms(&self) -> Result<u64, PlayerError> {
        let player = self.current_player()?;
        Ok(player.duration().unwrap_or_default().as_millis() as u64)
    }

    fn position_ms(&self) -> Result<u64, PlayerError> {
        let player = self.current_player()?;
        Ok(player.position().as_millis() as u64)
    }

    fn waiting(&self) -> Result<bool, PlayerError> {
        let player = self.current_player()?;
        Ok(matches!(
            player.state(),
            EngineState::Loading | EngineState::Buffering
        ))
    }

    fn paused(&self) -> Result<bool, PlayerError> {
        let player = self.current_player()?;
        Ok(matches!(player.state(), EngineState::Paused))
    }

    fn playback_rate(&self) -> Result<f64, PlayerError> {
        let player = self.current_player()?;
        Ok(player.speed())
    }

    fn eof_reached(&self) -> Result<bool, PlayerError> {
        let player = self.current_player()?;
        Ok(matches!(player.state(), EngineState::Ended))
    }

    fn remote_playback_failed(&self) -> bool {
        self.inner.lock().is_ok_and(|guard| {
            guard.player.as_ref().is_some_and(|player| {
                player.state().is_error() || (guard.require_split_audio && !player.has_audio())
            })
        })
    }

    fn drain_diagnostic_events(&self) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        let Some(next) = guard.next_event.as_ref() else {
            return false;
        };
        let mut interrupted = false;
        while let Some(ev) = next() {
            match ev {
                EngineEvent::Warning(_) if guard.current_path.is_none() => {
                    tracing::warn!("online media warning");
                }
                EngineEvent::Error(_) if guard.current_path.is_none() => {
                    tracing::error!("online media playback failed");
                    interrupted = true;
                }
                EngineEvent::Warning(msg) => {
                    tracing::warn!(warning = %msg, "alhazen engine warning");
                }
                EngineEvent::Error(err) => {
                    tracing::error!(error = %err, "alhazen engine error");
                    interrupted = true;
                }
                EngineEvent::StateChanged(EngineState::Buffering) => {
                    interrupted = true;
                }
                _ => {}
            }
        }
        interrupted
    }

    fn clear_subtitle(&self) -> Result<(), PlayerError> {
        self.suspend_ass();
        self.inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?
            .subtitle = None;
        Ok(())
    }

    fn preload_embedded(
        &self,
        index: i64,
    ) -> Result<Option<crate::backend::SubtitlePreload>, PlayerError> {
        let tracks = self.embedded()?;
        Ok(Some(Box::new(move |cancelled| {
            tracks.get(index, cancelled).map(|_| ())
        })))
    }

    fn set_embedded_subtitle(&self, stream_index: i64) -> Result<(), PlayerError> {
        self.install_subtitle(Subtitle::Embedded(stream_index))
    }

    fn set_external_subtitle(&self, path: &str) -> Result<(), PlayerError> {
        let revision = FileRevision::read(Path::new(path)).map_err(subtitle_error)?;
        self.install_subtitle(Subtitle::Sidecar(revision))
    }

    fn set_embedded_audio(&self, stream_index: i64) -> Result<(), PlayerError> {
        let player = self.current_player()?;
        let stream = usize::try_from(stream_index)
            .ok()
            .and_then(|index| player.streams().get(index))
            .filter(|stream| stream.kind == alhazen_core::demux::StreamKind::Audio)
            .ok_or_else(|| PlayerError::unsupported(Some("invalid audio stream index")))?;
        player.set_audio_track(stream.id).map_err(|error| {
            PlayerError::new(
                crate::PlayerErrorCode::UnsupportedMedia,
                "无法切换到所选音轨，请检查音轨或音频输出",
                Some(error.to_string()),
            )
        })
    }

    fn apply_subtitle_margin(&self, _fullscreen: bool) -> Result<(), PlayerError> {
        Ok(())
    }

    fn set_surface_mode(&self, _fullscreen: bool) -> Result<(), PlayerError> {
        Ok(())
    }

    fn forward_surface_event(&self, _phase: &str, _x: i32, _y: i32) -> Result<(), PlayerError> {
        Ok(())
    }

    fn load_episode(&self, file: &FileRevision, at: u64) -> Result<(), PlayerError> {
        let path = file.canonical.to_string_lossy().into_owned();
        self.open_source_inner(&path, false, Some(at))
    }

    fn episode_ready(&self, file: &FileRevision) -> bool {
        let Ok(guard) = self.inner.lock() else {
            return false;
        };
        let target = file.canonical.to_string_lossy();
        guard.current_path.as_deref() == Some(target.as_ref()) && guard.player.is_some()
    }

    fn replay_tracks(&self) -> Result<Tracks, PlayerError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| PlayerError::internal(Some("alhazen mutex poisoned")))?;
        let audio = guard.player.as_ref().and_then(|player| {
            let id = player.selected_audio_track()?;
            let index = player
                .streams()
                .iter()
                .position(|s| s.id == id && s.kind == alhazen_core::demux::StreamKind::Audio)?;
            i64::try_from(index).ok()
        });
        Ok(Tracks {
            audio,
            subtitle: guard.subtitle.as_ref().map(|s| s.selection.clone()),
            visible: guard.subtitle.is_some(),
        })
    }

    fn restore_tracks(&self, tracks: &Tracks) -> Result<(), PlayerError> {
        if let Some(index) = tracks.audio {
            self.set_embedded_audio(index)?;
        }
        if !tracks.visible {
            return self.clear_subtitle();
        }
        let subtitle = tracks
            .subtitle
            .as_ref()
            .ok_or_else(|| subtitle_error("missing replay subtitle"))?;
        self.select_replay_subtitle(subtitle)
    }

    fn select_replay_subtitle(&self, subtitle: &Subtitle) -> Result<(), PlayerError> {
        self.install_subtitle(subtitle.clone())
    }

    fn is_underlay(&self) -> bool {
        true
    }

    fn suspend_ass(&self) {
        if let Ok(mut slot) = self.frame_source.slot.lock() {
            slot.ass = None;
        }
    }

    fn subtitle_frame(&self, delay_ms: i32, native: bool) -> crate::model::SubtitleFrame {
        let Ok(guard) = self.inner.lock() else {
            return Default::default();
        };
        let (Some(player), Some(subtitle)) = (&guard.player, &guard.subtitle) else {
            return Default::default();
        };
        let at = ass::time(player.position(), delay_ms);
        let shown = if native
            && matches!(
                subtitle.track.as_ref(),
                DisplaySubtitle::Styled { raw: Some(_), .. }
            ) {
            self.frame_source.ass_session(
                &subtitle.track,
                guard.embedded.as_ref().map(|t| &t.file),
                delay_ms,
                at,
            )
        } else {
            self.suspend_ass();
            false
        };
        let Some(at) = at else {
            return Default::default();
        };
        if shown {
            return crate::model::SubtitleFrame {
                native: true,
                ass: None,
                lines: captions::lines(&subtitle.track, at),
            };
        }
        captions::frame(&subtitle.track, at, player.video_size())
    }

    fn shutdown(self: Box<Self>) {
        let _ = self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PlayerErrorCode;
    use std::path::Path;

    const VIDEO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.webm");
    const SRT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.srt");

    #[cfg(target_os = "linux")]
    #[test]
    fn only_request_dmabuf_when_a_renderer_is_attached() {
        let source = AlhazenFrameSource::new();
        let config = || PlayerConfig {
            registry: Some(Arc::new(alhazen_core::backend::Registry::empty())),
            frame_formats: texture_formats(),
            ..Default::default()
        };
        let mut initial = config();
        source.configure_gpu_outputs(&mut initial);
        assert_eq!(
            initial.frame_formats,
            [FrameFormat::Yuv10, FrameFormat::Yuv, FrameFormat::Bgra]
        );
        let dma = alhazen_core::dmabuf::DmaBufImporter::new(|_| None::<()>);
        source.set_gpu_outputs(Some(dma.clone()), None);
        let mut connected = config();
        source.configure_gpu_outputs(&mut connected);
        assert_eq!(
            connected.frame_formats,
            [
                FrameFormat::DmaBuf,
                FrameFormat::Yuv10,
                FrameFormat::Yuv,
                FrameFormat::Bgra
            ]
        );
        let native = alhazen_core::nvdec::NvdecOutput::new(|| |_| None::<()>);
        source.set_gpu_outputs(None, Some(native.clone()));
        let mut n = config();
        source.configure_gpu_outputs(&mut n);
        assert_eq!(
            n.frame_formats,
            [
                FrameFormat::Native,
                FrameFormat::Yuv10,
                FrameFormat::Yuv,
                FrameFormat::Bgra
            ]
        );
        source.set_gpu_outputs(Some(dma), Some(native));
        let mut both = config();
        source.configure_gpu_outputs(&mut both);
        assert_eq!(
            both.frame_formats,
            [
                FrameFormat::DmaBuf,
                FrameFormat::Native,
                FrameFormat::Yuv10,
                FrameFormat::Yuv,
                FrameFormat::Bgra
            ]
        );
        source.set_gpu_outputs(None, None);
        let mut detached = config();
        source.configure_gpu_outputs(&mut detached);
        assert_eq!(detached.frame_formats, initial.frame_formats);
    }

    #[test]
    fn invalid_selections_preserve_the_active_track() {
        let (backend, _) = AlhazenBackend::new();
        backend.open_source_inner(VIDEO, false, None).unwrap();
        backend.set_external_subtitle(SRT).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["开场"]);
        assert_eq!(
            backend.set_embedded_subtitle(9).unwrap_err().code,
            PlayerErrorCode::UnsupportedMedia
        );
        let error = backend.set_external_subtitle(VIDEO).unwrap_err();
        assert!(!error.message.contains(VIDEO));
        assert_eq!(backend.active_subtitle_lines(0), ["开场"]);
        backend.clear_subtitle().unwrap();
        assert!(backend.active_subtitle_lines(0).is_empty());
    }

    #[test]
    fn loading_an_episode_resets_subtitles_and_restore_checks_the_revision() {
        let (backend, _) = AlhazenBackend::new();
        backend.open_source_inner(VIDEO, false, None).unwrap();
        backend.set_external_subtitle(SRT).unwrap();
        let mut saved = backend.replay_tracks().unwrap();
        backend
            .load_episode(&FileRevision::read(Path::new(VIDEO)).unwrap(), 1300)
            .unwrap();
        assert!(backend.active_subtitle_lines(0).is_empty());
        backend.restore_tracks(&saved).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["第二句", "重叠"]);
        backend.clear_subtitle().unwrap();
        let Some(Subtitle::Sidecar(revision)) = &mut saved.subtitle else {
            panic!("missing revision")
        };
        revision.len += 1;
        assert!(backend.restore_tracks(&saved).is_err());
        assert!(backend.active_subtitle_lines(0).is_empty());
    }

    #[test]
    fn webvtt_metadata_never_becomes_dialogue() {
        let (backend, _) = AlhazenBackend::new();
        backend.open_source_inner(VIDEO, false, None).unwrap();
        backend
            .set_external_subtitle(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/seek.vtt"
            ))
            .unwrap();
        let lines = backend.active_subtitle_lines(0);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("开场"));
    }

    #[test]
    fn local_subtitles_use_native_parsers_and_plain_text() {
        let (backend, _) = AlhazenBackend::new();
        backend.open_source_inner(VIDEO, false, None).unwrap();
        backend
            .set_external_subtitle(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/seek.vtt"
            ))
            .unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["开场 & 欢迎"]);
        backend.seek_ms(500).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["开场 & 欢迎", "重叠"]);
        backend.seek_ms(1000).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["重叠"]);
        backend.seek_ms(0).unwrap();
        backend
            .set_external_subtitle(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/seek.ass"
            ))
            .unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["开场\n第二行"]);
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;
    const DUAL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dual-audio.mkv");
    const EAC3: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/eac3_51.mkv");

    fn check_stereo(path: &str, targets: &[u64], video: bool) {
        check_stereo_track(path, targets, video, 0.0001);
    }

    fn check_stereo_track(path: &str, targets: &[u64], video: bool, min_peak: f32) -> u32 {
        let output = alhazen_core::audio::NullOutput::new(48_000, 2);
        let (backend, frames) =
            AlhazenBackend::with_audio_output(AudioOutputConfig::Null(output.clone()));
        backend.open_source_inner(path, false, None).unwrap();
        let player = backend.current_player().unwrap();
        assert!(player.has_audio());
        assert_eq!(player.has_video(), video);
        let selected = player.selected_audio_track().unwrap();
        for (i, &ms) in targets.iter().enumerate() {
            backend.pause().unwrap();
            backend.set_rate(if i == 1 { 1.5 } else { 1.0 }).unwrap();
            backend.seek_ms(ms).unwrap();
            backend.play().unwrap();
            let start = std::time::Instant::now();
            let mut peak = [0.0f32; 2];
            let mut picture = false;
            loop {
                picture |= frames
                    .current_frame()
                    .is_some_and(|frame| frame.pts().as_millis().abs_diff(ms.into()) < 500);
                for [left, right] in output.pull(480).as_chunks::<2>().0 {
                    assert!(left.is_finite() && right.is_finite());
                    peak[0] = peak[0].max(left.abs());
                    peak[1] = peak[1].max(right.abs());
                }
                let position = backend.position_ms().unwrap();
                if position >= ms + 200 && peak.iter().all(|p| *p > min_peak) && (!video || picture)
                {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(20),
                    "target {ms}, position {position}, peaks {peak:?}, picture {picture}"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(player.selected_audio_track(), Some(selected));
        }
        selected
    }

    #[test]
    fn truehd_video_plays_the_expected_track_across_seeks() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/truehd_compat.mkv"
        );
        // Cargo unifies alhazen-core features when media and player are built together.
        use alhazen_core::demux::{Codec, StreamInfo, StreamKind};
        let native = alhazen_core::backend::Registry::empty_with_native()
            .open_audio_decoder(&StreamInfo::new(2, StreamKind::Audio, Codec::TrueHd), None)
            .is_ok();
        // The diagnostic TrueHD signal is only one 16-bit quantization step.
        let (expected, min_peak) = if native { (2, 0.00001) } else { (3, 0.0001) };
        assert_eq!(
            check_stereo_track(path, &[0, 500, 100], true, min_peak),
            expected
        );
    }

    #[test]
    fn eac3_surround_reaches_stereo_after_rate_changes_and_seeks() {
        check_stereo(EAC3, &[0, 1000, 250], false);
    }

    #[test]
    fn alac_and_dts_core_reach_stereo_after_seeks() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/");
        check_stereo(&format!("{dir}alac.m4a"), &[0, 150, 50], false);
        check_stereo(&format!("{dir}dts_core_51.mka"), &[0, 400, 100], false);
    }

    #[test]
    fn dts_hd_core_reaches_stereo_with_video_after_seeks() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/dts_hd_core.mkv"
        );
        check_stereo(path, &[0, 400, 100], true);
    }

    #[test]
    #[ignore = "set DAWNSIGHT_EAC3_VIDEO to a local video with at least 65 seconds of audio"]
    fn local_eac3_video_seeks_with_sound() {
        let path = std::env::var("DAWNSIGHT_EAC3_VIDEO").unwrap();
        check_stereo(&path, &[0, 60_000, 30_000], true);
    }

    #[test]
    #[ignore = "briefly plays DAWNSIGHT_EAC3_VIDEO on the default audio device"]
    fn local_eac3_device_clock_advances() {
        let path = std::env::var("DAWNSIGHT_EAC3_VIDEO").unwrap();
        let (backend, frames) = AlhazenBackend::with_audio_output(AudioOutputConfig::Default);
        backend.set_volume(5.0).unwrap();
        backend
            .open_source_inner(&path, false, Some(50_000))
            .unwrap();
        let player = backend.current_player().unwrap();
        assert!(player.has_audio() && player.has_video());
        backend.play().unwrap();
        let start = std::time::Instant::now();
        let mut picture = false;
        loop {
            picture |= frames.current_frame().is_some();
            assert!(player.has_audio(), "{}", player.debug_snapshot());
            if picture && backend.position_ms().unwrap() >= 50_500 {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "{}",
                player.debug_snapshot()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        backend.pause().unwrap();
        eprintln!("{}", player.debug_snapshot());
    }

    #[test]
    fn switching_audio_preserves_subtitles_and_replay_selection() {
        let out = alhazen_core::audio::NullOutput::new(48_000, 2);
        let (backend, _) = AlhazenBackend::with_audio_output(AudioOutputConfig::Null(out));
        backend.open_source_inner(DUAL, false, Some(2250)).unwrap();
        backend.set_embedded_subtitle(2).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["中文 · 第 2 段"]);
        backend.set_embedded_audio(3).unwrap();
        let selected = backend.replay_tracks().unwrap();
        assert_eq!(selected.audio, Some(3));
        assert_eq!(selected.subtitle, Some(Subtitle::Embedded(2)));
        assert!(backend.paused().unwrap());
        assert_eq!(backend.position_ms().unwrap(), 2250);
        for index in [-1, 0, 2, 7, 42, i64::MAX] {
            assert!(backend.set_embedded_audio(index).is_err());
            assert_eq!(backend.replay_tracks().unwrap(), selected);
        }
        backend.set_embedded_audio(1).unwrap();
        backend.set_embedded_subtitle(4).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["English · Part 2"]);
        backend.restore_tracks(&selected).unwrap();
        assert_eq!(backend.replay_tracks().unwrap(), selected);
        assert_eq!(backend.active_subtitle_lines(0), ["中文 · 第 2 段"]);
        backend.clear_subtitle().unwrap();
        let hidden = backend.replay_tracks().unwrap();
        backend.set_embedded_audio(1).unwrap();
        backend.restore_tracks(&hidden).unwrap();
        assert_eq!(backend.replay_tracks().unwrap(), hidden);
    }

    #[test]
    fn dual_fixture_switches_the_audible_channel_during_playback() {
        let output = alhazen_core::audio::NullOutput::new(48_000, 2);
        let (backend, frames) =
            AlhazenBackend::with_audio_output(AudioOutputConfig::Null(output.clone()));
        backend.open_source_inner(DUAL, false, None).unwrap();
        assert_eq!(backend.duration_ms().unwrap(), 12_000);
        assert_eq!(backend.replay_tracks().unwrap().audio, Some(1));
        backend.set_embedded_subtitle(4).unwrap();
        backend.play().unwrap();
        for (index, channel) in [(1, 0), (3, 1), (1, 0)] {
            backend.set_embedded_audio(index).unwrap();
            let start = std::time::Instant::now();
            loop {
                let _ = frames.current_frame();
                let pcm = output.pull(480);
                assert!(
                    pcm.as_chunks::<2>()
                        .0
                        .iter()
                        .all(|pair| pair[1 - channel].abs() < 0.0001),
                    "old track leaked after selecting {index}"
                );
                if pcm
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .any(|pair| pair[channel].abs() > 0.02)
                {
                    break;
                }
                assert!(
                    start.elapsed() < Duration::from_secs(5),
                    "no sound for stream {index}"
                );
                std::thread::sleep(Duration::from_millis(2));
            }
            assert_eq!(backend.active_subtitle_lines(0), ["English · Part 1"]);
        }
        backend.pause().unwrap();
        backend.seek_ms(1850).unwrap();
        assert!(backend.active_subtitle_lines(0).is_empty());
        backend.seek_ms(10_250).unwrap();
        assert_eq!(backend.active_subtitle_lines(0), ["English · Part 6"]);
        assert_eq!(backend.replay_tracks().unwrap().audio, Some(1));
        let start = std::time::Instant::now();
        loop {
            let _ = output.pull(480);
            if let Some(frame) = frames.current_frame() {
                assert_eq!(frame.size(), (64, 48));
                if frame.pts() == Duration::from_millis(10_200) {
                    break;
                }
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "seek did not produce the expected video frame"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
