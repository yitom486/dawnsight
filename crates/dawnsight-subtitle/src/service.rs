//! SubtitleService — list choices (embedded + sidecar) and load transcripts.

use std::path::{Path, PathBuf};

use crate::error::SubtitleError;
use crate::extract;
use crate::model::{Cue, SubtitleChoice, SubtitleSource, Transcript};
use crate::parse::parse_subtitle_text;
use dawnsight_media::StreamKind;

const SIDECAR_EXTS: &[&str] = &["srt", "ass", "ssa", "vtt"];

pub struct SubtitleService;

impl SubtitleService {
    /// Discover supported sidecar subtitle files beside the media.
    pub fn discover_sidecars(path: impl AsRef<Path>) -> Vec<PathBuf> {
        discover_sidecars(path.as_ref())
    }

    /// Embedded subtitle streams + sidecar files next to the video (same stem / stem.*).
    pub fn list_choices(path: impl AsRef<Path>) -> Result<Vec<SubtitleChoice>, SubtitleError> {
        Self::list_choices_with(path, None)
    }

    /// Keep the Tauri resource argument for compatibility with existing callers.
    pub fn list_choices_with(
        path: impl AsRef<Path>,
        resource_dir: Option<&PathBuf>,
    ) -> Result<Vec<SubtitleChoice>, SubtitleError> {
        Self::choices_and_info(path, resource_dir).map(|(choices, _)| choices)
    }

    /// Also return the already probed container for track comparisons.
    pub fn choices_and_info(
        path: impl AsRef<Path>,
        resource_dir: Option<&PathBuf>,
    ) -> Result<(Vec<SubtitleChoice>, Option<dawnsight_media::MediaInfo>), SubtitleError> {
        let path = path.as_ref();
        require_media(path)?;

        let mut choices = Vec::new();

        #[cfg(test)]
        tests::PROBES.with(|count| count.set(count.get() + 1));
        let inspected = dawnsight_media::MediaInspector::inspect_with(path, resource_dir);
        match &inspected {
            Ok(info) => {
                for stream in info
                    .streams
                    .iter()
                    .filter(|s| s.kind == StreamKind::Subtitle)
                {
                    let supported = stream.subtitle_text;
                    let label = embedded_label(
                        stream.subtitle_title.as_deref(),
                        stream.language.as_deref(),
                        stream.codec_name.as_deref(),
                        stream.subtitle_forced,
                        supported,
                    );
                    choices.push(SubtitleChoice {
                        id: format!("embedded:{}", stream.index),
                        source: SubtitleSource::Embedded,
                        label,
                        supported,
                        stream_index: Some(stream.index),
                        external_path: None,
                        codec_name: stream.codec_name.clone(),
                        language: stream.language.clone(),
                    });
                }
            }
            Err(error) => {
                tracing::warn!(%error, "media inspect failed while listing subtitle choices");
            }
        }

        // Track IDs remain the source of identity when titles and languages coincide.
        let mut counts = std::collections::HashMap::new();
        for choice in &choices {
            *counts.entry(choice.label.clone()).or_insert(0) += 1;
        }
        for choice in &mut choices {
            if counts[&choice.label] > 1 {
                if let Some(index) = choice.stream_index {
                    choice.label.push_str(&format!(" · #{index}"));
                }
            }
        }

        choices.extend(
            discover_sidecars(path)
                .into_iter()
                .map(|sidecar| sidecar_choice(path, &sidecar)),
        );

        Ok((choices, inspected.ok()))
    }

