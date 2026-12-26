//! Decode a local video and print changes to active subtitles, without opening a window.
use dawnsight_player::{alhazen::AlhazenPlayer, MediaSource, PlayerError, PlayerState};
use std::time::{Duration, Instant};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: alhazen_probe VIDEO [SRT]")?;
    let srt = args.next().map(std::fs::read).transpose()?;
    let player = AlhazenPlayer::open(
        MediaSource::parse(&path).map_err(PlayerError::from)?,
        srt.as_deref(),
    )?;
    let mut last_pts = None;
    let mut previous = Vec::new();
    let mut progress = Instant::now();
    let mut frames = 0;
    player.play();
    loop {
        if let Some(frame) = player.current_frame() {
            if last_pts != Some(frame.pts()) {
                if frames == 0 {
                    let (width, height) = frame.size();
                    println!("First frame: {width}x{height}, PTS {:?}", frame.pts());
                }
                last_pts = Some(frame.pts());
                frames += 1;
                progress = Instant::now();
            }
        }
        let (snapshot, active) = player.sample();
        if let Some(error) = snapshot.error {
            return Err(error.into());
        }
        let subtitles: Vec<_> = active.collect();
        if subtitles != previous {
            println!("{} ms  {:?}", snapshot.current_time_ms, subtitles);
            previous = subtitles;
        }
        if snapshot.status == PlayerState::Ended {
            if frames == 0 {
                return Err("no video frames received".into());
            }
            println!("Ended: {frames} distinct frames observed");
            return Ok(());
        }
        if progress.elapsed() > Duration::from_secs(15) {
            return Err("no new frame for 15 seconds".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}
