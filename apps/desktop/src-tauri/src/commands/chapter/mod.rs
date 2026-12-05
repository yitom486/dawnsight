//! Tauri boundary for durable, user-triggered chapter segmentation tasks.
//!
//! The command owns the durable task boundary; the worker module owns the
//! asynchronous evidence collection, isolated ACP execution and validation.

use std::path::{Path, PathBuf};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use dawnsight_ai::prompts::{TaskId, ValidationReport};
use dawnsight_library::{
    AgentTaskRecord, ChapterAssetRecord, ChapterRecord, Database, NewAgentTask,
};
use serde_json::Value;
use tauri::AppHandle;

mod chapter_worker;
mod models;
#[cfg(test)]
mod tests;

pub use models::{
    ChapterAssetData, ChapterAssetSnapshot, ChapterCommandError, ChapterDetailSnapshot,
    ChapterDraftSnapshot, ChapterEpisodeIdentity, ChapterSegmentationRequest,
    ChapterSegmentationSnapshot,
};
pub(crate) use models::{ChapterProgressEvent, CHAPTER_PROGRESS_EVENT};
use models::{FailureProjection, PersistedChapterFailure};

const CHAPTER_TASK_TYPE: &str = "chapter_segmentation";
const RESEGMENT_TASK_TYPE: &str = "chapter_resegmentation";
const RESEGMENT_KEY_PREFIX: &str = "chapter-resegmentation:";
const MAX_ATTEMPTS: i64 = 3;
const CHAPTER_ASSET_ROOT: &str = "chapter-assets";
const MAX_CHAPTER_ASSET_BYTES: u64 = 8 * 1024 * 1024;

#[tauri::command]
pub async fn chapter_segmentation_start(
    app: AppHandle,
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    tauri::async_runtime::spawn_blocking(move || {
        let worker_request = request.clone();
        let worker_app = app.clone();
        let snapshot = create_or_load_task(request)?;
        if worker_request.worker_ready()
            && matches!(snapshot.status.as_str(), "pending" | "validation_failure")
        {
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = chapter_worker::run(worker_request, Some(worker_app)) {
                    tracing::warn!(code = %error.code, details = ?error.details, "chapter worker stopped");
                }
            });
        }
        Ok(snapshot)
    })
        .await
        .map_err(|error| ChapterCommandError::internal(format!("chapter task join: {error}")))?
}

#[tauri::command]
pub async fn chapter_segmentation_status(
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    tauri::async_runtime::spawn_blocking(move || load_task(request))
        .await
        .map_err(|error| ChapterCommandError::internal(format!("chapter status join: {error}")))?
}

/// Cancel a not-yet-claimed chapter task (pending/validation_failure).
/// Running tasks already hold the atomic claim; cancelling those would race
/// the worker's terminal write, so they are returned unchanged and the UI
/// disables the button while `taskStatus == "running"`.
#[tauri::command]
pub async fn chapter_segmentation_cancel(
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    tauri::async_runtime::spawn_blocking(move || cancel_task(request))
        .await
        .map_err(|error| ChapterCommandError::internal(format!("chapter cancel join: {error}")))?
}

fn cancel_task(
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    validate_request(&request)?;
    let task_key = task_key(&request);
    let database = open_database()?;
    let task = database
        .repository()
        .get_agent_task_by_key(&task_key)
        .map_err(ChapterCommandError::storage)?
        .ok_or_else(ChapterCommandError::not_found)?;
    if !matches!(task.status.as_str(), "pending" | "validation_failure") {
        let drafts = draft_chapters_for_task(&database, &task)?;
        return Ok(snapshot_from_task(
            task,
            request.worker_ready(),
            request.episode_identity.as_ref(),
            drafts,
        ));
    }
    let report = PersistedChapterFailure {
        code: "Cancelled".to_string(),
        message: "用户已取消章节任务".to_string(),
        summary: Some("已取消，可重新开始。".to_string()),
        validation_report: None,
    };
    let report_json = serde_json::to_string(&report)
        .map_err(|error| ChapterCommandError::internal(format!("cancel report: {error}")))?;
    database
        .repository()
        .update_agent_task_status(
            task.id,
            "failed",
            task.attempt_count,
            task.retry_count,
            Some(&report_json),
        )
        .map_err(ChapterCommandError::storage)?;
    let task = database
        .repository()
        .get_agent_task(task.id)
        .map_err(ChapterCommandError::storage)?
        .ok_or_else(|| ChapterCommandError::internal("cancelled chapter task disappeared"))?;
    let drafts = draft_chapters_for_task(&database, &task)?;
    Ok(snapshot_from_task(
        task,
        request.worker_ready(),
        request.episode_identity.as_ref(),
        drafts,
    ))
}

