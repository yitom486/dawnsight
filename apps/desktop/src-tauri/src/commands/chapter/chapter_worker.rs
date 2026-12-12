//! Background execution for user-triggered chapter segmentation.
//!
//! Prompt rules and output validation remain in `dawnsight-ai`; ACP remains a
//! generic isolated client. This module only orchestrates the desktop inputs.

use std::path::{Path, PathBuf};

use crate::acp::workspace::resolve_agent_workspace;
use dawnsight_ai::prompts::{
    compose_prompt, EpisodeContext, MediaContext, PromptSlots, SpoilerBoundary, TaskId,
    TranscriptWindow, ValidationReport, ViewingContext,
};
use dawnsight_ai::{build_screenshot_reference, build_transcript_windows, ScreenshotMetadata};
use dawnsight_library::{
    AgentTaskRecord, Database, DatabaseError, DatabaseErrorCode, DatabaseResult,
    LegacyEpisodeMigration, NewAgentAttempt, NewEpisode, NewSeries, Repository,
};
use dawnsight_media::frame_capture::{
    capture_frames, detect_scene_times, select_keyframes, DEFAULT_SCENE_THRESHOLD,
};
use dawnsight_media::MediaInspector;
use dawnsight_subtitle::{SubtitleService, Transcript};
use tauri::{AppHandle, Emitter};

use super::{
    now_ms_for_command, open_database, ChapterCommandError, ChapterEpisodeIdentity,
    ChapterProgressEvent, ChapterSegmentationRequest, PersistedChapterFailure,
    CHAPTER_PROGRESS_EVENT,
};

const TRANSCRIPT_WINDOW_WIDTH_MS: u64 = 30_000;
const MAX_COVERAGE_POINTS: usize = 12;
const MAX_SCREENSHOTS: usize = 8;

#[derive(Debug)]
struct WorkerFailure {
    code: &'static str,
    message: &'static str,
    details: String,
    validation_report: Option<ValidationReport>,
    retry_count: i64,
}

impl WorkerFailure {
    fn business(message: &'static str, details: impl Into<String>) -> Self {
        Self {
            code: "ChapterAnalysisFailed",
            message,
            details: details.into(),
            validation_report: None,
            retry_count: 0,
        }
    }

    fn agent_not_configured(details: impl Into<String>) -> Self {
        Self {
            code: "AgentNotConfigured",
            message: "尚未配置可用的 AI Agent，请先完成 Agent 设置。",
            details: details.into(),
            validation_report: None,
            retry_count: 0,
        }
    }

    fn agent_unavailable(details: impl Into<String>) -> Self {
        Self {
            code: "AgentUnavailable",
            message: "章节 Agent 暂时不可用，请检查 Agent 设置后重试。",
            details: details.into(),
            validation_report: None,
            retry_count: 0,
        }
    }

    fn persisted_report(&self) -> String {
        let persisted = PersistedChapterFailure {
            code: self.code.to_string(),
            message: self.message.to_string(),
            summary: None,
            validation_report: self.validation_report.clone(),
        };
        serde_json::to_string(&persisted).unwrap_or_else(|_| self.message.to_string())
    }

    fn into_command_error(self) -> ChapterCommandError {
        tracing::error!(message = self.message, details = %self.details, "chapter worker failed");
        ChapterCommandError {
            code: self.code.to_string(),
            message: self.message.to_string(),
            details: Some(self.details),
        }
    }
}

#[derive(Debug)]
struct EvidenceBundle {
    transcript_windows: Vec<TranscriptWindow>,
    screenshots: Vec<dawnsight_ai::prompts::ScreenshotReference>,
}

#[derive(Debug)]
struct AttemptResult {
    /// The final assistant text is diagnostic data only. The scoped chapter
    /// session never parses it; durable task state is authoritative.
    assistant_response: String,
}

#[derive(Debug)]
struct AttemptScope {
    media_path: PathBuf,
    duration_ms: u64,
    episode_id: i64,
    database_path: PathBuf,
}

/// A deliberately small, safe projection of ACP events for the chapters UI.
/// It never forwards agent text, thoughts, tool arguments, file paths, or
/// stderr. The durable task row remains the source of truth.
struct ProgressEmitter {
    app: Option<AppHandle>,
    task_key: String,
    task_id: i64,
    attempt_id: i64,
    attempt_count: i64,
    max_attempts: i64,
    sequence: i64,
}

impl ProgressEmitter {
    fn new(app: Option<AppHandle>, task: &AgentTaskRecord, attempt_id: i64) -> Self {
        Self {
            app,
            task_key: task.task_key.clone(),
            task_id: task.id,
            attempt_id,
            attempt_count: task.attempt_count,
            max_attempts: task.max_attempts,
            sequence: 0,
        }
    }

    fn emit(&mut self, phase: &str, message: &str, committed: bool) {
        self.sequence = self.sequence.saturating_add(1);
        let event = ChapterProgressEvent {
            task_key: self.task_key.clone(),
            task_id: self.task_id,
            attempt_id: Some(self.attempt_id),
            phase: phase.to_string(),
            message: message.to_string(),
            attempt_count: self.attempt_count,
            max_attempts: self.max_attempts,
            sequence: self.sequence,
            committed,
            updated_at_ms: now_ms_for_command(),
        };
        if let Some(app) = self.app.as_ref() {
            if let Err(error) = app.emit(CHAPTER_PROGRESS_EVENT, &event) {
                tracing::debug!(%error, "chapter progress emit failed");
            }
        }
    }

