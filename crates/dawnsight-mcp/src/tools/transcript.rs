use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::snapshot::{ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor};
use dawnsight_library::{load_library_index, resolve_episode_media_file};
use dawnsight_subtitle::model::Cue;
use dawnsight_subtitle::write;

use super::context::{host_max_spoiler_scope_with_coords, resolve_group_key};
use super::{
    load_tool_transcript, require_anchor, resolve_paths, snapshot_duration_ms, text_result,
};

mod history;
mod track;
pub(crate) use history::{TranscriptHistory, TranscriptRequest};
pub(crate) use track::{Track, TrackSource};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TranscriptWindowResult {
    center_ms: u64,
    anchor_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    season: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    episode: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    media_file_name: Option<String>,
    before_sec: u32,
    after_sec: u32,
    lines: Vec<TranscriptLine>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct TranscriptLine {
    start_ms: u64,
    #[serde(skip)]
    end_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    after_focus: Option<bool>,
    pub(super) text: String,
}

fn flag_later_lines(lines: &mut [TranscriptLine], anchor: &PromptAnchor) {
    for line in lines {
        line.after_focus = (anchor.evidence.cue_span(line.start_ms, line.end_ms).1
            > anchor.position_ms)
            .then_some(true);
    }
}

pub(crate) fn current_window(
    snapshot: &DawnsightMcpSnapshot,
    anchor: &PromptAnchor,
    args: &Value,
) -> (u64, u32, u32) {
    let preferred_radius_sec = anchor
        .transcript_window_radius_sec
        .and_then(|value| u32::try_from(value).ok())
        .filter(|value| *value > 0)
        .unwrap_or(60);
    let (before_sec, after_sec) =
        parse_window_args(args, preferred_radius_sec, preferred_radius_sec);
    tracing::debug!(
        anchor_ms = anchor.position_ms,
        preference_radius_sec = ?anchor.transcript_window_radius_sec,
        before_sec,
        after_sec,
        "resolved transcript window"
    );
    let duration_ms = snapshot_duration_ms(snapshot);
    let center_ms = parse_time_center_ms(args, anchor.position_ms, duration_ms);
    (center_ms, before_sec, after_sec)
}

#[cfg(test)]
pub(super) fn transcript_window(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    transcript_window_with_cache(snapshot, args, None)
}

pub(super) fn transcript_window_with_cache(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    request: Option<&TranscriptRequest<'_>>,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (center_ms, before_sec, after_sec) = current_window(snapshot, anchor, args);
    let choice_id = resolve_subtitle_choice_id(args, anchor)?;
    if center_ms > anchor.preview_through_ms() {
        return Err("字幕窗口超出本轮取证范围".into());
    }
    let raw = anchor.evidence.raw_center(center_ms);
    let mut lines = if let Some(online) = snapshot.online.as_ref() {
        let transcript = online
            .transcript
            .as_ref()
            .filter(|transcript| transcript.choice_id == choice_id)
            .ok_or_else(|| "当前在线字幕尚未缓存，请先在文稿面板选择字幕后重试".to_string())?;
        transcript_lines_from_cues(&transcript.cues, raw, before_sec, after_sec)
    } else if let Some(track) = request.and_then(|r| r.track(snapshot, &choice_id)) {
        let candidates = track?.window(raw, before_sec, after_sec);
        transcript_lines_from_cues(candidates, raw, before_sec, after_sec)
    } else {
        let media_path = PathBuf::from(&anchor.media_path);
        fetch_transcript_lines(&media_path, &choice_id, raw, before_sec, after_sec)?
    };
    lines.retain(|line| line.end_ms <= anchor.raw_cue_limit_ms());
    flag_later_lines(&mut lines, anchor);
    let payload = TranscriptWindowResult {
        center_ms,
        anchor_ms: anchor.position_ms,
        season: None,
        episode: None,
        media_file_name: None,
        before_sec,
        after_sec,
        lines,
    };
    text_result(&payload)
}

pub(super) fn episode_transcript(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (season, episode) = parse_required_season_episode(args)?;
    let max_allowed = host_max_spoiler_scope_with_coords(
        anchor,
        chapter_task,
        anchor.season.unwrap_or(1),
        anchor.episode.unwrap_or(1),
    );
    if !max_allowed.includes_episode(season, episode) {
        return Err("请求的集数超出当前允许的防剧透范围".to_string());
    }
    let (before_sec, after_sec) = parse_window_args(args, 60, 60);
    let default_center = episode_transcript_default_center(anchor, season, episode);
    let center_ms = parse_time_center_ms(args, default_center, None);
    let choice_id = resolve_subtitle_choice_id(args, anchor)?;
    let (root, media_path) = resolve_paths(anchor)?;
    let group_key = resolve_group_key(&root, anchor, &media_path)?;
    let index = load_library_index(&root)
        .map_err(|error| error.message.clone())?
        .ok_or_else(|| "当前媒体未加入媒体库".to_string())?;
    let file = resolve_episode_media_file(&index, &group_key, season, episode)
        .map_err(|error| error.message.clone())?;
    let episode_media_path = root.join(&file.relative_path);
    if !episode_media_path.is_file() {
        return Err("无法打开该集媒体文件".to_string());
    }
    let current = episode_media_path == media_path
        || (anchor.season == Some(season) && anchor.episode == Some(episode));
    if current && center_ms > anchor.preview_through_ms() {
        return Err("字幕窗口超出本轮取证范围".into());
    }
    let choice_id = if current {
        choice_id
    } else {
        super::context::resolve_episode_subtitle_choice(&episode_media_path, &choice_id)
    };
    let raw = if current {
        anchor.evidence.raw_center(center_ms)
    } else {
        center_ms
    };
    let mut lines: Vec<TranscriptLine> =
        fetch_transcript_lines(&episode_media_path, &choice_id, raw, before_sec, after_sec)?
            .into_iter()
            .filter(|line| {
                max_allowed.allows_moment(season, episode, line.end_ms)
                    && (!current || line.end_ms <= anchor.raw_cue_limit_ms())
            })
            .collect();
    if current {
        flag_later_lines(&mut lines, anchor);
    }
    let payload = TranscriptWindowResult {
        center_ms,
        anchor_ms: anchor.position_ms,
        season: Some(season),
        episode: Some(episode),
        media_file_name: Some(file.file_name.clone()),
        before_sec,
        after_sec,
        lines,
    };
    text_result(&payload)
}

pub(super) fn subtitle_cues(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let choice_id = resolve_subtitle_choice_id(args, anchor)?;
    // Canonical paging bounds live in `dawnsight-core`.
    let offset = dawnsight_core::tool_contract::clamp_cues_offset(
        args.get("offset").and_then(Value::as_u64),
    );
    let limit =
        dawnsight_core::tool_contract::clamp_cues_limit(args.get("limit").and_then(Value::as_u64));
    // Online path reuses the same cached transcript as Transcript UI and
    // `dawnsight_get_transcript_window`: no file IO, no implicit resolve, no
    // signed URL / cookie / absolute path in the result.
    if let Some(online) = snapshot.online.as_ref() {
        if !online.subtitles.iter().any(|choice| choice.id == choice_id) {
            return Err("当前未选择可解析字幕".to_string());
        }
        let transcript = online
            .transcript
            .as_ref()
            .filter(|transcript| transcript.choice_id == choice_id)
            .ok_or_else(|| "当前在线字幕尚未缓存，请先在文稿面板选择字幕后重试".to_string())?;
        return paged_cues_result(&choice_id, &transcript.cues, offset, limit);
    }
    let media_path = PathBuf::from(&anchor.media_path);
    let transcript = load_tool_transcript(&media_path, &choice_id)?;
    paged_cues_result(&choice_id, &transcript.cues, offset, limit)
}

fn paged_cues_result(
    choice_id: &str,
    cues: &[Cue],
    offset: usize,
    limit: usize,
) -> Result<Value, String> {
    let total = cues.len();
    let (start, count, has_more) = dawnsight_core::tool_contract::paginate(total, offset, limit);
    let slice: Vec<_> = cues
        .iter()
        .skip(start)
        .take(count)
        .map(|cue| {
            json!({
                "index": cue.index,
                "startMs": cue.start_ms,
                "endMs": cue.end_ms,
                "text": cue.text,
            })
        })
        .collect();
    text_result(&json!({
        "choiceId": choice_id,
        "total": total,
        "offset": offset,
        "limit": limit,
        "cues": slice,
        "hasMore": has_more,
    }))
}

pub(super) fn write_subtitle_track(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let lang = args
        .get("lang")
        .and_then(Value::as_str)
        .ok_or_else(|| "缺少 lang".to_string())?;
    let cues = parse_write_cues(args)?;
    let media_path = PathBuf::from(&anchor.media_path);
    let transcript = write::export_sidecar_srt(&media_path, lang, &cues)
        .map_err(|error| error.message.clone())?;
    text_result(&json!({
        "choiceId": transcript.choice_id,
        "language": transcript.language,
        "path": transcript.source_path,
        "cueCount": transcript.cues.len(),
    }))
}

fn parse_write_cues(args: &Value) -> Result<Vec<Cue>, String> {
    let raw = args
        .get("cues")
        .and_then(Value::as_array)
        .ok_or_else(|| "缺少 cues".to_string())?;
    // Canonical batch bounds live in `dawnsight-core`; wording stays here.
    match dawnsight_core::tool_contract::validate_write_cues_len(raw.len()) {
        Ok(()) => {}
        Err(dawnsight_core::tool_contract::WriteCuesError::Empty) => {
            return Err("cues 不能为空".into());
        }
        Err(dawnsight_core::tool_contract::WriteCuesError::TooMany) => {
            return Err("单次写入字幕过多，请分批".into());
        }
    }
    let mut cues = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let start_ms = item
            .get("startMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("cues[{i}] 缺少 startMs"))?;
        let end_ms = item
            .get("endMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("cues[{i}] 缺少 endMs"))?;
        let text = item
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if text.is_empty() {
            return Err(format!("cues[{i}] 文本为空"));
        }
        let index = item
            .get("index")
            .and_then(Value::as_u64)
            .map(|value| value as u32)
            .unwrap_or((i + 1) as u32);
        cues.push(Cue {
            index,
            start_ms,
            end_ms: end_ms.max(start_ms),
            text,
        });
    }
    Ok(cues)
}

fn window_bounds(center_ms: u64, before_sec: u32, after_sec: u32) -> (u64, u64) {
    let start_ms = center_ms.saturating_sub(u64::from(before_sec) * 1000);
    let end_ms = center_ms.saturating_add(u64::from(after_sec) * 1000);
    (start_ms, end_ms)
}

pub(crate) fn in_window(center_ms: u64, before_sec: u32, after_sec: u32) -> impl Fn(&Cue) -> bool {
    let (start_ms, end_ms) = window_bounds(center_ms, before_sec, after_sec);
    move |cue| cue.end_ms > start_ms && cue.start_ms < end_ms
}

pub(super) fn fetch_transcript_lines(
    media_path: &Path,
    choice_id: &str,
    center_ms: u64,
    before_sec: u32,
    after_sec: u32,
) -> Result<Vec<TranscriptLine>, String> {
    let transcript = load_tool_transcript(media_path, choice_id)?;
    Ok(transcript
        .cues
        .into_iter()
        .filter(in_window(center_ms, before_sec, after_sec))
        .map(|cue| TranscriptLine {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            after_focus: None,
            text: cue.text,
        })
        .collect())
}

pub(super) fn transcript_lines_from_cues(
    cues: &[Cue],
    center_ms: u64,
    before_sec: u32,
    after_sec: u32,
) -> Vec<TranscriptLine> {
    let includes = in_window(center_ms, before_sec, after_sec);
    cues.iter()
        .filter(|cue| includes(cue))
        .map(|cue| TranscriptLine {
            start_ms: cue.start_ms,
            end_ms: cue.end_ms,
            after_focus: None,
            text: cue.text.clone(),
        })
        .collect()
}

pub(super) fn resolve_subtitle_choice_id(
    args: &Value,
    anchor: &PromptAnchor,
) -> Result<String, String> {
    if let Some(choice_id) = args
        .get("subtitleChoiceId")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
    {
        return Ok(choice_id.to_string());
    }
    anchor
        .subtitle_choice_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "当前未选择可解析字幕".to_string())
}

pub(super) fn parse_required_season_episode(args: &Value) -> Result<(u32, u32), String> {
    // Canonical bounds live in `dawnsight-core`; wording stays here.
    match dawnsight_core::tool_contract::validate_season_episode(
        args.get("season").and_then(Value::as_u64),
        args.get("episode").and_then(Value::as_u64),
    ) {
        Ok(pair) => Ok(pair),
        Err(dawnsight_core::tool_contract::SeasonEpisodeError::MissingSeason) => {
            Err("缺少 season".to_string())
        }
        Err(dawnsight_core::tool_contract::SeasonEpisodeError::MissingEpisode) => {
            Err("缺少 episode".to_string())
        }
        Err(dawnsight_core::tool_contract::SeasonEpisodeError::NonPositive) => {
            Err("season 与 episode 须大于 0".into())
        }
    }
}

/// Shared time center for transcript + capture tools. Defaults to `default_center_ms`
/// (usually the frozen prompt anchor) unless `centerMs` / `atSec` is provided.
pub(super) fn parse_time_center_ms(
    args: &Value,
    default_center_ms: u64,
    duration_ms: Option<u64>,
) -> u64 {
    dawnsight_core::tool_contract::resolve_center_ms(
        args.get("centerMs").and_then(Value::as_u64),
        args.get("atSec").and_then(Value::as_u64),
        default_center_ms,
        duration_ms,
    )
}

pub(super) fn episode_transcript_default_center(
    anchor: &PromptAnchor,
    season: u32,
    episode: u32,
) -> u64 {
    if anchor.season == Some(season) && anchor.episode == Some(episode) {
        anchor.position_ms
    } else {
        0
    }
}

pub(super) fn parse_window_args(
    args: &Value,
    default_before: u32,
    default_after: u32,
) -> (u32, u32) {
    // Canonical bounds live in `dawnsight-core`; this adapter only extracts
    // transport args so `tools/call` stays byte-identical.
    dawnsight_core::tool_contract::resolve_window(
        args.get("beforeSec").and_then(Value::as_u64),
        args.get("afterSec").and_then(Value::as_u64),
        args.get("radiusSec").and_then(Value::as_u64),
        default_before,
        default_after,
    )
}