    pub fn load_choice(
        media_path: impl AsRef<Path>,
        choice_id: impl AsRef<str>,
    ) -> Result<Transcript, SubtitleError> {
        let media_path = media_path.as_ref();
        let choice_id = choice_id.as_ref();
        if let Some(raw) = choice_id.strip_prefix("embedded:") {
            require_media(media_path)?;
            // Match the exact ID emitted by the picker, including its use
            // of full stream ordinals. Never alias e.g. "+1" or "01" to 1.
            let index = raw
                .parse::<u32>()
                .ok()
                .filter(|index| index.to_string() == raw)
                .ok_or_else(|| missing_choice(choice_id))?;
            #[cfg(test)]
            tests::PROBES.with(|count| count.set(count.get() + 1));
            let selected =
                dawnsight_media::alhazen_probe::embedded_subtitle(media_path, index as usize)
                    .map_err(|e| SubtitleError::extract_failed(e.details.as_deref()))?
                    .ok_or_else(|| missing_choice(choice_id))?;
            let track = selected
                .track
                .ok_or_else(|| SubtitleError::unsupported(Some(&selected.codec_name)))?;
            return Ok(Transcript {
                source_path: media_path.to_string_lossy().into_owned(),
                choice_id: choice_id.to_owned(),
                stream_index: Some(index),
                language: selected.language,
                codec_name: Some(selected.codec_name),
                cues: if track.format() == Some(alhazen_core::subtitle::SubtitleFormat::Ass) {
                    crate::parse::ass_cues(&track)?
                } else {
                    extract::embedded_cues(track.cues())?
                },
            });
        }
        let (choice, content) = Self::read_choice_text(media_path, choice_id)?;
        Ok(Transcript {
            source_path: choice
                .external_path
                .unwrap_or_else(|| media_path.to_string_lossy().into_owned()),
            choice_id: choice.id,
            stream_index: choice.stream_index,
            language: choice.language,
            codec_name: choice.codec_name,
            cues: parse_subtitle_text(&content)?,
        })
    }

    /// Resolve the live selection before reading its text. A caller with a
    /// parsed copy can compare the exact source before paying to parse again.
    pub fn read_choice_text(
        media_path: &Path,
        choice_id: &str,
    ) -> Result<(SubtitleChoice, String), SubtitleError> {
        // A sidecar does not depend on container streams. Resolve the exact ID
        // against the same directory listing as the picker on every read.
        let choice = if let Some(selected) = choice_id.strip_prefix("sidecar:") {
            require_media(media_path)?;
            discover_sidecars(media_path)
                .into_iter()
                .find(|path| path.to_string_lossy() == selected)
                .map(|path| sidecar_choice(media_path, &path))
        } else {
            Self::list_choices(media_path)?
                .into_iter()
                .find(|choice| choice.id == choice_id)
        }
        .ok_or_else(|| missing_choice(choice_id))?;

        if !choice.supported {
            return Err(SubtitleError::unsupported(
                choice
                    .codec_name
                    .as_deref()
                    .or(Some("bitmap subtitle (no OCR)")),
            ));
        }

        let content = match choice.source {
            SubtitleSource::Embedded => {
                let stream_index = choice.stream_index.ok_or_else(|| {
                    SubtitleError::internal(Some("embedded subtitle missing stream index"))
                })?;
                extract::extract_text_subtitle(
                    media_path,
                    stream_index,
                    choice.codec_name.as_deref(),
                )?
                .0
            }
            SubtitleSource::Sidecar => {
                let external = choice.external_path.as_deref().ok_or_else(|| {
                    SubtitleError::internal(Some("sidecar subtitle missing file path"))
                })?;
                extract::read_external_subtitle(Path::new(external))?.0
            }
        };
        Ok((choice, content))
    }

    pub fn excerpt_in_range(
        media_path: impl AsRef<Path>,
        choice_id: impl AsRef<str>,
        center_ms: u64,
        before_ms: u64,
        after_ms: u64,
    ) -> Result<Vec<Cue>, SubtitleError> {
        let transcript = Self::load_choice(media_path, choice_id)?;
        let start_ms = center_ms.saturating_sub(before_ms);
        let end_ms = center_ms.saturating_add(after_ms);
        Ok(transcript
            .cues
            .into_iter()
            .filter(|cue| cue.end_ms > start_ms && cue.start_ms < end_ms)
            .collect())
    }
}

