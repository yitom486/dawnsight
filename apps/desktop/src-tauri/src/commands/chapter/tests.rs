use super::*;
use crate::agent_stub::AgentProfilesHint;
use dawnsight_library::DatabaseError;

use super::*;

#[test]
fn task_key_is_stable_for_media_and_episode() {
    let request = ChapterSegmentationRequest {
        media_path: r"C:\media\episode-1.mkv".to_string(),
        episode_key: "s01e07".to_string(),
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
        task_key(&request),
        r"chapter-segmentation:C:\media\episode-1.mkv:s01e07"
    );
    assert_eq!(task_key(&request), task_key(&request));
}

#[test]
fn resegment_task_key_is_isolated_from_segmentation() {
    let base = ChapterSegmentationRequest {
        media_path: r"C:\media\episode-1.mkv".to_string(),
        episode_key: "s01e07".to_string(),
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
    let resegment = ChapterSegmentationRequest {
        resegment: true,
        ..base.clone()
    };
    assert_eq!(task_type(&base), CHAPTER_TASK_TYPE);
    assert_eq!(task_type(&resegment), RESEGMENT_TASK_TYPE);
    assert_eq!(
        task_key(&resegment),
        r"chapter-resegmentation:C:\media\episode-1.mkv:s01e07"
    );
    assert_ne!(task_key(&base), task_key(&resegment));
}

#[test]
fn worker_ready_accepts_empty_profile_list_like_the_frontend() {
    let request = ChapterSegmentationRequest {
        media_path: "media-1.mkv".to_string(),
        episode_key: "episode-2".to_string(),
        episode_identity: None,
        profile_id: Some("codex".to_string()),
        profiles: Some(AgentProfilesHint {
            active_profile_id: "codex".to_string(),
            profiles: Vec::new(),
        }),
        model_id: None,
        reasoning_effort: None,
        subtitle_choice_id: None,
        position_ms: None,
        spoiler_boundary: None,
        resegment: true,
    };
    assert!(request.worker_ready());
}

#[test]
fn cancelled_failure_stays_a_business_message() {
    assert_eq!(
        stable_failure_message("Cancelled", None),
        "已取消章节任务，可重新开始。"
    );
}

#[test]
fn request_and_error_use_camel_case_and_business_message() {
    let request = ChapterSegmentationRequest {
        media_path: "media-1.mkv".to_string(),
        episode_key: "episode-2".to_string(),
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
    let request_json = match serde_json::to_value(request) {
        Ok(value) => value,
        Err(error) => panic!("request should serialize: {error}"),
    };
    assert_eq!(
        request_json.get("mediaPath").and_then(|v| v.as_str()),
        Some("media-1.mkv")
    );
    assert_eq!(
        request_json.get("episodeKey").and_then(|v| v.as_str()),
        Some("episode-2")
    );

    let error = ChapterCommandError::storage(DatabaseError {
        code: dawnsight_library::DatabaseErrorCode::OpenFailed,
        message: "无法打开应用数据存储".to_string(),
        details: Some("open C:\\private\\library.sqlite3: sqlite detail".to_string()),
    });
    assert!(error.message.contains('章'));
    assert!(!error.message.contains("sqlite"));
    let error_json = match serde_json::to_value(error) {
        Ok(value) => value,
        Err(error) => panic!("error should serialize: {error}"),
    };
    assert_eq!(
        error_json.get("code").and_then(|v| v.as_str()),
        Some("StorageError")
    );
    assert!(error_json.get("details").is_some());
}

fn task_with_failure(status: &str, attempt_count: i64, max_attempts: i64) -> AgentTaskRecord {
    let report = PersistedChapterFailure {
        code: "ValidationFailed".to_string(),
        message: "raw details must not be exposed".to_string(),
        summary: Some("章节结果缺少必要内容。".to_string()),
        validation_report: None,
    };
    AgentTaskRecord {
        id: 7,
        task_key: "chapter-segmentation:test".to_string(),
        task_type: CHAPTER_TASK_TYPE.to_string(),
        episode_id: None,
        chapter_id: None,
        status: status.to_string(),
        session_id: None,
        prompt_version: "1.0".to_string(),
        output_contract_version: Some("chapter_tool_workflow.v1".to_string()),
        attempt_count,
        retry_count: 3,
        max_attempts,
        validation_report: Some(serde_json::to_string(&report).expect("test report")),
        output_json: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    }
}

#[test]
fn snapshot_serializes_safe_failure_projection_and_retry_budget() {
    let snapshot = snapshot_from_task(
        task_with_failure("validation_failure", 1, 3),
        true,
        None,
        vec![],
    );
    let value = serde_json::to_value(snapshot).expect("snapshot should serialize");

    assert_eq!(
        value.get("failureCode").and_then(|v| v.as_str()),
        Some("ValidationFailed")
    );
    assert_eq!(
        value.get("failureMessage").and_then(|v| v.as_str()),
        Some("章节分段结果未通过校验。")
    );
    assert_eq!(
        value.get("validationSummary").and_then(|v| v.as_str()),
        Some("章节结果缺少必要内容。")
    );
    assert_eq!(value.get("attemptCount").and_then(|v| v.as_i64()), Some(1));
    assert_eq!(value.get("maxAttempts").and_then(|v| v.as_i64()), Some(3));
    assert_eq!(value.get("canRetry").and_then(|v| v.as_bool()), Some(true));
    assert_eq!(
        value.get("retryAction").and_then(|v| v.as_str()),
        Some("retry")
    );
    assert!(value.get("validationReport").is_none());
    assert!(!value.to_string().contains("raw details"));

    let terminal = snapshot_from_task(task_with_failure("failed", 3, 3), true, None, vec![]);
    assert!(!terminal.can_retry);
    assert_eq!(terminal.retry_action, None);
}

#[test]
fn succeeded_task_is_reset_to_pending_for_rerun() {
    let database = Database::open_in_memory().expect("open database");
    let task_input = NewAgentTask::new("rerun-segmentation", CHAPTER_TASK_TYPE, "v1");
    let task = database
        .repository()
        .get_or_create_agent_task(&task_input)
        .expect("create task");
    database
        .repository()
        .update_agent_task_status(task.id, "succeeded", 2, 1, None)
        .expect("update status to succeeded");

    let loaded = database
        .repository()
        .get_agent_task(task.id)
        .expect("read task")
        .expect("task exists");
    assert_eq!(loaded.status, "succeeded");

    let reset = database
        .repository()
        .reset_agent_task_for_rerun(task.id)
        .expect("reset task");
    assert_eq!(reset.status, "pending");
    assert_eq!(reset.attempt_count, 0);
}

#[test]
fn persisted_failure_message_uses_business_whitelist_without_leaking_details() {
    let legacy_messages = [
        ("字幕证据准备失败，请重试", "字幕证据准备失败，请重试"),
        ("画面证据准备失败，请重试", "画面证据准备失败，请重试"),
        (
            "媒体文件不可用，请重新打开后重试",
            "媒体文件不可用，请重新打开后重试",
        ),
        ("章节结果写入失败，请重试", "章节结果写入失败，请重试"),
    ];

    for (persisted_message, expected_message) in legacy_messages {
        let persisted = PersistedChapterFailure {
            code: "ChapterAnalysisFailed".to_string(),
            message: persisted_message.to_string(),
            summary: None,
            validation_report: None,
        };
        let failure = project_failure(&serde_json::to_string(&persisted).expect("persisted"))
            .expect("persisted failure should project");
        assert_eq!(failure.message, expected_message);
    }

    let direct_code_cases = [
        (
            "AgentNotConfigured",
            "尚未配置可用的 AI Agent，请先完成 Agent 设置。",
        ),
        (
            "AgentUnavailable",
            "章节 Agent 暂时不可用，请检查 Agent 设置后重试。",
        ),
        ("ValidationFailed", "章节分段结果未通过校验。"),
    ];
    for (code, expected_message) in direct_code_cases {
        let persisted = PersistedChapterFailure {
            code: code.to_string(),
            message: "private stderr C:\\secret\\agent.log sqlite JSON-RPC".to_string(),
            summary: None,
            validation_report: None,
        };
        let failure = project_failure(&serde_json::to_string(&persisted).expect("persisted"))
            .expect("persisted failure should project");
        assert_eq!(failure.message, expected_message);
        assert!(!failure.message.contains("private"));
    }

    let unsafe_persisted = PersistedChapterFailure {
        code: "ChapterAnalysisFailed".to_string(),
        message: "stderr C:\\secret\\worker.log; SQL: SELECT * FROM tasks; JSON-RPC".to_string(),
        summary: None,
        validation_report: None,
    };
    let unsafe_failure =
        project_failure(&serde_json::to_string(&unsafe_persisted).expect("persisted"))
            .expect("persisted failure should project");
    assert_eq!(unsafe_failure.message, "章节分段未完成，请再次尝试。");
    assert!(!unsafe_failure.message.contains("stderr"));
    assert!(!unsafe_failure.message.contains("secret"));
    assert!(!unsafe_failure.message.contains("SQL"));
    assert!(!unsafe_failure.message.contains("JSON-RPC"));
}

#[test]
fn authoritative_identity_makes_task_key_path_independent() {
    let identity = ChapterEpisodeIdentity::Authoritative {
        series_stable_id: "tmdb:tv:123".to_string(),
        episode_stable_id: "s02e07".to_string(),
        season: 2,
        episode: 7,
        series_title: Some("示例剧集".to_string()),
        title: Some("第七集".to_string()),
    };
    assert!(identity.validate().is_ok());
    let first = ChapterSegmentationRequest {
        media_path: r"D:\library\old\episode.mkv".to_string(),
        episode_key: r"D:\library\old\episode.mkv".to_string(),
        episode_identity: Some(identity.clone()),
        profile_id: None,
        profiles: None,
        model_id: None,
        reasoning_effort: None,
        subtitle_choice_id: None,
        position_ms: None,
        spoiler_boundary: None,
        resegment: false,
    };
    let second = ChapterSegmentationRequest {
        media_path: r"E:\library\new\renamed.mkv".to_string(),
        episode_key: r"E:\library\new\renamed.mkv".to_string(),
        episode_identity: Some(identity),
        profile_id: None,
        profiles: None,
        model_id: None,
        reasoning_effort: None,
        subtitle_choice_id: None,
        position_ms: None,
        spoiler_boundary: None,
        resegment: false,
    };
    assert_eq!(task_key(&first), task_key(&second));
    assert_eq!(
        task_key(&first),
        "chapter-segmentation:identity:tmdb:tv:123:s02e07"
    );
}

#[test]
fn authoritative_identity_requires_tmdb_tv_shape_and_consistent_episode_key() {
    let invalid_identities = [
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "123".to_string(),
            episode_stable_id: "s02e07".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:movie:123".to_string(),
            episode_stable_id: "s02e07".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:tv:0".to_string(),
            episode_stable_id: "s02e07".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:tv:abc".to_string(),
            episode_stable_id: "s02e07".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:tv:123 ".to_string(),
            episode_stable_id: "s02e07".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:tv:123".to_string(),
            episode_stable_id: "s02e08".to_string(),
            season: 2,
            episode: 7,
            series_title: None,
            title: None,
        },
        ChapterEpisodeIdentity::Authoritative {
            series_stable_id: "tmdb:tv:123".to_string(),
            episode_stable_id: "s00e07".to_string(),
            season: 0,
            episode: 7,
            series_title: None,
            title: None,
        },
    ];

    for identity in invalid_identities {
        assert!(identity.validate().is_err());
        assert!(identity.authoritative_parts().is_none());
    }
}

#[test]
fn legacy_identity_remains_valid_and_never_produces_authoritative_parts() {
    let identity = ChapterEpisodeIdentity::Legacy {
        reason: Some("metadata_incomplete".to_string()),
    };

    assert!(identity.validate().is_ok());
    assert!(identity.authoritative_parts().is_none());
}

#[test]
fn legacy_identity_keeps_path_compatibility_and_serializes_as_legacy() {
    let request = ChapterSegmentationRequest {
        media_path: r"C:\media\episode.mkv".to_string(),
        episode_key: r"C:\media\episode.mkv".to_string(),
        episode_identity: Some(ChapterEpisodeIdentity::Legacy {
            reason: Some("metadata_incomplete".to_string()),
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
        task_key(&request),
        r"chapter-segmentation:C:\media\episode.mkv:C:\media\episode.mkv"
    );
    let value = serde_json::to_value(request.episode_identity.expect("identity"))
        .expect("identity should serialize");
    assert_eq!(
        value.get("kind").and_then(|value| value.as_str()),
        Some("legacy")
    );
}

#[test]
fn chapter_revision_projection_accepts_legacy_and_current_field_names() {
    let parsed = parse_chapter_revision_content(
        r#"{
                "mainline":"主线",
                "recap":"前情",
                "outlook":"后续",
                "highlights":["重点一"],
                "questions":["问题一"],
                "evidence_asset_ids":[7,0,-1],
                "draft_key":"chapter-1"
            }"#,
        "chapter_draft:legacy-key",
    );

    assert_eq!(parsed.mainline.as_deref(), Some("主线"));
    assert_eq!(parsed.recap.as_deref(), Some("前情"));
    assert_eq!(parsed.outlook.as_deref(), Some("后续"));
    assert_eq!(parsed.watch_points, vec!["重点一"]);
    assert_eq!(parsed.questions, vec!["问题一"]);
    assert_eq!(parsed.evidence_asset_ids, vec![7]);
    assert_eq!(parsed.draft_key.as_deref(), Some("chapter-1"));

    let legacy = parse_chapter_revision_content("not-json", "chapter_draft:legacy-key");
    assert_eq!(legacy.draft_key.as_deref(), Some("legacy-key"));
    assert!(legacy.mainline.is_none());
}

#[test]
fn chapter_asset_projection_normalizes_captured_frame_types() {
    assert_eq!(normalized_asset_kind("jpeg_frame"), "screenshot");
    assert_eq!(normalized_asset_kind("screenshot"), "screenshot");
    assert_eq!(normalized_asset_kind("cover"), "cover");
    assert_eq!(normalized_asset_kind("other"), "image");
}

fn test_asset(path: &Path, asset_type: &str) -> ChapterAssetRecord {
    ChapterAssetRecord {
        id: 7,
        chapter_id: 3,
        asset_type: asset_type.to_string(),
        path: path.to_string_lossy().into_owned(),
        content_hash: "fixture-hash".to_string(),
        captured_at_ms: 1_000,
        width: Some(640),
        height: Some(360),
        source: "fixture".to_string(),
        created_at_ms: 1_000,
    }
}

#[test]
fn chapter_asset_reference_accepts_only_positive_opaque_ids() {
    assert_eq!(parse_opaque_asset_id("chapter-asset:7"), Some(7));
    assert!(parse_opaque_asset_id("chapter-asset:0").is_none());
    assert!(parse_opaque_asset_id("chapter-asset:-1").is_none());
    assert!(parse_opaque_asset_id("chapter-asset:7/secret").is_none());
    assert!(parse_opaque_asset_id(r"C:\secret\frame.jpg").is_none());
}

#[test]
fn chapter_asset_loader_returns_image_data_without_exposing_path() {
    let dir = std::env::temp_dir().join(format!(
        "dawnsight-chapter-asset-success-{}",
        std::process::id()
    ));
    let root = dir.join(CHAPTER_ASSET_ROOT);
    std::fs::create_dir_all(&root).expect("asset fixture root");
    let image = root.join("frame.png");
    std::fs::write(
        &image,
        [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0x00],
    )
    .expect("image fixture");

    let result = read_chapter_asset_file(&test_asset(&image, "jpeg_frame"), &root)
        .expect("load image")
        .expect("image should be present");
    assert_eq!(result.mime, "image/png");
    assert!(!result.data.is_empty());
    let serialized = serde_json::to_string(&result).expect("serialize image data");
    let image_path = image.to_string_lossy().into_owned();
    assert!(!serialized.contains(&image_path));

    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn chapter_asset_loader_degrades_missing_non_image_and_outside_paths_to_placeholder() {
    let dir = std::env::temp_dir().join(format!(
        "dawnsight-chapter-asset-boundary-{}",
        std::process::id()
    ));
    let root = dir.join(CHAPTER_ASSET_ROOT);
    std::fs::create_dir_all(&root).expect("asset fixture root");
    let missing = root.join("missing.jpg");
    assert!(
        read_chapter_asset_file(&test_asset(&missing, "jpeg_frame"), &root)
            .expect("missing file is safe")
            .is_none()
    );

    let text = root.join("not-an-image.txt");
    std::fs::write(&text, b"not an image").expect("text fixture");
    assert!(
        read_chapter_asset_file(&test_asset(&text, "jpeg_frame"), &root)
            .expect("non-image is safe")
            .is_none()
    );

    let outside = dir.join("outside.jpg");
    std::fs::write(&outside, [0xff, 0xd8, 0xff, 0xd9]).expect("outside fixture");
    assert!(
        read_chapter_asset_file(&test_asset(&outside, "jpeg_frame"), &root)
            .expect("outside path is safe")
            .is_none()
    );

    let _ = std::fs::remove_dir_all(dir);
}
