//! Application-owned SQLite storage for chapter, agent, question, and watch-feed data.
//!
//! This module deliberately stays below the Tauri and UI layers.  Callers own
//! the database path, while this module owns connection setup, schema
//! migrations, and the small repository surface needed by the first data
//! pipeline migration.

mod chapters;
mod report_cache;
mod reports;
pub use report_cache::ReportCache;
pub use reports::{ReportArchive, ReportVersion};
mod episodes;
mod knowledge;
mod migration;
mod models;
mod schema;
pub use knowledge::{CharacterKnowledge, NewCharacterKnowledge};
mod story_analysis;
mod story_memory;
pub use story_analysis::AnalysisTrack;
mod subtitle_assets;
mod subtitle_links;
pub use subtitle_links::{SubtitleCitation, SubtitleLinks, SubtitleName, SubtitleTitle};
mod subtitle_index;
pub use subtitle_assets::{SavedSubtitle, SubtitleImport};
mod watched;
pub use watched::WatchCoverage;
mod tasks;
#[cfg(test)]
#[allow(clippy::drop_non_drop)]
mod tests;

pub use migration::{
    AgentTaskKeyMigration, EpisodeMigrationReport, EpisodeMigrationStatus, LegacyEpisodeMigration,
};
pub use models::{
    AcpSessionHintRecord, AgentAttemptRecord, AgentTaskRecord, ChapterAssetRecord, ChapterRecord,
    ChapterRevisionRecord, ChatSnapshotRecord, EpisodeRecord, NewAgentAttempt, NewAgentTask,
    NewChapter, NewChapterAsset, NewChapterRevision, NewEpisode, NewQuestionCandidate, NewSeries,
    NewWatchFeedItem, QuestionCandidateRecord, SeriesRecord, WatchFeedItemRecord,
};
pub use schema::CURRENT_SCHEMA_VERSION;
pub use story_memory::{
    is_character_name, normalize_story_key, AmbiguousAliasNotice, StoryAliasInput,
    StoryArchiveSnapshot, StoryBatchWriteReport, StoryChapterSummary, StoryClaimInput,
    StoryClaimRecord, StoryClearReport, StoryEntityInput, StoryEntityRecord, StoryEvidenceInput,
    StoryEvidenceRecord, StoryItemOutcome, StoryMemoryWriteSummary, StoryQueryParams,
    StoryQueryResult, UserStoryClaimUpdate, UserStoryEntityUpdate, WatchedCharacterAliasRow,
    USER_SOURCE_TAG, VALID_CLAIM_KINDS, VALID_CLAIM_STATUSES, VALID_ENTITY_KINDS, VALID_EPISTEMICS,
    VALID_EVIDENCE_MEDIA_TYPES,
};
pub use subtitle_index::{
    resolve_series_stable_id, spoiler_cutoff_ms, EntitySubtitleEpisodeHit, StorySpoilerScope,
    SubtitleCueInput, SubtitleIndexSourceRecord, SubtitleSearchHit, SPOILER_LOOKAHEAD_GRACE_MS,
};

use std::fmt;
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::model::{GroupResolution, LibraryIndex, MediaGroupKind, MetadataMediaType};
use migration::validate_episode_migration;
use models::*;
use schema::{
    MIGRATION_1_SQL, MIGRATION_3_SQL, MIGRATION_4_SQL, MIGRATION_5_SQL, MIGRATION_6_SQL,
    MIGRATION_7_SQL, MIGRATION_8_SQL,
};

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// Stable business error categories for the SQLite boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DatabaseErrorCode {
    OpenFailed,
    MigrationFailed,
    QueryFailed,
    ConstraintViolation,
    InvalidInput,
    UnsupportedSchema,
}

/// Error returned by the SQLite foundation.
///
/// The user-facing message never contains a path, SQL statement, or SQLite
/// diagnostic.  Technical context is retained in `details` for logging and
/// diagnostics at a higher layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseError {
    pub code: DatabaseErrorCode,
    pub message: String,
    pub details: Option<String>,
}

