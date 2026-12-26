//! MCP tool handlers — read snapshot anchor and load heavy context on demand.

mod chapter;
mod context;
pub(crate) mod media;
pub(crate) mod stills;
pub(crate) mod story;
#[cfg(test)]
mod tests;
pub(crate) mod transcript;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};
use tracing::{info, warn};

use crate::snapshot::{ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor};
use dawnsight_subtitle::model::Transcript;
use dawnsight_subtitle::SubtitleService;

fn check_cancelled(cancel: &AtomicBool) -> Result<(), String> {
    if cancel.load(Ordering::Acquire) {
        Err("请求已取消".into())
    } else {
        Ok(())
    }
}

#[cfg(test)]
pub fn handle_tool_call_with_context(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    handle_tool_call_with_delivery(
        snapshot,
        chapter_task,
        name,
        args,
        media::AudioDeliveryMode::InlineAudio,
        &AtomicBool::new(false),
        None,
    )
}

pub(crate) fn handle_tool_call_with_delivery(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    name: &str,
    args: &Value,
    audio_delivery: media::AudioDeliveryMode,
    cancel: &AtomicBool,
    history: Option<&stills::FrameHistory>,
) -> Result<Value, String> {
    use dawnsight_core::tool_contract as contract;
    check_cancelled(cancel)?;
    let result = if name == contract::TOOL_PLAYBACK_CONTEXT {
        context::playback_context(snapshot)
    } else if name == contract::TOOL_LIBRARY_CONTEXT {
        context::library_context(snapshot)
    } else if name == contract::TOOL_EPISODE_INDEX {
        context::episode_index(snapshot)
    } else if name == contract::TOOL_TRANSCRIPT_WINDOW {
        transcript::transcript_window(snapshot, args)
    } else if name == contract::TOOL_SEARCH_TRANSCRIPT {
        crate::evidence::search_transcript(snapshot, args)
    } else if name == contract::TOOL_COLLECT_CHAPTER_EVIDENCE {
        crate::evidence::collect_chapter_evidence(snapshot, args)
    } else if name == contract::TOOL_EPISODE_TRANSCRIPT {
        transcript::episode_transcript(snapshot, chapter_task, args)
    } else if name == contract::TOOL_SUBTITLE_CUES || name == contract::TOOL_WRITE_SUBTITLE_TRACK {
        if !subtitle_workshop_enabled(snapshot) {
            Err("该工具仅对字幕制作助手开放".to_string())
        } else if name == contract::TOOL_SUBTITLE_CUES {
            transcript::subtitle_cues(snapshot, args)
        } else {
            transcript::write_subtitle_track(snapshot, args)
        }
    } else if name == contract::TOOL_CAPTURE_FRAMES {
        stills::capture(snapshot, args, cancel, history)
    } else if name == contract::TOOL_CAPTURE_VIDEO_CLIP {
        media::capture_video_clip_cancellable(snapshot, args, cancel)
    } else if name == contract::TOOL_CAPTURE_AUDIO_CLIP {
        media::capture_audio_clip_tool_with_delivery(snapshot, args, audio_delivery, cancel)
    } else if name == contract::TOOL_AUDIO_MARKS {
        media::audio_marks(snapshot, args, cancel)
    } else if name == contract::TOOL_ENTITY_TIMELINE {
        context::entity_timeline(snapshot, chapter_task, args)
    } else if name == contract::TOOL_QUERY_STORY {
        story::query_story(snapshot, chapter_task, args)
    } else if name == contract::TOOL_RECORD_STORY_MEMORY {
        story::record_story_memory(snapshot, chapter_task, args)
    } else if name == contract::TOOL_SEEK_PLAYBACK {
        media::seek_playback(snapshot, args, cancel)
    } else if name == contract::TOOL_PROPOSE_ANNOTATION {
        if !video_annotations_enabled(snapshot) {
            Err("该工具未对当前会话开放".to_string())
        } else {
            media::propose_video_annotation(snapshot, args)
        }
    } else if name == contract::TOOL_CREATE_CHAPTER_OUTLINE {
        chapter_task
            .ok_or_else(|| "章节任务上下文不可用".to_string())
            .and_then(|context| chapter::create_chapter_outline(context, args))
    } else if name == contract::TOOL_CAPTURE_CHAPTER_EVIDENCE {
        chapter_task
            .ok_or_else(|| "章节任务上下文不可用".to_string())
            .and_then(|context| chapter::capture_chapter_evidence(context, args, cancel))
    } else if name == contract::TOOL_UPDATE_CHAPTER_DRAFT {
        chapter_task
            .ok_or_else(|| "章节任务上下文不可用".to_string())
            .and_then(|context| chapter::update_chapter_draft(context, args))
    } else if name == contract::TOOL_FINALIZE_CHAPTER_TASK {
        chapter_task
            .ok_or_else(|| "章节任务上下文不可用".to_string())
            .and_then(|context| chapter::finalize_chapter_task(context, args))
    } else {
        Err(format!("Unknown tool: {name}"))
    };
    match result.as_ref() {
        Ok(_) => {
            info!(tool = name, "dawnsight MCP tool executed successfully");
        }
        Err(message) => {
            warn!(tool = name, reason = %message, "dawnsight MCP tool failed");
        }
    }
    result
}

