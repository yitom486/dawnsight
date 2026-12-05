use rusqlite::{params, OptionalExtension};

use super::{
    map_read_error, map_write_error, now_ms, require_text, DatabaseError, DatabaseResult,
    EpisodeRecord, Repository,
};

///
/// Task keys are globally unique and are also used by the worker as an
/// idempotency boundary.  The migration therefore never invents a new key;
/// a rename is performed only when the caller explicitly supplies it and the
/// target key is unused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskKeyMigration {
    pub task_id: i64,
    pub new_task_key: String,
}

/// Input for the conservative legacy episode migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyEpisodeMigration {
    pub legacy_episode_id: i64,
    pub authoritative_episode_id: i64,
    pub task_key_migrations: Vec<AgentTaskKeyMigration>,
}

impl LegacyEpisodeMigration {
    pub fn new(legacy_episode_id: i64, authoritative_episode_id: i64) -> Self {
        Self {
            legacy_episode_id,
            authoritative_episode_id,
            task_key_migrations: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpisodeMigrationStatus {
    LegacyMissing,
    AuthoritativeMissing,
    AlreadyConverged,
    Merged,
    MergedWithPreservedTasks,
    Conflict,
}

/// A safe, user-facing migration result.  Diagnostics intentionally contain
/// business reasons only; SQL, paths and SQLite details stay in
/// `DatabaseError::details` or tracing logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeMigrationReport {
    pub status: EpisodeMigrationStatus,
    pub legacy_episode_id: i64,
    pub authoritative_episode_id: i64,
    pub moved_chapters: u64,
    pub moved_questions: u64,
    pub moved_feed_items: u64,
    pub renamed_tasks: u64,
    pub preserved_task_keys: Vec<String>,
    pub diagnostics: Vec<String>,
}

impl EpisodeMigrationReport {
    fn new(input: &LegacyEpisodeMigration, status: EpisodeMigrationStatus) -> Self {
        Self {
            status,
            legacy_episode_id: input.legacy_episode_id,
            authoritative_episode_id: input.authoritative_episode_id,
            moved_chapters: 0,
            moved_questions: 0,
            moved_feed_items: 0,
            renamed_tasks: 0,
            preserved_task_keys: Vec::new(),
            diagnostics: Vec::new(),
        }
    }
}

impl Repository<'_> {
    pub fn migrate_legacy_episode(
        &self,
        input: &LegacyEpisodeMigration,
    ) -> DatabaseResult<EpisodeMigrationReport> {
        validate_episode_migration(input)?;
        let mut report = EpisodeMigrationReport::new(input, EpisodeMigrationStatus::Conflict);

        let legacy = self.get_episode(input.legacy_episode_id)?;
        let authoritative = self.get_episode(input.authoritative_episode_id)?;
        let (legacy, authoritative) = match (legacy, authoritative) {
            (Some(legacy), Some(authoritative)) => (legacy, authoritative),
            (None, _) => {
                report.status = EpisodeMigrationStatus::LegacyMissing;
                report
                    .diagnostics
                    .push("旧剧集记录不存在，未执行迁移".to_string());
                return Ok(report);
            }
            (_, None) => {
                report.status = EpisodeMigrationStatus::AuthoritativeMissing;
                report
                    .diagnostics
                    .push("权威剧集记录不存在，保留旧数据".to_string());
                return Ok(report);
            }
        };

        if legacy.id == authoritative.id {
            report.status = EpisodeMigrationStatus::AlreadyConverged;
            report
                .diagnostics
                .push("旧剧集与权威剧集已是同一条记录".to_string());
            return Ok(report);
        }

        if !self.is_authoritative_episode(&authoritative)? {
            report
                .diagnostics
                .push("权威剧集身份未通过校验，保留双源".to_string());
            return Ok(report);
        }

        let mut conflicts = Vec::new();
        if let (Some(legacy_season), Some(authoritative_season)) =
            (legacy.season_number, authoritative.season_number)
        {
            if legacy_season != authoritative_season {
                conflicts.push("季编号存在冲突".to_string());
            }
        }
        if let (Some(legacy_episode), Some(authoritative_episode)) =
            (legacy.episode_number, authoritative.episode_number)
        {
            if legacy_episode != authoritative_episode {
                conflicts.push("集编号存在冲突".to_string());
            }
        }
        if legacy.watch_position_ms > 0
            && authoritative.watch_position_ms > 0
            && legacy.watch_position_ms != authoritative.watch_position_ms
        {
            conflicts.push("观看进度存在冲突".to_string());
        }

        let chapter_collision = self
            .connection
            .query_row(
                "SELECT EXISTS(
                SELECT 1
                FROM episode_chapters legacy_chapter
                INNER JOIN episode_chapters authoritative_chapter
                    ON authoritative_chapter.episode_id = ?2
                   AND authoritative_chapter.stable_id = legacy_chapter.stable_id
                WHERE legacy_chapter.episode_id = ?1
            )",
                params![input.legacy_episode_id, input.authoritative_episode_id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| map_read_error("check episode chapter migration conflict", error))?;
        if chapter_collision {
            conflicts.push("章节标识存在冲突".to_string());
        }

        let watch_feed_collision = self
            .connection
            .query_row(
                "SELECT EXISTS(
                SELECT 1
                FROM watch_feed_items legacy_feed
                INNER JOIN watch_feed_items authoritative_feed
                    ON authoritative_feed.episode_id = ?2
                   AND authoritative_feed.dedupe_key = legacy_feed.dedupe_key
                WHERE legacy_feed.episode_id = ?1
            )",
                params![input.legacy_episode_id, input.authoritative_episode_id],
                |row| row.get::<_, bool>(0),
            )
            .map_err(|error| map_read_error("check watch feed migration conflict", error))?;
        if watch_feed_collision {
            conflicts.push("观剧流幂等键存在冲突".to_string());
        }

        let legacy_tasks = self.list_task_keys_by_episode(input.legacy_episode_id)?;
        let mut mapped_task_ids = std::collections::BTreeSet::new();
        let mut mapped_target_keys = std::collections::BTreeSet::new();
        for migration in &input.task_key_migrations {
            require_text(&migration.new_task_key, "迁移后的任务标识不能为空")?;
            if !mapped_task_ids.insert(migration.task_id) {
                conflicts.push("同一旧任务被重复指定迁移".to_string());
                continue;
            }
            if !mapped_target_keys.insert(migration.new_task_key.as_str()) {
                conflicts.push("多个旧任务指定了同一个新任务标识".to_string());
                continue;
            }
            if !legacy_tasks.iter().any(|(id, _)| *id == migration.task_id) {
                conflicts.push("任务迁移范围与旧剧集不一致".to_string());
                continue;
            }
            let existing_task_id = self
                .connection
                .query_row(
                    "SELECT id FROM agent_tasks WHERE task_key = ?1",
                    params![migration.new_task_key],
                    |row| row.get::<_, i64>(0),
                )
                .optional()
                .map_err(|error| {
                    map_read_error("check agent task key migration conflict", error)
                })?;
            if existing_task_id.is_some_and(|id| id != migration.task_id) {
                conflicts.push("迁移后的任务标识已被占用".to_string());
            }
        }

        if !conflicts.is_empty() {
            report.diagnostics = conflicts;
            return Ok(report);
        }

        if legacy.watch_position_ms > authoritative.watch_position_ms {
            self.connection
                .execute(
                    "UPDATE episodes SET watch_position_ms = ?1, updated_at_ms = ?2 WHERE id = ?3",
                    params![legacy.watch_position_ms, now_ms(), authoritative.id],
                )
                .map_err(|error| map_write_error("merge episode watch position", error))?;
        }

        report.moved_chapters = self
            .connection
            .execute(
                "UPDATE episode_chapters SET episode_id = ?1 WHERE episode_id = ?2",
                params![authoritative.id, legacy.id],
            )
            .map_err(|error| map_write_error("migrate episode chapters", error))?
            as u64;
        report.moved_questions = self
            .connection
            .execute(
                "UPDATE question_candidates SET episode_id = ?1 WHERE episode_id = ?2",
                params![authoritative.id, legacy.id],
            )
            .map_err(|error| map_write_error("migrate question candidates", error))?
            as u64;
        report.moved_feed_items = self
            .connection
            .execute(
                "UPDATE watch_feed_items SET episode_id = ?1 WHERE episode_id = ?2",
                params![authoritative.id, legacy.id],
            )
            .map_err(|error| map_write_error("migrate watch feed items", error))?
            as u64;

        for migration in &input.task_key_migrations {
            self.connection
                .execute(
                    "UPDATE agent_tasks
                     SET task_key = ?1, episode_id = ?2, updated_at_ms = ?3
                     WHERE id = ?4 AND episode_id = ?5",
                    params![
                        migration.new_task_key,
                        authoritative.id,
                        now_ms(),
                        migration.task_id,
                        legacy.id
                    ],
                )
                .map_err(|error| map_write_error("migrate agent task key", error))?;
            report.renamed_tasks += 1;
        }

        for (task_id, task_key) in legacy_tasks {
            if !mapped_task_ids.contains(&task_id) {
                report.preserved_task_keys.push(task_key);
            }
        }
        report.status = if report.preserved_task_keys.is_empty() {
            EpisodeMigrationStatus::Merged
        } else {
            report
                .diagnostics
                .push("未提供安全的新任务标识，旧任务保留原标识以保证重试兼容".to_string());
            EpisodeMigrationStatus::MergedWithPreservedTasks
        };
        Ok(report)
    }