    // Pool leases stream no per-tool updates (v1): progress stays coarse.
    // `chapter_tool_progress` mapping was removed with the ACP event bridge.
}

/// Execute one claimed task. Concurrent callers for the same task key are
/// safe because the SQLite claim is conditional and atomic.
pub(super) fn run(
    request: ChapterSegmentationRequest,
    app: Option<AppHandle>,
) -> Result<(), ChapterCommandError> {
    let mut database = open_database()?;
    let task_key = super::task_key(&request);
    let Some(task) = database
        .repository()
        .claim_agent_task_by_key(&task_key)
        .map_err(ChapterCommandError::storage)?
    else {
        return Ok(());
    };

    let attempt_id = database
        .repository()
        .insert_agent_attempt(&NewAgentAttempt::new(
            task.id,
            task.attempt_count,
            task.task_type.clone(),
            "running",
            task.prompt_version.clone(),
            now_ms_for_command(),
        ))
        .map_err(ChapterCommandError::storage)?;
    let mut progress = ProgressEmitter::new(app, &task, attempt_id);
    progress.emit("running", "章节任务已保存，准备开始分析", true);

    let scope = match establish_attempt_scope(&mut database, &request, &task) {
        Ok(scope) => scope,
        Err(error) => return finish_failed(&database, &task, attempt_id, &mut progress, error),
    };

    match execute_attempt(&request, &task, attempt_id, &scope, &mut progress) {
        Ok(result) => settle_attempt(&mut database, &task, attempt_id, result, &mut progress),
        Err(error) => finish_failed(&database, &task, attempt_id, &mut progress, error),
    }
}

/// Establish the complete task scope before the ACP process is spawned.
/// Episode creation and task linking are both idempotent repository operations
/// and occur in one transaction so the chapter snapshot never points at a
/// half-created episode/task pair.
fn establish_attempt_scope(
    database: &mut Database,
    request: &ChapterSegmentationRequest,
    task: &AgentTaskRecord,
) -> Result<AttemptScope, WorkerFailure> {
    let media_path = local_media_path(request)?;
    let media_info = MediaInspector::inspect(&media_path).map_err(|error| {
        WorkerFailure::business("无法读取媒体信息，请检查媒体文件", error.to_string())
    })?;
    let duration_ms = media_info
        .duration_ms
        .filter(|duration| *duration > 0)
        .ok_or_else(|| {
            WorkerFailure::business(
                "无法读取媒体时长，暂时不能生成章节",
                "media duration missing",
            )
        })?;
    let episode_id = database
        .transaction(|repository| {
            let episode_id = ensure_episode(repository, request, &media_path, duration_ms)?;
            if !repository.update_agent_task_scope(task.id, Some(episode_id), None)? {
                return Err(persistence_error(
                    "agent task disappeared while establishing scope",
                ));
            }
            Ok(episode_id)
        })
        .map_err(|error| {
            WorkerFailure::business("章节任务范围初始化失败，请重试", error.message)
        })?;
    let database_path = super::database_path().map_err(|error| {
        WorkerFailure::business(
            "章节任务范围初始化失败，请重试",
            error.details.unwrap_or(error.message),
        )
    })?;
    Ok(AttemptScope {
        media_path,
        duration_ms,
        episode_id,
        database_path,
    })
}

fn settle_attempt(
    database: &mut Database,
    task: &AgentTaskRecord,
    attempt_id: i64,
    result: AttemptResult,
    progress: &mut ProgressEmitter,
) -> Result<(), ChapterCommandError> {
    // Keep the response available for diagnostics, but never use assistant
    // text as a completion signal for a scoped Batch G tool session.
    let _assistant_response = result.assistant_response;
    let persisted = database
        .repository()
        .get_agent_task(task.id)
        .map_err(ChapterCommandError::storage)?
        .ok_or_else(|| {
            ChapterCommandError::internal("chapter task disappeared after Agent session")
        })?;

    match persisted.status.as_str() {
        // The finalize tool owns publication and the terminal task/attempt
        // update.  Do not infer success from the assistant response.
        "succeeded" => {
            progress.emit("succeeded", "章节已生成并保存", true);
            Ok(())
        }
        _ => finish_failed(
            database,
            task,
            attempt_id,
            progress,
            WorkerFailure::business(
                "章节 Agent 未完成章节写入，请再次尝试。",
                "scoped chapter session ended without durable finalize",
            ),
        ),
    }
}

fn finish_failed(
    database: &Database,
    task: &AgentTaskRecord,
    attempt_id: i64,
    progress: &mut ProgressEmitter,
    failure: WorkerFailure,
) -> Result<(), ChapterCommandError> {
    let persisted_report = failure.persisted_report();
    let status = failure_status(task.attempt_count, task.max_attempts);
    database
        .repository()
        .update_agent_task_status(
            task.id,
            status,
            task.attempt_count,
            failure.retry_count,
            Some(&persisted_report),
        )
        .map_err(ChapterCommandError::storage)?;
    finish_attempt(
        &database.repository(),
        attempt_id,
        "failed",
        Some(&persisted_report),
    )?;
    if task.attempt_count < task.max_attempts {
        progress.emit(
            "retrying",
            &format!(
                "本次尝试未通过校验，将准备第 {} / {} 次尝试",
                task.attempt_count + 1,
                task.max_attempts
            ),
            true,
        );
    } else {
        progress.emit("failed", "章节分析失败，请检查资源后重试", true);
    }
    Err(failure.into_command_error())
}

