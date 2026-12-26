use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Value};

use crate::snapshot::ChapterTaskContext;
use dawnsight_library::{
    Database, NewChapter, NewChapterAsset, NewChapterRevision, NewQuestionCandidate,
    NewWatchFeedItem,
};
use dawnsight_media::frame_capture::capture_frames_cancellable;

#[cfg(feature = "test-support")]
const TEST_CAPTURE_FIXTURE_DIR_ENV: &str = "DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR";

use super::{now_ms, text_result};

fn required_i64(args: &Value, key: &str) -> Result<i64, String> {
    let value = args
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("缺少或无效的 {key}"))?;
    if value <= 0 {
        return Err(format!("{key} 必须大于零"));
    }
    Ok(value)
}

fn required_scope(_args: &Value, context: &ChapterTaskContext) -> Result<(i64, i64, i64), String> {
    if context.task_id <= 0 || context.attempt_id <= 0 || context.episode_id <= 0 {
        return Err("当前章节任务范围无效".to_string());
    }
    // The model supplies business fields only. Scope comes from the trusted
    // per-session snapshot, so a model cannot omit, guess, or redirect the
    // task by inventing ids in tool arguments.
    Ok((context.task_id, context.attempt_id, context.episode_id))
}

fn context_file_path(value: &str, label: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(value);
    if !path.is_absolute()
        || path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        || !path.is_file()
    {
        return Err(format!("snapshot 中的 {label} 无效"));
    }
    Ok(path)
}

fn validate_context(context: &ChapterTaskContext) -> Result<(PathBuf, PathBuf), String> {
    if context.task_id <= 0 || context.attempt_id <= 0 || context.episode_id <= 0 {
        return Err("snapshot 中的章节任务标识无效".to_string());
    }
    if context.duration_ms == 0 || context.duration_ms > i64::MAX as u64 {
        return Err("snapshot 中的媒体时长无效".to_string());
    }
    if context.spoiler_boundary.trim().is_empty() || context.spoiler_boundary.len() > 64 {
        return Err("snapshot 中的剧透边界无效".to_string());
    }
    if context.prompt_version.trim().is_empty() || context.prompt_version.len() > 128 {
        return Err("snapshot 中的提示词版本无效".to_string());
    }
    let database = context_file_path(&context.database_path, "数据库位置")?;
    let media = context_file_path(&context.media_path, "媒体位置")?;
    Ok((database, media))
}

fn validate_agent_context(
    repository: &dawnsight_library::Repository<'_>,
    context: &ChapterTaskContext,
    task_id: i64,
    attempt_id: i64,
    episode_id: i64,
) -> Result<(), String> {
    let task = repository
        .get_agent_task(task_id)
        .map_err(database_message)?
        .ok_or_else(|| "章节任务不存在".to_string())?;
    if !task.task_type.starts_with("chapter")
        || task.episode_id != Some(episode_id)
        || matches!(task.status.as_str(), "succeeded" | "failed")
        || task.prompt_version != context.prompt_version
    {
        return Err("当前章节任务 scope 无效".to_string());
    }
    let attempt = repository
        .get_agent_attempt(attempt_id)
        .map_err(database_message)?
        .ok_or_else(|| "章节任务尝试不存在".to_string())?;
    if attempt.task_id != task_id || attempt.prompt_version != context.prompt_version {
        return Err("任务尝试不属于当前章节任务".to_string());
    }
    Ok(())
}

fn database_message(error: dawnsight_library::DatabaseError) -> String {
    if let Some(details) = error.details.as_deref() {
        tracing::error!(code = ?error.code, details = %details, "chapter MCP database operation failed");
    }
    error.message
}

