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
        if !path.is_file() {
            return Err(SubtitleError::file_not_found(&path.to_string_lossy()));
        }

        let mut choices = Vec::new();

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

        for sidecar in discover_sidecars(path) {
            let ext = sidecar
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("sub")
                .to_ascii_lowercase();
            let name = sidecar
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("subtitle");
            let lang_hint = language_hint_from_sidecar_name(path, &sidecar);
            let label = match &lang_hint {
                Some(lang) => format!("外挂 · {lang} · {name}"),
                None => format!("外挂 · {name}"),
            };
            choices.push(SubtitleChoice {
                id: format!("sidecar:{}", sidecar.to_string_lossy()),
                source: SubtitleSource::Sidecar,
                label,
                supported: true,
                stream_index: None,
                external_path: Some(sidecar.to_string_lossy().to_string()),
                codec_name: Some(ext),
                language: lang_hint,
            });
        }

        Ok((choices, inspected.ok()))
    }

    pub fn load_choice(
        media_path: impl AsRef<Path>,
        choice_id: impl AsRef<str>,
    ) -> Result<Transcript, SubtitleError> {
        let media_path = media_path.as_ref();
        let choice_id = choice_id.as_ref();
        let choices = Self::list_choices(media_path)?;
        let choice = choices.iter().find(|c| c.id == choice_id).ok_or_else(|| {
            SubtitleError::extract_failed(Some(&format!("subtitle choice not found: {choice_id}")))
        })?;

        if !choice.supported {
            return Err(SubtitleError::unsupported(
                choice
                    .codec_name
                    .as_deref()
                    .or(Some("bitmap subtitle (no OCR)")),
            ));
        }

        match choice.source {
            SubtitleSource::Embedded => {
                let stream_index = choice.stream_index.ok_or_else(|| {
                    SubtitleError::internal(Some("embedded subtitle missing stream index"))
                })?;
                let (content, _format) = extract::extract_text_subtitle(
                    media_path,
                    stream_index,
                    choice.codec_name.as_deref(),
                )?;
                let cues = parse_subtitle_text(&content)?;
                Ok(Transcript {
                    source_path: media_path.to_string_lossy().to_string(),
                    choice_id: choice.id.clone(),
                    stream_index: Some(stream_index),
                    language: choice.language.clone(),
                    codec_name: choice.codec_name.clone(),
                    cues,
                })
            }
            SubtitleSource::Sidecar => {
                let external = choice.external_path.as_deref().ok_or_else(|| {
                    SubtitleError::internal(Some("sidecar subtitle missing file path"))
                })?;
                let (content, path_buf) = extract::read_external_subtitle(Path::new(external))?;
                let cues = parse_subtitle_text(&content)?;
                Ok(Transcript {
                    source_path: path_buf.to_string_lossy().to_string(),
                    choice_id: choice.id.clone(),
                    stream_index: None,
                    language: choice.language.clone(),
                    codec_name: choice.codec_name.clone(),
                    cues,
                })
            }
        }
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

fn discover_sidecars(media_path: &Path) -> Vec<PathBuf> {
    let Some(parent) = media_path.parent() else {
        return Vec::new();
    };
    let Some(stem) = media_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let stem_lower = stem.to_ascii_lowercase();

    let mut found = Vec::new();
    let entries = match std::fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(_) => return found,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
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
        if file_stem_lower == stem_lower || file_stem_lower.starts_with(&format!("{stem_lower}.")) {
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
    use std::fs;
    use std::time::{SystemTime, UNIX_EPOCH};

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
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("dawnsight-sub-discover-{stamp}"));
        let _ = fs::create_dir_all(&dir);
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
}
