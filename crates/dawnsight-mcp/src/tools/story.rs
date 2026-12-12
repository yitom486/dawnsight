//! Optional, model-driven structured story memory MCP tools.
//!
//! Exposes two tightly scoped tools:
//! - `dawnsight_query_story`: read spoiler-bounded structured entities & claims,
//!   auto-seeding from TMDB/Wiki cast metadata on first touch and falling back
//!   to SQLite FTS5 cross-episode subtitle search when structured memory is sparse.
//! - `dawnsight_record_story_memory`: voluntarily persist high-value long-term
//!   plot knowledge (characters, aliases, relationships, events, foreshadowing,
//!   reveals) with strict Rust-enforced spoiler ceilings and evidence grounding.

use std::collections::HashSet;
use std::path::PathBuf;

use dawnsight_core::tool_contract as contract;
use dawnsight_library::{
    load_library_index, resolve_series_stable_id, Database, MediaMetadataContext, StoryClaimInput,
    StoryEntityInput, StoryEvidenceInput, StoryQueryParams, StorySpoilerScope, SubtitleSearchHit,
    VALID_CLAIM_KINDS, VALID_CLAIM_STATUSES, VALID_ENTITY_KINDS, VALID_EPISTEMICS,
    VALID_EVIDENCE_MEDIA_TYPES,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::snapshot::{ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor};

use super::context::{
    load_media_context, open_optional_database, parse_spoiler_scope, resolve_group_key,
    sync_series_subtitles_in_scope,
};
use super::{require_anchor, resolve_paths, text_result};

const MAX_QUERY_CHARS: usize = 120;
const MAX_ENTITY_FILTER: usize = 8;
const MAX_WRITE_ENTITIES: usize = 12;
const MAX_WRITE_CLAIMS: usize = 12;
const MAX_FALLBACK_HITS: usize = 8;

pub(crate) fn tool_json(name: &str) -> Option<Value> {
    if name == contract::TOOL_QUERY_STORY {
        return Some(json!({
            "name": contract::TOOL_QUERY_STORY,
            "description": "Query the current series' persistent structured story memory (characters, aliases, relationships, key events, foreshadowing, reveals) strictly filtered by spoiler scope (defaults to up_to_anchor). Automatically seeds cast metadata on first touch and falls back to cross-episode SQLite FTS5 subtitle search when structured memory is sparse so cold-start queries still return grounded clues in one call. Optional — call only when cross-episode plot context helps answer the user's question.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1, "maxLength": MAX_QUERY_CHARS },
                    "entities": {
                        "type": "array",
                        "maxItems": MAX_ENTITY_FILTER,
                        "items": { "type": "string", "minLength": 1, "maxLength": 120 }
                    },
                    "kinds": {
                        "type": "array",
                        "maxItems": 5,
                        "items": { "type": "string", "enum": VALID_CLAIM_KINDS }
                    },
                    "scope": {
                        "type": "string",
                        "enum": ["up_to_anchor", "up_to_episode", "full_series"]
                    },
                    "includeTranscriptFallback": { "type": "boolean", "default": true },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 20 }
                },
                "required": [],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": crate::server::tool_read_only_hint(name) }
        }));
    }
    if name == contract::TOOL_RECORD_STORY_MEMORY {
        let entity_item_schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 120 },
                "kind": { "type": "string", "enum": VALID_ENTITY_KINDS },
                "aliases": {
                    "type": "array",
                    "maxItems": 12,
                    "items": { "type": "string", "minLength": 1, "maxLength": 120 }
                },
                "summary": { "type": "string", "maxLength": 2000 },
                "firstSeenSeason": { "type": "integer", "minimum": 0 },
                "firstSeenEpisode": { "type": "integer", "minimum": 0 },
                "firstSeenMs": { "type": "integer", "minimum": 0 }
            },
            "required": ["name"],
            "additionalProperties": false
        });
        let evidence_item_schema = json!({
            "type": "object",
            "properties": {
                "season": { "type": "integer", "minimum": 0 },
                "episode": { "type": "integer", "minimum": 0 },
                "startMs": { "type": "integer", "minimum": 0 },
                "endMs": { "type": "integer", "minimum": 0 },
                "quote": { "type": "string", "maxLength": 500 },
                "mediaType": { "type": "string", "enum": VALID_EVIDENCE_MEDIA_TYPES }
            },
            "required": ["season", "episode", "startMs"],
            "additionalProperties": false
        });
        let claim_item_schema = json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "enum": VALID_CLAIM_KINDS },
                "epistemic": { "type": "string", "enum": VALID_EPISTEMICS },
                "status": { "type": "string", "enum": VALID_CLAIM_STATUSES },
                "subject": { "type": "string", "minLength": 1, "maxLength": 120 },
                "object": { "type": "string", "minLength": 1, "maxLength": 120 },
                "predicate": { "type": "string", "minLength": 1, "maxLength": 120 },
                "title": { "type": "string", "minLength": 1, "maxLength": 200 },
                "summary": { "type": "string", "minLength": 1, "maxLength": 2000 },
                "revealedSeason": { "type": "integer", "minimum": 0 },
                "revealedEpisode": { "type": "integer", "minimum": 0 },
                "revealedMs": { "type": "integer", "minimum": 0 },
                "occurredSeason": { "type": "integer", "minimum": 0 },
                "occurredEpisode": { "type": "integer", "minimum": 0 },
                "occurredMs": { "type": "integer", "minimum": 0 },
                "confidence": { "type": "number", "minimum": 0, "maximum": 1 },
                "evidence": {
                    "type": "array",
                    "maxItems": 8,
                    "items": evidence_item_schema
                }
            },
            "required": ["kind", "epistemic", "title", "summary"],
            "additionalProperties": false
        });
        return Some(json!({
            "name": contract::TOOL_RECORD_STORY_MEMORY,
            "description": "Voluntarily record high-value, long-term structured story knowledge (new important characters/items, aliases, relationship shifts, major plot events, foreshadowing, reveals) into Dawnsight's shared series story memory (separate from user personal notes). Entities resolve by natural name/alias — never invent IDs. Observed claims MUST include grounded evidence timestamps. Revealed coordinates and evidence cannot exceed the current viewing anchor. Do not record casual chatter and never mention writing memory in user-facing replies.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "entities": {
                        "type": "array",
                        "maxItems": MAX_WRITE_ENTITIES,
                        "items": entity_item_schema
                    },
                    "claims": {
                        "type": "array",
                        "maxItems": MAX_WRITE_CLAIMS,
                        "items": claim_item_schema
                    }
                },
                "required": [],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": crate::server::tool_read_only_hint(name) }
        }));
    }
    None
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct QueryStoryArgs {
    query: Option<String>,
    #[serde(default)]
    entities: Vec<String>,
    #[serde(default)]
    kinds: Vec<String>,
    scope: Option<String>,
    include_transcript_fallback: Option<bool>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordStoryArgs {
    #[serde(default)]
    entities: Vec<RecordEntityArg>,
    #[serde(default)]
    claims: Vec<RecordClaimArg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordEntityArg {
    name: String,
    kind: Option<String>,
    #[serde(default)]
    aliases: Vec<String>,
    summary: Option<String>,
    first_seen_season: Option<u32>,
    first_seen_episode: Option<u32>,
    first_seen_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordClaimArg {
    kind: String,
    epistemic: String,
    status: Option<String>,
    subject: Option<String>,
    object: Option<String>,
    predicate: Option<String>,
    title: String,
    summary: String,
    revealed_season: Option<u32>,
    revealed_episode: Option<u32>,
    revealed_ms: Option<u64>,
    occurred_season: Option<u32>,
    occurred_episode: Option<u32>,
    occurred_ms: Option<u64>,
    confidence: Option<f64>,
    #[serde(default)]
    evidence: Vec<RecordEvidenceArg>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordEvidenceArg {
    season: u32,
    episode: u32,
    start_ms: u64,
    end_ms: Option<u64>,
    quote: Option<String>,
    media_type: Option<String>,
}

struct ResolvedSeriesScope {
    series_stable_id: String,
    series_title: Option<String>,
    root: Option<PathBuf>,
    group_key: Option<String>,
    library_index: Option<dawnsight_library::LibraryIndex>,
    metadata_context: Option<MediaMetadataContext>,
}

fn resolve_series_scope(
    snapshot: &DawnsightMcpSnapshot,
    anchor: &PromptAnchor,
) -> ResolvedSeriesScope {
    let media_path = PathBuf::from(&anchor.media_path);
    let online_media_id = snapshot
        .online
        .as_ref()
        .map(|online| online.media_id.as_str());
    if let Ok((root, resolved_media)) = resolve_paths(anchor) {
        let library_index = load_library_index(&root).ok().flatten();
        let group_key = resolve_group_key(&root, anchor, &resolved_media).ok();
        let metadata_context = load_media_context(&root, anchor, &resolved_media)
            .ok()
            .flatten();
        let series_stable_id = resolve_series_stable_id(
            library_index.as_ref(),
            group_key.as_deref(),
            online_media_id,
            &resolved_media,
        );
        let series_title = snapshot
            .library
            .as_ref()
            .map(|lib| lib.title.clone())
            .or_else(|| {
                metadata_context
                    .as_ref()
                    .map(|ctx| ctx.group.title.clone())
                    .filter(|title| !title.trim().is_empty())
            })
            .or_else(|| anchor.media_title.clone());
        return ResolvedSeriesScope {
            series_stable_id,
            series_title,
            root: Some(root),
            group_key,
            library_index,
            metadata_context,
        };
    }

    let series_stable_id = resolve_series_stable_id(
        None,
        anchor.group_key.as_deref(),
        online_media_id,
        &media_path,
    );
    let series_title = snapshot
        .library
        .as_ref()
        .map(|lib| lib.title.clone())
        .or_else(|| {
            snapshot
                .online
                .as_ref()
                .and_then(|online| online.title.clone())
        })
        .or_else(|| anchor.media_title.clone());
    ResolvedSeriesScope {
        series_stable_id,
        series_title,
        root: None,
        group_key: anchor.group_key.clone(),
        library_index: None,
        metadata_context: None,
    }
}

fn build_cast_seed_entities(context: &MediaMetadataContext) -> Vec<StoryEntityInput> {
    let mut seeds = Vec::new();
    let mut seen_names = HashSet::new();

    if let Some(wiki) = context.wiki.as_ref() {
        for character in &wiki.zh_cast {
            let name = character.name.trim();
            if name.is_empty() || !seen_names.insert(name.to_lowercase()) {
                continue;
            }
            let summary = match (
                character.actor.trim().is_empty(),
                character
                    .bio
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            ) {
                (false, Some(bio)) => Some(format!("演员：{}；{}", character.actor.trim(), bio)),
                (false, None) => Some(format!("演员：{}", character.actor.trim())),
                (true, Some(bio)) => Some(bio.to_string()),
                (true, None) => None,
            };
            seeds.push(StoryEntityInput {
                name: name.to_string(),
                kind: "character".to_string(),
                aliases: Vec::new(),
                summary,
                first_seen_season: None,
                first_seen_episode: None,
                first_seen_ms: None,
                source: "metadata_cast".to_string(),
            });
        }
        for character in &wiki.characters {
            let name = character.name.trim();
            if name.is_empty() || !seen_names.insert(name.to_lowercase()) {
                continue;
            }
            let summary = match (
                character.actor.trim().is_empty(),
                character
                    .bio
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty()),
            ) {
                (false, Some(bio)) => Some(format!("演员：{}；{}", character.actor.trim(), bio)),
                (false, None) => Some(format!("演员：{}", character.actor.trim())),
                (true, Some(bio)) => Some(bio.to_string()),
                (true, None) => None,
            };
            seeds.push(StoryEntityInput {
                name: name.to_string(),
                kind: "character".to_string(),
                aliases: Vec::new(),
                summary,
                first_seen_season: None,
                first_seen_episode: None,
                first_seen_ms: None,
                source: "metadata_cast".to_string(),
            });
        }
    }

    for member in context.group.cast.iter().take(24) {
        let character = member.character.trim();
        let actor = member.name.trim();
        let name = if !character.is_empty() {
            character
        } else {
            actor
        };
        if name.is_empty() || !seen_names.insert(name.to_lowercase()) {
            continue;
        }
        let summary = if !character.is_empty() && !actor.is_empty() {
            Some(format!("演员：{actor}"))
        } else {
            None
        };
        seeds.push(StoryEntityInput {
            name: name.to_string(),
            kind: "character".to_string(),
            aliases: Vec::new(),
            summary,
            first_seen_season: None,
            first_seen_episode: None,
            first_seen_ms: None,
            source: "metadata_cast".to_string(),
        });
    }
    seeds
}

fn ensure_cast_seeded(database: &mut Database, resolved: &ResolvedSeriesScope) {
    let Some(context) = resolved.metadata_context.as_ref() else {
        return;
    };
    let already_seeded = database
        .repository()
        .has_seeded_story_entities(&resolved.series_stable_id)
        .unwrap_or(false);
    if already_seeded {
        return;
    }
    let seeds = build_cast_seed_entities(context);
    if !seeds.is_empty() {
        if let Err(error) = database.seed_story_entities(&resolved.series_stable_id, &seeds) {
            tracing::warn!(
                details = ?error.details,
                "failed to seed story entities from metadata cast"
            );
        }
    }
}

fn format_episode_ref(season: u32, episode: u32, ms: u64) -> String {
    let total_sec = ms / 1000;
    let hours = total_sec / 3600;
    let minutes = (total_sec / 60) % 60;
    let seconds = total_sec % 60;
    let clock = if hours == 0 {
        format!("{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    };
    if season > 1 {
        format!("[第{season}季第{episode}集 · {clock}]")
    } else {
        format!("[第{episode}集 · {clock}]")
    }
}

pub(super) fn query_story(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let parsed: QueryStoryArgs =
        serde_json::from_value(args.clone()).map_err(|_| "无效的剧情记忆查询参数".to_string())?;
    let query = parsed
        .query
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    if let Some(ref q) = query {
        if q.chars().count() > MAX_QUERY_CHARS {
            return Err("query 长度不能超过 120 个字符".to_string());
        }
    }
    if parsed.entities.len() > MAX_ENTITY_FILTER {
        return Err("单次查询最多指定 8 个实体名称".to_string());
    }
    let scope_arg = parsed
        .scope
        .as_deref()
        .map(|s| json!({ "scope": s }))
        .unwrap_or_else(|| json!({}));
    let scope = parse_spoiler_scope(&scope_arg, anchor)?;
    let include_fallback = parsed.include_transcript_fallback.unwrap_or(true);
    let limit = parsed.limit.unwrap_or(20).clamp(1, 50);

    let mut database =
        open_optional_database(chapter_task).ok_or_else(|| "剧情记忆存储当前不可用".to_string())?;
    let resolved = resolve_series_scope(snapshot, anchor);
    ensure_cast_seeded(&mut database, &resolved);

    let memory = database
        .repository()
        .query_story_memory(
            &resolved.series_stable_id,
            &StoryQueryParams {
                query: query.clone(),
                entity_names: parsed.entities.clone(),
                kinds: parsed.kinds.clone(),
                scope,
                limit,
            },
        )
        .map_err(|error| error.message)?;

    let mut fallback_hits: Vec<SubtitleSearchHit> = Vec::new();
    if include_fallback && memory.claims.len() < 3 {
        let mut terms: Vec<String> = Vec::new();
        if let Some(ref q) = query {
            terms.push(q.clone());
        }
        for entity in &parsed.entities {
            let trimmed = entity.trim();
            if !trimmed.is_empty() && !terms.iter().any(|existing| existing == trimmed) {
                terms.push(trimmed.to_string());
            }
        }
        if !terms.is_empty() {
            if let (Some(root), Some(index), Some(group_key), Some(choice_id)) = (
                resolved.root.as_deref(),
                resolved.library_index.as_ref(),
                resolved.group_key.as_deref(),
                anchor
                    .subtitle_choice_id
                    .as_deref()
                    .filter(|id| !id.trim().is_empty()),
            ) {
                let _ = sync_series_subtitles_in_scope(
                    &mut database,
                    &resolved.series_stable_id,
                    root,
                    index,
                    group_key,
                    choice_id,
                    scope,
                );
            }
            let repo = database.repository();
            let mut seen_hits = HashSet::new();
            for term in terms.iter().take(4) {
                if let Ok(hits) = repo.search_series_subtitles(
                    &resolved.series_stable_id,
                    term,
                    scope,
                    MAX_FALLBACK_HITS,
                ) {
                    for hit in hits {
                        let key = (hit.season, hit.episode, hit.start_ms, hit.cue_index);
                        if seen_hits.insert(key) {
                            fallback_hits.push(hit);
                            if fallback_hits.len() >= MAX_FALLBACK_HITS {
                                break;
                            }
                        }
                    }
                }
                if fallback_hits.len() >= MAX_FALLBACK_HITS {
                    break;
                }
            }
            fallback_hits.sort_by_key(|hit| (hit.season, hit.episode, hit.start_ms));
        }
    }

    let memory_status = if !memory.claims.is_empty() {
        "populated"
    } else if !fallback_hits.is_empty() {
        "cold_start_with_transcript_fallback"
    } else {
        "empty"
    };

    let entities_json: Vec<Value> = memory
        .entities
        .into_iter()
        .map(|entity| {
            let first_seen = match (entity.first_seen_season, entity.first_seen_episode) {
                (Some(s), Some(e)) => Some(json!({
                    "season": s,
                    "episode": e,
                    "positionMs": entity.first_seen_ms.unwrap_or(0),
                    "ref": format_episode_ref(s, e, entity.first_seen_ms.unwrap_or(0)),
                })),
                _ => None,
            };
            json!({
                "displayName": entity.display_name,
                "kind": entity.kind,
                "aliases": entity.aliases,
                "summary": entity.summary,
                "firstSeen": first_seen,
                "source": entity.source,
            })
        })
        .collect();

    let claims_json: Vec<Value> = memory
        .claims
        .into_iter()
        .map(|claim| {
            let evidence: Vec<Value> = claim
                .evidence
                .into_iter()
                .map(|ev| {
                    json!({
                        "season": ev.season,
                        "episode": ev.episode,
                        "startMs": ev.start_ms,
                        "endMs": ev.end_ms,
                        "quote": ev.quote,
                        "mediaType": ev.media_type,
                        "ref": format_episode_ref(ev.season, ev.episode, ev.start_ms),
                    })
                })
                .collect();
            let occurred = match (claim.occurred_season, claim.occurred_episode) {
                (Some(s), Some(e)) => Some(json!({
                    "season": s,
                    "episode": e,
                    "positionMs": claim.occurred_ms.unwrap_or(0),
                    "ref": format_episode_ref(s, e, claim.occurred_ms.unwrap_or(0)),
                })),
                _ => None,
            };
            json!({
                "kind": claim.kind,
                "epistemic": claim.epistemic,
                "status": claim.status,
                "subject": claim.subject_name,
                "object": claim.object_name,
                "predicate": claim.predicate,
                "title": claim.title,
                "summary": claim.summary,
                "revealed": {
                    "season": claim.revealed_season,
                    "episode": claim.revealed_episode,
                    "positionMs": claim.revealed_ms,
                    "ref": format_episode_ref(claim.revealed_season, claim.revealed_episode, claim.revealed_ms),
                },
                "occurred": occurred,
                "confidence": claim.confidence,
                "sourceAgent": claim.source_agent,
                "evidence": evidence,
            })
        })
        .collect();

    let fallback_json: Vec<Value> = fallback_hits
        .into_iter()
        .map(|hit| {
            json!({
                "season": hit.season,
                "episode": hit.episode,
                "startMs": hit.start_ms,
                "endMs": hit.end_ms,
                "text": hit.text,
                "ref": format_episode_ref(hit.season, hit.episode, hit.start_ms),
            })
        })
        .collect();

    text_result(&json!({
        "seriesTitle": resolved.series_title,
        "spoilerScope": scope.label(),
        "memoryStatus": memory_status,
        "entities": entities_json,
        "claims": claims_json,
        "transcriptFallback": fallback_json,
    }))
}

pub(super) fn record_story_memory(
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: Option<&ChapterTaskContext>,
    args: &Value,
) -> Result<Value, String> {
    let anchor = require_anchor(snapshot)?;
    let parsed: RecordStoryArgs =
        serde_json::from_value(args.clone()).map_err(|_| "无效的剧情记忆写入参数".to_string())?;
    if parsed.entities.is_empty() && parsed.claims.is_empty() {
        return Err("请至少提供一条实体或剧情记忆内容".to_string());
    }
    if parsed.entities.len() > MAX_WRITE_ENTITIES {
        return Err("单次最多写入 12 个实体".to_string());
    }
    if parsed.claims.len() > MAX_WRITE_CLAIMS {
        return Err("单次最多写入 12 条剧情记忆".to_string());
    }

    let anchor_season = anchor.season.unwrap_or(1);
    let anchor_episode = anchor.episode.unwrap_or(1);
    let write_ceiling = if chapter_task.is_some() {
        StorySpoilerScope::UpToEpisode {
            season: anchor_season,
            episode: anchor_episode,
        }
    } else {
        StorySpoilerScope::UpToAnchor {
            season: anchor_season,
            episode: anchor_episode,
            position_ms: anchor.position_ms,
        }
    };
    let source_agent = if chapter_task.is_some() {
        "chapter"
    } else {
        "chat"
    };

    let mut entity_inputs = Vec::with_capacity(parsed.entities.len());
    for entity in parsed.entities {
        if let (Some(s), Some(e)) = (entity.first_seen_season, entity.first_seen_episode) {
            let ms = entity.first_seen_ms.unwrap_or(0);
            if !write_ceiling.allows_moment(s, e, ms) {
                return Err("实体的首次出场位置不能超过当前观看进度".to_string());
            }
        }
        entity_inputs.push(StoryEntityInput {
            name: entity.name,
            kind: entity.kind.unwrap_or_else(|| "character".to_string()),
            aliases: entity.aliases,
            summary: entity.summary,
            first_seen_season: entity.first_seen_season,
            first_seen_episode: entity.first_seen_episode,
            first_seen_ms: entity.first_seen_ms,
            source: source_agent.to_string(),
        });
    }

    let mut claim_inputs = Vec::with_capacity(parsed.claims.len());
    for claim in parsed.claims {
        let revealed_season = claim.revealed_season.unwrap_or(anchor_season);
        let revealed_episode = claim.revealed_episode.unwrap_or(anchor_episode);
        let revealed_ms = claim.revealed_ms.unwrap_or_else(|| {
            if (revealed_season, revealed_episode) == (anchor_season, anchor_episode) {
                anchor.position_ms
            } else {
                0
            }
        });
        if !write_ceiling.allows_moment(revealed_season, revealed_episode, revealed_ms) {
            return Err("剧情记忆的揭晓时间不能超过当前观看进度".to_string());
        }
        let mut evidence_inputs = Vec::with_capacity(claim.evidence.len());
        for ev in claim.evidence {
            let check_ms = ev.end_ms.unwrap_or(ev.start_ms);
            if !write_ceiling.allows_moment(ev.season, ev.episode, ev.start_ms)
                || !write_ceiling.allows_moment(ev.season, ev.episode, check_ms)
            {
                return Err("剧情记忆的证据位置不能超过当前观看进度".to_string());
            }
            evidence_inputs.push(StoryEvidenceInput {
                season: ev.season,
                episode: ev.episode,
                start_ms: ev.start_ms,
                end_ms: ev.end_ms,
                quote: ev.quote,
                media_type: ev.media_type.unwrap_or_else(|| "subtitle".to_string()),
            });
        }
        claim_inputs.push(StoryClaimInput {
            kind: claim.kind,
            epistemic: claim.epistemic,
            status: claim.status.unwrap_or_else(|| "active".to_string()),
            subject_name: claim.subject,
            object_name: claim.object,
            predicate: claim.predicate,
            title: claim.title,
            summary: claim.summary,
            revealed_season,
            revealed_episode,
            revealed_ms,
            occurred_season: claim.occurred_season,
            occurred_episode: claim.occurred_episode,
            occurred_ms: claim.occurred_ms,
            confidence: claim.confidence.unwrap_or(0.85),
            source_agent: source_agent.to_string(),
            evidence: evidence_inputs,
        });
    }

    let mut database =
        open_optional_database(chapter_task).ok_or_else(|| "剧情记忆存储当前不可用".to_string())?;
    let resolved = resolve_series_scope(snapshot, anchor);
    let summary = database
        .record_story_memory(&resolved.series_stable_id, &entity_inputs, &claim_inputs)
        .map_err(|error| error.message)?;

    text_result(&json!({
        "seriesTitle": resolved.series_title,
        "spoilerCeiling": write_ceiling.label(),
        "entitiesUpserted": summary.entities_upserted,
        "aliasesAdded": summary.aliases_added,
        "claimsUpserted": summary.claims_upserted,
        "evidenceAdded": summary.evidence_added,
    }))
}