fn failure_status(attempt_count: i64, max_attempts: i64) -> &'static str {
    if attempt_count < max_attempts {
        "validation_failure"
    } else {
        "failed"
    }
}

fn finish_attempt(
    repository: &Repository<'_>,
    attempt_id: i64,
    status: &str,
    validation_report: Option<&str>,
) -> Result<(), ChapterCommandError> {
    repository
        .update_agent_attempt_status(attempt_id, status, validation_report, now_ms_for_command())
        .map_err(ChapterCommandError::storage)?;
    Ok(())
}

fn persistence_error(details: impl Into<String>) -> DatabaseError {
    DatabaseError {
        code: DatabaseErrorCode::QueryFailed,
        message: "应用数据存储写入失败，请重试".to_string(),
        details: Some(details.into()),
    }
}

fn ensure_episode(
    repository: &Repository<'_>,
    request: &ChapterSegmentationRequest,
    media_path: &Path,
    duration_ms: u64,
) -> DatabaseResult<i64> {
    let fallback_title = media_path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(request.episode_key.trim())
        .to_string();
    if let Some((
        series_stable_id,
        episode_stable_id,
        season,
        episode_number,
        series_title,
        episode_title,
    )) = request
        .episode_identity
        .as_ref()
        .and_then(ChapterEpisodeIdentity::authoritative_parts)
    {
        let series_title = series_title.unwrap_or(fallback_title.as_str());
        let series_id = match repository.get_series_by_stable_id(series_stable_id)? {
            Some(series) => series.id,
            None => {
                repository.insert_series(&NewSeries::new(series_stable_id, series_title, "tmdb"))?
            }
        };
        let mut new_episode = NewEpisode::new(series_id, episode_stable_id, "tmdb");
        new_episode.season_number = Some(i64::from(season));
        new_episode.episode_number = Some(i64::from(episode_number));
        new_episode.title = Some(episode_title.unwrap_or(fallback_title.as_str()).to_string());
        new_episode.duration_ms = Some(i64_from_ms(duration_ms)?);
        let episode = repository.get_or_create_episode(&new_episode)?;

        if let Some(legacy_episode_id) = find_legacy_episode_for_migration(repository, request)? {
            let migration = repository.migrate_legacy_episode(&LegacyEpisodeMigration::new(
                legacy_episode_id,
                episode.id,
            ))?;
            if migration.status == dawnsight_library::EpisodeMigrationStatus::Conflict {
                tracing::warn!(
                    legacy_episode_id,
                    authoritative_episode_id = episode.id,
                    diagnostics = ?migration.diagnostics,
                    "legacy episode migration retained both sources"
                );
            }
        }
        return Ok(episode.id);
    }

    let series_stable_id = format!("media-series:{}", request.media_path.trim());
    let series_id = match repository.get_series_by_stable_id(&series_stable_id)? {
        Some(series) => series.id,
        None => repository.insert_series(&NewSeries::new(
            series_stable_id,
            fallback_title.clone(),
            "local",
        ))?,
    };
    let mut new_episode = NewEpisode::new(series_id, request.episode_key.trim(), "local");
    new_episode.title = Some(fallback_title);
    new_episode.duration_ms = Some(i64_from_ms(duration_ms)?);
    repository
        .get_or_create_episode(&new_episode)
        .map(|episode| episode.id)
}

/// Find the legacy episode without guessing from a filename or changing the
/// requested identity.  Older rows used either the media path or, in an
/// earlier worker version, the caller-provided episode key as the episode
/// stable id.  Authoritative requests use `sXXeYY`, so the path lookup must be
/// attempted first.
fn find_legacy_episode_for_migration(
    repository: &Repository<'_>,
    request: &ChapterSegmentationRequest,
) -> DatabaseResult<Option<i64>> {
    let media_path = request.media_path.trim();
    let episode_key = request.episode_key.trim();
    let legacy_series_stable_id = format!("media-series:{media_path}");
    let Some(legacy_series) = repository.get_series_by_stable_id(&legacy_series_stable_id)? else {
        return Ok(None);
    };

    if let Some(legacy_episode) =
        repository.get_episode_by_stable_id(legacy_series.id, media_path)?
    {
        return Ok(Some(legacy_episode.id));
    }
    if episode_key.is_empty() || episode_key == media_path {
        return Ok(None);
    }
    repository
        .get_episode_by_stable_id(legacy_series.id, episode_key)
        .map(|episode| episode.map(|episode| episode.id))
}

fn i64_from_ms(value: u64) -> DatabaseResult<i64> {
    i64::try_from(value).map_err(|_| persistence_error("timestamp exceeds SQLite range"))
}

fn spoiler_level(boundary: SpoilerBoundary) -> &'static str {
    match boundary {
        SpoilerBoundary::CurrentPosition => "current_position",
        SpoilerBoundary::CurrentChapter => "current_chapter",
        SpoilerBoundary::FullMedia => "full_media",
    }
}