pub fn vision_capable(snapshot: &DawnsightMcpSnapshot) -> bool {
    snapshot
        .capabilities
        .as_ref()
        .map(|caps| caps.vision_capable)
        .unwrap_or(false)
}

pub fn subtitle_workshop_enabled(snapshot: &DawnsightMcpSnapshot) -> bool {
    snapshot
        .capabilities
        .as_ref()
        .map(|caps| caps.subtitle_workshop_enabled)
        .unwrap_or(false)
}

pub fn video_annotations_enabled(snapshot: &DawnsightMcpSnapshot) -> bool {
    snapshot
        .capabilities
        .as_ref()
        .map(|caps| caps.video_annotations_enabled)
        .unwrap_or(true)
}

/// Load a transcript for MCP tools, mirroring the UI command dispatcher
/// (`subtitle_load_choice`): downloaded `cache:<provider>:<lang>` choices live
/// in the process cache, not beside the media, so they must route to the
/// download cache instead of `SubtitleService` (which only knows
/// `embedded:` / `sidecar:` and would report "choice not found").
pub(crate) fn load_tool_transcript(
    media_path: &Path,
    choice_id: &str,
) -> Result<Transcript, String> {
    if dawnsight_ytdl::provider::parse_cache_choice(choice_id).is_some() {
        dawnsight_ytdl::provider::load_cached_choice(&media_path.to_string_lossy(), choice_id)
            .map_err(|error| error.message.clone())
    } else {
        SubtitleService::load_choice(media_path, choice_id).map_err(|error| error.message.clone())
    }
}

pub(crate) fn snapshot_duration_ms(snapshot: &DawnsightMcpSnapshot) -> Option<u64> {
    snapshot
        .anchor
        .as_ref()
        .and_then(|anchor| anchor.duration_ms)
        .or_else(|| {
            snapshot
                .online
                .as_ref()
                .and_then(|online| online.duration_ms)
        })
}

pub(crate) fn require_anchor(snapshot: &DawnsightMcpSnapshot) -> Result<&PromptAnchor, String> {
    snapshot
        .anchor
        .as_ref()
        .filter(|anchor| !anchor.media_path.trim().is_empty())
        .ok_or_else(|| "当前没有可用的播放锚点".to_string())
}

pub(super) fn resolve_database_path(chapter_task: Option<&ChapterTaskContext>) -> Option<PathBuf> {
    if let Ok(path) = std::env::var(crate::DATABASE_PATH_ENV) {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    chapter_task
        .map(|task| task.database_path.trim())
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
}

pub(super) fn resolve_paths(anchor: &PromptAnchor) -> Result<(PathBuf, PathBuf), String> {
    let media_path = PathBuf::from(&anchor.media_path);
    let root = dawnsight_library::discover_library_root_for_media(&media_path)
        .or_else(|| {
            anchor
                .library_root
                .as_ref()
                .filter(|value| !value.trim().is_empty())
                .map(PathBuf::from)
        })
        .ok_or_else(|| "当前媒体未关联媒体库目录".to_string())?;
    Ok((root, media_path))
}

pub(crate) fn text_result<T: Serialize>(payload: &T) -> Result<Value, String> {
    let text = serde_json::to_string_pretty(payload).map_err(|error| error.to_string())?;
    Ok(json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    }))
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u64::MAX as u128) as u64)
        .unwrap_or_default()
}

#[cfg(test)]
use chapter::chapter_evidence_result;
#[cfg(test)]
use context::{aggregate_entity_timeline, entity_timeline, playback_context, EpisodeScanInput};
#[cfg(test)]
use media::{audio_marks, parse_capture_mode, parse_scene_threshold, seek_playback};
#[cfg(test)]
use stills::capture_frame_tool;
#[cfg(test)]
use transcript::{
    episode_transcript_default_center, parse_required_season_episode, parse_time_center_ms,
    parse_window_args, subtitle_cues, transcript_lines_from_cues, transcript_window,
};
