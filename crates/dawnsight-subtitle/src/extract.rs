//! Extract embedded subtitle tracks natively via `alhazen-core` (zero `ffmpeg` spawn for
//! MKV/MP4), falling back to external `ffmpeg` only for legacy containers.

#[cfg(alhazen_local_subtitles)]
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(alhazen_local_subtitles)]
use std::time::Duration;

use crate::error::{SubtitleError, SubtitleErrorCode};
use dawnsight_media::process::command;
use dawnsight_media::tools::resolve_ffmpeg;

const BITMAP_CODECS: &[&str] = &[
    "hdmv_pgs_subtitle",
    "pgssub",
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

#[cfg(alhazen_local_subtitles)]
pub fn extract_text_subtitle_native(
    media_path: &Path,
    stream_index: u32,
) -> Result<(String, &'static str), SubtitleError> {
    use alhazen_core::demux::{self, ContainerFormat, Demuxer, MatroskaDemuxer, Mp4Demuxer};
    use alhazen_core::source::FileSource;
    use alhazen_core::subtitle::{extract_track, SubtitleTrackInfo};

    if !media_path.is_file() {
        return Err(SubtitleError::file_not_found(&media_path.to_string_lossy()));
    }

    let mut source = FileSource::open(media_path).map_err(|error| {
        SubtitleError::extract_failed(Some(&format!("alhazen open media: {error}")))
    })?;
    let format = demux::probe(&mut source).map_err(|error| {
        SubtitleError::extract_failed(Some(&format!("alhazen probe container: {error}")))
    })?;
    let mut demuxer: Box<dyn Demuxer> = match format {
        Some(ContainerFormat::Matroska) => {
            Box::new(MatroskaDemuxer::open(Box::new(source)).map_err(|error| {
                SubtitleError::extract_failed(Some(&format!("alhazen open mkv: {error}")))
            })?)
        }
        Some(ContainerFormat::Mp4) => {
            Box::new(Mp4Demuxer::open(Box::new(source)).map_err(|error| {
                SubtitleError::extract_failed(Some(&format!("alhazen open mp4: {error}")))
            })?)
        }
        _ => {
            return Err(SubtitleError::extract_failed(Some(
                "container not handled by native subtitle extractor",
            )));
        }
    };

    let streams = demuxer.streams();
    let stream = streams.get(stream_index as usize).ok_or_else(|| {
        SubtitleError::extract_failed(Some(&format!(
            "subtitle stream index {stream_index} out of range"
        )))
    })?;
    let info = SubtitleTrackInfo::from_stream(stream).ok_or_else(|| {
        SubtitleError::extract_failed(Some(&format!("stream {stream_index} is not a subtitle")))
    })?;
    if !info.is_text() {
        return Err(SubtitleError::unsupported(Some(&info.codec.to_string())));
    }
    if streams.iter().filter(|s| s.id == info.id).count() != 1 {
        return Err(SubtitleError::extract_failed(Some(
            "ambiguous container stream id",
        )));
    }

    let extracted = extract_track(demuxer.as_mut(), info.id)
        .map_err(|error| {
            SubtitleError::extract_failed(Some(&format!("alhazen extract subtitle: {error}")))
        })?
        .ok_or_else(|| SubtitleError::extract_failed(Some("subtitle track disappeared")))?;

    let mut srt = String::new();
    let mut cue_num = 1usize;
    for cue in extracted.track.cues() {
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

    tracing::info!(
        stream_index,
        cues = cue_num - 1,
        bytes = srt.len(),
        "subtitle track extracted natively via alhazen-core"
    );
    Ok((srt, "srt"))
}

#[cfg(alhazen_local_subtitles)]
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

    #[cfg(alhazen_local_subtitles)]
    {
        match extract_text_subtitle_native(media_path, stream_index) {
            Ok(result) => Ok(result),
            Err(error)
                if matches!(
                    error.code,
                    SubtitleErrorCode::UnsupportedSubtitle | SubtitleErrorCode::FileNotFound
                ) =>
            {
                Err(error)
            }
            Err(native_error) => {
                tracing::debug!(
                    stream_index,
                    details = ?native_error.details,
                    "native subtitle extraction declined; trying external ffmpeg fallback"
                );
                if let Ok(result) = extract_text_subtitle_ffmpeg(media_path, stream_index) {
                    return Ok(result);
                }
                Err(native_error)
            }
        }
    }

    #[cfg(not(alhazen_local_subtitles))]
    {
        let _ = SubtitleErrorCode::UnsupportedSubtitle;
        extract_text_subtitle_ffmpeg(media_path, stream_index)
    }
}

fn extract_text_subtitle_ffmpeg(
    media_path: &Path,
    stream_index: u32,
) -> Result<(String, &'static str), SubtitleError> {
    let ffmpeg = resolve_ffmpeg().map_err(SubtitleError::from)?;
    let temp_dir = std::env::temp_dir().join("dawnsight-subs");
    fs::create_dir_all(&temp_dir).map_err(|error| {
        tracing::warn!(%error, "subtitle temp dir create failed");
        SubtitleError::internal(Some(&format!("create subtitle temp dir: {error}")))
    })?;

    let stem = media_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("media");
    let safe_stem: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .take(40)
        .collect();

    // Prefer SRT; fall back to ASS.
    for (ext, codec_arg) in [("srt", "srt"), ("ass", "ass")] {
        let out = temp_dir.join(format!("{safe_stem}_{stream_index}.{ext}"));
        if out.exists() {
            let _ = fs::remove_file(&out);
        }

        let map = format!("0:{stream_index}");
        let output = command(&ffmpeg)
            .args([
                "-y",
                "-i",
                &media_path.to_string_lossy(),
                "-map",
                &map,
                "-c:s",
                codec_arg,
                &out.to_string_lossy(),
            ])
            .output()
            .map_err(|error| {
                tracing::warn!(%error, "ffmpeg subtitle spawn failed");
                SubtitleError::extract_failed(Some(&format!("ffmpeg spawn: {error}")))
            })?;

        if output.status.success() && out.is_file() {
            let content = fs::read_to_string(&out).map_err(|error| {
                tracing::warn!(%error, "failed to read extracted subtitle");
                SubtitleError::extract_failed(Some(&format!("read extracted subtitle: {error}")))
            })?;
            let _ = fs::remove_file(&out);
            if content.trim().is_empty() {
                continue;
            }
            tracing::info!(
                stream_index,
                format = ext,
                bytes = content.len(),
                "subtitle track extracted via external ffmpeg"
            );
            return Ok((content, ext));
        }

        let stderr = String::from_utf8_lossy(&output.stderr);
        tracing::warn!(
            stream_index,
            format = ext,
            %stderr,
            "ffmpeg subtitle extract attempt failed"
        );
        let _ = fs::remove_file(&out);
    }

    Err(SubtitleError::extract_failed(Some(
        "ffmpeg could not convert this track to SRT/ASS",
    )))
}

pub fn read_external_subtitle(path: &Path) -> Result<(String, PathBuf), SubtitleError> {
    if !path.is_file() {
        return Err(SubtitleError::file_not_found(&path.to_string_lossy()));
    }
    let content = fs::read_to_string(path).map_err(|error| {
        tracing::warn!(%error, "failed to read external subtitle");
        SubtitleError::extract_failed(Some(&format!("read external subtitle: {error}")))
    })?;
    Ok((content, path.to_path_buf()))
}

#[cfg(test)]
mod tests {
    use super::*;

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
