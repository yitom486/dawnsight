//! Structured, spoiler-bounded story memory stored in Dawnsight's shared SQLite database.
//!
//! Anti-rot invariants enforced here (never left to model prompts):
//! - Models never supply database IDs; entities resolve via normalized names and aliases.
//! - Shared aliases (e.g., "老板" / "陈总") are allowed across distinct entities instead of
//!   forcing false merges; ambiguous mentions are surfaced to the caller.
//! - Aliases and claims both support spoiler-checked `revealed_*` coordinates.
//! - `observed` claims require at least one valid grounded evidence item.
//! - Same-episode events at distinct time buckets remain separate while nearby duplicates merge.
//! - Queries enforce [`StorySpoilerScope`] in SQL; future disclosures never leak by default.
//! - Batch writes validate per-item via SQLite savepoints so one invalid record does not discard
//!   other valid records in the same batch.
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
pub const VALID_CLAIM_STATUSES: &[&str] =
    &["active", "confirmed", "disputed", "resolved", "superseded"];
pub const VALID_EVIDENCE_MEDIA_TYPES: &[&str] =
    &["subtitle", "frame", "audio", "video", "metadata"];
/// Source tag marking a user-corrected or user-locked story memory row that
/// automated agents (`chat` / `chapter` / metadata seed) must never overwrite.
pub const USER_SOURCE_TAG: &str = "user";

const MAX_NAME_CHARS: usize = 120;
const MAX_TITLE_CHARS: usize = 200;
const MAX_SUMMARY_CHARS: usize = 2_000;
const MAX_PREDICATE_CHARS: usize = 120;
const MAX_QUOTE_CHARS: usize = 500;
const MAX_ALIASES_PER_ENTITY: usize = 12;
const MAX_EVIDENCE_PER_CLAIM: usize = 8;
/// 5-minute bucket for separating distinct same-episode events while merging jittered repeats.
const EVENT_DEDUPE_BUCKET_MS: u64 = 300_000;

/// One alias attached to an entity, optionally gated by a spoiler reveal coordinate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryAliasInput {
    pub alias: String,
    pub revealed_season: Option<u32>,
    pub revealed_episode: Option<u32>,
    pub revealed_ms: Option<u64>,
}

impl StoryAliasInput {
    pub fn plain(alias: impl Into<String>) -> Self {
        Self {
            alias: alias.into(),
            revealed_season: None,
            revealed_episode: None,
            revealed_ms: None,
        }
    }

    pub fn revealed(alias: impl Into<String>, season: u32, episode: u32, ms: u64) -> Self {
        Self {
            alias: alias.into(),
            revealed_season: Some(season),
            revealed_episode: Some(episode),
            revealed_ms: Some(ms),
        }
    }
}

impl From<String> for StoryAliasInput {
    fn from(alias: String) -> Self {
        Self::plain(alias)
    }
}

impl From<&str> for StoryAliasInput {
    fn from(alias: &str) -> Self {
        Self::plain(alias)
    }
}

/// Input for upserting one story entity by natural name + optional aliases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryEntityInput {
    pub name: String,
    pub kind: String,
    pub aliases: Vec<StoryAliasInput>,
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
    /// Protected rows are left intact, including their original evidence.
    pub claims_protected: usize,
    pub evidence_added: usize,
}

/// Per-item outcome for partial-success batch writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryItemOutcome {
    pub index: usize,
    pub label: String,
    pub accepted: bool,
    pub reason: Option<String>,
    pub warnings: Vec<String>,
}

/// Detailed report for per-item batch story memory writes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryBatchWriteReport {
    pub summary: StoryMemoryWriteSummary,
    pub entity_results: Vec<StoryItemOutcome>,
    pub claim_results: Vec<StoryItemOutcome>,
}

impl StoryBatchWriteReport {
    pub fn accepted_count(&self) -> usize {
        self.entity_results.iter().filter(|r| r.accepted).count()
            + self.claim_results.iter().filter(|r| r.accepted).count()
    }

    pub fn rejected_count(&self) -> usize {
        self.entity_results.iter().filter(|r| !r.accepted).count()
            + self.claim_results.iter().filter(|r| !r.accepted).count()
    }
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

/// Stored entity with its spoiler-visible aliases.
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

/// Notice emitted when a queried alias/name matches multiple distinct entities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousAliasNotice {
    pub alias: String,
    pub candidates: Vec<String>,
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

impl StoryClaimRecord {
    pub fn is_user_confirmed(&self) -> bool {
        self.status == "confirmed" && self.source_agent == USER_SOURCE_TAG
    }

    /// A replay candidate still requires exact live evidence and range checks.
    pub fn supports_replay(&self) -> bool {
        matches!(self.status.as_str(), "active" | "confirmed" | "resolved")
            && (self.epistemic == "observed" || self.is_user_confirmed())
    }
}

/// Published chapter summary visible within the current spoiler scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoryChapterSummary {
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub title: Option<String>,
    pub mainline: Option<String>,
}

/// Result of querying structured story memory for a series.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryQueryResult {
    pub entities: Vec<StoryEntityRecord>,
    pub claims: Vec<StoryClaimRecord>,
    pub ambiguous_aliases: Vec<AmbiguousAliasNotice>,
}

/// Dated character and optional alias row for watched-dialogue host filtering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchedCharacterAliasRow {
    pub entity_id: i64,
    pub display_name: String,
    pub first_seen_season: u32,
    pub first_seen_episode: u32,
    pub first_seen_ms: u64,
    pub alias_id: Option<i64>,
    pub alias: Option<String>,
    pub revealed_season: Option<u32>,
    pub revealed_episode: Option<u32>,
    pub revealed_ms: Option<u64>,
}

/// Full spoiler-filtered archive snapshot for the desktop 「剧情档案」 view.
#[derive(Debug, Clone, PartialEq)]
pub struct StoryArchiveSnapshot {
    pub entities: Vec<StoryEntityRecord>,
    pub claims: Vec<StoryClaimRecord>,
    pub indexed_subtitle_episodes: usize,
    pub analyzed_chapter_episodes: usize,
}

/// User-initiated correction for a single story claim (locks row against future agent overwrites).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserStoryClaimUpdate {
    pub title: String,
    pub summary: String,
    pub status: String,
    pub predicate: Option<String>,
}

/// User-initiated correction for a single story entity (locks row against future agent overwrites).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserStoryEntityUpdate {
    pub display_name: String,
    pub kind: String,
    pub summary: Option<String>,
}

/// Counts deleted by [`Database::clear_story_memory`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StoryClearReport {
    pub claims_deleted: usize,
    pub entities_deleted: usize,
}

pub fn is_character_name(raw: &str) -> bool {
    let key = normalize_story_key(raw);
    key.chars().any(char::is_alphanumeric)
        && !matches!(
            key.as_str(),
            "我" | "你"
                | "您"
                | "他"
                | "她"
                | "它"
                | "他们"
                | "她们"
                | "我们"
                | "你们"
                | "自己"
                | "对方"
                | "那个人"
                | "某人"
                | "未知"
                | "i"
                | "you"
                | "he"
                | "she"
                | "it"
                | "we"
                | "they"
                | "him"
                | "her"
                | "me"
                | "them"
                | "unknown"
        )
}

/// Normalize an entity name or alias into a deterministic lookup key.
pub fn normalize_story_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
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

const ALIAS_SPOILER_WHERE_SQL: &str = "(
    a.revealed_season IS NULL
    OR a.revealed_episode IS NULL
    OR ?2 = 2
    OR (?2 = 1 AND (a.revealed_season < ?3 OR (a.revealed_season = ?3 AND a.revealed_episode <= ?4)))
    OR (?2 = 0 AND (
        a.revealed_season < ?3
        OR (a.revealed_season = ?3 AND a.revealed_episode < ?4)
        OR (a.revealed_season = ?3 AND a.revealed_episode = ?4 AND COALESCE(a.revealed_ms, 0) <= ?5)
    ))
)";

type OptionalCoord = (Option<i64>, Option<i64>, Option<i64>);

