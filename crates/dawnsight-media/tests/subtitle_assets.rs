//! Exercise the public desktop boundary with real Matroska structure and no
//! system fonts. Actual glyph selection and rendering live in native_ass.rs.
use dawnsight_media::alhazen_probe::{
    display_subtitle, display_subtitle_cancellable, embedded_text, AssInput, AttachmentFonts,
    DisplaySubtitle,
};
use std::{cell::Cell, io::Write, time::Duration};
use tempfile::NamedTempFile;

const HEADER: &[u8] = b"[Script Info]\r\nPlayResX: 640\r\nPlayResY: 360\r\n[Events]\r\n";
const LINE: &[u8] = br"7,2,Default,,0,0,0,,{\move(0,0,20,30)}one,two";
const DRAW: &[u8] = br"8,3,Default,,0,0,0,,{\p1}m 0 0 l 30 0 30 50";

fn e(id: u32, data: &[u8]) -> Vec<u8> {
    let mut buf = id.to_be_bytes()[(id.leading_zeros() / 8) as usize..].to_vec();
    let n = u32::try_from(data.len()).unwrap();
    assert!(n < 0x0fff_ffff);
    buf.extend((0x1000_0000 | n).to_be_bytes());
    buf.extend(data);
    buf
}

fn file(name: &str, payload: &[u8]) -> Vec<u8> {
    // FileData comes first. The label is never a path to open on the host.
    e(
        0x61a7,
        &[e(0x465c, payload), e(0x466e, name.as_bytes())].concat(),
    )
}

fn fake_font(tag: u8) -> Vec<u8> {
    let mut bytes = vec![0; 28];
    bytes[..6].copy_from_slice(b"OTTO\0\x01");
    bytes[27] = tag;
    bytes
}

fn sample(at: i16, data: &[u8], duration: u8) -> Vec<u8> {
    let block = [&[0x87][..], &at.to_be_bytes(), &[0], data].concat();
    e(0xa0, &[e(0xa1, &block), e(0x9b, &[duration])].concat())
}

fn movie(files: &[u8], late: bool, clears: usize) -> NamedTempFile {
    let mut f = NamedTempFile::new().unwrap();
    let track = |id, codec: &[u8], header: &[u8]| {
        e(
            0xae,
            &[
                e(0xd7, &[id]),
                e(0x83, &[17]),
                e(0x86, codec),
                e(0x63a2, header),
            ]
            .concat(),
        )
    };
    let tracks = e(
        0x1654ae6b,
        &[
            track(42, b"S_TEXT/UTF8", &[]),
            track(7, b"S_TEXT/ASS", HEADER),
        ]
        .concat(),
    );
    let cluster = e(
        0x1f43b675,
        &[
            e(0xe7, &[0]),
            e(0xa3, b"\xaa\0\0\0other"),
            sample(100, LINE, 150),
            sample(250, b"", 0).repeat(clears),
            sample(400, DRAW, 100),
            sample(550, b"9,2,Default,,0,0,0,,last", 100),
        ]
        .concat(),
    );
    let fonts = e(0x1941a469, files);
    let body = if late {
        [tracks, cluster, e(0x1f43b675, &[]).repeat(80), fonts].concat()
    } else {
        [tracks, fonts, cluster].concat()
    };
    f.write_all(&e(0x1a45dfa3, &e(0x4282, b"matroska")))
        .unwrap();
    f.write_all(&e(0x18538067, &body)).unwrap();
    f
}

