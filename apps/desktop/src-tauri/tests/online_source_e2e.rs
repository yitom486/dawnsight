use std::thread;
use std::time::{Duration, Instant};

use dawnsight_lib::player::{MediaSource, NetworkPlaybackOpts, PlayerService};
use dawnsight_lib::ytdl::YtdlService;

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
    let source = MediaSource::parse(&target.stream_url).expect("remote stream source");
    player
        .open_source_with_network(
            source,
            None,
            Some(target.format_id),
            target.audio_url,
            None,
            false,
            target.duration_ms,
            NetworkPlaybackOpts::default(),
        )
        .expect("Alhazen should accept the resolved online stream");

    let deadline = Instant::now() + Duration::from_secs(45);
    let mut demux_ready = false;
    while Instant::now() < deadline {
        let _ = frames.current_frame();
        let _ = player.poll_tick();
        if player.get_duration() > 0 && player.get_position() > 0 {
            demux_ready = true;
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    assert!(
        demux_ready,
        "Alhazen should demux the online stream and advance playback within 45 seconds"
    );
    player
        .stop()
        .expect("Alhazen should stop after the E2E playback check");
    player.shutdown();
}