fn earlier_first_seen(existing: OptionalCoord, incoming: OptionalCoord) -> OptionalCoord {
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
    /// Atomically persist a batch of entities and claims for one series (all-or-nothing).
    pub fn record_story_memory(
        &mut self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
        claims: &[StoryClaimInput],
    ) -> DatabaseResult<StoryMemoryWriteSummary> {
        self.transaction(|repo| repo.record_story_memory(series_stable_id, entities, claims))
    }

    /// Persist a batch of entities and claims with per-item isolation.
    ///
    /// Each item runs inside its own transaction so one invalid entry never
    /// discards other valid entries in the same batch.
    pub fn record_story_memory_batch(
        &mut self,
        series_stable_id: &str,
        entities: &[StoryEntityInput],
        claims: &[StoryClaimInput],
    ) -> DatabaseResult<StoryBatchWriteReport> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        if entities.is_empty() && claims.is_empty() {
            return Err(DatabaseError::invalid_input(
                "请至少提供一条实体或剧情记忆内容",
            ));
        }
        let mut report = StoryBatchWriteReport::default();

        for (index, entity) in entities.iter().enumerate() {
            let label = entity.name.trim().to_string();
            match self.transaction(|repo| {
                let write = repo.upsert_story_entity(series_stable_id, entity)?;
                if !write.updated && write.aliases_added == 0 {
                    return Err(DatabaseError::invalid_input(
                        "该实体已经用户校对，本条未写入",
                    ));
                }
                Ok(write)
            }) {
                Ok(write) => {
                    let mut warnings = Vec::new();
                    if write.updated {
                        report.summary.entities_upserted += 1;
                    } else {
                        warnings.push("已保留用户校对的实体资料，仅新增别名".into());
                    }
                    report.summary.aliases_added += write.aliases_added;
                    report.entity_results.push(StoryItemOutcome {
                        index,
                        label,
                        accepted: true,
                        reason: None,
                        warnings,
                    });
                }
                Err(error) => {
                    report.entity_results.push(StoryItemOutcome {
                        index,
                        label,
                        accepted: false,
                        reason: Some(error.message),
                        warnings: Vec::new(),
                    });
                }
            }
        }

        for (index, claim) in claims.iter().enumerate() {
            let label = claim.title.trim().to_string();
            match self.transaction(|repo| {
                repo.upsert_story_claim(series_stable_id, claim)?
                    .ok_or_else(|| {
                        report.summary.claims_protected += 1;
                        DatabaseError::invalid_input(
                            "已有校对、争议或更可靠的剧情记录，本条及其证据未写入",
                        )
                    })
            }) {
                Ok((evidence_added, warnings)) => {
                    report.summary.claims_upserted += 1;
                    report.summary.evidence_added += evidence_added;
                    report.claim_results.push(StoryItemOutcome {
                        index,
                        label,
                        accepted: true,
                        reason: None,
                        warnings,
                    });
                }
                Err(error) => {
                    report.claim_results.push(StoryItemOutcome {
                        index,
                        label,
                        accepted: false,
                        reason: Some(error.message),
                        warnings: Vec::new(),
                    });
                }
            }
        }

        Ok(report)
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

    /// Update a claim from 「剧情档案」 and lock it with `source_agent = "user"` so
    /// future automated agent writes can never overwrite the user's correction.
    pub fn user_update_story_claim(
        &mut self,
        series_stable_id: &str,
        claim_id: i64,
        update: &UserStoryClaimUpdate,
    ) -> DatabaseResult<StoryClaimRecord> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.transaction(|repo| repo.user_update_story_claim(series_stable_id, claim_id, update))
    }

    /// Delete one story claim and its linked evidence from 「剧情档案」.
    pub fn user_delete_story_claim(
        &mut self,
        series_stable_id: &str,
        claim_id: i64,
    ) -> DatabaseResult<bool> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.transaction(|repo| repo.user_delete_story_claim(series_stable_id, claim_id))
    }

    /// Update an entity from 「剧情档案」 and lock it with `source = "user"` so
    /// future agent writes or cast re-seeding never overwrite user edits.
    pub fn user_update_story_entity(
        &mut self,
        series_stable_id: &str,
        entity_id: i64,
        update: &UserStoryEntityUpdate,
    ) -> DatabaseResult<StoryEntityRecord> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.transaction(|repo| repo.user_update_story_entity(series_stable_id, entity_id, update))
    }

    /// Add an explicitly confirmed spelling without renaming either person.
    /// Do not let a later automated import move its disclosure earlier.
    pub fn set_character_alias(
        &mut self,
        series: &str,
        entity: i64,
        alias: &str,
        at: (u32, u32, u64),
        remove: bool,
    ) -> DatabaseResult<()> {
        let alias = alias.trim();
        let key = normalize_story_key(alias);
        let invalid = || {
            DatabaseError::invalid_input("请核对人物、当前进度和别名，不能使用代词或已占用的名字")
        };
        if key.is_empty()
            || alias.chars().count() > MAX_NAME_CHARS
            || alias.chars().any(char::is_control)
            || at.0 == 0
            || at.1 == 0
            || !is_character_name(alias)
        {
            return Err(invalid());
        }
        self.transaction(|repo| {
            let visible = repo
                .connection
                .query_row(
                    &format!(
                        "SELECT EXISTS(SELECT 1 FROM story_entities e
                    WHERE e.series_stable_id=?1 AND {ENTITY_SPOILER_WHERE_SQL}
                      AND e.id=?6 AND e.kind='character')"
                    ),
                    params![series, 0, at.0, at.1, at.2, entity],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(|e| map_read_error("check alias owner", e))?;
            if !visible {
                return Err(invalid());
            }
            if remove {
                let deleted = repo
                    .connection
                    .execute(
                        &format!(
                            "DELETE FROM story_entity_aliases AS a
                        WHERE a.series_stable_id=?1 AND {ALIAS_SPOILER_WHERE_SQL}
                          AND a.entity_id=?6 AND a.alias_key=?7 AND a.source='user'"
                        ),
                        params![series, 0, at.0, at.1, at.2, entity, key],
                    )
                    .map_err(|e| map_write_error("remove user alias", e))?;
                if deleted != 1 {
                    return Err(DatabaseError::invalid_input(
                        "只能撤销当前进度已确认的手动别名",
                    ));
                }
                return Ok(());
            }
            let owner = repo.resolve_entity_match(series, &key, StorySpoilerScope::FullSeries)?;
            if !matches!(owner, EntityMatch::None) {
                return Err(invalid());
            }
            let input = StoryAliasInput {
                alias: alias.to_string(),
                revealed_season: Some(at.0),
                revealed_episode: Some(at.1),
                revealed_ms: Some(at.2),
            };
            if !repo.upsert_alias_row(series, entity, &input, USER_SOURCE_TAG, now_ms())? {
                return Err(invalid());
            }
            Ok(())
        })
    }

    /// Delete one story entity (and its aliases) from 「剧情档案」.
    pub fn user_delete_story_entity(
        &mut self,
        series_stable_id: &str,
        entity_id: i64,
    ) -> DatabaseResult<bool> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.transaction(|repo| repo.user_delete_story_entity(series_stable_id, entity_id))
    }

    /// Clear AI story memory for one episode or the entire series.
    /// Never touches personal user notes, chapters, or subtitle indices.
    pub fn clear_story_memory(
        &mut self,
        series_stable_id: &str,
        episode: Option<(u32, u32)>,
    ) -> DatabaseResult<StoryClearReport> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.transaction(|repo| repo.clear_story_memory(series_stable_id, episode))
    }
}

struct EntityWrite {
    id: i64,
    updated: bool,
    aliases_added: usize,
}

