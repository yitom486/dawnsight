#![cfg(feature = "alhazen")]

use dawnsight_player::{
    alhazen::AlhazenPlayer, MediaSource, MediaSourceKind, PlayerErrorCode, PlayerState,
};
use std::time::{Duration, Instant};

const VIDEO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.webm");
const SRT: &[u8] = include_bytes!("fixtures/seek.srt");

fn wait_until(mut ready: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !ready() {
        assert!(Instant::now() < deadline, "timed out waiting for playback");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn decoded_frames_and_subtitles_follow_local_seeks() {
    let player = AlhazenPlayer::open(MediaSource::parse(VIDEO).unwrap(), Some(SRT)).unwrap();
    wait_until(|| {
        player
            .current_frame()
            .is_some_and(|frame| frame.size() == (64, 48) && frame.pts().is_zero())
    });
    let (snapshot, cues) = player.sample();
    assert_eq!(snapshot.status, PlayerState::Paused);
    assert_eq!(snapshot.source_kind, Some(MediaSourceKind::Local));
    assert_eq!(snapshot.media_id.as_deref(), Some(VIDEO));
    assert_eq!(snapshot.duration_ms, 2000);
    assert_eq!(cues.collect::<Vec<_>>(), ["开场"]);

    player.set_rate(2.0).unwrap();
    player.seek(1300).unwrap();
    wait_until(|| {
        player
            .current_frame()
            .is_some_and(|frame| frame.pts() == Duration::from_millis(1300))
    });
    let (snapshot, cues) = player.sample();
    assert_eq!(snapshot.current_time_ms, 1300);
    assert_eq!(snapshot.rate, 2.0);
    assert_eq!(cues.collect::<Vec<_>>(), ["第二句", "重叠"]);
    player.seek(1500).unwrap();
    assert_eq!(player.sample().1.collect::<Vec<_>>(), ["第二句"]);
    player.seek(750).unwrap();
    assert_eq!(player.sample().1.next(), None);
    player.seek(0).unwrap();
    assert_eq!(player.sample().1.next(), Some("开场"));
    wait_until(|| {
        player
            .current_frame()
            .is_some_and(|frame| frame.pts().is_zero())
    });
}

#[test]
fn plays_pauses_and_ends_without_a_subtitle_or_device() {
    let player = AlhazenPlayer::open(MediaSource::parse(VIDEO).unwrap(), None).unwrap();
    assert!(player.set_rate(f64::NAN).is_err());
    player.play();
    wait_until(|| {
        player
            .current_frame()
            .is_some_and(|frame| !frame.pts().is_zero())
    });
    player.pause();
    let (paused, cues) = player.sample();
    assert_eq!(paused.status, PlayerState::Paused);
    assert!(paused.current_time_ms > 0);
    assert_eq!(cues.count(), 0);
    player.set_rate(2.0).unwrap();
    player.play();
    wait_until(|| {
        player.current_frame();
        let (snapshot, _) = player.sample();
        assert!(snapshot.error.is_none());
        snapshot.status == PlayerState::Ended
    });
}

#[test]
fn rejects_remote_and_missing_sources_without_exposing_paths() {
    for (input, code) in [
        (
            "https://example.invalid/v",
            PlayerErrorCode::UnsupportedMedia,
        ),
        ("missing-private-video.webm", PlayerErrorCode::LoadError),
    ] {
        let result = AlhazenPlayer::open(MediaSource::parse(input).unwrap(), None);
        let error = result.err().expect("source should fail");
        assert_eq!(error.code, code);
        assert!(!error.message.contains(input));
    }
}
