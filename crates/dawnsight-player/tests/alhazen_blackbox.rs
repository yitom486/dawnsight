//! Deterministic black-box integration gates for Dawnsight's Alhazen playback engine.
//!
//! Runs completely offline without audio hardware or libmpv, exercising the public
//! `PlayerService` contract end-to-end against real decoded frames and container fixtures.

use std::thread::sleep;
use std::time::{Duration, Instant};

use dawnsight_player::{
    service::replay::ReplayAction, AlhazenFrameSource, MediaSource, NetworkPlaybackOpts,
    PlayerErrorCode, PlayerEvent, PlayerService, PlayerState,
};

const VIDEO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.webm");
const SRT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.srt");
const VTT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.vtt");
const ASS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.ass");

fn poll_until(
    player: &mut PlayerService,
    frames: &AlhazenFrameSource,
    timeout: Duration,
    mut done: impl FnMut(&PlayerService, &[PlayerEvent]) -> bool,
) {
    let deadline = Instant::now() + timeout;
    loop {
        let _ = frames.current_frame();
        let events = player.poll_tick();
        if done(player, &events) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for PlayerService condition: {:?}",
            player.snapshot()
        );
        sleep(Duration::from_millis(15));
    }
}

fn issue_ticket(
    player: &mut PlayerService,
    frames: &AlhazenFrameSource,
) -> dawnsight_player::service::replay::Ticket {
    let (epoch, _) = player.local_media().expect("local media bound");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let _ = frames.current_frame();
        let _ = player.poll_tick();
        if let Ok((ticket, _)) = player.replay_ticket(epoch) {
            return ticket;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for replay ticket: {:?}",
            player.snapshot()
        );
        sleep(Duration::from_millis(15));
    }
}

#[test]
fn avc_high10_and_hevc_main10_present_frames_across_paused_seeks() {
    let mut player = PlayerService::new();
    let frames = player.attach_headless_alhazen_backend().unwrap();
    for name in ["h264_10bit.mkv", "hevc_10bit.mp4"] {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        player
            .open_source(
                MediaSource::parse(&path).unwrap(),
                None,
                None,
                None,
                Some(0),
                true,
            )
            .unwrap();
        for ms in [0, 500, 100] {
            if ms != 0 {
                player.seek(ms).unwrap();
            }
            // A new clock position alone does not prove the sought frame was decoded.
            poll_until(&mut player, &frames, Duration::from_secs(10), |p, _| {
                p.snapshot().status == PlayerState::Paused
                    && frames.current_frame().is_some_and(|frame| {
                        frame.size() == (320, 240) && frame.pts() == Duration::from_millis(ms)
                    })
            });
        }
    }
    player.shutdown();
}

#[test]
fn watch_coverage_excludes_seek_skips_and_isolates_replay_spans() {
    let mut player = PlayerService::new();
    let frames = player.attach_headless_alhazen_backend().unwrap();
    player.open(VIDEO.to_string()).unwrap();

    // Advance naturally near the start to build a verified main watch span.
    poll_until(&mut player, &frames, Duration::from_secs(5), |p, _| {
        p.get_duration() >= 2000 && p.get_position() >= 350
    });
    player.pause().unwrap();
    let main_spans = player.take_played_spans();
    assert!(
        main_spans
            .iter()
            .any(|span| !span.replay && span.end_ms > span.start_ms),
        "expected non-replay watch span from normal playback: {main_spans:?}"
    );
    assert!(
        main_spans.iter().all(|span| span.end_ms <= 1200),
        "main watch spans must stay near the played prefix: {main_spans:?}"
    );

    // Seek forward across an unwatched gap and ensure no phantom span bridges the skip.
    player.seek(1400).unwrap();
    poll_until(&mut player, &frames, Duration::from_secs(5), |p, _| {
        p.get_position().abs_diff(1400) < 100
    });
    let gap_spans = player.take_played_spans();
    assert!(
        gap_spans.is_empty(),
        "paused seek across unwatched gap must not fabricate watch coverage: {gap_spans:?}"
    );

    // Run a multi-segment replay and verify spoiler-guard enforcement (range > anchor rejected),
    // replay spans never overwrite main coverage, and rate + paused return state are restored.
    player.set_rate(1.5).unwrap();
    let bad_ticket = issue_ticket(&mut player, &frames);
    assert!(
        player
            .start_replay(bad_ticket, 1000, vec![(800, 1050)])
            .is_err(),
        "replay range extending past the question anchor must be rejected"
    );
    let ticket = issue_ticket(&mut player, &frames);
    let return_at = player.get_position();
    player
        .start_replay(ticket, 1200, vec![(200, 500), (800, 1050)])
        .unwrap();
    assert!(player.replaying());
    poll_until(&mut player, &frames, Duration::from_secs(8), |p, _| {
        !p.replaying()
    });

    assert_eq!(player.get_state(), PlayerState::Paused);
    assert!((player.snapshot().rate - 1.5).abs() < f64::EPSILON);
    assert!(
        player.get_position().abs_diff(return_at) < 120,
        "expected return near {return_at}ms, got {}ms",
        player.get_position()
    );
    let replay_spans = player.take_played_spans();
    assert!(
        replay_spans.iter().all(|span| span.replay),
        "replay playback must only record replay-flagged spans: {replay_spans:?}"
    );
    player.shutdown();
}