#[test]
fn late_unindexed_fonts_and_raw_packets_share_the_finished_cursor() {
    let data = fake_font(9);
    let f = movie(&file("../font.OTF", &data), true, 0);
    // A fresh, bounded directory probe cannot see past 80 clusters.
    assert!(AttachmentFonts::for_sidecar(f.path()).is_none());
    let display = display_subtitle(f.path(), 1).unwrap().unwrap();
    let transcript = embedded_text(f.path(), 1).unwrap().unwrap();
    assert_eq!(display.text().cues(), transcript.cues());
    assert_eq!(transcript.cues().len(), 2);
    let DisplaySubtitle::Styled {
        raw: Some(AssInput::Matroska(raw)),
        fonts: Some(fonts),
        ..
    } = display
    else {
        panic!("missing ASS input or late directory")
    };
    assert_eq!(raw.codec_private.as_deref(), Some(HEADER));
    assert_eq!(raw.packets.len(), 3);
    assert_eq!(raw.packets[0].packet.data, LINE);
    assert_eq!(raw.packets[1].packet.data, DRAW);
    assert_eq!(raw.packets[1].packet.pts, Duration::from_millis(400));
    assert_eq!(raw.packets[1].duration, Some(Duration::from_millis(100)));
    assert!(raw.packets.iter().all(|p| p.packet.stream == 7));
    for _ in 0..2 {
        let mut loaded = Vec::new();
        fonts.visit(|| false, |b| loaded.push(b));
        assert_eq!(loaded.as_slice(), std::slice::from_ref(&data));
    }
}

#[test]
fn damaged_fonts_do_not_hide_valid_neighbours_and_budget_is_per_visit() {
    let mut files = file("bad.ttf", b"bad signature");
    files.extend(file("bad.ttc", b"ttcfABCD\xff\xff\xff\xff"));
    for i in 0..25 {
        files.extend(file("same.ttf", &fake_font(i)));
    }
    let f = movie(&files, false, 0);
    let fonts = AttachmentFonts::for_sidecar(f.path()).unwrap();
    let stop = Cell::new(false);
    let mut one = Vec::new();
    fonts.visit(
        || stop.get(),
        |b| {
            one.push(b);
            stop.set(true)
        },
    );
    assert_eq!(one, [fake_font(0)]);
    let mut all = Vec::new();
    fonts.visit(|| false, |b| all.push(b));
    assert_eq!(all, (0..16).map(fake_font).collect::<Vec<_>>());
}

#[test]
fn scan_cancellation_never_publishes_partial_ass_or_text() {
    let f = movie(&[], false, 500);
    for ordinal in [0, 1] {
        let calls = Cell::new(0);
        let track = display_subtitle_cancellable(f.path(), ordinal, || {
            calls.set(calls.get() + 1);
            calls.get() >= 40
        })
        .unwrap();
        assert!(calls.get() >= 40);
        assert!(track.is_none());
        assert!(display_subtitle(f.path(), ordinal).unwrap().is_some());
    }
    assert!(
        display_subtitle_cancellable(std::path::Path::new("does-not-exist"), 1, || true)
            .unwrap()
            .is_none()
    );
}

#[test]
fn raw_packet_overflow_keeps_complete_styled_text_without_font_state() {
    let f = movie(&file("one.otf", &fake_font(1)), false, 50_001);
    let display = display_subtitle(f.path(), 1).unwrap().unwrap();
    let DisplaySubtitle::Styled {
        layout,
        raw: None,
        fonts: None,
    } = display
    else {
        panic!("retained partial renderer input")
    };
    assert_eq!(layout.text().cues().len(), 2);
    assert_eq!(layout.text().cues()[1].text, "last");
}

#[test]
fn interrupted_font_read_restores_the_cursor_for_a_later_render() {
    let mut bytes = fake_font(3);
    bytes.resize(192 * 1024, 7);
    let f = movie(&file("large.otf", &bytes), false, 0);
    let fonts = AttachmentFonts::for_sidecar(f.path()).unwrap();
    let calls = Cell::new(0);
    fonts.visit(
        || {
            calls.set(calls.get() + 1);
            calls.get() >= 8
        },
        |_| panic!("published interrupted font"),
    );
    assert!(calls.get() >= 8);
    let mut all = Vec::new();
    fonts.visit(|| false, |b| all.push(b));
    assert_eq!(all, [bytes]);
}
