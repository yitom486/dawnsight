use std::sync::Arc;

use alhazen_core::{
    backend::{Backend, NativeBackend, Registry},
    decode::VideoDecoder,
    demux::{ContainerFormat, Demuxer, StreamInfo},
    hw::select,
    source::MediaSource,
    Error, OutputPrefs, PlayerConfig, Result,
};

// VideoToolbox can accept a small VP9 stream and fail on its first keyframe.
// Route per stream so HLS format changes can return to hardware decoding.
pub(super) fn prefer_native_small_vp9(mut config: PlayerConfig) -> PlayerConfig {
    let registry = config.registry.get_or_insert_with(|| {
        Arc::new(Registry::with_options(
            &config.ffmpeg,
            config.prefer_hardware,
        ))
    });
    Arc::make_mut(registry).register(Arc::new(SmallVp9));
    config
}

struct SmallVp9;

impl Backend for SmallVp9 {
    fn name(&self) -> &'static str {
        "native-small-vp9"
    }

    fn priority(&self) -> i32 {
        select::priority(true) + 1
    }

    fn supports_container(&self, _: ContainerFormat) -> bool {
        false
    }

    fn open_demuxer(
        &self,
        _: ContainerFormat,
        _: Box<dyn MediaSource>,
    ) -> Result<Box<dyn Demuxer>> {
        Err(Error::UnsupportedContainer)
    }

    fn supports_video(&self, stream: &StreamInfo) -> bool {
        dawnsight_media::alhazen_video::prefer_native_vp9(stream)
    }

    fn open_video_decoder(
        &self,
        stream: &StreamInfo,
        threads: usize,
        prefs: OutputPrefs,
    ) -> Result<Box<dyn VideoDecoder>> {
        NativeBackend.open_video_decoder(stream, threads, prefs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alhazen_backend::AlhazenBackend;
    use alhazen_core::{
        audio::AudioOutputConfig,
        demux::{Codec, StreamKind},
        Player, Source,
    };

    #[test]
    fn only_known_small_vp9_uses_the_override() {
        let mut stream = StreamInfo::new(1, StreamKind::Video, Codec::Vp9);
        for (width, height) in [(64, 48), (127, 256), (256, 127)] {
            (stream.width, stream.height) = (width, height);
            assert!(SmallVp9.supports_video(&stream));
        }
        for (width, height) in [(0, 96), (96, 0), (128, 128), (1920, 1080)] {
            (stream.width, stream.height) = (width, height);
            assert!(!SmallVp9.supports_video(&stream));
        }
        (stream.width, stream.height) = (64, 48);
        for codec in [Codec::H264, Codec::Hevc, Codec::Av1] {
            stream.codec = codec;
            assert!(!SmallVp9.supports_video(&stream));
        }
        let audio = StreamInfo::new(2, StreamKind::Audio, Codec::Aac);
        assert!(!SmallVp9.supports_audio(&audio));
        assert!(!SmallVp9.supports_container(ContainerFormat::Mp4));
    }

    #[test]
    fn hls_segment_uses_native_vp9_and_keeps_fallbacks() -> Result<()> {
        let (backend, _) = AlhazenBackend::new();
        let config = backend.config(AudioOutputConfig::Disabled);
        #[cfg(not(target_os = "macos"))]
        let config = prefer_native_small_vp9(config);
        assert!(config.auto_fallback);
        let registry = config.registry.as_ref().unwrap();
        assert!(registry.names().contains(&NativeBackend.name()));
        assert!(SmallVp9.priority() > select::priority(true));
        #[cfg(target_os = "macos")]
        assert!(registry.names().contains(&"videotoolbox"));
        let segment = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tracks.mp4");
        let player = Player::open(Source::File(segment.into()), config)?;
        assert_eq!(player.stats().video_backend, Some(SmallVp9.name()));
        Ok(())
    }
}