#[test]
fn replay_manual_takeover_and_control_actions_respect_user_agency() {
    let mut player = PlayerService::new();
    let frames = player.attach_headless_alhazen_backend().unwrap();
    player
        .open_source(
            MediaSource::parse(VIDEO).unwrap(),
            None,
            None,
            None,
            Some(1500),
            true,
        )
        .unwrap();
    poll_until(&mut player, &frames, Duration::from_secs(5), |p, _| {
        p.get_position().abs_diff(1500) < 100
    });

    // 1. User TakeOver + manual seek cancels replay and must never snap back.
    let ticket = issue_ticket(&mut player, &frames);
    player
        .start_replay(ticket, 1100, vec![(100, 500), (700, 1000)])
        .unwrap();
    let replay_id = player.snapshot().replay.as_ref().unwrap().id;
    player
        .control_replay(replay_id, ReplayAction::TakeOver)
        .unwrap();
    assert!(!player.replaying());
    player.seek(900).unwrap();
    player.pause().unwrap();
    for _ in 0..8 {
        let _ = frames.current_frame();
        let _ = player.poll_tick();
        sleep(Duration::from_millis(20));
    }
    assert!(
        player.get_position().abs_diff(900) < 120,
        "manual seek after takeover must not jump back: {}ms",
        player.get_position()
    );
    // Stale replay id must be rejected.
    assert!(player
        .control_replay(replay_id, ReplayAction::Return)
        .is_err());

    // 2. ReplayAction::Question lands on the question anchor.
    let ticket = issue_ticket(&mut player, &frames);
    player.start_replay(ticket, 1200, vec![(150, 650)]).unwrap();
    let id = player.snapshot().replay.as_ref().unwrap().id;
    player.control_replay(id, ReplayAction::Question).unwrap();
    poll_until(&mut player, &frames, Duration::from_secs(5), |p, _| {
        !p.replaying()
    });
    assert!(player.get_position().abs_diff(1200) < 120);

    // 3. Verified rewatch rejects an interval with an unwatched gap and accepts a covered span.
    let ticket = issue_ticket(&mut player, &frames);
    assert!(player
        .start_verified_rewatch(ticket, 800, vec![(200, 600)], &[(200, 399), (401, 600)])
        .is_err());
    let ticket = issue_ticket(&mut player, &frames);
    player
        .start_verified_rewatch(ticket, 800, vec![(200, 600)], &[(100, 700)])
        .unwrap();
    let id = player.snapshot().replay.as_ref().unwrap().id;
    player.control_replay(id, ReplayAction::Return).unwrap();
    poll_until(&mut player, &frames, Duration::from_secs(5), |p, _| {
        !p.replaying()
    });
    assert!(player.get_position().abs_diff(1200) < 120);
    player.shutdown();
}

#[test]
fn subtitle_formats_error_isolation_and_shutdown_lifecycle() {
    let mut player = PlayerService::new();
    let _frames = player.attach_headless_alhazen_backend().unwrap();
    player
        .open_source(
            MediaSource::parse(VIDEO).unwrap(),
            None,
            None,
            None,
            Some(0),
            true,
        )
        .unwrap();

    // Load SRT, VTT, and ASS sidecars.
    player.set_subtitle("Sidecar", None, Some(SRT)).unwrap();
    assert_eq!(player.active_subtitle_lines(), ["开场"]);

    player.set_subtitle("Sidecar", None, Some(VTT)).unwrap();
    assert_eq!(player.active_subtitle_lines().len(), 1);
    assert!(player.active_subtitle_lines()[0].contains("开场"));

    player.set_subtitle("Sidecar", None, Some(ASS)).unwrap();
    assert_eq!(player.active_subtitle_lines(), ["开场\n第二行"]);

    // Invalid subtitle path must preserve the active track and return a safe Chinese message.
    let missing_path = "/tmp/dawnsight-nonexistent-secret-subtitle-xyz.srt";
    let err = player
        .set_subtitle("Sidecar", None, Some(missing_path))
        .unwrap_err();
    assert!(!err.message.contains(missing_path));
    assert!(err
        .message
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
    assert!(!player.active_subtitle_lines().is_empty());

    // Split playback accepts direct HTTP streams only. Reject manifests before any network I/O.
    let split_err = player
        .open_source_with_network(
            MediaSource::parse("https://example.invalid/video.mp4").unwrap(),
            None,
            Some("137".into()),
            Some("https://example.invalid/audio.mpd?sig=secret".into()),
            None,
            true,
            None,
            NetworkPlaybackOpts::default(),
        )
        .unwrap_err();
    assert_eq!(split_err.code, PlayerErrorCode::UnsupportedMedia);
    assert!(!format!("{split_err:?}").contains("secret"));
    assert!(!split_err.message.to_ascii_lowercase().contains("alhazen"));
    assert!(split_err
        .message
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));

    // Stop + shutdown lifecycle: post-shutdown operations must fail safely.
    player.shutdown();
    assert!(player.is_shutdown());
    assert!(player.attach_headless_alhazen_backend().is_err());
}

