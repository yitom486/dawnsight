//! Optional, model-driven structured story memory MCP tools.
//!
//! Exposes two tightly scoped tools:
//! - `dawnsight_query_story`: read spoiler-bounded structured entities, aliases,
//!   claims, published chapter summaries, and coverage metrics, auto-seeding
//!   neutral cast metadata on first touch and falling back to SQLite FTS5
//!   cross-episode subtitle search when structured memory is sparse.
//! - `dawnsight_record_story_memory`: voluntarily persist high-value long-term
//!   plot knowledge (characters, spoiler-gated aliases, relationships, events,
//!   foreshadowing, reveals) with per-item Rust validation, spoiler ceilings,
//!   and evidence grounding.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use dawnsight_core::tool_contract as contract;
use dawnsight_library::{
    load_library_index, resolve_series_stable_id, spoiler_cutoff_ms, Database,
    MediaMetadataContext, StoryAliasInput, StoryClaimInput, StoryEntityInput, StoryEvidenceInput,
    StoryItemOutcome, StoryQueryParams, StorySpoilerScope, SubtitleSearchHit, VALID_CLAIM_KINDS,
    VALID_CLAIM_STATUSES, VALID_ENTITY_KINDS, VALID_EPISTEMICS, VALID_EVIDENCE_MEDIA_TYPES,
};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::snapshot::{ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor};

use super::context::{
    host_max_spoiler_scope_with_coords, load_media_context, open_optional_database,
    resolve_effective_spoiler_scope_with_coords, resolve_group_key, sync_series_subtitles_in_scope,
};
use super::{require_anchor, resolve_paths, text_result};

const MAX_QUERY_CHARS: usize = 120;
const MAX_ENTITY_FILTER: usize = 8;
const MAX_KEYWORDS_FILTER: usize = 8;
const MAX_WRITE_ENTITIES: usize = 12;
const MAX_WRITE_CLAIMS: usize = 12;
const MAX_FALLBACK_HITS: usize = 10;
const MAX_HITS_PER_EPISODE: usize = 2;
const MAX_CHAPTER_SUMMARIES: usize = 10;
const SYNC_QUERY_MAX_NEW_EPISODES: usize = 8;
const SYNC_QUERY_MAX_ELAPSED_MS: u128 = 2_000;
const EVIDENCE_SUBTITLE_TOLERANCE_MS: u64 = 10_000;

