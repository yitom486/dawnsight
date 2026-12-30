//! Reproduce with the two-hour, low-bitrate fixture in docs/native-ass.md.
use dawnsight_media::alhazen_probe::{display_subtitle, AssInput, DisplaySubtitle};
use dawnsight_player::{MediaSource, PlayerService};
use std::{env, path::Path, thread};

#[test]
#[ignore = "generate DAWNSIGHT_LONG_MKV per docs/native-ass.md"]
fn long_mkv_switches_tracks_and_skips_over_budget_fonts() {
    let path = env::var("DAWNSIGHT_LONG_MKV").unwrap();
    let Some(DisplaySubtitle::Styled {
        layout,
        raw: Some(AssInput::Matroska(raw)),
        fonts: Some(fonts),
    }) = display_subtitle(Path::new(&path), 1).unwrap()
    else {
        panic!("missing ASS track or font catalog");
    };
    assert_eq!(layout.text().cues().len(), 7200);
    assert_eq!(raw.packets.len(), 7200);
    // The third collection exceeds the remaining budget. A smaller TTF
    // after it still fits. Do not accumulate the bodies during the check.
    let mut signatures = Vec::new();
    fonts.visit(|| false, |data| signatures.push(data[..4].to_vec()));
    assert_eq!(signatures, [b"ttcf", b"ttcf", b"\0\x01\0\0"]);
    drop(fonts);

    let mut player = PlayerService::new();
    let _frames = player.attach_alhazen_backend(true).unwrap();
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
    let stale = player.prepare_embedded_subtitle(1).unwrap();
    let pending = thread::spawn(stale);
    for (index, label) in [(2, "SRT"), (1, "ASS"), (2, "SRT"), (1, "ASS")] {
        let job = player.prepare_embedded_subtitle(index).unwrap();
        let ready = thread::spawn(job).join().unwrap().unwrap();
        player.apply_embedded_subtitle(ready).unwrap();
        for second in [7199, 3600, 0, 3599, 23] {
            player.seek(second * 1000 + 250).unwrap();
            assert_eq!(
                player.active_subtitle_lines(),
                [format!("{label} {second}")]
            );
        }
    }
    assert!(player
        .apply_embedded_subtitle(pending.join().unwrap().unwrap())
        .is_err());
    assert_eq!(player.active_subtitle_lines(), ["ASS 23"]);
    player.shutdown();
}
