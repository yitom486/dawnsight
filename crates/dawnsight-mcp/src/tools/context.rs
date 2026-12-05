use std::path::Path;

use serde::Serialize;
use serde_json::{json, Value};

use crate::snapshot::{DawnsightMcpSnapshot, PromptAnchor};
use dawnsight_library::{
    episode_index_for_group, load_context_at_root, load_context_for_group, load_library_index,
    resolve_media_in_index, series_cache_from_context, MergedMediaContext,
};

use super::transcript::resolve_subtitle_choice_id;
use super::{load_tool_transcript, require_anchor, resolve_paths, text_result};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryContextResult {
    series_from_cache: bool,
    series: Value,
    pub(super) episode: Option<Value>,
    merged: Option<MergedMediaContext>,
}

pub(super) fn playback_context(snapshot: &DawnsightMcpSnapshot) -> Result<Value, String> {
    let online = snapshot.online.as_ref().map(|online| {
        json!({
            "mediaId": online.media_id,
            "title": online.title,
            "durationMs": online.duration_ms,
            "webpageUrl": online.webpage_url,
            "extractor": online.extractor,
            "chapters": online.chapters,
            "subtitles": online.subtitles,
            "transcriptAvailable": online.transcript.is_some(),
        })
    });
    text_result(&json!({
        "anchor": snapshot.anchor,
        "currentEpisode": snapshot.current_episode,
        "session": snapshot.session,
        "libraryCached": snapshot.library.is_some(),
        "online": online,
    }))
}

pub(super) fn library_context(snapshot: &DawnsightMcpSnapshot) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (root, media_path) = resolve_paths(anchor)?;
    let series_from_cache = snapshot.library.is_some();
    let series = if let Some(cache) = snapshot.library.as_ref() {
        serde_json::to_value(cache).map_err(|error| error.to_string())?
    } else {
        let context = load_media_context(&root, anchor, &media_path)?
            .ok_or_else(|| "当前媒体暂无已匹配的元数据".to_string())?;
        serde_json::to_value(series_cache_from_context(&context))
            .map_err(|error| error.to_string())?
    };

    let full = load_media_context(&root, anchor, &media_path)?
        .ok_or_else(|| "当前媒体暂无已匹配的元数据".to_string())?;
    let episode = full.item.as_ref().map(|item| {
        json!({
            "title": item.title,
            "overview": item.overview,
            "season": item.season,
            "episode": item.episode,
        })
    });
    let payload = LibraryContextResult {
        series_from_cache,
        series,
        episode,
        merged: full.merged,
    };
    text_result(&payload)
}

pub(super) fn episode_index(snapshot: &DawnsightMcpSnapshot) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (root, media_path) = resolve_paths(anchor)?;
    let group_key = resolve_group_key(&root, anchor, &media_path)?;
    let entries =
        episode_index_for_group(&root, &group_key).map_err(|error| error.message.clone())?;
    if entries.is_empty() {
        return Err("当前剧集暂无分集元数据".to_string());
    }
    text_result(&json!({ "episodes": entries }))
}

pub(super) fn load_media_context(
    root: &Path,
    anchor: &PromptAnchor,
    media_path: &Path,
) -> Result<Option<dawnsight_library::MediaMetadataContext>, String> {
    if let Some(context) =
        load_context_at_root(root, media_path).map_err(|error| error.message.clone())?
    {
        return Ok(Some(context));
    }
    let group_key = anchor
        .group_key
        .as_deref()
        .filter(|value| !value.trim().is_empty());
    let Some(group_key) = group_key else {
        return Ok(None);
    };
    load_context_for_group(root, group_key, media_path, anchor.season, anchor.episode)
        .map_err(|error| error.message.clone())
}

pub(super) fn resolve_group_key(
    root: &Path,
    anchor: &PromptAnchor,
    media_path: &Path,
) -> Result<String, String> {
    if let Ok(Some(index)) = load_library_index(root) {
        if let Ok(Some((file, _group))) = resolve_media_in_index(&index, media_path, root) {
            return Ok(file.group_key.clone());
        }
    }
    if let Some(group_key) = anchor
        .group_key
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        return Ok(group_key.to_string());
    }
    Err("当前媒体未加入媒体库".to_string())
}