pub type DatabaseResult<T> = Result<T, DatabaseError>;

impl DatabaseError {
    fn new(code: DatabaseErrorCode, message: &'static str, details: Option<String>) -> Self {
        Self {
            code,
            message: message.to_string(),
            details,
        }
    }

    fn sqlite(
        code: DatabaseErrorCode,
        message: &'static str,
        operation: &str,
        error: rusqlite::Error,
    ) -> Self {
        Self::new(code, message, Some(format!("{operation}: {error}")))
    }

    pub(super) fn invalid_input(message: &'static str) -> Self {
        Self::new(DatabaseErrorCode::InvalidInput, message, None)
    }

    pub(super) fn max_attempts_exceeded() -> Self {
        Self::invalid_input("任务已达到最大尝试次数，无法继续执行")
    }

    fn unsupported_schema(version: u32) -> Self {
        Self::new(
            DatabaseErrorCode::UnsupportedSchema,
            "数据库版本不受支持，请升级应用",
            Some(format!("schema version {version}")),
        )
    }
}

impl fmt::Display for DatabaseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DatabaseError {}

/// A configured SQLite connection with the current schema applied.
pub struct Database {
    connection: Connection,
}

impl Database {
    /// Open or create a file-backed database and apply all pending migrations.
    pub fn open(path: impl AsRef<Path>) -> DatabaseResult<Self> {
        let path_ref = path.as_ref();
        let connection = Connection::open(path_ref).map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::OpenFailed,
                "无法打开应用数据存储",
                &format!("open {}", path_ref.display()),
                error,
            )
        })?;
        let mut database = Self { connection };
        database.configure(false)?;
        database.migrate()?;
        Ok(database)
    }

    /// Open an isolated in-memory database, useful for tests and short-lived
    /// application work.
    pub fn open_in_memory() -> DatabaseResult<Self> {
        let connection = Connection::open_in_memory().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::OpenFailed,
                "无法打开应用数据存储",
                "open in-memory database",
                error,
            )
        })?;
        let mut database = Self { connection };
        database.configure(true)?;
        database.migrate()?;
        Ok(database)
    }

    /// Apply migrations again.  Every migration is idempotent, so callers may
    /// safely invoke this during startup or recovery.
    pub fn migrate(&mut self) -> DatabaseResult<()> {
        let transaction = self.connection.transaction().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::MigrationFailed,
                "应用数据存储初始化失败，请重试",
                "begin migration transaction",
                error,
            )
        })?;

        transaction
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS schema_migrations (
                    version INTEGER PRIMARY KEY,
                    applied_at_ms INTEGER NOT NULL
                );",
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::MigrationFailed,
                    "应用数据存储初始化失败，请重试",
                    "create migration table",
                    error,
                )
            })?;

        let current_version = transaction
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::MigrationFailed,
                    "应用数据存储初始化失败，请重试",
                    "read schema version",
                    error,
                )
            })?;
        let current_version = u32::try_from(current_version)
            .map_err(|_| DatabaseError::unsupported_schema(current_version.max(0) as u32))?;

        if current_version > CURRENT_SCHEMA_VERSION {
            return Err(DatabaseError::unsupported_schema(current_version));
        }

        if current_version < 1 {
            transaction
                .execute_batch(MIGRATION_1_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "apply initial schema",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![1_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record initial schema",
                        error,
                    )
                })?;
        }

        if current_version < 2 {
            transaction
                .execute_batch("ALTER TABLE agent_tasks ADD COLUMN output_json TEXT;")
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add agent task output column",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![2_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record output migration",
                        error,
                    )
                })?;
        }

        if current_version < 3 {
            transaction
                .execute_batch(MIGRATION_3_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add chapter task scope migration",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![3_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record chapter task scope migration",
                        error,
                    )
                })?;
        }

        if current_version < 4 {
            transaction
                .execute_batch(MIGRATION_4_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add chat snapshot storage migration",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![4_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record chat snapshot storage migration",
                        error,
                    )
                })?;
        }

        if current_version < 5 {
            transaction
                .execute_batch(MIGRATION_5_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add session hint prompt revision migration",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![5_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record session hint prompt revision migration",
                        error,
                    )
                })?;
        }

        if current_version < 6 {
            transaction
                .execute_batch(MIGRATION_6_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add subtitle fts5 index migration",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![6_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record subtitle fts5 index migration",
                        error,
                    )
                })?;
        }

        if current_version < 7 {
            transaction
                .execute_batch(MIGRATION_7_SQL)
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "add structured story memory migration",
                        error,
                    )
                })?;
            transaction
                .execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![7_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record structured story memory migration",
                        error,
                    )
                })?;
        }

        transaction.commit().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::MigrationFailed,
                "应用数据存储初始化失败，请重试",
                "commit migrations",
                error,
            )
        })?;

        if current_version < 8 {
            // SQLite requires disabling foreign_keys outside a transaction before
            // rebuilding parent/child tables (`story_claims` & `story_evidence`).
            self.connection
                .pragma_update(None, "foreign_keys", "OFF")
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "disable foreign keys for v8 migration",
                        error,
                    )
                })?;
            let v8_result: DatabaseResult<()> = (|| {
                let tx = self.connection.transaction().map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "begin v8 migration transaction",
                        error,
                    )
                })?;
                tx.execute_batch(MIGRATION_8_SQL).map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "apply v8 story memory hardening migration",
                        error,
                    )
                })?;
                tx.execute(
                    "INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
                     VALUES (?1, ?2)",
                    params![8_i64, now_ms()],
                )
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "record v8 story memory hardening migration",
                        error,
                    )
                })?;
                tx.commit().map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "commit v8 migration",
                        error,
                    )
                })
            })();
            let restore_fk = self
                .connection
                .pragma_update(None, "foreign_keys", "ON")
                .map_err(|error| {
                    DatabaseError::sqlite(
                        DatabaseErrorCode::MigrationFailed,
                        "应用数据存储初始化失败，请重试",
                        "restore foreign keys after v8 migration",
                        error,
                    )
                });
            v8_result?;
            restore_fk?;
        }

        for (version, sql, description) in [
            (9, schema::MIGRATION_9_SQL, "apply v9 watched ranges"),
            (
                10,
                schema::MIGRATION_10_SQL,
                "apply v10 character knowledge",
            ),
            (11, schema::MIGRATION_11_SQL, "apply v11 subtitle assets"),
            (
                12,
                schema::MIGRATION_12_SQL,
                "apply v12 story analysis receipts",
            ),
        ] {
            if current_version >= version {
                continue;
            }
            let result = (|| -> rusqlite::Result<()> {
                let tx = self.connection.transaction()?;
                tx.execute_batch(sql)?;
                tx.commit()
            })();
            result.map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::MigrationFailed,
                    "应用数据存储初始化失败，请重试",
                    description,
                    error,
                )
            })?;
        }

        Ok(())
    }

    pub fn schema_version(&self) -> DatabaseResult<u32> {
        let version = self
            .connection
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |row| row.get::<_, i64>(0),
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储读取失败，请重试",
                    "read schema version",
                    error,
                )
            })?;
        u32::try_from(version).map_err(|_| DatabaseError::unsupported_schema(version.max(0) as u32))
    }

    /// Return whether a named table exists.  This is intentionally small and
    /// read-only, and is useful for diagnostics and migration verification.
    pub fn table_exists(&self, table_name: &str) -> DatabaseResult<bool> {
        self.connection
            .query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1
                )",
                params![table_name],
                |row| row.get(0),
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储读取失败，请重试",
                    "check table existence",
                    error,
                )
            })
    }

    pub fn repository(&self) -> Repository<'_> {
        Repository {
            connection: &self.connection,
        }
    }

    /// Resolve the stable identity represented by an indexed media file.
    ///
    /// Only an authoritative TV match and an explicit season/episode pair are
    /// sufficient to cross the SQLite boundary.  Pending/ignored groups and
    /// files without a complete season/episode address return `None` instead
    /// of deriving a series from a path or guessing missing metadata.
    pub fn episode_identity_for_media(
        &self,
        index: &LibraryIndex,
        media_path: &Path,
    ) -> DatabaseResult<Option<(String, String)>> {
        episode_identity_for_media(index, media_path)
    }

    /// Find an existing episode through the library identity seam.
    ///
    /// This is deliberately read-only.  Creation remains a separate explicit
    /// operation so a caller cannot accidentally persist guessed series data.
    pub fn find_episode_for_media(
        &self,
        index: &LibraryIndex,
        media_path: &Path,
    ) -> DatabaseResult<Option<EpisodeRecord>> {
        let Some((series_stable_id, episode_stable_id)) =
            self.episode_identity_for_media(index, media_path)?
        else {
            return Ok(None);
        };
        self.repository()
            .get_episode_by_identity(&series_stable_id, &episode_stable_id)
    }

    /// Run repository operations atomically.  Any returned error causes the
    /// transaction to be rolled back before the error is returned.
    pub fn transaction<T, F>(&mut self, operation: F) -> DatabaseResult<T>
    where
        F: FnOnce(&Repository<'_>) -> DatabaseResult<T>,
    {
        let transaction = self.connection.transaction().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储写入失败，请重试",
                "begin transaction",
                error,
            )
        })?;
        let result = {
            let repository = Repository {
                connection: &transaction,
            };
            operation(&repository)
        };

        match result {
            Ok(value) => transaction.commit().map(|()| value).map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储写入失败，请重试",
                    "commit transaction",
                    error,
                )
            }),
            Err(error) => {
                // Dropping the transaction also rolls it back.  Keeping the
                // original domain error is more useful to the caller.
                drop(transaction);
                Err(error)
            }
        }
    }

    /// Migrate legacy path-based episode projections to an already-created
    /// authoritative episode in one SQLite transaction.
    ///
    /// The migration is deliberately conservative.  It never deletes the
    /// legacy episode, never invents task keys, and returns a conflict report
    /// without changing rows when a chapter identity, watch position, or
    /// requested task-key rename cannot be proven safe.
    pub fn migrate_legacy_episode(
        &mut self,
        input: &LegacyEpisodeMigration,
    ) -> DatabaseResult<EpisodeMigrationReport> {
        validate_episode_migration(input)?;
        self.transaction(|repository| repository.migrate_legacy_episode(input))
    }

    /// Reset an agent task and purge all associated chapters, drafts, attempts and projections for a complete rerun.
    pub fn reset_agent_task_for_rerun(&mut self, task_id: i64) -> DatabaseResult<AgentTaskRecord> {
        self.transaction(|repository| repository.reset_agent_task_for_rerun(task_id))
    }

    /// Reconcile tasks that were running when the application last exited.
    ///
    /// A desktop process can disappear between an ACP prompt and the final
    /// result write.  These tasks must become explicitly retryable (or
    /// terminal when their attempt budget is exhausted) before the next
    /// worker can claim them; leaving them in `running` would strand them
    /// forever.
    pub fn recover_interrupted_agent_tasks(&mut self) -> DatabaseResult<usize> {
        const RECOVERY_REPORT: &str = "应用关闭时章节任务中断，可重新执行";
        let transaction = self.connection.transaction().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储写入失败，请重试",
                "begin interrupted task recovery",
                error,
            )
        })?;
        transaction
            .execute(
                "UPDATE agent_attempts
                 SET status = 'interrupted', validation_report = ?1, finished_at_ms = ?2
                 WHERE status = 'running'
                   AND task_id IN (
                       SELECT id FROM agent_tasks
                       WHERE status = 'running' AND task_type = 'chapter_segmentation'
                   )",
                params![RECOVERY_REPORT, now_ms()],
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储写入失败，请重试",
                    "recover running attempts",
                    error,
                )
            })?;
        let retryable = transaction
            .execute(
                "UPDATE agent_tasks
                 SET status = 'validation_failure', validation_report = ?1, updated_at_ms = ?2
                 WHERE status = 'running' AND task_type = 'chapter_segmentation'
                   AND attempt_count < max_attempts",
                params![RECOVERY_REPORT, now_ms()],
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储写入失败，请重试",
                    "recover retryable tasks",
                    error,
                )
            })?;
        let terminal = transaction
            .execute(
                "UPDATE agent_tasks
                 SET status = 'failed', validation_report = ?1, updated_at_ms = ?2
                 WHERE status = 'running' AND task_type = 'chapter_segmentation'
                   AND attempt_count >= max_attempts",
                params![RECOVERY_REPORT, now_ms()],
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储写入失败，请重试",
                    "recover exhausted tasks",
                    error,
                )
            })?;
        transaction.commit().map_err(|error| {
            DatabaseError::sqlite(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储写入失败，请重试",
                "commit interrupted task recovery",
                error,
            )
        })?;
        Ok(retryable + terminal)
    }

    /// Insert or replace the chat snapshot owned by one profile/session pair.
    ///
    /// The caller prunes `turns_json` before crossing this boundary; this
    /// method only guards empty and overlong payloads and rejects malformed
    /// JSON so a corrupt snapshot can never silently replace a good one.
    pub fn snapshot_upsert(
        &self,
        profile_id: &str,
        session_id: &str,
        cwd: Option<&str>,
        draft: &str,
        turns_json: &str,
    ) -> DatabaseResult<ChatSnapshotRecord> {
        validate_snapshot_identity(profile_id, session_id)?;
        validate_snapshot_payload(draft, turns_json)?;
        let cwd = normalize_optional_text(cwd);
        self.connection
            .execute(
                "INSERT INTO chat_snapshots(
                    profile_id, session_id, cwd, draft, turns_json, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(profile_id, session_id) DO UPDATE SET
                    cwd = excluded.cwd,
                    draft = excluded.draft,
                    turns_json = excluded.turns_json,
                    updated_at_ms = excluded.updated_at_ms",
                params![profile_id, session_id, cwd, draft, turns_json, now_ms()],
            )
            .map_err(|error| map_write_error("upsert chat snapshot", error))?;
        self.snapshot_get(profile_id, session_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("chat snapshot disappeared after upsert".to_string()),
            )
        })
    }

    /// Read the chat snapshot owned by one profile/session pair.
    pub fn snapshot_get(
        &self,
        profile_id: &str,
        session_id: &str,
    ) -> DatabaseResult<Option<ChatSnapshotRecord>> {
        validate_snapshot_identity(profile_id, session_id)?;
        self.connection
            .query_row(
                "SELECT profile_id, session_id, cwd, draft, turns_json, updated_at_ms
                 FROM chat_snapshots WHERE profile_id = ?1 AND session_id = ?2",
                params![profile_id, session_id],
                map_chat_snapshot_row,
            )
            .optional()
            .map_err(|error| map_read_error("read chat snapshot", error))
    }

    /// Delete the chat snapshot owned by one profile/session pair.
    pub fn snapshot_delete(&self, profile_id: &str, session_id: &str) -> DatabaseResult<bool> {
        validate_snapshot_identity(profile_id, session_id)?;
        let changed = self
            .connection
            .execute(
                "DELETE FROM chat_snapshots WHERE profile_id = ?1 AND session_id = ?2",
                params![profile_id, session_id],
            )
            .map_err(|error| map_write_error("delete chat snapshot", error))?;
        Ok(changed == 1)
    }

    /// Insert or replace the single resume hint owned by one profile.
    ///
    /// Each profile keeps at most one row; a newer session overwrites the
    /// previous hint instead of accumulating history.
    pub fn hint_upsert(
        &self,
        profile_id: &str,
        session_id: &str,
        cwd: &str,
        prompt_revision: Option<&str>,
    ) -> DatabaseResult<AcpSessionHintRecord> {
        require_text(profile_id, "Agent 配置标识不能为空")?;
        require_text(session_id, "Agent 会话标识不能为空")?;
        require_key_length(profile_id, "Agent 配置标识过长，无法保存")?;
        require_key_length(session_id, "Agent 会话标识过长，无法保存")?;
        require_cwd_length(cwd)?;
        let prompt_revision = normalize_optional_text(prompt_revision);
        if let Some(revision) = prompt_revision.as_deref() {
            require_key_length(revision, "提示词版本标识过长，无法保存")?;
        }
        self.connection
            .execute(
                "INSERT INTO acp_session_hints(
                    profile_id, session_id, cwd, updated_at_ms, prompt_revision
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(profile_id) DO UPDATE SET
                    session_id = excluded.session_id,
                    cwd = excluded.cwd,
                    updated_at_ms = excluded.updated_at_ms,
                    prompt_revision = excluded.prompt_revision",
                params![profile_id, session_id, cwd, now_ms(), prompt_revision],
            )
            .map_err(|error| map_write_error("upsert session hint", error))?;
        self.hint_get(profile_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("session hint disappeared after upsert".to_string()),
            )
        })
    }

    /// Read the resume hint owned by one profile.
    pub fn hint_get(&self, profile_id: &str) -> DatabaseResult<Option<AcpSessionHintRecord>> {
        require_text(profile_id, "Agent 配置标识不能为空")?;
        self.connection
            .query_row(
                "SELECT profile_id, session_id, cwd, updated_at_ms, prompt_revision
                 FROM acp_session_hints WHERE profile_id = ?1",
                params![profile_id],
                map_session_hint_row,
            )
            .optional()
            .map_err(|error| map_read_error("read session hint", error))
    }

    /// Delete the resume hint owned by one profile.
    pub fn hint_delete(&self, profile_id: &str) -> DatabaseResult<bool> {
        require_text(profile_id, "Agent 配置标识不能为空")?;
        let changed = self
            .connection
            .execute(
                "DELETE FROM acp_session_hints WHERE profile_id = ?1",
                params![profile_id],
            )
            .map_err(|error| map_write_error("delete session hint", error))?;
        Ok(changed == 1)
    }

    /// Enumerate all known Dawnsight chat sessions across `acp_session_hints`
    /// and `chat_snapshots` for seeding the ACP session ownership registry.
    pub fn list_known_chat_sessions(&self) -> DatabaseResult<Vec<AcpSessionHintRecord>> {
        let mut by_key =
            std::collections::BTreeMap::<(String, String), AcpSessionHintRecord>::new();

        let mut stmt = self
            .connection
            .prepare(
                "SELECT profile_id, session_id, COALESCE(cwd, ''), updated_at_ms, NULL
                 FROM chat_snapshots
                 WHERE TRIM(session_id) != ''",
            )
            .map_err(|error| map_read_error("prepare known chat snapshots", error))?;
        let rows = stmt
            .query_map([], map_session_hint_row)
            .map_err(|error| map_read_error("query known chat snapshots", error))?;
        for row in rows {
            let record = row.map_err(|error| map_read_error("read known chat snapshot", error))?;
            by_key.insert(
                (record.profile_id.clone(), record.session_id.clone()),
                record,
            );
        }

        let mut hint_stmt = self
            .connection
            .prepare(
                "SELECT profile_id, session_id, cwd, updated_at_ms, prompt_revision
                 FROM acp_session_hints
                 WHERE TRIM(session_id) != ''",
            )
            .map_err(|error| map_read_error("prepare known session hints", error))?;
        let hint_rows = hint_stmt
            .query_map([], map_session_hint_row)
            .map_err(|error| map_read_error("query known session hints", error))?;
        for row in hint_rows {
            let record = row.map_err(|error| map_read_error("read known session hint", error))?;
            let key = (record.profile_id.clone(), record.session_id.clone());
            by_key
                .entry(key)
                .and_modify(|existing| {
                    if !record.cwd.trim().is_empty() {
                        existing.cwd = record.cwd.clone();
                    }
                    if record.prompt_revision.is_some() {
                        existing.prompt_revision = record.prompt_revision.clone();
                    }
                    if record.updated_at_ms > existing.updated_at_ms {
                        existing.updated_at_ms = record.updated_at_ms;
                    }
                })
                .or_insert(record);
        }

        Ok(by_key.into_values().collect())
    }

    fn configure(&mut self, in_memory: bool) -> DatabaseResult<()> {
        self.connection
            .busy_timeout(BUSY_TIMEOUT)
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::OpenFailed,
                    "无法初始化应用数据存储",
                    "set busy timeout",
                    error,
                )
            })?;
        self.connection
            .pragma_update(None, "foreign_keys", "ON")
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::OpenFailed,
                    "无法初始化应用数据存储",
                    "enable foreign keys",
                    error,
                )
            })?;
        self.connection
            .pragma_update(
                None,
                "journal_mode",
                if in_memory { "MEMORY" } else { "WAL" },
            )
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::OpenFailed,
                    "无法初始化应用数据存储",
                    "configure journal mode",
                    error,
                )
            })?;
        self.connection
            .pragma_update(None, "synchronous", "NORMAL")
            .map_err(|error| {
                DatabaseError::sqlite(
                    DatabaseErrorCode::OpenFailed,
                    "无法初始化应用数据存储",
                    "configure synchronous mode",
                    error,
                )
            })
    }
}

