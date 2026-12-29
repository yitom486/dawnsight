//! Read-only evidence for ordinary chat; never opens the chapter task database.
use std::{borrow::Cow, path::Path};

use dawnsight_core::tool_contract as contract;
use dawnsight_media::MediaChapter;
use dawnsight_subtitle::model::Cue;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    snapshot::{DawnsightMcpSnapshot, PromptAnchor},
    tools::{
        load_tool_transcript, require_anchor, snapshot_duration_ms, text_result,
        transcript::{Track, TranscriptRequest},
        vision_capable,
    },
};

mod search;
pub(crate) use search::SearchIndex;

const MAX_QUERY_CHARS: usize = 120;
const MAX_CONTEXT: usize = 2;
const MAX_SEARCH_PAGE: usize = 12;
const MAX_EVIDENCE_PAGE: usize = 24;
const MAX_PREVIEW_CHARS: usize = 480;

pub(crate) fn tool_json(name: &str) -> Option<Value> {
    let (description, properties, required) = match name {
        contract::TOOL_SEARCH_TRANSCRIPT => (
            "Search the current video's selected subtitle track by a literal phrase (case-insensitive, one cue at a time). Returns timestamped verbatim excerpts and nearby lines in playback order, with pagination. No cross-episode search or semantic matching.",
            json!({
                "query": {"type": "string", "minLength": 1, "maxLength": MAX_QUERY_CHARS},
                "offset": {"type": "integer", "minimum": 0, "default": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_SEARCH_PAGE, "default": 6},
                "contextLines": {"type": "integer", "minimum": 0, "maximum": MAX_CONTEXT, "default": 1}
            }),
            json!(["query"]),
        ),
        contract::TOOL_COLLECT_CHAPTER_EVIDENCE => (
            "Collect timestamped subtitle quotes from the current video. Defaults to the embedded/provider chapter containing the frozen playback anchor. Supply chapterId from current media metadata, or startMs and endMs together for an explicit interval, not both. throughMs optionally limits evidence to a spoiler cutoff. Page with nextOffset; the optional frameCandidateMs is only a suggested time for the existing vision capture tool. Does not write chapters, capture images, or seek.",
            json!({
                "chapterId": {"type": "integer", "minimum": 0, "maximum": u32::MAX},
                "startMs": {"type": "integer", "minimum": 0},
                "endMs": {"type": "integer", "minimum": 1},
                "throughMs": {"type": "integer", "minimum": 0},
                "offset": {"type": "integer", "minimum": 0, "default": 0},
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_EVIDENCE_PAGE, "default": 12}
            }),
            json!([]),
        ),
        _ => return None,
    };
    Some(json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
        "annotations": {"readOnlyHint": crate::server::tool_read_only_hint(name)}
    }))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SearchArgs {
    query: String,
    offset: Option<usize>,
    limit: Option<usize>,
    context_lines: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChapterArgs {
    chapter_id: Option<u32>,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    through_ms: Option<u64>,
    offset: Option<usize>,
    limit: Option<usize>,
}

enum CurrentCues<'a> {
    Track(&'a Track),
    Raw(Cow<'a, [Cue]>),
}

impl CurrentCues<'_> {
    fn as_slice(&self) -> &[Cue] {
        match self {
            Self::Track(track) => &track.cues,
            Self::Raw(cues) => cues,
        }
    }

    fn track(&self) -> Option<&Track> {
        match self {
            Self::Track(track) => Some(track),
            Self::Raw(_) => None,
        }
    }
}

fn current_cues<'a>(
    snapshot: &'a DawnsightMcpSnapshot,
    anchor: &PromptAnchor,
    request: Option<&'a TranscriptRequest<'_>>,
) -> Result<CurrentCues<'a>, &'static str> {
    let choice_id = anchor
        .subtitle_choice_id
        .as_deref()
        .filter(|choice| !choice.trim().is_empty())
        .ok_or("当前未选择可解析字幕")?;
    if let Some(online) = snapshot.online.as_ref() {
        return online
            .transcript
            .as_ref()
            .filter(|transcript| transcript.choice_id == choice_id)
            .map(|transcript| CurrentCues::Raw(Cow::Borrowed(&transcript.cues)))
            .ok_or("当前在线字幕尚未缓存，请先在文稿面板选择字幕后重试");
    }
    const FAILED: &str = "无法读取当前字幕轨，请在文稿面板确认字幕可用";
    if let Some(track) = request.and_then(|r| r.track(snapshot, choice_id)) {
        return track.map(CurrentCues::Track).map_err(|_| FAILED);
    }
    load_tool_transcript(Path::new(&anchor.media_path), choice_id)
        .map(|transcript| CurrentCues::Raw(Cow::Owned(transcript.cues)))
        .map_err(|_| FAILED)
}