/// Resolve one persisted chapter image by its opaque resource reference.
/// Missing or invalidated files deliberately degrade to `None` so the detail
/// panel can keep rendering its text and show a placeholder.
#[tauri::command]
pub async fn chapter_asset_get(
    resource_ref: String,
) -> Result<Option<ChapterAssetData>, ChapterCommandError> {
    tauri::async_runtime::spawn_blocking(move || load_chapter_asset(&resource_ref))
        .await
        .map_err(|error| ChapterCommandError::internal(format!("chapter asset join: {error}")))?
}

fn load_chapter_asset(resource_ref: &str) -> Result<Option<ChapterAssetData>, ChapterCommandError> {
    let asset_id = parse_opaque_asset_id(resource_ref)
        .ok_or_else(|| ChapterCommandError::invalid("章节画面引用无效"))?;
    let database = open_database()?;
    let asset = database
        .repository()
        .get_chapter_asset(asset_id)
        .map_err(ChapterCommandError::storage)?;
    let Some(asset) = asset else {
        return Ok(None);
    };
    let asset_root = database_path()?
        .parent()
        .map(|parent| parent.join(CHAPTER_ASSET_ROOT))
        .ok_or_else(|| ChapterCommandError::internal("章节资源目录不可用"))?;
    read_chapter_asset_file(&asset, &asset_root)
}

fn parse_opaque_asset_id(resource_ref: &str) -> Option<i64> {
    let value = resource_ref.strip_prefix("chapter-asset:")?;
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok().filter(|id| *id > 0)
}

fn read_chapter_asset_file(
    asset: &ChapterAssetRecord,
    asset_root: &Path,
) -> Result<Option<ChapterAssetData>, ChapterCommandError> {
    if !is_image_asset_type(&asset.asset_type) {
        tracing::warn!(asset_id = asset.id, "chapter asset type is not an image");
        return Ok(None);
    }
    let Ok(root) = std::fs::canonicalize(asset_root) else {
        return Ok(None);
    };
    let path = Path::new(&asset.path);
    let Ok(path) = std::fs::canonicalize(path) else {
        tracing::warn!(asset_id = asset.id, "chapter asset file is missing");
        return Ok(None);
    };
    if !path.starts_with(&root) {
        tracing::warn!(
            asset_id = asset.id,
            "chapter asset path is outside managed storage"
        );
        return Ok(None);
    }
    let Ok(metadata) = std::fs::metadata(&path) else {
        return Ok(None);
    };
    if !metadata.is_file() || metadata.len() > MAX_CHAPTER_ASSET_BYTES {
        tracing::warn!(
            asset_id = asset.id,
            "chapter asset file is not an allowed regular file"
        );
        return Ok(None);
    }
    let Ok(bytes) = std::fs::read(&path) else {
        tracing::warn!(asset_id = asset.id, "chapter asset file could not be read");
        return Ok(None);
    };
    let Some(mime) = detect_image_mime(&bytes) else {
        tracing::warn!(
            asset_id = asset.id,
            "chapter asset file is not a supported image"
        );
        return Ok(None);
    };
    Ok(Some(ChapterAssetData {
        mime: mime.to_string(),
        data: STANDARD.encode(bytes),
    }))
}

fn is_image_asset_type(asset_type: &str) -> bool {
    matches!(
        asset_type.trim().to_ascii_lowercase().as_str(),
        "cover" | "screenshot" | "jpeg_frame" | "frame" | "image"
    )
}

fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

