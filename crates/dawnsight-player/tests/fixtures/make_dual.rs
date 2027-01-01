//! Build a dual-audio, --dts-hd or --truehd Matroska fixture.
//! rustc --edition=2021 make_dual.rs -o /tmp/make_dual && /tmp/make_dual > dual-audio.mkv
use std::io::{self, Write};

fn elem(id: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = id.to_be_bytes()[(id.leading_zeros() / 8) as usize..].to_vec();
    let n = payload.len();
    assert!(n < 0x1fffff);
    bytes.extend_from_slice(&(0x200000 | n as u32).to_be_bytes()[1..]);
    bytes.extend_from_slice(payload);
    bytes
}

fn uint(id: u32, n: u32) -> Vec<u8> {
    elem(
        id,
        &n.to_be_bytes()[(n.leading_zeros() / 8).min(3) as usize..],
    )
}

fn track(
    id: u8,
    kind: u32,
    codec: &str,
    label: &str,
    lang: &str,
    default: bool,
    spec: Vec<u8>,
) -> Vec<u8> {
    elem(
        0xae,
        &[
            uint(0xd7, id.into()),
            uint(0x73c5, id.into()),
            uint(0x83, kind),
            uint(0x88, default.into()),
            elem(0x86, codec.as_bytes()),
            elem(0x536e, label.as_bytes()),
            elem(0x22b59c, lang.as_bytes()),
            spec,
        ]
        .concat(),
    )
}

fn block(id: u8, ms: u16, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut b = vec![0x80 | id, (ms >> 8) as u8, ms as u8, flags];
    b.extend_from_slice(payload);
    b
}

fn subtitle(id: u8, text: String) -> Vec<u8> {
    elem(
        0xa0,
        &[
            elem(0xa1, &block(id, 0, 0, text.as_bytes())),
            uint(0x9b, 1800),
        ]
        .concat(),
    )
}

// A short, gently faded test pulse at the start of each second. No music.
fn pulse(right: bool) -> Vec<u8> {
    let freq = if right { 880.0 } else { 440.0 };
    let mut pcm = Vec::new();
    for i in 0..8000 {
        let envelope = (i as f32 / 80.0)
            .min((3200.0 - i as f32) / 80.0)
            .clamp(0.0, 1.0);
        let sample =
            (3500.0 * envelope * (std::f32::consts::TAU * freq * i as f32 / 8000.0).sin()) as i16;
        let samples = if right { [0, sample] } else { [sample, 0] };
        for s in samples {
            pcm.extend_from_slice(&s.to_le_bytes());
        }
    }
    pcm
}

// The six test tones are encoded only in the Core. An opaque dummy HD
// payload exercises the legacy fallback path.
fn dts_hd_segment(info: Vec<u8>, video: Vec<u8>, frames: &[&[u8]]) -> Vec<u8> {
    // ETSI TS 102 114 §7.4, short ExSS header. Index 0, header 32 bytes,
    // frame 64 bytes, one asset. CRC-CCITT of bytes [5,30) is 0x6553.
    const HEADER: [u8; 32] = [
        0x64, 0x58, 0x20, 0x25, 0x00, 0x03, 0xe0, 0x07, 0xf8, 0x00, 0x80, 0x80, 0x07, 0xc1, 0x00,
        0x5f, 0x41, 0xe0, 0x08, 0x00, 0xf8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x65, 0x53,
    ];
    let src = include_bytes!("dts_core_51.mka");
    let audio = elem(
        0xe1,
        &[elem(0xb5, &96000f32.to_be_bytes()), uint(0x9f, 8)].concat(),
    );
    let track = track(2, 2, "A_DTS", "DTS-HD Core test", "und", true, audio);
    let tracks = elem(0x1654ae6b, &[video, track].concat());
    // Match the MKA's 128 ms cluster boundaries so both decoders start
    // with identical filter history even after a nonzero seek.
    let mut segment = [info, tracks].concat();
    let mut cluster = Vec::new();
    // The known MKA has exactly 72 1024-byte frames, one per SimpleBlock.
    let mut count = 0;
    for (pos, sync) in src.windows(4).enumerate() {
        if sync != [0x7f, 0xfe, 0x80, 0x01] {
            continue;
        }
        assert_eq!(&src[pos - 7..pos - 3], &[0xa3, 0x44, 0x04, 0x81]);
        if count % 12 == 0 {
            if !cluster.is_empty() {
                segment.extend(elem(0x1f43b675, &cluster));
            }
            let index = count / 12;
            cluster = uint(0xe7, index * 128);
            let key = frames[if index % 2 == 0 { 0 } else { 10 }];
            assert_eq!(key[3], 128);
            cluster.extend(elem(0xa3, &block(1, 0, 128, &key[4..])));
        }
        let ms = (count % 12 * 512 + 24) / 48;
        let mut data = block(2, ms as u16, 128, &src[pos..pos + 1024]);
        data.extend_from_slice(&HEADER);
        data.extend_from_slice(&[0; 32]);
        cluster.extend(elem(0xa3, &data));
        count += 1;
    }
    assert_eq!(count, 72);
    segment.extend(elem(0x1f43b675, &cluster));
    segment
}

