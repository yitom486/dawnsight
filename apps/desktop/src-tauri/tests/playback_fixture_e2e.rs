//! Network-independent playback gates exercised by scripts/test-playback-fixture.mjs.
#[cfg(windows)]
#[path = "common/mpv_runtime.rs"]
mod mpv_runtime;

use dawnsight_lib::player::mpv::LibMpvPlayer;
use std::time::{Duration, Instant};

fn assert_advances(source: &str, kind: &str) {
    #[cfg(windows)]
    let _runtime = mpv_runtime::preload_libmpv();
    eprintln!("{kind}: initialize headless libmpv");
    let player = LibMpvPlayer::initialize().expect("headless libmpv should initialize");
    eprintln!("{kind}: open fixture");
    player.open(source).expect("libmpv should open the fixture");
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        player.drain_diagnostic_events();
        if player.duration_ms().unwrap_or_default() >= 1000
            && player.position_ms().unwrap_or_default() >= 200
        {
            player.stop().expect("stop fixture playback");
            return;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    panic!("{kind}: fixture playback did not advance in 15 seconds");
}

#[test]
#[ignore = "requires generated media; use node scripts/test-playback-fixture.mjs"]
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
