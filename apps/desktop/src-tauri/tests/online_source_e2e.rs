use std::thread;
use std::time::{Duration, Instant};

use dawnsight_lib::player::{MediaSource, PlayerService, PlayerState};
use dawnsight_lib::ytdl::{playback_network_options, YtdlService};

const DEFAULT_PUBLIC_MP4: &str =
    "https://test-videos.co.uk/vids/bigbuckbunny/mp4/h264/720/Big_Buck_Bunny_720_10s_1MB.mp4";

#[test]
fn public_online_source_resolves_and_reaches_alhazen_demux() {
    eprintln!("public source: resolve through yt-dlp");
    let page_url = std::env::var("DAWNSIGHT_ONLINE_E2E_URL")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_PUBLIC_MP4.to_string());

    let ytdl = YtdlService::new();
    let resolved = ytdl
        .resolve(&page_url)
        .expect("yt-dlp should resolve the public online video without cookies");
    assert!(
        resolved
            .title
            .as_deref()
            .is_some_and(|title| !title.trim().is_empty()),
        "online resolution should include a title"
    );
    assert!(
        !resolved.formats.is_empty(),
        "online resolution should include at least one format"
    );

    let target = ytdl
        .play_target(&page_url, None)
        .expect("resolved online video should produce a playback target");
    assert!(
        target.stream_url.starts_with("https://"),
        "playback target should contain an HTTPS stream URL"
    );

    eprintln!("public source: initialize headless Alhazen");
    let mut player = PlayerService::new();
    let frames = player
        .attach_headless_alhazen_backend()
        .expect("headless Alhazen should initialize");
    let source = MediaSource::parse(&page_url).expect("remote page source");
    let network = playback_network_options(&target);
    let (snapshot, _) = player
        .open_source_with_network(
            source,
            Some(target.stream_url.clone()),
            Some(target.format_id),
            target.audio_url,
            None,
            false,
            target.duration_ms,
            network,
        )
        .expect("Alhazen should accept the resolved online stream");

    assert_eq!(snapshot.current_file.as_deref(), Some(page_url.trim()));
    let mut seen_frame = false;
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut demux_ready = false;
    while Instant::now() < deadline {
        seen_frame |= frames.current_frame().is_some();
        let _ = player.poll_tick();
        assert_ne!(player.get_state(), PlayerState::Error);
        if seen_frame && player.get_duration() > 0 && player.get_position() > 0 {
            demux_ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    assert!(
        demux_ready,
        "Alhazen should decode a video frame and advance playback within 45 seconds"
    );
    player
        .stop()
        .expect("Alhazen should stop after the E2E playback check");
    player.shutdown();
}