fn missing_choice(choice_id: &str) -> SubtitleError {
    SubtitleError::extract_failed(Some(&format!("subtitle choice not found: {choice_id}")))
}

fn embedded_label(
    title: Option<&str>,
    language: Option<&str>,
    codec: Option<&str>,
    forced: bool,
    supported: bool,
) -> String {
    let name = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| match language.unwrap_or("und") {
            "zh-Hans" | "zh-CN" => "简体中文",
            "zh-Hant" | "zh-TW" => "繁体中文",
            "zh" | "chi" | "zho" => "中文",
            "ko" | "kor" => "韩语",
            "ja" | "jpn" => "日语",
            "en" | "eng" => "英语",
            "und" | "" => "未标注语言",
            other => other,
        });
    let kind = if forced { " · 强制" } else { "" };
    let suffix = if supported {
        ""
    } else if extract::is_bitmap_codec(codec) {
        "（仅画面）"
    } else {
        "（暂不支持）"
    };
    format!("内嵌 · {name}{kind} · {}{suffix}", codec.unwrap_or("sub"))
}

fn require_media(path: &Path) -> Result<(), SubtitleError> {
    if !path.is_file() {
        return Err(SubtitleError::file_not_found(&path.to_string_lossy()));
    }
    Ok(())
}

fn sidecar_choice(media_path: &Path, sidecar: &Path) -> SubtitleChoice {
    let external = sidecar.to_string_lossy().into_owned();
    let ext = sidecar
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("sub")
        .to_ascii_lowercase();
    let name = sidecar
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("subtitle");
    let language = language_hint_from_sidecar_name(media_path, sidecar);
    let label = match &language {
        Some(lang) => format!("外挂 · {lang} · {name}"),
        None => format!("外挂 · {name}"),
    };
    SubtitleChoice {
        id: format!("sidecar:{external}"),
        source: SubtitleSource::Sidecar,
        label,
        supported: true,
        stream_index: None,
        external_path: Some(external),
        codec_name: Some(ext),
        language,
    }
}

fn discover_sidecars(media_path: &Path) -> Vec<PathBuf> {
    let Some(parent) = media_path.parent() else {
        return Vec::new();
    };
    let Some(stem) = media_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let stem_lower = stem.to_ascii_lowercase();
    let prefix = format!("{stem_lower}.");

    let mut found = Vec::new();
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(_) => return found,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        if !SIDECAR_EXTS.iter().any(|e| ext.eq_ignore_ascii_case(e)) {
            continue;
        }
        let Some(file_stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let file_stem_lower = file_stem.to_ascii_lowercase();
        // Exact: video.srt
        // Prefixed: video.en.srt / video.zh-CN.ass
        if (file_stem_lower == stem_lower || file_stem_lower.starts_with(&prefix)) && path.is_file()
        {
            found.push(path);
        }
    }

    found.sort();
    found
}

