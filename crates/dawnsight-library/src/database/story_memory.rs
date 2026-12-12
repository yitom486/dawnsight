//! Structured, spoiler-bounded story memory stored in Dawnsight's shared SQLite database.
//!
//! Anti-rot invariants enforced here (never left to model prompts):
//! - Models never supply database IDs; entities resolve via normalized names and aliases.
//! - Every claim has an explicit `revealed_*` spoiler coordinate and `epistemic` tag.
//! - `observed` claims require at least one valid grounded evidence item.
//! - Queries enforce [`StorySpoilerScope`] in SQL; future disclosures never leak by default.
//! - AI story memory stays strictly separate from user-confirmed personal notes.

use std::collections::{HashMap, HashSet};

use rusqlite::{params, OptionalExtension};

use super::subtitle_index::StorySpoilerScope;
use super::{
    map_read_error, map_write_error, normalize_optional_text, now_ms, require_text, Database,
    DatabaseError, DatabaseResult, Repository,
};

pub const VALID_ENTITY_KINDS: &[&str] = &["character", "org", "place", "item", "concept"];
pub const VALID_CLAIM_KINDS: &[&str] = &["event", "relation", "fact", "foreshadow", "reveal"];
pub const VALID_EPISTEMICS: &[&str] = &["observed", "inferred"];
pub const VALID_CLAIM_STATUSES: &[&str] = &["active", "resolved", "superseded"];
pub const VALID_EVIDENCE_MEDIA_TYPES: &[&str] =
    &["subtitle", "frame", "audio", "video", "metadata"];

const MAX_NAME_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 200;
const MAX_SUMMARY_CHARS: usize = 2_000;
const MAX_PREDICATE_CHARS: usize = 120;
const MAX_QUOTE_CHARS: usize = 500;
const MAX_ALIASES_PER_ENTITY: usize = 12;
const MAX_EVIDENCE_PER_CLAIM: usize = 8;

/// Input for upserting one story entity by natural name + optional aliases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryEntityInput {
    pub name: String,
    pub kind: String,
    pub aliases: Vec<String>,
    pub summary: Option<String>,
    pub first_seen_season: Option<u32>,
    pub first_seen_episode: Option<u32>,
    pub first_seen_ms: Option<u64>,
    pub source: String,
}

/// One grounded evidence anchor attached to a story claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryEvidenceInput {
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub quote: Option<String>,
    pub media_type: String,
}

/// Input for upserting one structured story claim with evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryClaimInput {
    pub kind: String,
    pub epistemic: String,
    pub status: String,
    pub subject_name: Option<String>,
    pub object_name: Option<String>,
    pub predicate: Option<String>,
    pub title: String,
    pub summary: String,
    pub revealed_season: u32,
    pub revealed_episode: u32,
    pub revealed_ms: u64,
    pub occurred_season: Option<u32>,
    pub occurred_episode: Option<u32>,
    pub occurred_ms: Option<u64>,
    pub confidence: f64,
    pub source_agent: String,
    pub evidence: Vec<StoryEvidenceInput>,
}

/// Summary returned after an atomic batch write to story memory.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryMemoryWriteSummary {
    pub entities_upserted: usize,
    pub aliases_added: usize,
    pub claims_upserted: usize,
    pub evidence_added: usize,
}

/// Filter parameters for querying structured story memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryQueryParams {
    pub query: Option<String>,
    pub entity_names: Vec<String>,
    pub kinds: Vec<String>,
    pub scope: StorySpoilerScope,
    pub limit: usize,
}

/// Stored entity with its resolved aliases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryEntityRecord {
    pub id: i64,
    pub kind: String,
    pub display_name: String,
    pub aliases: Vec<String>,
    pub summary: Option<String>,
    pub first_seen_season: Option<u32>,
    pub first_seen_episode: Option<u32>,
    pub first_seen_ms: Option<u64>,
    pub source: String,
}

/// Stored evidence item linked to a claim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryEvidenceRecord {
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub quote: Option<String>,
    pub media_type: String,
}

/// Stored claim with resolved entity display names and spoiler-filtered evidence.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryClaimRecord {
    pub id: i64,
    pub kind: String,
    pub epistemic: String,
    pub status: String,
    pub subject_name: Option<String>,
    pub object_name: Option<String>,
    pub predicate: Option<String>,
    pub title: String,
    pub summary: String,
    pub revealed_season: u32,
    pub revealed_episode: u32,
    pub revealed_ms: u64,
    pub occurred_season: Option<u32>,
    pub occurred_episode: Option<u32>,
    pub occurred_ms: Option<u64>,
    pub confidence: f64,
    pub source_agent: String,
    pub evidence: Vec<StoryEvidenceRecord>,
}

/// Result of querying structured story memory for a series.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryQueryResult {
    pub entities: Vec<StoryEntityRecord>,
    pub claims: Vec<StoryClaimRecord>,
}

/// Normalize an entity name or alias into a deterministic collision-free lookup key.
pub fn normalize_story_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn validate_chars_bound(
    value: &str,
    max_chars: usize,
    empty_msg: &'static str,
    long_msg: &'static str,
) -> DatabaseResult<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(DatabaseError::invalid_input(empty_msg));
    }
    if trimmed.chars().count() > max_chars {
        return Err(DatabaseError::invalid_input(long_msg));
    }
    Ok(trimmed.to_string())
}

fn validate_optional_bound(
    value: Option<&str>,
    max_chars: usize,
    long_msg: &'static str,
) -> DatabaseResult<Option<String>> {
    let Some(trimmed) = normalize_optional_text(value) else {
        return Ok(None);
    };
    if trimmed.chars().count() > max_chars {
        return Err(DatabaseError::invalid_input(long_msg));
    }
    Ok(Some(trimmed))
}