fn valid_cue(cue: &Cue) -> bool {
    cue.end_ms >= cue.start_ms && !cue.text.trim().is_empty()
}

fn ordered_cues(cues: &[Cue], duration: Option<u64>) -> Vec<&Cue> {
    let mut cues: Vec<_> = cues
        .iter()
        .filter(|cue| duration.is_none_or(|end| cue.start_ms < end) && valid_cue(cue))
        .collect();
    cues.sort_by_key(|cue| (cue.start_ms, cue.end_ms));
    cues
}

fn timestamp_ref(ms: u64) -> String {
    let seconds = ms / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours == 0 {
        format!("[{minutes:02}:{seconds:02}]")
    } else {
        format!("[{hours:02}:{minutes:02}:{seconds:02}]")
    }
}

pub(crate) fn preview(text: &str) -> (&str, bool) {
    text.char_indices()
        .nth(MAX_PREVIEW_CHARS)
        .map_or((text, false), |(index, _)| (&text[..index], true))
}

fn cited_cue(cue: &Cue, scope: Option<&PromptAnchor>) -> Value {
    let (text, truncated) = preview(&cue.text);
    let mut result = json!({
        "text": text,
        "textTruncated": truncated,
        "startMs": cue.start_ms,
        "endMs": cue.end_ms,
        "ref": timestamp_ref(cue.start_ms),
    });
    if scope.is_some_and(|a| a.evidence.cue_span(cue.start_ms, cue.end_ms).1 > a.position_ms) {
        result["afterFocus"] = json!(true);
    }
    result
}

#[cfg(test)]
pub(crate) fn search_transcript(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    search_transcript_with_hits(snapshot, args, None, |_| {})
}

pub(crate) fn search_transcript_with_hits(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    request: Option<&TranscriptRequest<'_>>,
    hit: impl FnMut(&Cue),
) -> Result<Value, String> {
    let args: SearchArgs =
        serde_json::from_value(args.clone()).map_err(|_| "无效的字幕搜索参数")?;
    let query = args.query.trim();
    if query.is_empty() || query.chars().count() > MAX_QUERY_CHARS {
        return Err("query 必须是 1 至 120 个字符的搜索词".to_string());
    }
    let anchor = require_anchor(snapshot)?;
    let cues = current_cues(snapshot, anchor, request)?;
    let index = cues.track().and_then(|track| {
        track
            .search
            .get_or_init(|| SearchIndex::build(&track.cues, track.index_budget))
            .as_ref()
    });
    search::run(
        cues.as_slice(),
        index,
        snapshot_duration_ms(snapshot),
        Some(anchor),
        &args,
        hit,
    )
}

struct ChapterRange {
    id: Option<u32>,
    title: Option<String>,
    start_ms: u64,
    end_ms: u64,
}

