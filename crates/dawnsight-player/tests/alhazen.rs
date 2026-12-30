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
fn offset_moves_only_subtitles_and_resets_on_open() {
    let mut p = dawnsight_player::PlayerService::new();
    let _frames = p.attach_alhazen_backend(true).unwrap();
    let open = |p: &mut dawnsight_player::PlayerService| {
        p.open_source(
            MediaSource::parse(VIDEO).unwrap(),
            None,
            None,
            None,
            Some(0),
            true,
        )
        .unwrap();
    };
    open(&mut p);
    p.set_subtitle(
        "Sidecar",
        None,
        Some(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/seek.srt"
        )),
    )
    .unwrap();
    let rev = p.snapshot().revision;
    assert_eq!(p.active_subtitle_lines(), ["开场"]);
    p.set_subtitle_delay(rev, 200).unwrap();
    assert!(p.active_subtitle_lines().is_empty());
    p.seek(600).unwrap();
    assert_eq!(p.active_subtitle_lines(), ["开场"]);
    let current = p.snapshot().revision;
    p.set_subtitle_delay(current, -700).unwrap();
    assert_eq!(p.active_subtitle_lines(), ["第二句", "重叠"]);
    assert_eq!(p.get_position(), 600);
    assert!(p.set_subtitle_delay(current, 10001).is_err());
    open(&mut p);
    assert!(p.set_subtitle_delay(current, -400).is_err());
    assert_eq!(p.snapshot().subtitle_delay_ms, 0);
    p.shutdown();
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

#[test]
fn service_publishes_only_verified_subtitle_changes_during_replay() {
    use dawnsight_player::{PlayerEvent, PlayerService};
    let mut service = PlayerService::new();
    let frames = service.attach_alhazen_backend(true).unwrap();
    service
        .open_source(
            MediaSource::parse(VIDEO).unwrap(),
            None,
            None,
            None,
            Some(1300),
            true,
        )
        .unwrap();
    service
        .set_subtitle(
            "Sidecar",
            None,
            Some(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/seek.srt"
            )),
        )
        .unwrap();
    service.seek(1300).unwrap();
    assert_eq!(service.active_subtitle_lines(), ["第二句", "重叠"]);
    assert!(!service
        .poll_tick()
        .iter()
        .any(|event| matches!(event, PlayerEvent::SubtitlesChanged { .. })));

    let (epoch, _) = service.local_media().unwrap();
    assert_eq!(service.control_epoch(VIDEO), Some(epoch));
    let mut ticket = None;
    wait_until(|| {
        let _ = frames.current_frame();
        ticket = service.replay_ticket(epoch).ok();
        ticket.is_some()
    });
    service
        .start_replay(ticket.unwrap().0, 1300, vec![(0, 500)])
        .unwrap();
    assert_eq!(service.control_epoch(VIDEO), None);
    assert!(service.active_subtitle_lines().is_empty());
    wait_until(|| {
        let _ = frames.current_frame();
        service.poll_tick().iter().any(
            |event| matches!(event, PlayerEvent::SubtitlesChanged { lines, .. } if lines == &["开场"]),
        )
    });
    wait_until(|| {
        let _ = frames.current_frame();
        service.poll_tick().iter().any(|event| {
            matches!(event, PlayerEvent::SubtitlesChanged { lines, .. } if lines == &["第二句", "重叠"])
        })
    });
    assert!(!service.replaying());
    assert_eq!(service.control_epoch(VIDEO), Some(epoch));
    service.set_subtitle("None", None, None).unwrap();
    assert!(service.poll_tick().iter().any(
        |event| matches!(event, PlayerEvent::SubtitlesChanged { lines, .. } if lines.is_empty())
    ));
    service.shutdown();
}

#[test]
fn embedded_tracks_follow_file_order_and_preserve_the_previous_selection_on_error() {
    use dawnsight_player::PlayerService;
    for name in ["tracks.mkv", "tracks.mp4"] {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let mut service = PlayerService::new();
        let frames = service.attach_alhazen_backend(true).unwrap();
        service
            .open_source(
                MediaSource::parse(&path).unwrap(),
                None,
                None,
                None,
                Some(250),
                true,
            )
            .unwrap();
        wait_until(|| frames.current_frame().is_some());
        for (index, text) in [(1, "First"), (2, "Second"), (1, "First")] {
            service.set_subtitle("Embedded", Some(index), None).unwrap();
            assert_eq!(
                service.active_subtitle_lines(),
                [text],
                "{name} stream {index}"
            );
        }
        for index in [0, 3, 42, u32::MAX] {
            let err = service
                .set_subtitle("Embedded", Some(index), None)
                .unwrap_err();
            assert_eq!(err.code, PlayerErrorCode::UnsupportedMedia);
            assert_eq!(service.active_subtitle_lines(), ["First"]);
        }
        service.seek(1000).unwrap();
        assert!(service.active_subtitle_lines().is_empty());
        service.seek(100).unwrap();
        assert_eq!(service.active_subtitle_lines(), ["First"]);
        service.set_subtitle("None", None, None).unwrap();
        assert!(service.active_subtitle_lines().is_empty());
        service.shutdown();
    }
}

