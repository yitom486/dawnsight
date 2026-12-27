//! A two-hour seekable VP9 fixture built only for the scrub-cache test.
//! Reuse the same synthetic two-second SimpleBlocks as make_dual.rs. Rebuild
//! the segment and cues so that the last ten seconds require a real seek.
use std::path::Path;

const VIDEO: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../crates/dawnsight-player/tests/fixtures/seek.webm"
));

fn element(id: u32, payload: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&id.to_be_bytes()[(id.leading_zeros() / 8) as usize..]);
    // Four-byte EBML VINT, enough for the entire ~11 MiB segment.
    assert!(payload.len() < 0x0fff_ffff);
    out.extend_from_slice(&(0x1000_0000 | payload.len() as u32).to_be_bytes());
    out.extend_from_slice(payload);
}

pub(super) fn write(path: &Path) {
    let mut output = VIDEO[..36].to_vec(); // EBML header
    let mut segment = VIDEO[209..238].to_vec(); // SegmentInfo up to Duration
    assert!(segment.ends_with(&[0x44, 0x89, 0x88]));
    segment.extend_from_slice(&7_200_000_f64.to_be_bytes());
    segment.extend_from_slice(&VIDEO[246..338]); // Tracks and padding
    let blocks = &VIDEO[436..3588];
    assert_eq!(blocks[0], 0xa3);
    let mut cues = Vec::new();
    let mut cluster = Vec::new();
    for index in 0..3600_u32 {
        let time = (index * 2000).to_be_bytes();
        let mut track = Vec::new();
        element(0xf7, &[1], &mut track);
        element(0xf1, &(segment.len() as u32).to_be_bytes(), &mut track);
        let mut cue = Vec::new();
        element(0xb3, &time, &mut cue);
        element(0xb7, &track, &mut cue);
        element(0xbb, &cue, &mut cues);
        cluster.clear();
        element(0xe7, &time, &mut cluster);
        cluster.extend_from_slice(blocks);
        element(0x1f43b675, &cluster, &mut segment);
    }
    element(0x1c53bb6b, &cues, &mut segment);
    element(0x18538067, &segment, &mut output);
    std::fs::write(path, output).unwrap();
}