fn create_or_load_task(
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    validate_request(&request)?;
    let definition = TaskId::ChapterSegment.definition();
    let mut input = NewAgentTask::new(
        task_key(&request),
        task_type(&request),
        definition.version.to_string(),
    );
    input.output_contract_version = Some(definition.output_contract_version.to_string());
    input.max_attempts = MAX_ATTEMPTS;

    let mut database = open_database()?;
    let task = database
        .repository()
        .get_or_create_agent_task(&input)
        .map_err(ChapterCommandError::storage)?;
    let task = if task.status == "succeeded"
        || (task.status == "failed" && task.attempt_count >= task.max_attempts)
    {
        database
            .reset_agent_task_for_rerun(task.id)
            .map_err(ChapterCommandError::storage)?
    } else {
        normalize_retryable_failed_task(&database, task)?
    };
    let drafts = draft_chapters_for_task(&database, &task)?;
    Ok(snapshot_from_task(
        task,
        request.worker_ready(),
        request.episode_identity.as_ref(),
        drafts,
    ))
}

fn load_task(
    request: ChapterSegmentationRequest,
) -> Result<ChapterSegmentationSnapshot, ChapterCommandError> {
    validate_request(&request)?;
    let task_key = task_key(&request);
    let database = open_database()?;
    let task = database
        .repository()
        .get_agent_task_by_key(&task_key)
        .map_err(ChapterCommandError::storage)?;
    task.map(|task| {
        let drafts = draft_chapters_for_task(&database, &task)?;
        Ok(snapshot_from_task(
            task,
            request.worker_ready(),
            request.episode_identity.as_ref(),
            drafts,
        ))
    })
    .transpose()?
    .ok_or_else(ChapterCommandError::not_found)
}

fn draft_chapters_for_task(
    database: &Database,
    task: &AgentTaskRecord,
) -> Result<Vec<ChapterDraftSnapshot>, ChapterCommandError> {
    let Some(episode_id) = task.episode_id else {
        return Ok(Vec::new());
    };
    let chapters = database
        .repository()
        .list_chapters_by_agent_task(task.id, episode_id)
        .map_err(ChapterCommandError::storage)?;
    chapters
        .into_iter()
        .map(|chapter| {
            let detail = project_chapter_detail(database, &chapter)?;
            Ok(ChapterDraftSnapshot {
                id: chapter.id,
                stable_id: chapter.stable_id,
                start_ms: chapter.start_ms,
                end_ms: chapter.end_ms,
                title: chapter.title,
                mainline: chapter.mainline,
                status: project_chapter_status(&chapter.status, &task.status).to_string(),
                updated_at_ms: chapter.updated_at_ms,
                detail,
            })
        })
        .collect()
}

#[derive(Debug, Default)]
struct ParsedChapterContent {
    recap: Option<String>,
    outlook: Option<String>,
    mainline: Option<String>,
    watch_points: Vec<String>,
    questions: Vec<String>,
    evidence_asset_ids: Vec<i64>,
    draft_key: Option<String>,
}

