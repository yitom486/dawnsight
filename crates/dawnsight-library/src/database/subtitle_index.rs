//! Incremental SQLite FTS5 subtitle index and spoiler-bounded cross-episode search.

use std::path::Path;

use rusqlite::{params, OptionalExtension};

use crate::model::{GroupResolution, LibraryIndex, MetadataMediaType};

use super::{
    map_read_error, map_write_error, normalized_path_key, now_ms, require_text, Database,
    DatabaseError, DatabaseResult, Repository,
};

/// Spoiler visibility ceiling enforced at the SQLite query boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorySpoilerScope {
    /// Default safe viewing scope: all episodes strictly before `(season, episode)`,
    /// plus the current episode up to `position_ms` (inclusive).
    UpToAnchor {
        season: u32,
        episode: u32,
        position_ms: u64,
    },
    /// Current episode mode: all episodes up to and including `(season, episode)`.
    UpToEpisode { season: u32, episode: u32 },
    /// Explicit full-series opt-in (only when the user explicitly requests spoilers).
    FullSeries,
}

impl StorySpoilerScope {
    /// Whether an episode `(season, episode)` has any content visible in this scope.
    pub fn includes_episode(self, season: u32, episode: u32) -> bool {
        match self {
            Self::UpToAnchor {
                season: max_s,
                episode: max_e,
                ..
            }
            | Self::UpToEpisode {
                season: max_s,
                episode: max_e,
            } => (season, episode) <= (max_s, max_e),
            Self::FullSeries => true,
        }
    }

    /// Whether a specific moment `(season, episode, position_ms)` is visible in this scope.
    pub fn allows_moment(self, season: u32, episode: u32, position_ms: u64) -> bool {
        match self {
            Self::UpToAnchor {
                season: max_s,
                episode: max_e,
                position_ms: max_ms,
            } => {
                (season, episode) < (max_s, max_e)
                    || ((season, episode) == (max_s, max_e) && position_ms <= max_ms)
            }
            Self::UpToEpisode {
                season: max_s,
                episode: max_e,
            } => (season, episode) <= (max_s, max_e),
            Self::FullSeries => true,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::UpToAnchor { .. } => "up_to_anchor",
            Self::UpToEpisode { .. } => "up_to_episode",
            Self::FullSeries => "full_series",
        }
    }

    /// Intersect a requested scope with the host-authorized maximum scope.
    ///
    /// Returns `(effective_scope, clamped)` where `clamped == true` whenever
    /// the request exceeded `max_allowed` and was narrowed back down.
    pub fn intersect(self, max_allowed: Self) -> (Self, bool) {
        match (self, max_allowed) {
            (_, Self::FullSeries) => (self, false),
            (Self::FullSeries, cap) => (cap, true),
            (
                Self::UpToEpisode {
                    season: rs,
                    episode: re,
                },
                Self::UpToEpisode {
                    season: ms,
                    episode: me,
                },
            ) => {
                if (rs, re) > (ms, me) {
                    (max_allowed, true)
                } else {
                    (self, false)
                }
            }
            (
                Self::UpToEpisode {
                    season: rs,
                    episode: re,
                },
                Self::UpToAnchor {
                    season: ms,
                    episode: me,
                    ..
                },
            ) => {
                if (rs, re) >= (ms, me) {
                    (max_allowed, true)
                } else {
                    (self, false)
                }
            }
            (
                Self::UpToAnchor {
                    season: rs,
                    episode: re,
                    ..
                },
                Self::UpToEpisode {
                    season: ms,
                    episode: me,
                },
            ) => {
                if (rs, re) > (ms, me) {
                    (max_allowed, true)
                } else {
                    (self, false)
                }
            }
            (
                Self::UpToAnchor {
                    season: rs,
                    episode: re,
                    position_ms: rms,
                },
                Self::UpToAnchor {
                    season: ms,
                    episode: me,
                    position_ms: mms,
                },
            ) => {
                if (rs, re, rms) > (ms, me, mms) {
                    (max_allowed, true)
                } else {
                    (self, false)
                }
            }
        }
    }
}

/// One normalized cue passed into the incremental subtitle indexer.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SubtitleCueInput {
    pub cue_index: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Stored metadata for an episode's active indexed subtitle track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleIndexSourceRecord {
    pub id: i64,
    pub series_stable_id: String,
    pub season_number: u32,
    pub episode_number: u32,
    pub subtitle_choice_id: String,
    pub content_hash: String,
    pub cue_count: usize,
    pub indexed_at_ms: i64,
}

/// One spoiler-filtered subtitle hit returned by cross-episode FTS5 search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleSearchHit {
    pub season: u32,
    pub episode: u32,
    pub cue_index: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// Per-episode mechanical entity hit count aggregated from indexed subtitles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntitySubtitleEpisodeHit {
    pub season: u32,
    pub episode: u32,
    pub first_seen_ms: u64,
    pub occurrences: u32,
}

/// Built-in forward grace window (4 minutes) for watch-while-chatting spoiler
/// boundaries within the current episode. Keeps `anchor_ms` as the question
/// focus while avoiding robotic mid-scene cutoffs as playback continues during
/// typing and AI analysis. Never crosses into a future episode.
pub const SPOILER_LOOKAHEAD_GRACE_MS: u64 = 4 * 60 * 1000;

/// Compute the effective within-episode spoiler cutoff timestamp from the user's
/// anchor position and optional episode duration.
pub fn spoiler_cutoff_ms(anchor_ms: u64, duration_ms: Option<u64>) -> u64 {
    let extended = anchor_ms.saturating_add(SPOILER_LOOKAHEAD_GRACE_MS);
    match duration_ms.filter(|duration| *duration > 0) {
        Some(duration) => extended.min(duration),
        None => extended,
    }
}