// Repeat the two Apache-2.0 diagnostic access units from truehd 0.9.0.
// Container timestamps advance at 48 kHz. This is a decoder integration
// fixture, not a continuous authored Dolby bitstream.
fn truehd_segment(info: Vec<u8>, video: Vec<u8>, frames: &[&[u8]]) -> Vec<u8> {
    let audio = |rate: f32, channels| {
        elem(
            0xe1,
            &[elem(0xb5, &rate.to_be_bytes()), uint(0x9f, channels)].concat(),
        )
    };
    let primary = track(
        2,
        2,
        "A_TRUEHD",
        "Diagnostic",
        "eng",
        true,
        audio(48000., 2),
    );
    let backup = track(3, 2, "A_EAC3", "Test tones", "eng", false, audio(44100., 6));
    let mut segment = [info, elem(0x1654ae6b, &[video, primary, backup].concat())].concat();
    let (major, minor) = include_bytes!("truehd-diagnostic.bin").split_at(84);
    let src = include_bytes!("eac3_51.mkv");
    // Read only the known single-frame SimpleBlocks and final Block from the test file.
    let eac3: Vec<_> = src
        .windows(9)
        .enumerate()
        .filter_map(|(i, h)| {
            if !matches!(h[0], 0xa3 | 0xa1) || h[3] != 0x81 || h[7..] != [0x0b, 0x77] {
                return None;
            }
            let n = (u16::from_be_bytes([h[1], h[2]]) & 0x3fff) as usize;
            let packet = &src[i + 7..i + 3 + n];
            assert_eq!(
                packet.len(),
                2 * (1 + (u16::from_be_bytes([packet[2], packet[3]]) & 2047) as usize)
            );
            Some(packet)
        })
        .collect();
    assert_eq!(eac3.len(), 58);
    let mut next = 0;
    for i in 0..10 {
        let mut cluster = uint(0xe7, i * 100);
        let key = frames[if i % 2 == 0 { 0 } else { 10 }];
        cluster.extend(elem(0xa3, &block(1, 0, 128, &key[4..])));
        for j in 0..120 {
            let ms = (j * 5 + 3) / 6;
            while (next * 15360 + 220) / 441 <= i * 100 + ms {
                let at = (next * 15360 + 220) / 441 - i * 100;
                cluster.extend(elem(0xa3, &block(3, at as u16, 128, eac3[next as usize])));
                next += 1;
            }
            let (data, flags) = if j % 2 == 0 { (major, 128) } else { (minor, 0) };
            cluster.extend(elem(0xa3, &block(2, ms as u16, flags, data)));
        }
        segment.extend(elem(0x1f43b675, &cluster));
    }
    segment
}