fn execute_attempt(
    request: &ChapterSegmentationRequest,
    task: &AgentTaskRecord,
    attempt_id: i64,
    scope: &AttemptScope,
    progress: &mut ProgressEmitter,
) -> Result<AttemptResult, WorkerFailure> {
    let boundary = request
        .spoiler_boundary
        .unwrap_or(SpoilerBoundary::FullMedia);
    let position_ms = request
        .position_ms
        .unwrap_or(scope.duration_ms)
        .min(scope.duration_ms);
    let cwd = resolve_agent_workspace(Some(&request.media_path)).map_err(|error| {
        WorkerFailure::business("章节 Agent 工作区不可用，请重试", error.to_string())
    })?;
    crate::acp::adapter::write_chapter_task_snapshot(
        &cwd,
        &scope.media_path,
        position_ms,
        scope.duration_ms,
        request.subtitle_choice_id.as_deref(),
        crate::mcp::ChapterTaskContext {
            task_id: task.id,
            attempt_id,
            episode_id: scope.episode_id,
            database_path: scope.database_path.to_string_lossy().into_owned(),
            media_path: scope.media_path.to_string_lossy().into_owned(),
            duration_ms: scope.duration_ms,
            spoiler_boundary: spoiler_level(boundary).to_string(),
            prompt_version: task.prompt_version.clone(),
        },
    )
    .map_err(|error| WorkerFailure::agent_unavailable(error.to_string()))?;

    // Prewarming is only a prompt optimization.  The isolated session has
    // task-scoped MCP read/write tools and must still start when both local
    // prewarm paths are unavailable.
    progress.emit("preparing_evidence", "正在准备字幕与画面证据", false);
    let evidence = collect_evidence(request, task, &scope.media_path, scope.duration_ms)?;

    let slots = build_prompt_slots(
        request,
        &scope.media_path,
        scope.duration_ms,
        position_ms,
        boundary,
        &evidence,
    );
    let composed = compose_prompt(TaskId::ChapterSegment, &slots).map_err(|error| {
        WorkerFailure::business("章节分析提示词准备失败，请重试", error.to_string())
    })?;
    tracing::info!(
        transcript_windows = evidence.transcript_windows.len(),
        prewarmed_screenshots = evidence.screenshots.len(),
        prompt_chars = composed.initial_prompt().len(),
        media_duration_ms = scope.duration_ms,
        model = ?chapter_model_id(request),
        effort = ?chapter_reasoning_effort(request),
        "composed chapter prompt and prepared agent context"
    );

    let profiles = request
        .profiles
        .clone()
        .ok_or_else(|| WorkerFailure::agent_not_configured("missing profiles"))?;
    let profile_id = request
        .profile_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| WorkerFailure::agent_not_configured("missing profile id"))?;

    // Task-scoped MCP tools: snapshot first (authority for task ownership),
    // then hand its server specs to the dedicated isolated session. Workspace
    // registration keeps MCP reverse control (seek) routed to this media
    // directory.
    let mcp_servers = {
        use crate::acp::environment::SessionEnvironment;
        let env = crate::acp::adapter::AppSessionEnvironment;
        let path = env.snapshot_path(&cwd, crate::acp::SessionKind::Chapter);
        if let Err(details) = env.sync_snapshot(&path, true) {
            tracing::warn!(details = %details, "chapter snapshot sync failed; continuing");
        }
        let servers = env.mcp_servers(&path, crate::acp::SessionKind::Chapter, Some(false));
        servers.as_array().cloned().unwrap_or_default()
    };
    // One dedicated ACP session for this attempt: session/new straight through
    // the engine sidecar, no pool/workers/queue. The workflow stays strictly
    // ordered inside this single session (outline → evidence → draft →
    // finalize); effort is honored here via session/set_config, unlike the
    // pool path which silently dropped it.
    let session = {
        let mut forward = |event| forward_engine_progress(&mut *progress, event);
        crate::acp::isolated::IsolatedSession::open(
            &crate::acp::isolated::IsolatedSessionSpec {
                profile_id,
                profiles: &profiles,
                workspace: &cwd,
                mcp_servers: serde_json::Value::Array(mcp_servers),
                code_mode: None,
                model_id: chapter_model_id(request),
                reasoning_effort: chapter_reasoning_effort(request),
            },
            &mut forward,
        )
        .map_err(isolated_task_failure)?
    };

    progress.emit("agent_running", "正在执行章节 Agent", false);
    let mut forward = |event| forward_engine_progress(&mut *progress, event);
    let result = session.prompt(composed.initial_prompt().to_string(), &mut forward);
    // The transient session is always torn down, success or not: no leases,
    // no pool slots, nothing for a later attempt to inherit.
    session.close();
    let response = result.map_err(isolated_task_failure)?;
    progress.emit("checking_result", "正在确认章节结果", false);
    Ok(AttemptResult {
        assistant_response: response,
    })
}

/// Forward live engine progress into the coarse chapter progress projection.
/// Everything else stays in tracing; the durable task row remains the source
/// of truth and assistant text is never treated as a completion signal here.
fn forward_engine_progress(progress: &mut ProgressEmitter, event: crate::acp::AcpEvent) {
    match event {
        crate::acp::AcpEvent::Progress { message } => {
            tracing::info!(%message, "agent reported engine progress");
            progress.emit("agent_running", &message, false);
        }
        crate::acp::AcpEvent::ToolCall {
            title,
            tool_call_id,
            status,
            ..
        } => {
            tracing::info!(
                tool_call_id = %tool_call_id,
                tool = ?title,
                status = ?status,
                "agent requested tool call"
            );
            if let Some(name) = title.filter(|t| !t.trim().is_empty()) {
                let friendly = match name.as_str() {
                    "dawnsight_create_chapter_outline" => "Agent 正在规划章节大纲…",
                    "dawnsight_capture_chapter_evidence" => "Agent 正在抓取章节关键帧与视觉证据…",
                    "dawnsight_update_chapter_draft" => "Agent 正在写入章节草稿与剧情主线…",
                    "dawnsight_query_story" => "Agent 正在查阅已有剧情记忆…",
                    "dawnsight_record_story_memory" => "Agent 正在沉淀本集人物与剧情记忆…",
                    "dawnsight_finalize_chapter_task" => "Agent 正在进行章节质量验证与入库…",
                    other => other,
                };
                progress.emit("agent_running", friendly, false);
            }
        }
        crate::acp::AcpEvent::AgentThought { text } => {
            tracing::info!(
                thought_chars = text.len(),
                "agent streaming reasoning thought"
            );
            progress.emit("agent_running", "Agent 正在深度推理剧情与章节结构…", false);
        }
        _ => {}
    }
}