/// Resolve a stable series identifier usable for subtitle indexing and story memory.
///
/// Prefers authoritative TMDB IDs when matched, falls back to local library
/// group key, then online media ID, and finally a deterministic hash of the
/// normalized media path for standalone files.
pub fn resolve_series_stable_id(
    index: Option<&LibraryIndex>,
    group_key: Option<&str>,
    online_media_id: Option<&str>,
    media_path: &Path,
) -> String {
    if let (Some(index), Some(key)) = (index, group_key.map(str::trim).filter(|k| !k.is_empty())) {
        if let Some(group) = index.groups.iter().find(|group| group.key == key) {
            if let GroupResolution::Matched {
                tmdb_id,
                media_type,
            } = &group.resolution
            {
                return match media_type {
                    MetadataMediaType::Tv => format!("tmdb:tv:{tmdb_id}"),
                    MetadataMediaType::Movie => format!("tmdb:movie:{tmdb_id}"),
                };
            }
        }
    }
    if let Some(key) = group_key.map(str::trim).filter(|k| !k.is_empty()) {
        return format!("local:group:{}", key.to_ascii_lowercase());
    }
    if let Some(media_id) = online_media_id.map(str::trim).filter(|id| !id.is_empty()) {
        return format!("online:{media_id}");
    }
    let normalized = normalized_path_key(media_path);
    format!("local:file:{:016x}", fnv1a_64(normalized.as_bytes()))
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn escape_fts5_phrase(raw: &str) -> String {
    format!("\"{}\"", raw.replace('"', "\"\""))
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

// Keep FTS5 on the outer side of the loop. With an ordinary INNER JOIN
// SQLite can walk the series position index and run MATCH once per cue.
// CROSS JOIN pins the loop order while the rowid equality still selects
// exactly one original row for each candidate.
const FTS_MATCHES: &str = "subtitle_cues_fts f CROSS JOIN subtitle_cues c ON c.id = f.rowid";

const SPOILER_WHERE_SQL: &str = "(
    ?3 = 2
    OR (?3 = 1 AND (c.season_number < ?4 OR (c.season_number = ?4 AND c.episode_number <= ?5)))
    OR (?3 = 0 AND (
        c.season_number < ?4
        OR (c.season_number = ?4 AND c.episode_number < ?5)
        OR (c.season_number = ?4 AND c.episode_number = ?5 AND c.end_ms <= ?6)
    ))
)";

impl Database {
    /// Prune subtitle index sources for episodes removed from a series library
    /// (caller supplies the union of valid episodes across all roots).
    pub fn prune_stale_subtitle_sources(
        &mut self,
        series_stable_id: &str,
        valid_episodes: &[(u32, u32)],
    ) -> DatabaseResult<usize> {
        self.transaction(|repo| repo.prune_stale_subtitle_sources(series_stable_id, valid_episodes))
    }

    /// Prune stale subtitle index sources ONLY within `owned_seasons` so a
    /// single-root view (e.g. Season 1 on `D:`) never deletes episodes stored
    /// in another library root (e.g. Season 2 on `E:`).
    pub fn prune_stale_subtitle_sources_for_seasons(
        &mut self,
        series_stable_id: &str,
        owned_seasons: &[u32],
        valid_episodes: &[(u32, u32)],
    ) -> DatabaseResult<usize> {
        self.transaction(|repo| {
            repo.prune_stale_subtitle_sources_for_seasons(
                series_stable_id,
                owned_seasons,
                valid_episodes,
            )
        })
    }

    /// Atomically index or refresh one episode's subtitle cues.
    ///
    /// Returns `Ok(true)` if the index was written/updated, or `Ok(false)` when
    /// the stored `(subtitle_choice_id, content_hash)` already matches.
    pub fn sync_episode_subtitle_index(
        &mut self,
        series_stable_id: &str,
        season: u32,
        episode: u32,
        subtitle_choice_id: &str,
        content_hash: &str,
        cues: &[SubtitleCueInput],
    ) -> DatabaseResult<bool> {
        self.transaction(|repo| {
            repo.replace_episode_subtitle_index(
                series_stable_id,
                season,
                episode,
                subtitle_choice_id,
                content_hash,
                cues,
            )
        })
    }
}

impl Repository<'_> {
    pub fn get_subtitle_index_source(
        &self,
        series_stable_id: &str,
        season: u32,
        episode: u32,
    ) -> DatabaseResult<Option<SubtitleIndexSourceRecord>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        self.connection
            .query_row(
                "SELECT id, series_stable_id, season_number, episode_number,
                        subtitle_choice_id, content_hash, cue_count, indexed_at_ms
                 FROM subtitle_index_sources
                 WHERE series_stable_id = ?1 AND season_number = ?2 AND episode_number = ?3",
                params![series_stable_id, i64::from(season), i64::from(episode)],
                |row| {
                    Ok(SubtitleIndexSourceRecord {
                        id: row.get(0)?,
                        series_stable_id: row.get(1)?,
                        season_number: u32::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        episode_number: u32::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                        subtitle_choice_id: row.get(4)?,
                        content_hash: row.get(5)?,
                        cue_count: usize::try_from(row.get::<_, i64>(6)?).unwrap_or(0),
                        indexed_at_ms: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(|error| map_read_error("read subtitle index source", error))
    }

    /// Replace an episode's indexed cues when its source hash changed.
    ///
    /// Explicitly deletes old `subtitle_cues` rows so the FTS5 `AFTER DELETE`
    /// trigger always runs (SQLite `ON DELETE CASCADE` does not invoke triggers).
    pub fn replace_episode_subtitle_index(
        &self,
        series_stable_id: &str,
        season: u32,
        episode: u32,
        subtitle_choice_id: &str,
        content_hash: &str,
        cues: &[SubtitleCueInput],
    ) -> DatabaseResult<bool> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        require_text(subtitle_choice_id, "字幕轨标识不能为空")?;
        require_text(content_hash, "字幕索引指纹不能为空")?;

        if let Some(existing) = self.get_subtitle_index_source(series_stable_id, season, episode)? {
            if existing.subtitle_choice_id == subtitle_choice_id
                && existing.content_hash == content_hash
            {
                return Ok(false);
            }
            self.connection
                .execute(
                    "DELETE FROM subtitle_cues WHERE source_id = ?1",
                    params![existing.id],
                )
                .map_err(|error| map_write_error("delete old subtitle cues", error))?;
            self.connection
                .execute(
                    "UPDATE subtitle_index_sources
                     SET subtitle_choice_id = ?1, content_hash = ?2, cue_count = ?3, indexed_at_ms = ?4
                     WHERE id = ?5",
                    params![
                        subtitle_choice_id,
                        content_hash,
                        i64::try_from(cues.len()).unwrap_or(i64::MAX),
                        now_ms(),
                        existing.id,
                    ],
                )
                .map_err(|error| map_write_error("update subtitle index source", error))?;
            self.insert_subtitle_cues(existing.id, series_stable_id, season, episode, cues)?;
            return Ok(true);
        }

        self.connection
            .execute(
                "INSERT INTO subtitle_index_sources(
                    series_stable_id, season_number, episode_number,
                    subtitle_choice_id, content_hash, cue_count, indexed_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    series_stable_id,
                    i64::from(season),
                    i64::from(episode),
                    subtitle_choice_id,
                    content_hash,
                    i64::try_from(cues.len()).unwrap_or(i64::MAX),
                    now_ms(),
                ],
            )
            .map_err(|error| map_write_error("insert subtitle index source", error))?;
        let source_id = self.connection.last_insert_rowid();
        self.insert_subtitle_cues(source_id, series_stable_id, season, episode, cues)?;
        Ok(true)
    }

    fn insert_subtitle_cues(
        &self,
        source_id: i64,
        series_stable_id: &str,
        season: u32,
        episode: u32,
        cues: &[SubtitleCueInput],
    ) -> DatabaseResult<()> {
        let mut statement = self
            .connection
            .prepare(
                "INSERT INTO subtitle_cues(
                    source_id, series_stable_id, season_number, episode_number,
                    cue_index, start_ms, end_ms, text
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )
            .map_err(|error| map_write_error("prepare subtitle cue insert", error))?;

        let season_i64 = i64::from(season);
        let episode_i64 = i64::from(episode);
        for cue in cues {
            let trimmed = cue.text.trim();
            if trimmed.is_empty() {
                continue;
            }
            let start_ms = i64::try_from(cue.start_ms).unwrap_or(i64::MAX);
            let end_ms = i64::try_from(cue.end_ms.max(cue.start_ms)).unwrap_or(i64::MAX);
            statement
                .execute(params![
                    source_id,
                    series_stable_id,
                    season_i64,
                    episode_i64,
                    i64::from(cue.cue_index),
                    start_ms,
                    end_ms,
                    trimmed,
                ])
                .map_err(|error| map_write_error("insert subtitle cue", error))?;
        }
        Ok(())
    }

    /// Search indexed subtitles across a series with hard SQL spoiler enforcement.
    ///
    /// Queries of length >= 3 characters use the FTS5 `trigram` index; shorter
    /// queries (1-2 chars, common for Chinese/Korean character names like "恩雅")
    /// fall back to an exact case-insensitive substring match against `subtitle_cues`.
    pub fn search_series_subtitles(
        &self,
        series_stable_id: &str,
        query: &str,
        scope: StorySpoilerScope,
        limit: usize,
    ) -> DatabaseResult<Vec<SubtitleSearchHit>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(DatabaseError::invalid_input("字幕搜索词不能为空"));
        }
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(50);
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);

        let (sql, match_param) = if trimmed.chars().count() >= 3 {
            (
                format!(
                    "SELECT c.season_number, c.episode_number, c.cue_index,
                            c.start_ms, c.end_ms, c.text
                     FROM {FTS_MATCHES}
                     WHERE subtitle_cues_fts MATCH ?2
                       AND c.series_stable_id = ?1
                       AND {SPOILER_WHERE_SQL}
                     ORDER BY c.season_number ASC, c.episode_number ASC, c.start_ms ASC, c.id ASC
                     LIMIT ?7"
                ),
                escape_fts5_phrase(trimmed),
            )
        } else {
            (
                format!(
                    "SELECT c.season_number, c.episode_number, c.cue_index,
                            c.start_ms, c.end_ms, c.text
                     FROM subtitle_cues c
                     WHERE c.series_stable_id = ?1
                       AND INSTR(LOWER(c.text), LOWER(?2)) > 0
                       AND {SPOILER_WHERE_SQL}
                     ORDER BY c.season_number ASC, c.episode_number ASC, c.start_ms ASC, c.id ASC
                     LIMIT ?7"
                ),
                trimmed.to_string(),
            )
        };

        let mut stmt = self
            .connection
            .prepare(&sql)
            .map_err(|error| map_read_error("prepare subtitle search", error))?;
        let rows = stmt
            .query_map(
                params![
                    series_stable_id,
                    match_param,
                    mode,
                    max_s,
                    max_e,
                    max_ms,
                    limit_i64
                ],
                |row| {
                    Ok(SubtitleSearchHit {
                        season: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                        episode: u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                        cue_index: u32::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        start_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                        end_ms: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                        text: row.get(5)?,
                    })
                },
            )
            .map_err(|error| map_read_error("query subtitle search", error))?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|error| map_read_error("read subtitle hit", error))?);
        }
        Ok(hits)
    }

    /// Cross-episode balanced subtitle recall using SQLite window functions.
    ///
    /// Caps candidates per episode (`max_per_episode`) inside SQL and orders by
    /// `(ep_rank ASC, season DESC, episode DESC)` so a character mentioned 30
    /// times in Episode 1 never crowds out hits in later episodes before
    /// application-level relevance ranking runs.
    pub fn search_series_subtitles_balanced(
        &self,
        series_stable_id: &str,
        query: &str,
        scope: StorySpoilerScope,
        max_per_episode: usize,
        limit: usize,
    ) -> DatabaseResult<Vec<SubtitleSearchHit>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Err(DatabaseError::invalid_input("字幕搜索词不能为空"));
        }
        let per_ep_i64 = i64::try_from(max_per_episode.clamp(1, 10)).unwrap_or(3);
        let limit_i64 = i64::try_from(limit.clamp(1, 200)).unwrap_or(24);
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);

        let (sql, match_param) = if trimmed.chars().count() >= 3 {
            (
                format!(
                    "WITH matched AS (
                        SELECT c.season_number, c.episode_number, c.cue_index,
                               c.start_ms, c.end_ms, c.text,
                               ROW_NUMBER() OVER (
                                   PARTITION BY c.season_number, c.episode_number
                                   ORDER BY c.start_ms ASC, c.id ASC
                               ) AS ep_rank
                        FROM {FTS_MATCHES}
                        WHERE subtitle_cues_fts MATCH ?2
                          AND c.series_stable_id = ?1
                          AND {SPOILER_WHERE_SQL}
                    )
                    SELECT season_number, episode_number, cue_index, start_ms, end_ms, text
                    FROM matched
                    WHERE ep_rank <= ?7
                    ORDER BY ep_rank ASC, season_number DESC, episode_number DESC, start_ms ASC
                    LIMIT ?8"
                ),
                escape_fts5_phrase(trimmed),
            )
        } else {
            (
                format!(
                    "WITH matched AS (
                        SELECT c.season_number, c.episode_number, c.cue_index,
                               c.start_ms, c.end_ms, c.text,
                               ROW_NUMBER() OVER (
                                   PARTITION BY c.season_number, c.episode_number
                                   ORDER BY c.start_ms ASC, c.id ASC
                               ) AS ep_rank
                        FROM subtitle_cues c
                        WHERE c.series_stable_id = ?1
                          AND INSTR(LOWER(c.text), LOWER(?2)) > 0
                          AND {SPOILER_WHERE_SQL}
                    )
                    SELECT season_number, episode_number, cue_index, start_ms, end_ms, text
                    FROM matched
                    WHERE ep_rank <= ?7
                    ORDER BY ep_rank ASC, season_number DESC, episode_number DESC, start_ms ASC
                    LIMIT ?8"
                ),
                trimmed.to_string(),
            )
        };

        let mut stmt = self
            .connection
            .prepare(&sql)
            .map_err(|error| map_read_error("prepare balanced subtitle search", error))?;
        let rows = stmt
            .query_map(
                params![
                    series_stable_id,
                    match_param,
                    mode,
                    max_s,
                    max_e,
                    max_ms,
                    per_ep_i64,
                    limit_i64
                ],
                |row| {
                    Ok(SubtitleSearchHit {
                        season: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                        episode: u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                        cue_index: u32::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        start_ms: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                        end_ms: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                        text: row.get(5)?,
                    })
                },
            )
            .map_err(|error| map_read_error("query balanced subtitle search", error))?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|error| map_read_error("read balanced subtitle hit", error))?);
        }
        Ok(hits)
    }

    /// Aggregate per-episode appearance counts and first-seen timestamps for a
    /// name across all indexed episodes within the spoiler scope.
    pub fn aggregate_series_entity_hits(
        &self,
        series_stable_id: &str,
        name: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<Vec<EntitySubtitleEpisodeHit>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);

        let (sql, match_param) = if trimmed.chars().count() >= 3 {
            (
                format!(
                    "SELECT c.season_number, c.episode_number, MIN(c.start_ms), COUNT(*)
                     FROM {FTS_MATCHES}
                     WHERE subtitle_cues_fts MATCH ?2
                       AND c.series_stable_id = ?1
                       AND {SPOILER_WHERE_SQL}
                     GROUP BY c.season_number, c.episode_number
                     ORDER BY c.season_number ASC, c.episode_number ASC"
                ),
                escape_fts5_phrase(trimmed),
            )
        } else {
            (
                format!(
                    "SELECT c.season_number, c.episode_number, MIN(c.start_ms), COUNT(*)
                     FROM subtitle_cues c
                     WHERE c.series_stable_id = ?1
                       AND INSTR(LOWER(c.text), LOWER(?2)) > 0
                       AND {SPOILER_WHERE_SQL}
                     GROUP BY c.season_number, c.episode_number
                     ORDER BY c.season_number ASC, c.episode_number ASC"
                ),
                trimmed.to_string(),
            )
        };

        let mut stmt = self
            .connection
            .prepare(&sql)
            .map_err(|error| map_read_error("prepare entity subtitle aggregation", error))?;
        let rows = stmt
            .query_map(
                params![series_stable_id, match_param, mode, max_s, max_e, max_ms],
                |row| {
                    Ok(EntitySubtitleEpisodeHit {
                        season: u32::try_from(row.get::<_, i64>(0)?).unwrap_or(0),
                        episode: u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                        first_seen_ms: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                        occurrences: u32::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                    })
                },
            )
            .map_err(|error| map_read_error("query entity subtitle aggregation", error))?;

        let mut hits = Vec::new();
        for row in rows {
            hits.push(row.map_err(|error| map_read_error("read entity subtitle hit", error))?);
        }
        Ok(hits)
    }

    /// Delete indexed subtitle sources and cues for episodes that no longer
    /// exist in the local library index.
    ///
    /// Deletes `subtitle_cues` explicitly first so FTS5 `AFTER DELETE` triggers
    /// always run and the virtual table stays consistent.
    pub fn prune_stale_subtitle_sources(
        &self,
        series_stable_id: &str,
        valid_episodes: &[(u32, u32)],
    ) -> DatabaseResult<usize> {
        self.prune_stale_subtitle_sources_filtered(series_stable_id, None, valid_episodes)
    }

    pub fn prune_stale_subtitle_sources_for_seasons(
        &self,
        series_stable_id: &str,
        owned_seasons: &[u32],
        valid_episodes: &[(u32, u32)],
    ) -> DatabaseResult<usize> {
        let season_set: std::collections::HashSet<u32> = owned_seasons.iter().copied().collect();
        self.prune_stale_subtitle_sources_filtered(
            series_stable_id,
            Some(&season_set),
            valid_episodes,
        )
    }

    fn prune_stale_subtitle_sources_filtered(
        &self,
        series_stable_id: &str,
        owned_seasons: Option<&std::collections::HashSet<u32>>,
        valid_episodes: &[(u32, u32)],
    ) -> DatabaseResult<usize> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let valid_set: std::collections::HashSet<(u32, u32)> =
            valid_episodes.iter().copied().collect();
        let mut stmt = self
            .connection
            .prepare(
                "SELECT id, season_number, episode_number
                 FROM subtitle_index_sources
                 WHERE series_stable_id = ?1",
            )
            .map_err(|error| map_read_error("list subtitle index sources for prune", error))?;
        let rows = stmt
            .query_map(params![series_stable_id], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    u32::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                    u32::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                ))
            })
            .map_err(|error| map_read_error("query subtitle index sources for prune", error))?;

        let mut stale_ids = Vec::new();
        for row in rows {
            let (id, season, episode) =
                row.map_err(|error| map_read_error("read subtitle index source row", error))?;
            if let Some(seasons) = owned_seasons {
                if !seasons.contains(&season) {
                    continue;
                }
            }
            if !valid_set.contains(&(season, episode)) {
                stale_ids.push(id);
            }
        }
        for source_id in &stale_ids {
            self.connection
                .execute(
                    "DELETE FROM subtitle_cues WHERE source_id = ?1",
                    params![source_id],
                )
                .map_err(|error| map_write_error("prune stale subtitle cues", error))?;
            self.connection
                .execute(
                    "DELETE FROM subtitle_index_sources WHERE id = ?1",
                    params![source_id],
                )
                .map_err(|error| map_write_error("prune stale subtitle source", error))?;
        }
        Ok(stale_ids.len())
    }

    /// Fetch immediate previous and next cue texts around `(season, episode, cue_index)`,
    /// strictly enforcing `scope` so `after` never leaks past the spoiler anchor.
    pub fn get_subtitle_neighbor_context(
        &self,
        series_stable_id: &str,
        season: u32,
        episode: u32,
        cue_index: u32,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<(Option<String>, Option<String>)> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);
        let before: Option<String> = self
            .connection
            .query_row(
                &format!(
                    "SELECT c.text FROM subtitle_cues c
                     WHERE c.series_stable_id = ?1
                       AND c.season_number = ?7 AND c.episode_number = ?8
                       AND c.cue_index < ?9
                       AND {SPOILER_WHERE_SQL}
                     ORDER BY c.cue_index DESC, c.id DESC
                     LIMIT 1"
                ),
                params![
                    series_stable_id,
                    "",
                    mode,
                    max_s,
                    max_e,
                    max_ms,
                    i64::from(season),
                    i64::from(episode),
                    i64::from(cue_index),
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("read previous subtitle cue", error))?;
        let after: Option<String> = self
            .connection
            .query_row(
                &format!(
                    "SELECT c.text FROM subtitle_cues c
                     WHERE c.series_stable_id = ?1
                       AND c.season_number = ?7 AND c.episode_number = ?8
                       AND c.cue_index > ?9
                       AND {SPOILER_WHERE_SQL}
                     ORDER BY c.cue_index ASC, c.id ASC
                     LIMIT 1"
                ),
                params![
                    series_stable_id,
                    "",
                    mode,
                    max_s,
                    max_e,
                    max_ms,
                    i64::from(season),
                    i64::from(episode),
                    i64::from(cue_index),
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("read next subtitle cue", error))?;
        Ok((before, after))
    }

    /// Check whether an indexed episode contains any subtitle cue near `[start_ms, end_ms]`.
    ///
    /// Returns `Ok(None)` when the episode is not indexed (cannot verify);
    /// returns `Ok(Some(true/false))` when indexed.
    pub fn has_indexed_subtitle_near(
        &self,
        series_stable_id: &str,
        season: u32,
        episode: u32,
        start_ms: u64,
        end_ms: u64,
        tolerance_ms: u64,
    ) -> DatabaseResult<Option<bool>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let Some(source) = self.get_subtitle_index_source(series_stable_id, season, episode)?
        else {
            return Ok(None);
        };
        if source.cue_count == 0 {
            return Ok(None);
        }
        let low = i64::try_from(start_ms.saturating_sub(tolerance_ms)).unwrap_or(0);
        let high = i64::try_from(end_ms.saturating_add(tolerance_ms)).unwrap_or(i64::MAX);
        let found: bool = self
            .connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM subtitle_cues
                    WHERE source_id = ?1
                      AND end_ms >= ?2
                      AND start_ms <= ?3
                )",
                params![source.id, low, high],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("verify subtitle evidence time window", error))?;
        Ok(Some(found))
    }

    /// Count how many distinct episodes for `series_stable_id` already have
    /// indexed subtitle cues within `scope`.
    pub fn count_indexed_subtitle_episodes(
        &self,
        series_stable_id: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<usize> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        let (mode, max_s, max_e, max_ms) = scope_bounds(scope);
        let count: i64 = self
            .connection
            .query_row(
                "SELECT COUNT(*)
                 FROM subtitle_index_sources
                 WHERE series_stable_id = ?1
                   AND cue_count > 0
                   AND (
                       ?2 = 2
                       OR season_number < ?3
                       OR (season_number = ?3 AND episode_number < ?4)
                       OR (season_number = ?3 AND episode_number = ?4 AND
                           (?2 = 1 OR EXISTS (
                               SELECT 1 FROM subtitle_cues c
                               WHERE c.source_id = subtitle_index_sources.id AND c.end_ms <= ?5
                           ))
                       )
                   )",
                params![series_stable_id, mode, max_s, max_e, max_ms],
                |row| row.get(0),
            )
            .map_err(|error| map_read_error("count indexed subtitle episodes", error))?;
        Ok(usize::try_from(count).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cue(index: u32, start_ms: u64, text: &str) -> SubtitleCueInput {
        SubtitleCueInput {
            cue_index: index,
            start_ms,
            end_ms: start_ms + 2_000,
            text: text.to_string(),
        }
    }

    #[test]
    fn fts_first_keeps_series_scope_order_and_per_episode_counts() {
        let mut db = Database::open_in_memory().unwrap();
        for (series, episode) in [("other", 1), ("show", 2), ("show", 1)] {
            db.sync_episode_subtitle_index(
                series,
                1,
                episode,
                "sidecar:a",
                "v1",
                &[
                    cue(0, 9_000, "蓝色车票后"),
                    cue(1, 2_000, "蓝色车票前"),
                    cue(2, 3_000, "无关"),
                ],
            )
            .unwrap();
        }
        let scope = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 2,
            position_ms: 5_000,
        };
        let repo = db.repository();
        let times = |rows: Vec<SubtitleSearchHit>| {
            rows.into_iter()
                .map(|h| (h.episode, h.start_ms))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            times(
                repo.search_series_subtitles("show", "蓝色车票", scope, 20)
                    .unwrap()
            ),
            [(1, 2000), (1, 9000), (2, 2000)]
        );
        assert_eq!(
            times(
                repo.search_series_subtitles_balanced("show", "蓝色车票", scope, 1, 20)
                    .unwrap()
            ),
            [(2, 2000), (1, 2000)]
        );
        let counts = repo
            .aggregate_series_entity_hits("show", "蓝色车票", scope)
            .unwrap();
        assert_eq!(counts.len(), 2);
        assert_eq!(counts[0].occurrences, 2);
        assert_eq!(counts[1].occurrences, 1);
    }

    #[test]
    fn fts5_trigram_supports_cjk_short_long_english_and_special_chars() {
        let mut db = Database::open_in_memory().expect("open db");
        let changed = db
            .sync_episode_subtitle_index(
                "tmdb:tv:100",
                1,
                1,
                "sidecar:ep1.srt",
                "hash-v1",
                &[
                    cue(1, 5_000, "吴贞喜把神秘信件交给了恩雅"),
                    cue(2, 12_000, "She said \"Secret Letter\" is 100% real_proof"),
                    cue(3, 20_000, "林远在雨夜出现"),
                ],
            )
            .expect("index ep1");
        assert!(changed);

        let repo = db.repository();
        // 3+ char CJK -> trigram FTS5
        let hits = repo
            .search_series_subtitles("tmdb:tv:100", "吴贞喜", StorySpoilerScope::FullSeries, 10)
            .expect("3-char cjk");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_ms, 5_000);

        // 2-char CJK -> INSTR fallback (trigram would miss < 3 chars)
        let hits = repo
            .search_series_subtitles("tmdb:tv:100", "恩雅", StorySpoilerScope::FullSeries, 10)
            .expect("2-char cjk");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_ms, 5_000);

        // 1-char CJK
        let hits = repo
            .search_series_subtitles("tmdb:tv:100", "信", StorySpoilerScope::FullSeries, 10)
            .expect("1-char cjk");
        assert_eq!(hits.len(), 1);

        // Mixed-case English + quotes + SQL wildcard chars
        let hits = repo
            .search_series_subtitles(
                "tmdb:tv:100",
                "\"secret letter\"",
                StorySpoilerScope::FullSeries,
                10,
            )
            .expect("quoted english");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_ms, 12_000);

        let hits = repo
            .search_series_subtitles(
                "tmdb:tv:100",
                "100% real_proof",
                StorySpoilerScope::FullSeries,
                10,
            )
            .expect("wildcard chars");
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn incremental_reindex_skips_unchanged_and_preserves_fts_integrity() {
        let mut db = Database::open_in_memory().expect("open db");
        assert!(db
            .sync_episode_subtitle_index(
                "local:group:demo",
                1,
                2,
                "embedded:2",
                "fp-1",
                &[cue(1, 1_000, "旧版本神秘台词")],
            )
            .expect("initial index"));

        // Same choice + hash is a no-op
        assert!(!db
            .sync_episode_subtitle_index(
                "local:group:demo",
                1,
                2,
                "embedded:2",
                "fp-1",
                &[cue(1, 1_000, "不应覆盖")],
            )
            .expect("noop reindex"));

        // Changed hash replaces cues cleanly
        assert!(db
            .sync_episode_subtitle_index(
                "local:group:demo",
                1,
                2,
                "embedded:2",
                "fp-2",
                &[cue(1, 3_000, "新版本关键线索")],
            )
            .expect("changed reindex"));

        // Verify FTS5 internal integrity check passes after delete + reinsert
        db.connection
            .execute(
                "INSERT INTO subtitle_cues_fts(subtitle_cues_fts) VALUES('integrity-check')",
                [],
            )
            .expect("fts5 integrity-check");

        let repo = db.repository();
        assert!(repo
            .search_series_subtitles(
                "local:group:demo",
                "旧版本神秘",
                StorySpoilerScope::FullSeries,
                10
            )
            .expect("old search")
            .is_empty());
        let hits = repo
            .search_series_subtitles(
                "local:group:demo",
                "新版本关键",
                StorySpoilerScope::FullSeries,
                10,
            )
            .expect("new search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].start_ms, 3_000);
    }

    #[test]
    fn a_cue_straddling_the_boundary_is_absent_from_search_neighbors_and_counts() {
        let mut db = Database::open_in_memory().unwrap();
        db.sync_episode_subtitle_index(
            "test",
            1,
            1,
            "embedded:0",
            "v1",
            &[
                cue(1, 1000, "visible person"),
                cue(2, 9900, "hidden person"),
            ],
        )
        .unwrap();
        let scope = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 1,
            position_ms: 10000,
        };
        let repo = db.repository();
        let before_first_end = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 1,
            position_ms: 1000,
        };
        assert_eq!(
            repo.count_indexed_subtitle_episodes("test", before_first_end)
                .unwrap(),
            0
        );
        assert_eq!(
            repo.count_indexed_subtitle_episodes("test", scope).unwrap(),
            1
        );
        assert_eq!(
            repo.search_series_subtitles("test", "person", scope, 8)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            repo.aggregate_series_entity_hits("test", "person", scope)
                .unwrap()[0]
                .occurrences,
            1
        );
        assert!(repo
            .get_subtitle_neighbor_context("test", 1, 1, 1, scope)
            .unwrap()
            .1
            .is_none());
    }

    #[test]
    fn spoiler_scope_enforces_episode_and_intra_episode_cutoff_beyond_60_episodes() {
        let mut db = Database::open_in_memory().expect("open db");
        for ep in 1..=75_u32 {
            db.sync_episode_subtitle_index(
                "tmdb:tv:longshow",
                1,
                ep,
                "embedded:2",
                &format!("h-{ep}"),
                &[
                    cue(1, 10_000, &format!("第{ep}集前半段吴贞喜出场")),
                    cue(2, 50_000, &format!("第{ep}集后半段吴贞喜揭晓真相")),
                ],
            )
            .expect("index ep");
        }

        let repo = db.repository();
        // UpToAnchor at E05 30_000ms: sees E01..E04 both cues, E05 only 10_000ms, never E06..E75
        let up_to_anchor = StorySpoilerScope::UpToAnchor {
            season: 1,
            episode: 5,
            position_ms: 30_000,
        };
        let hits = repo
            .search_series_subtitles("tmdb:tv:longshow", "吴贞喜", up_to_anchor, 200)
            .expect("anchor search");
        assert_eq!(hits.len(), 9);
        assert!(hits
            .iter()
            .all(|h| h.episode < 5 || (h.episode == 5 && h.start_ms <= 30_000)));

        let agg = repo
            .aggregate_series_entity_hits("tmdb:tv:longshow", "吴贞喜", up_to_anchor)
            .expect("anchor agg");
        assert_eq!(agg.len(), 5);
        assert_eq!(agg[4].episode, 5);
        assert_eq!(agg[4].occurrences, 1);

        // FullSeries spans all 75 episodes (> 60 old cap)
        let full = repo
            .aggregate_series_entity_hits(
                "tmdb:tv:longshow",
                "吴贞喜",
                StorySpoilerScope::FullSeries,
            )
            .expect("full agg");
        assert_eq!(full.len(), 75);
        assert_eq!(full[74].episode, 75);
        assert_eq!(full[74].occurrences, 2);
    }

    #[test]
    fn neighbor_context_respects_spoiler_scope_and_prune_keeps_fts_healthy() {
        let mut db = Database::open_in_memory().expect("open db");
        db.sync_episode_subtitle_index(
            "tmdb:tv:ctx",
            1,
            1,
            "sidecar:ep1.srt",
            "h1",
            &[
                cue(1, 1_000, "第一句开场"),
                cue(2, 5_000, "第二句提到神秘信件"),
                cue(3, 15_000, "第三句未来剧透台词"),
            ],
        )
        .expect("index ep1");
        db.sync_episode_subtitle_index(
            "tmdb:tv:ctx",
            1,
            2,
            "sidecar:ep2.srt",
            "h2",
            &[cue(1, 2_000, "已删除分集的旧台词")],
        )
        .expect("index ep2");

        // Neighbor context at anchor 8_000ms sees cue 1 (`before`) but NOT cue 3 (`after` > 8_000ms)
        let (before, after) = db
            .repository()
            .get_subtitle_neighbor_context(
                "tmdb:tv:ctx",
                1,
                1,
                2,
                StorySpoilerScope::UpToAnchor {
                    season: 1,
                    episode: 1,
                    position_ms: 8_000,
                },
            )
            .expect("neighbor context");
        assert_eq!(before.as_deref(), Some("第一句开场"));
        assert_eq!(after, None);

        // Evidence time-window check
        assert_eq!(
            db.repository()
                .has_indexed_subtitle_near("tmdb:tv:ctx", 1, 1, 5_000, 6_000, 5_000)
                .expect("near"),
            Some(true)
        );
        assert_eq!(
            db.repository()
                .has_indexed_subtitle_near("tmdb:tv:ctx", 1, 1, 900_000, 905_000, 5_000)
                .expect("far"),
            Some(false)
        );
        assert_eq!(
            db.repository()
                .has_indexed_subtitle_near("tmdb:tv:ctx", 1, 9, 5_000, 6_000, 5_000)
                .expect("unindexed"),
            None
        );

        // Prune removed episode 2 and verify FTS5 integrity check passes
        let pruned = db
            .prune_stale_subtitle_sources("tmdb:tv:ctx", &[(1, 1)])
            .expect("prune");
        assert_eq!(pruned, 1);
        db.connection
            .execute(
                "INSERT INTO subtitle_cues_fts(subtitle_cues_fts) VALUES('integrity-check')",
                [],
            )
            .expect("fts5 integrity-check");
        assert!(db
            .repository()
            .search_series_subtitles(
                "tmdb:tv:ctx",
                "已删除分集",
                StorySpoilerScope::FullSeries,
                10
            )
            .expect("search pruned")
            .is_empty());
    }

    #[test]
    fn balanced_recall_prevents_episode_one_saturation_and_season_prune_preserves_other_roots() {
        let mut db = Database::open_in_memory().expect("open db");

        // Episode 1 has 30 mentions of "林远" / "神秘信件"; Episodes 2..=15 have 1 mention each.
        let ep1_cues: Vec<SubtitleCueInput> = (1..=30_u32)
            .map(|i| cue(i, u64::from(i) * 5_000, &format!("林远第{i}次提到神秘信件")))
            .collect();
        db.sync_episode_subtitle_index("tmdb:tv:bal", 1, 1, "sidecar:e1.srt", "h1", &ep1_cues)
            .expect("index ep1");
        for ep in 2..=15_u32 {
            db.sync_episode_subtitle_index(
                "tmdb:tv:bal",
                1,
                ep,
                &format!("sidecar:e{ep}.srt"),
                &format!("h{ep}"),
                &[cue(1, 10_000, &format!("第{ep}集林远再查神秘信件"))],
            )
            .expect("index later ep");
        }

        let repo = db.repository();
        // Unbalanced search with limit 16 gets completely saturated by Ep 1.
        let unbalanced = repo
            .search_series_subtitles("tmdb:tv:bal", "林远", StorySpoilerScope::FullSeries, 16)
            .expect("unbalanced");
        assert!(unbalanced.iter().all(|h| h.episode == 1));

        // Balanced search (2-char INSTR path) recalls all 15 episodes including Ep 15.
        let balanced_short = repo
            .search_series_subtitles_balanced(
                "tmdb:tv:bal",
                "林远",
                StorySpoilerScope::FullSeries,
                2,
                16,
            )
            .expect("balanced short");
        let short_eps: std::collections::BTreeSet<u32> =
            balanced_short.iter().map(|h| h.episode).collect();
        assert_eq!(short_eps.len(), 15);
        assert!(short_eps.contains(&15));

        // Balanced search (3+ char FTS5 trigram path) also recalls all 15 episodes.
        let balanced_fts = repo
            .search_series_subtitles_balanced(
                "tmdb:tv:bal",
                "神秘信件",
                StorySpoilerScope::FullSeries,
                2,
                16,
            )
            .expect("balanced fts");
        let fts_eps: std::collections::BTreeSet<u32> =
            balanced_fts.iter().map(|h| h.episode).collect();
        assert_eq!(fts_eps.len(), 15);
        assert!(fts_eps.contains(&15));

        // Multi-root season-scoped prune: S01E01 & S01E02 on root A, S02E01 on root B.
        db.sync_episode_subtitle_index(
            "tmdb:tv:split",
            1,
            1,
            "sidecar:s1e1.srt",
            "s1e1",
            &[cue(1, 1_000, "第一季第一集")],
        )
        .expect("s1e1");
        db.sync_episode_subtitle_index(
            "tmdb:tv:split",
            1,
            2,
            "sidecar:s1e2.srt",
            "s1e2",
            &[cue(1, 1_000, "第一季已删除的第二集")],
        )
        .expect("s1e2");
        db.sync_episode_subtitle_index(
            "tmdb:tv:split",
            2,
            1,
            "sidecar:s2e1.srt",
            "s2e1",
            &[cue(1, 1_000, "第二季第一集在另一块硬盘")],
        )
        .expect("s2e1");

        // Pruning root A (which only owns season 1, valid=[(1,1)]) deletes S01E02 but preserves S02E01.
        let pruned = db
            .prune_stale_subtitle_sources_for_seasons("tmdb:tv:split", &[1], &[(1, 1)])
            .expect("season-scoped prune");
        assert_eq!(pruned, 1);

        let repo = db.repository();
        assert!(repo
            .get_subtitle_index_source("tmdb:tv:split", 1, 2)
            .expect("check s1e2")
            .is_none());
        assert!(repo
            .get_subtitle_index_source("tmdb:tv:split", 2, 1)
            .expect("check s2e1")
            .is_some());
        assert_eq!(
            repo.search_series_subtitles(
                "tmdb:tv:split",
                "另一块硬盘",
                StorySpoilerScope::FullSeries,
                5
            )
            .expect("search s2e1")
            .len(),
            1
        );
    }
}
