//! Deterministic signed URLs on loopback. No external network or audio device.
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use alhazen_core::audio::{AudioOutputConfig, NullOutput};
use dawnsight_media::alhazen_audio::encode_wav_pcm16_mono;
use dawnsight_player::{MediaSource, NetworkPlaybackOpts, PlayerEvent, PlayerService, PlayerState};

// The production cap intentionally rejects repeated concurrent open attempts.
static HTTP_PAIR: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serve(bytes: Vec<u8>, range: bool) -> String {
    serve_checked(bytes, range, |_| true)
}

fn serve_checked(
    bytes: Vec<u8>,
    range: bool,
    accept: impl Fn(&str) -> bool + Send + 'static,
) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/stream?sig=private",
        listener.local_addr().unwrap()
    );
    listener.set_nonblocking(true).unwrap();
    thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            let Ok((mut socket, _)) = listener.accept() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut request = String::new();
            while !request.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut request).unwrap() > 0);
            }
            assert!(request.starts_with("GET /stream?sig=private "));
            if !accept(&request.to_ascii_lowercase()) {
                write!(
                    socket,
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
                .unwrap();
                break;
            }
            let status = if range {
                format!(
                    "206 Partial Content\r\nContent-Range: bytes 0-{}/{}",
                    bytes.len() - 1,
                    bytes.len()
                )
            } else {
                "200 OK".into()
            };
            write!(
                socket,
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                bytes.len()
            )
            .unwrap();
            socket.write_all(&bytes).unwrap();
            break;
        }
    });
    url
}

fn video() -> String {
    serve(include_bytes!("fixtures/seek.webm").to_vec(), true)
}

#[test]
fn signed_direct_tracks_share_one_clock_and_seek_together() {
    let output = NullOutput::new(8_000, 1);
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let mut player = PlayerService::new();
    let frames = player
        .attach_alhazen_with_audio(false, AudioOutputConfig::Null(output.clone()))
        .unwrap();
    // Opposite polarities in the two seconds identify stale pre-seek audio.
    let mut samples = vec![0.25; 16_000];
    samples[8_000..].fill(-0.25);
    let audio = serve(encode_wav_pcm16_mono(&samples, 8_000).unwrap(), true);
    let (snapshot, _) = player
        .open_source(
            MediaSource::parse("https://example.invalid/page").unwrap(),
            Some(video()),
            Some("137".into()),
            Some(audio),
            None,
            false,
        )
        .unwrap();
    assert_eq!(
        snapshot.current_file.as_deref(),
        Some("https://example.invalid/page")
    );
    assert!(!serde_json::to_string(&snapshot)
        .unwrap()
        .contains("private"));
    for (at, sign) in [(0, 1.0), (1200, -1.0), (200, 1.0)] {
        if at > 0 {
            player.seek(at).unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut heard = false;
        let mut seen = false;
        loop {
            if let Some(frame) = frames.current_frame() {
                seen |= frame.pts().as_millis().abs_diff(u128::from(at)) <= 100;
            }
            let pcm = output.pull(80);
            heard |= pcm.iter().any(|sample| sign * sample > 0.1);
            player.poll_tick();
            assert_ne!(player.snapshot().status, PlayerState::Error);
            if heard && seen && player.get_position() > at {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "at {at}: heard={heard}, seen={seen}"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    // A device loss must reach the UI instead of continuing without sound.
    output.simulate_device_loss();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let events = player.poll_tick();
        if events
            .iter()
            .any(|e| matches!(e, PlayerEvent::Error { .. }))
        {
            assert_eq!(player.snapshot().status, PlayerState::Error);
            assert!(!serde_json::to_string(&events).unwrap().contains("private"));
            break;
        }
        assert!(Instant::now() < deadline, "missing audio loss error");
        thread::sleep(Duration::from_millis(5));
    }
    player.shutdown();
}

#[test]
fn no_silent_success_when_audio_url_returns_video() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let mut player = PlayerService::new();
    player.attach_headless_alhazen_backend().unwrap();
    let error = player
        .open_source(
            MediaSource::parse("https://example.invalid/page").unwrap(),
            Some(video()),
            None,
            Some(video()),
            None,
            false,
        )
        .unwrap_err();
    assert_eq!(player.snapshot().status, PlayerState::Error);
    assert!(!format!("{error:?}").contains("private"));
}

#[test]
fn one_unseekable_leg_disables_seeking_the_pair() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let mut player = PlayerService::new();
    player.attach_headless_alhazen_backend().unwrap();
    let audio = serve(
        encode_wav_pcm16_mono(&vec![0.25; 16_000], 8_000).unwrap(),
        false,
    );
    player
        .open_source(
            MediaSource::parse("https://example.invalid/page").unwrap(),
            Some(video()),
            None,
            Some(audio),
            None,
            false,
        )
        .unwrap();
    assert!(player.seek(750).is_err());
    player.shutdown();
}

#[test]
fn progressive_and_paired_streams_only_send_their_own_resolver_hints() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    for paired in [false, true] {
        let mut player = PlayerService::new();
        player.attach_headless_alhazen_backend().unwrap();
        let video = serve_checked(
            include_bytes!("fixtures/seek.webm").to_vec(),
            true,
            |headers| {
                headers.contains("\r\nuser-agent: private-video\r\n")
                    && headers.contains("\r\nreferer: http://video.invalid/\r\n")
                    && !headers.contains("private-audio")
                    && !headers.contains("private-page")
            },
        );
        let audio = paired.then(|| {
            serve_checked(
                encode_wav_pcm16_mono(&vec![0.25; 16_000], 8_000).unwrap(),
                true,
                |headers| {
                    headers.contains("\r\nuser-agent: private-audio\r\n")
                        && headers.contains("\r\nreferer: http://audio.invalid/\r\n")
                        && !headers.contains("private-video")
                        && !headers.contains("private-page")
                },
            )
        });
        let opts = NetworkPlaybackOpts {
            referrer: Some("http://video.invalid/watch?private-page".into()),
            user_agent: Some("private-video".into()),
            audio_referrer: Some("http://audio.invalid/watch?private-page".into()),
            audio_user_agent: Some("private-audio".into()),
            ..Default::default()
        };
        let (snapshot, events) = player
            .open_source_with_network(
                MediaSource::parse("https://example.invalid/watch").unwrap(),
                Some(video),
                Some("hd".into()),
                audio,
                None,
                false,
                None,
                opts,
            )
            .unwrap();
        assert!(!serde_json::to_string(&(snapshot, events))
            .unwrap()
            .contains("private"));
        player.shutdown();
    }
}

