use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Instant, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};

use crate::snapshot::{ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor};
use dawnsight_library::{
    episode_index_for_group, load_context_at_root, load_context_for_group, load_library_index,
    resolve_media_in_index, resolve_series_stable_id, series_cache_from_context, Database,
    LibraryIndex, MergedMediaContext, SeriesLibraryCache, StorySpoilerScope, SubtitleCueInput,
};
use dawnsight_subtitle::{SubtitleService, SubtitleSource};

use super::transcript::resolve_subtitle_choice_id;
use super::{
    load_tool_transcript, require_anchor, resolve_database_path, resolve_paths, text_result,
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LibraryContextResult<'a> {
    series_from_cache: bool,
    series: Cow<'a, SeriesLibraryCache>,
    pub(super) episode: Option<Value>,
    merged: Option<MergedMediaContext>,
}

pub(super) fn playback_context(snapshot: &DawnsightMcpSnapshot) -> Result<Value, String> {
    let anchor = snapshot.anchor.as_ref();
    let limit = anchor.map_or(0, PromptAnchor::preview_through_ms);
    let mut episode = snapshot.current_episode.clone();
    if let Some(item) = episode
        .as_mut()
        .filter(|_| anchor.is_some_and(PromptAnchor::partial_episode))
    {
        item.overview = None;
    }
    let online = snapshot.online.as_ref().map(|online| {
        json!({
            "mediaId": online.media_id,
            "title": online.title,
            "durationMs": online.duration_ms,
            "webpageUrl": online.webpage_url,
            "extractor": online.extractor,
            "chapters": online.chapters.iter().filter(|c| c.start_ms <= limit && c.end_ms.unwrap_or(u64::MAX) <= limit).collect::<Vec<_>>(),
            "subtitles": online.subtitles,
            "transcriptAvailable": online.transcript.is_some(),
        })
    });
    text_result(&json!({
        "anchor": snapshot.anchor,
        "currentEpisode": episode,
        "previewThroughMs": limit,
        "clipThroughMs": anchor.map(PromptAnchor::clip_through_ms),
        "session": snapshot.session,
        "libraryCached": snapshot.library.is_some(),
        "online": online,
    }))
}