pub(super) fn create_chapter_outline(
    context: &ChapterTaskContext,
    args: &Value,
) -> Result<Value, String> {
    let (database_path, _) = validate_context(context)?;
    let (task_id, attempt_id, episode_id) = required_scope(args, context)?;
    let chapters = args
        .get("chapters")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= 64)
        .ok_or_else(|| "chapters 必须是非空数组".to_string())?;
    let mut parsed = Vec::with_capacity(chapters.len());
    let mut previous_end = 0_u64;
    for item in chapters {
        let stable_id = item
            .get("stableId")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 128)
            .ok_or_else(|| "章节 stableId 无效".to_string())?;
        let start_ms = item
            .get("startMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| "章节 startMs 无效".to_string())?;
        let end_ms = item
            .get("endMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| "章节 endMs 无效".to_string())?;
        let title = item
            .get("title")
            .and_then(Value::as_str)
            .filter(|value| !value.trim().is_empty() && value.len() <= 200)
            .ok_or_else(|| "章节标题无效".to_string())?;
        if start_ms < previous_end || end_ms <= start_ms || end_ms > context.duration_ms {
            return Err("章节时间边界无效或未按顺序排列".to_string());
        }
        previous_end = end_ms;
        parsed.push((stable_id.to_string(), start_ms, end_ms, title.to_string()));
    }

    let mut database = Database::open(database_path).map_err(database_message)?;
    let records = database
        .transaction(|repository| {
            validate_agent_context(repository, context, task_id, attempt_id, episode_id).map_err(
                |message| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                },
            )?;
            let records = parsed
                .iter()
                .map(|(stable_id, start_ms, end_ms, title)| {
                    let mut input = NewChapter::new(
                        episode_id,
                        stable_id.clone(),
                        *start_ms as i64,
                        *end_ms as i64,
                        "chapter_agent_mcp",
                    );
                    input.spoiler_level = context.spoiler_boundary.clone();
                    input.title = Some(title.clone());
                    repository.upsert_draft_chapter_for_agent_task(task_id, episode_id, &input)
                })
                .collect::<dawnsight_library::DatabaseResult<Vec<_>>>()?;
            let keep_ids = records.iter().map(|chapter| chapter.id).collect::<Vec<_>>();
            repository.replace_agent_task_chapter_outline(task_id, episode_id, &keep_ids)?;
            Ok(records)
        })
        .map_err(database_message)?;
    text_result(&json!({
        "taskId": task_id,
        "attemptId": attempt_id,
        "episodeId": episode_id,
        "status": "draft",
        "chapters": records.iter().map(|chapter| json!({
            "chapterId": chapter.id,
            "stableId": chapter.stable_id,
            "startMs": chapter.start_ms,
            "endMs": chapter.end_ms,
            "title": chapter.title,
        })).collect::<Vec<_>>(),
    }))
}

// Only remove a directory this request created exclusively. Once its asset
// transaction commits, the chapter owns the files even if the client disconnects.
struct PendingCapture(Option<PathBuf>);

impl Drop for PendingCapture {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            if let Err(error) = fs::remove_dir_all(dir) {
                tracing::warn!(%error, "failed to remove incomplete chapter capture");
            }
        }
    }
}

