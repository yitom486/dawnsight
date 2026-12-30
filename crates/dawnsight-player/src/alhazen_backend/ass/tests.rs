use super::*;
use crate::{alhazen_backend::AlhazenBackend, backend::PlaybackBackend};
use std::{path::Path, thread, time::Instant};
const VIDEO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/seek.webm");
const SCRIPT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/native.ass");

#[test]
fn signed_delay_never_clamps_a_pre_onset_cue_to_zero() {
    assert_eq!(time(Duration::ZERO, 1), None);
    assert_eq!(time(Duration::from_millis(500), 500), Some(Duration::ZERO));
    assert_eq!(
        time(Duration::from_millis(500), -500),
        Some(Duration::from_secs(1))
    );
    assert_eq!(time(Duration::MAX, i32::MIN), Some(Duration::MAX));
}

#[test]
fn no_sampling_across_boundaries_or_far_behind_an_animation() {
    let mut span = Span {
        start: 1000,
        end: 2000,
        animation: None,
    };
    assert!(!span.contains(999));
    assert!(span.contains(1000));
    assert!(!span.refresh(1999));
    assert!(!span.contains(2000));
    span.animation = Some(1700);
    assert!(span.refresh(1716));
    assert!(!span.contains(1599));
    assert!(!span.contains(1801));
    assert!(!span.refresh(1700));
}

#[test]
fn paused_seek_delay_hide_and_reopen_invalidate_even_identical_tracks() {
    let (backend, source) = AlhazenBackend::new();
    backend.open_source_inner(VIDEO, false, None).unwrap();
    backend.set_external_subtitle(SCRIPT).unwrap();
    let first = backend.subtitle_frame(0, true);
    assert_eq!(first.lines, ["First, line\nSecond"]);
    assert!(first.ass.is_some() && !first.native);
    let size = (640, 360);
    let stale = source.ass_request(size).unwrap();
    *stale.session.shown.lock().unwrap() = Some(Span {
        start: 0,
        end: 1000,
        animation: None,
    });
    let shown = backend.subtitle_frame(0, true);
    assert!(shown.native && shown.ass.is_none());
    assert_eq!(shown.lines, first.lines);
    assert_eq!(backend.subtitle_frame(1, true), Default::default());
    assert!(source.ass_request(size).is_none());
    let early = backend.subtitle_frame(-1600, true);
    assert_eq!(early.lines, ["Moving", "Overlap"]);
    assert!(!early.native);
    assert!(!Arc::ptr_eq(
        &stale.session,
        &source.ass_request(size).unwrap().session
    ));
    backend.seek_ms(0).unwrap();
    assert!(source.ass_request(size).is_none());
    assert!(!backend.subtitle_frame(0, true).native);
    backend.suspend_ass();
    assert!(source.ass_request(size).is_none());
    backend.set_external_subtitle(SCRIPT).unwrap();
    assert!(!backend.subtitle_frame(0, true).native);
    backend.clear_subtitle().unwrap();
    assert!(source.ass_request(size).is_none());
    backend.set_external_subtitle(SCRIPT).unwrap();
    backend.subtitle_frame(0, true);
    backend.open_source_inner(VIDEO, false, None).unwrap();
    assert!(source.ass_request(size).is_none());
    assert!(backend.active_subtitle_lines(0).is_empty());
}

#[test]
fn no_native_worker_for_srt_vtt_or_user_override() {
    let (backend, source) = AlhazenBackend::new();
    backend.open_source_inner(VIDEO, false, None).unwrap();
    for name in ["seek.srt", "seek.vtt", "native.ass"] {
        backend
            .set_external_subtitle(Path::new(SCRIPT).with_file_name(name).to_str().unwrap())
            .unwrap();
        let frame = backend.subtitle_frame(0, name != "native.ass");
        assert!(!frame.lines.is_empty());
        assert!(!frame.native);
        assert!(source.ass_request((640, 360)).is_none());
    }
}