#[test]
fn public_hls_resolves_relative_media_without_direct_file_credentials() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let target = format!(
        "http://{}/live/main.m3u8?sig=private",
        listener.local_addr().unwrap()
    );
    let (stop, stopped) = std::sync::mpsc::channel();
    let server = thread::spawn(move || {
        let first_segment_deadline = Instant::now() + Duration::from_secs(10);
        let playlist = b"#EXTM3U\n#EXT-X-TARGETDURATION:2\n#EXTINF:2,\npart.mp4\n#EXT-X-ENDLIST\n";
        // Alhazen inspects the initial playlist, then loads the chosen rendition.
        let mut playlists = 0;
        let mut segments = 0;
        // A decoder fallback or a seek can fetch the same segment again.
        // Enforce the credential policy on every request until shutdown.
        loop {
            assert!(
                segments > 0 || Instant::now() < first_segment_deadline,
                "HLS did not fetch the media segment"
            );
            let Ok((mut socket, _)) = listener.accept() else {
                match stopped.recv_timeout(Duration::from_millis(5)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                    _ => return (playlists, segments),
                }
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut reader = BufReader::new(&socket);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(reader.read_line(&mut headers).unwrap() > 0);
            }
            assert!(!headers.contains("private-agent"));
            assert!(!headers.to_ascii_lowercase().contains("\r\ncookie:"));
            let is_media = headers.starts_with("GET /live/part.mp4 ");
            let body: &[u8] = if is_media {
                segments += 1;
                include_bytes!("fixtures/tracks.mp4")
            } else {
                assert!(headers.starts_with("GET /live/main.m3u8?sig=private "));
                playlists += 1;
                playlist
            };
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            )
            .unwrap();
            socket.write_all(body).unwrap();
        }
    });

    let mut player = PlayerService::new();
    let frames = player
        .attach_alhazen_with_audio(false, AudioOutputConfig::Disabled)
        .unwrap();
    let opts = NetworkPlaybackOpts {
        user_agent: Some("private-agent".into()),
        ..Default::default()
    };
    let (snapshot, events) = player
        .open_source_with_network(
            MediaSource::parse("https://example.invalid/watch").unwrap(),
            Some(target),
            None,
            None,
            None,
            false,
            None,
            opts,
        )
        .unwrap();
    assert_eq!(snapshot.duration_ms, 2000);
    assert!(!serde_json::to_string(&(snapshot, events))
        .unwrap()
        .contains("private"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while frames.current_frame().is_none() {
        player.poll_tick();
        assert_ne!(player.snapshot().status, PlayerState::Error);
        assert!(Instant::now() < deadline, "missing HLS frame");
        thread::sleep(Duration::from_millis(5));
    }
    player.pause().unwrap();
    player.seek(1_000).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !frames
        .current_frame()
        .is_some_and(|f| f.pts() == Duration::from_secs(1))
    {
        player.poll_tick();
        assert_ne!(player.snapshot().status, PlayerState::Error);
        assert!(Instant::now() < deadline, "missing HLS frame after seek");
        thread::sleep(Duration::from_millis(5));
    }
    player.shutdown();
    stop.send(()).unwrap();
    let (playlists, segments) = server.join().unwrap();
    assert!(playlists > 0);
    assert!(segments >= 2, "HLS seek did not fetch the segment again");
}

fn online_session() -> (PlayerService, dawnsight_player::AlhazenFrameSource) {
    let mut player = PlayerService::new();
    let frames = player
        .attach_alhazen_with_audio(true, AudioOutputConfig::Disabled)
        .unwrap();
    player
        .open_source(
            MediaSource::parse("https://example.invalid/watch").unwrap(),
            Some(video()),
            Some("start".into()),
            None,
            None,
            false,
        )
        .unwrap();
    player.pause().unwrap();
    player.seek(800).unwrap();
    player.set_rate(1.5).unwrap();
    let snap = player.set_volume(42.0).unwrap();
    player.set_subtitle_delay(snap.revision, 375).unwrap();
    (player, frames)
}

#[test]
fn quality_failure_preserves_playback_and_a_retry_keeps_the_user_settings() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let (mut player, frames) = online_session();
    let original = player.snapshot();
    for target in [
        serve(b"not media".to_vec(), true),
        serve(include_bytes!("fixtures/seek.webm").to_vec(), false),
        serve_checked(include_bytes!("fixtures/seek.webm").to_vec(), true, |_| {
            false
        }),
    ] {
        let request = player.begin_format_switch("hd").unwrap().unwrap();
        let Err(error) = request.prepare(&target, None, NetworkPlaybackOpts::default()) else {
            panic!("invalid candidate must not replace playback");
        };
        assert!(!format!("{error:?}").contains("private"));
        assert_eq!(
            serde_json::to_value(player.snapshot()).unwrap(),
            serde_json::to_value(&original).unwrap()
        );
        assert!(frames.has_media());
    }
    let pending = player.begin_format_switch("hd").unwrap().unwrap();
    let ready = pending
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    // Changing volume while a response is pending should not revert to 42.
    player.set_volume(51.0).unwrap();
    let selected = player.finish_format_switch(ready).unwrap();
    assert_eq!(selected.current_file, original.current_file);
    assert_eq!(selected.media_id, original.media_id);
    assert_eq!(selected.revision, original.revision + 1);
    assert_eq!(selected.status, PlayerState::Paused);
    assert_eq!(selected.current_time_ms, 800);
    assert_eq!(selected.subtitle_delay_ms, 375);
    assert_eq!((selected.rate, selected.volume), (1.5, 51.0));
    assert_eq!(selected.playback_format_id.as_deref(), Some("hd"));
    assert!(player.begin_format_switch("hd").unwrap().is_none());
    assert!(frames.current_frame().is_some());
    player.play().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while player.get_position() < 920 {
        player.poll_tick();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let pending = player.begin_format_switch("sd").unwrap().unwrap();
    let ready = pending
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    let selected = player.finish_format_switch(ready).unwrap();
    assert!(selected.current_time_ms >= 920);
    assert_eq!(selected.status, PlayerState::Playing);
    player.shutdown();
}

#[test]
fn superseded_quality_switch_cannot_undo_seek_stop_or_newer_request() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let (mut player, frames) = online_session();
    let prepare = |player: &mut PlayerService| {
        player
            .begin_format_switch("hd")
            .unwrap()
            .unwrap()
            .prepare(&video(), None, NetworkPlaybackOpts::default())
            .unwrap()
    };
    let stale = prepare(&mut player);
    player.seek(500).unwrap();
    assert!(player.finish_format_switch(stale).is_err());
    assert_eq!(player.get_position(), 500);
    let stale = prepare(&mut player);
    let pending = player.begin_format_switch("sd").unwrap().unwrap();
    assert!(player.finish_format_switch(stale).is_err());
    assert_eq!(
        player.snapshot().playback_format_id.as_deref(),
        Some("start")
    );
    let stale = pending
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    player.stop().unwrap();
    assert!(player.finish_format_switch(stale).is_err());
    assert!(!frames.has_media());
    assert_eq!(player.get_state(), PlayerState::Idle);

    let (mut player, _) = online_session();
    let stale = prepare(&mut player);
    player
        .open_source(
            MediaSource::parse("https://example.invalid/another").unwrap(),
            Some(video()),
            Some("other".into()),
            None,
            None,
            true,
        )
        .unwrap();
    assert!(player.finish_format_switch(stale).is_err());
    assert_eq!(
        player.snapshot().playback_format_id.as_deref(),
        Some("other")
    );
    assert_eq!(
        player.snapshot().current_file.as_deref(),
        Some("https://example.invalid/another")
    );
    player.shutdown();
}