pub(super) fn capture_chapter_evidence(
    context: &ChapterTaskContext,
    args: &Value,
    cancel: &AtomicBool,
) -> Result<Value, String> {
    let (database_path, media_path) = validate_context(context)?;
    let (task_id, attempt_id, episode_id) = required_scope(args, context)?;
    let chapter_id = required_i64(args, "chapterId")?;
    let timestamps = args
        .get("timestampsMs")
        .and_then(Value::as_array)
        .filter(|items| !items.is_empty() && items.len() <= 8)
        .ok_or_else(|| "timestampsMs 必须是非空数组".to_string())?;
    let timestamps = timestamps
        .iter()
        .map(|value| value.as_u64().ok_or_else(|| "截图时间无效".to_string()))
        .collect::<Result<Vec<_>, _>>()?;

    let mut database = Database::open(&database_path).map_err(database_message)?;
    let chapter = database
        .transaction(|repository| {
            validate_agent_context(repository, context, task_id, attempt_id, episode_id).map_err(
                |message| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                },
            )?;
            let chapter = repository.get_chapter(chapter_id)?.ok_or_else(|| {
                dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节不存在".to_string(),
                    details: None,
                }
            })?;
            if chapter.episode_id != episode_id || chapter.status != "draft" {
                return Err(dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "只能为当前任务的 draft 章节采集证据".to_string(),
                    details: None,
                });
            }
            repository.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
            Ok(chapter)
        })
        .map_err(database_message)?;
    if timestamps.iter().any(|time| {
        *time > context.duration_ms
            || *time < chapter.start_ms as u64
            || *time > chapter.end_ms as u64
    }) {
        return Err("截图时间必须位于当前章节边界内".to_string());
    }

    super::check_cancelled(cancel)?;
    let chapter_dir = database_path
        .parent()
        .ok_or_else(|| "数据库位置缺少父目录".to_string())?
        .join("chapter-assets")
        .join(format!("task-{task_id}"))
        .join(format!("chapter-{chapter_id}"));
    let mut nonce = [0_u8; 8];
    getrandom::fill(&mut nonce).map_err(|_| "章节画面保存失败".to_string())?;
    let capture_root = chapter_dir.join(format!(
        "capture-{}-{:016x}",
        now_ms(),
        u64::from_le_bytes(nonce)
    ));
    fs::create_dir_all(&chapter_dir)
        .and_then(|_| fs::create_dir(&capture_root))
        .map_err(|error| {
            tracing::warn!(%error, "cannot prepare chapter capture directory");
            "章节画面保存失败".to_string()
        })?;
    let mut pending = PendingCapture(Some(capture_root.clone()));
    let sample_times = timestamps
        .iter()
        .map(|time| *time as f64 / 1000.0)
        .collect::<Vec<_>>();
    let paths = capture_chapter_evidence_frames(&media_path, &sample_times, &capture_root, cancel)?;
    super::check_cancelled(cancel)?;
    if paths.len() != timestamps.len() {
        return Err("章节画面采集结果数量不一致".to_string());
    }

    let image_bytes = paths
        .iter()
        .map(|path| fs::read(path).map_err(|_| "章节画面读取失败".to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let check_active = || {
        super::check_cancelled(cancel).map_err(|message| dawnsight_library::DatabaseError {
            code: dawnsight_library::DatabaseErrorCode::InvalidInput,
            message,
            details: None,
        })
    };
    let mut database = Database::open(&database_path).map_err(database_message)?;
    let (assets, duplicates) = database
        .transaction(|repository| {
            validate_agent_context(repository, context, task_id, attempt_id, episode_id).map_err(
                |message| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                },
            )?;
            let mut assets = Vec::with_capacity(paths.len());
            let mut duplicates = Vec::new();
            for ((path, timestamp), bytes) in paths.iter().zip(&timestamps).zip(&image_bytes) {
                check_active()?;
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                bytes.hash(&mut hasher);
                let mut input = NewChapterAsset::new(
                    chapter_id,
                    "jpeg_frame",
                    path.to_string_lossy().to_string(),
                    format!("siphash-{:016x}", hasher.finish()),
                    *timestamp as i64,
                    "chapter_agent_mcp",
                );
                input.width = Some(640);
                let asset =
                    repository.insert_chapter_asset_for_agent_task(task_id, episode_id, &input)?;
                // The repository deduplicates identical frames by chapter and
                // content. Keep the existing file and discard only our new copy.
                if asset.path != input.path {
                    duplicates.push(path);
                }
                assets.push(json!({
                    "assetId": asset.id,
                    "timestampMs": timestamp,
                    "visualContext": format!("本地媒体在 {}ms 的 JPEG 画面证据", timestamp),
                }));
            }
            check_active()?;
            Ok((assets, duplicates))
        })
        .map_err(database_message)?;
    if duplicates.len() < paths.len() {
        pending.0 = None;
        for path in duplicates {
            if let Err(error) = fs::remove_file(path) {
                tracing::warn!(%error, "failed to remove duplicate chapter frame");
            }
        }
    }
    chapter_evidence_result(
        &json!({
        "taskId": task_id,
        "episodeId": episode_id,
        "chapterId": chapter_id,
        "assets": assets,
        }),
        &image_bytes,
    )
}