/// 单集扫描输入：来自索引的集信息 + 该集解析出的台词（或失败原因）。
pub(super) struct EpisodeScanInput {
    pub(super) season: u32,
    pub(super) episode: u32,
    #[allow(dead_code)]
    pub(super) media_file_name: String,
    pub(super) transcript: Result<dawnsight_subtitle::model::Transcript, String>,
    /// 用户已确认的批注/笔记（body 截断防膨胀）：语义知识只来自
    /// 用户确认过的内容，AI 永远没有直写路径。
    pub(super) notes: Vec<(u64, String)>,
}

pub(super) struct EntityHit {
    pub(super) season: u32,
    pub(super) episode: u32,
    pub(super) first_seen_ms: u64,
    pub(super) occurrences: u32,
}

/// 单次时间线扫描最多解析的集数（防长剧全季拉爆 IO）。
const ENTITY_TIMELINE_MAX_EPISODES: usize = 60;

/// 用户确认的批注（语义知识，与机械聚合的 derived 数据分开承载）。
pub(super) struct EntityAnnotation {
    pub(super) season: u32,
    pub(super) episode: u32,
    pub(super) position_ms: u64,
    pub(super) body: String,
}

pub(super) struct EntityAggregated {
    pub(super) name: String,
    pub(super) hits: Vec<EntityHit>,
    pub(super) annotations: Vec<EntityAnnotation>,
}

/// 纯函数聚合：名字 × 台词集上做大小写不敏感子串匹配，输出逐集命中
/// （首次出现锚点 + 次数）、无法加载字幕的集，以及正文提到该名字的
/// 用户确认批注。台词命中是 derived（机械）；批注是用户确认的知识，
/// 只读回带，AI 没有任何直写路径。名字由调用方（模型）从上下文挑选。
pub(super) fn aggregate_entity_timeline(
    names: &[String],
    episodes: &[EpisodeScanInput],
) -> (Vec<EntityAggregated>, Vec<(u32, u32, String)>) {
    let mut entities: Vec<EntityAggregated> = names
        .iter()
        .map(|name| EntityAggregated {
            name: name.trim().to_string(),
            hits: Vec::new(),
            annotations: Vec::new(),
        })
        .collect();
    let mut skipped: Vec<(u32, u32, String)> = Vec::new();

    for entry in episodes {
        if let Err(reason) = &entry.transcript {
            skipped.push((entry.season, entry.episode, reason.clone()));
        }
        for (index, name) in names.iter().enumerate() {
            let needle = name.trim().to_lowercase();
            if needle.is_empty() {
                continue;
            }
            // 用户确认批注：正文提到该名字即回带（独立于台词命中）。
            for (position_ms, body) in &entry.notes {
                if body.to_lowercase().contains(&needle)
                    && entities[index].annotations.len() < ENTITY_TIMELINE_MAX_NOTES
                {
                    entities[index].annotations.push(EntityAnnotation {
                        season: entry.season,
                        episode: entry.episode,
                        position_ms: *position_ms,
                        body: body.clone(),
                    });
                }
            }
            if let Ok(transcript) = &entry.transcript {
                let mut occurrences = 0u32;
                let mut first_seen_ms = None;
                for cue in &transcript.cues {
                    if cue.text.to_lowercase().contains(&needle) {
                        occurrences += 1;
                        if first_seen_ms.is_none() {
                            first_seen_ms = Some(cue.start_ms);
                        }
                    }
                }
                if occurrences > 0 {
                    entities[index].hits.push(EntityHit {
                        season: entry.season,
                        episode: entry.episode,
                        first_seen_ms: first_seen_ms.unwrap_or(0),
                        occurrences,
                    });
                }
            }
        }
    }
    (entities, skipped)
}