fn scope_bounds(scope: StorySpoilerScope) -> (i64, i64, i64, i64) {
    match scope {
        StorySpoilerScope::UpToAnchor {
            season,
            episode,
            position_ms,
        } => (
            0,
            i64::from(season),
            i64::from(episode),
            i64::try_from(position_ms).unwrap_or(i64::MAX),
        ),
        StorySpoilerScope::UpToEpisode { season, episode } => {
            (1, i64::from(season), i64::from(episode), i64::MAX)
        }
        StorySpoilerScope::FullSeries => (2, i64::MAX, i64::MAX, i64::MAX),
    }
}

const CLAIM_SPOILER_WHERE_SQL: &str = "(
    ?2 = 2
    OR (?2 = 1 AND (c.revealed_season < ?3 OR (c.revealed_season = ?3 AND c.revealed_episode <= ?4)))
    OR (?2 = 0 AND (
        c.revealed_season < ?3
        OR (c.revealed_season = ?3 AND c.revealed_episode < ?4)
        OR (c.revealed_season = ?3 AND c.revealed_episode = ?4 AND c.revealed_ms <= ?5)
    ))
)";

const ENTITY_SPOILER_WHERE_SQL: &str = "(
    e.first_seen_season IS NULL
    OR e.first_seen_episode IS NULL
    OR ?2 = 2
    OR (?2 = 1 AND (e.first_seen_season < ?3 OR (e.first_seen_season = ?3 AND e.first_seen_episode <= ?4)))
    OR (?2 = 0 AND (
        e.first_seen_season < ?3
        OR (e.first_seen_season = ?3 AND e.first_seen_episode < ?4)
        OR (e.first_seen_season = ?3 AND e.first_seen_episode = ?4 AND COALESCE(e.first_seen_ms, 0) <= ?5)
    ))
)";

fn earlier_first_seen(
    existing: (Option<i64>, Option<i64>, Option<i64>),
    incoming: (Option<i64>, Option<i64>, Option<i64>),
) -> (Option<i64>, Option<i64>, Option<i64>) {
    match (existing, incoming) {
        ((Some(es), Some(ee), ems), (Some(is), Some(ie), ims)) => {
            if (is, ie, ims.unwrap_or(0)) < (es, ee, ems.unwrap_or(0)) {
                (Some(is), Some(ie), ims)
            } else {
                (Some(es), Some(ee), ems)
            }
        }
        ((Some(_), Some(_), _), _) => existing,
        (_, (Some(_), Some(_), _)) => incoming,
        _ => existing,
    }
}

impl Database {
    /// Atomically persist a batch of entities and claims for one series.
    pub fn record_story_memory(
        &mut self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
        claims: &[StoryClaimInput],
    ) -> DatabaseResult<StoryMemoryWriteSummary> {
        self.transaction(|repo| repo.record_story_memory(series_stable_id, entities, claims))
    }

    /// Idempotently seed cast/character entities from TMDB/Wiki metadata.
    pub fn seed_story_entities(
        &mut self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
    ) -> DatabaseResult<usize> {
        if entities.is_empty() {
            return Ok(0);
        }
        self.transaction(|repo| repo.seed_story_entities(series_stable_id, entities))
    }
}