// Protocol fixtures are available only to the test server.
fn capture_chapter_evidence_frames(
    media_path: &Path,
    sample_times: &[f64],
    output_dir: &Path,
    cancel: &AtomicBool,
) -> Result<Vec<PathBuf>, String> {
    #[cfg(feature = "test-support")]
    if let Some(fixture_dir) = std::env::var_os(TEST_CAPTURE_FIXTURE_DIR_ENV) {
        let fixture_dir = PathBuf::from(fixture_dir);
        let mut outputs = Vec::with_capacity(sample_times.len());
        for (index, _) in sample_times.iter().enumerate() {
            super::check_cancelled(cancel)?;
            let candidate = fixture_dir.join(format!("frame-{index:02}.jpg"));
            let fallback = fixture_dir.join("frame.jpg");
            let source = if candidate.is_file() {
                candidate
            } else if fallback.is_file() {
                fallback.clone()
            } else {
                return Err(format!(
                    "测试截图 fixture 缺少 frame-{index:02}.jpg 或 frame.jpg"
                ));
            };
            let output = output_dir.join(format!("frame-{index:02}.jpg"));
            fs::copy(&source, &output)
                .map_err(|error| format!("测试截图 fixture 复制失败: {error}"))?;
            outputs.push(output);
            if index == 0 && fixture_dir.join("pause-capture").is_file() {
                // Let the test cancel after a file exists but before any DB write.
                fs::write(fixture_dir.join("capture-started"), []).map_err(|e| e.to_string())?;
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                while !cancel.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
        }
        return Ok(outputs);
    }

    capture_frames_cancellable(media_path, sample_times, output_dir, || {
        cancel.load(Ordering::Acquire)
    })
    .map_err(|error| {
        tracing::warn!(?error, "chapter frame capture failed");
        "章节画面采集失败".to_string()
    })
}

pub(super) fn chapter_evidence_result(
    metadata: &Value,
    image_bytes: &[Vec<u8>],
) -> Result<Value, String> {
    let text = serde_json::to_string_pretty(metadata).map_err(|error| error.to_string())?;
    let mut content = vec![json!({ "type": "text", "text": text })];
    for bytes in image_bytes {
        content.push(json!({
            "type": "image",
            "data": STANDARD.encode(bytes),
            "mimeType": "image/jpeg",
        }));
    }
    Ok(json!({ "content": content, "isError": false }))
}

pub(super) fn update_chapter_draft(
    context: &ChapterTaskContext,
    args: &Value,
) -> Result<Value, String> {
    let (database_path, _) = validate_context(context)?;
    let (task_id, attempt_id, episode_id) = required_scope(args, context)?;
    let chapter_id = required_i64(args, "chapterId")?;
    let draft_key = args
        .get("draftKey")
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty() && value.len() <= 128)
        .ok_or_else(|| "draftKey 无效".to_string())?;

    let mut database = Database::open(database_path).map_err(database_message)?;
    let result = database
        .transaction(|repository| {
            validate_agent_context(repository, context, task_id, attempt_id, episode_id).map_err(
                |message| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                },
            )?;
            let chapter = repository.get_chapter(chapter_id)?.ok_or_else(|| {
                dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节不存在".to_string(),
                    details: None,
                }
            })?;
            if chapter.episode_id != episode_id
                || chapter.end_ms > context.duration_ms as i64
                || chapter.status != "draft"
            {
                return Err(dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节草稿超出当前任务范围".to_string(),
                    details: None,
                });
            }

            // 读取历史版本实现增量合并，支持缺什么补什么
            let previous_revision = repository.get_latest_chapter_revision(chapter_id)?;
            let previous_json: Option<Value> = previous_revision
                .as_ref()
                .and_then(|rev| serde_json::from_str(&rev.content).ok());

            let mainline_arg = args
                .get("mainline")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 20_000);
            let mainline = mainline_arg
                .or(chapter.mainline.as_deref())
                .or_else(|| {
                    previous_json
                        .as_ref()
                        .and_then(|j| j.get("mainline").and_then(Value::as_str))
                })
                .ok_or_else(|| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "mainline 不能为空且无历史草稿可继承".to_string(),
                    details: None,
                })?;

            let title_arg = args
                .get("title")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let title = title_arg.or(chapter.title.as_deref()).or_else(|| {
                previous_json
                    .as_ref()
                    .and_then(|j| j.get("title").and_then(Value::as_str))
            });

            let evidence_ids = if let Some(items) = args
                .get("evidenceAssetIds")
                .and_then(Value::as_array)
                .filter(|arr| !arr.is_empty())
            {
                if items.len() > 16 {
                    return Err(dawnsight_library::DatabaseError {
                        code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                        message: "证据数量超出限制 (最多16个)".to_string(),
                        details: None,
                    });
                }
                items
                    .iter()
                    .map(|v| {
                        v.as_i64().filter(|id| *id > 0).ok_or_else(|| {
                            dawnsight_library::DatabaseError {
                                code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                                message: "证据 assetId 无效".to_string(),
                                details: None,
                            }
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?
            } else if let Some(items) = previous_json
                .as_ref()
                .and_then(|j| j.get("evidenceAssetIds").and_then(Value::as_array))
            {
                items.iter().filter_map(Value::as_i64).collect::<Vec<_>>()
            } else {
                Vec::new()
            };

            let assets = repository.list_chapter_assets_by_chapter(chapter_id)?;
            if !evidence_ids.is_empty()
                && evidence_ids
                    .iter()
                    .any(|id| !assets.iter().any(|asset| asset.id == *id))
            {
                return Err(dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节证据不属于当前章节".to_string(),
                    details: None,
                });
            }

            let recap_arg = args
                .get("recap")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let recap = if !recap_arg.is_empty() {
                recap_arg
            } else {
                previous_json
                    .as_ref()
                    .and_then(|j| j.get("recap").and_then(Value::as_str))
                    .unwrap_or("")
            };

            let outlook_arg = args
                .get("outlook")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let outlook = if !outlook_arg.is_empty() {
                outlook_arg
            } else {
                previous_json
                    .as_ref()
                    .and_then(|j| j.get("outlook").and_then(Value::as_str))
                    .unwrap_or("")
            };

            let highlights_arg = args
                .get("highlights")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let highlights = if !highlights_arg.is_empty() {
                highlights_arg
            } else {
                previous_json
                    .as_ref()
                    .and_then(|j| j.get("highlights").and_then(Value::as_array))
                    .cloned()
                    .unwrap_or_default()
            };

            let questions_arg = args
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let questions = if !questions_arg.is_empty() {
                questions_arg
            } else {
                previous_json
                    .as_ref()
                    .and_then(|j| j.get("questions").and_then(Value::as_array))
                    .cloned()
                    .unwrap_or_default()
            };

            if recap.len() > 20_000
                || outlook.len() > 20_000
                || highlights.len() > 32
                || questions.len() > 32
            {
                return Err(dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节草稿字段超出限制".to_string(),
                    details: None,
                });
            }

            let content = json!({
                "title": title,
                "mainline": mainline,
                "recap": recap,
                "outlook": outlook,
                "highlights": highlights,
                "evidenceAssetIds": evidence_ids,
                "draftKey": draft_key,
                "questions": questions,
            });
            let content_text = serde_json::to_string(&content).map_err(|error| {
                dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message: "章节草稿 JSON 序列化失败".to_string(),
                    details: Some(error.to_string()),
                }
            })?;

            repository.ensure_agent_task_chapter_scope(task_id, episode_id, chapter_id)?;
            let chapter = repository.update_draft_chapter_for_agent_task(
                task_id,
                episode_id,
                chapter_id,
                title,
                Some(mainline),
            )?;
            let revision_number = repository
                .get_latest_chapter_revision(chapter_id)?
                .map_or(1, |revision| revision.revision_number + 1);
            let revision = repository.insert_draft_revision_for_agent_task(
                task_id,
                episode_id,
                &NewChapterRevision::new(
                    chapter_id,
                    revision_number,
                    format!("chapter_draft:{draft_key}"),
                    content_text.clone(),
                    "chapter_agent_mcp",
                    context.prompt_version.clone(),
                ),
            )?;
            let mut question_ids = Vec::new();
            let mut question_fingerprints = Vec::new();
            for (index, question) in questions.iter().enumerate() {
                let Some(question) = question.as_str().filter(|value| !value.trim().is_empty())
                else {
                    return Err(dawnsight_library::DatabaseError {
                        code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                        message: "问题候选无效".to_string(),
                        details: None,
                    });
                };
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                format!("{task_id}:{chapter_id}:{draft_key}:{index}").hash(&mut hasher);
                let fingerprint = format!("chapter-question-{:016x}", hasher.finish());
                let mut candidate = NewQuestionCandidate::new(
                    question,
                    "chapter_agent_mcp",
                    &context.spoiler_boundary,
                    fingerprint.clone(),
                );
                candidate.episode_id = Some(episode_id);
                candidate.chapter_id = Some(chapter_id);
                candidate.task_id = Some(task_id);
                candidate.batch_key = Some(draft_key.to_string());
                question_fingerprints.push(fingerprint);
                question_ids.push(
                    repository
                        .insert_question_candidate_for_agent_task(task_id, episode_id, &candidate)?
                        .id,
                );
            }
            repository.remove_stale_draft_questions_for_agent_task(
                task_id,
                episode_id,
                chapter_id,
                draft_key,
                &question_fingerprints,
            )?;
            let mut feed_ids = Vec::new();
            let mut feed_parts = vec![("mainline", mainline.to_string())];
            if !recap.trim().is_empty() {
                feed_parts.push(("recap", recap.to_string()));
            }
            if !outlook.trim().is_empty() {
                feed_parts.push(("outlook", outlook.to_string()));
            }
            if !highlights.is_empty() {
                feed_parts.push((
                    "highlights",
                    serde_json::to_string(&highlights).map_err(|error| {
                        dawnsight_library::DatabaseError {
                            code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                            message: "章节重点格式无效".to_string(),
                            details: Some(error.to_string()),
                        }
                    })?,
                ));
            }
            let feed_types = feed_parts
                .iter()
                .map(|(kind, _)| (*kind).to_string())
                .collect::<Vec<_>>();
            repository.remove_stale_draft_feed_items_for_agent_task(
                task_id,
                episode_id,
                chapter_id,
                draft_key,
                &feed_types,
            )?;
            for (kind, value) in feed_parts {
                let mut feed = NewWatchFeedItem::new(
                    kind,
                    "chapter_agent_mcp",
                    value,
                    &context.spoiler_boundary,
                    context.prompt_version.clone(),
                    format!("chapter-feed:{task_id}:{chapter_id}:{draft_key}:{kind}"),
                );
                feed.episode_id = Some(episode_id);
                feed.chapter_id = Some(chapter_id);
                feed.revision_id = Some(revision.id);
                feed.task_id = Some(task_id);
                feed_ids.push(
                    repository
                        .insert_draft_feed_item_for_agent_task(task_id, episode_id, &feed)?
                        .id,
                );
            }
            Ok(json!({
                "chapterId": chapter.id,
                "revisionId": revision.id,
                "questionIds": question_ids,
                "feedDraftIds": feed_ids,
                "status": "draft",
            }))
        })
        .map_err(database_message)?;
    text_result(&result)
}

