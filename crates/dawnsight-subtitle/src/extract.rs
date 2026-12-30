//! Extract embedded text through the native demuxer on a separate reader.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use alhazen_core::subtitle::SubtitleCue;

use crate::error::SubtitleError;
use crate::model::Cue;
use crate::parse::{clean_srt_text, parse_subtitle_text, sort_and_number};

const BITMAP_CODECS: &[&str] = &[
    "hdmv_pgs_subtitle",
    "pgssub",
    "pgs",
    "dvd_subtitle",
    "dvb_subtitle",
    "xsub",
    "s_hdmv/pgs",
    "s_vobsub",
    "s_dvbsub",
];

pub fn is_bitmap_codec(codec: Option<&str>) -> bool {
    codec
        .map(|c| BITMAP_CODECS.iter().any(|b| c.eq_ignore_ascii_case(b)))
        .unwrap_or(false)
}

pub fn extract_text_subtitle_native(
    media_path: &Path,
    stream_index: u32,
) -> Result<(String, &'static str), SubtitleError> {
    let track = dawnsight_media::alhazen_probe::embedded_text(media_path, stream_index as usize)
        .map_err(SubtitleError::from)?
        .ok_or_else(|| SubtitleError::unsupported(Some("no embedded text at this stream index")))?;

    let srt = as_srt(track.cues())?;
    tracing::info!(
        stream_index,
        bytes = srt.len(),
        "subtitle track extracted natively via alhazen-core"
    );
    Ok((srt, "srt"))
}

/// Preserve the parser's cleanup, order and millisecond precision without
/// formatting every native timestamp as SRT and then parsing it back.
pub(crate) fn embedded_cues(source: &[SubtitleCue]) -> Result<Vec<Cue>, SubtitleError> {
    let mut cues = Vec::with_capacity(source.len());
    for cue in source {
        let plain = cue.plain_text();
        let text = plain.trim();
        if text.is_empty() || cue.end <= cue.start {
            continue;
        }
        // These can change format detection or block boundaries in the
        // exported SRT. Keep the existing interpretation for such tracks.
        if text.contains("Dialogue:")
            || text.contains("[Script Info]")
            || text.contains("-->")
            || (text.contains('\n') && text.lines().any(|line| line.trim().is_empty()))
        {
            return parse_subtitle_text(&as_srt(source)?);
        }
        let text = clean_srt_text(text);
        if !text.is_empty() {
            cues.push(Cue {
                index: 0,
                start_ms: cue.start.as_millis() as u64,
                end_ms: cue.end.as_millis() as u64,
                text,
            });
        }
    }
    if cues.is_empty() {
        // Preserve the distinction between an empty source and parse errors.
        return parse_subtitle_text(&as_srt(source)?);
    }
    sort_and_number(&mut cues);
    Ok(cues)
}

fn as_srt(source: &[SubtitleCue]) -> Result<String, SubtitleError> {
    let mut srt = String::new();
    let mut cue_num = 1usize;
    for cue in source {
        let plain = cue.plain_text();
        let trimmed = plain.trim();
        if trimmed.is_empty() || cue.end <= cue.start {
            continue;
        }
        let _ = writeln!(
            srt,
            "{cue_num}\n{} --> {}\n{trimmed}\n",
            format_srt_timestamp(cue.start),
            format_srt_timestamp(cue.end),
        );
        cue_num += 1;
    }

    if srt.trim().is_empty() {
        return Err(SubtitleError::extract_failed(Some(
            "no usable embedded text cues extracted",
        )));
    }

    Ok(srt)
}

fn format_srt_timestamp(duration: Duration) -> String {
    let total_ms = duration.as_millis() as u64;
    let ms = total_ms % 1000;
    let total_sec = total_ms / 1000;
    let sec = total_sec % 60;
    let total_min = total_sec / 60;
    let min = total_min % 60;
    let hours = total_min / 60;
    format!("{hours:02}:{min:02}:{sec:02},{ms:03}")
}

pub fn extract_text_subtitle(
    media_path: &Path,
    stream_index: u32,
    codec_name: Option<&str>,
) -> Result<(String, &'static str), SubtitleError> {
    if is_bitmap_codec(codec_name) {
        return Err(SubtitleError::unsupported(
            codec_name.or(Some("bitmap subtitle (no OCR)")),
        ));
    }

    extract_text_subtitle_native(media_path, stream_index)
}

pub fn read_external_subtitle(path: &Path) -> Result<(String, PathBuf), SubtitleError> {
    if !path.is_file() {
        return Err(SubtitleError::file_not_found(&path.to_string_lossy()));
    }
    let bytes = fs::read(path).map_err(|error| {
        tracing::warn!(%error, "failed to read external subtitle");
        SubtitleError::extract_failed(Some(&format!("read external subtitle: {error}")))
    })?;
    // Match the player on UTF-16 (including BOM-less files) and legacy
    // code pages. Preserve the original UTF-8 text used by export and caches.
    let content = if bytes.contains(&0) {
        alhazen_core::subtitle::decode_text(&bytes).into_owned()
    } else {
        String::from_utf8(bytes).unwrap_or_else(|error| {
            alhazen_core::subtitle::decode_text(error.as_bytes()).into_owned()
        })
    };
    Ok((content, path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_cues_match_exported_srt_including_cleanup_order_and_errors() {
        let line = |start, end, text: &str| SubtitleCue {
            start: Duration::from_micros(start),
            end: Duration::from_micros(end),
            text: text.into(),
        };
        let check = |source: &[SubtitleCue]| {
            let exported = as_srt(source).and_then(|srt| parse_subtitle_text(&srt));
            let native = embedded_cues(source);
            assert_eq!(
                native.map_err(|e| (e.code, e.message)),
                exported.map_err(|e| (e.code, e.message))
            );
        };
        check(&[
            line(
                4_500_999,
                9_000_321,
                "  <b>中文</b> &amp; English\n<i>第二行</i> ",
            ),
            line(2_001, 2_800, "A"),
            line(2_000, 5_000, "B"),
            line(8_000, 8_000, "ignored"),
            line(70_000, 90_000, "  "),
            line(1_000, 2_000, r"{\i1}word\Nnext"),
        ]);
        for text in [
            "",
            "a\n\nb",
            "Dialogue: words",
            "[Script Info]",
            "a --> b.",
            "&lt;tag&gt;",
        ] {
            check(&[line(0, 1_000_000, text)]);
        }
        check(&[]);
    }

    #[test]
    fn bitmap_codecs_detected() {
        assert!(is_bitmap_codec(Some("hdmv_pgs_subtitle")));
        assert!(is_bitmap_codec(Some("DVD_SUBTITLE")));
        assert!(is_bitmap_codec(Some("S_HDMV/PGS")));
        assert!(!is_bitmap_codec(Some("subrip")));
        assert!(!is_bitmap_codec(None));
    }

    #[test]
    fn bitmap_extract_is_unsupported_chinese() {
        let err = extract_text_subtitle(Path::new("x.mkv"), 2, Some("pgssub")).expect_err("bmp");
        assert_eq!(
            err.code,
            crate::error::SubtitleErrorCode::UnsupportedSubtitle
        );
        assert_eq!(err.message, "不支持该字幕格式");
        assert_eq!(err.details.as_deref(), Some("pgssub"));
    }
}