/// Repository methods operate on either a regular connection or the
/// connection borrowed from `Database::transaction`.
pub struct Repository<'connection> {
    pub(super) connection: &'connection Connection,
}

fn episode_identity_for_media(
    index: &LibraryIndex,
    media_path: &Path,
) -> DatabaseResult<Option<(String, String)>> {
    require_text(&index.root, "媒体库根目录不能为空")?;
    let media_key = normalized_path_key(media_path);
    let Some(file) = index.files.iter().find(|file| {
        normalized_path_key(&Path::new(&index.root).join(&file.relative_path)) == media_key
    }) else {
        return Ok(None);
    };

    let Some(group) = index
        .groups
        .iter()
        .find(|group| group.key == file.group_key)
    else {
        return Ok(None);
    };
    if group.kind != MediaGroupKind::Series {
        return Ok(None);
    }

    let GroupResolution::Matched {
        tmdb_id,
        media_type: MetadataMediaType::Tv,
    } = &group.resolution
    else {
        // A local group name or a media path is not enough to prove series
        // identity.  Leave it unresolved until the library has an explicit
        // match or another trusted identity source.
        return Ok(None);
    };
    let (Some(season), Some(episode)) = (file.season, file.episode) else {
        // Do not collapse a bare episode number into season 1 here.  That
        // naming convention is useful for display, but is not authoritative
        // enough for a durable cross-path identity.
        return Ok(None);
    };
    if season == 0 || episode == 0 {
        return Ok(None);
    }

    Ok(Some((
        format!("tmdb:tv:{tmdb_id}"),
        format!("s{season:02}e{episode:02}"),
    )))
}