fn main() -> io::Result<()> {
    let truehd = std::env::args().nth(1).as_deref() == Some("--truehd");
    let dts_hd = std::env::args().nth(1).as_deref() == Some("--dts-hd");
    let src = include_bytes!("seek.webm");
    let mut video = &src[436..3588];
    let mut frames = Vec::new();
    while !video.is_empty() {
        assert_eq!(video[0], 0xa3);
        let (offset, n) = if video[1] & 128 != 0 {
            (2, (video[1] & 127) as usize)
        } else {
            (
                3,
                (u16::from_be_bytes([video[1], video[2]]) & 0x3fff) as usize,
            )
        };
        frames.push(&video[offset..offset + n]);
        video = &video[offset + n..];
    }
    assert_eq!(frames.len(), 20);
    let header = elem(
        0x1a45dfa3,
        &[
            uint(0x4286, 1),
            uint(0x42f7, 1),
            uint(0x42f2, 4),
            uint(0x42f3, 8),
            elem(0x4282, b"matroska"),
            uint(0x4287, 4),
            uint(0x4285, 2),
        ]
        .concat(),
    );
    let info = elem(
        0x1549a966,
        &[
            uint(0x2ad7b1, 1_000_000),
            elem(
                0x4489,
                &(if truehd {
                    1000f64
                } else if dts_hd {
                    768f64
                } else {
                    12000f64
                })
                .to_be_bytes(),
            ),
            elem(0x4d80, b"Dawnsight"),
            elem(0x5741, b"Dawnsight"),
        ]
        .concat(),
    );
    let audio = elem(
        0xe1,
        &[
            elem(0xb5, &8000f32.to_be_bytes()),
            uint(0x9f, 2),
            uint(0x6264, 16),
        ]
        .concat(),
    );
    let picture = elem(0xe0, &[uint(0xb0, 64), uint(0xba, 48)].concat());
    let video_track = track(
        1,
        1,
        "V_VP9",
        "VP9",
        "und",
        true,
        [
            uint(0x23e383, if dts_hd { 128_000_000 } else { 100_000_000 }),
            picture,
        ]
        .concat(),
    );
    if truehd {
        let mut out = io::stdout().lock();
        out.write_all(&header)?;
        return out.write_all(&elem(
            0x18538067,
            &truehd_segment(info, video_track, &frames),
        ));
    }
    if dts_hd {
        let mut out = io::stdout().lock();
        out.write_all(&header)?;
        return out.write_all(&elem(
            0x18538067,
            &dts_hd_segment(info, video_track, &frames),
        ));
    }
    let tracks = elem(
        0x1654ae6b,
        &[
            video_track,
            track(
                42,
                2,
                "A_PCM/INT/LIT",
                "Left 440 Hz",
                "eng",
                true,
                audio.clone(),
            ),
            track(5, 17, "S_TEXT/UTF8", "中文", "zho", true, vec![]),
            track(7, 2, "A_PCM/INT/LIT", "Right 880 Hz", "zho", false, audio),
            track(19, 17, "S_TEXT/UTF8", "English", "eng", false, vec![]),
        ]
        .concat(),
    );
    let left = pulse(false);
    let right = pulse(true);
    let mut segment = [info, tracks].concat();
    let mut cues = Vec::new();
    for part in 0..6 {
        let time = part * 2000;
        let pos = elem(
            0xb7,
            &[uint(0xf7, 1), uint(0xf1, segment.len() as u32)].concat(),
        );
        cues.extend(elem(0xbb, &[uint(0xb3, time), pos].concat()));
        let mut cluster = uint(0xe7, time);
        cluster.extend(subtitle(5, format!("中文 · 第 {} 段", part + 1)));
        cluster.extend(subtitle(19, format!("English · Part {}", part + 1)));
        for (i, frame) in frames.iter().enumerate() {
            cluster.extend(elem(0xa3, frame));
            let start = (i % 10) * 3200;
            for (id, pcm) in [(42, &left), (7, &right)] {
                cluster.extend(elem(
                    0xa3,
                    &block(id, i as u16 * 100, 128, &pcm[start..start + 3200]),
                ));
            }
        }
        segment.extend(elem(0x1f43b675, &cluster));
    }
    segment.extend(elem(0x1c53bb6b, &cues));
    let mut out = io::stdout().lock();
    out.write_all(&header)?;
    out.write_all(&elem(0x18538067, &segment))
}