/// Map an isolated engine failure onto the durable worker failure, mirroring
/// the pool-era `agent_task_failure` arms so UI copy stays stable.
fn isolated_task_failure(error: crate::acp::AcpError) -> WorkerFailure {
    use crate::acp::AcpErrorCode;
    match error.code {
        AcpErrorCode::NotConfigured => WorkerFailure::agent_not_configured(
            error
                .details
                .unwrap_or_else(|| "agent is not configured".to_string()),
        ),
        AcpErrorCode::NoOutput => WorkerFailure::business(
            "章节 Agent 未返回可用内容，请再次尝试。",
            error
                .details
                .unwrap_or_else(|| "agent returned no text".to_string()),
        ),
        _ => WorkerFailure::agent_unavailable(
            error
                .details
                .unwrap_or_else(|| "agent task failed".to_string()),
        ),
    }
}

fn local_media_path(request: &ChapterSegmentationRequest) -> Result<PathBuf, WorkerFailure> {
    let path_text = request.media_path.trim();
    if path_text.is_empty() || path_text.starts_with("http://") || path_text.starts_with("https://")
    {
        return Err(WorkerFailure::business(
            "当前媒体不支持 AI 分段",
            "chapter segmentation requires a local media file",
        ));
    }
    let path = PathBuf::from(path_text);
    if !path.is_file() {
        return Err(WorkerFailure::business(
            "媒体文件不可用，请重新打开后重试",
            "media file missing",
        ));
    }
    Ok(path)
}

fn collect_evidence(
    request: &ChapterSegmentationRequest,
    task: &AgentTaskRecord,
    media_path: &Path,
    duration_ms: u64,
) -> Result<EvidenceBundle, WorkerFailure> {
    let transcript_windows = match load_transcript(request, media_path) {
        Ok(Some(transcript)) => {
            match build_transcript_windows(&transcript.cues, TRANSCRIPT_WINDOW_WIDTH_MS) {
                Ok(windows) => windows,
                Err(error) => {
                    tracing::warn!(
                        details = %error,
                        "chapter worker could not build transcript evidence"
                    );
                    Vec::new()
                }
            }
        }
        Ok(None) => Vec::new(),
        Err(error) => {
            tracing::warn!(
                details = %error.details,
                "chapter worker subtitle prewarm failed; agent may use MCP transcript tools"
            );
            Vec::new()
        }
    };
    let screenshots = match collect_screenshots(task, media_path, duration_ms) {
        Ok(screenshots) => screenshots,
        Err(error) => {
            tracing::warn!(
                details = %error.details,
                "chapter worker screenshot prewarm failed; agent may use MCP capture"
            );
            Vec::new()
        }
    };
    Ok(EvidenceBundle {
        transcript_windows,
        screenshots,
    })
}

fn load_transcript(
    request: &ChapterSegmentationRequest,
    media_path: &Path,
) -> Result<Option<Transcript>, WorkerFailure> {
    if let Some(choice_id) = request
        .subtitle_choice_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        if dawnsight_ytdl::provider::parse_cache_choice(choice_id).is_some() {
            return dawnsight_ytdl::provider::load_cached_choice(
                &media_path.to_string_lossy(),
                choice_id,
            )
            .map(Some)
            .map_err(|error| {
                WorkerFailure::business("字幕证据准备失败，请重试", error.to_string())
            });
        }
    }
    let choices = match SubtitleService::list_choices(media_path) {
        Ok(choices) => choices,
        Err(error) => {
            tracing::warn!(details = %error, "chapter worker could not list subtitles");
            return Ok(None);
        }
    };
    let choice = if let Some(choice_id) = request.subtitle_choice_id.as_deref() {
        choices.iter().find(|candidate| candidate.id == choice_id)
    } else {
        choices.iter().find(|candidate| candidate.supported)
    };
    let Some(choice) = choice else {
        return Ok(None);
    };
    if !choice.supported {
        return Err(WorkerFailure::business(
            "当前字幕格式无法用于章节分析",
            "selected subtitle is not supported",
        ));
    }
    SubtitleService::load_choice(media_path, &choice.id)
        .map(Some)
        .map_err(|error| WorkerFailure::business("字幕证据准备失败，请重试", error.to_string()))
}