fn project_chapter_detail(
    database: &Database,
    chapter: &ChapterRecord,
) -> Result<Option<ChapterDetailSnapshot>, ChapterCommandError> {
    let repository = database.repository();
    let revision = repository
        .get_latest_chapter_revision(chapter.id)
        .map_err(ChapterCommandError::storage)?;
    let parsed = revision
        .as_ref()
        .map(|value| parse_chapter_revision_content(&value.content, &value.revision_type))
        .unwrap_or_default();
    let assets = repository
        .list_chapter_assets_by_chapter(chapter.id)
        .map_err(ChapterCommandError::storage)?;
    let feed_items = repository
        .list_watch_feed_items_by_episode(chapter.episode_id)
        .map_err(ChapterCommandError::storage)?
        .into_iter()
        .filter(|item| item.chapter_id == Some(chapter.id))
        .collect::<Vec<_>>();
    let candidates = repository
        .list_question_candidates_by_chapter(chapter.id)
        .map_err(ChapterCommandError::storage)?;

    let mut recap = parsed.recap;
    let mut outlook = parsed.outlook;
    let mut mainline = chapter.mainline.clone().or(parsed.mainline);
    let mut watch_points = parsed.watch_points;
    let mut content_version = None;
    for item in &feed_items {
        content_version.get_or_insert_with(|| item.content_version.clone());
        match item.item_type.trim().to_ascii_lowercase().as_str() {
            "recap" => set_if_missing(&mut recap, non_empty_text(&item.content)),
            "outlook" => set_if_missing(&mut outlook, non_empty_text(&item.content)),
            "mainline" | "chapter" => set_if_missing(&mut mainline, non_empty_text(&item.content)),
            "highlights" | "watch_points" if watch_points.is_empty() => {
                watch_points = parse_string_list(&item.content);
            }
            _ => {}
        }
    }

    let mut questions = candidates
        .into_iter()
        .filter_map(|candidate| non_empty_text(&candidate.question))
        .collect::<Vec<_>>();
    if questions.is_empty() {
        questions = parsed.questions;
    }
    dedupe_strings(&mut watch_points);
    dedupe_strings(&mut questions);

    let asset_snapshots = assets
        .iter()
        .map(|asset| ChapterAssetSnapshot {
            resource_ref: opaque_asset_ref(asset.id),
            kind: normalized_asset_kind(&asset.asset_type).to_string(),
            width: asset.width,
            height: asset.height,
            captured_at_ms: asset.captured_at_ms,
        })
        .collect::<Vec<_>>();
    let evidence_asset_refs = parsed
        .evidence_asset_ids
        .iter()
        .filter_map(|id| assets.iter().find(|asset| asset.id == *id))
        .map(|asset| opaque_asset_ref(asset.id))
        .collect::<Vec<_>>();
    let evidence_asset_refs = if evidence_asset_refs.is_empty() {
        asset_snapshots
            .iter()
            .map(|asset| asset.resource_ref.clone())
            .collect()
    } else {
        evidence_asset_refs
    };
    let cover_asset_ref = asset_snapshots
        .iter()
        .find(|asset| asset.kind == "cover")
        .or_else(|| {
            asset_snapshots
                .iter()
                .find(|asset| asset.kind == "screenshot")
        })
        .map(|asset| asset.resource_ref.clone());

    Ok(Some(ChapterDetailSnapshot {
        recap,
        watch_points,
        mainline,
        outlook,
        questions,
        draft_key: parsed.draft_key,
        evidence_asset_refs,
        cover_asset_ref,
        assets: asset_snapshots,
        revision_number: revision.as_ref().map(|value| value.revision_number),
        revision_status: revision.as_ref().map(|value| value.status.clone()),
        source: revision.as_ref().map(|value| value.source.clone()),
        prompt_version: revision.as_ref().map(|value| value.prompt_version.clone()),
        content_version,
    }))
}

fn parse_chapter_revision_content(content: &str, revision_type: &str) -> ParsedChapterContent {
    let Ok(value) = serde_json::from_str::<Value>(content) else {
        return ParsedChapterContent {
            draft_key: revision_type
                .strip_prefix("chapter_draft:")
                .and_then(non_empty_text),
            ..ParsedChapterContent::default()
        };
    };
    let Some(object) = value.as_object() else {
        return ParsedChapterContent::default();
    };
    let highlights = parse_value_string_list(object.get("highlights"));
    let watch_points = if highlights.is_empty() {
        parse_value_string_list(object.get("watch_points"))
    } else {
        highlights
    };
    ParsedChapterContent {
        recap: object.get("recap").and_then(value_text),
        outlook: object.get("outlook").and_then(value_text),
        mainline: object.get("mainline").and_then(value_text),
        watch_points,
        questions: parse_value_string_list(object.get("questions")),
        evidence_asset_ids: object
            .get("evidenceAssetIds")
            .or_else(|| object.get("evidence_asset_ids"))
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .filter_map(Value::as_i64)
                    .filter(|id| *id > 0)
                    .collect()
            })
            .unwrap_or_default(),
        draft_key: object
            .get("draftKey")
            .or_else(|| object.get("draft_key"))
            .and_then(value_text)
            .or_else(|| {
                revision_type
                    .strip_prefix("chapter_draft:")
                    .and_then(non_empty_text)
            }),
    }
}

fn parse_value_string_list(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(value_text).collect())
        .unwrap_or_default()
}

