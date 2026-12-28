use super::*;
use crate::alhazen_backend::network::direct_http;
use alhazen_core::demux::Codec;
use alhazen_core::Source;

struct Input {
    times: &'static [u64],
    index: usize,
    fail_seek: bool,
}

impl Demuxer for Input {
    fn streams(&self) -> &[StreamInfo] {
        &[]
    }

    fn next_packet(&mut self) -> alhazen_core::Result<Option<Packet>> {
        let Some(&ms) = self.times.get(self.index) else {
            return Ok(None);
        };
        self.index += 1;
        Ok(Some(Packet {
            stream: 42,
            pts: Duration::from_millis(ms),
            keyframe: true,
            data: vec![],
            generation: 0,
        }))
    }

    fn seek(&mut self, target: Duration) -> alhazen_core::Result<Duration> {
        if self.fail_seek {
            return Err(Error::Seek("test seek failure".into()));
        }
        self.index = self
            .times
            .iter()
            .position(|&ms| Duration::from_millis(ms) >= target)
            .unwrap_or(self.times.len());
        Ok(target)
    }

    fn video_seek_floor(&self, stream: u32, target: Duration) -> Option<Duration> {
        (stream == 42).then_some(target)
    }
}

fn track(kind: StreamKind, times: &'static [u64], fail_seek: bool) -> Track {
    Track {
        input: Box::new(Input {
            times,
            index: 0,
            fail_seek,
        }),
        info: StreamInfo::new(
            42,
            kind,
            if kind == StreamKind::Audio {
                Codec::Opus
            } else {
                Codec::Vp9
            },
        ),
        seekable: true,
        pending: None,
        ended: false,
    }
}

fn drain(pair: &mut Pair) -> Vec<(u32, u128)> {
    let mut out = Vec::new();
    while let Some(p) = pair.next_packet().unwrap() {
        out.push((p.stream, p.pts.as_millis()));
    }
    out
}

#[test]
fn distinct_ids_keep_decode_order_and_both_tails() {
    let mut pair = Pair::new(
        track(StreamKind::Video, &[0, 80, 40, 120], false),
        track(StreamKind::Audio, &[0, 25, 50, 75, 100, 125], false),
    );
    assert_eq!(
        pair.streams().iter().map(|s| s.id).collect::<Vec<_>>(),
        [VIDEO, AUDIO]
    );
    assert_eq!(
        drain(&mut pair),
        [
            (AUDIO, 0),
            (VIDEO, 0),
            (AUDIO, 25),
            (AUDIO, 50),
            (AUDIO, 75),
            (VIDEO, 80),
            (VIDEO, 40),
            (AUDIO, 100),
            (VIDEO, 120),
            (AUDIO, 125)
        ]
    );
    pair.seek(Duration::ZERO).unwrap();
    assert_eq!(pair.next_packet().unwrap().unwrap().stream, AUDIO);
    // The prefetched video at 0 must be gone after the seek.
    let target = Duration::from_millis(100);
    pair.seek(target).unwrap();
    assert_eq!(pair.video_seek_floor(VIDEO, target), Some(target));
    assert_eq!(pair.video_seek_floor(AUDIO, target), None);
    assert_eq!(drain(&mut pair), [(AUDIO, 100), (VIDEO, 120), (AUDIO, 125)]);
}

#[test]
fn any_seek_failure_is_a_pipeline_error() {
    for fail_video in [true, false] {
        let mut pair = Pair::new(
            track(StreamKind::Video, &[0, 40], fail_video),
            track(StreamKind::Audio, &[0], !fail_video),
        );
        assert!(matches!(pair.seek(Duration::ZERO), Err(Error::Seek(_))));
    }
}

#[test]
fn never_pair_a_local_file_manifest_or_credentialed_url() {
    // A local file URL must include the volume on Windows. Exercise the
    // resource policy only after Alhazen has recognized a valid file source.
    let local = url::Url::from_file_path(std::env::temp_dir().join("private track.mp4")).unwrap();
    assert!(matches!(Source::parse(local.as_str()), Ok(Source::File(_))));
    for url in [
        local.as_str(),
        "https://cdn.invalid/playlist.m3u8",
        "https://cdn.invalid/movie.mpd?sig=secret",
        "https://test:secret@cdn.invalid/track.m4a",
    ] {
        let err = direct_http(Source::parse(url).unwrap()).unwrap_err();
        assert_eq!(err.code, PlayerErrorCode::UnsupportedMedia);
        assert!(!format!("{err:?}").contains("secret"));
    }
    assert!(!format!("{:?}", map_error(Error::Http("secret".into()))).contains("secret"));
}