enum EntityMatch {
    None,
    Unique { id: i64, canonical_key: String },
    Ambiguous,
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
            if self.upsert_story_entity(series_stable_id, entity)?.updated {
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
            let write = self.upsert_story_entity(series_stable_id, entity)?;
            summary.entities_upserted += usize::from(write.updated);
            summary.aliases_added += write.aliases_added;
        }
        for claim in claims {
            if let Some((evidence_added, _)) = self.upsert_story_claim(series_stable_id, claim)? {
                summary.claims_upserted += 1;
                summary.evidence_added += evidence_added;
            } else {
                summary.claims_protected += 1;
            }
        }
        Ok(summary)
    }

    // Canonical names and aliases have equal weight. A shared label cannot
    // silently identify a person, even when one candidate uses it as a name.
    fn resolve_entity_match(
        &self,
        series_stable_id: &str,
        key: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<EntityMatch> {
        let (mode, s, e, ms) = scope_bounds(scope);
        let sql = format!(
            "SELECT e.id, e.canonical_key FROM story_entities e
             WHERE e.series_stable_id = ?1 AND {ENTITY_SPOILER_WHERE_SQL}
               AND (e.canonical_key = ?6 OR EXISTS (
                   SELECT 1 FROM story_entity_aliases a
                   WHERE a.series_stable_id = ?1 AND a.entity_id = e.id
                     AND a.alias_key = ?6 AND {ALIAS_SPOILER_WHERE_SQL}
               )) LIMIT 2"
        );
        let mut stmt = self
            .connection
            .prepare(&sql)
            .map_err(|error| map_read_error("prepare scoped story lookup", error))?;
        let mut rows = stmt
            .query_map(params![series_stable_id, mode, s, e, ms, key], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| map_read_error("query scoped story lookup", error))?;
        let mut next = || {
            rows.next()
                .transpose()
                .map_err(|error| map_read_error("read scoped story lookup", error))
        };
        let Some((id, canonical_key)) = next()? else {
            return Ok(EntityMatch::None);
        };
        if next()?.is_some() {
            Ok(EntityMatch::Ambiguous)
        } else {
            Ok(EntityMatch::Unique { id, canonical_key })
        }
    }

    fn upsert_story_entity(
        &self,
        series_stable_id: &str,
        input: &StoryEntityInput,
    ) -> DatabaseResult<EntityWrite> {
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
        if source == USER_SOURCE_TAG {
            return Err(DatabaseError::invalid_input("请通过剧情档案进行用户校对"));
        }
        let summary = validate_optional_bound(
            input.summary.as_deref(),
            MAX_SUMMARY_CHARS,
            "实体简介过长，无法保存",
        )?;

        let canonical_key = normalize_story_key(&display_name);
        let scope = match (input.first_seen_season, input.first_seen_episode) {
            (Some(season), Some(episode)) => StorySpoilerScope::UpToAnchor {
                season,
                episode,
                position_ms: input.first_seen_ms.unwrap_or_default(),
            },
            _ => StorySpoilerScope::FullSeries,
        };
        let existing_id =
            match self.resolve_entity_match(series_stable_id, &canonical_key, scope)? {
                EntityMatch::Unique { id, .. } => Some(id),
                EntityMatch::Ambiguous => {
                    return Err(DatabaseError::invalid_input(
                        "该称谓对应多个实体，请提供可区分的名称",
                    ))
                }
                EntityMatch::None if scope != StorySpoilerScope::FullSeries => {
                    match self.resolve_entity_match(
                        series_stable_id,
                        &canonical_key,
                        StorySpoilerScope::FullSeries,
                    )? {
                        // An explicit earlier appearance can refine a canonical
                        // name, but cannot backdate a later identity disclosure.
                        EntityMatch::Unique {
                            id,
                            canonical_key: stored,
                        } if stored == canonical_key => Some(id),
                        EntityMatch::None => None,
                        _ => {
                            return Err(DatabaseError::invalid_input(
                                "无法核实该称谓，请提供可区分的名称",
                            ))
                        }
                    }
                }
                EntityMatch::None => None,
            };

        let ts = now_ms();
        let fs_season = input.first_seen_season.map(i64::from);
        let fs_episode = input.first_seen_episode.map(i64::from);
        let fs_ms = input
            .first_seen_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));

        let (entity_id, updated) = if let Some(existing_id) = existing_id {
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
            // Never overwrite an existing entity bio with later-episode text to avoid
            // leaking future twists into Episode 1 entity cards, and never overwrite
            // a user-locked entity with automated agent writes.
            let updated = self
                .connection
                .execute(
                    "UPDATE story_entities
                     SET summary = COALESCE(summary, ?1),
                         first_seen_season = ?2,
                         first_seen_episode = ?3,
                         first_seen_ms = ?4,
                         updated_at_ms = ?5
                     WHERE id = ?6 AND source != 'user'",
                    params![summary, merged_s, merged_e, merged_ms, ts, existing_id],
                )
                .map_err(|error| map_write_error("update story entity", error))?;
            let _ = self.upsert_alias_row(
                series_stable_id,
                existing_id,
                &StoryAliasInput {
                    alias: display_name.clone(),
                    revealed_season: input.first_seen_season,
                    revealed_episode: input.first_seen_episode,
                    revealed_ms: input.first_seen_ms,
                },
                &source,
                ts,
            )?;
            (existing_id, updated != 0)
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
            (self.connection.last_insert_rowid(), true)
        };

        let mut aliases_added = 0;
        for alias_input in input.aliases.iter().take(MAX_ALIASES_PER_ENTITY) {
            if self.upsert_alias_row(series_stable_id, entity_id, alias_input, &source, ts)? {
                aliases_added += 1;
            }
        }
        Ok(EntityWrite {
            id: entity_id,
            updated,
            aliases_added,
        })
    }

    fn upsert_alias_row(
        &self,
        series_stable_id: &str,
        entity_id: i64,
        alias_input: &StoryAliasInput,
        source: &str,
        ts: i64,
    ) -> DatabaseResult<bool> {
        let trimmed = alias_input.alias.trim();
        if trimmed.is_empty() || trimmed.chars().count() > MAX_NAME_CHARS {
            return Ok(false);
        }
        let alias_key = normalize_story_key(trimmed);
        if alias_key.is_empty() {
            return Ok(false);
        }
        let existing_canonical: Option<String> = self
            .connection
            .query_row(
                "SELECT canonical_key FROM story_entities WHERE id = ?1",
                params![entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("read entity canonical key", error))?;
        if existing_canonical.as_deref() == Some(alias_key.as_str()) {
            return Ok(false);
        }

        let rev_s = alias_input.revealed_season.map(i64::from);
        let rev_e = alias_input.revealed_episode.map(i64::from);
        let rev_ms = alias_input
            .revealed_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));

        let existing: Option<(i64, OptionalCoord)> = self
            .connection
            .query_row(
                "SELECT id, revealed_season, revealed_episode, revealed_ms
                 FROM story_entity_aliases
                 WHERE entity_id = ?1 AND alias_key = ?2",
                params![entity_id, alias_key],
                |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?, row.get(3)?))),
            )
            .optional()
            .map_err(|error| map_read_error("check existing story alias", error))?;

        if let Some((row_id, existing_coord)) = existing {
            let (ms, me, mms) = earlier_first_seen(existing_coord, (rev_s, rev_e, rev_ms));
            self.connection
                .execute(
                    "UPDATE story_entity_aliases
                     SET revealed_season = ?1, revealed_episode = ?2, revealed_ms = ?3
                     WHERE id = ?4 AND source != 'user' AND entity_id IN (SELECT id FROM story_entities WHERE id = ?5 AND source != 'user')",
                    params![ms, me, mms, row_id, entity_id],
                )
                .map_err(|error| map_write_error("update story alias reveal", error))?;
            return Ok(false);
        }

        let changed = self
            .connection
            .execute(
                "INSERT OR IGNORE INTO story_entity_aliases(
                    series_stable_id, entity_id, alias, alias_key,
                    revealed_season, revealed_episode, revealed_ms, source, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    series_stable_id,
                    entity_id,
                    trimmed,
                    alias_key,
                    rev_s,
                    rev_e,
                    rev_ms,
                    source,
                    ts,
                ],
            )
            .map_err(|error| map_write_error("insert story entity alias", error))?;
        Ok(changed == 1)
    }

    fn resolve_or_auto_create_entity(
        &self,
        series_stable_id: &str,
        name: Option<&str>,
        revealed_at: (u32, u32, u64),
        source_agent: &str,
        warnings: &mut Vec<String>,
    ) -> DatabaseResult<Option<(Option<i64>, String)>> {
        let (revealed_season, revealed_episode, revealed_ms) = revealed_at;
        let Some(trimmed) = normalize_optional_text(name) else {
            return Ok(None);
        };
        if trimmed.chars().count() > MAX_NAME_CHARS {
            return Err(DatabaseError::invalid_input("关联实体名称过长，无法保存"));
        }
        let key = normalize_story_key(&trimmed);
        let scope = StorySpoilerScope::UpToAnchor {
            season: revealed_season,
            episode: revealed_episode,
            position_ms: revealed_ms,
        };
        let matched = self.resolve_entity_match(series_stable_id, &key, scope)?;
        match matched {
            EntityMatch::Unique { id, canonical_key } => Ok(Some((Some(id), canonical_key))),
            EntityMatch::Ambiguous => {
                warnings.push("称谓不唯一，剧情已保存但未关联到具体实体".into());
                Ok(Some((None, format!("ambiguous:{key}"))))
            }
            EntityMatch::None => {
                // Do not resolve a hidden alias via the automatic creation path.
                // Return no names or identity information from outside the scope.
                if !matches!(
                    self.resolve_entity_match(
                        series_stable_id,
                        &key,
                        StorySpoilerScope::FullSeries
                    )?,
                    EntityMatch::None
                ) {
                    warnings.push("未能核实称谓，剧情已保存但未关联到具体实体".into());
                    return Ok(Some((None, format!("unlinked:{key}"))));
                }
                let write = self.upsert_story_entity(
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
                )?;
                Ok(Some((Some(write.id), key)))
            }
        }
    }

    fn upsert_story_claim(
        &self,
        series_stable_id: &str,
        input: &StoryClaimInput,
    ) -> DatabaseResult<Option<(usize, Vec<String>)>> {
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
                "剧情记忆状态仅支持 active、confirmed、disputed、resolved 或 superseded",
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
        if source_agent == USER_SOURCE_TAG {
            return Err(DatabaseError::invalid_input("请通过剧情档案进行用户校对"));
        }
        if !input.confidence.is_finite() || !(0.0..=1.0).contains(&input.confidence) {
            return Err(DatabaseError::invalid_input("置信度必须在 0 到 1 之间"));
        }
        if epistemic == "inferred" && status == "confirmed" {
            return Err(DatabaseError::invalid_input(
                "推测不能自行标为已确认，请核对原始证据",
            ));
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
        if epistemic == "observed" {
            // An observed conclusion cannot be marked revealed before the latest
            // supporting evidence that establishes it (prevents backdating future
            // reveals onto earlier episodes/timestamps).
            if let Some(latest_ev) = input
                .evidence
                .iter()
                .map(|ev| (ev.season, ev.episode, ev.start_ms))
                .max()
            {
                if (
                    input.revealed_season,
                    input.revealed_episode,
                    input.revealed_ms,
                ) < latest_ev
                {
                    return Err(DatabaseError::invalid_input(
                        "observed 剧情记忆的揭晓时间不能早于其支撑证据时间",
                    ));
                }
            }
        }

        let mut warnings = Vec::new();
        let subject = self.resolve_or_auto_create_entity(
            series_stable_id,
            input.subject_name.as_deref(),
            (
                input.revealed_season,
                input.revealed_episode,
                input.revealed_ms,
            ),
            &source_agent,
            &mut warnings,
        )?;
        let object = self.resolve_or_auto_create_entity(
            series_stable_id,
            input.object_name.as_deref(),
            (
                input.revealed_season,
                input.revealed_episode,
                input.revealed_ms,
            ),
            &source_agent,
            &mut warnings,
        )?;

        let subject_id = subject.as_ref().and_then(|(id, _)| *id);
        let object_id = object.as_ref().and_then(|(id, _)| *id);
        if kind == "relation"
            && matches!(
                source_agent.as_str(),
                "subtitle-import" | "watched-subtitle"
            )
            && (subject_id.is_none() || object_id.is_none() || subject_id == object_id)
        {
            return Err(DatabaseError::invalid_input("无法核实关系中的两个人物"));
        }
        let subj_key = subject.as_ref().map(|(_, k)| k.as_str()).unwrap_or("_");
        let obj_key = object.as_ref().map(|(_, k)| k.as_str()).unwrap_or("_");
        let pred_key = predicate
            .as_deref()
            .map(normalize_story_key)
            .unwrap_or_else(|| "_".to_string());
        let title_key = normalize_story_key(&title);

        // Compute deterministic base key within a 5-minute time bucket.
        // If an existing row already occupies this bucket with a substantively
        // different summary and a different reveal timestamp (e.g. 05:10
        // "found letter" followed by 08:00 "identified sender"), append a
        // content-versioned suffix so the earlier 05:10 milestone is preserved
        // intact for viewers re-watching 06:00 while 08:00+ sees the update.
        let anchor_ms = if kind == "event" {
            input
                .evidence
                .iter()
                .map(|ev| ev.start_ms)
                .min()
                .or(input.occurred_ms)
                .unwrap_or(input.revealed_ms)
        } else {
            input.revealed_ms
        };
        let bucket = anchor_ms / EVENT_DEDUPE_BUCKET_MS;
        let base_dedupe_key = format!(
            "{kind}:{subj_key}:{obj_key}:{pred_key}:{title_key}:s{}e{}:t{bucket}",
            input.revealed_season, input.revealed_episode
        );
        let revealed_ms_i64 = i64::try_from(input.revealed_ms).unwrap_or(i64::MAX);
        let existing_base: Option<(String, String, String, i64, String)> = self
            .connection
            .query_row(
                "SELECT epistemic, status, summary, revealed_ms, source_agent
                 FROM story_claims
                 WHERE series_stable_id = ?1 AND dedupe_key = ?2",
                params![series_stable_id, base_dedupe_key],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|error| map_read_error("check existing claim version", error))?;

        let dedupe_key =
            if let Some((ex_epistemic, ex_status, ex_summary, ex_revealed_ms, ex_source_agent)) =
                existing_base
            {
                let locked = ex_source_agent == USER_SOURCE_TAG
                    || matches!(ex_status.as_str(), "disputed" | "superseded");
                let protected_against_inferred = (ex_epistemic == "observed"
                    || ex_status == "confirmed")
                    && epistemic == "inferred";
                let same_content =
                    normalize_story_key(&ex_summary) == normalize_story_key(&summary);
                if !locked
                    && !protected_against_inferred
                    && !same_content
                    && (kind == "relation" || revealed_ms_i64 != ex_revealed_ms)
                {
                    let content_hash = fnv1a_64(normalize_story_key(&summary).as_bytes());
                    format!(
                        "{base_dedupe_key}:v{:08x}",
                        (content_hash & 0xffff_ffff) as u32
                    )
                } else {
                    base_dedupe_key
                }
            } else {
                base_dedupe_key
            };

        let ts = now_ms();
        let occurred_ms_i64 = input
            .occurred_ms
            .map(|ms| i64::try_from(ms).unwrap_or(i64::MAX));

        // Apply the guard to the actual conflict target, including versioned
        // keys. A no-op must not fall through to the evidence insert loop.
        let changed = self.connection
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
                    epistemic = excluded.epistemic,
                    status = excluded.status,
                    title = excluded.title,
                    predicate = COALESCE(excluded.predicate, story_claims.predicate),
                    summary = excluded.summary,
                    revealed_ms = CASE WHEN excluded.summary != story_claims.summary
                        THEN MAX(story_claims.revealed_ms, excluded.revealed_ms)
                        ELSE MIN(story_claims.revealed_ms, excluded.revealed_ms)
                    END,
                    occurred_season = COALESCE(excluded.occurred_season, story_claims.occurred_season),
                    occurred_episode = COALESCE(excluded.occurred_episode, story_claims.occurred_episode),
                    occurred_ms = COALESCE(excluded.occurred_ms, story_claims.occurred_ms),
                    confidence = MAX(story_claims.confidence, excluded.confidence),
                    source_agent = excluded.source_agent,
                    updated_at_ms = excluded.updated_at_ms
                 WHERE story_claims.source_agent != 'user'
                   AND story_claims.status NOT IN ('disputed','superseded')
                   AND NOT (excluded.epistemic = 'inferred' AND
                           (story_claims.epistemic = 'observed' OR story_claims.status = 'confirmed'))",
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

        if changed == 0 {
            return Ok(None);
        }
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
            let existing: Option<(Option<i64>, Option<String>)> = self
                .connection
                .query_row(
                    "SELECT end_ms, quote FROM story_evidence
                     WHERE claim_id = ?1 AND season_number = ?2 AND episode_number = ?3
                       AND start_ms = ?4 AND media_type = ?5",
                    params![
                        claim_id,
                        i64::from(ev.season),
                        i64::from(ev.episode),
                        start_ms,
                        media_type,
                    ],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|error| map_read_error("check duplicate story evidence", error))?;
            if let Some((end, text)) = existing {
                if end != end_ms || text != quote {
                    return Err(DatabaseError::invalid_input(
                        "同一位置的原文或结束时间不一致，请核对证据",
                    ));
                }
            } else {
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
        Ok(Some((evidence_added, warnings)))
    }

    /// Query structured story memory for one series with hard SQL spoiler filtering
    /// across entities, aliases, claims, and evidence.
    pub fn query_story_memory(
        &self,
        series_stable_id: &str,
        params_in: &StoryQueryParams,
    ) -> DatabaseResult<StoryQueryResult> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(params_in.scope);
        let limit = params_in.limit.clamp(1, 50);

        // 1. Load spoiler-visible entities for this series.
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

        // 2. Load spoiler-visible aliases for this series.
        let alias_sql = format!(
            "SELECT a.entity_id, a.alias
             FROM story_entity_aliases a
             WHERE a.series_stable_id = ?1 AND {ALIAS_SPOILER_WHERE_SQL}
             ORDER BY a.id ASC"
        );
        let mut aliases_by_entity: HashMap<i64, Vec<String>> = HashMap::new();
        let mut alias_stmt = self
            .connection
            .prepare(&alias_sql)
            .map_err(|error| map_read_error("prepare story aliases query", error))?;
        let alias_rows = alias_stmt
            .query_map(
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
            )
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

        // Resolve requested entity focus IDs and detect shared/ambiguous aliases.
        let mut focused_entity_ids: HashSet<i64> = HashSet::new();
        let mut ambiguous_aliases: Vec<AmbiguousAliasNotice> = Vec::new();
        let requested_entity_keys: Vec<(String, String)> = params_in
            .entity_names
            .iter()
            .filter_map(|raw| {
                let trimmed = raw.trim();
                let key = normalize_story_key(trimmed);
                if key.is_empty() {
                    None
                } else {
                    Some((trimmed.to_string(), key))
                }
            })
            .collect();
        let query_needle = params_in
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);

        for (raw_name, req_key) in &requested_entity_keys {
            let mut matched_names = Vec::new();
            for entity in &all_entities {
                let name_key = normalize_story_key(&entity.display_name);
                let matched = name_key == *req_key
                    || name_key.contains(req_key)
                    || entity.aliases.iter().any(|alias| {
                        let ak = normalize_story_key(alias);
                        ak == *req_key || ak.contains(req_key)
                    });
                if matched {
                    focused_entity_ids.insert(entity.id);
                    matched_names.push(entity.display_name.clone());
                }
            }
            if matched_names.len() > 1 {
                ambiguous_aliases.push(AmbiguousAliasNotice {
                    alias: raw_name.clone(),
                    candidates: matched_names,
                });
            }
        }

        // 3. Load spoiler-visible claims for this series in SQL.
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
             WHERE c.series_stable_id = ?1 AND c.status != 'superseded' AND {CLAIM_SPOILER_WHERE_SQL}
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
                let text_match = requested_entity_keys.iter().any(|(_, req)| {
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
                evidence: Vec::new(),
            });
            if matched_claims.len() >= limit {
                break;
            }
        }

        self.populate_evidence(&mut matched_claims, params_in.scope)?;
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
            ambiguous_aliases,
        })
    }

    /// List published/ready chapter summaries for `series_stable_id` within `scope`.
    pub fn list_series_chapters_in_scope(
        &self,
        series_stable_id: &str,
        scope: StorySpoilerScope,
        query: Option<&str>,
        limit: usize,
    ) -> DatabaseResult<Vec<StoryChapterSummary>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);
        let limit_i64 = i64::try_from(limit.clamp(1, 30)).unwrap_or(10);
        let needle = query
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .map(str::to_lowercase);

        let mut stmt = self
            .connection
            .prepare(
                "SELECT COALESCE(ep.season_number, 1), COALESCE(ep.episode_number, 1),
                        ch.start_ms, ch.end_ms, ch.title, ch.mainline
                 FROM episode_chapters ch
                 INNER JOIN episodes ep ON ep.id = ch.episode_id
                 INNER JOIN series s ON s.id = ep.series_id
                 WHERE s.stable_id = ?1
                   AND ch.status IN ('published', 'generated', 'ready', 'accepted')
                   AND (
                       ?2 = 2
                       OR (?2 = 1 AND (
                           COALESCE(ep.season_number, 1) < ?3
                           OR (COALESCE(ep.season_number, 1) = ?3 AND COALESCE(ep.episode_number, 1) <= ?4)
                       ))
                       OR (?2 = 0 AND (
                           COALESCE(ep.season_number, 1) < ?3
                           OR (COALESCE(ep.season_number, 1) = ?3 AND COALESCE(ep.episode_number, 1) < ?4)
                           OR (COALESCE(ep.season_number, 1) = ?3 AND COALESCE(ep.episode_number, 1) = ?4 AND ch.end_ms <= ?5)
                       ))
                   )
                 ORDER BY COALESCE(ep.season_number, 1) DESC,
                          COALESCE(ep.episode_number, 1) DESC,
                          ch.start_ms DESC",
            )
            .map_err(|error| map_read_error("prepare series chapter summaries query", error))?;
        let rows = stmt
            .query_map(
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| {
                    Ok(StoryChapterSummary {
                        season: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(1),
                        episode: u32::try_from(row.get::<_, i64>(1)?).unwrap_or(1),
                        start_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        end_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                        title: row.get(4)?,
                        mainline: row.get(5)?,
                    })
                },
            )
            .map_err(|error| map_read_error("query series chapter summaries", error))?;

        let mut chapters = Vec::new();
        for row in rows {
            let chapter = row.map_err(|error| map_read_error("read chapter summary", error))?;
            if let Some(ref q) = needle {
                let matched = chapter
                    .title
                    .as_deref()
                    .is_some_and(|t| t.to_lowercase().contains(q))
                    || chapter
                        .mainline
                        .as_deref()
                        .is_some_and(|m| m.to_lowercase().contains(q));
                if !matched {
                    continue;
                }
            }
            chapters.push(chapter);
            if i64::try_from(chapters.len()).unwrap_or(i64::MAX) >= limit_i64 {
                break;
            }
        }
        Ok(chapters)
    }

    /// Count distinct episodes in `scope` that have at least one published/ready chapter.
    pub fn count_analyzed_chapter_episodes(
        &self,
        series_stable_id: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<usize> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);
        let count: i64 = self
            .connection
            .query_row(
                "SELECT COUNT(DISTINCT ep.id)
                 FROM episode_chapters ch
                 INNER JOIN episodes ep ON ep.id = ch.episode_id
                 INNER JOIN series s ON s.id = ep.series_id
                 WHERE s.stable_id = ?1
                   AND ch.status IN ('published', 'generated', 'ready', 'accepted')
                   AND (
                       ?2 = 2
                       OR COALESCE(ep.season_number, 1) < ?3
                       OR (COALESCE(ep.season_number, 1) = ?3 AND COALESCE(ep.episode_number, 1) < ?4)
                       OR (COALESCE(ep.season_number, 1) = ?3 AND COALESCE(ep.episode_number, 1) = ?4 AND ch.end_ms <= ?5)
                   )",
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("count analyzed chapter episodes", error))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }

    // One indexed lookup per batch, not one prepared statement execution per
    // claim. Bind ids as JSON so the SQL and SQLite parameter count are fixed.
    fn evidence_batch(
        &self,
        ids: &[i64],
        scope: StorySpoilerScope,
    ) -> DatabaseResult<HashMap<i64, Vec<StoryEvidenceRecord>>> {
        let mut stmt = self
            .connection
            .prepare_cached(
                "SELECT season_number, episode_number, start_ms, end_ms, quote, media_type, claim_id
                 FROM story_evidence
                 WHERE claim_id IN (SELECT value FROM json_each(?1))
                 ORDER BY claim_id, season_number, episode_number, start_ms, id",
            )
            .map_err(|error| map_read_error("prepare story evidence query", error))?;
        let mut rows = stmt
            .query([serde_json::json!(ids).to_string()])
            .map_err(|error| map_read_error("query story evidence", error))?;
        let mut grouped = HashMap::<i64, Vec<StoryEvidenceRecord>>::new();
        let read = |e| map_read_error("read story evidence", e);
        while let Some(row) = rows.next().map_err(read)? {
            let item = StoryEvidenceRecord {
                season: u32::try_from(row.get::<_, i64>(0).map_err(read)?).unwrap_or(0),
                episode: u32::try_from(row.get::<_, i64>(1).map_err(read)?).unwrap_or(0),
                start_ms: u64::try_from(row.get::<_, i64>(2).map_err(read)?).unwrap_or(0),
                end_ms: row
                    .get::<_, Option<i64>>(3)
                    .map_err(read)?
                    .and_then(|v| u64::try_from(v).ok()),
                quote: row.get(4).map_err(read)?,
                media_type: row.get(5).map_err(read)?,
            };
            let cutoff_ms = item.end_ms.unwrap_or(item.start_ms);
            if scope.allows_moment(item.season, item.episode, item.start_ms)
                && scope.allows_moment(item.season, item.episode, cutoff_ms)
            {
                let id = row.get::<_, i64>(6).map_err(read)?;
                grouped.entry(id).or_default().push(item);
            }
        }
        Ok(grouped)
    }

    fn populate_evidence(
        &self,
        claims: &mut [StoryClaimRecord],
        scope: StorySpoilerScope,
    ) -> DatabaseResult<()> {
        for chunk in claims.chunks_mut(256) {
            let ids: Vec<_> = chunk.iter().map(|c| c.id).collect();
            let mut by_id = self.evidence_batch(&ids, scope)?;
            for claim in chunk {
                claim.evidence = by_id.remove(&claim.id).unwrap_or_default();
            }
        }
        Ok(())
    }

    /// Internal input to watched-dialogue validation, never a response. Include
    /// every normalized title collision (even claims without a witness). The
    /// host must check *all* evidence before deciding whether a title is unique.
    pub fn load_witness_archive(
        &self,
        series: &str,
        ids: &HashSet<i64>,
    ) -> DatabaseResult<StoryArchiveSnapshot> {
        self.load_matching_claim_archive(series, |id, _| ids.contains(&id))
    }

    /// Load only claims matched by `include` plus all normalized title
    /// collisions, with batched evidence and full entity visibility inputs.
    pub fn load_matching_claim_archive(
        &self,
        series: &str,
        include: impl Fn(i64, &str) -> bool,
    ) -> DatabaseResult<StoryArchiveSnapshot> {
        let read = |e| map_read_error("read witness titles", e);
        let tx = self.connection.unchecked_transaction().map_err(read)?;
        let selected = {
            let mut stmt = tx
                .prepare("SELECT id, title FROM story_claims WHERE series_stable_id = ?1")
                .map_err(read)?;
            let mut rows = stmt.query([series]).map_err(read)?;
            let mut labels = Vec::new();
            let mut wanted = HashSet::new();
            while let Some(row) = rows.next().map_err(read)? {
                let id: i64 = row.get(0).map_err(read)?;
                let title = row.get::<_, String>(1).map_err(read)?;
                let key = normalize_story_key(&title);
                if include(id, &title) {
                    wanted.insert(key.clone());
                }
                labels.push((id, key));
            }
            labels
                .into_iter()
                .filter_map(|(id, key)| wanted.contains(&key).then_some(id))
                .collect::<Vec<_>>()
        };
        if selected.is_empty() {
            tx.commit().map_err(read)?;
            return Ok(StoryArchiveSnapshot {
                entities: Vec::new(),
                claims: Vec::new(),
                indexed_subtitle_episodes: 0,
                analyzed_chapter_episodes: 0,
            });
        }
        let snapshot = self.archive_rows(series, StorySpoilerScope::FullSeries, Some(&selected))?;
        tx.commit().map_err(read)?;
        Ok(snapshot)
    }

    /// Load dated character entities and their optional dated aliases for
    /// host-side watch-coverage filtering and ambiguity checks.
    pub fn load_watched_character_aliases(
        &self,
        series: &str,
    ) -> DatabaseResult<Vec<WatchedCharacterAliasRow>> {
        let read = |e| map_read_error("read watched character aliases", e);
        let mut stmt = self
            .connection
            .prepare(
                "SELECT e.id, e.display_name,
                        e.first_seen_season, e.first_seen_episode, e.first_seen_ms,
                        a.id, a.alias,
                        a.revealed_season, a.revealed_episode, a.revealed_ms
                 FROM story_entities e
                 LEFT JOIN story_entity_aliases a
                   ON a.entity_id = e.id AND a.series_stable_id = e.series_stable_id
                 WHERE e.series_stable_id = ?1
                   AND e.kind = 'character'
                   AND e.first_seen_season IS NOT NULL
                   AND e.first_seen_episode IS NOT NULL
                   AND e.first_seen_ms IS NOT NULL
                 ORDER BY e.id ASC, a.id ASC",
            )
            .map_err(read)?;
        let rows = stmt
            .query_map([series], |row| {
                Ok(WatchedCharacterAliasRow {
                    entity_id: row.get(0)?,
                    display_name: row.get(1)?,
                    first_seen_season: u32::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                    first_seen_episode: u32::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    first_seen_ms: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                    alias_id: row.get(5)?,
                    alias: row.get(6)?,
                    revealed_season: row
                        .get::<_, Option<i64>>(7)?
                        .and_then(|v| u32::try_from(v).ok()),
                    revealed_episode: row
                        .get::<_, Option<i64>>(8)?
                        .and_then(|v| u32::try_from(v).ok()),
                    revealed_ms: row
                        .get::<_, Option<i64>>(9)?
                        .and_then(|v| u64::try_from(v).ok()),
                })
            })
            .map_err(read)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(read)
    }

    /// Load the full spoiler-filtered archive snapshot for the desktop 「剧情档案」 view.
    pub fn load_story_archive(
        &self,
        series_stable_id: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<StoryArchiveSnapshot> {
        self.archive_rows(series_stable_id, scope, None)
    }

    fn archive_rows(
        &self,
        series_stable_id: &str,
        scope: StorySpoilerScope,
        selected: Option<&[i64]>,
    ) -> DatabaseResult<StoryArchiveSnapshot> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);

        let summary = if selected.is_some() {
            "NULL"
        } else {
            "e.summary"
        };
        let entity_sql = format!(
            "SELECT e.id, e.kind, e.display_name, {summary},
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
            .map_err(|error| map_read_error("prepare archive entities query", error))?;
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
            .map_err(|error| map_read_error("query archive entities", error))?;
        let mut entities = Vec::new();
        for row in entity_rows {
            entities.push(row.map_err(|error| map_read_error("read archive entity", error))?);
        }

        let mut aliases_by_entity: HashMap<i64, Vec<String>> = HashMap::new();
        if selected.is_none() {
            let alias_sql = format!(
                "SELECT a.entity_id, a.alias
                 FROM story_entity_aliases a
                 WHERE a.series_stable_id = ?1 AND {ALIAS_SPOILER_WHERE_SQL}
                 ORDER BY a.id ASC"
            );
            let mut alias_stmt = self
                .connection
                .prepare(&alias_sql)
                .map_err(|error| map_read_error("prepare archive aliases query", error))?;
            let alias_rows = alias_stmt
                .query_map(
                    params![series_stable_id, mode, max_s, max_e, max_ms],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
                )
                .map_err(|error| map_read_error("query archive aliases", error))?;
            for row in alias_rows {
                let (entity_id, alias) =
                    row.map_err(|error| map_read_error("read archive alias", error))?;
                aliases_by_entity.entry(entity_id).or_default().push(alias);
            }
        }

        let mut entity_name_by_id: HashMap<i64, String> = HashMap::new();
        for entity in &mut entities {
            if let Some(aliases) = aliases_by_entity.remove(&entity.id) {
                entity.aliases = aliases;
            }
            entity_name_by_id.insert(entity.id, entity.display_name.clone());
        }

        let claim_sql = format!(
            "SELECT c.id, c.kind, c.epistemic, c.status,
                    c.subject_entity_id, c.object_entity_id, c.predicate,
                    c.title, c.summary,
                    c.revealed_season, c.revealed_episode, c.revealed_ms,
                    c.occurred_season, c.occurred_episode, c.occurred_ms,
                    c.confidence, c.source_agent
             FROM story_claims c
             WHERE c.series_stable_id = ?1 AND {CLAIM_SPOILER_WHERE_SQL}
               AND (?6 IS NULL OR c.id IN (SELECT value FROM json_each(?6)))
             ORDER BY c.revealed_season DESC, c.revealed_episode DESC, c.revealed_ms DESC, c.id DESC"
        );
        let mut claim_stmt = self
            .connection
            .prepare(&claim_sql)
            .map_err(|error| map_read_error("prepare archive claims query", error))?;
        let selection = selected.map(|ids| serde_json::json!(ids).to_string());
        let claim_rows = claim_stmt
            .query_map(
                params![series_stable_id, mode, max_s, max_e, max_ms, selection],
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
            .map_err(|error| map_read_error("query archive claims", error))?;

        let mut claims = Vec::new();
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
            ) = row.map_err(|error| map_read_error("read archive claim", error))?;
            let subject_name = subject_id.and_then(|eid| entity_name_by_id.get(&eid).cloned());
            let object_name = object_id.and_then(|eid| entity_name_by_id.get(&eid).cloned());
            claims.push(StoryClaimRecord {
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
                evidence: Vec::new(),
            });
        }

        self.populate_evidence(&mut claims, scope)?;
        let (indexed_subtitle_episodes, analyzed_chapter_episodes) = if selected.is_some() {
            (0, 0)
        } else {
            (
                self.count_indexed_subtitle_episodes(series_stable_id, scope)?,
                self.count_analyzed_chapter_episodes(series_stable_id, scope)?,
            )
        };

        Ok(StoryArchiveSnapshot {
            entities,
            claims,
            indexed_subtitle_episodes,
            analyzed_chapter_episodes,
        })
    }

    fn user_update_story_claim(
        &self,
        series_stable_id: &str,
        claim_id: i64,
        update: &UserStoryClaimUpdate,
    ) -> DatabaseResult<StoryClaimRecord> {
        let title = validate_chars_bound(
            &update.title,
            MAX_TITLE_CHARS,
            "剧情记忆标题不能为空",
            "剧情记忆标题过长，无法保存",
        )?;
        let summary = validate_chars_bound(
            &update.summary,
            MAX_SUMMARY_CHARS,
            "剧情记忆摘要不能为空",
            "剧情记忆摘要过长，无法保存",
        )?;
        let status = update.status.trim().to_ascii_lowercase();
        if !VALID_CLAIM_STATUSES.contains(&status.as_str()) {
            return Err(DatabaseError::invalid_input(
                "剧情记忆状态仅支持 active、confirmed、disputed、resolved 或 superseded",
            ));
        }
        let predicate = validate_optional_bound(
            update.predicate.as_deref(),
            MAX_PREDICATE_CHARS,
            "关系谓词过长，无法保存",
        )?;
        let ts = now_ms();
        let changed = self
            .connection
            .execute(
                "UPDATE story_claims
                 SET title = ?1,
                     summary = ?2,
                     status = ?3,
                     predicate = ?4,
                     confidence = 1.0,
                     source_agent = ?5,
                     updated_at_ms = ?6
                 WHERE id = ?7 AND series_stable_id = ?8",
                params![
                    title,
                    summary,
                    status,
                    predicate,
                    USER_SOURCE_TAG,
                    ts,
                    claim_id,
                    series_stable_id
                ],
            )
            .map_err(|error| map_write_error("user update story claim", error))?;
        if changed == 0 {
            return Err(DatabaseError::invalid_input("未找到对应的剧情记忆条目"));
        }

        let row = self
            .connection
            .query_row(
                "SELECT c.id, c.kind, c.epistemic, c.status,
                        se.display_name, oe.display_name, c.predicate,
                        c.title, c.summary,
                        c.revealed_season, c.revealed_episode, c.revealed_ms,
                        c.occurred_season, c.occurred_episode, c.occurred_ms,
                        c.confidence, c.source_agent
                 FROM story_claims c
                 LEFT JOIN story_entities se ON se.id = c.subject_entity_id
                 LEFT JOIN story_entities oe ON oe.id = c.object_entity_id
                 WHERE c.id = ?1 AND c.series_stable_id = ?2",
                params![claim_id, series_stable_id],
                |row| {
                    Ok(StoryClaimRecord {
                        id: row.get(0)?,
                        kind: row.get(1)?,
                        epistemic: row.get(2)?,
                        status: row.get(3)?,
                        subject_name: row.get(4)?,
                        object_name: row.get(5)?,
                        predicate: row.get(6)?,
                        title: row.get(7)?,
                        summary: row.get(8)?,
                        revealed_season: u32::try_from(row.get::<_, i64>(9)?).unwrap_or(0),
                        revealed_episode: u32::try_from(row.get::<_, i64>(10)?).unwrap_or(0),
                        revealed_ms: u64::try_from(row.get::<_, i64>(11)?).unwrap_or(0),
                        occurred_season: row
                            .get::<_, Option<i64>>(12)?
                            .and_then(|v| u32::try_from(v).ok()),
                        occurred_episode: row
                            .get::<_, Option<i64>>(13)?
                            .and_then(|v| u32::try_from(v).ok()),
                        occurred_ms: row
                            .get::<_, Option<i64>>(14)?
                            .and_then(|v| u64::try_from(v).ok()),
                        confidence: row.get(15)?,
                        source_agent: row.get(16)?,
                        evidence: Vec::new(),
                    })
                },
            )
            .map_err(|error| map_read_error("read updated story claim", error))?;
        let evidence = self
            .evidence_batch(&[claim_id], StorySpoilerScope::FullSeries)?
            .remove(&claim_id)
            .unwrap_or_default();
        Ok(StoryClaimRecord { evidence, ..row })
    }

    fn user_delete_story_claim(
        &self,
        series_stable_id: &str,
        claim_id: i64,
    ) -> DatabaseResult<bool> {
        let owns: bool = self
            .connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM story_claims
                    WHERE id = ?1 AND series_stable_id = ?2
                 )",
                params![claim_id, series_stable_id],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("check story claim ownership", error))?;
        if !owns {
            return Ok(false);
        }
        self.connection
            .execute(
                "DELETE FROM story_evidence WHERE claim_id = ?1",
                params![claim_id],
            )
            .map_err(|error| map_write_error("delete story claim evidence", error))?;
        let deleted = self
            .connection
            .execute(
                "DELETE FROM story_claims WHERE id = ?1 AND series_stable_id = ?2",
                params![claim_id, series_stable_id],
            )
            .map_err(|error| map_write_error("delete story claim", error))?;
        Ok(deleted > 0)
    }

    fn user_update_story_entity(
        &self,
        series_stable_id: &str,
        entity_id: i64,
        update: &UserStoryEntityUpdate,
    ) -> DatabaseResult<StoryEntityRecord> {
        let display_name = validate_chars_bound(
            &update.display_name,
            MAX_NAME_CHARS,
            "实体名称不能为空",
            "实体名称过长，无法保存",
        )?;
        let kind = update.kind.trim().to_ascii_lowercase();
        if !VALID_ENTITY_KINDS.contains(&kind.as_str()) {
            return Err(DatabaseError::invalid_input(
                "实体类型仅支持 character、org、place、item 或 concept",
            ));
        }
        let summary = validate_optional_bound(
            update.summary.as_deref(),
            MAX_SUMMARY_CHARS,
            "实体简介过长，无法保存",
        )?;
        let canonical_key = normalize_story_key(&display_name);
        if canonical_key.is_empty() {
            return Err(DatabaseError::invalid_input("实体名称不能为空"));
        }
        let conflict: Option<i64> = self
            .connection
            .query_row(
                "SELECT id FROM story_entities
                 WHERE series_stable_id = ?1 AND canonical_key = ?2 AND id != ?3",
                params![series_stable_id, canonical_key, entity_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("check entity rename conflict", error))?;
        if conflict.is_some() {
            return Err(DatabaseError::invalid_input("当前剧集已存在同名档案条目"));
        }
        let ts = now_ms();
        let changed = self
            .connection
            .execute(
                "UPDATE story_entities
                 SET display_name = ?1,
                     canonical_key = ?2,
                     kind = ?3,
                     summary = ?4,
                     source = ?5,
                     updated_at_ms = ?6
                 WHERE id = ?7 AND series_stable_id = ?8",
                params![
                    display_name,
                    canonical_key,
                    kind,
                    summary,
                    USER_SOURCE_TAG,
                    ts,
                    entity_id,
                    series_stable_id
                ],
            )
            .map_err(|error| map_write_error("user update story entity", error))?;
        if changed == 0 {
            return Err(DatabaseError::invalid_input("未找到对应的人物或实体档案"));
        }

        let mut entity = self
            .connection
            .query_row(
                "SELECT id, kind, display_name, summary,
                        first_seen_season, first_seen_episode, first_seen_ms, source
                 FROM story_entities
                 WHERE id = ?1 AND series_stable_id = ?2",
                params![entity_id, series_stable_id],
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
            .map_err(|error| map_read_error("read updated story entity", error))?;

        let mut alias_stmt = self
            .connection
            .prepare(
                "SELECT alias FROM story_entity_aliases
                 WHERE entity_id = ?1 ORDER BY id ASC",
            )
            .map_err(|error| map_read_error("prepare updated entity aliases", error))?;
        let rows = alias_stmt
            .query_map(params![entity_id], |row| row.get::<_, String>(0))
            .map_err(|error| map_read_error("query updated entity aliases", error))?;
        for row in rows {
            entity
                .aliases
                .push(row.map_err(|error| map_read_error("read updated entity alias", error))?);
        }
        Ok(entity)
    }

    fn user_delete_story_entity(
        &self,
        series_stable_id: &str,
        entity_id: i64,
    ) -> DatabaseResult<bool> {
        let owns: bool = self
            .connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM story_entities
                    WHERE id = ?1 AND series_stable_id = ?2
                 )",
                params![entity_id, series_stable_id],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("check story entity ownership", error))?;
        if !owns {
            return Ok(false);
        }
        self.connection
            .execute(
                "DELETE FROM story_entity_aliases WHERE entity_id = ?1",
                params![entity_id],
            )
            .map_err(|error| map_write_error("delete story entity aliases", error))?;
        let deleted = self
            .connection
            .execute(
                "DELETE FROM story_entities WHERE id = ?1 AND series_stable_id = ?2",
                params![entity_id, series_stable_id],
            )
            .map_err(|error| map_write_error("delete story entity", error))?;
        Ok(deleted > 0)
    }

    fn clear_story_memory(
        &self,
        series_stable_id: &str,
        episode: Option<(u32, u32)>,
    ) -> DatabaseResult<StoryClearReport> {
        self.discard_backfill(series_stable_id, episode, None)?;
        let (season, number) = episode.unzip();
        self.connection
            .execute(
                "DELETE FROM story_analysis_lines WHERE series_stable_id=?1
             AND (?2 IS NULL OR (season_number=?2 AND episode_number=?3))",
                params![series_stable_id, season, number],
            )
            .map_err(|e| map_write_error("clear story analysis receipts", e))?;
        self.connection
            .execute(
                "UPDATE subtitle_assets SET analyzed_ms=NULL WHERE series_stable_id=?1
             AND (?2 IS NULL OR (season_number=?2 AND episode_number=?3))",
                params![series_stable_id, season, number],
            )
            .map_err(|e| map_write_error("invalidate subtitle analysis", e))?;
        if let Some((season, ep)) = episode {
            self.connection
                .execute(
                    "DELETE FROM story_character_knowledge WHERE season=?2 AND episode=?3
                 AND claim_id IN (SELECT id FROM story_claims WHERE series_stable_id=?1)",
                    params![series_stable_id, season, ep],
                )
                .map_err(|e| map_write_error("clear episode knowledge", e))?;
            self.connection
                .execute(
                    "DELETE FROM story_evidence
                     WHERE claim_id IN (
                         SELECT id FROM story_claims
                         WHERE series_stable_id = ?1
                           AND revealed_season = ?2
                           AND revealed_episode = ?3
                     )",
                    params![series_stable_id, i64::from(season), i64::from(ep)],
                )
                .map_err(|error| map_write_error("clear episode story evidence", error))?;
            let claims_deleted = self
                .connection
                .execute(
                    "DELETE FROM story_claims
                     WHERE series_stable_id = ?1
                       AND revealed_season = ?2
                       AND revealed_episode = ?3",
                    params![series_stable_id, i64::from(season), i64::from(ep)],
                )
                .map_err(|error| map_write_error("clear episode story claims", error))?;
            return Ok(StoryClearReport {
                claims_deleted,
                entities_deleted: 0,
            });
        }

        self.connection
            .execute(
                "DELETE FROM story_evidence
                 WHERE claim_id IN (
                     SELECT id FROM story_claims WHERE series_stable_id = ?1
                 )",
                params![series_stable_id],
            )
            .map_err(|error| map_write_error("clear series story evidence", error))?;
        let claims_deleted = self
            .connection
            .execute(
                "DELETE FROM story_claims WHERE series_stable_id = ?1",
                params![series_stable_id],
            )
            .map_err(|error| map_write_error("clear series story claims", error))?;
        self.connection
            .execute(
                "DELETE FROM story_entity_aliases WHERE series_stable_id = ?1",
                params![series_stable_id],
            )
            .map_err(|error| map_write_error("clear series story aliases", error))?;
        let entities_deleted = self
            .connection
            .execute(
                "DELETE FROM story_entities WHERE series_stable_id = ?1",
                params![series_stable_id],
            )
            .map_err(|error| map_write_error("clear series story entities", error))?;
        Ok(StoryClearReport {
            claims_deleted,
            entities_deleted,
        })
    }
}