#[test]
fn only_the_requesting_player_can_activate_a_prepared_stream() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let (mut first, _) = online_session();
    let (mut second, _) = online_session();
    let pending = first.begin_format_switch("hd").unwrap().unwrap();
    let other = second.begin_format_switch("hd").unwrap().unwrap();
    let ready = pending
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    assert_eq!(first.snapshot().revision, second.snapshot().revision);
    assert!(second.finish_format_switch(ready).is_err());
    assert_eq!(
        first.snapshot().playback_format_id.as_deref(),
        Some("start")
    );
    assert_eq!(
        second.snapshot().playback_format_id.as_deref(),
        Some("start")
    );
    // A rejected foreign request must not invalidate the service's own ticket.
    let ready = other
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    second.finish_format_switch(ready).unwrap();
    let pending = first.begin_format_switch("hd").unwrap().unwrap();
    first.seek(120).unwrap();
    assert!(pending
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .is_err());
    first.shutdown();
    second.shutdown();
}

#[test]
fn imported_login_is_scoped_to_the_real_page_and_never_enters_events() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let cookie_file =
        std::env::temp_dir().join(format!("dawnsight-test-{}-cookies.txt", std::process::id()));
    let mut file = std::fs::File::create_new(&cookie_file).unwrap();
    file.write_all(
        concat!(
            "# Netscape HTTP Cookie File\n",
            "127.0.0.1\tFALSE\t/stream\tFALSE\t0\tauth\tprivate-key\n",
            "127.0.0.1\tFALSE\t/\tTRUE\t0\tsecure\tdrop\n",
            "127.0.0.1\tFALSE\t/other\tFALSE\t0\twrong_path\tdrop\n"
        )
        .as_bytes(),
    )
    .unwrap();
    drop(file);
    for same_site in [true, false] {
        let mut player = PlayerService::new();
        player.attach_headless_alhazen_backend().unwrap();
        let target = serve_checked(
            include_bytes!("fixtures/seek.webm").to_vec(),
            true,
            move |headers| {
                if same_site {
                    headers.contains("\r\ncookie: auth=private-key\r\n")
                } else {
                    !headers.contains("\r\ncookie:")
                }
            },
        );
        let page = url::Url::parse(&target).unwrap().join("/watch").unwrap();
        let opts = NetworkPlaybackOpts {
            page_url: Some(page.to_string()),
            cookies_file: Some(cookie_file.clone()),
            ..Default::default()
        };
        let original = if same_site {
            page.as_str()
        } else {
            "https://example.invalid/watch"
        };
        let result = player
            .open_source_with_network(
                MediaSource::parse(original).unwrap(),
                Some(target),
                None,
                None,
                None,
                false,
                None,
                opts,
            )
            .unwrap();
        let json = serde_json::to_string(&result).unwrap();
        assert!(!json.contains("private"));
        assert!(!json.contains("cookies.txt"));
        player.shutdown();
    }
    std::fs::remove_file(cookie_file).unwrap();
}

#[test]
fn late_handoff_does_not_seek_to_an_unverified_position() {
    let _guard = HTTP_PAIR.lock().unwrap_or_else(|err| err.into_inner());
    let (mut player, frames) = online_session();
    player.seek(0).unwrap();
    player.play().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while player.get_position() == 0 {
        player.poll_tick();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    let ready = player
        .begin_format_switch("hd")
        .unwrap()
        .unwrap()
        .prepare(&video(), None, NetworkPlaybackOpts::default())
        .unwrap();
    // Simulate a delayed worker reply without any user command or revision change.
    player.poll_tick();
    let resume_at = player.get_position() + 150;
    let deadline = Instant::now() + Duration::from_secs(3);
    while player.get_position() < resume_at {
        let _ = frames.current_frame();
        player.poll_tick();
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert!(player.finish_format_switch(ready).is_err());
    assert_eq!(
        player.snapshot().playback_format_id.as_deref(),
        Some("start")
    );
    assert_eq!(player.get_state(), PlayerState::Playing);
    assert!(frames.current_frame().is_some());
    player.shutdown();
}
