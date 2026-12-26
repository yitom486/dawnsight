//! Black-box integration gate proving ASR 16kHz mono WAV pre-processing runs
//! natively via Apache-2.0 `alhazen-core` without external `ffmpeg`.

use std::path::{Path, PathBuf};

use dawnsight_asr::extract::extract_wav_16k_mono;
use dawnsight_asr::AsrErrorCode;

fn dual_mkv() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../dawnsight-player/tests/fixtures/dual-audio.mkv")
}

#[test]
fn extracts_bounded_and_full_16k_mono_wav_for_whisper_without_ffmpeg() {
    let media = dual_mkv();
    let dir = std::env::temp_dir().join(format!("dawnsight-asr-bb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");

    // 1. Bounded range [1000, 3000) -> 2 seconds of 16kHz mono PCM16 WAV.
    let bounded = dir.join("bounded.wav");
    extract_wav_16k_mono(&media, &bounded, Some((1000, 3000))).expect("extract bounded wav");
    let bytes = std::fs::read(&bounded).expect("read bounded wav");
    assert_eq!(&bytes[0..4], b"RIFF");
    assert_eq!(&bytes[8..12], b"WAVE");
    let channels = u16::from_le_bytes([bytes[22], bytes[23]]);
    let rate = u32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);
    let bits = u16::from_le_bytes([bytes[34], bytes[35]]);
    assert_eq!((channels, rate, bits), (1, 16_000, 16));
    assert!(
        (60_000..=64_100).contains(&bytes.len()),
        "expected ~2s 16kHz mono WAV, got {} bytes",
        bytes.len()
    );
    let peak = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&b| i16::from_le_bytes(b).unsigned_abs())
        .max()
        .unwrap_or(0);
    assert!(
        peak > 500,
        "expected audible speech/tone energy, peak={peak}"
    );

    // 2. Full media extraction.
    let full = dir.join("full.wav");
    extract_wav_16k_mono(&media, &full, None).expect("extract full wav");
    let full_len = std::fs::metadata(&full).expect("stat full wav").len();
    assert!(
        full_len > 350_000,
        "expected ~12s 16kHz mono WAV (>350KB), got {full_len}"
    );

    // 3. Invalid range returns Chinese error immediately.
    let err = extract_wav_16k_mono(&media, &dir.join("bad.wav"), Some((3000, 1000))).unwrap_err();
    assert_eq!(err.code, AsrErrorCode::InvalidRequest);
    assert!(err
        .message
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));

    let _ = std::fs::remove_dir_all(&dir);
}