fn normalized_path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase()
}

pub(super) fn map_write_error(operation: &str, error: rusqlite::Error) -> DatabaseError {
    if error
        .to_string()
        .to_ascii_lowercase()
        .contains("constraint")
    {
        DatabaseError::sqlite(
            DatabaseErrorCode::ConstraintViolation,
            "应用数据存储约束不满足，请检查输入",
            operation,
            error,
        )
    } else {
        DatabaseError::sqlite(
            DatabaseErrorCode::QueryFailed,
            "应用数据存储写入失败，请重试",
            operation,
            error,
        )
    }
}

pub(super) fn map_read_error(operation: &str, error: rusqlite::Error) -> DatabaseError {
    DatabaseError::sqlite(
        DatabaseErrorCode::QueryFailed,
        "应用数据存储读取失败，请重试",
        operation,
        error,
    )
}

pub(super) fn require_text(value: &str, message: &'static str) -> DatabaseResult<()> {
    if value.trim().is_empty() {
        Err(DatabaseError::invalid_input(message))
    } else {
        Ok(())
    }
}

/// Snapshot keys are short caller-owned identifiers, never paths.
const MAX_SNAPSHOT_KEY_LEN: usize = 256;
/// Working directories stay small; overlong values are rejected, not trimmed.
const MAX_CWD_LEN: usize = 4096;
/// Drafts are plain text edited by the user; anything larger is a caller bug.
const MAX_SNAPSHOT_DRAFT_LEN: usize = 200_000;
/// Turn history is pruned by the caller; the store only rejects absurd sizes.
const MAX_SNAPSHOT_TURNS_LEN: usize = 1_000_000;