pub(crate) fn tool_json(name: &str) -> Option<Value> {
    if name == contract::TOOL_QUERY_STORY {
        return Some(json!({
            "name": contract::TOOL_QUERY_STORY,
            "description": "Query the current series' persistent structured story memory (characters, spoiler-gated aliases, relationships, key events, foreshadowing, reveals), published chapter summaries, and indexing coverage — strictly intersected with the host's maximum spoiler scope (defaults to up_to_anchor; models cannot expand beyond host authorization). Automatically seeds neutral cast metadata on first touch and falls back to cross-episode SQLite FTS5 subtitle search when structured memory is sparse so cold-start queries still return grounded clues in one call. Check evidenceUse and sourceAgent before citing a claim. Disputed entries describe conflicts, inferred entries are hypotheses, and superseded entries are omitted.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "minLength": 1, "maxLength": MAX_QUERY_CHARS },
                    "keywords": {
                        "type": "array",
                        "maxItems": MAX_KEYWORDS_FILTER,
                        "items": { "type": "string", "minLength": 1, "maxLength": 64 }
                    },
                    "entity": { "type": "string", "minLength": 1, "maxLength": 120 },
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
        let alias_item_schema = json!({
            "oneOf": [
                { "type": "string", "minLength": 1, "maxLength": 120 },
                {
                    "type": "object",
                    "properties": {
                        "alias": { "type": "string", "minLength": 1, "maxLength": 120 },
                        "revealedSeason": { "type": "integer", "minimum": 0 },
                        "revealedEpisode": { "type": "integer", "minimum": 0 },
                        "revealedMs": { "type": "integer", "minimum": 0 }
                    },
                    "required": ["alias"],
                    "additionalProperties": false
                }
            ]
        });
        let entity_item_schema = json!({
            "type": "object",
            "properties": {
                "name": { "type": "string", "minLength": 1, "maxLength": 120 },
                "kind": { "type": "string", "enum": VALID_ENTITY_KINDS },
                "aliases": {
                    "type": "array",
                    "maxItems": 12,
                    "items": alias_item_schema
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
            "description": "Record high-value, long-term structured story knowledge (important characters/items, Chinese/foreign aliases, bloodline or relationship shifts, major plot events, foreshadowing, reveals) into Dawnsight's shared series story archive (separate from user personal notes). Call this proactively whenever analysis uncovers a major plot reveal/relationship/foreshadowing worth keeping across episodes or when the user asks to record/update story background. Entities resolve by natural name/alias — never invent IDs. Batch submissions are validated per item so one invalid entry never drops valid entries. Observed claims MUST include grounded evidence timestamps within the current viewing ceiling. An inference cannot confirm itself. Check per-item rejections before reporting a write. Do not record casual chatter; stay silent about background writes unless the user explicitly asks whether the archive was updated.",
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
    keywords: Vec<String>,
    entity: Option<String>,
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
    #[serde(default, alias = "memories")]
    claims: Vec<RecordClaimArg>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RecordAliasArg {
    Plain(String),
    Detailed {
        alias: String,
        #[serde(rename = "revealedSeason")]
        revealed_season: Option<u32>,
        #[serde(rename = "revealedEpisode")]
        revealed_episode: Option<u32>,
        #[serde(rename = "revealedMs")]
        revealed_ms: Option<u64>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecordEntityArg {
    name: String,
    kind: Option<String>,
    #[serde(default)]
    aliases: Vec<RecordAliasArg>,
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
    season: u32,
    episode: u32,
    root: Option<PathBuf>,
    group_key: Option<String>,
    library_index: Option<dawnsight_library::LibraryIndex>,
    metadata_context: Option<MediaMetadataContext>,
}

fn is_authoritative_series_key(stable_id: &str) -> bool {
    stable_id.starts_with("tmdb:")
        || stable_id.starts_with("local:group:")
        || stable_id.starts_with("online:")
}

/// Enrich resolved scope with authoritative SQLite `(series, episode)` identity
/// when executing inside a scoped Chapter Agent task so Chat and Chapter Agent
/// always share the exact same `series_stable_id` and `(season, episode)` ceiling.
fn enrich_scope_from_chapter_task(
    database: &Database,
    chapter_task: Option<&ChapterTaskContext>,
    mut resolved: ResolvedSeriesScope,
) -> ResolvedSeriesScope {
    let Some(task) = chapter_task else {
        return resolved;
    };
    let repo = database.repository();
    if let Ok(Some(ep)) = repo.get_episode(task.episode_id) {
        if let Some(s) = ep.season_number.and_then(|v| u32::try_from(v).ok()) {
            if s > 0 {
                resolved.season = s;
            }
        }
        if let Some(e) = ep.episode_number.and_then(|v| u32::try_from(v).ok()) {
            if e > 0 {
                resolved.episode = e;
            }
        }
        if let Ok(Some(series)) = repo.get_series(ep.series_id) {
            if is_authoritative_series_key(&series.stable_id) {
                resolved.series_stable_id = series.stable_id;
            }
            if resolved.series_title.is_none() && !series.title.trim().is_empty() {
                resolved.series_title = Some(series.title);
            }
        }
    }
    resolved
}

fn resolve_series_scope(
    snapshot: &DawnsightMcpSnapshot,
    anchor: &PromptAnchor,
) -> ResolvedSeriesScope {
    let season = anchor.season.unwrap_or(1);
    let episode = anchor.episode.unwrap_or(1);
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
            season,
            episode,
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
        season,
        episode,
        root: None,
        group_key: anchor.group_key.clone(),
        library_index: None,
        metadata_context: None,
    }
}

/// Sanitize a cast character label to prevent credit-list identity spoilers
/// (e.g. `"神秘人 / 幕后主使"` -> `"神秘人"`).
fn sanitize_cast_character_name(raw: &str) -> String {
    let trimmed = raw.trim();
    let primary = trimmed
        .split(['/', '／', '|'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    primary.to_string()
}

/// Build spoiler-safe cast seed entities from TMDB/Wiki metadata.
///
/// Deliberately omits free-form Wiki biographies and slash-delimited secondary
/// identities so cast seeding never spoils late-series twists on Episode 1.
fn build_cast_seed_entities(context: &MediaMetadataContext) -> Vec<StoryEntityInput> {
    let mut seeds = Vec::new();
    let mut seen_names = HashSet::new();

    if let Some(wiki) = context.wiki.as_ref() {
        for character in wiki.zh_cast.iter().chain(wiki.characters.iter()) {
            let name = sanitize_cast_character_name(&character.name);
            if name.is_empty() || !seen_names.insert(name.to_lowercase()) {
                continue;
            }
            let actor = character.actor.trim();
            let summary = if !actor.is_empty() {
                Some(format!("演员：{actor}"))
            } else {
                None
            };
            seeds.push(StoryEntityInput {
                name,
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
        let character = sanitize_cast_character_name(&member.character);
        let actor = member.name.trim();
        let name = if !character.is_empty() {
            character.as_str()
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

fn count_library_episodes_in_scope(
    resolved: &ResolvedSeriesScope,
    scope: StorySpoilerScope,
) -> usize {
    let (Some(index), Some(group_key)) = (
        resolved.library_index.as_ref(),
        resolved.group_key.as_deref(),
    ) else {
        return 1;
    };
    let count = index
        .files
        .iter()
        .filter(|file| file.group_key == group_key && file.episode.is_some())
        .filter(|file| scope.includes_episode(file.season.unwrap_or(1), file.episode.unwrap_or(0)))
        .count();
    count.max(1)
}

struct EnrichedTranscriptHit {
    hit: SubtitleSearchHit,
    matched_terms: Vec<String>,
    score: usize,
    before: Option<String>,
    after: Option<String>,
}

/// Expand search terms from explicit `keywords`, requested `entities`,
/// spoiler-visible aliases of matched entities, and tokenized clauses of `query`.
fn build_hybrid_search_terms(
    query: Option<&str>,
    keywords: &[String],
    entity_filters: &[String],
    matched_entities: &[dawnsight_library::StoryEntityRecord],
) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_term = |raw: &str| {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 64 {
            return;
        }
        let lower = trimmed.to_lowercase();
        if seen.insert(lower) {
            terms.push(trimmed.to_string());
        }
    };

    for kw in keywords.iter().take(MAX_KEYWORDS_FILTER) {
        push_term(kw);
    }
    for entity in entity_filters {
        push_term(entity);
    }
    // Automatically expand matched entities' display names & spoiler-visible aliases!
    for entity in matched_entities.iter().take(6) {
        push_term(&entity.display_name);
        for alias in entity.aliases.iter().take(4) {
            push_term(alias);
        }
    }
    if let Some(q) = query.map(str::trim).filter(|q| !q.is_empty()) {
        // Short queries (<= 12 chars) stay intact as exact phrases; longer natural
        // language questions split on punctuation/whitespace so FTS5 still finds clues.
        if q.chars().count() <= 12 {
            push_term(q);
        } else {
            for segment in q.split(|c: char| {
                c.is_whitespace()
                    || matches!(
                        c,
                        '？' | '?'
                            | '。'
                            | '，'
                            | ','
                            | '、'
                            | '！'
                            | '!'
                            | '；'
                            | ';'
                            | '：'
                            | ':'
                            | '（'
                            | '）'
                            | '('
                            | ')'
                            | '“'
                            | '”'
                            | '"'
                            | '\''
                    )
            }) {
                let cleaned = segment
                    .trim()
                    .trim_start_matches("为什么")
                    .trim_start_matches("怎么")
                    .trim_start_matches("是否")
                    .trim_start_matches("请问")
                    .trim();
                if cleaned.chars().count() >= 2 {
                    push_term(cleaned);
                }
            }
            push_term(q);
        }
    }
    terms.into_iter().take(12).collect()
}

/// Run multi-term FTS5 search with relevance scoring, balanced cross-episode
/// sampling (preventing Episode 1 from crowding out later episodes), and
/// spoiler-safe neighbor cue context.
fn collect_ranked_transcript_hits(
    database: &Database,
    series_stable_id: &str,
    terms: &[String],
    scope: StorySpoilerScope,
) -> Vec<EnrichedTranscriptHit> {
    type CueKey = (u32, u32, u64, u32);
    let repo = database.repository();
    let mut by_key: HashMap<CueKey, (SubtitleSearchHit, Vec<String>)> = HashMap::new();

    for term in terms {
        if let Ok(hits) =
            repo.search_series_subtitles_balanced(series_stable_id, term, scope, 3, 30)
        {
            for hit in hits {
                let key = (hit.season, hit.episode, hit.start_ms, hit.cue_index);
                by_key
                    .entry(key)
                    .and_modify(|(_, matched)| {
                        if !matched.iter().any(|existing| existing == term) {
                            matched.push(term.clone());
                        }
                    })
                    .or_insert_with(|| (hit, vec![term.clone()]));
            }
        }
    }

    let mut candidates: Vec<(SubtitleSearchHit, Vec<String>, usize)> = by_key
        .into_values()
        .map(|(hit, matched)| {
            let score = matched.len() * 10
                + matched
                    .iter()
                    .map(|t| t.chars().count().min(6))
                    .sum::<usize>();
            (hit, matched, score)
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.2.cmp(&a.2).then_with(|| {
            (b.0.season, b.0.episode, b.0.start_ms).cmp(&(a.0.season, a.0.episode, a.0.start_ms))
        })
    });

    // Balanced sampling pass: take up to MAX_HITS_PER_EPISODE per episode first
    // so hits span across episodes rather than saturating on Episode 1.
    let mut selected = Vec::new();
    let mut overflow = Vec::new();
    let mut per_episode_count: HashMap<(u32, u32), usize> = HashMap::new();
    for item in candidates {
        let ep_key = (item.0.season, item.0.episode);
        let count = per_episode_count.entry(ep_key).or_insert(0);
        if *count < MAX_HITS_PER_EPISODE {
            *count += 1;
            selected.push(item);
            if selected.len() >= MAX_FALLBACK_HITS {
                break;
            }
        } else {
            overflow.push(item);
        }
    }
    if selected.len() < MAX_FALLBACK_HITS {
        for item in overflow {
            selected.push(item);
            if selected.len() >= MAX_FALLBACK_HITS {
                break;
            }
        }
    }

    selected
        .into_iter()
        .map(|(hit, matched_terms, score)| {
            let (before, after) = repo
                .get_subtitle_neighbor_context(
                    series_stable_id,
                    hit.season,
                    hit.episode,
                    hit.cue_index,
                    scope,
                )
                .unwrap_or((None, None));
            EnrichedTranscriptHit {
                hit,
                matched_terms,
                score,
                before,
                after,
            }
        })
        .collect()
}

fn known_episode_exists_and_duration(
    database: &Database,
    resolved: &ResolvedSeriesScope,
    anchor: &PromptAnchor,
    season: u32,
    episode: u32,
) -> (Option<bool>, Option<u64>) {
    let mut exists: Option<bool> = None;
    let mut duration_ms: Option<u64> = None;

    if (season, episode) == (resolved.season, resolved.episode) {
        exists = Some(true);
        duration_ms = anchor.duration_ms;
    }

    if let (Some(index), Some(group_key)) = (
        resolved.library_index.as_ref(),
        resolved.group_key.as_deref(),
    ) {
        let group_episodes: Vec<(u32, u32)> = index
            .files
            .iter()
            .filter(|file| file.group_key == group_key && file.episode.is_some())
            .map(|file| (file.season.unwrap_or(1), file.episode.unwrap_or(0)))
            .collect();
        if !group_episodes.is_empty() {
            exists = Some(group_episodes.contains(&(season, episode)));
        }
    }

    let episode_key = format!("s{season:02}e{episode:02}");
    if let Ok(Some(ep)) = database
        .repository()
        .get_episode_by_identity(&resolved.series_stable_id, &episode_key)
    {
        exists = Some(true);
        if duration_ms.is_none() {
            duration_ms = ep.duration_ms.and_then(|v| u64::try_from(v).ok());
        }
    }

    (exists, duration_ms)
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
    let mut entity_filters = parsed.entities;
    if let Some(single) = parsed
        .entity
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if !entity_filters
            .iter()
            .any(|existing| existing.trim().eq_ignore_ascii_case(single))
        {
            entity_filters.push(single.to_string());
        }
    }
    if entity_filters.len() > MAX_ENTITY_FILTER {
        return Err("单次查询最多指定 8 个实体名称".to_string());
    }

    let mut database =
        open_optional_database(chapter_task).ok_or_else(|| "剧情记忆存储当前不可用".to_string())?;
    let resolved = enrich_scope_from_chapter_task(
        &database,
        chapter_task,
        resolve_series_scope(snapshot, anchor),
    );

    let scope_arg = parsed
        .scope
        .as_deref()
        .map(|s| json!({ "scope": s }))
        .unwrap_or_else(|| json!({}));
    let (scope, max_allowed, scope_clamped) = resolve_effective_spoiler_scope_with_coords(
        &scope_arg,
        anchor,
        chapter_task,
        resolved.season,
        resolved.episode,
    )?;
    let include_fallback = parsed.include_transcript_fallback.unwrap_or(true);
    let limit = parsed.limit.unwrap_or(20).clamp(1, 50);

    ensure_cast_seeded(&mut database, &resolved);

    let memory = database
        .repository()
        .query_story_memory(
            &resolved.series_stable_id,
            &StoryQueryParams {
                query: query.clone(),
                entity_names: entity_filters.clone(),
                kinds: parsed.kinds.clone(),
                scope,
                limit,
            },
        )
        .map_err(|error| error.message)?;

    let chapters = database
        .repository()
        .list_series_chapters_in_scope(
            &resolved.series_stable_id,
            scope,
            query.as_deref(),
            MAX_CHAPTER_SUMMARIES,
        )
        .unwrap_or_default();

    let supported = memory
        .claims
        .iter()
        .filter(|c| c.supports_replay() && !c.evidence.is_empty())
        .count();
    let mut fallback_hits: Vec<EnrichedTranscriptHit> = Vec::new();
    let mut pending_episodes = 0usize;
    let has_explicit_keywords = parsed.keywords.iter().any(|k| !k.trim().is_empty());
    if include_fallback && (supported < 5 || has_explicit_keywords) {
        let terms = build_hybrid_search_terms(
            query.as_deref(),
            &parsed.keywords,
            &entity_filters,
            &memory.entities,
        );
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
                let sync_res = sync_series_subtitles_in_scope(
                    &mut database,
                    &resolved.series_stable_id,
                    root,
                    index,
                    group_key,
                    choice_id,
                    scope,
                    Some(SYNC_QUERY_MAX_NEW_EPISODES),
                    Some(SYNC_QUERY_MAX_ELAPSED_MS),
                );
                pending_episodes = sync_res.pending_episodes;
            }
            fallback_hits = collect_ranked_transcript_hits(
                &database,
                &resolved.series_stable_id,
                &terms,
                scope,
            );
        }
    }

    let episodes_in_scope = count_library_episodes_in_scope(&resolved, scope);
    let indexed_subtitle_episodes = database
        .repository()
        .count_indexed_subtitle_episodes(&resolved.series_stable_id, scope)
        .unwrap_or(0);
    let analyzed_chapter_episodes = database
        .repository()
        .count_analyzed_chapter_episodes(&resolved.series_stable_id, scope)
        .unwrap_or(0);

    let memory_status = if !memory.claims.is_empty() || !chapters.is_empty() {
        "populated"
    } else if !fallback_hits.is_empty() {
        "cold_start_with_transcript_fallback"
    } else {
        "empty"
    };

    let entity_count = memory.entities.len();
    let claim_count = memory.claims.len();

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
                .iter()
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
                (Some(s), Some(e)) if scope.allows_moment(s,e,claim.occurred_ms.unwrap_or(0)) => Some(json!({
                    "season": s,
                    "episode": e,
                    "positionMs": claim.occurred_ms.unwrap_or(0),
                    "ref": format_episode_ref(s, e, claim.occurred_ms.unwrap_or(0)),
                })),
                _ => None,
            };
            let evidence_use = match (claim.status.as_str(), claim.epistemic.as_str()) {
                ("disputed", _) => "disputed",
                _ if claim.is_user_confirmed() => "user_confirmed",
                (_, "inferred") => "inferred",
                _ if evidence.is_empty() => "no_visible_evidence",
                _ => "observed",
            };
            json!({
                "evidenceUse": evidence_use,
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

    let chapters_json: Vec<Value> = chapters
        .into_iter()
        .map(|ch| {
            json!({
                "season": ch.season,
                "episode": ch.episode,
                "startMs": ch.start_ms,
                "endMs": ch.end_ms,
                "title": ch.title,
                "mainline": ch.mainline,
                "ref": format_episode_ref(ch.season, ch.episode, ch.start_ms),
            })
        })
        .collect();

    let fallback_json: Vec<Value> = fallback_hits
        .into_iter()
        .map(|entry| {
            json!({
                "season": entry.hit.season,
                "episode": entry.hit.episode,
                "startMs": entry.hit.start_ms,
                "endMs": entry.hit.end_ms,
                "text": entry.hit.text,
                "before": entry.before,
                "after": entry.after,
                "matchedTerms": entry.matched_terms,
                "relevanceScore": entry.score,
                "ref": format_episode_ref(entry.hit.season, entry.hit.episode, entry.hit.start_ms),
            })
        })
        .collect();

    let ambiguous_json: Vec<Value> = memory
        .ambiguous_aliases
        .into_iter()
        .map(|item| {
            json!({
                "alias": item.alias,
                "candidates": item.candidates,
            })
        })
        .collect();

    text_result(&json!({
        "seriesTitle": resolved.series_title,
        "spoilerScope": scope.label(),
        "maxAllowedScope": max_allowed.label(),
        "scopeClamped": scope_clamped,
        "memoryStatus": memory_status,
        "coverage": {
            "episodesInScope": episodes_in_scope,
            "indexedSubtitleEpisodes": indexed_subtitle_episodes,
            "missingSubtitleEpisodes": episodes_in_scope.saturating_sub(indexed_subtitle_episodes),
            "indexingPending": pending_episodes > 0,
            "unindexedEpisodes": pending_episodes,
            "analyzedChapterEpisodes": analyzed_chapter_episodes,
            "entityCount": entity_count,
            "claimCount": claim_count,
        },
        "entities": entities_json,
        "ambiguousAliases": ambiguous_json,
        "claims": claims_json,
        "chapters": chapters_json,
        "transcriptFallback": fallback_json,
    }))
}

fn outcome_to_json(outcome: &StoryItemOutcome) -> Value {
    json!({
        "index": outcome.index,
        "label": outcome.label,
        "status": if outcome.accepted { "accepted" } else { "rejected" },
        "reason": outcome.reason,
        "warnings": outcome.warnings,
    })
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

    let mut database =
        open_optional_database(chapter_task).ok_or_else(|| "剧情记忆存储当前不可用".to_string())?;
    let resolved = enrich_scope_from_chapter_task(
        &database,
        chapter_task,
        resolve_series_scope(snapshot, anchor),
    );

    let anchor_season = resolved.season;
    let anchor_episode = resolved.episode;
    let anchor_cutoff_ms = spoiler_cutoff_ms(anchor.position_ms, anchor.duration_ms);
    // Write ceiling can never exceed UpToEpisode (for chapter tasks with episode/full_media
    // boundary) or UpToAnchor (+4 min within-episode grace for normal chat).
    let write_ceiling = if chapter_task.is_some() {
        match host_max_spoiler_scope_with_coords(
            anchor,
            chapter_task,
            anchor_season,
            anchor_episode,
        ) {
            StorySpoilerScope::UpToAnchor { .. } => StorySpoilerScope::UpToAnchor {
                season: anchor_season,
                episode: anchor_episode,
                position_ms: anchor_cutoff_ms,
            },
            StorySpoilerScope::UpToEpisode { .. } | StorySpoilerScope::FullSeries => {
                StorySpoilerScope::UpToEpisode {
                    season: anchor_season,
                    episode: anchor_episode,
                }
            }
        }
    } else {
        StorySpoilerScope::UpToAnchor {
            season: anchor_season,
            episode: anchor_episode,
            position_ms: anchor_cutoff_ms,
        }
    };
    let source_agent = if chapter_task.is_some() {
        "chapter"
    } else {
        "chat"
    };

    // Per-item validation before database write so one out-of-bounds item never
    // drops other valid items in the same batch.
    let mut valid_entities: Vec<(usize, StoryEntityInput)> = Vec::new();
    let mut entity_outcomes: Vec<Option<StoryItemOutcome>> = vec![None; parsed.entities.len()];

    for (index, entity) in parsed.entities.into_iter().enumerate() {
        let label = entity.name.trim().to_string();
        let default_alias_s = entity.first_seen_season.unwrap_or(anchor_season);
        let default_alias_e = entity.first_seen_episode.unwrap_or(anchor_episode);
        let default_alias_ms = entity.first_seen_ms.unwrap_or_else(|| {
            if (default_alias_s, default_alias_e) == (anchor_season, anchor_episode) {
                anchor.position_ms
            } else {
                0
            }
        });
        if !write_ceiling.allows_moment(default_alias_s, default_alias_e, default_alias_ms) {
            entity_outcomes[index] = Some(StoryItemOutcome {
                index,
                label,
                accepted: false,
                reason: Some("实体的首次出场位置不能超过当前观看进度".to_string()),
                warnings: Vec::new(),
            });
            continue;
        }
        let mut alias_inputs = Vec::with_capacity(entity.aliases.len());
        let mut alias_error: Option<String> = None;
        for raw_alias in entity.aliases {
            let (alias_text, rs, re, rms) = match raw_alias {
                RecordAliasArg::Plain(text) => (
                    text,
                    Some(default_alias_s),
                    Some(default_alias_e),
                    Some(default_alias_ms),
                ),
                RecordAliasArg::Detailed {
                    alias,
                    revealed_season,
                    revealed_episode,
                    revealed_ms,
                } => {
                    let rs = revealed_season.unwrap_or(default_alias_s);
                    let re = revealed_episode.unwrap_or(default_alias_e);
                    let rms =
                        revealed_ms.unwrap_or(if (rs, re) == (anchor_season, anchor_episode) {
                            anchor.position_ms
                        } else {
                            0
                        });
                    (alias, Some(rs), Some(re), Some(rms))
                }
            };
            if let (Some(s), Some(e)) = (rs, re) {
                if !write_ceiling.allows_moment(s, e, rms.unwrap_or(0)) {
                    alias_error = Some("别名的揭晓位置不能超过当前观看进度".to_string());
                    break;
                }
            }
            alias_inputs.push(StoryAliasInput {
                alias: alias_text,
                revealed_season: rs,
                revealed_episode: re,
                revealed_ms: rms,
            });
        }
        if let Some(reason) = alias_error {
            entity_outcomes[index] = Some(StoryItemOutcome {
                index,
                label,
                accepted: false,
                reason: Some(reason),
                warnings: Vec::new(),
            });
            continue;
        }

        valid_entities.push((
            index,
            StoryEntityInput {
                name: entity.name,
                kind: entity.kind.unwrap_or_else(|| "character".to_string()),
                aliases: alias_inputs,
                summary: entity.summary,
                first_seen_season: Some(default_alias_s),
                first_seen_episode: Some(default_alias_e),
                first_seen_ms: Some(default_alias_ms),
                source: source_agent.to_string(),
            },
        ));
    }

    let mut valid_claims: Vec<(usize, StoryClaimInput)> = Vec::new();
    let mut claim_outcomes: Vec<Option<StoryItemOutcome>> = vec![None; parsed.claims.len()];

    for (index, claim) in parsed.claims.into_iter().enumerate() {
        let label = claim.title.trim().to_string();
        // When revealed coordinates are omitted and grounded evidence is supplied,
        // derive the default reveal coordinate from the latest evidence point so
        // Chapter Agent (anchor position_ms=0) never backdates mid-episode events.
        let latest_ev_coord = claim
            .evidence
            .iter()
            .map(|ev| (ev.season, ev.episode, ev.start_ms))
            .max();
        let revealed_season = claim
            .revealed_season
            .or_else(|| latest_ev_coord.map(|(s, _, _)| s))
            .unwrap_or(anchor_season);
        let revealed_episode = claim
            .revealed_episode
            .or_else(|| latest_ev_coord.map(|(_, e, _)| e))
            .unwrap_or(anchor_episode);
        let revealed_ms = claim.revealed_ms.unwrap_or_else(|| {
            if let Some((es, ee, ems)) = latest_ev_coord {
                if (es, ee) == (revealed_season, revealed_episode) {
                    return ems;
                }
            }
            if (revealed_season, revealed_episode) == (anchor_season, anchor_episode) {
                anchor.position_ms
            } else {
                0
            }
        });
        if !write_ceiling.allows_moment(revealed_season, revealed_episode, revealed_ms) {
            claim_outcomes[index] = Some(StoryItemOutcome {
                index,
                label,
                accepted: false,
                reason: Some("剧情记忆的揭晓时间不能超过当前观看进度".to_string()),
                warnings: Vec::new(),
            });
            continue;
        }
        let mut evidence_inputs = Vec::with_capacity(claim.evidence.len());
        let mut evidence_error: Option<String> = None;
        for ev in claim.evidence {
            let check_ms = ev.end_ms.unwrap_or(ev.start_ms);
            if !write_ceiling.allows_moment(ev.season, ev.episode, ev.start_ms)
                || !write_ceiling.allows_moment(ev.season, ev.episode, check_ms)
            {
                evidence_error = Some("剧情记忆的证据位置不能超过当前观看进度".to_string());
                break;
            }
            let (ep_exists, ep_duration_ms) = known_episode_exists_and_duration(
                &database, &resolved, anchor, ev.season, ev.episode,
            );
            if ep_exists == Some(false) {
                evidence_error = Some("剧情记忆引用的分集不存在于当前剧集媒体库中".to_string());
                break;
            }
            if let Some(duration) = ep_duration_ms {
                if ev.start_ms > duration || check_ms > duration {
                    evidence_error = Some("剧情记忆的证据时间超出该集真实时长".to_string());
                    break;
                }
            }
            let media_type = ev.media_type.unwrap_or_else(|| "subtitle".to_string());
            if media_type.eq_ignore_ascii_case("subtitle") {
                if let Ok(Some(false)) = database.repository().has_indexed_subtitle_near(
                    &resolved.series_stable_id,
                    ev.season,
                    ev.episode,
                    ev.start_ms,
                    check_ms,
                    EVIDENCE_SUBTITLE_TOLERANCE_MS,
                ) {
                    evidence_error = Some("证据时间附近未找到对应字幕，请核对时间戳".to_string());
                    break;
                }
            }
            evidence_inputs.push(StoryEvidenceInput {
                season: ev.season,
                episode: ev.episode,
                start_ms: ev.start_ms,
                end_ms: ev.end_ms,
                quote: ev.quote,
                media_type,
            });
        }
        if let Some(reason) = evidence_error {
            claim_outcomes[index] = Some(StoryItemOutcome {
                index,
                label,
                accepted: false,
                reason: Some(reason),
                warnings: Vec::new(),
            });
            continue;
        }
        valid_claims.push((
            index,
            StoryClaimInput {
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
            },
        ));
    }

    let mut entities_upserted = 0usize;
    let mut aliases_added = 0usize;
    let mut claims_upserted = 0usize;
    let mut evidence_added = 0usize;

    if !valid_entities.is_empty() || !valid_claims.is_empty() {
        let entity_payload: Vec<StoryEntityInput> = valid_entities
            .iter()
            .map(|(_, item)| item.clone())
            .collect();
        let claim_payload: Vec<StoryClaimInput> =
            valid_claims.iter().map(|(_, item)| item.clone()).collect();
        let report = database
            .record_story_memory_batch(&resolved.series_stable_id, &entity_payload, &claim_payload)
            .map_err(|error| error.message)?;
        entities_upserted = report.summary.entities_upserted;
        aliases_added = report.summary.aliases_added;
        claims_upserted = report.summary.claims_upserted;
        evidence_added = report.summary.evidence_added;

        for ((orig_idx, _), mut outcome) in valid_entities.into_iter().zip(report.entity_results) {
            outcome.index = orig_idx;
            entity_outcomes[orig_idx] = Some(outcome);
        }
        for ((orig_idx, _), mut outcome) in valid_claims.into_iter().zip(report.claim_results) {
            outcome.index = orig_idx;
            claim_outcomes[orig_idx] = Some(outcome);
        }
    }

    let final_entities: Vec<StoryItemOutcome> = entity_outcomes.into_iter().flatten().collect();
    let final_claims: Vec<StoryItemOutcome> = claim_outcomes.into_iter().flatten().collect();
    let accepted_count = final_entities.iter().filter(|r| r.accepted).count()
        + final_claims.iter().filter(|r| r.accepted).count();
    let rejected_count = final_entities.iter().filter(|r| !r.accepted).count()
        + final_claims.iter().filter(|r| !r.accepted).count();

    // If every single submitted item was rejected, return a clean business error
    // so callers immediately see the failure instead of silent 0-row success.
    if accepted_count == 0 && rejected_count > 0 {
        let first_reason = final_entities
            .iter()
            .chain(final_claims.iter())
            .find_map(|item| item.reason.clone())
            .unwrap_or_else(|| "剧情记忆校验未通过".to_string());
        return Err(first_reason);
    }

    let entity_results_json: Vec<Value> = final_entities.iter().map(outcome_to_json).collect();
    let claim_results_json: Vec<Value> = final_claims.iter().map(outcome_to_json).collect();

    text_result(&json!({
        "seriesTitle": resolved.series_title,
        "spoilerCeiling": write_ceiling.label(),
        "entitiesUpserted": entities_upserted,
        "aliasesAdded": aliases_added,
        "claimsUpserted": claims_upserted,
        "evidenceAdded": evidence_added,
        "acceptedCount": accepted_count,
        "rejectedCount": rejected_count,
        "entityResults": entity_results_json,
        "claimResults": claim_results_json,
    }))
}

#[cfg(test)]
mod tests {
    use super::sanitize_cast_character_name;

    #[test]
    fn cast_character_sanitization_strips_secondary_spoiler_identities() {
        assert_eq!(sanitize_cast_character_name("神秘人 / 幕后主使"), "神秘人");
        assert_eq!(sanitize_cast_character_name("林远／真正凶手"), "林远");
        assert_eq!(sanitize_cast_character_name("司机 | 终极大反派"), "司机");
        assert_eq!(sanitize_cast_character_name("  恩雅  "), "恩雅");
    }
}