#[test]
#[ignore = "set DAWNSIGHT_ASS_FIXTURE to the generated MKV with a font attachment"]
fn real_mkv_font_worker_and_sidecar_match_during_seek_and_switch() {
    let path = std::env::var("DAWNSIGHT_ASS_FIXTURE").unwrap();
    let (backend, source) = AlhazenBackend::new();
    backend.open_source_inner(&path, false, None).unwrap();
    backend.set_embedded_subtitle(1).unwrap();
    let size = Some((640, 360));
    let mut renderer = AssRenderer::default();
    let mut take = |delay| {
        let start = Instant::now();
        let fallback = backend.subtitle_frame(delay, true);
        let image = loop {
            if let Some(image) = renderer.sample(&source, size) {
                break image;
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "renderer timed out at {delay}ms"
            );
            thread::sleep(Duration::from_millis(5));
        };
        renderer.presented(true);
        let native = backend.subtitle_frame(delay, true);
        assert!(native.native && native.ass.is_none());
        assert_eq!(native.lines, fallback.lines);
        image
    };
    let first = take(0);
    assert!(first.rgba.iter().any(|n| *n != 0));
    let mid = take(-1250);
    let overlap = take(-1850);
    assert!(overlap.size.1 > mid.size.1);
    let later = take(-2150);
    assert!(mid.origin.0 < later.origin.0);
    let drawing = take(-3200);
    assert!(drawing.rgba.as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
    assert_eq!(take(0).rgba, first.rgba);
    for i in 0..32 {
        backend
            .set_embedded_subtitle(if i % 2 == 0 { 2 } else { 1 })
            .unwrap();
        assert!(!backend.subtitle_frame(0, true).native);
    }
    backend.set_external_subtitle(SCRIPT).unwrap();
    let sidecar = take(0);
    assert_eq!((first.origin, first.size), (sidecar.origin, sidecar.size));
    assert_eq!(first.rgba, sidecar.rgba);
    renderer.presented(false);
    assert!(backend.subtitle_frame(0, true).ass.is_some());
    backend.clear_subtitle().unwrap();
    assert!(renderer.sample(&source, size).is_none());
}

#[test]
fn slider_disables_native_sampling_until_release_and_ignores_stale_drags() {
    let mut player = crate::PlayerService::new();
    let frames = player.attach_alhazen_backend(true).unwrap();
    player
        .open_source(
            crate::MediaSource::parse(VIDEO).unwrap(),
            None,
            None,
            None,
            Some(0),
            true,
        )
        .unwrap();
    player.set_subtitle("Sidecar", None, Some(SCRIPT)).unwrap();
    let rev = player.snapshot().revision;
    let size = (640, 360);
    player.set_native_ass(true);
    let lines = player.active_subtitle_lines();
    let old = frames.ass_request(size).unwrap();
    player.set_seek_preview(rev, true);
    assert!(frames.ass_request(size).is_none());
    assert_eq!(player.active_subtitle_lines(), lines);
    assert!(frames.ass_request(size).is_none());
    player.set_seek_preview(rev, false);
    assert_eq!(player.active_subtitle_lines(), lines);
    let next = frames.ass_request(size).unwrap();
    assert!(!Arc::ptr_eq(&old.session, &next.session));
    player.set_seek_preview(rev.wrapping_sub(1), true);
    assert!(Arc::ptr_eq(
        &next.session,
        &frames.ass_request(size).unwrap().session
    ));
    player.set_native_ass(false);
    assert!(frames.ass_request(size).is_none());
    player.shutdown();
}

#[test]
fn font_work_survives_ticks_but_not_resize_clear_or_reselection() {
    let session = || {
        Arc::new(Session {
            track: Arc::new(DisplaySubtitle::sidecar(
                include_bytes!("../../../tests/fixtures/native.ass").to_vec(),
            )),
            media: None,
            delay: 0,
            shown: Mutex::default(),
        })
    };
    let req = Request {
        session: session(),
        size: (640, 360),
        now: 100,
    };
    let mut state = Mailbox::default();
    assert!(!state.wants(&req));
    state.active = true;
    assert!(state.wants(&req));
    let next = |session, size| {
        Some(Request {
            session,
            size,
            now: 140,
        })
    };
    state.pending = next(req.session.clone(), req.size);
    assert!(state.wants(&req));
    state.pending = next(req.session.clone(), (800, 450));
    assert!(!state.wants(&req));
    state.pending = next(session(), req.size);
    assert!(!state.wants(&req));
}

#[test]
fn drawing_only_sidecars_survive_selection_and_render_in_utf8_and_utf16() {
    use crate::alhazen_backend::usable;
    let script = include_str!("../../../tests/fixtures/native.ass")
        .lines()
        .filter(|line| !line.starts_with("Dialogue:") || line.contains(r"\p1"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut le = vec![0xff, 0xfe];
    let mut be = vec![0xfe, 0xff];
    le.extend(script.encode_utf16().flat_map(u16::to_le_bytes));
    be.extend(script.encode_utf16().flat_map(u16::to_be_bytes));
    for (encoding, bytes) in [
        ("UTF-8", script.into_bytes()),
        ("UTF-16LE", le),
        ("UTF-16BE", be),
    ] {
        let track = DisplaySubtitle::sidecar(bytes);
        assert!(track.text().cues().is_empty());
        assert!(usable(&track), "drawing rejected for {encoding}");
        let req = Request {
            session: Arc::new(Session {
                track: Arc::new(track),
                media: None,
                delay: 0,
                shown: Mutex::default(),
            }),
            size: (640, 360),
            now: 3200,
        };
        let (_, Some(image)) = raster::render(&mut None, &req, &|| false).unwrap() else {
            panic!("no drawing for {encoding}");
        };
        assert!(image.rgba.as_chunks::<4>().0.contains(&[255, 0, 0, 255]));
    }
    assert!(!usable(&DisplaySubtitle::sidecar(
        b"[Script Info]\n[Events]\n".to_vec()
    )));
}