fn validate_chapters_readiness(
    repository: &dawnsight_library::Repository<'_>,
    task_id: i64,
    episode_id: i64,
) -> Result<(), String> {
    let chapters = repository
        .list_chapters_by_agent_task(task_id, episode_id)
        .map_err(database_message)?;
    if chapters.is_empty() {
        return Err(
            "章节任务尚未创建章节大纲，请先调用 dawnsight_create_chapter_outline".to_string(),
        );
    }

    let episode = repository
        .get_episode(episode_id)
        .map_err(database_message)?;
    let is_first_episode = episode
        .as_ref()
        .map(|e| e.episode_number.unwrap_or(1) <= 1 && e.season_number.unwrap_or(1) <= 1)
        .unwrap_or(true);

    let mut issues = Vec::new();

    for (index, chapter) in chapters.iter().enumerate() {
        let chapter_num = index + 1;
        let title = chapter.title.as_deref().unwrap_or("未命名章节");
        let mut missing_fields = Vec::new();

        if chapter.title.as_deref().is_none_or(|t| t.trim().is_empty()) {
            missing_fields.push("title (章节标题)");
        }
        if chapter
            .mainline
            .as_deref()
            .is_none_or(|m| m.trim().is_empty())
        {
            missing_fields.push("mainline (本章剧情主线概括)");
        }

        let assets = repository
            .list_chapter_assets_by_chapter(chapter.id)
            .map_err(database_message)?;
        if assets.is_empty() {
            missing_fields.push(
                "evidenceAssetIds (关键画面证据截图，请调用 dawnsight_capture_chapter_evidence)",
            );
        }

        let revision = repository
            .get_latest_chapter_revision(chapter.id)
            .map_err(database_message)?;
        if let Some(rev) = revision {
            let parsed: Value = serde_json::from_str(&rev.content).unwrap_or(Value::Null);
            let recap = parsed
                .get("recap")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let outlook = parsed
                .get("outlook")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            let highlights_count = parsed
                .get("highlights")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .count()
                })
                .unwrap_or(0);
            let questions_count = repository
                .list_question_candidates_by_chapter(chapter.id)
                .map(|q| {
                    q.into_iter()
                        .filter(|c| !c.question.trim().is_empty())
                        .count()
                })
                .unwrap_or(0);

            // 前情提要：除非是第一集的第一章允许免填（全剧序幕无需前情），后续章节以及第二集以后必须具备承接前序剧情的提要
            let recap_optional = is_first_episode && index == 0;
            if !recap_optional && recap.is_empty() {
                missing_fields.push("recap (前情提要：梳理承接上一章节或前序剧情的脉络)");
            }
            if highlights_count == 0 {
                missing_fields.push("highlights (本章不剧透的观看重点列表：至少 1-3 条)");
            }
            if outlook.is_empty() {
                missing_fields.push("outlook (后续看点/悬念预告)");
            }
            if questions_count == 0 {
                missing_fields.push("questions (可以留意的问题候选：至少 1-3 条)");
            }
        } else {
            missing_fields.push("草稿内容尚未写入 (请调用 dawnsight_update_chapter_draft)");
        }

        if !missing_fields.is_empty() {
            issues.push(format!(
                "- 章节 {} (chapterId={}, 标题='{}'): 缺少 {}",
                chapter_num,
                chapter.id,
                title,
                missing_fields.join(", ")
            ));
        }
    }

    if !issues.is_empty() {
        return Err(format!(
            "章节发布校验未通过！发现以下章节内容不完整，请使用 dawnsight_update_chapter_draft 仅对下列章节进行增量补全，已有且合格的章节无需重复提交：\n{}\n\n增量补齐上述章节后，请再次调用 dawnsight_finalize_chapter_task 完成发布。",
            issues.join("\n")
        ));
    }

    Ok(())
}

