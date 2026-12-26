//! An explicit chapter request only narrows the already watched transcript.
//! Chapter titles, AI summaries and draft boundaries are never model input.
use super::AcpError;
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::WatchCoverage;
use dawnsight_media::{MediaChapter, MediaInspector};
use std::path::PathBuf;

pub(super) fn split(text: &str) -> Result<(Option<usize>, &str), AcpError> {
    let text = text.trim();
    let Some((prefix, question)) = text.split_once(['：', ':']) else {
        return Ok((None, text));
    };
    let Some(number) = prefix
        .trim()
        .strip_prefix('第')
        .and_then(|s| s.strip_suffix('章'))
    else {
        return Ok((None, text));
    };
    let invalid = || AcpError::bad_request("请用数字指定章节并输入问题，例如「第2章：谁开了门？」");
    let number = number.trim();
    if question.trim().is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let index = number
        .parse::<usize>()
        .ok()
        .and_then(|n| n.checked_sub(1))
        .ok_or_else(invalid)?;
    Ok((Some(index), question.trim()))
}

fn bounds(mut chapters: Vec<MediaChapter>, index: usize, duration: u64) -> Option<(u64, u64)> {
    chapters.sort_by_key(|chapter| chapter.start_ms);
    let chapter = chapters.get(index)?;
    let start = chapter.start_ms;
    let end = chapter.end_ms?;
    if start >= end
        || end > duration
        || chapters[..index]
            .iter()
            .any(|c| c.end_ms.is_none_or(|at| at > start || at <= c.start_ms))
        || chapters.get(index + 1).is_some_and(|c| c.start_ms < end)
    {
        return None;
    }
    Some((start, end))
}

pub(super) fn restrict(
    coverage: WatchCoverage,
    chapter: Option<usize>,
    file: &FileRevision,
    resources: Option<&PathBuf>,
) -> Result<WatchCoverage, AcpError> {
    let Some(index) = chapter else {
        return Ok(coverage);
    };
    let invalid = || AcpError::bad_request("无法核验所选视频的内嵌章节，请检查章节编号或调整选集");
    // Probe the selected local file directly. Never fall back to a different
    // edition, chapter list or the entire episode for a scoped question.
    let info =
        MediaInspector::probe_fresh_with(&file.canonical, resources).map_err(|_| invalid())?;
    if FileRevision::read(&file.canonical).ok().as_ref() != Some(file) {
        return Err(invalid());
    }
    let (start, end) =
        bounds(info.chapters, index, info.duration_ms.ok_or_else(invalid)?).ok_or_else(invalid)?;
    Ok(coverage.within(start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_prefixes_narrow_a_question_and_invalid_scopes_fail_closed() {
        assert_eq!(split(" 第2章： 谁开门？ ").unwrap(), (Some(1), "谁开门？"));
        assert_eq!(split("第 1 章:abc").unwrap(), (Some(0), "abc"));
        for text in ["第2章说了什么", "他问第2章：谁开门", "「第2章：开门」"] {
            assert_eq!(split(text).unwrap(), (None, text));
        }
        for text in [
            "第0章：谁",
            "第1章： ",
            "第二章：谁",
            "第999999999999999999999章:谁",
        ] {
            assert!(split(text).is_err());
        }
    }

    #[test]
    fn use_chronological_boundaries_not_titles_or_container_ids() {
        let part = |start, end| MediaChapter {
            id: 17,
            start_ms: start,
            end_ms: end,
            title: Some("后续剧情".into()),
        };
        let chapters = vec![part(30, Some(50)), part(0, Some(30))];
        assert_eq!(bounds(chapters.clone(), 1, 50), Some((30, 50)));
        assert_eq!(bounds(chapters.clone(), 1, 49), None);
        assert_eq!(bounds(chapters, 2, 50), None);
        assert_eq!(bounds(vec![part(10, None)], 0, 50), None);
        assert_eq!(bounds(vec![part(10, Some(10))], 0, 50), None);
        for i in 0..2 {
            assert_eq!(
                bounds(vec![part(0, Some(31)), part(30, Some(40))], i, 50),
                None
            );
        }
    }
}
