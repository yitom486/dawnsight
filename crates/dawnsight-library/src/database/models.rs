#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSeries {
    pub stable_id: String,
    pub title: String,
    pub source: String,
}

impl NewSeries {
    pub fn new(
        stable_id: impl Into<String>,
        title: impl Into<String>,
        source: impl Into<String>,
    ) -> Self {
        Self {
            stable_id: stable_id.into(),
            title: title.into(),
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEpisode {
    pub series_id: i64,
    pub stable_id: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub title: Option<String>,
    pub duration_ms: Option<i64>,
    pub source: String,
}

impl NewEpisode {
    pub fn new(series_id: i64, stable_id: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            series_id,
            stable_id: stable_id.into(),
            season_number: None,
            episode_number: None,
            title: None,
            duration_ms: None,
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChapter {
    pub episode_id: i64,
    pub stable_id: String,
    pub source: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub spoiler_level: String,
    pub title: Option<String>,
    pub mainline: Option<String>,
    pub status: String,
}

impl NewChapter {
    pub fn new(
        episode_id: i64,
        stable_id: impl Into<String>,
        start_ms: i64,
        end_ms: i64,
        source: impl Into<String>,
    ) -> Self {
        Self {
            episode_id,
            stable_id: stable_id.into(),
            source: source.into(),
            start_ms,
            end_ms,
            spoiler_level: "none".to_string(),
            title: None,
            mainline: None,
            status: "draft".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChapterAsset {
    pub chapter_id: i64,
    pub asset_type: String,
    pub path: String,
    pub content_hash: String,
    pub captured_at_ms: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub source: String,
}

impl NewChapterAsset {
    pub fn new(
        chapter_id: i64,
        asset_type: impl Into<String>,
        path: impl Into<String>,
        content_hash: impl Into<String>,
        captured_at_ms: i64,
        source: impl Into<String>,
    ) -> Self {
        Self {
            chapter_id,
            asset_type: asset_type.into(),
            path: path.into(),
            content_hash: content_hash.into(),
            captured_at_ms,
            width: None,
            height: None,
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewChapterRevision {
    pub chapter_id: i64,
    pub revision_number: i64,
    pub revision_type: String,
    pub content: String,
    pub source: String,
    pub prompt_version: String,
    pub validation_report: Option<String>,
    pub status: String,
}

impl NewChapterRevision {
    pub fn new(
        chapter_id: i64,
        revision_number: i64,
        revision_type: impl Into<String>,
        content: impl Into<String>,
        source: impl Into<String>,
        prompt_version: impl Into<String>,
    ) -> Self {
        Self {
            chapter_id,
            revision_number,
            revision_type: revision_type.into(),
            content: content.into(),
            source: source.into(),
            prompt_version: prompt_version.into(),
            validation_report: None,
            status: "draft".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAgentTask {
    pub task_key: String,
    pub task_type: String,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub status: String,
    pub session_id: Option<String>,
    pub prompt_version: String,
    pub output_contract_version: Option<String>,
    pub max_attempts: i64,
    pub validation_report: Option<String>,
}

impl NewAgentTask {
    pub fn new(
        task_key: impl Into<String>,
        task_type: impl Into<String>,
        prompt_version: impl Into<String>,
    ) -> Self {
        Self {
            task_key: task_key.into(),
            task_type: task_type.into(),
            episode_id: None,
            chapter_id: None,
            status: "pending".to_string(),
            session_id: None,
            prompt_version: prompt_version.into(),
            output_contract_version: None,
            max_attempts: 3,
            validation_report: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewAgentAttempt {
    pub task_id: i64,
    pub attempt_number: i64,
    pub attempt_kind: String,
    pub status: String,
    pub prompt_version: String,
    pub validation_report: Option<String>,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

impl NewAgentAttempt {
    pub fn new(
        task_id: i64,
        attempt_number: i64,
        attempt_kind: impl Into<String>,
        status: impl Into<String>,
        prompt_version: impl Into<String>,
        started_at_ms: i64,
    ) -> Self {
        Self {
            task_id,
            attempt_number,
            attempt_kind: attempt_kind.into(),
            status: status.into(),
            prompt_version: prompt_version.into(),
            validation_report: None,
            started_at_ms,
            finished_at_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewQuestionCandidate {
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub task_id: Option<i64>,
    pub question: String,
    pub source: String,
    pub spoiler_level: String,
    pub batch_key: Option<String>,
    pub dedupe_fingerprint: String,
    pub is_user_defined: bool,
    pub selected_at_ms: Option<i64>,
}

impl NewQuestionCandidate {
    pub fn new(
        question: impl Into<String>,
        source: impl Into<String>,
        spoiler_level: impl Into<String>,
        dedupe_fingerprint: impl Into<String>,
    ) -> Self {
        Self {
            episode_id: None,
            chapter_id: None,
            task_id: None,
            question: question.into(),
            source: source.into(),
            spoiler_level: spoiler_level.into(),
            batch_key: None,
            dedupe_fingerprint: dedupe_fingerprint.into(),
            is_user_defined: false,
            selected_at_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewWatchFeedItem {
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub revision_id: Option<i64>,
    pub task_id: Option<i64>,
    pub item_type: String,
    pub source: String,
    pub content: String,
    pub spoiler_level: String,
    pub content_version: String,
    pub dedupe_key: String,
    pub published_at_ms: Option<i64>,
}

impl NewWatchFeedItem {
    pub fn new(
        item_type: impl Into<String>,
        source: impl Into<String>,
        content: impl Into<String>,
        spoiler_level: impl Into<String>,
        content_version: impl Into<String>,
        dedupe_key: impl Into<String>,
    ) -> Self {
        Self {
            episode_id: None,
            chapter_id: None,
            revision_id: None,
            task_id: None,
            item_type: item_type.into(),
            source: source.into(),
            content: content.into(),
            spoiler_level: spoiler_level.into(),
            content_version: content_version.into(),
            dedupe_key: dedupe_key.into(),
            published_at_ms: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesRecord {
    pub id: i64,
    pub stable_id: String,
    pub title: String,
    pub source: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeRecord {
    pub id: i64,
    pub series_id: i64,
    pub stable_id: String,
    pub season_number: Option<i64>,
    pub episode_number: Option<i64>,
    pub title: Option<String>,
    pub duration_ms: Option<i64>,
    pub source: String,
    pub watch_position_ms: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterRecord {
    pub id: i64,
    pub episode_id: i64,
    pub stable_id: String,
    pub source: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub spoiler_level: String,
    pub title: Option<String>,
    pub mainline: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterAssetRecord {
    pub id: i64,
    pub chapter_id: i64,
    pub asset_type: String,
    pub path: String,
    pub content_hash: String,
    pub captured_at_ms: i64,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub source: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChapterRevisionRecord {
    pub id: i64,
    pub chapter_id: i64,
    pub revision_number: i64,
    pub revision_type: String,
    pub content: String,
    pub source: String,
    pub prompt_version: String,
    pub validation_report: Option<String>,
    pub status: String,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTaskRecord {
    pub id: i64,
    pub task_key: String,
    pub task_type: String,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub status: String,
    pub session_id: Option<String>,
    pub prompt_version: String,
    pub output_contract_version: Option<String>,
    pub attempt_count: i64,
    pub retry_count: i64,
    pub max_attempts: i64,
    pub validation_report: Option<String>,
    pub output_json: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAttemptRecord {
    pub id: i64,
    pub task_id: i64,
    pub attempt_number: i64,
    pub attempt_kind: String,
    pub status: String,
    pub prompt_version: String,
    pub validation_report: Option<String>,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionCandidateRecord {
    pub id: i64,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub task_id: Option<i64>,
    pub question: String,
    pub source: String,
    pub spoiler_level: String,
    pub batch_key: Option<String>,
    pub dedupe_fingerprint: String,
    pub is_user_defined: bool,
    pub selected_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchFeedItemRecord {
    pub id: i64,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub revision_id: Option<i64>,
    pub task_id: Option<i64>,
    pub item_type: String,
    pub source: String,
    pub content: String,
    pub spoiler_level: String,
    pub content_version: String,
    pub dedupe_key: String,
    pub published_at_ms: Option<i64>,
    pub created_at_ms: i64,
}

/// Durable chat snapshot owned by one Agent profile/session pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatSnapshotRecord {
    pub profile_id: String,
    pub session_id: String,
    pub cwd: Option<String>,
    pub draft: String,
    pub turns_json: String,
    pub updated_at_ms: i64,
}

/// Single resume hint owned by one Agent profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpSessionHintRecord {
    pub profile_id: String,
    pub session_id: String,
    pub cwd: String,
    pub updated_at_ms: i64,
    pub prompt_revision: Option<String>,
}

pub(super) fn map_series_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<SeriesRecord> {
    Ok(SeriesRecord {
        id: row.get(0)?,
        stable_id: row.get(1)?,
        title: row.get(2)?,
        source: row.get(3)?,
        created_at_ms: row.get(4)?,
        updated_at_ms: row.get(5)?,
    })
}

pub(super) fn map_episode_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EpisodeRecord> {
    Ok(EpisodeRecord {
        id: row.get(0)?,
        series_id: row.get(1)?,
        stable_id: row.get(2)?,
        season_number: row.get(3)?,
        episode_number: row.get(4)?,
        title: row.get(5)?,
        duration_ms: row.get(6)?,
        source: row.get(7)?,
        watch_position_ms: row.get(8)?,
        created_at_ms: row.get(9)?,
        updated_at_ms: row.get(10)?,
    })
}

pub(super) fn map_chapter_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ChapterRecord> {
    Ok(ChapterRecord {
        id: row.get(0)?,
        episode_id: row.get(1)?,
        stable_id: row.get(2)?,
        source: row.get(3)?,
        start_ms: row.get(4)?,
        end_ms: row.get(5)?,
        spoiler_level: row.get(6)?,
        title: row.get(7)?,
        mainline: row.get(8)?,
        status: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
    })
}

pub(super) fn map_chapter_asset_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ChapterAssetRecord> {
    Ok(ChapterAssetRecord {
        id: row.get(0)?,
        chapter_id: row.get(1)?,
        asset_type: row.get(2)?,
        path: row.get(3)?,
        content_hash: row.get(4)?,
        captured_at_ms: row.get(5)?,
        width: row.get(6)?,
        height: row.get(7)?,
        source: row.get(8)?,
        created_at_ms: row.get(9)?,
    })
}

pub(super) fn map_chapter_revision_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ChapterRevisionRecord> {
    Ok(ChapterRevisionRecord {
        id: row.get(0)?,
        chapter_id: row.get(1)?,
        revision_number: row.get(2)?,
        revision_type: row.get(3)?,
        content: row.get(4)?,
        source: row.get(5)?,
        prompt_version: row.get(6)?,
        validation_report: row.get(7)?,
        status: row.get(8)?,
        created_at_ms: row.get(9)?,
    })
}

pub(super) fn map_agent_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentTaskRecord> {
    Ok(AgentTaskRecord {
        id: row.get(0)?,
        task_key: row.get(1)?,
        task_type: row.get(2)?,
        episode_id: row.get(3)?,
        chapter_id: row.get(4)?,
        status: row.get(5)?,
        session_id: row.get(6)?,
        prompt_version: row.get(7)?,
        output_contract_version: row.get(8)?,
        attempt_count: row.get(9)?,
        retry_count: row.get(10)?,
        max_attempts: row.get(11)?,
        validation_report: row.get(12)?,
        output_json: row.get(13)?,
        created_at_ms: row.get(14)?,
        updated_at_ms: row.get(15)?,
    })
}

pub(super) fn map_agent_attempt_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AgentAttemptRecord> {
    Ok(AgentAttemptRecord {
        id: row.get(0)?,
        task_id: row.get(1)?,
        attempt_number: row.get(2)?,
        attempt_kind: row.get(3)?,
        status: row.get(4)?,
        prompt_version: row.get(5)?,
        validation_report: row.get(6)?,
        started_at_ms: row.get(7)?,
        finished_at_ms: row.get(8)?,
        created_at_ms: row.get(9)?,
    })
}

pub(super) fn map_question_candidate_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<QuestionCandidateRecord> {
    Ok(QuestionCandidateRecord {
        id: row.get(0)?,
        episode_id: row.get(1)?,
        chapter_id: row.get(2)?,
        task_id: row.get(3)?,
        question: row.get(4)?,
        source: row.get(5)?,
        spoiler_level: row.get(6)?,
        batch_key: row.get(7)?,
        dedupe_fingerprint: row.get(8)?,
        is_user_defined: row.get(9)?,
        selected_at_ms: row.get(10)?,
        created_at_ms: row.get(11)?,
    })
}

pub(super) fn map_watch_feed_item_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<WatchFeedItemRecord> {
    Ok(WatchFeedItemRecord {
        id: row.get(0)?,
        episode_id: row.get(1)?,
        chapter_id: row.get(2)?,
        revision_id: row.get(3)?,
        task_id: row.get(4)?,
        item_type: row.get(5)?,
        source: row.get(6)?,
        content: row.get(7)?,
        spoiler_level: row.get(8)?,
        content_version: row.get(9)?,
        dedupe_key: row.get(10)?,
        published_at_ms: row.get(11)?,
        created_at_ms: row.get(12)?,
    })
}

pub(super) fn map_chat_snapshot_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<ChatSnapshotRecord> {
    Ok(ChatSnapshotRecord {
        profile_id: row.get(0)?,
        session_id: row.get(1)?,
        cwd: row.get(2)?,
        draft: row.get(3)?,
        turns_json: row.get(4)?,
        updated_at_ms: row.get(5)?,
    })
}

pub(super) fn map_session_hint_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<AcpSessionHintRecord> {
    Ok(AcpSessionHintRecord {
        profile_id: row.get(0)?,
        session_id: row.get(1)?,
        cwd: row.get(2)?,
        updated_at_ms: row.get(3)?,
        prompt_revision: row.get(4)?,
    })
}
