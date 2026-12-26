//! Build a 12 s MKV from the single VP9 cluster of the synthetic seek.webm fixture.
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

fn main() -> io::Result<()> {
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
            elem(0x4489, &12000f64.to_be_bytes()),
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
    let tracks = elem(
        0x1654ae6b,
        &[
            track(
                1,
                1,
                "V_VP9",
                "VP9",
                "und",
                true,
                [uint(0x23e383, 100_000_000), picture].concat(),
            ),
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