#[test]
fn multi_audio_and_cross_episode_replay_blackbox_zero_channel_leak() {
    use alhazen_core::audio::{AudioOutputConfig, NullOutput};
    use dawnsight_core::media_source::FileRevision;
    use dawnsight_player::service::replay::{EpisodeAnchor, EpisodeClip, Subtitle};
    use std::path::Path;

    const DUAL: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/dual-audio.mkv");
    const OTHER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tracks.mp4");

    let output = NullOutput::new(48_000, 2);
    let mut player = PlayerService::new();
    let frames = player
        .attach_alhazen_with_audio(true, AudioOutputConfig::Null(output.clone()))
        .unwrap();
    player
        .open_source(
            MediaSource::parse(DUAL).unwrap(),
            None,
            None,
            None,
            Some(200),
            true,
        )
        .unwrap();
    player.set_subtitle("Embedded", Some(4), None).unwrap();
    assert_eq!(player.active_subtitle_lines(), ["English · Part 1"]);

    // Verify real PCM output switches cleanly between left (stream 1) and right (stream 3).
    player.play().unwrap();
    for (stream_index, active_channel) in [(3u32, 1usize), (1u32, 0usize)] {
        player.set_audio_track(stream_index).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let _ = frames.current_frame();
            let pcm = output.pull(480);
            assert!(
                pcm.as_chunks::<2>()
                    .0
                    .iter()
                    .all(|pair| pair[1 - active_channel].abs() < 0.0001),
                "audio leaked into inactive channel after switching to stream {stream_index}"
            );
            if pcm
                .as_chunks::<2>()
                .0
                .iter()
                .any(|pair| pair[active_channel].abs() > 0.02)
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for PCM on stream {stream_index}"
            );
            sleep(Duration::from_millis(2));
        }
    }

    // Switch to stream 3 + embedded subtitle 2, then run a cross-episode replay into tracks.mp4.
    player.pause().unwrap();
    player.seek(2250).unwrap();
    player.set_audio_track(3).unwrap();
    player.set_subtitle("Embedded", Some(2), None).unwrap();
    assert_eq!(player.active_subtitle_lines(), ["中文 · 第 2 段"]);

    let ticket = issue_ticket(&mut player, &frames);
    let clip = EpisodeClip {
        file: FileRevision::read(Path::new(OTHER)).unwrap(),
        season: 1,
        episode: 2,
        start_ms: 100,
        end_ms: 600,
        subtitle: Subtitle::Embedded(2),
    };
    player
        .start_episode_replay(ticket, EpisodeAnchor::Question(2250), vec![clip])
        .unwrap();

    poll_until(&mut player, &frames, Duration::from_secs(8), |p, _| {
        p.active_subtitle_lines() == ["Second"]
    });
    poll_until(&mut player, &frames, Duration::from_secs(8), |p, _| {
        !p.replaying()
    });

    // Both origin file and original embedded subtitle + audio track must be restored.
    assert_eq!(player.snapshot().current_file.as_deref(), Some(DUAL));
    assert_eq!(player.active_subtitle_lines(), ["中文 · 第 2 段"]);
    player.play().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let _ = frames.current_frame();
        let pcm = output.pull(480);
        assert!(
            pcm.as_chunks::<2>()
                .0
                .iter()
                .all(|pair| pair[0].abs() < 0.0001),
            "left channel leaked; audio stream 3 was not restored after episode replay"
        );
        if pcm
            .as_chunks::<2>()
            .0
            .iter()
            .any(|pair| pair[1].abs() > 0.02)
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for restored right-channel audio after cross-episode replay"
        );
        sleep(Duration::from_millis(2));
    }
    player.shutdown();
}