pub(super) fn finalize_chapter_task(
    context: &ChapterTaskContext,
    args: &Value,
) -> Result<Value, String> {
    let (database_path, _) = validate_context(context)?;
    let (task_id, attempt_id, episode_id) = required_scope(args, context)?;
    let mut database = Database::open(database_path).map_err(database_message)?;
    let result = database
        .transaction(|repository| {
            validate_agent_context(repository, context, task_id, attempt_id, episode_id).map_err(
                |message| dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                },
            )?;
            validate_chapters_readiness(repository, task_id, episode_id).map_err(|message| {
                dawnsight_library::DatabaseError {
                    code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                    message,
                    details: None,
                }
            })?;
            let output = serde_json::to_string(&json!({
                "taskId": task_id,
                "attemptId": attempt_id,
                "episodeId": episode_id,
                "status": "published",
            }))
            .map_err(|error| dawnsight_library::DatabaseError {
                code: dawnsight_library::DatabaseErrorCode::InvalidInput,
                message: "章节任务输出格式无效".to_string(),
                details: Some(error.to_string()),
            })?;
            let chapters = repository.publish_agent_chapter_task(
                task_id,
                attempt_id,
                episode_id,
                context.duration_ms as i64,
                &output,
            )?;
            Ok(json!({
                "taskId": task_id,
                "episodeId": episode_id,
                "status": "published",
                "chapterIds": chapters.iter().map(|chapter| chapter.id).collect::<Vec<_>>(),
            }))
        })
        .map_err(database_message)?;
    text_result(&result)
}