#[test]
fn late_subtitle_jobs_cannot_override_a_new_choice_or_media() {
    use dawnsight_player::PlayerService;
    let mut player = PlayerService::new();
    let _frames = player.attach_alhazen_backend(true).unwrap();
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tracks.mkv");
    let open = |player: &mut PlayerService| {
        player
            .open_source(
                MediaSource::parse(path).unwrap(),
                None,
                None,
                None,
                Some(200),
                true,
            )
            .unwrap();
    };
    open(&mut player);
    // An invalid index would error if the obsolete job actually ran.
    let skipped = player.prepare_embedded_subtitle(u32::MAX).unwrap();
    let old = player.prepare_embedded_subtitle(1).unwrap();
    assert!(player.apply_embedded_subtitle(skipped().unwrap()).is_err());
    let new = player.prepare_embedded_subtitle(2).unwrap();
    player.apply_embedded_subtitle(new().unwrap()).unwrap();
    assert!(player.apply_embedded_subtitle(old().unwrap()).is_err());
    assert_eq!(player.active_subtitle_lines(), ["Second"]);
    let pending = player.prepare_embedded_subtitle(1).unwrap();
    player.set_subtitle("None", None, None).unwrap();
    assert!(player.apply_embedded_subtitle(pending().unwrap()).is_err());
    let pending = player.prepare_embedded_subtitle(2).unwrap();
    open(&mut player);
    assert!(player.apply_embedded_subtitle(pending().unwrap()).is_err());
    assert!(player.active_subtitle_lines().is_empty());
    assert!(player.set_subtitle_track(1 + (1_i64 << 32)).is_err());
    player.shutdown();
}

#[test]
fn episode_replay_restores_the_original_embedded_track() {
    use dawnsight_core::media_source::FileRevision;
    use dawnsight_player::{
        service::replay::{EpisodeAnchor, EpisodeClip, Subtitle},
        PlayerService,
    };
    let mut player = PlayerService::new();
    let frames = player.attach_alhazen_backend(true).unwrap();
    let origin = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tracks.mkv");
    let other = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tracks.mp4");
    player
        .open_source(
            MediaSource::parse(origin).unwrap(),
            None,
            None,
            None,
            Some(250),
            true,
        )
        .unwrap();
    player.set_subtitle("Embedded", Some(1), None).unwrap();
    let (epoch, _) = player.local_media().unwrap();
    let mut ticket = None;
    wait_until(|| {
        let _ = frames.current_frame();
        ticket = player.replay_ticket(epoch).ok();
        ticket.is_some()
    });
    let clip = EpisodeClip {
        file: FileRevision::read(std::path::Path::new(other)).unwrap(),
        season: 1,
        episode: 2,
        start_ms: 100,
        end_ms: 600,
        subtitle: Subtitle::Embedded(2),
    };
    player
        .start_episode_replay(ticket.unwrap().0, EpisodeAnchor::Question(250), vec![clip])
        .unwrap();
    assert!(player.active_subtitle_lines().is_empty());
    wait_until(|| {
        let _ = frames.current_frame();
        player.poll_tick();
        player.active_subtitle_lines() == ["Second"]
    });
    wait_until(|| {
        let _ = frames.current_frame();
        player.poll_tick();
        !player.replaying()
    });
    assert_eq!(player.active_subtitle_lines(), ["First"]);
    assert_eq!(player.snapshot().current_file.as_deref(), Some(origin));
    player.shutdown();
}

#[test]
fn long_subtitle_track_matches_linear_lookup_across_reverse_seeks() {
    use alhazen_core::subtitle::SubtitleTrack;
    use std::fmt::Write;

    let mut vtt = String::from("WEBVTT\n\n");
    for i in 0..20_000u64 {
        let (h, m, s) = (i / 3600, i / 60 % 60, i % 60);
        writeln!(
            vtt,
            "{h:02}:{m:02}:{s:02}.000 --> {h:02}:{m:02}:{s:02}.900\n第 {i} 句\n"
        )
        .unwrap();
    }
    vtt.push_str("02:59:59.800 --> 03:00:03.000\n跨小时重叠\n");
    let track = SubtitleTrack::parse_bytes(vtt.as_bytes());
    assert_eq!(track.cues().len(), 20_001);
    assert!(track.skipped().is_empty());
    for t in [
        19_999_899, 19_999_900, 10_800_900, 10_800_000, 10_799_899, 0, 900, 10_803_000,
    ] {
        let time = Duration::from_millis(t);
        let expected = track
            .cues()
            .iter()
            .filter(|cue| cue.start <= time && time < cue.end);
        assert!(
            track.active_at(time).eq(expected),
            "wrong active cues at {t}ms"
        );
    }
}
