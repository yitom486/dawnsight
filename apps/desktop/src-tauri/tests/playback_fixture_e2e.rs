//! Network-independent Alhazen playback gates exercised by scripts/test-playback-fixture.mjs.

use std::time::{Duration, Instant};

use dawnsight_lib::player::{MediaSource, NetworkPlaybackOpts, PlayerService};

fn assert_advances(source_str: &str, kind: &str) {
    let mut player = PlayerService::new();
    let frames = player
        .attach_headless_alhazen_backend()
        .expect("headless alhazen backend should initialize");
    let source = MediaSource::parse(source_str).expect("fixture source should parse");
    eprintln!("{kind}: open Alhazen fixture");
    player
        .open_source_with_network(
            source,
            None,
            None,
            None,
            None,
            false,
            None,
            NetworkPlaybackOpts::default(),
        )
        .expect("alhazen should open the fixture");

    let deadline = Instant::now() + Duration::from_secs(15);
    let mut saw_frame = false;
    while Instant::now() < deadline {
        if frames.current_frame().is_some() {
            saw_frame = true;
        }
        let _ = player.poll_tick();
        if saw_frame && player.get_duration() >= 1000 && player.get_position() >= 200 {
            player.pause().expect("pause fixture playback");
            player.seek(800).expect("seek fixture playback");
            player.stop().expect("stop fixture playback");
            player.shutdown();
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!(
        "{kind}: Alhazen fixture playback did not decode frames and advance in 15s (saw_frame={saw_frame}, duration={}ms, pos={}ms)",
        player.get_duration(),
        player.get_position()
    );
}

#[test]
#[ignore = "requires generated/committed media; use node scripts/test-playback-fixture.mjs"]
fn local_fixture_advances() {
    let path = std::env::var("DAWNSIGHT_PLAYBACK_FIXTURE_FILE").expect("local fixture path");
    assert!(
        std::path::Path::new(&path).is_file(),
        "fixture file is missing"
    );
    assert_advances(&path, "local");
}

#[test]
#[ignore = "requires loopback media fixture; use node scripts/test-playback-fixture.mjs"]
fn loopback_http_fixture_advances() {
    let url = std::env::var("DAWNSIGHT_PLAYBACK_FIXTURE_URL").expect("loopback fixture URL");
    assert!(
        url.starts_with("http://127.0.0.1:"),
        "expected loopback fixture URL"
    );
    assert_advances(&url, "loopback HTTP");
}