fn chapter_range(
    args: &ChapterArgs,
    chapters: &[MediaChapter],
    anchor_ms: u64,
    duration: Option<u64>,
) -> Result<ChapterRange, &'static str> {
    match (args.start_ms, args.end_ms) {
        (Some(start), Some(end)) if args.chapter_id.is_none() => {
            if start >= end || duration.is_some_and(|duration| end > duration) {
                return Err("字幕证据区间须在当前视频内，且 startMs 小于 endMs");
            }
            return Ok(ChapterRange {
                id: None,
                title: None,
                start_ms: start,
                end_ms: end,
            });
        }
        (None, None) => {}
        _ => return Err("请提供 chapterId 或同时提供 startMs 和 endMs，不可混用"),
    }

    let mut chapters: Vec<_> = chapters.iter().collect();
    chapters.sort_by_key(|chapter| chapter.start_ms);
    // Prefer the latest starting chapter if provider ranges overlap.
    let (mut previous_start, mut next_start) = (None, None);
    for chapter in chapters.into_iter().rev() {
        if previous_start != Some(chapter.start_ms) {
            next_start = previous_start;
            previous_start = Some(chapter.start_ms);
        }
        if args.chapter_id.is_some_and(|id| id != chapter.id) {
            continue;
        }
        let end_ms = chapter.end_ms.or(next_start).or(duration);
        let Some(end_ms) = end_ms.map(|end| duration.map_or(end, |duration| end.min(duration)))
        else {
            continue;
        };
        if chapter.start_ms >= end_ms
            || (args.chapter_id.is_none() && !(chapter.start_ms..end_ms).contains(&anchor_ms))
        {
            continue;
        }
        return Ok(ChapterRange {
            id: Some(chapter.id),
            title: chapter
                .title
                .as_deref()
                .map(|title| preview(title).0.to_string()),
            start_ms: chapter.start_ms,
            end_ms,
        });
    }
    Err("当前视频未找到可用章节边界，请提供 startMs 和 endMs")
}

#[cfg(test)]
pub(crate) fn collect_chapter_evidence(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    collect_chapter_evidence_with_hits(snapshot, args, None, |_| {})
}