fn collect_screenshots(
    task: &AgentTaskRecord,
    media_path: &Path,
    duration_ms: u64,
) -> Result<Vec<dawnsight_ai::prompts::ScreenshotReference>, WorkerFailure> {
    let coverage = coverage_times(duration_ms);
    let scenes = detect_scene_times(media_path, DEFAULT_SCENE_THRESHOLD).unwrap_or_default();
    let selected = select_keyframes(&coverage, &scenes, MAX_SCREENSHOTS);
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let root = media_path.parent().unwrap_or_else(|| Path::new("."));
    let output_dir = root
        .join(".dawnsight")
        // Chapter evidence is referenced by the prompt and persisted as a
        // chapter asset. Keep it outside MCP's ephemeral tmp directory:
        // ACP snapshot synchronization clears `.dawnsight/tmp` before the
        // chapter session starts.
        .join("chapter-evidence")
        .join(format!("chapter-capture-{}", task.id));
    let paths = capture_frames(media_path, &selected, &output_dir)
        .map_err(|error| WorkerFailure::business("画面证据准备失败，请重试", error.to_string()))?;
    let mut references = Vec::new();
    for (index, (path, time_sec)) in paths.into_iter().zip(selected).enumerate() {
        let timestamp_ms = (time_sec.max(0.0) * 1000.0).round() as u64;
        let metadata = ScreenshotMetadata {
            asset_id: format!("chapter-{}-frame-{index:02}", task.id),
            timestamp_ms,
            resource_ref: path.to_string_lossy().into_owned(),
            note: Some("worker representative frame".to_string()),
            media_duration_ms: Some(duration_ms),
        };
        match build_screenshot_reference(metadata) {
            Ok(reference) => references.push(reference),
            Err(error) => tracing::warn!(details = %error, "invalid chapter screenshot metadata"),
        }
    }
    Ok(references)
}

fn coverage_times(duration_ms: u64) -> Vec<f64> {
    if duration_ms == 0 {
        return Vec::new();
    }
    let points = MAX_COVERAGE_POINTS.min(((duration_ms / 30_000) as usize).saturating_add(1));
    let points = points.max(1);
    if points == 1 {
        return vec![0.0];
    }
    let last_sec = (duration_ms.saturating_sub(100) as f64) / 1000.0;
    (0..points)
        .map(|index| last_sec * index as f64 / (points - 1) as f64)
        .collect()
}

fn build_prompt_slots(
    request: &ChapterSegmentationRequest,
    media_path: &Path,
    duration_ms: u64,
    position_ms: u64,
    boundary: SpoilerBoundary,
    evidence: &EvidenceBundle,
) -> PromptSlots {
    let identity = request
        .episode_identity
        .as_ref()
        .and_then(ChapterEpisodeIdentity::authoritative_parts);
    let title = media_path
        .file_stem()
        .and_then(|value| value.to_str())
        .map(str::to_string)
        .or_else(|| {
            request
                .episode_key
                .trim()
                .is_empty()
                .then(|| request.episode_key.clone())
        });
    let (media_id, series_id, series_title, season, episode, episode_title) = identity
        .map(
            |(
                series_stable_id,
                episode_stable_id,
                season,
                episode,
                series_title,
                episode_title,
            )| {
                (
                    episode_stable_id.to_string(),
                    Some(series_stable_id.to_string()),
                    series_title.map(str::to_string),
                    Some(season),
                    Some(episode),
                    episode_title.map(str::to_string),
                )
            },
        )
        .unwrap_or_else(|| (request.episode_key.clone(), None, None, None, None, None));
    let mut slots = PromptSlots::default()
        .with_media(MediaContext {
            media_id,
            title,
            duration_ms: Some(duration_ms),
        })
        .with_episode(EpisodeContext {
            series_id,
            series_title,
            season,
            episode,
            title: episode_title.or_else(|| Some(request.episode_key.clone())),
        })
        .with_viewing(ViewingContext {
            position_ms,
            spoiler_boundary: boundary,
        });
    for window in &evidence.transcript_windows {
        slots = slots.with_transcript_window(window.clone());
    }
    for screenshot in &evidence.screenshots {
        slots = slots.with_screenshot(screenshot.clone());
    }
    if request.resegment {
        if let Some(reference) = real_chapter_reference(media_path) {
            slots = slots.with_user_instruction(reference);
        }
    }
    slots
}

fn real_chapter_reference(media_path: &Path) -> Option<String> {
    let info = MediaInspector::inspect(media_path).ok()?;
    if info.chapters.is_empty() {
        return None;
    }
    Some(format_real_chapters(&info.chapters))
}

fn format_real_chapters(chapters: &[dawnsight_media::MediaChapter]) -> String {
    const MAX_REF: usize = 20;
    let mut parts = Vec::new();
    for chapter in chapters.iter().take(MAX_REF) {
        let title = chapter
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("未命名章节");
        parts.push(format!(
            "{}-{} {}",
            format_ms(chapter.start_ms),
            chapter
                .end_ms
                .map(format_ms)
                .unwrap_or_else(|| "?".to_string()),
            title
        ));
    }
    let suffix = if chapters.len() > MAX_REF {
        format!("（另有 {} 个未列出）", chapters.len() - MAX_REF)
    } else {
        String::new()
    };
    format!(
        "Existing container chapters are rough and for reference only; you may replace boundaries. {} {}",
        parts.join("；"),
        suffix
    )
    .trim()
    .to_string()
}

fn format_ms(ms: u64) -> String {
    let total_sec = ms / 1000;
    let minutes = total_sec / 60;
    let seconds = total_sec % 60;
    format!("{minutes:02}:{seconds:02}")
}