fn parse_string_list(value: &str) -> Vec<String> {
    serde_json::from_str::<Value>(value)
        .ok()
        .as_ref()
        .map(|value| parse_value_string_list(Some(value)))
        .unwrap_or_else(|| non_empty_text(value).into_iter().collect())
}

fn value_text(value: &Value) -> Option<String> {
    value.as_str().and_then(non_empty_text)
}

fn non_empty_text(value: &str) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn set_if_missing(target: &mut Option<String>, value: Option<String>) {
    if target.is_none() {
        *target = value;
    }
}

fn dedupe_strings(values: &mut Vec<String>) {
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
}

fn opaque_asset_ref(id: i64) -> String {
    format!("chapter-asset:{id}")
}

fn normalized_asset_kind(asset_type: &str) -> &'static str {
    match asset_type.trim().to_ascii_lowercase().as_str() {
        "cover" => "cover",
        "screenshot" | "jpeg_frame" | "frame" => "screenshot",
        _ => "image",
    }
}

fn project_chapter_status(chapter_status: &str, task_status: &str) -> &'static str {
    match chapter_status {
        "waiting_evidence" | "awaiting_evidence" | "draft" => "waiting_evidence",
        "analyzing" | "analysis" | "in_progress" => "analyzing",
        "generated" | "ready" | "published" | "accepted" => "generated",
        "validation_failed" | "validation_failure" => "validation_failed",
        _ if matches!(task_status, "validation_failure" | "failed") => "validation_failed",
        _ => "analyzing",
    }
}

fn normalize_retryable_failed_task(
    database: &Database,
    task: AgentTaskRecord,
) -> Result<AgentTaskRecord, ChapterCommandError> {
    if task.status != "failed" || task.attempt_count >= task.max_attempts {
        return Ok(task);
    }
    let changed = database
        .repository()
        .update_agent_task_status(
            task.id,
            "validation_failure",
            task.attempt_count,
            task.retry_count,
            task.validation_report.as_deref(),
        )
        .map_err(ChapterCommandError::storage)?;
    if !changed {
        return Err(ChapterCommandError::internal(
            "retryable chapter task disappeared",
        ));
    }
    database
        .repository()
        .get_agent_task(task.id)
        .map_err(ChapterCommandError::storage)?
        .ok_or_else(|| {
            ChapterCommandError::internal("retryable chapter task could not be reloaded")
        })
}

fn validate_request(request: &ChapterSegmentationRequest) -> Result<(), ChapterCommandError> {
    if request.media_path.trim().is_empty() {
        return Err(ChapterCommandError::invalid("媒体路径不能为空"));
    }
    if request.episode_key.trim().is_empty() {
        return Err(ChapterCommandError::invalid("集数标识不能为空"));
    }
    if let Some(identity) = request.episode_identity.as_ref() {
        identity.validate()?;
    }
    Ok(())
}

fn task_type(request: &ChapterSegmentationRequest) -> &'static str {
    if request.resegment {
        RESEGMENT_TASK_TYPE
    } else {
        CHAPTER_TASK_TYPE
    }
}

fn task_key(request: &ChapterSegmentationRequest) -> String {
    let prefix = if request.resegment {
        RESEGMENT_KEY_PREFIX
    } else {
        "chapter-segmentation:"
    };
    if let Some((series_stable_id, episode_stable_id, ..)) = request
        .episode_identity
        .as_ref()
        .and_then(ChapterEpisodeIdentity::authoritative_parts)
    {
        return format!("{prefix}identity:{series_stable_id}:{episode_stable_id}");
    }
    format!(
        "{prefix}{}:{}",
        request.media_path.trim(),
        request.episode_key.trim()
    )
}

pub(super) fn database_path() -> Result<PathBuf, ChapterCommandError> {
    let base = super::system::data_dir()
        .ok_or_else(|| ChapterCommandError::internal("application data directory unavailable"))?;
    let new_path = base.join("dawnsight").join("dawnsight.sqlite3");
    Ok(new_path)
}