/// 全季「角色出场时间线」：逐集检索台词里的名字出现情况。纯只读聚合
/// （derived=true 标明非语义），数据不足时明说，禁止编造。台词解析是
/// IO 重操作 → heavy limiter。仅本地媒体库会话可用（在线会话无文件库）。
pub(super) fn entity_timeline(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let names: Vec<String> = args
        .get("names")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    if names.is_empty() {
        return Err("请提供要检索的人物名（names）".to_string());
    }
    let names: Vec<String> = names.into_iter().take(8).collect();
    let choice_id = resolve_subtitle_choice_id(args, anchor)?;
    let (root, media_path) = resolve_paths(anchor)?;
    let group_key = resolve_group_key(&root, anchor, &media_path)?;
    let index = load_library_index(&root)
        .map_err(|error| error.message.clone())?
        .ok_or_else(|| "当前媒体未加入媒体库".to_string())?;

    let mut files: Vec<_> = index
        .files
        .iter()
        .filter(|file| file.group_key == group_key && file.episode.is_some())
        .collect();
    files.sort_by_key(|file| {
        (
            file.season.unwrap_or(1),
            file.episode.unwrap_or(0),
            file.file_name.clone(),
        )
    });
    if files.len() > ENTITY_TIMELINE_MAX_EPISODES {
        files.truncate(ENTITY_TIMELINE_MAX_EPISODES);
    }

    let scans: Vec<EpisodeScanInput> = files
        .iter()
        .map(|file| {
            let episode_media_path = root.join(&file.relative_path);
            EpisodeScanInput {
                season: file.season.unwrap_or(1),
                episode: file.episode.unwrap_or(0),
                media_file_name: file.file_name.clone(),
                transcript: load_tool_transcript(&episode_media_path, &choice_id),
                notes: load_group_episode_notes(&episode_media_path),
            }
        })
        .collect();

    let (aggregated, skipped) = aggregate_entity_timeline(&names, &scans);
    let entities: Vec<Value> = aggregated
        .into_iter()
        .map(|entity| {
            let hits: Vec<_> = entity
                .hits
                .iter()
                .map(|hit| {
                    json!({
                        "season": hit.season,
                        "episode": hit.episode,
                        "firstSeenMs": hit.first_seen_ms,
                        "occurrences": hit.occurrences,
                    })
                })
                .collect();
            let notes: Vec<Value> = entity
                .annotations
                .iter()
                .map(|annotation| {
                    json!({
                        "source": "userConfirmedAnnotation",
                        "season": annotation.season,
                        "episode": annotation.episode,
                        "positionMs": annotation.position_ms,
                        "body": annotation.body,
                    })
                })
                .collect();
            json!({
                "name": entity.name,
                "episodeCount": hits.len(),
                "episodes": hits,
                "confirmedAnnotations": notes,
            })
        })
        .collect();
    let skipped: Vec<_> = skipped
        .iter()
        .map(|(season, episode, reason)| {
            json!({ "season": season, "episode": episode, "reason": reason })
        })
        .collect();
    text_result(&json!({
        "derived": true,
        "note": "机械聚合自本机媒体库的台词文本；非语义判断，仅供参考。confirmedAnnotation 为用户确认过的批注，可作为已验证知识。",
        "names": names,
        "entities": entities,
        "skippedEpisodes": skipped,
    }))
}

/// 读取一集的用户确认笔记（批注确认后即为 Note）。读失败按无笔记降级——
/// 语义知识只来自用户确认，AI 没有任何直写路径。
fn load_group_episode_notes(episode_media_path: &Path) -> Vec<(u64, String)> {
    let service = dawnsight_notes::service::NoteService::with_path(
        dawnsight_notes::store::default_store_path(),
    );
    let Ok(notes) = service.list_for_media(&episode_media_path.to_string_lossy()) else {
        return Vec::new();
    };
    notes
        .into_iter()
        .map(|note| {
            (
                note.position_ms,
                note.body.chars().take(NOTE_BODY_SNIPPET_MAX).collect(),
            )
        })
        .collect()
}

/// 单条笔记正文截断（防长批注拉爆 payload）。
const NOTE_BODY_SNIPPET_MAX: usize = 600;
/// 每个人物最多回带的确认笔记条数。
const ENTITY_TIMELINE_MAX_NOTES: usize = 10;
