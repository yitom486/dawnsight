use dawnsight_media::alhazen_probe::{display_subtitle, DisplaySubtitle};
use dawnsight_player::{alhazen_backend::AssRenderer, MediaSource, PlayerService};
use std::{
    env,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use subrs_core::{Library, LibraryConfig};

#[test]
#[ignore = "generate the CJK collection fixture in docs/native-ass.md and set DAWNSIGHT_CJK_DIR"]
fn collection_and_mixed_cjk_playback() {
    let dir = env::var("DAWNSIGHT_CJK_DIR").unwrap();
    let mkv = Path::new(&dir).join("多言語.mkv");
    let ass = mkv.with_extension("ass");
    let Some(DisplaySubtitle::Styled {
        fonts: Some(fonts), ..
    }) = display_subtitle(&mkv, 1).unwrap()
    else {
        panic!("missing embedded font directory");
    };

    let mut library = Library::new(LibraryConfig {
        scan_system_fonts: false,
        ..Default::default()
    });
    let mut attachments = 0;
    let mut faces = 0;
    fonts.visit(
        || false,
        |font| {
            attachments += 1;
            assert_eq!(&font[..4], b"ttcf");
            faces = u32::from_be_bytes(font[8..12].try_into().unwrap()) as usize;
            assert!(library.add_memory_font("", font));
        },
    );
    assert_eq!(attachments, 1);
    assert_eq!(library.memory_font_count(), faces);
    let mut ids = vec![];
    for (lang, probe) in [
        ("SC", "杭州字幕"),
        ("TC", "測試"),
        ("JP", "東京駅"),
        ("KR", "한국어"),
    ] {
        let family = format!("Noto Sans CJK {lang}");
        let face = library.resolve(&family, 400, false).unwrap();
        assert!(face.path.is_none());
        assert!(face.names_lower.contains(&family.to_ascii_lowercase()));
        assert!(!ids.contains(&face.id));
        ids.push(face.id);
        assert!(probe.chars().all(|c| library.has_char(face.id, c, &[])));
    }
    let mut player = PlayerService::new();
    let frames = player.attach_alhazen_backend(true).unwrap();
    player
        .open_source(
            MediaSource::parse(mkv.to_str().unwrap()).unwrap(),
            None,
            None,
            None,
            Some(0),
            true,
        )
        .unwrap();
    player.set_native_ass(true);
    let mut renderer = AssRenderer::default();
    let render = |renderer: &mut AssRenderer| {
        let start = Instant::now();
        let image = loop {
            if let Some(img) = renderer.sample(&frames, Some((640, 360))) {
                break img;
            }
            assert!(start.elapsed() < Duration::from_secs(20));
            thread::sleep(Duration::from_millis(5));
        };
        renderer.presented(true);
        assert!(image.rgba.iter().any(|b| *b > 0));

        image
    };
    let mut first = None;
    for (kind, index, path) in [
        ("Embedded", Some(1), None),
        ("Sidecar", None, Some(ass.to_str().unwrap())),
    ] {
        if let Some(index) = index {
            let load = player.prepare_embedded_subtitle(index).unwrap();
            let prepared = thread::spawn(load).join().unwrap().unwrap();
            player.apply_embedded_subtitle(prepared).unwrap();
        } else {
            player.set_subtitle(kind, None, path).unwrap();
        }
        let lines = player.active_subtitle_lines();
        assert_eq!(lines, ["杭州，字幕測試\n東京駅・한국어"]);
        let image = render(&mut renderer);
        let pixels = (image.origin, image.size, image.rgba.clone());
        if let Some(prev) = first.as_ref() {
            assert!(
                prev == &pixels,
                "embedded and external subtitle pixels differ"
            );
        } else {
            first = Some(pixels);
        }
        // A paused seek changes media time independently of playback rate.
        // The same effective time reached via an offset must render identically.
        player.set_rate(2.0).unwrap();
        player.seek(1700).unwrap();
        assert_eq!(player.active_subtitle_lines(), ["Moving", "Overlap"]);
        let moving = render(&mut renderer);
        player.seek(400).unwrap();
        player.set_rate(0.5).unwrap();
        let rev = player.snapshot().revision;
        player.set_subtitle_delay(rev, -1300).unwrap();
        assert_eq!(player.active_subtitle_lines(), ["Moving", "Overlap"]);
        let shifted = render(&mut renderer);
        assert_eq!(moving.origin, shifted.origin);
        assert_eq!(moving.size, shifted.size);
        assert!(moving.rgba == shifted.rgba);
        player.set_subtitle_delay(rev, 401).unwrap();
        assert!(player.active_subtitle_lines().is_empty());
        assert!(renderer.sample(&frames, Some((640, 360))).is_none());
        player.set_subtitle_delay(rev, 0).unwrap();
        player.seek(0).unwrap();
        player.set_native_ass(false);
        assert!(renderer.sample(&frames, Some((640, 360))).is_none());
        player.set_native_ass(true);
    }
    player.shutdown();
}
