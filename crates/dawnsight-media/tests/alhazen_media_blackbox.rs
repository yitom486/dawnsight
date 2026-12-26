//! Black-box integration gates proving Dawnsight media probing, chapters,
//! audio extraction, WAV clips, silence/loudness analysis, and review RMS
//! run end-to-end via Apache-2.0 `alhazen-core` with ZERO `ffmpeg`/`ffprobe`.

use std::f32::consts::TAU;
use std::path::{Path, PathBuf};

use dawnsight_media::alhazen_audio::{
    detect_loudness_peaks_native, detect_silence_native, encode_wav_pcm16_mono,
    extract_wav_16k_mono_bytes, review_levels_native,
};
use dawnsight_media::alhazen_probe::probe_file;
use dawnsight_media::audio_marks::{detect_loudness_peaks, detect_silence};
use dawnsight_media::frame_capture::stills::{review_audio, review_levels};
use dawnsight_media::frame_capture::{capture_audio_clip, AudioClipEncoding, AudioClipOptions};
use dawnsight_media::tools::tool_status;
#[cfg(alhazen_local_subtitles)]
use dawnsight_media::MediaInspector;
use dawnsight_media::StreamKind;

fn player_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dawnsight-player/tests/fixtures")
        .join(name)
}

#[test]
fn native_probe_inspects_mkv_mp4_webm_without_ffprobe() {
    assert!(tool_status(None).available);

    let seek = probe_file(&player_fixture("seek.webm")).expect("probe seek.webm");
    assert_eq!(seek.format_name.as_deref(), Some("matroska,webm"));
    assert_eq!(seek.duration_ms, Some(2000));
    let v = seek.primary_video().expect("video stream");
    assert_eq!(v.codec_name.as_deref(), Some("vp9"));
    assert_eq!((v.width, v.height), (Some(64), Some(48)));

    let dual = probe_file(&player_fixture("dual-audio.mkv")).expect("probe dual-audio.mkv");
    assert_eq!(dual.duration_ms, Some(12_000));
    let audios: Vec<_> = dual
        .streams
        .iter()
        .filter(|s| s.kind == StreamKind::Audio)
        .collect();
    assert_eq!(audios.len(), 2, "expected 2 audio tracks in dual-audio.mkv");
    for audio in &audios {
        assert_eq!(audio.codec_name.as_deref(), Some("pcm_s16le"));
        assert_eq!(audio.sample_rate, Some(8_000));
        assert_eq!(audio.channels, Some(2));
    }

    #[cfg(alhazen_local_subtitles)]
    {
        let subs: Vec<_> = dual
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Subtitle)
            .collect();
        assert_eq!(
            subs.len(),
            2,
            "expected 2 subtitle tracks in dual-audio.mkv"
        );
        assert_eq!(subs[0].index, 2);
        assert_eq!(subs[1].index, 4);
        assert_eq!(subs[0].language.as_deref(), Some("zho"));
        assert_eq!(subs[0].subtitle_title.as_deref(), Some("中文"));
        assert_eq!(subs[1].language.as_deref(), Some("eng"));
        assert_eq!(subs[1].subtitle_title.as_deref(), Some("English"));
        assert!(subs
            .iter()
            .all(|s| s.codec_name.as_deref() == Some("subrip")));

        let tracks_mkv = MediaInspector::inspect(player_fixture("tracks.mkv")).expect("tracks.mkv");
        let mkv_subs: Vec<_> = tracks_mkv
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Subtitle)
            .collect();
        assert!(
            mkv_subs.len() >= 3,
            "expected text + bitmap subtitle tracks in tracks.mkv: {mkv_subs:?}"
        );
        assert!(mkv_subs
            .iter()
            .any(|s| s.codec_name.as_deref() == Some("hdmv_pgs_subtitle")));

        let tracks_mp4 = MediaInspector::inspect(player_fixture("tracks.mp4")).expect("tracks.mp4");
        let mp4_subs: Vec<_> = tracks_mp4
            .streams
            .iter()
            .filter(|s| s.kind == StreamKind::Subtitle)
            .collect();
        assert_eq!(mp4_subs.len(), 2);
    }
}