impl Repository<'_> {
    /// Whether this series already has metadata-seeded entities stored.
    pub fn has_seeded_story_entities(&self, series_stable_id: &str) -> DatabaseResult<bool> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM story_entities
                    WHERE series_stable_id = ?1 AND source = 'metadata_cast'
                )",
                params![series_stable_id],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("check seeded story entities", error))
    }

    /// Idempotently seed character entities without overwriting agent-enriched summaries.
    pub fn seed_story_entities(
        &self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
    ) -> DatabaseResult<usize> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let mut count = 0;
        for entity in entities {
            let (id, _) = self.upsert_story_entity(series_stable_id, entity, true)?;
            if id > 0 {
                count += 1;
            }
        }
        Ok(count)
    }

    /// Validate and atomically upsert entities, aliases, claims, and evidence.
    pub fn record_story_memory(
        &self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
        claims: &[StoryClaimInput],
    ) -> DatabaseResult<StoryMemoryWriteSummary> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        if entities.is_empty() && claims.is_empty() {
            return Err(DatabaseError::invalid_input(
                "请至少提供一条实体或剧情记忆内容",
            ));
        }
        let mut summary = StoryMemoryWriteSummary::default();
        for entity in entities {
            let (_, aliases_added) = self.upsert_story_entity(series_stable_id, entity, false)?;
            summary.entities_upserted += 1;
            summary.aliases_added += aliases_added;
        }
        for claim in claims {
            let evidence_added = self.upsert_story_claim(series_stable_id, claim)?;
            summary.claims_upserted += 1;
            summary.evidence_added += evidence_added;
        }
        Ok(summary)
    }

    fn resolve_entity_id_by_name(
        &self,
        series_stable_id: &str,
        key: &str,
    ) -> DatabaseResult<Option<i64>> {
        if let Some(id) = self
            .connection
            .query_row(
                "SELECT id FROM story_entities WHERE series_stable_id = ?1 AND canonical_key = ?2",
                params![series_stable_id, key],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("lookup story entity by canonical key", error))?
        {
            return Ok(Some(id));
        }
        self.connection
            .query_row(
                "SELECT entity_id FROM story_entity_aliases
                 WHERE series_stable_id = ?1 AND alias_key = ?2",
                params![series_stable_id, key],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("lookup story entity by alias", error))
    }

    fn upsert_story_entity(
        &self,
        series_stable_id: &str,
        input: &StoryEntityInput,
        preserve_existing_summary: bool,
    ) -> DatabaseResult<(i64, usize)> {
        let display_name = validate_chars_bound(
            &input.name,
            MAX_NAME_CHARS,
            "实体名称不能为空",
            "实体名称过长，无法保存",
        )?;
        let kind = input.kind.trim().to_ascii_lowercase();
        if !VALID_ENTITY_KINDS.contains(&kind.as_str()) {
            return Err(DatabaseError::invalid_input(
                "实体类型仅支持 character、org、place、item 或 concept",
            ));
        }
        let source =
            validate_chars_bound(&input.source, 64, "实体来源不能为空", "实体来源标识过长")?;
        let summary = validate_optional_bound(
            input.summary.as_deref(),
            MAX_SUMMARY_CHARS,
            "实体简介过长，无法保存",
        )?;

        let canonical_key = normalize_story_key(&display_name);
        let mut entity_id = self.resolve_entity_id_by_name(series_stable_id, &canonical_key)?;
        if entity_id.is_none() {
            for alias in input.aliases.iter().take(MAX_ALIASES_PER_ENTITY) {
                let alias_key = normalize_story_key(alias);
                if !alias_key.is_empty() {
                    if let Some(found) =
                        self.resolve_entity_id_by_name(series_stable_id, &alias_key)?
                    {
                        entity_id = Some(found);
                        break;
                    }
                }
            }
        }

        let ts = now_ms();
        let fs_season = input.first_seen_season.map(i64::from);
        let fs_episode = input.first_seen_episode.map(i64::from);
        let fs_ms = input
            .first_seen_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));

        let entity_id = if let Some(existing_id) = entity_id {
            let existing_first_seen: (Option<i64>, Option<i64>, Option<i64>) = self
                .connection
                .query_row(
                    "SELECT first_seen_season, first_seen_episode, first_seen_ms
                     FROM story_entities WHERE id = ?1",
                    params![existing_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .map_err(|error| map_read_error("read existing entity first_seen", error))?;
            let (merged_s, merged_e, merged_ms) =
                earlier_first_seen(existing_first_seen, (fs_season, fs_episode, fs_ms));
            if preserve_existing_summary {
                self.connection
                    .execute(
                        "UPDATE story_entities
                         SET summary = COALESCE(summary, ?1),
                             first_seen_season = ?2,
                             first_seen_episode = ?3,
                             first_seen_ms = ?4,
                             updated_at_ms = ?5
                         WHERE id = ?6",
                        params![summary, merged_s, merged_e, merged_ms, ts, existing_id],
                    )
                    .map_err(|error| map_write_error("merge seeded story entity", error))?;
            } else {
                self.connection
                    .execute(
                        "UPDATE story_entities
                         SET summary = COALESCE(?1, summary),
                             first_seen_season = ?2,
                             first_seen_episode = ?3,
                             first_seen_ms = ?4,
                             updated_at_ms = ?5
                         WHERE id = ?6",
                        params![summary, merged_s, merged_e, merged_ms, ts, existing_id],
                    )
                    .map_err(|error| map_write_error("update story entity", error))?;
            }
            // If matched via an alias, register the new display_name as an alias too.
            let _ = self.insert_alias_if_new(
                series_stable_id,
                existing_id,
                &display_name,
                &canonical_key,
                &source,
                ts,
            )?;
            existing_id
        } else {
            self.connection
                .execute(
                    "INSERT INTO story_entities(
                        series_stable_id, kind, canonical_key, display_name, summary,
                        first_seen_season, first_seen_episode, first_seen_ms,
                        source, created_at_ms, updated_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![
                        series_stable_id,
                        kind,
                        canonical_key,
                        display_name,
                        summary,
                        fs_season,
                        fs_episode,
                        fs_ms,
                        source,
                        ts,
                    ],
                )
                .map_err(|error| map_write_error("insert story entity", error))?;
            self.connection.last_insert_rowid()
        };

        let mut aliases_added = 0;
        for raw_alias in input.aliases.iter().take(MAX_ALIASES_PER_ENTITY) {
            let trimmed = raw_alias.trim();
            if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS {
                continue;
            }
            let alias_key = normalize_story_key(trimmed);
            if alias_key.is_empty() || alias_key == canonical_key {
                continue;
            }
            if self.insert_alias_if_new(
                series_stable_id,
                entity_id,
                trimmed,
                &alias_key,
                &source,
                ts,
            )? {
                aliases_added += 1;
            }
        }
        Ok((entity_id, aliases_added))
    }

    fn insert_alias_if_new(
        &self,
        series_stable_id: &str,
        entity_id: i64,
        alias: &str,
        alias_key: &str,
        source: &str,
        ts: i64,
    ) -> DatabaseResult<bool> {
        // Avoid adding an alias that equals the entity's own canonical_key
        let existing_canonical: Option<String> = self
            .connection
            .query_row(
                "SELECT canonical_key FROM story_entities WHERE id = ?1",
                params![entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("read entity canonical key", error))?;
        if existing_canonical.as_deref() == Some(alias_key) {
            return Ok(false);
        }
        let changed = self
            .connection
            .execute(
                "INSERT OR IGNORE INTO story_entity_aliases(
                    series_stable_id, entity_id, alias, alias_key, source, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![series_stable_id, entity_id, alias, alias_key, source, ts],
            )
            .map_err(|error| map_write_error("insert story entity alias", error))?;
        Ok(changed == 1)
    }

    fn resolve_or_auto_create_entity(
        &self,
        series_stable_id: &str,
        name: Option<&str>,
        revealed_season: u32,
        revealed_episode: u32,
        revealed_ms: u64,
        source_agent: &str,
    ) -> DatabaseResult<Option<(i64, String)>> {
        let Some(trimmed) = normalize_optional_text(name) else {
            return Ok(None);
        };
        if trimmed.chars().count() > MAX_NAME_CHARS {
            return Err(DatabaseError::invalid_input("关联实体名称过长，无法保存"));
        }
        let key = normalize_story_key(&trimmed);
        if let Some(existing_id) = self.resolve_entity_id_by_name(series_stable_id, &key)? {
            let canonical_key: String = self
                .connection
                .query_row(
                    "SELECT canonical_key FROM story_entities WHERE id = ?1",
                    params![existing_id],
                    |row| row.get(0),
                )
                .map_err(|error| map_read_error("read resolved entity key", error))?;
            return Ok(Some((existing_id, canonical_key)));
        }
        let (id, _) = self.upsert_story_entity(
            series_stable_id,
            &StoryEntityInput {
                name: trimmed,
                kind: "character".to_string(),
                aliases: Vec::new(),
                summary: None,
                first_seen_season: Some(revealed_season),
                first_seen_episode: Some(revealed_episode),
                first_seen_ms: Some(revealed_ms),
                source: source_agent.to_string(),
            },
            false,
        )?;
        Ok(Some((id, key)))
    }

    fn upsert_story_claim(
        &self,
        series_stable_id: &str,
        input: &StoryClaimInput,
    ) -> DatabaseResult<usize> {
        let kind = input.kind.trim().to_ascii_lowercase();
        if !VALID_CLAIM_KINDS.contains(&kind.as_str()) {
            return Err(DatabaseError::invalid_input(
                "剧情记忆类型仅支持 event、relation、fact、foreshadow 或 reveal",
            ));
        }
        let epistemic = input.epistemic.trim().to_ascii_lowercase();
        if !VALID_EPISTEMICS.contains(&epistemic.as_str()) {
            return Err(DatabaseError::invalid_input(
                "知识确定性仅支持 observed 或 inferred",
            ));
        }
        let status = input.status.trim().to_ascii_lowercase();
        if !VALID_CLAIM_STATUSES.contains(&status.as_str()) {
            return Err(DatabaseError::invalid_input(
                "剧情记忆状态仅支持 active、resolved 或 superseded",
            ));
        }
        let title = validate_chars_bound(
            &input.title,
            MAX_TITLE_CHARS,
            "剧情记忆标题不能为空",
            "剧情记忆标题过长，无法保存",
        )?;
        let summary = validate_chars_bound(
            &input.summary,
            MAX_SUMMARY_CHARS,
            "剧情记忆摘要不能为空",
            "剧情记忆摘要过长，无法保存",
        )?;
        let predicate = validate_optional_bound(
            input.predicate.as_deref(),
            MAX_PREDICATE_CHARS,
            "关系谓词过长，无法保存",
        )?;
        let source_agent =
            validate_chars_bound(&input.source_agent, 64, "来源标识不能为空", "来源标识过长")?;
        if !input.confidence.is_finite() || !(0.0..=1.0).contains(&input.confidence) {
            return Err(DatabaseError::invalid_input("置信度必须在 0 到 1 之间"));
        }
        if epistemic == "observed" && input.evidence.is_empty() {
            return Err(DatabaseError::invalid_input(
                "observed 类型的剧情记忆必须附带至少一条可验证证据",
            ));
        }
        if input.evidence.len() > MAX_EVIDENCE_PER_CLAIM {
            return Err(DatabaseError::invalid_input("单条剧情记忆附带证据过多"));
        }
        for ev in &input.evidence {
            let media_type = ev.media_type.trim().to_ascii_lowercase();
            if !VALID_EVIDENCE_MEDIA_TYPES.contains(&media_type.as_str()) {
                return Err(DatabaseError::invalid_input(
                    "证据类型仅支持 subtitle、frame、audio、video 或 metadata",
                ));
            }
            if let Some(end_ms) = ev.end_ms {
                if end_ms < ev.start_ms {
                    return Err(DatabaseError::invalid_input("证据结束时间不能早于开始时间"));
                }
            }
            let _ = validate_optional_bound(
                ev.quote.as_deref(),
                MAX_QUOTE_CHARS,
                "证据引用文本过长，无法保存",
            )?;
        }

        let subject = self.resolve_or_auto_create_entity(
            series_stable_id,
            input.subject_name.as_deref(),
            input.revealed_season,
            input.revealed_episode,
            input.revealed_ms,
            &source_agent,
        )?;
        let object = self.resolve_or_auto_create_entity(
            series_stable_id,
            input.object_name.as_deref(),
            input.revealed_season,
            input.revealed_episode,
            input.revealed_ms,
            &source_agent,
        )?;

        let subject_id = subject.as_ref().map(|(id, _)| *id);
        let object_id = object.as_ref().map(|(id, _)| *id);
        let subj_key = subject.as_ref().map(|(_, k)| k.as_str()).unwrap_or("_");
        let obj_key = object.as_ref().map(|(_, k)| k.as_str()).unwrap_or("_");
        let pred_key = predicate
            .as_deref()
            .map(normalize_story_key)
            .unwrap_or_else(|| "_".to_string());
        let title_key = normalize_story_key(&title);

        // Include revealed (season, episode) in the dedupe key so later-episode
        // developments create distinct milestone rows instead of retroactively
        // overwriting earlier-episode disclosures with spoilers.
        let dedupe_key = format!(
            "{kind}:{subj_key}:{obj_key}:{pred_key}:{title_key}:s{}e{}",
            input.revealed_season, input.revealed_episode
        );

        let ts = now_ms();
        let revealed_ms_i64 = i64::try_from(input.revealed_ms).unwrap_or(i64::MAX);
        let occurred_ms_i64 = input
            .occurred_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));

        self.connection
            .execute(
                "INSERT INTO story_claims(
                    series_stable_id, kind, epistemic, status,
                    subject_entity_id, object_entity_id, predicate,
                    title, summary, dedupe_key,
                    revealed_season, revealed_episode, revealed_ms,
                    occurred_season, occurred_episode, occurred_ms,
                    confidence, source_agent, created_at_ms, updated_at_ms
                 ) VALUES (
                    ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10,
                    ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?19
                 )
                 ON CONFLICT(series_stable_id, dedupe_key) DO UPDATE SET
                    epistemic = CASE
                        WHEN story_claims.epistemic = 'observed' OR excluded.epistemic = 'observed'
                            THEN 'observed'
                        ELSE excluded.epistemic
                    END,
                    status = excluded.status,
                    summary = excluded.summary,
                    revealed_ms = MIN(story_claims.revealed_ms, excluded.revealed_ms),
                    occurred_season = COALESCE(excluded.occurred_season, story_claims.occurred_season),
                    occurred_episode = COALESCE(excluded.occurred_episode, story_claims.occurred_episode),
                    occurred_ms = COALESCE(excluded.occurred_ms, story_claims.occurred_ms),
                    confidence = MAX(story_claims.confidence, excluded.confidence),
                    source_agent = excluded.source_agent,
                    updated_at_ms = excluded.updated_at_ms",
                params![
                    series_stable_id,
                    kind,
                    epistemic,
                    status,
                    subject_id,
                    object_id,
                    predicate,
                    title,
                    summary,
                    dedupe_key,
                    i64::from(input.revealed_season),
                    i64::from(input.revealed_episode),
                    revealed_ms_i64,
                    input.occurred_season.map(i64::from),
                    input.occurred_episode.map(i64::from),
                    occurred_ms_i64,
                    input.confidence,
                    source_agent,
                    ts,
                ],
            )
            .map_err(|error| map_write_error("upsert story claim", error))?;

        let claim_id: i64 = self
            .connection
            .query_row(
                "SELECT id FROM story_claims WHERE series_stable_id = ?1 AND dedupe_key = ?2",
                params![series_stable_id, dedupe_key],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("read upserted story claim id", error))?;

        let mut evidence_added = 0;
        for ev in &input.evidence {
            let media_type = ev.media_type.trim().to_ascii_lowercase();
            let quote = validate_optional_bound(
                ev.quote.as_deref(),
                MAX_QUOTE_CHARS,
                "证据引用文本过长，无法保存",
            )?;
            let start_ms = i64::try_from(ev.start_ms).unwrap_or(i64::MAX);
            let end_ms = ev.end_ms.map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));
            let exists: bool = self
                .connection
                .query_row(
                    "SELECT EXISTS(
                        SELECT 1 FROM story_evidence
                        WHERE claim_id = ?1 AND season_number = ?2 AND episode_number = ?3
                          AND start_ms = ?4 AND media_type = ?5
                    )",
                    params![
                        claim_id,
                        i64::from(ev.season),
                        i64::from(ev.episode),
                        start_ms,
                        media_type,
                    ],
                    |row| row.get(0),
                )
                .map_err(|error| map_read_error("check duplicate story evidence", error))?;
            if !exists {
                self.connection
                    .execute(
                        "INSERT INTO story_evidence(
                            claim_id, season_number, episode_number, start_ms, end_ms,
                            quote, media_type, created_at_ms
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![
                            claim_id,
                            i64::from(ev.season),
                            i64::from(ev.episode),
                            start_ms,
                            end_ms,
                            quote,
                            media_type,
                            ts,
                        ],
                    )
                    .map_err(|error| map_write_error("insert story evidence", error))?;
                evidence_added += 1;
            }
        }
        Ok(evidence_added)
    }

    /// Query structured story memory for one series with hard SQL spoiler filtering.
    pub fn query_story_memory(
        &self,
        series_stable_id: &str,
        params_in: &StoryQueryParams,
    ) -> DatabaseResult<StoryQueryResult> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(params_in.scope);
        let limit = params_in.limit.clamp(1, 50);

        // 1. Load all spoiler-visible entities for this series + their aliases.
        let entity_sql = format!(
            "SELECT e.id, e.kind, e.display_name, e.summary,
                    e.first_seen_season, e.first_seen_episode, e.first_seen_ms, e.source
             FROM story_entities e
             WHERE e.series_stable_id = ?1 AND {ENTITY_SPOILER_WHERE_SQL}
             ORDER BY COALESCE(e.first_seen_season, 0) ASC,
                      COALESCE(e.first_seen_episode, 0) ASC,
                      e.id ASC"
        );
        let mut entity_stmt = self
            .connection
            .prepare(&entity_sql)
            .map_err(|error| map_read_error("prepare story entities query", error))?;
        let entity_rows = entity_stmt
            .query_map(
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| {
                    Ok(StoryEntityRecord {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        display_name: row.get(2)?,
                        aliases: Vec::new(),
                        summary: row.get(3)?,
                        first_seen_season: row
                            .get::<_, Option<i64>>(4)?
                            .and_then(|v| u32::try_from(v).ok()),
                        first_seen_episode: row
                            .get::<_, Option<i64>>(5)?
                            .and_then(|v| u32::try_from(v).ok()),
                        first_seen_ms: row
                            .get::<_, Option<i64>>(6)?
                            .and_then(|v| u64::try_from(v).ok()),
                        source: row.get(7)?,
                    })
                },
            )
            .map_err(|error| map_read_error("query story entities", error))?;

        let mut all_entities = Vec::new();
        for row in entity_rows {
            all_entities.push(row.map_err(|error| map_read_error("read story entity", error))?);
        }

        let mut aliases_by_entity: HashMap<i64, Vec<String>> = HashMap::new();
        let mut alias_stmt = self
            .connection
            .prepare(
                "SELECT entity_id, alias FROM story_entity_aliases
                 WHERE series_stable_id = ?1 ORDER BY id ASC",
            )
            .map_err(|error| map_read_error("prepare story aliases query", error))?;
        let alias_rows = alias_stmt
            .query_map(params![series_stable_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| map_read_error("query story aliases", error))?;
        for row in alias_rows {
            let (entity_id, alias) =
                row.map_err(|error| map_read_error("read story alias", error))?;
            aliases_by_entity.entry(entity_id).or_default().push(alias);
        }
        let mut entity_name_by_id: HashMap<i64, String> = HashMap::new();
        for entity in &mut all_entities {
            if let Some(aliases) = aliases_by_entity.remove(&entity.id) {
                entity.aliases = aliases;
            }
            entity_name_by_id.insert(entity.id, entity.display_name.clone());
        }

        // Resolve requested entity focus IDs (by display_name or alias).
        let mut focused_entity_ids: HashSet<i64> = HashSet::new();
        let requested_entity_keys: Vec<String> = params_in
            .entity_names
            .iter()
            .map(|name| normalize_story_key(name))
            .filter(|key| !key.is_empty())
            .collect();
        let query_needle = params_in
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);

        for entity in &all_entities {
            let name_key = normalize_story_key(&entity.display_name);
            let matched_requested = requested_entity_keys.iter().any(|req| {
                name_key == *req
                    || name_key.contains(req)
                    || entity.aliases.iter().any(|alias| {
                        let ak = normalize_story_key(alias);
                        ak == *req || ak.contains(req)
                    })
            });
            if matched_requested {
                focused_entity_ids.insert(entity.id);
            }
        }

        // 2. Load spoiler-visible claims for this series in SQL.
        let kind_filter: HashSet<String> = params_in
            .kinds
            .iter()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| VALID_CLAIM_KINDS.contains(&k.as_str()))
            .collect();

        let claim_sql = format!(
            "SELECT c.id, c.kind, c.epistemic, c.status,
                    c.subject_entity_id, c.object_entity_id, c.predicate,
                    c.title, c.summary,
                    c.revealed_season, c.revealed_episode, c.revealed_ms,
                    c.occurred_season, c.occurred_episode, c.occurred_ms,
                    c.confidence, c.source_agent
             FROM story_claims c
             WHERE c.series_stable_id = ?1 AND {CLAIM_SPOILER_WHERE_SQL}
             ORDER BY c.revealed_season DESC, c.revealed_episode DESC, c.revealed_ms DESC, c.id DESC"
        );
        let mut claim_stmt = self
            .connection
            .prepare(&claim_sql)
            .map_err(|error| map_read_error("prepare story claims query", error))?;
        let claim_rows = claim_stmt
            .query_map(
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Option<i64>>(4)?,
                        row.get::<_, Option<i64>>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, String>(7)?,
                        row.get::<_, String>(8)?,
                        u32::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
                        u32::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                        u64::try_from(row.get::<_, i64>(11)?).unwrap_or(0),
                        row.get::<_, Option<i64>>(12)?
                            .and_then(|v| u32::try_from(v).ok()),
                        row.get::<_, Option<i64>>(13)?
                            .and_then(|v| u32::try_from(v).ok()),
                        row.get::<_, Option<i64>>(14)?
                            .and_then(|v| u64::try_from(v).ok()),
                        row.get::<_, f64>(15)?,
                        row.get::<_, String>(16)?,
                    ))
                },
            )
            .map_err(|error| map_read_error("query story claims", error))?;

        let mut matched_claims = Vec::new();
        let mut referenced_entity_ids: HashSet<i64> = focused_entity_ids.clone();

        for row in claim_rows {
            let (
                id,
                kind,
                epistemic,
                status,
                subject_id,
                object_id,
                predicate,
                title,
                summary,
                revealed_season,
                revealed_episode,
                revealed_ms,
                occurred_season,
                occurred_episode,
                occurred_ms,
                confidence,
                source_agent,
            ) = row.map_err(|error| map_read_error("read story claim", error))?;

            if !kind_filter.is_empty() && !kind_filter.contains(&kind) {
                continue;
            }
            let subject_name = subject_id.and_then(|eid| entity_name_by_id.get(&eid).cloned());
            let object_name = object_id.and_then(|eid| entity_name_by_id.get(&eid).cloned());

            if !requested_entity_keys.is_empty() {
                let id_match = subject_id.is_some_and(|eid| focused_entity_ids.contains(&eid))
                    || object_id.is_some_and(|eid| focused_entity_ids.contains(&eid));
                let text_match = requested_entity_keys.iter().any(|req| {
                    title.to_lowercase().contains(req) || summary.to_lowercase().contains(req)
                });
                if !id_match && !text_match {
                    continue;
                }
            }
            if let Some(ref needle) = query_needle {
                let haystack_match = title.to_lowercase().contains(needle)
                    || summary.to_lowercase().contains(needle)
                    || predicate
                        .as_deref()
                        .is_some_and(|p| p.to_lowercase().contains(needle))
                    || subject_name
                        .as_deref()
                        .is_some_and(|s| s.to_lowercase().contains(needle))
                    || object_name
                        .as_deref()
                        .is_some_and(|o| o.to_lowercase().contains(needle));
                if !haystack_match {
                    continue;
                }
            }

            let evidence = self.load_claim_evidence(id, params_in.scope)?;
            if let Some(eid) = subject_id {
                referenced_entity_ids.insert(eid);
            }
            if let Some(eid) = object_id {
                referenced_entity_ids.insert(eid);
            }
            matched_claims.push(StoryClaimRecord {
                id,
                kind,
                epistemic,
                status,
                subject_name,
                object_name,
                predicate,
                title,
                summary,
                revealed_season,
                revealed_episode,
                revealed_ms,
                occurred_season,
                occurred_episode,
                occurred_ms,
                confidence,
                source_agent,
                evidence,
            });
            if matched_claims.len() >= limit {
                break;
            }
        }

        // Filter returned entities to focused/referenced/query-matched ones when a filter
        // was supplied; otherwise return up to 30 entities for series overview.
        let has_filter = !requested_entity_keys.is_empty() || query_needle.is_some();
        let filtered_entities: Vec<StoryEntityRecord> = all_entities
            .into_iter()
            .filter(|entity| {
                if !has_filter {
                    return true;
                }
                if referenced_entity_ids.contains(&entity.id) {
                    return true;
                }
                if let Some(ref needle) = query_needle {
                    return entity.display_name.to_lowercase().contains(needle)
                        || entity
                            .summary
                            .as_deref()
                            .is_some_and(|s| s.to_lowercase().contains(needle))
                        || entity
                            .aliases
                            .iter()
                            .any(|a| a.to_lowercase().contains(needle));
                }
                false
            })
            .take(30)
            .collect();

        Ok(StoryQueryResult {
            entities: filtered_entities,
            claims: matched_claims,
        })
    }

    fn load_claim_evidence(
        &self,
        claim_id: i64,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<Vec<StoryEvidenceRecord>> {
        let mut stmt = self
            .connection
            .prepare(
                "SELECT season_number, episode_number, start_ms, end_ms, quote, media_type
                 FROM story_evidence
                 WHERE claim_id = ?1
                 ORDER BY season_number ASC, episode_number ASC, start_ms ASC",
            )
            .map_err(|error| map_read_error("prepare story evidence query", error))?;
        let rows = stmt
            .query_map(params![claim_id], |row| {
                Ok(StoryEvidenceRecord {
                    season: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                    episode: u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    start_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    end_ms: row
                        .get::<_, Option<i64>>(3)?
                        .and_then(|v| u64::try_from(v).ok()),
                    quote: row.get(4)?,
                    media_type: row.get(5)?,
                })
            })
            .map_err(|error| map_read_error("query story evidence", error))?;
        let mut items = Vec::new();
        for row in rows {
            let item = row.map_err(|error| map_read_error("read story evidence", error))?;
            if scope.allows_moment(item.season, item.episode, item.start_ms) {
                items.push(item);
            }
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observed_claim(
        kind: &str,
        subject: Option<&str>,
        object: Option<&str>,
        predicate: Option<&str>,
        title: &str,
        summary: &str,
        at: (u32, u32, u64),
    ) -> StoryClaimInput {
        let (season, episode, ms) = at;
        StoryClaimInput {
            kind: kind.to_string(),
            epistemic: "observed".to_string(),
            status: "active".to_string(),
            subject_name: subject.map(str::to_string),
            object_name: object.map(str::to_string),
            predicate: predicate.map(str::to_string),
            title: title.to_string(),
            summary: summary.to_string(),
            revealed_season: season,
            revealed_episode: episode,
            revealed_ms: ms,
            occurred_season: Some(season),
            occurred_episode: Some(episode),
            occurred_ms: Some(ms),
            confidence: 0.9,
            source_agent: "chat".to_string(),
            evidence: vec![StoryEvidenceInput {
                season,
                episode,
                start_ms: ms,
                end_ms: Some(ms + 2_000),
                quote: Some(format!("证据台词：{title}")),
                media_type: "subtitle".to_string(),
            }],
        }
    }

    #[test]
    fn alias_normalization_merges_entities_and_deduplicates_claims() {
        let mut db = Database::open_in_memory().expect("open db");
        let first = db
            .record_story_memory(
                "tmdb:tv:777",
                &[StoryEntityInput {
                    name: "林远".into(),
                    kind: "character".into(),
                    aliases: vec!["小林".into(), "林先生".into()],
                    summary: Some("调查旧案的记者".into()),
                    first_seen_season: Some(1),
                    first_seen_episode: Some(1),
                    first_seen_ms: Some(12_000),
                    source: "chat".into(),
                }],
                &[observed_claim(
                    "event",
                    Some("小林"),
                    None,
                    None,
                    "发现父亲留下的信件",
                    "林远在旧箱子中发现父亲留下的信件。",
                    (1, 2, 45_000),
                )],
            )
            .expect("first write");
        assert_eq!(first.entities_upserted, 1);
        assert_eq!(first.aliases_added, 2);
        assert_eq!(first.claims_upserted, 1);
        assert_eq!(first.evidence_added, 1);

        // Second write references "林先生" (alias) and repeats the same claim -> no duplicate entity or claim!
        let second = db
            .record_story_memory(
                "tmdb:tv:777",
                &[],
                &[observed_claim(
                    "event",
                    Some("林先生"),
                    None,
                    None,
                    "发现父亲留下的信件",
                    "林远在旧箱子中发现父亲留下的加密信件。",
                    (1, 2, 45_000),
                )],
            )
            .expect("second write");
        assert_eq!(second.claims_upserted, 1);
        assert_eq!(second.evidence_added, 0);

        let result = db
            .repository()
            .query_story_memory(
                "tmdb:tv:777",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec!["林先生".into()],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 20,
                },
            )
            .expect("query");
        assert_eq!(result.entities.len(), 1);
        assert_eq!(result.entities[0].display_name, "林远");
        assert_eq!(result.claims.len(), 1);
        assert_eq!(result.claims[0].subject_name.as_deref(), Some("林远"));
        assert!(result.claims[0].summary.contains("加密信件"));
    }

    #[test]
    fn spoiler_scope_blocks_future_reveals_and_preserves_temporal_relationships() {
        let mut db = Database::open_in_memory().expect("open db");
        db.record_story_memory(
            "tmdb:tv:888",
            &[StoryEntityInput {
                name: "司机".into(),
                kind: "character".into(),
                aliases: vec![],
                summary: Some("看似普通的司机".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(10_000),
                source: "chat".into(),
            }],
            &[
                observed_claim(
                    "relation",
                    Some("林远"),
                    Some("吴贞喜"),
                    Some("盟友"),
                    "初期合作",
                    "第2集两人联手调查线索。",
                    (1, 2, 20_000),
                ),
                observed_claim(
                    "relation",
                    Some("林远"),
                    Some("吴贞喜"),
                    Some("敌对"),
                    "彻底决裂",
                    "第12集两人反目成仇。",
                    (1, 12, 30_000),
                ),
                // Occurred in Ep 1, but REVEALED in Ep 20 -> must NOT spoil at Ep 5!
                StoryClaimInput {
                    kind: "reveal".into(),
                    epistemic: "observed".into(),
                    status: "resolved".into(),
                    subject_name: Some("司机".into()),
                    object_name: None,
                    predicate: Some("幕后主使".into()),
                    title: "司机真实身份揭晓".into(),
                    summary: "第1集出现的司机其实才是幕后主使。".into(),
                    revealed_season: 1,
                    revealed_episode: 20,
                    revealed_ms: 90_000,
                    occurred_season: Some(1),
                    occurred_episode: Some(1),
                    occurred_ms: Some(10_000),
                    confidence: 1.0,
                    source_agent: "chat".into(),
                    evidence: vec![StoryEvidenceInput {
                        season: 1,
                        episode: 20,
                        start_ms: 90_000,
                        end_ms: Some(95_000),
                        quote: Some("一切从第一集就已经开始".into()),
                        media_type: "subtitle".into(),
                    }],
                },
            ],
        )
        .expect("record timeline");

        // Viewing Ep 5: sees Ep 2 alliance, NEVER sees Ep 12 hostility or Ep 20 mastermind reveal!
        let ep5 = db
            .repository()
            .query_story_memory(
                "tmdb:tv:888",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 5,
                        position_ms: 50_000,
                    },
                    limit: 20,
                },
            )
            .expect("ep5 query");
        assert_eq!(ep5.claims.len(), 1);
        assert_eq!(ep5.claims[0].predicate.as_deref(), Some("盟友"));

        // Viewing Ep 20 full series: sees all 3 historical claims intact
        let ep20 = db
            .repository()
            .query_story_memory(
                "tmdb:tv:888",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 20,
                },
            )
            .expect("ep20 query");
        assert_eq!(ep20.claims.len(), 3);
    }

    #[test]
    fn observed_claims_require_evidence_and_series_are_isolated() {
        let mut db = Database::open_in_memory().expect("open db");
        let err = db
            .record_story_memory(
                "tmdb:tv:1",
                &[],
                &[StoryClaimInput {
                    kind: "fact".into(),
                    epistemic: "observed".into(),
                    status: "active".into(),
                    subject_name: None,
                    object_name: None,
                    predicate: None,
                    title: "无证据断言".into(),
                    summary: "应该被拒绝".into(),
                    revealed_season: 1,
                    revealed_episode: 1,
                    revealed_ms: 1_000,
                    occurred_season: None,
                    occurred_episode: None,
                    occurred_ms: None,
                    confidence: 0.9,
                    source_agent: "chat".into(),
                    evidence: vec![],
                }],
            )
            .expect_err("observed claim without evidence must fail");
        assert!(err.message.contains("observed"));

        // Inferred claim without evidence is allowed
        db.record_story_memory(
            "tmdb:tv:1",
            &[],
            &[StoryClaimInput {
                kind: "fact".into(),
                epistemic: "inferred".into(),
                status: "active".into(),
                subject_name: Some("主角".into()),
                object_name: None,
                predicate: None,
                title: "主角可能早有怀疑".into(),
                summary: "结合眼神与停顿推断他早有戒心。".into(),
                revealed_season: 1,
                revealed_episode: 1,
                revealed_ms: 1_000,
                occurred_season: None,
                occurred_episode: None,
                occurred_ms: None,
                confidence: 0.6,
                source_agent: "chat".into(),
                evidence: vec![],
            }],
        )
        .expect("inferred claim succeeds");

        // Different series cannot see tmdb:tv:1 memory
        let other = db
            .repository()
            .query_story_memory(
                "tmdb:tv:2",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 20,
                },
            )
            .expect("other series");
        assert!(other.entities.is_empty());
        assert!(other.claims.is_empty());
    }
}
