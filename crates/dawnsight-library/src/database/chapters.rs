use rusqlite::{params, OptionalExtension};

use super::models::{map_chapter_asset_row, map_chapter_revision_row, map_chapter_row};
use super::{
    map_read_error, map_write_error, now_ms, require_text, validate_time_bounds,
    ChapterAssetRecord, ChapterRecord, ChapterRevisionRecord, DatabaseError, DatabaseErrorCode,
    DatabaseResult, NewChapter, NewChapterAsset, NewChapterRevision, Repository,
};

impl Repository<'_> {
    pub fn insert_chapter(&self, input: &NewChapter) -> DatabaseResult<i64> {
        validate_time_bounds(input.start_ms, input.end_ms)?;
        require_text(&input.stable_id, "章节标识不能为空")?;
        require_text(&input.source, "章节来源不能为空")?;
        require_text(&input.spoiler_level, "章节剧透等级不能为空")?;
        self.connection
            .execute(
                "INSERT INTO episode_chapters(
                    episode_id, stable_id, source, start_ms, end_ms, spoiler_level,
                    title, mainline, status, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                params![
                    input.episode_id,
                    input.stable_id,
                    input.source,
                    input.start_ms,
                    input.end_ms,
                    input.spoiler_level,
                    input.title,
                    input.mainline,
                    input.status,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert chapter", error))
    }

    pub fn get_chapter(&self, id: i64) -> DatabaseResult<Option<ChapterRecord>> {
        self.connection
            .query_row(
                "SELECT id, episode_id, stable_id, source, start_ms, end_ms,
                        spoiler_level, title, mainline, status, created_at_ms, updated_at_ms
                 FROM episode_chapters WHERE id = ?1",
                params![id],
                map_chapter_row,
            )
            .optional()
            .map_err(|error| map_read_error("read chapter", error))
    }

    /// Read all chapters belonging to an episode in playback order.
    pub fn list_chapters_by_episode(&self, episode_id: i64) -> DatabaseResult<Vec<ChapterRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, episode_id, stable_id, source, start_ms, end_ms,
                        spoiler_level, title, mainline, status, created_at_ms, updated_at_ms
                 FROM episode_chapters
                 WHERE episode_id = ?1
                 ORDER BY start_ms ASC, end_ms ASC, id ASC",
            )
            .map_err(|error| map_read_error("prepare chapters by episode", error))?;
        let rows = statement
            .query_map(params![episode_id], map_chapter_row)
            .map_err(|error| map_read_error("list chapters by episode", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read chapters by episode", error))
    }

    /// Return one chapter by its episode-local stable id.
    pub fn get_chapter_by_stable_id(
        &self,
        episode_id: i64,
        stable_id: &str,
    ) -> DatabaseResult<Option<ChapterRecord>> {
        require_text(stable_id, "章节标识不能为空")?;
        self.connection
            .query_row(
                "SELECT id, episode_id, stable_id, source, start_ms, end_ms,
                        spoiler_level, title, mainline, status, created_at_ms, updated_at_ms
                 FROM episode_chapters
                 WHERE episode_id = ?1 AND stable_id = ?2",
                params![episode_id, stable_id],
                map_chapter_row,
            )
            .optional()
            .map_err(|error| map_read_error("read chapter by stable id", error))
    }

    /// Assert and record the task-to-chapter relationship used by Chapter
    /// Agent tools.  The relationship is separate from `agent_tasks.chapter_id`
    /// because one outline task may own more than one chapter.
    pub fn ensure_agent_task_chapter_scope(
        &self,
        task_id: i64,
        episode_id: i64,
        chapter_id: i64,
    ) -> DatabaseResult<()> {
        let task = self
            .get_agent_task(task_id)?
            .ok_or_else(|| DatabaseError::invalid_input("章节任务不存在"))?;
        if !task.task_type.starts_with("chapter") || task.episode_id != Some(episode_id) {
            return Err(DatabaseError::invalid_input("章节任务与集数不匹配"));
        }
        let chapter = self
            .get_chapter(chapter_id)?
            .ok_or_else(|| DatabaseError::invalid_input("章节不存在"))?;
        if chapter.episode_id != episode_id {
            return Err(DatabaseError::invalid_input("章节不属于当前集数"));
        }

        let other_task = self
            .connection
            .query_row(
                "SELECT task_id FROM agent_task_chapters
                 WHERE chapter_id = ?1 AND task_id <> ?2
                 LIMIT 1",
                params![chapter_id, task_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()
            .map_err(|error| map_read_error("read chapter task ownership", error))?;
        if other_task.is_some() {
            return Err(DatabaseError::invalid_input("章节已属于其他章节任务"));
        }

        self.connection
            .execute(
                "INSERT OR IGNORE INTO agent_task_chapters(task_id, chapter_id, created_at_ms)
                 VALUES (?1, ?2, ?3)",
                params![task_id, chapter_id, now_ms()],
            )
            .map(|_| ())
            .map_err(|error| map_write_error("link chapter task scope", error))
    }

    pub fn list_chapters_by_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
    ) -> DatabaseResult<Vec<ChapterRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT c.id, c.episode_id, c.stable_id, c.source, c.start_ms, c.end_ms,
                        c.spoiler_level, c.title, c.mainline, c.status,
                        c.created_at_ms, c.updated_at_ms
                 FROM episode_chapters c
                 INNER JOIN agent_task_chapters tc ON tc.chapter_id = c.id
                 WHERE tc.task_id = ?1 AND c.episode_id = ?2
                 ORDER BY c.start_ms ASC, c.end_ms ASC, c.id ASC",
            )
            .map_err(|error| map_read_error("prepare chapters by agent task", error))?;
        let rows = statement
            .query_map(params![task_id, episode_id], map_chapter_row)
            .map_err(|error| map_read_error("list chapters by agent task", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read chapters by agent task", error))
    }

    /// Replace the draft chapter set owned by a task. Chapters omitted by a
    /// newer outline are removed only while still draft; published rows are
    /// protected so a retry cannot silently rewrite history.
    pub fn replace_agent_task_chapter_outline(
        &self,
        task_id: i64,
        episode_id: i64,
        keep_chapter_ids: &[i64],
    ) -> DatabaseResult<()> {
        let chapters = self.list_chapters_by_agent_task(task_id, episode_id)?;
        for chapter in chapters {
            if keep_chapter_ids.contains(&chapter.id) {
                continue;
            }
            if matches!(chapter.status.as_str(), "ready" | "published" | "accepted") {
                return Err(DatabaseError::invalid_input("已发布章节不能从大纲中移除"));
            }
            self.connection
                .execute(
                    "DELETE FROM episode_chapters
                     WHERE id = ?1 AND episode_id = ?2 AND status = 'draft'",
                    params![chapter.id, episode_id],
                )
                .map_err(|error| map_write_error("remove stale draft chapter", error))?;
        }
        Ok(())
    }

    /// Idempotently create or update a draft outline row and attach it to the
    /// task.  Published chapters cannot be rewritten by an outline retry.
    pub fn upsert_draft_chapter_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        input: &NewChapter,
    ) -> DatabaseResult<ChapterRecord> {
        if input.episode_id != episode_id {
            return Err(DatabaseError::invalid_input("章节不属于当前集数"));
        }
        validate_time_bounds(input.start_ms, input.end_ms)?;
        require_text(&input.stable_id, "章节标识不能为空")?;
        require_text(&input.source, "章节来源不能为空")?;
        require_text(&input.spoiler_level, "章节剧透等级不能为空")?;
        let existing = self.get_chapter_by_stable_id(episode_id, &input.stable_id)?;
        let chapter_id = if let Some(chapter) = existing {
            self.ensure_agent_task_chapter_scope(task_id, episode_id, chapter.id)?;
            if matches!(chapter.status.as_str(), "ready" | "published" | "accepted") {
                return Err(DatabaseError::invalid_input("已发布章节不能被大纲重写"));
            }
            self.connection
                .execute(
                    "UPDATE episode_chapters
                     SET source = ?1, start_ms = ?2, end_ms = ?3, spoiler_level = ?4,
                         title = ?5, status = 'draft', updated_at_ms = ?6
                     WHERE id = ?7",
                    params![
                        input.source,
                        input.start_ms,
                        input.end_ms,
                        input.spoiler_level,
                        input.title,
                        now_ms(),
                        chapter.id,
                    ],
                )
                .map_err(|error| map_write_error("update draft chapter outline", error))?;
            chapter.id
        } else {
            let chapter_id = self.insert_chapter(input)?;
            self.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
            chapter_id
        };
        self.get_chapter(chapter_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("chapter disappeared after outline upsert".to_string()),
            )
        })
    }

    pub fn update_draft_chapter_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        chapter_id: i64,
        title: Option<&str>,
        mainline: Option<&str>,
    ) -> DatabaseResult<ChapterRecord> {
        self.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
        if title.is_none() && mainline.is_none() {
            return Err(DatabaseError::invalid_input("章节草稿至少需要一个字段"));
        }
        if let Some(value) = title {
            require_text(value, "章节标题不能为空")?;
        }
        if let Some(value) = mainline {
            require_text(value, "章节主线不能为空")?;
        }
        let chapter = self
            .get_chapter(chapter_id)?
            .ok_or_else(|| DatabaseError::invalid_input("章节不存在"))?;
        if matches!(chapter.status.as_str(), "ready" | "published" | "accepted") {
            return Err(DatabaseError::invalid_input("已发布章节不能被草稿更新"));
        }
        self.connection
            .execute(
                "UPDATE episode_chapters
                 SET title = COALESCE(?1, title), mainline = COALESCE(?2, mainline),
                     status = 'draft', updated_at_ms = ?3
                 WHERE id = ?4",
                params![title, mainline, now_ms(), chapter_id],
            )
            .map_err(|error| map_write_error("update draft chapter", error))?;
        self.get_chapter(chapter_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("chapter disappeared after draft update".to_string()),
            )
        })
    }

    pub fn insert_chapter_asset(&self, input: &NewChapterAsset) -> DatabaseResult<i64> {
        require_text(&input.asset_type, "章节资源类型不能为空")?;
        require_text(&input.path, "章节资源路径不能为空")?;
        require_text(&input.content_hash, "章节资源哈希不能为空")?;
        require_text(&input.source, "章节资源来源不能为空")?;
        self.connection
            .execute(
                "INSERT INTO chapter_assets(
                    chapter_id, asset_type, path, content_hash, captured_at_ms,
                    width, height, source, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    input.chapter_id,
                    input.asset_type,
                    input.path,
                    input.content_hash,
                    input.captured_at_ms,
                    input.width,
                    input.height,
                    input.source,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert chapter asset", error))
    }

    pub fn get_chapter_asset(&self, id: i64) -> DatabaseResult<Option<ChapterAssetRecord>> {
        self.connection
            .query_row(
                "SELECT id, chapter_id, asset_type, path, content_hash, captured_at_ms,
                        width, height, source, created_at_ms
                 FROM chapter_assets WHERE id = ?1",
                params![id],
                map_chapter_asset_row,
            )
            .optional()
            .map_err(|error| map_read_error("read chapter asset", error))
    }

    pub fn insert_chapter_asset_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        input: &NewChapterAsset,
    ) -> DatabaseResult<ChapterAssetRecord> {
        self.ensure_agent_task_chapter_scope(task_id, episode_id, input.chapter_id)?;
        require_text(&input.asset_type, "章节资源类型不能为空")?;
        require_text(&input.path, "章节资源路径不能为空")?;
        require_text(&input.content_hash, "章节资源哈希不能为空")?;
        require_text(&input.source, "章节资源来源不能为空")?;
        self.connection
            .execute(
                "INSERT OR IGNORE INTO chapter_assets(
                    chapter_id, asset_type, path, content_hash, captured_at_ms,
                    width, height, source, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    input.chapter_id,
                    input.asset_type,
                    input.path,
                    input.content_hash,
                    input.captured_at_ms,
                    input.width,
                    input.height,
                    input.source,
                    now_ms(),
                ],
            )
            .map_err(|error| map_write_error("insert chapter asset for task", error))?;
        self.connection
            .query_row(
                "SELECT id, chapter_id, asset_type, path, content_hash, captured_at_ms,
                        width, height, source, created_at_ms
                 FROM chapter_assets
                 WHERE chapter_id = ?1 AND content_hash = ?2",
                params![input.chapter_id, input.content_hash],
                map_chapter_asset_row,
            )
            .map_err(|error| map_read_error("read chapter asset after idempotent insert", error))
    }

    /// Read chapter assets without exposing their local paths to callers.
    /// The repository returns records; the desktop boundary decides how to
    /// turn them into opaque resource references.
    pub fn list_chapter_assets_by_chapter(
        &self,
        chapter_id: i64,
    ) -> DatabaseResult<Vec<ChapterAssetRecord>> {
        let mut statement = self
            .connection
            .prepare(
                "SELECT id, chapter_id, asset_type, path, content_hash, captured_at_ms,
                        width, height, source, created_at_ms
                 FROM chapter_assets
                 WHERE chapter_id = ?1
                 ORDER BY captured_at_ms ASC, id ASC",
            )
            .map_err(|error| map_read_error("prepare chapter assets", error))?;
        let rows = statement
            .query_map(params![chapter_id], map_chapter_asset_row)
            .map_err(|error| map_read_error("list chapter assets", error))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|error| map_read_error("read chapter assets", error))
    }

    pub fn insert_chapter_revision(&self, input: &NewChapterRevision) -> DatabaseResult<i64> {
        require_text(&input.revision_type, "章节版本类型不能为空")?;
        require_text(&input.content, "章节版本内容不能为空")?;
        require_text(&input.source, "章节版本来源不能为空")?;
        require_text(&input.prompt_version, "提示词版本不能为空")?;
        self.connection
            .execute(
                "INSERT INTO chapter_revisions(
                    chapter_id, revision_number, revision_type, content, source,
                    prompt_version, validation_report, status, created_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                params![
                    input.chapter_id,
                    input.revision_number,
                    input.revision_type,
                    input.content,
                    input.source,
                    input.prompt_version,
                    input.validation_report,
                    input.status,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert chapter revision", error))
    }

    pub fn get_chapter_revision(&self, id: i64) -> DatabaseResult<Option<ChapterRevisionRecord>> {
        self.connection
            .query_row(
                "SELECT id, chapter_id, revision_number, revision_type, content, source,
                        prompt_version, validation_report, status, created_at_ms
                 FROM chapter_revisions WHERE id = ?1",
                params![id],
                map_chapter_revision_row,
            )
            .optional()
            .map_err(|error| map_read_error("read chapter revision", error))
    }

    /// Read the latest revision for the chapter.  The ordering is deterministic
    /// for legacy rows that may share a revision number.
    pub fn get_latest_chapter_revision(
        &self,
        chapter_id: i64,
    ) -> DatabaseResult<Option<ChapterRevisionRecord>> {
        self.connection
            .query_row(
                "SELECT id, chapter_id, revision_number, revision_type, content, source,
                        prompt_version, validation_report, status, created_at_ms
                 FROM chapter_revisions
                 WHERE chapter_id = ?1
                 ORDER BY revision_number DESC, id DESC
                 LIMIT 1",
                params![chapter_id],
                map_chapter_revision_row,
            )
            .optional()
            .map_err(|error| map_read_error("read latest chapter revision", error))
    }

    pub fn insert_draft_revision_for_agent_task(
        &self,
        task_id: i64,
        episode_id: i64,
        input: &NewChapterRevision,
    ) -> DatabaseResult<ChapterRevisionRecord> {
        self.ensure_agent_task_chapter_scope(task_id, episode_id, input.chapter_id)?;
        let existing = self
            .connection
            .query_row(
                "SELECT id, chapter_id, revision_number, revision_type, content, source,
                        prompt_version, validation_report, status, created_at_ms
                 FROM chapter_revisions
                 WHERE chapter_id = ?1 AND revision_type = ?2
                 ORDER BY id DESC LIMIT 1",
                params![input.chapter_id, input.revision_type],
                map_chapter_revision_row,
            )
            .optional()
            .map_err(|error| map_read_error("read stable draft revision", error))?;
        if let Some(existing) = existing {
            if existing.status == "accepted" {
                return Err(DatabaseError::invalid_input("已发布章节版本不能被重试覆盖"));
            }
            self.connection
                .execute(
                    "UPDATE chapter_revisions
                     SET content = ?1, source = ?2, prompt_version = ?3,
                         validation_report = ?4, status = 'draft'
                     WHERE id = ?5",
                    params![
                        input.content,
                        input.source,
                        input.prompt_version,
                        input.validation_report,
                        existing.id,
                    ],
                )
                .map_err(|error| map_write_error("update stable draft revision", error))?;
            return self.get_chapter_revision(existing.id)?.ok_or_else(|| {
                DatabaseError::new(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储读取失败，请重试",
                    Some("stable draft revision disappeared after update".to_string()),
                )
            });
        }
        let revision_id = self.insert_chapter_revision(input)?;
        self.get_chapter_revision(revision_id)?.ok_or_else(|| {
            DatabaseError::new(
                DatabaseErrorCode::QueryFailed,
                "应用数据存储读取失败，请重试",
                Some("revision disappeared after draft insert".to_string()),
            )
        })
    }

    /// Validate and atomically publish every chapter owned by the task.  The
    /// caller must invoke this inside `Database::transaction`.
    pub fn publish_agent_chapter_task(
        &self,
        task_id: i64,
        attempt_id: i64,
        episode_id: i64,
        duration_ms: i64,
        output_json: &str,
    ) -> DatabaseResult<Vec<ChapterRecord>> {
        if duration_ms <= 0 {
            return Err(DatabaseError::invalid_input("媒体时长必须大于零"));
        }
        let task = self
            .get_agent_task(task_id)?
            .ok_or_else(|| DatabaseError::invalid_input("章节任务不存在"))?;
        if !task.task_type.starts_with("chapter") || task.episode_id != Some(episode_id) {
            return Err(DatabaseError::invalid_input("章节任务与集数不匹配"));
        }
        let attempt = self
            .get_agent_attempt(attempt_id)?
            .ok_or_else(|| DatabaseError::invalid_input("章节任务尝试不存在"))?;
        if attempt.task_id != task_id {
            return Err(DatabaseError::invalid_input("任务尝试不属于当前章节任务"));
        }
        require_text(output_json, "章节任务输出不能为空")?;

        let chapters = self.list_chapters_by_agent_task(task_id, episode_id)?;
        if chapters.is_empty() {
            return Err(DatabaseError::invalid_input("章节任务尚未创建章节大纲"));
        }
        let mut previous_end = 0_i64;
        for chapter in &chapters {
            if chapter.start_ms < previous_end || chapter.end_ms > duration_ms {
                return Err(DatabaseError::invalid_input("章节时间范围无效或互相重叠"));
            }
            if chapter
                .title
                .as_deref()
                .is_none_or(|value| value.trim().is_empty())
                || chapter
                    .mainline
                    .as_deref()
                    .is_none_or(|value| value.trim().is_empty())
            {
                return Err(DatabaseError::invalid_input("章节草稿缺少标题或主线"));
            }
            if self.list_chapter_assets_by_chapter(chapter.id)?.is_empty() {
                return Err(DatabaseError::invalid_input("章节草稿缺少画面证据"));
            }
            if self.get_latest_chapter_revision(chapter.id)?.is_none() {
                return Err(DatabaseError::invalid_input("章节草稿缺少版本记录"));
            }
            previous_end = chapter.end_ms;
        }

        self.connection
            .execute(
                "UPDATE episode_chapters
                 SET status = 'ready', updated_at_ms = ?1
                 WHERE id IN (SELECT chapter_id FROM agent_task_chapters WHERE task_id = ?2)
                   AND episode_id = ?3",
                params![now_ms(), task_id, episode_id],
            )
            .map_err(|error| map_write_error("publish chapter rows", error))?;
        self.connection
            .execute(
                "UPDATE chapter_revisions SET status = 'accepted'
                 WHERE chapter_id IN (SELECT chapter_id FROM agent_task_chapters WHERE task_id = ?1)",
                params![task_id],
            )
            .map_err(|error| map_write_error("publish chapter revisions", error))?;
        self.connection
            .execute(
                "UPDATE watch_feed_items
                 SET published_at_ms = COALESCE(published_at_ms, ?1)
                 WHERE task_id = ?2 AND episode_id = ?3",
                params![now_ms(), task_id, episode_id],
            )
            .map_err(|error| map_write_error("publish chapter feed", error))?;
        if !self.complete_agent_task(
            task_id,
            "succeeded",
            task.attempt_count,
            task.retry_count,
            None,
            output_json,
        )? {
            return Err(DatabaseError::invalid_input("章节任务状态更新失败"));
        }
        if !self.update_agent_attempt_status(attempt_id, "succeeded", None, now_ms())? {
            return Err(DatabaseError::invalid_input("章节任务尝试状态更新失败"));
        }
        self.list_chapters_by_agent_task(task_id, episode_id)
    }
}
