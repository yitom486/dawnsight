use rusqlite::{params, OptionalExtension};

use super::models::{
    map_agent_attempt_row, map_agent_task_row, map_question_candidate_row, map_watch_feed_item_row,
};
use super::{
    map_read_error, map_write_error, now_ms, require_text, AgentAttemptRecord, AgentTaskRecord,
    DatabaseError, DatabaseErrorCode, DatabaseResult, NewAgentAttempt, NewAgentTask,
    NewQuestionCandidate, NewWatchFeedItem, QuestionCandidateRecord, Repository,
    WatchFeedItemRecord,
};

impl Repository<'_> {
    pub fn insert_agent_task(&self, input: &NewAgentTask) -> DatabaseResult<i64> {
        validate_new_agent_task(input)?;
        self.connection
            .execute(
                "INSERT INTO agent_tasks(
                    task_key, task_type, episode_id, chapter_id, status, session_id,
                    prompt_version, output_contract_version, attempt_count, retry_count,
                    max_attempts, validation_report, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, ?9, ?10, ?11, ?11)",
                params![
                    input.task_key,
                    input.task_type,
                    input.episode_id,
                    input.chapter_id,
                    input.status,
                    input.session_id,
                    input.prompt_version,
                    input.output_contract_version,
                    input.max_attempts,
                    input.validation_report,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert agent task", error))
    }

    /// Read an agent task using its stable, caller-owned idempotency key.
    pub fn get_agent_task_by_key(&self, task_key: &str) -> DatabaseResult<Option<AgentTaskRecord>> {
        require_text(task_key, "任务标识不能为空")?;
        self.connection
            .query_row(
                "SELECT id, task_key, task_type, episode_id, chapter_id, status, session_id,
                        prompt_version, output_contract_version, attempt_count, retry_count,
                        max_attempts, validation_report, output_json, created_at_ms, updated_at_ms
                 FROM agent_tasks WHERE task_key = ?1",
                params![task_key],
                map_agent_task_row,
            )
            .optional()
            .map_err(|error| map_read_error("read agent task by key", error))
    }

    /// Return the task when it is still eligible to occupy the active slot.
    /// Validation failures remain active while another attempt is available.
    pub fn get_active_agent_task_by_key(
        &self,
        task_key: &str,
    ) -> DatabaseResult<Option<AgentTaskRecord>> {
        let task = self.get_agent_task_by_key(task_key)?;
        Ok(task.filter(is_active_agent_task))
    }

    pub fn is_agent_task_active(&self, task_key: &str) -> DatabaseResult<bool> {
        Ok(self.get_active_agent_task_by_key(task_key)?.is_some())
    }

    /// Atomically claim an eligible task for execution.
    ///
    /// The conditional update is deliberately a single SQLite statement.  It
    /// prevents two callers from both observing an eligible task and moving it
    /// to `running`; only the statement that updates one row receives the
    /// updated record.  Validation failures can be claimed again while an
    /// attempt remains, but a running, succeeded, or failed task cannot be
    /// claimed a second time.
    pub fn claim_agent_task_by_key(
        &self,
        task_key: &str,
    ) -> DatabaseResult<Option<AgentTaskRecord>> {
        require_text(task_key, "任务标识不能为空")?;
        self.connection
            .query_row(
                "UPDATE agent_tasks
                 SET status = 'running',
                     attempt_count = attempt_count + 1,
                     updated_at_ms = ?1
                 WHERE task_key = ?2
                   AND status IN ('pending', 'validation_failure')
                   AND attempt_count < max_attempts
                 RETURNING id, task_key, task_type, episode_id, chapter_id, status,
                           session_id, prompt_version, output_contract_version,
                           attempt_count, retry_count, max_attempts, validation_report,
                           output_json, created_at_ms, updated_at_ms",
                params![now_ms(), task_key],
                map_agent_task_row,
            )
            .optional()
            .map_err(|error| map_write_error("claim agent task", error))
    }

    /// Create a task only when its key has not been seen before, then return
    /// the durable row.  The unique key and conflict clause make repeated
    /// clicks idempotent without moving UI policy into this crate.
    pub fn get_or_create_agent_task(
        &self,
        input: &NewAgentTask,
    ) -> DatabaseResult<AgentTaskRecord> {
        validate_new_agent_task(input)?;
        self.connection
            .execute(
                "INSERT INTO agent_tasks(
                    task_key, task_type, episode_id, chapter_id, status, session_id,
                    prompt_version, output_contract_version, attempt_count, retry_count,
                    max_attempts, validation_report, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 0, ?9, ?10, ?11, ?11)
                 ON CONFLICT(task_key) DO NOTHING",
                params![
                    input.task_key,
                    input.task_type,
                    input.episode_id,
                    input.chapter_id,
                    input.status,
                    input.session_id,
                    input.prompt_version,
                    input.output_contract_version,
                    input.max_attempts,
                    input.validation_report,
                    now_ms(),
                ],
            )
            .map_err(|error| map_write_error("create agent task idempotently", error))?;

        self.get_agent_task_by_key(&input.task_key)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("agent task was not available after idempotent create".to_string()),
            )
        })
    }

    pub fn get_agent_task(&self, id: i64) -> DatabaseResult<Option<AgentTaskRecord>> {
        self.connection
            .query_row(
                "SELECT id, task_key, task_type, episode_id, chapter_id, status, session_id,
                        prompt_version, output_contract_version, attempt_count, retry_count,
                        max_attempts, validation_report, output_json, created_at_ms, updated_at_ms
                 FROM agent_tasks WHERE id = ?1",
                params![id],
                map_agent_task_row,
            )
            .optional()
            .map_err(|error| map_read_error("read agent task", error))
    }

    pub fn update_agent_task_status(
        &self,
        id: i64,
        status: &str,
        attempt_count: i64,
        retry_count: i64,
        validation_report: Option<&str>,
    ) -> DatabaseResult<bool> {
        require_text(status, "任务状态不能为空")?;
        if attempt_count < 0 || retry_count < 0 {
            return Err(DatabaseError::invalid_input("任务尝试次数不能为负数"));
        }
        let max_attempts = self
            .connection
            .query_row(
                "SELECT max_attempts FROM agent_tasks WHERE id = ?1",
                params![id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("read agent task attempt limit", error))?;
        if max_attempts.is_some_and(|max_attempts| attempt_count > max_attempts) {
            return Err(DatabaseError::max_attempts_exceeded());
        }
        let changed = self
            .connection
            .execute(
                "UPDATE agent_tasks
                 SET status = ?1, attempt_count = ?2, retry_count = ?3,
                     validation_report = ?4, updated_at_ms = ?5
                 WHERE id = ?6",
                params![
                    status,
                    attempt_count,
                    retry_count,
                    validation_report,
                    now_ms(),
                    id
                ],
            )
            .map_err(|error| map_write_error("update agent task", error))?;
        Ok(changed == 1)
    }

    pub fn update_agent_task_status_by_key(
        &self,
        task_key: &str,
        status: &str,
        attempt_count: i64,
        retry_count: i64,
        validation_report: Option<&str>,
    ) -> DatabaseResult<bool> {
        let task = self.get_agent_task_by_key(task_key)?;
        let Some(task) = task else {
            return Ok(false);
        };
        self.update_agent_task_status(
            task.id,
            status,
            attempt_count,
            retry_count,
            validation_report,
        )
    }

    pub fn update_agent_task_scope(
        &self,
        id: i64,
        episode_id: Option<i64>,
        chapter_id: Option<i64>,
    ) -> DatabaseResult<bool> {
        let changed = self
            .connection
            .execute(
                "UPDATE agent_tasks
                 SET episode_id = ?1, chapter_id = ?2, updated_at_ms = ?3
                 WHERE id = ?4",
                params![episode_id, chapter_id, now_ms(), id],
            )
            .map_err(|error| map_write_error("update agent task scope", error))?;
        Ok(changed == 1)
    }

    /// Store a validated structured result together with the terminal task
    /// state. The caller validates the JSON against the task contract first.
    pub fn complete_agent_task(
        &self,
        id: i64,
        status: &str,
        attempt_count: i64,
        retry_count: i64,
        validation_report: Option<&str>,
        output_json: &str,
    ) -> DatabaseResult<bool> {
        require_text(status, "任务状态不能为空")?;
        require_text(output_json, "任务输出不能为空")?;
        if attempt_count < 0 || retry_count < 0 {
            return Err(DatabaseError::invalid_input("任务尝试次数不能为负数"));
        }
        let max_attempts = self
            .connection
            .query_row(
                "SELECT max_attempts FROM agent_tasks WHERE id = ?1",
                params![id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("read agent task attempt limit", error))?;
        if max_attempts.is_some_and(|max_attempts| attempt_count > max_attempts) {
            return Err(DatabaseError::max_attempts_exceeded());
        }
        let changed = self
            .connection
            .execute(
                "UPDATE agent_tasks
                 SET status = ?1, attempt_count = ?2, retry_count = ?3,
                     validation_report = ?4, output_json = ?5, updated_at_ms = ?6
                 WHERE id = ?7",
                params![
                    status,
                    attempt_count,
                    retry_count,
                    validation_report,
                    output_json,
                    now_ms(),
                    id
                ],
            )
            .map_err(|error| map_write_error("complete agent task", error))?;
        Ok(changed == 1)
    }

    /// Reset an agent task and purge all associated chapters, drafts, attempts and projections for a complete rerun.
    ///
    /// This is used when a terminal task (e.g. succeeded or exhausted failed) is restarted
    /// by the user, starting fresh from attempt 0 with clean state.
    pub fn reset_agent_task_for_rerun(&self, task_id: i64) -> DatabaseResult<AgentTaskRecord> {
        let _task = self.get_agent_task(task_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "任务不存在，无法重新执行",
                Some("agent task not found for rerun reset".to_string()),
            )
        })?;

        // 1. Purge all chapters linked to this task.
        // ON DELETE CASCADE on episode_chapters also removes revisions, assets, and chapter-scoped items.
        self.connection
            .execute(
                "DELETE FROM episode_chapters
                 WHERE id IN (SELECT chapter_id FROM agent_task_chapters WHERE task_id = ?1)",
                params![task_id],
            )
            .map_err(|error| map_write_error("purge chapters for task rerun", error))?;

        // 2. Explicitly clean agent_task_chapters, feed items and question candidates tied to this task
        self.connection
            .execute(
                "DELETE FROM agent_task_chapters WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(|error| map_write_error("purge task chapters mapping for rerun", error))?;

        self.connection
            .execute(
                "DELETE FROM watch_feed_items WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(|error| map_write_error("purge watch feed items for rerun", error))?;

        self.connection
            .execute(
                "DELETE FROM question_candidates WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(|error| map_write_error("purge question candidates for rerun", error))?;

        // 3. Purge previous attempts
        self.connection
            .execute(
                "DELETE FROM agent_attempts WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(|error| map_write_error("purge agent attempts for rerun", error))?;

        // 4. Reset task to pending with clean counters and reports
        self.connection
            .execute(
                "UPDATE agent_tasks
                 SET status = 'pending',
                     attempt_count = 0,
                     retry_count = 0,
                     validation_report = NULL,
                     output_json = NULL,
                     updated_at_ms = ?1
                 WHERE id = ?2",
                params![now_ms(), task_id],
            )
            .map_err(|error| map_write_error("reset agent task for rerun", error))?;

        self.get_agent_task(task_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "任务重置后读取失败",
                Some("agent task not found after reset".to_string()),
            )
        })
    }

    pub fn update_agent_task_session_id(
        &self,
        task_key: &str,
        session_id: Option<&str>,
    ) -> DatabaseResult<bool> {
        require_text(task_key, "任务标识不能为空")?;
        if let Some(session_id) = session_id {
            require_text(session_id, "Agent 会话标识不能为空")?;
        }
        let changed = self
            .connection
            .execute(
                "UPDATE agent_tasks
                 SET session_id = ?1, updated_at_ms = ?2
                 WHERE task_key = ?3",
                params![session_id, now_ms(), task_key],
            )
            .map_err(|error| map_write_error("update agent task session", error))?;
        Ok(changed == 1)
    }

    pub fn insert_agent_attempt(&self, input: &NewAgentAttempt) -> DatabaseResult<i64> {
        require_text(&input.attempt_kind, "任务尝试类型不能为空")?;
        require_text(&input.status, "任务尝试状态不能为空")?;
        require_text(&input.prompt_version, "提示词版本不能为空")?;
        if input.attempt_number < 1 {
            return Err(DatabaseError::invalid_input("任务尝试序号必须大于零"));
        }
        let max_attempts = self
            .connection
            .query_row(
                "SELECT max_attempts FROM agent_tasks WHERE id = ?1",
                params![input.task_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("read agent task attempt limit", error))?;
        if max_attempts.is_some_and(|max_attempts| input.attempt_number > max_attempts) {
            return Err(DatabaseError::max_attempts_exceeded());
        }
        self.connection
            .execute(
                "INSERT INTO agent_attempts(
                    task_id, attempt_number, attempt_kind, status, prompt_version,
                    validation_report, started_at_ms, finished_at_ms, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    input.task_id,
                    input.attempt_number,
                    input.attempt_kind,
                    input.status,
                    input.prompt_version,
                    input.validation_report,
                    input.started_at_ms,
                    input.finished_at_ms,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert agent attempt", error))
    }

    pub fn update_agent_attempt_status(
        &self,
        id: i64,
        status: &str,
        validation_report: Option<&str>,
        finished_at_ms: i64,
    ) -> DatabaseResult<bool> {
        require_text(status, "任务尝试状态不能为空")?;
        let changed = self
            .connection
            .execute(
                "UPDATE agent_attempts
                 SET status = ?1, validation_report = ?2, finished_at_ms = ?3
                 WHERE id = ?4",
                params![status, validation_report, finished_at_ms, id],
            )
            .map_err(|error| map_write_error("update agent attempt", error))?;
        Ok(changed == 1)
    }

    pub fn get_agent_attempt(&self, id: i64) -> DatabaseResult<Option<AgentAttemptRecord>> {
        self.connection
            .query_row(
                "SELECT id, task_id, attempt_number, attempt_kind, status, prompt_version,
                        validation_report, started_at_ms, finished_at_ms, created_at_ms
                 FROM agent_attempts WHERE id = ?1",
                params![id],
                map_agent_attempt_row,
            )
            .optional()
            .map_err(|error| map_read_error("read agent attempt", error))
    }

    pub fn insert_question_candidate(&self, input: &NewQuestionCandidate) -> DatabaseResult<i64> {
        require_text(&input.question, "问题候选不能为空")?;
        require_text(&input.source, "问题候选来源不能为空")?;
        require_text(&input.spoiler_level, "问题候选剧透等级不能为空")?;
        require_text(&input.dedupe_fingerprint, "问题候选指纹不能为空")?;
        self.connection
            .execute(
                "INSERT INTO question_candidates(
                    episode_id, chapter_id, task_id, question, source, spoiler_level,
                    batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    input.episode_id,
                    input.chapter_id,
                    input.task_id,
                    input.question,
                    input.source,
                    input.spoiler_level,
                    input.batch_key,
                    input.dedupe_fingerprint,
                    input.is_user_defined,
                    input.selected_at_ms,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert question candidate", error))
    }

    pub fn get_question_candidate(
        &self,
        id: i64,
    ) -> DatabaseResult<Option<QuestionCandidateRecord>> {
        self.connection
            .query_row(
                "SELECT id, episode_id, chapter_id, task_id, question, source, spoiler_level,
                        batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 FROM question_candidates WHERE id = ?1",
                params![id],
                map_question_candidate_row,
            )
            .optional()
            .map_err(|error| map_read_error("read question candidate", error))
    }

    /// Read all question candidates projected for one episode.
    pub fn list_question_candidates_by_episode(
        &self,
        episode_id: i64,
    ) -> DatabaseResult<Vec<QuestionCandidateRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, episode_id, chapter_id, task_id, question, source, spoiler_level,
                        batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 FROM question_candidates
                 WHERE episode_id = ?1
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(|error| map_read_error("prepare question candidates", error))?;
        let rows = statement
            .query_map(params![episode_id], map_question_candidate_row)
            .map_err(|error| map_read_error("list question candidates", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read question candidates", error))
    }

    /// Read question candidates for one chapter without requiring callers to
    /// load and filter the entire episode projection.  The chapter detail
    /// boundary uses this method to keep the UI projection episode-scoped and
    /// chapter-specific while preserving the existing schema.
    pub fn list_question_candidates_by_chapter(
        &self,
        chapter_id: i64,
    ) -> DatabaseResult<Vec<QuestionCandidateRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, episode_id, chapter_id, task_id, question, source, spoiler_level,
                        batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 FROM question_candidates
                 WHERE chapter_id = ?1
                 ORDER BY created_at_ms ASC, id ASC",
            )
            .map_err(|error| map_read_error("prepare question candidates by chapter", error))?;
        let rows = statement
            .query_map(params![chapter_id], map_question_candidate_row)
            .map_err(|error| map_read_error("list question candidates by chapter", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read question candidates by chapter", error))
    }

    pub fn insert_question_candidate_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        input: &NewQuestionCandidate,
    ) -> DatabaseResult<QuestionCandidateRecord> {
        let chapter_id = input
            .chapter_id
            .ok_or_else(|| DatabaseError::invalid_input("问题候选必须关联章节"))?;
        self.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
        if input.episode_id != Some(episode_id) || input.task_id != Some(task_id) {
            return Err(DatabaseError::invalid_input("问题候选超出章节任务范围"));
        }
        require_text(&input.dedupe_fingerprint, "问题候选指纹不能为空")?;
        self.connection
            .execute(
                "INSERT INTO question_candidates(
                    episode_id, chapter_id, task_id, question, source, spoiler_level,
                    batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(dedupe_fingerprint) DO UPDATE SET
                    episode_id = excluded.episode_id,
                    chapter_id = excluded.chapter_id,
                    task_id = excluded.task_id,
                    question = excluded.question,
                    source = excluded.source,
                    spoiler_level = excluded.spoiler_level,
                    batch_key = excluded.batch_key,
                    is_user_defined = excluded.is_user_defined,
                    selected_at_ms = excluded.selected_at_ms",
                params![
                    input.episode_id,
                    input.chapter_id,
                    input.task_id,
                    input.question,
                    input.source,
                    input.spoiler_level,
                    input.batch_key,
                    input.dedupe_fingerprint,
                    input.is_user_defined,
                    input.selected_at_ms,
                    now_ms(),
                ],
            )
            .map_err(|error| map_write_error("insert question candidate for task", error))?;
        self.connection
            .query_row(
                "SELECT id, episode_id, chapter_id, task_id, question, source, spoiler_level,
                        batch_key, dedupe_fingerprint, is_user_defined, selected_at_ms, created_at_ms
                 FROM question_candidates WHERE dedupe_fingerprint = ?1",
                params![input.dedupe_fingerprint],
                map_question_candidate_row,
            )
            .map_err(|error| map_read_error("read question candidate after idempotent insert", error))
    }

    pub fn remove_stale_draft_questions_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        chapter_id: i64,
        batch_key: &str,
        keep_fingerprints: &[String],
    ) -> DatabaseResult<()> {
        let candidates = self.list_question_candidates_by_episode(episode_id)?;
        for candidate in candidates {
            if candidate.task_id == Some(task_id)
                && candidate.chapter_id == Some(chapter_id)
                && candidate.batch_key.as_deref() == Some(batch_key)
                && candidate.selected_at_ms.is_none()
                && !keep_fingerprints.contains(&candidate.dedupe_fingerprint)
            {
                self.connection
                    .execute(
                        "DELETE FROM question_candidates WHERE id = ?1",
                        params![candidate.id],
                    )
                    .map_err(|error| map_write_error("remove stale draft question", error))?;
            }
        }
        Ok(())
    }

    pub fn insert_watch_feed_item(&self, input: &NewWatchFeedItem) -> DatabaseResult<i64> {
        require_text(&input.item_type, "信息流项目类型不能为空")?;
        require_text(&input.source, "信息流项目来源不能为空")?;
        require_text(&input.content, "信息流项目内容不能为空")?;
        require_text(&input.spoiler_level, "信息流项目剧透等级不能为空")?;
        require_text(&input.content_version, "信息流内容版本不能为空")?;
        require_text(&input.dedupe_key, "信息流项目幂等键不能为空")?;
        self.connection
            .execute(
                "INSERT INTO watch_feed_items(
                    episode_id, chapter_id, revision_id, task_id, item_type, source,
                    content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    input.episode_id,
                    input.chapter_id,
                    input.revision_id,
                    input.task_id,
                    input.item_type,
                    input.source,
                    input.content,
                    input.spoiler_level,
                    input.content_version,
                    input.dedupe_key,
                    input.published_at_ms,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert watch feed item", error))
    }

    pub fn get_watch_feed_item(&self, id: i64) -> DatabaseResult<Option<WatchFeedItemRecord>> {
        self.connection
            .query_row(
                "SELECT id, episode_id, chapter_id, revision_id, task_id, item_type, source,
                        content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                 FROM watch_feed_items WHERE id = ?1",
                params![id],
                map_watch_feed_item_row,
            )
            .optional()
            .map_err(|error| map_read_error("read watch feed item", error))
    }

    /// Read the durable watch-feed projection for one episode only.
    pub fn list_watch_feed_items_by_episode(
        &self,
        episode_id: i64,
    ) -> DatabaseResult<Vec<WatchFeedItemRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, episode_id, chapter_id, revision_id, task_id, item_type, source,
                        content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                 FROM watch_feed_items
                 WHERE episode_id = ?1
                 ORDER BY COALESCE(published_at_ms, created_at_ms) ASC, id ASC",
            )
            .map_err(|error| map_read_error("prepare watch feed items", error))?;
        let rows = statement
            .query_map(params![episode_id], map_watch_feed_item_row)
            .map_err(|error| map_read_error("list watch feed items", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read watch feed items", error))
    }

    pub fn insert_draft_feed_item_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        input: &NewWatchFeedItem,
    ) -> DatabaseResult<WatchFeedItemRecord> {
        let chapter_id = input
            .chapter_id
            .ok_or_else(|| DatabaseError::invalid_input("章节信息流必须关联章节"))?;
        self.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
        if input.episode_id != Some(episode_id) || input.task_id != Some(task_id) {
            return Err(DatabaseError::invalid_input("信息流草稿超出章节任务范围"));
        }
        let existing = self
            .connection
            .query_row(
                "SELECT id, episode_id, chapter_id, revision_id, task_id, item_type, source,
                        content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                 FROM watch_feed_items WHERE dedupe_key = ?1",
                params![input.dedupe_key],
                map_watch_feed_item_row,
            )
            .optional()
            .map_err(|error| map_read_error("read stable draft feed item", error))?;
        if existing
            .as_ref()
            .is_some_and(|item| item.published_at_ms.is_some())
        {
            return Err(DatabaseError::invalid_input(
                "已发布信息流不能被草稿重试覆盖",
            ));
        }
        if existing.is_some() {
            self.connection
                .execute(
                    "UPDATE watch_feed_items
                     SET episode_id = ?1, chapter_id = ?2, revision_id = ?3,
                         task_id = ?4, item_type = ?5, source = ?6, content = ?7,
                         spoiler_level = ?8, content_version = ?9, published_at_ms = NULL
                     WHERE dedupe_key = ?10",
                    params![
                        input.episode_id,
                        input.chapter_id,
                        input.revision_id,
                        input.task_id,
                        input.item_type,
                        input.source,
                        input.content,
                        input.spoiler_level,
                        input.content_version,
                        input.dedupe_key,
                    ],
                )
                .map(|_| ())
                .map_err(|error| map_write_error("update draft feed item", error))?;
        } else {
            self.connection
                .execute(
                    "INSERT INTO watch_feed_items(
                        episode_id, chapter_id, revision_id, task_id, item_type, source,
                        content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                    params![
                        input.episode_id,
                        input.chapter_id,
                        input.revision_id,
                        input.task_id,
                        input.item_type,
                        input.source,
                        input.content,
                        input.spoiler_level,
                        input.content_version,
                        input.dedupe_key,
                        input.published_at_ms,
                        now_ms(),
                    ],
                )
                .map(|_| ())
                .map_err(|error| map_write_error("insert draft feed item for task", error))?;
        }
        self.connection
            .query_row(
                "SELECT id, episode_id, chapter_id, revision_id, task_id, item_type, source,
                        content, spoiler_level, content_version, dedupe_key, published_at_ms, created_at_ms
                 FROM watch_feed_items WHERE dedupe_key = ?1",
                params![input.dedupe_key],
                map_watch_feed_item_row,
            )
            .map_err(|error| map_read_error("read feed item after idempotent insert", error))
    }

    pub fn remove_stale_draft_feed_items_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        chapter_id: i64,
        draft_key: &str,
        keep_item_types: &[String],
    ) -> DatabaseResult<()> {
        let prefix = format!("chapter-feed:{task_id}:{chapter_id}:{draft_key}:");
        let items = self.list_watch_feed_items_by_episode(episode_id)?;
        for item in items {
            if item.task_id == Some(task_id)
                && item.chapter_id == Some(chapter_id)
                && item.dedupe_key.starts_with(&prefix)
                && item.published_at_ms.is_none()
                && !keep_item_types.contains(&item.item_type)
            {
                self.connection
                    .execute(
                        "DELETE FROM watch_feed_items WHERE id = ?1",
                        params![item.id],
                    )
                    .map_err(|error| map_write_error("remove stale draft feed item", error))?;
            }
        }
        Ok(())
    }
}

fn validate_new_agent_task(input: &NewAgentTask) -> DatabaseResult<()> {
    require_text(&input.task_key, "任务标识不能为空")?;
    require_text(&input.task_type, "任务类型不能为空")?;
    require_text(&input.status, "任务状态不能为空")?;
    require_text(&input.prompt_version, "提示词版本不能为空")?;
    if input.max_attempts < 1 {
        return Err(DatabaseError::invalid_input("任务最大尝试次数必须大于零"));
    }
    Ok(())
}

fn is_active_agent_task(task: &AgentTaskRecord) -> bool {
    matches!(
        task.status.as_str(),
        "pending" | "running" | "validation_failure"
    ) && task.attempt_count < task.max_attempts
}