pub(super) fn open_database() -> Result<Database, ChapterCommandError> {
    let path = database_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            ChapterCommandError::internal(format!("create chapter data directory: {error}"))
        })?;
    }
    Database::open(path).map_err(ChapterCommandError::storage)
}

pub(super) fn now_ms_for_command() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(i64::MAX as u128) as i64)
        .unwrap_or(0)
}

/// Reconcile chapter tasks left in `running` by an earlier process before the
/// UI can inspect or retry them. This is called once during application setup,
/// never from a status query while a worker may still be active.
pub(crate) fn recover_interrupted_tasks() {
    match open_database().and_then(|mut database| {
        database
            .recover_interrupted_agent_tasks()
            .map_err(ChapterCommandError::storage)
    }) {
        Ok(count) if count > 0 => {
            tracing::info!(count, "recovered interrupted chapter tasks");
        }
        Ok(_) => {}
        Err(error) => {
            tracing::warn!(code = %error.code, details = ?error.details, "chapter task recovery skipped");
        }
    }
}

impl ChapterSegmentationRequest {
    fn worker_ready(&self) -> bool {
        let Some(profile_id) = self
            .profile_id
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        else {
            return false;
        };
        self.profiles.as_ref().is_some_and(|profiles| {
            profiles.profiles.is_empty()
                || profiles
                    .profiles
                    .iter()
                    .any(|profile| profile.id == profile_id)
        })
    }
}

fn snapshot_from_task(
    task: AgentTaskRecord,
    agent_configured: bool,
    episode_identity: Option<&ChapterEpisodeIdentity>,
    draft_chapters: Vec<ChapterDraftSnapshot>,
) -> ChapterSegmentationSnapshot {
    let failure = if matches!(task.status.as_str(), "validation_failure" | "failed") {
        task.validation_report
            .as_deref()
            .and_then(project_failure)
            .or_else(|| {
                Some(FailureProjection {
                    code: "ChapterAnalysisFailed".to_string(),
                    message: stable_failure_message("ChapterAnalysisFailed", None).to_string(),
                    summary: None,
                })
            })
    } else {
        None
    };
    let requires_agent_configuration = !agent_configured
        || failure
            .as_ref()
            .is_some_and(|value| value.code == "AgentNotConfigured");
    let can_retry = matches!(task.status.as_str(), "validation_failure" | "failed")
        && task.attempt_count < task.max_attempts
        && !requires_agent_configuration;
    let retry_action = if requires_agent_configuration
        && matches!(
            task.status.as_str(),
            "pending" | "validation_failure" | "failed"
        ) {
        Some("configure_agent".to_string())
    } else if can_retry {
        Some("retry".to_string())
    } else {
        None
    };
    ChapterSegmentationSnapshot {
        id: task.id,
        task_key: task.task_key,
        task_type: task.task_type,
        episode_id: task.episode_id,
        chapter_id: task.chapter_id,
        episode_identity: episode_identity
            .cloned()
            .unwrap_or(ChapterEpisodeIdentity::Legacy {
                reason: Some("identity_not_provided".to_string()),
            }),
        status: task.status,
        session_id: task.session_id,
        prompt_version: task.prompt_version,
        output_contract_version: task.output_contract_version,
        attempt_count: task.attempt_count,
        retry_count: task.retry_count,
        max_attempts: task.max_attempts,
        failure_code: failure.as_ref().map(|value| value.code.clone()),
        failure_message: failure.as_ref().map(|value| value.message.clone()),
        validation_summary: failure.and_then(|value| value.summary),
        can_retry,
        retry_action,
        agent_configured,
        output_json: task.output_json,
        draft_chapters,
        created_at_ms: task.created_at_ms,
        updated_at_ms: task.updated_at_ms,
    }
}