fn language_hint_from_sidecar_name(media_path: &Path, sidecar: &Path) -> Option<String> {
    let media_stem = media_path.file_stem()?.to_str()?.to_ascii_lowercase();
    let side_stem = sidecar.file_stem()?.to_str()?.to_ascii_lowercase();
    if side_stem == media_stem {
        return None;
    }
    let prefix = format!("{media_stem}.");
    side_stem.strip_prefix(&prefix).map(|rest| rest.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::SubtitleErrorCode;
    use std::cell::Cell;
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

    thread_local! {
        pub(super) static PROBES: Cell<usize> = const { Cell::new(0) };
    }

    fn temp_dir(label: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "dawnsight-sub-{label}-{}-{stamp}",
            std::process::id()
        ));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn distinguishes_tracks_with_the_same_language_and_codec() {
        let label = |title| embedded_label(Some(title), Some("chi"), Some("subrip"), false, true);
        assert_eq!(label(" 简体中文 "), "内嵌 · 简体中文 · subrip");
        assert_eq!(label("繁体中文"), "内嵌 · 繁体中文 · subrip");
        assert_eq!(label(" "), "内嵌 · 中文 · subrip");
        assert_ne!(label("Korean (CC)"), label("Korean (SDH)"));
        assert_eq!(
            embedded_label(None, Some("eng"), Some("pgs"), true, false),
            "内嵌 · 英语 · 强制 · pgs（仅画面）"
        );
        assert_eq!(
            embedded_label(None, Some("eng"), Some("unknown"), false, false),
            "内嵌 · 英语 · unknown（暂不支持）"
        );
    }

    #[test]
    fn discovers_same_stem_sidecar() {
        let dir = temp_dir("discover");
        let video = dir.join("movie.mkv");
        let sub = dir.join("movie.srt");
        let sub_lang = dir.join("movie.en.srt");
        let other = dir.join("other.srt");
        let _ = fs::write(&video, b"x");
        let _ = fs::write(&sub, b"1\n00:00:01,000 --> 00:00:02,000\nHi\n");
        let _ = fs::write(&sub_lang, b"1\n00:00:01,000 --> 00:00:02,000\nHi\n");
        let _ = fs::write(&other, b"1\n00:00:01,000 --> 00:00:02,000\nHi\n");

        let found = discover_sidecars(&video);
        let names: Vec<_> = found
            .iter()
            .filter_map(|p| p.file_name().and_then(|n| n.to_str()).map(str::to_string))
            .collect();
        let _ = fs::remove_dir_all(&dir);

        assert!(names.iter().any(|n| n == "movie.srt"));
        assert!(names.iter().any(|n| n == "movie.en.srt"));
        assert!(!names.iter().any(|n| n == "other.srt"));
    }

    #[test]
    fn sidecar_transcript_matches_playback_across_encodings_and_skips_drawings() {
        use dawnsight_media::alhazen_probe::DisplaySubtitle;
        let dir = temp_dir("ass-transcript");
        let video = dir.join("episode.mkv");
        let file = dir.join("episode.ja.ass");
        fs::write(&video, b"unused").unwrap();
        let choice = format!("sidecar:{}", file.display());
        let script = concat!(
            "[script info]\r\n[events]\r\nFormat: End, Layer, Start, Text\r\n",
            "Dialogue: 0:00:03.34,0,0:00:02.12,{\\i1}東京, 杭州 --> A.\\N한국어\r\n",
            "Dialogue: 0:00:04.00,0,0:00:03.50,{\\p1}m 0 0 l 30 40\\N\r\n"
        );
        let le: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let be: Vec<_> = script.encode_utf16().flat_map(u16::to_be_bytes).collect();
        for bytes in [
            script.as_bytes().to_vec(),
            [vec![0xff, 0xfe], le.clone()].concat(),
            [vec![0xfe, 0xff], be.clone()].concat(),
            le,
            be,
        ] {
            fs::write(&file, &bytes).unwrap();
            let display = DisplaySubtitle::sidecar(bytes);
            let transcript = SubtitleService::load_choice(&video, &choice).unwrap();
            assert_eq!(transcript.cues.len(), 1);
            assert_eq!(display.text().cues().len(), 1);
            let visible = &display.text().cues()[0];
            let line = &transcript.cues[0];
            assert_eq!(line.text, "東京, 杭州 --> A.\n한국어");
            assert_eq!(line.text, visible.plain_text());
            assert_eq!((line.start_ms, line.end_ms), (2120, 3340));
            assert_eq!(u128::from(line.start_ms), visible.start.as_millis());
            assert_eq!(u128::from(line.end_ms), visible.end.as_millis());
        }
        fs::write(
            &file,
            "[Events]\nDialogue: 0,0:00:00.00,0:00:01.00,Default,,0,0,0,,{\\p1}m 0 0 l 90 0",
        )
        .unwrap();
        assert_eq!(
            SubtitleService::load_choice(&video, &choice)
                .unwrap_err()
                .code,
            SubtitleErrorCode::ParseFailed
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn sidecar_reloads_preserve_picker_metadata_without_probing_video() {
        let dir = temp_dir("sidecar-reload");
        let video = dir.join("episode.webm");
        let sidecar = dir.join("EPISODE.zh-CN.SRT");
        fs::write(
            &video,
            include_bytes!("../../dawnsight-player/tests/fixtures/seek.webm"),
        )
        .unwrap();
        fs::write(&sidecar, "1\n00:00:01,000 --> 00:00:02,000\nOriginal\n").unwrap();
        PROBES.with(|count| count.set(0));
        let choice = SubtitleService::list_choices(&video)
            .unwrap()
            .into_iter()
            .find(|c| c.source == SubtitleSource::Sidecar)
            .unwrap();
        assert_eq!(choice.language.as_deref(), Some("zh-cn"));
        assert_eq!(choice.codec_name.as_deref(), Some("srt"));
        assert_eq!(choice.label, "外挂 · zh-cn · EPISODE.zh-CN.SRT");
        assert_eq!(PROBES.with(Cell::get), 1);
        let transcript = SubtitleService::load_choice(&video, &choice.id).unwrap();
        assert_eq!(transcript.choice_id, choice.id);
        assert_eq!(Some(transcript.source_path), choice.external_path);
        assert_eq!(transcript.language, choice.language);
        assert_eq!(transcript.codec_name, choice.codec_name);
        assert_eq!(transcript.stream_index, None);
        assert_eq!(transcript.cues[0].text, "Original");
        fs::write(&sidecar, "1\n00:00:01,000 --> 00:00:02,000\nChanged\n").unwrap();
        let updated = SubtitleService::load_choice(&video, &choice.id).unwrap();
        assert_eq!(updated.cues[0].text, "Changed");
        fs::remove_file(&sidecar).unwrap();
        let error = SubtitleService::load_choice(&video, &choice.id).unwrap_err();
        assert_eq!(error.code, SubtitleErrorCode::ExtractFailed);
        assert_eq!(PROBES.with(Cell::get), 1);
        assert!(SubtitleService::load_choice(&video, "embedded:999").is_err());
        assert_eq!(PROBES.with(Cell::get), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn explicit_sidecar_id_must_be_an_exact_discovered_entry_for_existing_media() {
        let dir = temp_dir("sidecar-scope");
        let video = dir.join("movie.mkv");
        let subtitle = dir.join("movie.srt");
        let child = dir.join("child");
        let text = "1\n00:00:01,000 --> 00:00:02,000\nPrivate\n";
        fs::create_dir(&child).unwrap();
        fs::write(&video, b"movie").unwrap();
        fs::write(&subtitle, text).unwrap();
        for other in [
            dir.join("movie2.srt"),
            dir.join("movie.txt"),
            child.join("movie.srt"),
        ] {
            fs::write(other, text).unwrap();
        }
        fs::create_dir(dir.join("movie.en.srt")).unwrap();
        PROBES.with(|count| count.set(0));
        for invalid in [
            dir.join("movie2.srt"),
            dir.join("movie.txt"),
            child.join("movie.srt"),
            child.join("..").join("movie.srt"),
            dir.join("movie.en.srt"),
        ] {
            let id = format!("sidecar:{}", invalid.display());
            let error = SubtitleService::load_choice(&video, id).unwrap_err();
            assert_eq!(error.code, SubtitleErrorCode::ExtractFailed);
            assert_eq!(error.message, "无法提取字幕");
        }
        fs::remove_file(&video).unwrap();
        let id = format!("sidecar:{}", subtitle.display());
        let error = SubtitleService::load_choice(&video, id).unwrap_err();
        assert_eq!(error.code, SubtitleErrorCode::FileNotFound);
        assert_eq!(PROBES.with(Cell::get), 0);
        fs::remove_dir_all(dir).unwrap();
    }
}