pub(crate) fn collect_chapter_evidence_with_hits(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    request: Option<&TranscriptRequest<'_>>,
    mut hit: impl FnMut(&Cue),
) -> Result<Value, String> {
    let args: ChapterArgs =
        serde_json::from_value(args.clone()).map_err(|_| "无效的章节证据参数")?;
    let anchor = require_anchor(snapshot)?;
    let duration = snapshot_duration_ms(snapshot);
    let media_path = Path::new(&anchor.media_path);
    // An explicit interval does not need media probing. Online never resolves
    // a URL or triggers downloads; it only consumes the current snapshot.
    let local = if args.start_ms.is_none()
        && args.end_ms.is_none()
        && snapshot.online.is_none()
        && media_path.is_file()
    {
        dawnsight_media::MediaInspector::probe_fresh_with(media_path, None).ok()
    } else {
        None
    };
    let chapters = snapshot
        .online
        .as_ref()
        .map(|online| online.chapters.as_slice())
        .or_else(|| local.as_ref().map(|local| local.chapters.as_slice()))
        .unwrap_or_default();
    let duration = duration.or_else(|| local.as_ref().and_then(|local| local.duration_ms));
    let range = chapter_range(&args, chapters, anchor.position_ms, duration)?;
    if range.start_ms > anchor.preview_through_ms() {
        return Err("章节超出本轮取证范围".into());
    }
    let end = args
        .through_ms
        .unwrap_or(range.end_ms)
        .clamp(range.start_ms, range.end_ms)
        .min(anchor.preview_through_ms());
    let offset = args.offset.unwrap_or(0);
    let limit = args.limit.unwrap_or(12).clamp(1, MAX_EVIDENCE_PAGE);
    let (status, reason, cues) = match current_cues(snapshot, anchor, request) {
        Ok(cues) => ("available", None, cues),
        Err(message) => (
            "unavailable",
            Some(message),
            CurrentCues::Raw(Cow::Borrowed(&[][..])),
        ),
    };
    // Never quote future words from a cue that straddles the cutoff.
    let candidates = cues.track().map_or_else(
        || cues.as_slice(),
        |track| track.starts_in(range.start_ms, end),
    );
    let scoped: Vec<_> = ordered_cues(candidates, duration)
        .into_iter()
        .filter(|cue| {
            cue.start_ms >= range.start_ms
                && cue.start_ms < end
                && anchor.evidence.cue_span(cue.start_ms, cue.end_ms).1 <= end
        })
        .collect();
    let (start, count, has_more) = contract::paginate(scoped.len(), offset, limit);
    let evidence: Vec<_> = scoped[start..start + count]
        .iter()
        .map(|cue| {
            hit(cue);
            cited_cue(cue, Some(anchor))
        })
        .collect();
    let frame_candidate = (vision_capable(snapshot)
        && snapshot.online.is_none()
        && media_path.is_file()
        && end > range.start_ms)
        .then(|| range.start_ms + (end - range.start_ms) / 2);
    let title = (end > range.start_ms && range.end_ms <= anchor.preview_through_ms())
        .then_some(range.title)
        .flatten();
    text_result(&json!({
        "chapter": {"id": range.id, "title": title, "startMs": range.start_ms, "endMs": range.end_ms},
        "evidenceEndMs": end, "subtitleStatus": status, "subtitleNote": reason,
        "evidence": evidence, "totalCues": scoped.len(),
        "nextOffset": has_more.then_some(start + count),
        "frameCandidateMs": frame_candidate,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    fn payload(result: Value) -> Value {
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn full_media_selected_sidecar_searches_the_whole_file_and_preserves_original_text() {
        let dir = std::env::temp_dir().join(format!(
            "dawn-transcript-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        fs::create_dir(&dir).unwrap();
        let media = dir.join("episode.mkv");
        let subtitles = dir.join("episode.srt");
        fs::write(&media, b"placeholder").unwrap();
        fs::write(&subtitles, "1\n00:00:01,000 --> 00:00:02,000\nGo now\n\n2\n00:25:01,020 --> 00:25:02,040\nGO NOW！往前走\n").unwrap();
        let mut snapshot = DawnsightMcpSnapshot::empty();
        snapshot.anchor = Some(PromptAnchor {
            media_path: media.to_string_lossy().into_owned(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 500,
            duration_ms: Some(1_800_000),
            sent_at_ms: 0,
            subtitle_choice_id: Some(format!("sidecar:{}", subtitles.display())),
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: Some("full_media".into()),
        });
        let page = payload(
            search_transcript(&snapshot, &json!({"query":"go now","offset":1,"limit":1})).unwrap(),
        );
        assert_eq!(page["totalMatches"], 2);
        assert_eq!(page["matches"][0]["hit"]["text"], "GO NOW！往前走");
        assert_eq!(page["matches"][0]["hit"]["startMs"], 1_501_020);
        assert_eq!(page["matches"][0]["hit"]["ref"], "[25:01]");
        assert_eq!(page["matches"][0]["before"][0]["text"], "Go now");
        assert!(page["nextOffset"].is_null());
        assert!(!page.to_string().contains("episode.srt"));
        assert!(search_transcript(&snapshot, &json!({"query":"  "})).is_err());
        assert!(search_transcript(&snapshot, &json!({"query":"go","episode":2})).is_err());

        let interval = payload(
            collect_chapter_evidence(
                &snapshot,
                &json!({
                    "startMs": 1_500_000, "endMs": 1_510_000
                }),
            )
            .unwrap(),
        );
        assert_eq!(interval["totalCues"], 1);
        assert_eq!(interval["evidence"][0]["startMs"], 1_501_020);
        assert!(interval["frameCandidateMs"].is_null());
        assert!(
            collect_chapter_evidence(&snapshot, &json!({"startMs": 0,"endMs": 1_800_001})).is_err()
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn chapters_use_half_open_boundaries_and_infer_an_omitted_end() {
        let chapters = [
            MediaChapter {
                id: 2,
                start_ms: 20_000,
                end_ms: None,
                title: None,
            },
            MediaChapter {
                id: 1,
                start_ms: 0,
                end_ms: None,
                title: Some("开场".to_string()),
            },
        ];
        let args = serde_json::from_value(json!({})).unwrap();
        assert_eq!(
            chapter_range(&args, &chapters, 19_999, Some(40_000))
                .unwrap()
                .end_ms,
            20_000
        );
        assert_eq!(
            chapter_range(&args, &chapters, 20_000, Some(40_000))
                .unwrap()
                .id,
            Some(2)
        );
        assert!(chapter_range(&args, &chapters, 40_000, Some(40_000)).is_err());
        let mixed = serde_json::from_value(json!({"chapterId":1,"startMs":0,"endMs":8})).unwrap();
        assert!(chapter_range(&mixed, &chapters, 500, Some(40_000)).is_err());
    }

    #[test]
    fn clips_long_unicode_previews_without_corrupting_the_text() {
        let raw = "字".repeat(MAX_PREVIEW_CHARS + 1);
        let (text, truncated) = preview(&raw);
        assert!(truncated);
        assert_eq!(text.chars().count(), MAX_PREVIEW_CHARS);
        assert_eq!(timestamp_ref(3_661_000), "[01:01:01]");
    }
}
