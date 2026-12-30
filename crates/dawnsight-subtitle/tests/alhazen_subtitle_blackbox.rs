//! Black-box integration gates proving embedded subtitle discovery and text
//! extraction run natively via Apache-2.0 `alhazen-core` without `ffprobe`/`ffmpeg`.

use std::path::{Path, PathBuf};

use dawnsight_media::alhazen_probe::{display_subtitle, AssInput, DisplaySubtitle};
use dawnsight_subtitle::extract::extract_text_subtitle_native;
use dawnsight_subtitle::{SubtitleErrorCode, SubtitleService};

fn player_fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dawnsight-player/tests/fixtures")
        .join(name)
}

#[test]
fn embedded_mkv_and_mp4_subtitles_extract_natively_without_ffmpeg() {
    for (file, expected) in [
        ("tracks.mkv", [(1u32, "First"), (2u32, "Second")]),
        ("tracks.mp4", [(1u32, "First"), (2u32, "Second")]),
    ] {
        let path = player_fixture(file);
        let choices = SubtitleService::list_choices(&path).expect("list choices");
        for (stream_index, text) in expected {
            let (srt, fmt) =
                extract_text_subtitle_native(&path, stream_index).expect("native extract");
            assert_eq!(fmt, "srt");
            assert!(srt.contains(text), "{file} stream {stream_index}: {srt}");

            let choice_id = format!("embedded:{stream_index}");
            assert!(
                choices.iter().any(|c| c.id == choice_id && c.supported),
                "{file}: expected supported choice {choice_id} in {choices:?}"
            );
            let transcript =
                SubtitleService::load_choice(&path, &choice_id).expect("load transcript");
            let display = display_subtitle(&path, stream_index as usize)
                .unwrap()
                .unwrap();
            let cues = display.text().cues();
            assert_eq!(transcript.cues.len(), cues.len());
            for (cue, shown) in transcript.cues.iter().zip(cues) {
                assert_eq!(cue.text, shown.plain_text());
                assert_eq!(u128::from(cue.start_ms), shown.start.as_millis());
                assert_eq!(u128::from(cue.end_ms), shown.end.as_millis());
            }
            let choice = choices.iter().find(|c| c.id == choice_id).unwrap();
            assert_eq!(transcript.choice_id, choice.id);
            assert_eq!(transcript.codec_name, choice.codec_name);
            assert_eq!(transcript.language, choice.language);
            assert_eq!(
                transcript.cues,
                dawnsight_subtitle::parse::parse_subtitle_text(&srt).unwrap()
            );
            assert_eq!(transcript.cues.len(), 1);
            assert_eq!(transcript.cues[0].text, text);
            assert_eq!(transcript.stream_index, Some(stream_index));
        }
    }

    // Bitmap PGS track in tracks.mkv must be listed as unsupported and refused cleanly.
    let tracks_mkv = player_fixture("tracks.mkv");
    let choices = SubtitleService::list_choices(&tracks_mkv).expect("list tracks.mkv");
    let bitmap = choices
        .iter()
        .find(|c| !c.supported)
        .expect("expected bitmap subtitle choice in tracks.mkv");
    let err = SubtitleService::load_choice(&tracks_mkv, &bitmap.id).unwrap_err();
    assert_eq!(err.code, SubtitleErrorCode::UnsupportedSubtitle);
    assert!(err
        .message
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));

    // Multi-segment dual-language MKV fixture.
    let dual = player_fixture("dual-audio.mkv");
    let zh = SubtitleService::load_choice(&dual, "embedded:2").expect("zh transcript");
    let en = SubtitleService::load_choice(&dual, "embedded:4").expect("en transcript");
    assert!(zh
        .cues
        .iter()
        .any(|cue| cue.text.contains("中文 · 第 2 段")));
    assert!(en
        .cues
        .iter()
        .any(|cue| cue.text.contains("English · Part 1")));
}

#[test]
fn interleaved_audio_and_subtitles_use_full_stream_indices() {
    let media = player_fixture("dual-audio.mkv");
    for (index, expected) in [(2, "中文 · 第 1 段"), (4, "English · Part 1")] {
        let transcript = SubtitleService::load_choice(&media, format!("embedded:{index}")).unwrap();
        assert_eq!(transcript.stream_index, Some(index));
        assert_eq!(transcript.cues[0].text, expected);
    }
    for index in [0, 1, 3, 19, 42] {
        assert!(extract_text_subtitle_native(&media, index).is_err());
    }
    for id in [
        "embedded:0",
        "embedded:1",
        "embedded:+2",
        "embedded:02",
        "embedded:2 ",
        "embedded:19",
        "embedded:42",
        "embedded:4294967296",
    ] {
        let error = SubtitleService::load_choice(&media, id).unwrap_err();
        assert_eq!(error.code, SubtitleErrorCode::ExtractFailed);
        assert_eq!(error.message, "无法提取字幕");
    }
}

#[test]
#[ignore = "generate DAWNSIGHT_ASS_FIXTURE per docs/native-ass.md"]
fn raw_drawing_survives_for_playback_only() {
    let path = PathBuf::from(std::env::var_os("DAWNSIGHT_ASS_FIXTURE").unwrap());
    let transcript = SubtitleService::load_choice(&path, "embedded:1").unwrap();
    let DisplaySubtitle::Styled {
        layout,
        raw: Some(AssInput::Matroska(raw)),
        fonts: Some(_),
    } = display_subtitle(&path, 1).unwrap().unwrap()
    else {
        panic!("missing raw ASS or attachment directory");
    };
    assert_eq!(raw.packets.len(), 4);
    assert_eq!(layout.text().cues().len(), 3);
    let actual = transcript
        .cues
        .iter()
        .map(|x| (x.start_ms, x.end_ms, x.text.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        actual,
        [
            (0, 1000, "First, line\nSecond"),
            (1000, 3000, "Moving"),
            (1500, 2000, "Overlap")
        ]
    );
}