pub(super) fn library_context(snapshot: &DawnsightMcpSnapshot) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (root, media_path) = resolve_paths(anchor)?;
    let full = load_media_context(&root, anchor, &media_path)?
        .ok_or_else(|| "当前媒体暂无已匹配的元数据".to_string())?;
    let mut series = match &snapshot.library {
        Some(cache) => Cow::Borrowed(cache),
        None => Cow::Owned(series_cache_from_context(&full)),
    };
    // An episode can be fully visible without granting a series-wide synopsis.
    let full_series = anchor.max_spoiler_scope.as_deref() == Some("full_series");
    if !full_series {
        series.to_mut().synopsis = None;
        series.to_mut().characters = None;
    }
    let episode = full.item.as_ref().map(|item| {
        json!({
            "title": item.title,
            "overview": item.overview.as_ref().filter(|_| !anchor.partial_episode()),
            "season": item.season,
            "episode": item.episode,
        })
    });
    let payload = LibraryContextResult {
        series_from_cache: snapshot.library.is_some(),
        series,
        episode,
        merged: full.merged.filter(|_| full_series),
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
    let current = (anchor.season.unwrap_or(1), anchor.episode.unwrap_or(1));
    let scope = host_max_spoiler_scope_with_coords(anchor, None, current.0, current.1);
    let rows: Vec<_> = entries
        .into_iter()
        .filter(|e| scope.includes_episode(e.season, e.episode))
        .map(|mut e| {
            if (e.season, e.episode) == current && anchor.partial_episode() {
                e.overview = None;
            }
            e
        })
        .collect();
    text_result(&json!({ "episodes": rows }))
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

/// 无数据库时的单次磁盘扫描集数上限（有 SQLite FTS5 索引时不再受限）。
const ENTITY_TIMELINE_FALLBACK_MAX_EPISODES: usize = 60;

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

/// Apply the display offset only to subtitle evidence in the current episode.
pub(super) fn subtitle_scope(scope: StorySpoilerScope, anchor: &PromptAnchor) -> StorySpoilerScope {
    match scope {
        StorySpoilerScope::UpToAnchor {
            season,
            episode,
            position_ms,
        } => StorySpoilerScope::UpToAnchor {
            season,
            episode,
            position_ms: position_ms.min(anchor.raw_cue_limit_ms()),
        },
        _ => scope,
    }
}

pub(super) fn host_max_spoiler_scope_with_coords(
    anchor: &PromptAnchor,
    chapter_task: Option<&ChapterTaskContext>,
    season: u32,
    episode: u32,
) -> StorySpoilerScope {
    let raw = anchor
        .max_spoiler_scope
        .as_deref()
        .or_else(|| chapter_task.map(|task| task.spoiler_boundary.as_str()))
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match raw {
        Some("full_series") => StorySpoilerScope::FullSeries,
        Some("full_media" | "episode" | "up_to_episode") => {
            StorySpoilerScope::UpToEpisode { season, episode }
        }
        _ => StorySpoilerScope::UpToAnchor {
            season,
            episode,
            position_ms: anchor.preview_through_ms(),
        },
    }
}

/// 解析模型请求的剧透范围并与宿主授权上限取交集。
///
/// 返回 `(effective_scope, max_allowed_scope, scope_clamped)`；
/// 即使模型主动传入 `full_series`，只要宿主未授权就会被强制收窄。
pub(super) fn resolve_effective_spoiler_scope(
    args: &Value,
    anchor: &PromptAnchor,
    chapter_task: Option<&ChapterTaskContext>,
) -> Result<(StorySpoilerScope, StorySpoilerScope, bool), String> {
    resolve_effective_spoiler_scope_with_coords(
        args,
        anchor,
        chapter_task,
        anchor.season.unwrap_or(1),
        anchor.episode.unwrap_or(1),
    )
}

pub(super) fn resolve_effective_spoiler_scope_with_coords(
    args: &Value,
    anchor: &PromptAnchor,
    chapter_task: Option<&ChapterTaskContext>,
    season: u32,
    episode: u32,
) -> Result<(StorySpoilerScope, StorySpoilerScope, bool), String> {
    let cutoff_ms = anchor.focus_cutoff_ms();
    let requested = parse_spoiler_scope_with_coords(args, season, episode, cutoff_ms)?;
    let max_allowed = host_max_spoiler_scope_with_coords(anchor, chapter_task, season, episode);
    let (effective, clamped) = requested.intersect(max_allowed);
    Ok((effective, max_allowed, clamped))
}

fn parse_spoiler_scope_with_coords(
    args: &Value,
    anchor_season: u32,
    anchor_episode: u32,
    position_ms: u64,
) -> Result<StorySpoilerScope, String> {
    let raw = args
        .get("scope")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    match raw {
        None | Some("up_to_anchor") => Ok(StorySpoilerScope::UpToAnchor {
            season: anchor_season,
            episode: anchor_episode,
            position_ms,
        }),
        Some("up_to_episode") => Ok(StorySpoilerScope::UpToEpisode {
            season: anchor_season,
            episode: anchor_episode,
        }),
        Some("full_series") => Ok(StorySpoilerScope::FullSeries),
        Some(_) => Err("scope 仅支持 up_to_anchor、up_to_episode 或 full_series".to_string()),
    }
}

/// 为跨集分集解析合适的字幕轨标识。
///
/// 锚点选择外挂字幕时，其 `choice_id` 包含当前集的文件路径；跨集查询时
/// 自动为目标分集匹配同语言（或首个可用）外挂/内嵌字幕轨。
pub(super) fn resolve_episode_subtitle_choice(
    episode_media_path: &Path,
    preferred_choice_id: &str,
) -> String {
    if !preferred_choice_id.starts_with("sidecar:") {
        return preferred_choice_id.to_string();
    }
    let preferred_path = Path::new(preferred_choice_id.trim_start_matches("sidecar:"));
    if same_media_stem(episode_media_path, preferred_path) {
        return preferred_choice_id.to_string();
    }
    let Ok(choices) = SubtitleService::list_choices(episode_media_path) else {
        return preferred_choice_id.to_string();
    };
    let preferred_lang = language_token_from_path(preferred_path);
    if let Some(lang) = preferred_lang.as_deref() {
        if let Some(matched) = choices.iter().find(|choice| {
            choice.supported
                && choice.source == SubtitleSource::Sidecar
                && choice
                    .language
                    .as_deref()
                    .is_some_and(|value| value.eq_ignore_ascii_case(lang))
        }) {
            return matched.id.clone();
        }
    }
    if let Some(sidecar) = choices
        .iter()
        .find(|choice| choice.supported && choice.source == SubtitleSource::Sidecar)
    {
        return sidecar.id.clone();
    }
    if let Some(embedded) = choices.iter().find(|choice| choice.supported) {
        return embedded.id.clone();
    }
    preferred_choice_id.to_string()
}

fn same_media_stem(media_path: &Path, sidecar_path: &Path) -> bool {
    let Some(media_dir) = media_path.parent() else {
        return false;
    };
    let Some(sidecar_dir) = sidecar_path.parent() else {
        return false;
    };
    if media_dir != sidecar_dir {
        return false;
    }
    let Some(media_stem) = media_path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let Some(sidecar_name) = sidecar_path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let media_lower = media_stem.to_ascii_lowercase();
    let sidecar_lower = sidecar_name.to_ascii_lowercase();
    sidecar_lower.starts_with(&format!("{media_lower}."))
}

fn language_token_from_path(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let (_, suffix) = stem.rsplit_once('.')?;
    let trimmed = suffix.trim();
    if trimmed.is_empty() || trimmed.len() > 16 {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn subtitle_source_fingerprint(episode_media_path: &Path, choice_id: &str) -> Option<String> {
    let target_path = if let Some(external) = choice_id.strip_prefix("sidecar:") {
        Path::new(external)
    } else {
        episode_media_path
    };
    let metadata = std::fs::metadata(target_path).ok()?;
    let len = metadata.len();
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    Some(format!("v1:{choice_id}:{len}:{modified_ms}"))
}

pub(super) struct SyncSeriesResult {
    pub(super) skipped: Vec<(u32, u32, String)>,
    pub(super) pending_episodes: usize,
}

/// 将剧集在防剧透范围内的分集字幕增量同步至 SQLite FTS5 索引。
///
/// - 文件指纹未变化的分集直接跳过解析，不重复触发磁盘读取或字幕提取。
/// - 自动清理已从媒体库移除分集的过期字幕索引。
/// - 当指定 `max_new_episodes` / `max_elapsed_ms` 预算时，优先同步最近分集并在
///   超预算时提前返回，通过 `pending_episodes` 告知上层尚有未索引分集。
#[allow(clippy::too_many_arguments)]
pub(super) fn sync_series_subtitles_in_scope(
    database: &mut Database,
    series_stable_id: &str,
    root: &Path,
    index: &LibraryIndex,
    group_key: &str,
    preferred_choice_id: &str,
    scope: StorySpoilerScope,
    max_new_episodes: Option<usize>,
    max_elapsed_ms: Option<u128>,
) -> SyncSeriesResult {
    // Prune stale index entries ONLY within seasons owned by this single library
    // root so watching Season 1 on one drive never wipes Season 2 stored on another.
    let all_valid_episodes: Vec<(u32, u32)> = index
        .files
        .iter()
        .filter(|file| file.group_key == group_key && file.episode.is_some())
        .map(|file| (file.season.unwrap_or(1), file.episode.unwrap_or(0)))
        .collect();
    let owned_seasons: Vec<u32> = all_valid_episodes.iter().map(|(s, _)| *s).collect();
    if let Err(error) = database.prune_stale_subtitle_sources_for_seasons(
        series_stable_id,
        &owned_seasons,
        &all_valid_episodes,
    ) {
        tracing::warn!(
            details = ?error.details,
            "failed to prune stale subtitle index sources"
        );
    }

    let mut files: Vec<_> = index
        .files
        .iter()
        .filter(|file| file.group_key == group_key && file.episode.is_some())
        .filter(|file| scope.includes_episode(file.season.unwrap_or(1), file.episode.unwrap_or(0)))
        .collect();
    // Index newest/closest episodes first when a budget applies so current-arc
    // context is immediately available on cold start.
    files.sort_by(|a, b| {
        (b.season.unwrap_or(1), b.episode.unwrap_or(0), &a.file_name).cmp(&(
            a.season.unwrap_or(1),
            a.episode.unwrap_or(0),
            &b.file_name,
        ))
    });

    let started = Instant::now();
    let mut skipped = Vec::new();
    let mut newly_indexed = 0usize;
    let mut pending_episodes = 0usize;
    let mut budget_exhausted = false;

    for file in files {
        let season = file.season.unwrap_or(1);
        let episode = file.episode.unwrap_or(0);
        let episode_media_path = root.join(&file.relative_path);
        let resolved_choice =
            resolve_episode_subtitle_choice(&episode_media_path, preferred_choice_id);
        let fingerprint = subtitle_source_fingerprint(&episode_media_path, &resolved_choice);

        if let Some(ref fp) = fingerprint {
            if let Ok(Some(existing)) =
                database
                    .repository()
                    .get_subtitle_index_source(series_stable_id, season, episode)
            {
                if existing.subtitle_choice_id == resolved_choice && existing.content_hash == *fp {
                    continue;
                }
            }
        }

        if budget_exhausted
            || max_new_episodes.is_some_and(|cap| newly_indexed >= cap)
            || max_elapsed_ms.is_some_and(|cap| started.elapsed().as_millis() >= cap)
        {
            budget_exhausted = true;
            pending_episodes += 1;
            continue;
        }

        match load_tool_transcript(&episode_media_path, &resolved_choice) {
            Ok(transcript) => {
                let fp = fingerprint.unwrap_or_else(|| {
                    format!("v1:{resolved_choice}:cues:{}", transcript.cues.len())
                });
                let cues: Vec<SubtitleCueInput> = transcript
                    .cues
                    .into_iter()
                    .map(|cue| SubtitleCueInput {
                        cue_index: cue.index,
                        start_ms: cue.start_ms,
                        end_ms: cue.end_ms,
                        text: cue.text,
                    })
                    .collect();
                if let Err(error) = database.sync_episode_subtitle_index(
                    series_stable_id,
                    season,
                    episode,
                    &resolved_choice,
                    &fp,
                    &cues,
                ) {
                    tracing::warn!(
                        season,
                        episode,
                        details = ?error.details,
                        "failed to persist subtitle fts5 index"
                    );
                    skipped.push((season, episode, error.message));
                } else {
                    newly_indexed += 1;
                }
            }
            Err(reason) => {
                skipped.push((season, episode, reason));
            }
        }
    }
    skipped.sort_by_key(|(s, e, _)| (*s, *e));
    SyncSeriesResult {
        skipped,
        pending_episodes,
    }
}

/// 纯函数聚合：名字 × 台词集上做大小写不敏感子串匹配，输出逐集命中
/// （首次出现锚点 + 次数）、无法加载字幕的集，以及正文提到该名字的
/// 用户确认批注。台词命中是 derived（机械）；批注是用户确认的知识，
/// 只读回带，AI 没有任何直写路径。名字由调用方（模型）从上下文挑选。
#[cfg(test)]
pub(super) fn aggregate_entity_timeline(
    names: &[String],
    episodes: &[EpisodeScanInput],
) -> (Vec<EntityAggregated>, Vec<(u32, u32, String)>) {
    aggregate_entity_timeline_scoped(names, episodes, StorySpoilerScope::FullSeries)
}

fn aggregate_entity_timeline_scoped(
    names: &[String],
    episodes: &[EpisodeScanInput],
    scope: StorySpoilerScope,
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
        if !scope.includes_episode(entry.season, entry.episode) {
            continue;
        }
        if let Err(reason) = &entry.transcript {
            skipped.push((entry.season, entry.episode, reason.clone()));
        }
        for (index, name) in names.iter().enumerate() {
            let needle = name.trim().to_lowercase();
            if needle.is_empty() {
                continue;
            }
            // 用户确认批注：正文提到该名字且在防剧透范围内即回带。
            for (position_ms, body) in &entry.notes {
                if !scope.allows_moment(entry.season, entry.episode, *position_ms) {
                    continue;
                }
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
                    if !scope.allows_moment(entry.season, entry.episode, cue.end_ms) {
                        continue;
                    }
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

/// 跨集「角色出场时间线」：优先接入 SQLite FTS5 增量字幕索引（无 60 集上限），
/// 并在数据库查询层强制执行防剧透范围（默认 `up_to_anchor`）；无数据库时安全
/// 降级回文件扫描并同样执行防剧透过滤。仅本地媒体库会话可用。
pub(super) fn entity_timeline(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let (scope, max_allowed, scope_clamped) =
        resolve_effective_spoiler_scope(args, anchor, chapter_task)?;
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
        .filter(|file| scope.includes_episode(file.season.unwrap_or(1), file.episode.unwrap_or(0)))
        .collect();
    files.sort_by_key(|file| {
        (
            file.season.unwrap_or(1),
            file.episode.unwrap_or(0),
            file.file_name.clone(),
        )
    });

    let episode_paths: Vec<(u32, u32, PathBuf)> = files
        .iter()
        .map(|file| {
            (
                file.season.unwrap_or(1),
                file.episode.unwrap_or(0),
                root.join(&file.relative_path),
            )
        })
        .collect();

    let database = open_optional_database(chapter_task);
    let (aggregated, skipped, indexed) = if let Some(mut db) = database {
        let series_stable_id =
            resolve_series_stable_id(Some(&index), Some(&group_key), None, &media_path);
        let sync_result = sync_series_subtitles_in_scope(
            &mut db,
            &series_stable_id,
            &root,
            &index,
            &group_key,
            &choice_id,
            scope,
            None,
            None,
        );
        let skipped = sync_result.skipped;
        let repo = db.repository();
        let mut entities = Vec::with_capacity(names.len());
        for name in &names {
            let db_hits = repo
                .aggregate_series_entity_hits(
                    &series_stable_id,
                    name,
                    subtitle_scope(scope, anchor),
                )
                .map_err(|error| error.message)?;
            let hits = db_hits
                .into_iter()
                .map(|hit| EntityHit {
                    season: hit.season,
                    episode: hit.episode,
                    first_seen_ms: hit.first_seen_ms,
                    occurrences: hit.occurrences,
                })
                .collect();
            let annotations = collect_confirmed_annotations_for_name(&episode_paths, name, scope);
            entities.push(EntityAggregated {
                name: name.clone(),
                hits,
                annotations,
            });
        }
        (entities, skipped, true)
    } else {
        if files.len() > ENTITY_TIMELINE_FALLBACK_MAX_EPISODES {
            files.truncate(ENTITY_TIMELINE_FALLBACK_MAX_EPISODES);
        }
        let scans: Vec<EpisodeScanInput> = files
            .iter()
            .map(|file| {
                let episode_media_path = root.join(&file.relative_path);
                let resolved_choice =
                    resolve_episode_subtitle_choice(&episode_media_path, &choice_id);
                EpisodeScanInput {
                    season: file.season.unwrap_or(1),
                    episode: file.episode.unwrap_or(0),
                    media_file_name: file.file_name.clone(),
                    transcript: load_tool_transcript(&episode_media_path, &resolved_choice),
                    notes: load_group_episode_notes(&episode_media_path),
                }
            })
            .collect();
        let (entities, skipped) =
            aggregate_entity_timeline_scoped(&names, &scans, subtitle_scope(scope, anchor));
        (entities, skipped, false)
    };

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
        "indexed": indexed,
        "spoilerScope": scope.label(),
        "maxAllowedScope": max_allowed.label(),
        "scopeClamped": scope_clamped,
        "note": "机械聚合自本机媒体库的台词文本；非语义判断，仅供参考。confirmedAnnotation 为用户确认过的批注，可作为已验证知识。",
        "names": names,
        "entities": entities,
        "skippedEpisodes": skipped,
    }))
}

pub(super) fn open_optional_database(
    chapter_task: Option<&ChapterTaskContext>,
) -> Option<Database> {
    let path = resolve_database_path(chapter_task)?;
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match Database::open(&path) {
        Ok(db) => Some(db),
        Err(error) => {
            tracing::warn!(
                details = ?error.details,
                "failed to open MCP SQLite database, falling back to non-indexed path"
            );
            None
        }
    }
}

fn collect_confirmed_annotations_for_name(
    episodes: &[(u32, u32, PathBuf)],
    name: &str,
    scope: StorySpoilerScope,
) -> Vec<EntityAnnotation> {
    let needle = name.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut annotations = Vec::new();
    for (season, episode, episode_media_path) in episodes {
        for (position_ms, body) in load_group_episode_notes(episode_media_path) {
            if !scope.allows_moment(*season, *episode, position_ms) {
                continue;
            }
            if body.to_lowercase().contains(&needle) {
                annotations.push(EntityAnnotation {
                    season: *season,
                    episode: *episode,
                    position_ms,
                    body,
                });
                if annotations.len() >= ENTITY_TIMELINE_MAX_NOTES {
                    return annotations;
                }
            }
        }
    }
    annotations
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