fn chapter_model_id(request: &ChapterSegmentationRequest) -> Option<&str> {
    request
        .model_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

/// Trimmed reasoning effort for the isolated session. Unlike the retired pool
/// path (which had no effort knob and silently dropped this value), the
/// engine honors it via `session/set_config`, so the chapters-panel effort
/// control takes effect again.
fn chapter_reasoning_effort(request: &ChapterSegmentationRequest) -> Option<&str> {
    request
        .reasoning_effort
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::{
        Database, NewAgentAttempt, NewAgentTask, NewChapter, NewEpisode, NewSeries,
    };

    #[test]
    fn coverage_is_bounded_and_deterministic() {
        let points = coverage_times(600_000);
        assert!(points.len() <= MAX_COVERAGE_POINTS);
        assert_eq!(points.first().copied(), Some(0.0));
        assert!(points.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn resegment_reference_formats_times_without_paths() {
        let text = format_real_chapters(&[
            dawnsight_media::MediaChapter {
                id: 1,
                start_ms: 0,
                end_ms: Some(5_000),
                title: Some("Chapter 01".to_string()),
            },
            dawnsight_media::MediaChapter {
                id: 2,
                start_ms: 65_170_000,
                end_ms: None,
                title: None,
            },
        ]);
        assert!(text.contains("00:00-00:05"));
        assert!(text.contains("Chapter 01"));
        assert!(text.contains("未命名章节"));
        assert!(!text.contains("C:\\"));
    }

    #[test]
    fn failure_is_retryable_until_task_attempt_budget_is_exhausted() {
        assert_eq!(failure_status(1, 3), "validation_failure");
        assert_eq!(failure_status(2, 3), "validation_failure");
        assert_eq!(failure_status(3, 3), "failed");
    }

    #[test]
    fn chapter_progress_event_stays_a_safe_projection() {
        let event = ChapterProgressEvent {
            task_key: "chapter-segmentation:test".to_string(),
            task_id: 7,
            attempt_id: Some(1),
            phase: "building_outline".to_string(),
            message: "正在建立章节框架".to_string(),
            attempt_count: 1,
            max_attempts: 3,
            sequence: 2,
            committed: false,
            updated_at_ms: 100,
        };
        let json = serde_json::to_value(event).expect("progress event should serialize");
        assert_eq!(json["taskKey"], "chapter-segmentation:test");
        assert_eq!(json["attemptId"], 1);
        assert_eq!(json["updatedAtMs"], 100);
        assert!(!json.to_string().contains("tool_call_id"));
        assert!(!json.to_string().contains("detail"));
    }

    #[test]
    fn business_failure_exhausts_three_independent_attempts_without_publishing(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let task_key = "chapter-retry-state-machine";
        let series_id = database.repository().insert_series(&NewSeries::new(
            "series:retry-state-machine",
            "Retry State Machine",
            "test",
        ))?;
        let episode_id = database.repository().insert_episode(&NewEpisode::new(
            series_id,
            "episode:retry-state-machine",
            "test",
        ))?;
        let mut task_input = NewAgentTask::new(task_key, "chapter_segmentation", "chapter.v1");
        task_input.episode_id = Some(episode_id);
        let task = database
            .repository()
            .get_or_create_agent_task(&task_input)?;
        let chapter_id = database.repository().insert_chapter(&NewChapter::new(
            episode_id,
            "draft:opening",
            0,
            1_000,
            "ai",
        ))?;
        database
            .repository()
            .ensure_agent_task_chapter_scope(task.id, episode_id, chapter_id)?;

        let expected_task_statuses = ["validation_failure", "validation_failure", "failed"];
        let mut attempt_ids = Vec::new();
        for (index, expected_status) in expected_task_statuses.iter().enumerate() {
            let attempt_number = i64::try_from(index + 1)?;
            let claimed = database
                .repository()
                .claim_agent_task_by_key(task_key)?
                .ok_or("retryable chapter task was not claimed")?;
            assert_eq!(claimed.attempt_count, attempt_number);

            let attempt_id = database
                .repository()
                .insert_agent_attempt(&NewAgentAttempt::new(
                    claimed.id,
                    attempt_number,
                    "chapter_segmentation",
                    "running",
                    claimed.prompt_version.clone(),
                    now_ms_for_command(),
                ))?;
            let error = finish_failed(
                &database,
                &claimed,
                attempt_id,
                &mut ProgressEmitter::new(None, &claimed, attempt_id),
                WorkerFailure::business(
                    "章节校验未通过，请重试。",
                    format!("business validation failure on attempt {attempt_number}"),
                ),
            )
            .expect_err("business failure must not be treated as success");
            assert_eq!(error.code, "ChapterAnalysisFailed");

            let persisted = database
                .repository()
                .get_agent_task(claimed.id)?
                .ok_or("chapter retry task disappeared")?;
            assert_eq!(persisted.status, *expected_status);
            assert_eq!(persisted.attempt_count, attempt_number);
            assert_eq!(persisted.output_json, None);

            let attempt = database
                .repository()
                .get_agent_attempt(attempt_id)?
                .ok_or("chapter attempt disappeared")?;
            assert_eq!(attempt.attempt_number, attempt_number);
            assert_eq!(attempt.status, "failed");
            assert!(attempt
                .validation_report
                .as_deref()
                .is_some_and(|report| report.contains("章节校验未通过")));
            attempt_ids.push(attempt_id);

            let chapters = database
                .repository()
                .list_chapters_by_agent_task(claimed.id, episode_id)?;
            assert_eq!(chapters.len(), 1);
            assert_eq!(chapters[0].id, chapter_id);
            assert_eq!(chapters[0].status, "draft");
        }

        assert_eq!(attempt_ids.len(), 3);
        assert!(attempt_ids.windows(2).all(|pair| pair[0] != pair[1]));
        assert!(database
            .repository()
            .claim_agent_task_by_key(task_key)?
            .is_none());

        let final_task = database
            .repository()
            .get_agent_task(task.id)?
            .ok_or("final chapter retry task disappeared")?;
        assert_eq!(final_task.status, "failed");
        assert_eq!(final_task.attempt_count, 3);
        assert_eq!(final_task.max_attempts, 3);
        assert_eq!(final_task.output_json, None);
        Ok(())
    }

    #[test]
    fn persisted_failure_contains_business_fields_only() {
        let failure = WorkerFailure::agent_not_configured("private agent details");
        let report = failure.persisted_report();
        assert!(report.contains("AgentNotConfigured"));
        assert!(report.contains("尚未配置可用的 AI Agent"));
        assert!(!report.contains("private agent details"));
        assert!(!report.contains("stderr"));
    }

    fn running_test_task(
        database: &mut Database,
        task_key: &str,
    ) -> Result<(AgentTaskRecord, i64), Box<dyn std::error::Error>> {
        let repository = database.repository();
        let input = NewAgentTask::new(task_key, "chapter_segmentation", "chapter.v1");
        let created = repository.get_or_create_agent_task(&input)?;
        let task = repository
            .claim_agent_task_by_key(&created.task_key)?
            .ok_or("test task was not claimable")?;
        let attempt_id = repository.insert_agent_attempt(&NewAgentAttempt::new(
            task.id,
            task.attempt_count,
            "chapter_segmentation",
            "running",
            task.prompt_version.clone(),
            now_ms_for_command(),
        ))?;
        Ok((task, attempt_id))
    }

    #[test]
    fn non_json_assistant_final_succeeds_after_durable_finalize(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut database = Database::open_in_memory()?;
        let (task, attempt_id) = running_test_task(&mut database, "scoped-finalized")?;
        assert!(database.repository().complete_agent_task(
            task.id,
            "succeeded",
            task.attempt_count,
            0,
            None,
            r#"{"finalizedBy":"chapter_tool"}"#,
        )?);

        let mut progress = ProgressEmitter::new(None, &task, attempt_id);
        let result = settle_attempt(
            &mut database,
            &task,
            attempt_id,
            AttemptResult {
                assistant_response: "Done — the chapter tools finalized the task.".to_string(),
            },
            &mut progress,
        );
        assert!(result.is_ok(), "durable finalize should determine success");
        Ok(())
    }

    #[test]
    fn non_json_assistant_final_without_finalize_fails_as_scoped_completion(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let mut database = Database::open_in_memory()?;
        let (task, attempt_id) = running_test_task(&mut database, "scoped-unfinalized")?;

        let mut progress = ProgressEmitter::new(None, &task, attempt_id);
        let error = settle_attempt(
            &mut database,
            &task,
            attempt_id,
            AttemptResult {
                assistant_response: "I completed the chapters.".to_string(),
            },
            &mut progress,
        )
        .expect_err("assistant text must not complete a scoped task");
        assert_eq!(error.message, "章节 Agent 未完成章节写入，请再次尝试。");
        let persisted = database
            .repository()
            .get_agent_task(task.id)?
            .ok_or("test task disappeared")?;
        assert_eq!(persisted.status, "validation_failure");
        let report = persisted
            .validation_report
            .ok_or("scoped completion failure was not persisted")?;
        assert!(report.contains("章节 Agent 未完成章节写入，请再次尝试"));
        assert!(!report.contains("I completed the chapters"));
        Ok(())
    }

    #[test]
    fn legacy_lookup_prefers_media_path_when_authoritative_episode_key_differs(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let repository = database.repository();
        let media_path = r"C:\media\show\episode.mkv";
        let series_id = repository.insert_series(&NewSeries::new(
            format!("media-series:{media_path}"),
            "Legacy Show",
            "local",
        ))?;
        let legacy_episode =
            repository.insert_episode(&NewEpisode::new(series_id, media_path, "local"))?;
        let request = ChapterSegmentationRequest {
            media_path: media_path.to_string(),
            episode_key: "s01e01".to_string(),
            episode_identity: Some(ChapterEpisodeIdentity::Authoritative {
                series_stable_id: "tmdb:tv:42".to_string(),
                episode_stable_id: "s01e01".to_string(),
                season: 1,
                episode: 1,
                series_title: None,
                title: None,
            }),
            profile_id: None,
            profiles: None,
            model_id: None,
            reasoning_effort: None,
            subtitle_choice_id: None,
            position_ms: None,
            spoiler_boundary: None,
            resegment: false,
        };

        assert_eq!(
            find_legacy_episode_for_migration(&repository, &request)?,
            Some(legacy_episode)
        );
        Ok(())
    }

    #[test]
    fn legacy_lookup_falls_back_to_old_episode_key_only_after_path_miss(
    ) -> Result<(), Box<dyn std::error::Error>> {
        let database = Database::open_in_memory()?;
        let repository = database.repository();
        let media_path = r"C:\media\show\episode.mkv";
        let series_id = repository.insert_series(&NewSeries::new(
            format!("media-series:{media_path}"),
            "Legacy Show",
            "local",
        ))?;
        let legacy_episode =
            repository.insert_episode(&NewEpisode::new(series_id, "s01e01", "local"))?;
        let request = ChapterSegmentationRequest {
            media_path: media_path.to_string(),
            episode_key: "s01e01".to_string(),
            episode_identity: None,
            profile_id: None,
            profiles: None,
            model_id: None,
            reasoning_effort: None,
            subtitle_choice_id: None,
            position_ms: None,
            spoiler_boundary: None,
            resegment: false,
        };

        assert_eq!(
            find_legacy_episode_for_migration(&repository, &request)?,
            Some(legacy_episode)
        );
        Ok(())
    }
}