fn project_failure(value: &str) -> Option<FailureProjection> {
    if let Ok(stored) = serde_json::from_str::<PersistedChapterFailure>(value) {
        let summary = stored.summary.or_else(|| {
            stored
                .validation_report
                .as_ref()
                .and_then(validation_summary)
        });
        return Some(FailureProjection {
            code: stored.code.clone(),
            message: stable_failure_message(&stored.code, Some(&stored.message)).to_string(),
            summary,
        });
    }
    if let Ok(report) = serde_json::from_str::<ValidationReport>(value) {
        return Some(FailureProjection {
            code: "ValidationFailed".to_string(),
            message: stable_failure_message("ValidationFailed", None).to_string(),
            summary: validation_summary(&report),
        });
    }
    if value == "应用关闭时章节任务中断，可重新执行" {
        return Some(FailureProjection {
            code: "Interrupted".to_string(),
            message: stable_failure_message("Interrupted", None).to_string(),
            summary: Some("上一次分析在应用关闭时中断，可以再次尝试。".to_string()),
        });
    }
    None
}

fn stable_failure_message(code: &str, persisted_message: Option<&str>) -> &'static str {
    match code {
        "AgentNotConfigured" => "尚未配置可用的 AI Agent，请先完成 Agent 设置。",
        "Cancelled" => "已取消章节任务，可重新开始。",
        "AgentUnavailable" => "章节 Agent 暂时不可用，请检查 Agent 设置后重试。",
        "MediaUnavailable" => "媒体文件不可用，请重新打开后重试。",
        "EvidenceUnavailable" => "未找到可用于章节分析的字幕或画面证据，请检查媒体资源后重试。",
        "ValidationFailed" => "章节分段结果未通过校验。",
        "Interrupted" => "上一次章节分析被中断，可以再次尝试。",
        // Older persisted worker failures used the broad ChapterAnalysisFailed
        // code. Keep their known business messages readable, but never trust an
        // arbitrary persisted string because it may contain stderr, paths, SQL,
        // or JSON-RPC details.
        "ChapterAnalysisFailed" => match persisted_message {
            Some("章节分段结果保存失败，请重试") => "章节分段结果保存失败，请重试",
            Some("章节结果写入失败，请重试") => "章节结果写入失败，请重试",
            Some("无法读取媒体信息，请检查媒体文件") => {
                "无法读取媒体信息，请检查媒体文件"
            }
            Some("无法读取媒体时长，暂时不能生成章节") => {
                "无法读取媒体时长，暂时不能生成章节"
            }
            Some("未找到可用于章节分析的字幕或画面证据") => {
                "未找到可用于章节分析的字幕或画面证据"
            }
            Some("章节分析提示词准备失败，请重试") => {
                "章节分析提示词准备失败，请重试"
            }
            Some("章节 Agent 工作区不可用，请重试") => {
                "章节 Agent 工作区不可用，请重试"
            }
            Some("当前媒体不支持 AI 分段") => "当前媒体不支持 AI 分段",
            Some("媒体文件不可用，请重新打开后重试") => {
                "媒体文件不可用，请重新打开后重试"
            }
            Some("字幕证据准备失败，请重试") => "字幕证据准备失败，请重试",
            Some("当前字幕格式无法用于章节分析") => "当前字幕格式无法用于章节分析",
            Some("画面证据准备失败，请重试") => "画面证据准备失败，请重试",
            _ => "章节分段未完成，请再次尝试。",
        },
        _ => "章节分段未完成，请再次尝试。",
    }
}

fn validation_summary(report: &ValidationReport) -> Option<String> {
    let issue = report.issues.first()?;
    let summary = match issue.error_code.as_str() {
        "invalid_structured_output" => "AI 返回的章节结果格式不完整。",
        "missing_chapters" => "AI 没有返回可用的章节内容。",
        "missing_field" | "empty_chapter_title" | "empty_chapter_mainline" => {
            "章节结果缺少必要内容。"
        }
        "invalid_chapter_interval"
        | "chapter_out_of_media_bounds"
        | "chapter_overlap"
        | "chapters_not_ordered" => "章节时间范围或顺序不符合视频时间轴。",
        "invalid_evidence_reference"
        | "missing_evidence"
        | "unknown_screenshot_reference"
        | "unknown_transcript_reference"
        | "evidence_outside_chapter" => "章节引用的字幕或画面证据无效。",
        _ => "章节结果未通过结构和时间轴校验。",
    };
    let remaining = report.issues.len().saturating_sub(1);
    Some(if remaining == 0 {
        summary.to_string()
    } else {
        format!("{summary} 另有 {remaining} 项需要修正。")
    })
}