fn validate_snapshot_identity(profile_id: &str, session_id: &str) -> DatabaseResult<()> {
    require_text(profile_id, "Agent 配置标识不能为空")?;
    require_key_length(profile_id, "Agent 配置标识过长，无法保存")?;
    require_key_length(session_id, "Agent 会话标识过长，无法保存")?;
    Ok(())
}

fn validate_snapshot_payload(draft: &str, turns_json: &str) -> DatabaseResult<()> {
    if draft.len() > MAX_SNAPSHOT_DRAFT_LEN {
        return Err(DatabaseError::invalid_input("聊天草稿过长，无法保存"));
    }
    if turns_json.trim().is_empty() {
        return Err(DatabaseError::invalid_input("聊天记录不能为空"));
    }
    if turns_json.len() > MAX_SNAPSHOT_TURNS_LEN {
        return Err(DatabaseError::invalid_input("聊天记录过长，无法保存"));
    }
    let parsed: serde_json::Value = serde_json::from_str(turns_json)
        .map_err(|_| DatabaseError::invalid_input("聊天记录格式无效，无法保存"))?;
    let turns = parsed
        .as_array()
        .ok_or_else(|| DatabaseError::invalid_input("聊天记录格式无效，无法保存"))?;
    if turns.is_empty() && draft.trim().is_empty() {
        return Err(DatabaseError::invalid_input("聊天草稿不能为空"));
    }
    Ok(())
}

fn require_key_length(value: &str, message: &'static str) -> DatabaseResult<()> {
    if value.len() > MAX_SNAPSHOT_KEY_LEN {
        Err(DatabaseError::invalid_input(message))
    } else {
        Ok(())
    }
}

fn require_cwd_length(cwd: &str) -> DatabaseResult<()> {
    if cwd.len() > MAX_CWD_LEN {
        Err(DatabaseError::invalid_input("工作目录无效，无法保存"))
    } else {
        Ok(())
    }
}

pub(super) fn normalize_optional_text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

pub(super) fn validate_time_bounds(start_ms: i64, end_ms: i64) -> DatabaseResult<()> {
    if start_ms < 0 || end_ms <= start_ms {
        return Err(DatabaseError::invalid_input("章节结束时间必须晚于开始时间"));
    }
    Ok(())
}

pub(super) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            duration.as_millis().min(i64::MAX as u128) as i64
        })
}