    fn is_authoritative_episode(&self, episode: &EpisodeRecord) -> DatabaseResult<bool> {
        let Some(series) = self.get_series(episode.series_id)? else {
            return Ok(false);
        };
        let Some(tmdb_id) = series.stable_id.strip_prefix("tmdb:tv:") else {
            return Ok(false);
        };
        if tmdb_id.parse::<u64>().ok().filter(|id| *id > 0).is_none() {
            return Ok(false);
        }
        let (Some(season), Some(number)) = (episode.season_number, episode.episode_number) else {
            return Ok(false);
        };
        Ok(season > 0
            && number > 0
            && episode.stable_id == format!("s{season:02}e{number:02}")
            && episode.source == "tmdb")
    }

    fn list_task_keys_by_episode(&self, episode_id: i64) -> DatabaseResult<Vec<(i64, String)>> {
        let mut statement = self
            .connection
            .prepare("SELECT id, task_key FROM agent_tasks WHERE episode_id = ?1 ORDER BY id ASC")
            .map_err(|error| map_read_error("prepare episode task migration", error))?;
        let rows = statement
            .query_map(params![episode_id], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|error| map_read_error("list episode task migration", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read episode task migration", error))
    }
}

pub(super) fn validate_episode_migration(input: &LegacyEpisodeMigration) -> DatabaseResult<()> {
    if input.legacy_episode_id <= 0 || input.authoritative_episode_id <= 0 {
        return Err(DatabaseError::invalid_input("剧集迁移标识无效"));
    }
    if input.legacy_episode_id == input.authoritative_episode_id {
        return Err(DatabaseError::invalid_input(
            "旧剧集与权威剧集不能是同一条记录",
        ));
    }
    for migration in &input.task_key_migrations {
        if migration.task_id <= 0 {
            return Err(DatabaseError::invalid_input("任务迁移标识无效"));
        }
        require_text(&migration.new_task_key, "迁移后的任务标识不能为空")?;
    }
    Ok(())
}