#[cfg(test)]
mod tests {
    mod conflicts;
    use super::*;
    use crate::database::schema::{
        MIGRATION_1_SQL, MIGRATION_3_SQL, MIGRATION_4_SQL, MIGRATION_5_SQL, MIGRATION_6_SQL,
        MIGRATION_7_SQL,
    };
    use crate::database::{NewChapter, NewEpisode, NewSeries};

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
    fn long_series_keeps_earliest_moments_and_respects_scope() {
        let mut db = Database::open_in_memory().unwrap();
        let claims = (1..=501)
            .map(|n| {
                observed_claim(
                    "event",
                    None,
                    None,
                    None,
                    &format!("事件{n}"),
                    "剧情",
                    (1, n, 1000),
                )
            })
            .collect::<Vec<_>>();
        for batch in claims.chunks(20) {
            db.record_story_memory("show", &[], batch).unwrap();
        }
        let all = db
            .repository()
            .load_story_archive("show", StorySpoilerScope::FullSeries)
            .unwrap();
        assert_eq!(all.claims.len(), 501);
        for claim in &all.claims {
            assert_eq!(claim.evidence.len(), 1);
            assert_eq!(claim.evidence[0].episode, claim.revealed_episode);
        }
        let chosen = &all.claims[256];
        let subset = db
            .repository()
            .load_witness_archive("show", &HashSet::from([chosen.id]))
            .unwrap();
        assert_eq!(subset.claims.len(), 1);
        assert_eq!(subset.claims[0].id, chosen.id);
        assert_eq!(subset.claims[0].evidence, chosen.evidence);
        let first = db
            .repository()
            .load_story_archive(
                "show",
                StorySpoilerScope::UpToEpisode {
                    season: 1,
                    episode: 1,
                },
            )
            .unwrap();
        assert_eq!(first.claims.len(), 1);
        assert_eq!(first.claims[0].title, "事件1");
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
    fn shared_aliases_stay_disambiguated_and_alias_reveals_respect_spoiler_scope() {
        let mut db = Database::open_in_memory().expect("open db");
        let report = db
            .record_story_memory_batch(
                "tmdb:tv:900",
                &[
                    StoryEntityInput {
                        name: "陈父".into(),
                        kind: "character".into(),
                        aliases: vec![
                            StoryAliasInput::plain("陈总"),
                            StoryAliasInput::revealed("幕后操盘手", 1, 18, 60_000),
                        ],
                        summary: Some("集团创始人".into()),
                        first_seen_season: Some(1),
                        first_seen_episode: Some(1),
                        first_seen_ms: Some(10_000),
                        source: "chat".into(),
                    },
                    StoryEntityInput {
                        name: "陈子".into(),
                        kind: "character".into(),
                        aliases: vec![StoryAliasInput::plain("陈总")],
                        summary: Some("继承人".into()),
                        first_seen_season: Some(1),
                        first_seen_episode: Some(1),
                        first_seen_ms: Some(20_000),
                        source: "chat".into(),
                    },
                ],
                &[observed_claim(
                    "event",
                    Some("陈总"),
                    None,
                    None,
                    "在董事会发火",
                    "会议中陈总拍桌离席。",
                    (1, 3, 15_000),
                )],
            )
            .expect("batch write");

        assert_eq!(report.accepted_count(), 3);
        assert_eq!(report.rejected_count(), 0);
        // Ambiguous subject "陈总" triggers a warning instead of false attribution
        assert!(!report.claim_results[0].warnings.is_empty());

        // Query at Ep 5: sees both candidates under ambiguous alias "陈总",
        // and does NOT leak Ep 18 secret alias "幕后操盘手"!
        let ep5 = db
            .repository()
            .query_story_memory(
                "tmdb:tv:900",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec!["陈总".into()],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 5,
                        position_ms: 0,
                    },
                    limit: 20,
                },
            )
            .expect("ep5 query");
        assert_eq!(ep5.entities.len(), 2);
        assert_eq!(ep5.ambiguous_aliases.len(), 1);
        assert_eq!(ep5.ambiguous_aliases[0].candidates.len(), 2);
        assert!(!ep5
            .entities
            .iter()
            .flat_map(|e| e.aliases.iter())
            .any(|a| a == "幕后操盘手"));