#[test]
fn native_audio_decodes_real_dual_pcm_mkv_and_wav_clips_without_ffmpeg() {
    let dual = player_fixture("dual-audio.mkv");

    for track_index in [0u32, 1u32] {
        let wav = extract_wav_16k_mono_bytes(&dual, track_index, Some((500, 1500)), || false)
            .expect("decode opus track to 16k wav");
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let sample_rate = u32::from_le_bytes([wav[24], wav[25], wav[26], wav[27]]);
        let channels = u16::from_le_bytes([wav[22], wav[23]]);
        assert_eq!((sample_rate, channels), (16_000, 1));
        assert!(
            (28_000..=32_100).contains(&wav.len()),
            "unexpected 1s 16kHz mono wav length: {}",
            wav.len()
        );
        let peak = wav[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&b| i16::from_le_bytes(b).unsigned_abs())
            .max()
            .unwrap_or(0);
        assert!(
            peak > 500,
            "expected audible Opus tone on track {track_index}, peak={peak}"
        );
    }

    // Cancellation stops cleanly.
    assert!(extract_wav_16k_mono_bytes(&dual, 0, Some((0, 1000)), || true).is_err());
    // Out-of-range audio track fails cleanly.
    assert!(extract_wav_16k_mono_bytes(&dual, 9, Some((0, 1000)), || false).is_err());

    // Public APIs (`capture_audio_clip(Wav)`, `review_levels`, `review_audio`) work natively.
    let clip = capture_audio_clip(
        &dual,
        1000,
        2000,
        AudioClipOptions {
            encoding: AudioClipEncoding::Wav,
            audio_track_index: 1,
        },
    )
    .expect("capture_audio_clip WAV");
    assert_eq!(&clip[0..4], b"RIFF");

    let levels = review_levels(&dual, 1000, 1500, || false).expect("review_levels");
    assert!((8..=10).contains(&levels.len()), "levels={levels:?}");
    let rev_wav = review_audio(&dual, 1000, 1500, || false).expect("review_audio");
    assert_eq!(&rev_wav[0..4], b"RIFF");

    let native_levels = review_levels_native(&dual, 1000, 1500, || false).expect("native levels");
    assert_eq!(native_levels.len(), levels.len());
}

#[test]
fn native_audio_marks_detect_silence_and_loudness_peaks_without_ffmpeg() {
    let dir = tempfile::tempdir().expect("tempdir");
    let rate = 48_000u32;
    let tone = |secs: f32, amp: f32| -> Vec<f32> {
        let n = (rate as f32 * secs) as usize;
        (0..n)
            .map(|i| amp * (TAU * 440.0 * i as f32 / rate as f32).sin())
            .collect()
    };

    let mut gap = tone(1.5, 0.5);
    gap.extend(vec![0.0; (rate * 2) as usize]);
    gap.extend(tone(1.5, 0.5));
    let gap_wav = dir.path().join("gap.wav");
    std::fs::write(&gap_wav, encode_wav_pcm16_mono(&gap, rate).unwrap()).unwrap();

    let native_silences = detect_silence_native(&gap_wav, 0.0, 5.0, -30, 0.5).unwrap();
    let public_silences = detect_silence(&gap_wav, 0.0, 5.0, -30, 0.5).unwrap();
    assert_eq!(native_silences, public_silences);
    assert_eq!(public_silences.len(), 1);
    assert!((public_silences[0].start_ms as i64 - 1500).abs() < 100);
    assert!((public_silences[0].end_ms as i64 - 3500).abs() < 100);

    let mut burst = tone(2.0, 0.04);
    burst.extend(tone(1.0, 0.85));
    burst.extend(tone(2.0, 0.04));
    let burst_wav = dir.path().join("burst.wav");
    std::fs::write(&burst_wav, encode_wav_pcm16_mono(&burst, rate).unwrap()).unwrap();

    let native_peaks = detect_loudness_peaks_native(&burst_wav, 0.0, 5.0).unwrap();
    let public_peaks = detect_loudness_peaks(&burst_wav, 0.0, 5.0).unwrap();
    assert_eq!(native_peaks, public_peaks);
    assert_eq!(public_peaks.len(), 1);
    assert!((public_peaks[0].at_ms as i64 - 2500).abs() < 600);
}