        // Query at Ep 18: secret alias "幕后操盘手" is now visible
        let ep18 = db
            .repository()
            .query_story_memory(
                "tmdb:tv:900",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec!["幕后操盘手".into()],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 20,
                },
            )
            .expect("ep18 query");
        assert_eq!(ep18.entities.len(), 1);
        assert_eq!(ep18.entities[0].display_name, "陈父");
    }

    #[test]
    fn same_episode_events_in_distinct_time_buckets_stay_separate_and_batch_isolates_failures() {
        let mut db = Database::open_in_memory().expect("open db");
        let early = observed_claim(
            "event",
            Some("林远"),
            Some("父亲"),
            Some("争吵"),
            "父子争吵",
            "05:20 因工作理念争吵。",
            (1, 5, 320_000),
        );
        let late = observed_claim(
            "event",
            Some("林远"),
            Some("父亲"),
            Some("争吵"),
            "父子争吵",
            "32:15 因旧信件再次争吵。",
            (1, 5, 1_935_000),
        );
        let mut invalid = observed_claim(
            "fact",
            Some("林远"),
            None,
            None,
            "无效缺证据",
            "应被单条拒绝",
            (1, 5, 400_000),
        );
        invalid.evidence.clear();
        let mut disputed = observed_claim(
            "fact",
            Some("林远"),
            None,
            None,
            "信件笔迹存疑",
            "笔迹真伪存在争议。",
            (1, 5, 1_940_000),
        );
        disputed.status = "disputed".into();

        let report = db
            .record_story_memory_batch("tmdb:tv:901", &[], &[early, invalid, late, disputed])
            .expect("batch");
        assert_eq!(report.accepted_count(), 3);
        assert_eq!(report.rejected_count(), 1);
        assert!(!report.claim_results[1].accepted);

        let result = db
            .repository()
            .query_story_memory(
                "tmdb:tv:901",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 20,
                },
            )
            .expect("query");
        assert_eq!(result.claims.len(), 3);
        assert!(result.claims.iter().any(|c| c.status == "disputed"));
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
                StoryClaimInput {
                    kind: "reveal".into(),
                    epistemic: "observed".into(),
                    status: "confirmed".into(),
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
    fn v7_story_memory_migrates_cleanly_without_data_loss() {
        let conn = rusqlite::Connection::open_in_memory().expect("open");
        conn.pragma_update(None, "foreign_keys", "ON").expect("fk");
        conn.execute_batch(MIGRATION_1_SQL).expect("m1");
        conn.execute_batch("ALTER TABLE agent_tasks ADD COLUMN output_json TEXT;")
            .expect("m2");
        conn.execute_batch(MIGRATION_3_SQL).expect("m3");
        conn.execute_batch(MIGRATION_4_SQL).expect("m4");
        conn.execute_batch(MIGRATION_5_SQL).expect("m5");
        conn.execute_batch(MIGRATION_6_SQL).expect("m6");
        conn.execute_batch(MIGRATION_7_SQL).expect("m7");
        conn.execute_batch(
            "CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at_ms INTEGER NOT NULL);
             INSERT INTO schema_migrations(version, applied_at_ms)
             VALUES (1,1),(2,1),(3,1),(4,1),(5,1),(6,1),(7,1);",
        )
        .expect("migrations");
        conn.execute(
            "INSERT INTO story_entities(series_stable_id, kind, canonical_key, display_name, source, created_at_ms, updated_at_ms)
             VALUES ('tmdb:tv:5', 'character', '林远', '林远', 'chat', 1, 1)",
            [],
        )
        .expect("entity");
        let eid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO story_entity_aliases(series_stable_id, entity_id, alias, alias_key, source, created_at_ms)
             VALUES ('tmdb:tv:5', ?1, '小林', '小林', 'chat', 1)",
            params![eid],
        )
        .expect("alias");
        conn.execute(
            "INSERT INTO story_claims(
                series_stable_id, kind, epistemic, status, subject_entity_id,
                title, summary, dedupe_key, revealed_season, revealed_episode, revealed_ms,
                confidence, source_agent, created_at_ms, updated_at_ms
             ) VALUES ('tmdb:tv:5', 'event', 'observed', 'active', ?1, '旧案', '摘要', 'k1', 1, 1, 1000, 0.9, 'chat', 1, 1)",
            params![eid],
        )
        .expect("claim");
        let cid = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO story_evidence(claim_id, season_number, episode_number, start_ms, media_type, created_at_ms)
             VALUES (?1, 1, 1, 1000, 'subtitle', 1)",
            params![cid],
        )
        .expect("evidence");

        let mut db = Database { connection: conn };
        db.migrate().expect("migrate v7");
        assert_eq!(
            db.schema_version().expect("version"),
            super::super::CURRENT_SCHEMA_VERSION
        );
        let fk_errors: i64 = db
            .connection
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
                r.get(0)
            })
            .expect("fk check");
        assert_eq!(fk_errors, 0);

        let res = db
            .repository()
            .query_story_memory(
                "tmdb:tv:5",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec!["小林".into()],
                    kinds: vec![],
                    scope: StorySpoilerScope::FullSeries,
                    limit: 10,
                },
            )
            .expect("query migrated");
        assert_eq!(res.entities.len(), 1);
        assert_eq!(res.claims.len(), 1);
        assert_eq!(res.claims[0].evidence.len(), 1);
    }

    #[test]
    fn chapter_summaries_and_coverage_respect_spoiler_scope() {
        let db = Database::open_in_memory().expect("open");
        let repo = db.repository();
        let series_id = repo
            .insert_series(&NewSeries::new("tmdb:tv:42", "Demo", "tmdb"))
            .expect("series");
        let mut ep1_in = NewEpisode::new(series_id, "s01e01", "tmdb");
        ep1_in.season_number = Some(1);
        ep1_in.episode_number = Some(1);
        let ep1 = repo.insert_episode(&ep1_in).expect("ep1");
        let mut ep2_in = NewEpisode::new(series_id, "s01e02", "tmdb");
        ep2_in.season_number = Some(1);
        ep2_in.episode_number = Some(2);
        let ep2 = repo.insert_episode(&ep2_in).expect("ep2");

        let mut ch1 = NewChapter::new(ep1, "c1", 0, 30_000, "agent");
        ch1.title = Some("雨夜开端".into());
        ch1.mainline = Some("林远收到神秘信件".into());
        ch1.status = "published".into();
        repo.insert_chapter(&ch1).expect("ch1");

        let mut ch2 = NewChapter::new(ep2, "c2", 0, 30_000, "agent");
        ch2.title = Some("第二集揭秘".into());
        ch2.mainline = Some("揭晓幕后真凶".into());
        ch2.status = "published".into();
        repo.insert_chapter(&ch2).expect("ch2");

        let mid_chapter = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 1,
            position_ms: 15_000,
        };
        assert!(repo
            .list_series_chapters_in_scope("tmdb:tv:42", mid_chapter, None, 10)
            .expect("mid-chapter query")
            .is_empty());
        assert_eq!(
            repo.count_analyzed_chapter_episodes("tmdb:tv:42", mid_chapter)
                .expect("mid-chapter count"),
            0
        );
        let ep1_scope = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 1,
            position_ms: 30_000,
        };
        let visible = repo
            .list_series_chapters_in_scope("tmdb:tv:42", ep1_scope, None, 10)
            .expect("ep1 chapters");
        assert_eq!(visible.len(), 1);
        assert_eq!(visible[0].title.as_deref(), Some("雨夜开端"));
        assert_eq!(
            repo.count_analyzed_chapter_episodes("tmdb:tv:42", ep1_scope)
                .expect("ep1 count"),
            1
        );
        assert_eq!(
            repo.count_analyzed_chapter_episodes("tmdb:tv:42", StorySpoilerScope::FullSeries)
                .expect("full count"),
            2
        );
    }

    #[test]
    fn late_same_episode_updates_and_inferred_writes_never_spoil_or_overwrite_observed_facts() {
        let mut db = Database::open_in_memory().expect("open db");
        // 05:00 milestone + initial neutral entity bio
        db.record_story_memory(
            "tmdb:tv:500",
            &[StoryEntityInput {
                name: "司机".into(),
                kind: "character".into(),
                aliases: vec![],
                summary: Some("接送主角的普通司机".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(10_000),
                source: "chat".into(),
            }],
            &[observed_claim(
                "foreshadow",
                Some("林远"),
                None,
                None,
                "神秘信件",
                "05:00 林远发现一封没有署名的神秘信件。",
                (1, 1, 300_000),
            )],
        )
        .expect("05:00 write");

        // 35:00 late-in-same-episode reveal + attempt to overwrite entity bio with twist
        db.record_story_memory(
            "tmdb:tv:500",
            &[StoryEntityInput {
                name: "司机".into(),
                kind: "character".into(),
                aliases: vec![],
                summary: Some("原来是幕后主使！".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(2_100_000),
                source: "chat".into(),
            }],
            &[observed_claim(
                "foreshadow",
                Some("林远"),
                None,
                None,
                "神秘信件",
                "35:00 确认神秘信件来自幕后主使。",
                (1, 1, 2_100_000),
            )],
        )
        .expect("35:00 write");

        // Attempt to downgrade 05:00 observed claim via an inferred claim in the same bucket
        db.record_story_memory(
            "tmdb:tv:500",
            &[],
            &[StoryClaimInput {
                kind: "foreshadow".into(),
                epistemic: "inferred".into(),
                status: "disputed".into(),
                subject_name: Some("林远".into()),
                object_name: None,
                predicate: None,
                title: "神秘信件".into(),
                summary: "瞎猜的推断内容不应覆盖已观察事实".into(),
                revealed_season: 1,
                revealed_episode: 1,
                revealed_ms: 305_000,
                occurred_season: None,
                occurred_episode: None,
                occurred_ms: None,
                confidence: 0.3,
                source_agent: "chat".into(),
                evidence: vec![],
            }],
        )
        .expect("inferred conflict write");

        // Re-watching Ep 1 at 06:00 (360_000ms):
        // 1. Entity bio MUST stay neutral ("接送主角的普通司机"), NEVER "幕后主使"
        // 2. Claim MUST stay 05:00 observed summary, NEVER overwritten by 35:00 twist or inferred guess!
        let at_6min = db
            .repository()
            .query_story_memory(
                "tmdb:tv:500",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 1,
                        position_ms: 360_000,
                    },
                    limit: 20,
                },
            )
            .expect("6min query");
        let driver = at_6min
            .entities
            .iter()
            .find(|e| e.display_name == "司机")
            .expect("driver");
        assert_eq!(driver.summary.as_deref(), Some("接送主角的普通司机"));
        assert_eq!(at_6min.claims.len(), 1);
        assert!(at_6min.claims[0].summary.contains("05:00"));
        assert!(!at_6min.claims[0].summary.contains("幕后主使"));
        assert!(!at_6min.claims[0].summary.contains("瞎猜"));
        assert_eq!(at_6min.claims[0].status, "active");

        // Reject observed claim whose revealed coordinate is earlier than its supporting evidence
        let backdated_err = db
            .record_story_memory(
                "tmdb:tv:500",
                &[],
                &[StoryClaimInput {
                    kind: "reveal".into(),
                    epistemic: "observed".into(),
                    status: "active".into(),
                    subject_name: Some("司机".into()),
                    object_name: None,
                    predicate: None,
                    title: "倒填揭晓时间".into(),
                    summary: "用第5集证据标成第1集揭晓".into(),
                    revealed_season: 1,
                    revealed_episode: 1,
                    revealed_ms: 10_000,
                    occurred_season: None,
                    occurred_episode: None,
                    occurred_ms: None,
                    confidence: 0.9,
                    source_agent: "chat".into(),
                    evidence: vec![StoryEvidenceInput {
                        season: 1,
                        episode: 5,
                        start_ms: 60_000,
                        end_ms: Some(65_000),
                        quote: Some("第5集台词".into()),
                        media_type: "subtitle".into(),
                    }],
                }],
            )
            .expect_err("backdated observed claim must fail");
        assert!(backdated_err.message.contains("不能早于"));
    }

    #[test]
    fn same_bucket_later_update_versions_instead_of_erasing_earlier_milestone() {
        let mut db = Database::open_in_memory().expect("open db");
        // Both 05:10 (310_000ms) and 08:00 (480_000ms) land in 5-minute bucket 1!
        db.record_story_memory(
            "tmdb:tv:ver",
            &[],
            &[observed_claim(
                "foreshadow",
                Some("林远"),
                None,
                None,
                "神秘信件",
                "05:10 男主发现神秘信件。",
                (1, 1, 310_000),
            )],
        )
        .expect("05:10 write");

        db.record_story_memory(
            "tmdb:tv:ver",
            &[],
            &[observed_claim(
                "foreshadow",
                Some("林远"),
                None,
                None,
                "神秘信件",
                "08:00 男主确认寄件人身份。",
                (1, 1, 480_000),
            )],
        )
        .expect("08:00 write");

        // Repeat 08:00 write -> idempotent (still 2 versions, never 3)
        db.record_story_memory(
            "tmdb:tv:ver",
            &[],
            &[observed_claim(
                "foreshadow",
                Some("林远"),
                None,
                None,
                "神秘信件",
                "08:00 男主确认寄件人身份。",
                (1, 1, 480_000),
            )],
        )
        .expect("08:00 repeat");

        // Query at 06:00 (360_000ms): 05:10 milestone is preserved and 08:00 is hidden!
        let at_6min = db
            .repository()
            .query_story_memory(
                "tmdb:tv:ver",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 1,
                        position_ms: 360_000,
                    },
                    limit: 20,
                },
            )
            .expect("06:00 query");
        assert_eq!(at_6min.claims.len(), 1);
        assert!(at_6min.claims[0].summary.contains("05:10"));
        assert!(!at_6min.claims[0].summary.contains("寄件人"));

        // Query at 09:00 (540_000ms): both versioned milestones are visible!
        let at_9min = db
            .repository()
            .query_story_memory(
                "tmdb:tv:ver",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 1,
                        position_ms: 540_000,
                    },
                    limit: 20,
                },
            )
            .expect("09:00 query");
        assert_eq!(at_9min.claims.len(), 2);

        // Long evidence span [05:00, 07:00] must not leak before end_ms (07:00)
        db.record_story_memory(
            "tmdb:tv:span",
            &[],
            &[StoryClaimInput {
                kind: "event".into(),
                epistemic: "observed".into(),
                status: "active".into(),
                subject_name: Some("林远".into()),
                object_name: None,
                predicate: None,
                title: "长场景证据".into(),
                summary: "两分钟长镜头".into(),
                revealed_season: 1,
                revealed_episode: 1,
                revealed_ms: 300_000,
                occurred_season: Some(1),
                occurred_episode: Some(1),
                occurred_ms: Some(300_000),
                confidence: 0.9,
                source_agent: "chat".into(),
                evidence: vec![StoryEvidenceInput {
                    season: 1,
                    episode: 1,
                    start_ms: 300_000,
                    end_ms: Some(420_000),
                    quote: Some("整段场景台词".into()),
                    media_type: "video".into(),
                }],
            }],
        )
        .expect("span write");
        let mid_span = db
            .repository()
            .query_story_memory(
                "tmdb:tv:span",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 1,
                        position_ms: 360_000,
                    },
                    limit: 10,
                },
            )
            .expect("mid span query");
        assert!(mid_span.claims[0].evidence.is_empty());
    }

    #[test]
    fn user_edits_lock_against_agent_overwrites_and_management_ops_isolate_series() {
        let mut db = Database::open_in_memory().expect("open db");

        // Seed two distinct series so we can assert cross-series isolation on delete/clear.
        db.record_story_memory(
            "tmdb:tv:main",
            &[StoryEntityInput {
                name: "林远".into(),
                kind: "character".into(),
                aliases: vec![StoryAliasInput::plain("小林")],
                summary: Some("初步简介".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(10_000),
                source: "chat".into(),
            }],
            &[
                observed_claim(
                    "event",
                    Some("林远"),
                    None,
                    None,
                    "发现神秘信件",
                    "AI 初版摘要",
                    (1, 1, 310_000),
                ),
                observed_claim(
                    "foreshadow",
                    Some("林远"),
                    None,
                    None,
                    "失踪的父亲",
                    "第2集发现父亲失踪线索",
                    (1, 2, 120_000),
                ),
            ],
        )
        .expect("seed main");

        db.record_story_memory(
            "tmdb:tv:other",
            &[StoryEntityInput {
                name: "他剧角色".into(),
                kind: "character".into(),
                aliases: vec![],
                summary: Some("不受影响".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(1_000),
                source: "chat".into(),
            }],
            &[observed_claim(
                "event",
                Some("他剧角色"),
                None,
                None,
                "他剧事件",
                "不应被误删",
                (1, 1, 10_000),
            )],
        )
        .expect("seed other");

        let archive = db
            .repository()
            .load_story_archive("tmdb:tv:main", StorySpoilerScope::FullSeries)
            .expect("load archive");
        assert_eq!(archive.entities.len(), 1);
        assert_eq!(archive.claims.len(), 2);

        let entity_id = archive.entities[0].id;
        let ep1_claim = archive
            .claims
            .iter()
            .find(|c| c.title == "发现神秘信件")
            .expect("find ep1 claim");
        let ep2_claim = archive
            .claims
            .iter()
            .find(|c| c.title == "失踪的父亲")
            .expect("find ep2 claim");

        // 1. User corrects entity and claim -> both become source/source_agent = "user".
        let edited_entity = db
            .user_update_story_entity(
                "tmdb:tv:main",
                entity_id,
                &UserStoryEntityUpdate {
                    display_name: "林远".into(),
                    kind: "character".into(),
                    summary: Some("用户校对：调查旧案的记者".into()),
                },
            )
            .expect("user edit entity");
        assert_eq!(edited_entity.source, USER_SOURCE_TAG);
        assert_eq!(
            edited_entity.summary.as_deref(),
            Some("用户校对：调查旧案的记者")
        );

        let edited_claim = db
            .user_update_story_claim(
                "tmdb:tv:main",
                ep1_claim.id,
                &UserStoryClaimUpdate {
                    title: "发现神秘信件".into(),
                    summary: "用户校对：林远在旧书桌夹层找到信件".into(),
                    status: "confirmed".into(),
                    predicate: None,
                },
            )
            .expect("user edit claim");
        assert_eq!(edited_claim.source_agent, USER_SOURCE_TAG);
        assert_eq!(edited_claim.status, "confirmed");

        // 2. Subsequent automated agent writes (same bucket, even observed + later ms)
        // must NOT overwrite user-locked entity or claim, and must NOT fork a duplicate.
        db.record_story_memory(
            "tmdb:tv:main",
            &[StoryEntityInput {
                name: "林远".into(),
                kind: "character".into(),
                aliases: vec![StoryAliasInput::plain("林记者")],
                summary: Some("AI 企图覆盖的简介".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(10_000),
                source: "chapter".into(),
            }],
            &[observed_claim(
                "event",
                Some("林远"),
                None,
                None,
                "发现神秘信件",
                "AI 企图覆盖或分叉的错误摘要",
                (1, 1, 420_000),
            )],
        )
        .expect("agent write after user lock");

        let after_agent = db
            .repository()
            .load_story_archive("tmdb:tv:main", StorySpoilerScope::FullSeries)
            .expect("load after agent");
        assert_eq!(
            after_agent.entities[0].summary.as_deref(),
            Some("用户校对：调查旧案的记者")
        );
        assert!(after_agent.entities[0]
            .aliases
            .iter()
            .any(|a| a == "林记者"));
        let letter_claims: Vec<_> = after_agent
            .claims
            .iter()
            .filter(|c| c.title == "发现神秘信件")
            .collect();
        assert_eq!(letter_claims.len(), 1);
        assert_eq!(
            letter_claims[0].summary,
            "用户校对：林远在旧书桌夹层找到信件"
        );
        assert_eq!(letter_claims[0].source_agent, USER_SOURCE_TAG);

        // 3. Episode clear removes only Ep 2 claim while keeping Ep 1 and entities intact.
        let ep_clear = db
            .clear_story_memory("tmdb:tv:main", Some((1, 2)))
            .expect("clear ep2");
        assert_eq!(ep_clear.claims_deleted, 1);
        assert_eq!(ep_clear.entities_deleted, 0);
        assert!(!db
            .user_delete_story_claim("tmdb:tv:main", ep2_claim.id)
            .expect("already deleted"));

        // 4. Delete single claim & clear entire series leaves other series completely untouched.
        assert!(db
            .user_delete_story_claim("tmdb:tv:main", ep1_claim.id)
            .expect("delete ep1 claim"));
        let full_clear = db
            .clear_story_memory("tmdb:tv:main", None)
            .expect("clear full series");
        assert_eq!(full_clear.entities_deleted, 1);

        let other_archive = db
            .repository()
            .load_story_archive("tmdb:tv:other", StorySpoilerScope::FullSeries)
            .expect("other series intact");
        assert_eq!(other_archive.entities.len(), 1);
        assert_eq!(other_archive.claims.len(), 1);
    }
}