#[test]
fn shared_audio_window_matches_separate_detectors_and_stops_on_cancel() {
    use dawnsight_media::alhazen_audio::analyze_audio_window;
    use std::cell::Cell;
    let dir = tempfile::tempdir().unwrap();
    for rate in [16_000_u32, 44_100, 48_000] {
        let wav = dir.path().join(format!("{rate}.wav"));
        let pcm: Vec<_> = (0..rate * 4)
            .map(|n| {
                let t = n as f32 / rate as f32;
                let a = if (1.0..2.0).contains(&t) {
                    0.0
                } else if (2.4..3.2).contains(&t) {
                    0.82
                } else {
                    // The background RMS must stay above the -30 dB silence threshold.
                    0.08
                };
                a * (TAU * 440.0 * t).sin()
            })
            .collect();
        std::fs::write(&wav, encode_wav_pcm16_mono(&pcm, rate).unwrap()).unwrap();
        let combined = analyze_audio_window(&wav, 137, 3919, || false).unwrap();
        assert_eq!(
            combined.silences,
            detect_silence(&wav, 0.137, 3.919, -30, 0.5).unwrap()
        );
        assert_eq!(
            combined.peaks,
            detect_loudness_peaks(&wav, 0.137, 3.919).unwrap()
        );
        assert_eq!(combined.silences.len(), 1);
        assert!(combined.silences[0].start_ms.abs_diff(1000) < 40);
        assert!(combined.silences[0].end_ms.abs_diff(2000) < 40);
        assert!(combined
            .peaks
            .iter()
            .any(|p| (2300..=3500).contains(&p.at_ms)));
        let polls = Cell::new(0);
        let cancelled = analyze_audio_window(&wav, 137, 3919, || {
            polls.set(polls.get() + 1);
            polls.get() >= 4
        });
        assert!(cancelled.is_err());
        assert_eq!(polls.get(), 4);
        assert!(analyze_audio_window(&wav, 3919, 137, || false).is_err());
    }
}

#[test]
fn desktop_resources_and_ci_exclude_external_media_tools() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for rel in [
        "apps/desktop/src-tauri/tauri.conf.json",
        "apps/desktop/src-tauri/tauri.linux.conf.json",
        "apps/desktop/src-tauri/tauri.macos.conf.json",
        "apps/desktop/src-tauri/tauri.windows.conf.json",
        ".github/actions/setup-native-tools/action.yml",
    ] {
        let body = std::fs::read_to_string(root.join(rel)).expect("packaging manifest");
        if rel.ends_with(".json") {
            serde_json::from_str::<serde_json::Value>(&body).expect("valid Tauri configuration");
        }
        let lower = body.to_ascii_lowercase();
        for forbidden in ["ffmpeg", "ffprobe", "libmpv", "native/mpv"] {
            assert!(!lower.contains(forbidden), "{rel} reintroduces {forbidden}");
        }
    }
}

#[test]
fn desktop_bundles_current_license_and_alhazen_notice() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let desktop = root.join("apps/desktop/src-tauri");
    let config: serde_json::Value = serde_json::from_slice(
        &std::fs::read(desktop.join("tauri.conf.json")).expect("desktop manifest"),
    )
    .expect("valid desktop manifest");
    let resources = &config["bundle"]["resources"];
    for (source, destination, expected) in [
        (
            "../../../LICENSE",
            "licenses/Apache-2.0.txt",
            "Apache License",
        ),
        (
            "../../../licenses/alhazen-core-NOTICE.txt",
            "licenses/alhazen-core-NOTICE.txt",
            "alhazen-core",
        ),
        (
            "../../../vendor/dirs-sys/LICENSE-MIT",
            "licenses/dirs-sys-MIT.txt",
            "dirs-rs contributors",
        ),
        (
            "../../../THIRD_PARTY_NOTICES.md",
            "licenses/THIRD_PARTY_NOTICES.md",
            "Apache",
        ),
    ] {
        assert_eq!(resources[source], destination);
        let text = std::fs::read_to_string(desktop.join(source)).expect("license resource");
        assert!(
            text.contains(expected),
            "unexpected license resource {source}"
        );
    }
    let license = std::fs::read_to_string(root.join("LICENSE")).expect("Dawnsight license");
    assert!(license.contains("Version 2.0, January 2004"));
    assert!(!resources.to_string().contains("Dawnsight-GPL"));
}
