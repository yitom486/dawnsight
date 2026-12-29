use super::watch_feed::{
    empty_watch_feed_response, map_watch_feed_item, merge_watch_feed_item_records,
    opaque_asset_refs, watch_feed_identity_plan, WatchFeedIdentity,
};
use super::*;
use dawnsight_library::{
    ChapterAssetRecord, ChapterRecord, MediaMetadataContext, StoredMetadataKind,
    WatchFeedItemRecord,
};

fn video_context() -> VideoPromptContext {
    VideoPromptContext {
        media_path: Some("D:/media/episode-01.mp4".into()),
        media_title: Some("第一集".into()),
        position_ms: Some(42_000),
        duration_ms: Some(600_000),
        season: Some(1),
        episode: Some(1),
        episode_title: Some("开端".into()),
        ..VideoPromptContext::default()
    }
}

#[test]
fn task_contracts_come_from_the_prompt_repository() {
    let contracts = super::acp_task_contracts();
    assert_eq!(contracts.len(), TaskId::ALL.len());
    for contract in &contracts {
        assert!(!contract.task_id.is_empty());
        assert!(contract.output_contract_version.contains('.'));
        assert!(!contract.prompt_version.is_empty());
    }
    let recap = contracts
        .iter()
        .find(|contract| contract.task_id == "chapter_recap")
        .expect("chapter_recap contract");
    assert_eq!(recap.output_contract_version, "chapter_recap.v1");
}

#[test]
fn task_route_uses_stable_id_and_current_position_boundary() {
    let result = compose_task_prompt("chapter_outlook", "请关注人物关系", Some(&video_context()));
    let prompt = match result {
        Ok(prompt) => prompt,
        Err(error) => panic!("expected task prompt, got {error}"),
    };

    assert!(prompt.contains("Dawnsight task: chapter_outlook"));
    assert!(prompt.contains("current_position"));
    assert!(prompt.contains("请关注人物关系"));
    assert!(prompt.contains("episode-01.mp4"));
}

#[test]
fn task_route_does_not_add_instruction_to_tasks_without_that_slot() {
    let result = compose_task_prompt("plot_summary", "不要加入这段话", Some(&video_context()));
    let prompt = match result {
        Ok(prompt) => prompt,
        Err(error) => panic!("expected task prompt, got {error}"),
    };

    assert!(!prompt.contains("不要加入这段话"));
    assert!(prompt.contains("Dawnsight task: plot_summary"));
}

#[test]
fn task_route_rejects_unknown_or_contextless_tasks() {
    let unknown = compose_task_prompt("not_a_task", "", Some(&video_context()));
    assert_eq!(
        unknown.as_ref().err().map(|error| error.message.as_str()),
        Some("快捷 AI 操作不受支持")
    );

    let missing_context = compose_task_prompt("chapter_recap", "", None);
    assert_eq!(
        missing_context
            .as_ref()
            .err()
            .map(|error| error.message.as_str()),
        Some("请先打开视频后再使用快捷 AI 操作")
    );
}

fn test_composed(task_id: TaskId) -> ComposedPrompt {
    let slots = PromptSlots::default();
    match compose_prompt(task_id, &slots) {
        Ok(prompt) => prompt,
        Err(error) => panic!("expected test prompt, got {error}"),
    }
}

fn valid_recap_reply() -> String {
    let version = TaskId::ChapterRecap.definition().output_contract_version;
    format!(r#"{{"version": "{version}", "summary": "Grounded recap.", "evidence": []}}"#)
}

#[test]
fn shortcut_loop_returns_first_reply_when_valid() {
    let composed = test_composed(TaskId::ChapterRecap);
    let initial = composed.initial_prompt().to_string();
    let expected = valid_recap_reply();
    let mut calls = Vec::new();
    let mut sender = |text: &str| -> Result<String, AcpError> {
        calls.push(text.to_string());
        Ok(expected.clone())
    };
    let result = match run_shortcut_with_validation(
        TaskId::ChapterRecap,
        composed,
        initial.clone(),
        &mut sender,
    ) {
        Ok(reply) => reply,
        Err(error) => panic!("expected reply, got {error}"),
    };
    assert_eq!(result, expected);
    assert_eq!(calls, vec![initial]);
}

#[test]
fn shortcut_loop_retries_with_incremental_delta() {
    let composed = test_composed(TaskId::ChapterRecap);
    let initial = composed.initial_prompt().to_string();
    let fixed = valid_recap_reply();
    let mut calls = Vec::new();
    let mut first = true;
    let mut sender = |text: &str| -> Result<String, AcpError> {
        calls.push(text.to_string());
        if first {
            first = false;
            Ok("not json at all".to_string())
        } else {
            Ok(fixed.clone())
        }
    };
    let result = match run_shortcut_with_validation(
        TaskId::ChapterRecap,
        composed,
        initial.clone(),
        &mut sender,
    ) {
        Ok(reply) => reply,
        Err(error) => panic!("expected retried reply, got {error}"),
    };
    assert_eq!(result, fixed);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0], initial);
    assert!(calls[1].contains("Validation retry"));
    assert!(calls[1].contains("invalid_json"));
    assert!(!calls[1].contains("Dawnsight task:"));
}

#[test]
fn shortcut_loop_returns_last_reply_when_budget_exhausted() {
    let composed = test_composed(TaskId::ChapterRecap);
    let initial = composed.initial_prompt().to_string();
    let mut calls = Vec::new();
    let mut sender = |text: &str| -> Result<String, AcpError> {
        calls.push(text.to_string());
        Ok("still not json".to_string())
    };
    let result = match run_shortcut_with_validation(
        TaskId::ChapterRecap,
        composed,
        initial.clone(),
        &mut sender,
    ) {
        Ok(reply) => reply,
        Err(error) => panic!("budget exhaustion should return last reply, got {error}"),
    };
    assert_eq!(result, "still not json");
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[0], initial);
    for retry in calls.iter().skip(1) {
        assert!(retry.contains("Validation retry"));
        assert!(!retry.contains("Dawnsight task:"));
    }
}

#[test]
fn shortcut_loop_propagates_sender_errors() {
    let composed = test_composed(TaskId::ChapterRecap);
    let initial = composed.initial_prompt().to_string();
    let mut calls = Vec::new();
    let mut sender = |text: &str| -> Result<String, AcpError> {
        calls.push(text.to_string());
        Err(AcpError::cancelled())
    };
    let error =
        match run_shortcut_with_validation(TaskId::ChapterRecap, composed, initial, &mut sender) {
            Ok(reply) => panic!("expected sender error, got reply {reply}"),
            Err(error) => error,
        };
    assert_eq!(error.code, crate::acp::AcpErrorCode::Cancelled);
    assert_eq!(calls.len(), 1);
}

fn stored_metadata(
    kind: StoredMetadataKind,
    tmdb_id: u64,
    series_tmdb_id: Option<u64>,
    season: Option<u32>,
    episode: Option<u32>,
) -> dawnsight_library::StoredMetadata {
    dawnsight_library::StoredMetadata {
        schema_version: 2,
        kind,
        tmdb_id,
        series_tmdb_id,
        title: "测试媒体".into(),
        original_title: None,
        original_language: None,
        title_zh: None,
        overview: None,
        year: None,
        season,
        episode,
        genres: Vec::new(),
        cast: Vec::new(),
        creators: Vec::new(),
        network: None,
        status: None,
        updated_at_ms: 1,
    }
}

fn feed_item(id: i64, dedupe_key: &str, content: &str) -> WatchFeedItemRecord {
    feed_item_in_scope(id, dedupe_key, content, None, Some(1))
}

fn feed_item_in_scope(
    id: i64,
    dedupe_key: &str,
    content: &str,
    chapter_id: Option<i64>,
    task_id: Option<i64>,
) -> WatchFeedItemRecord {
    WatchFeedItemRecord {
        id,
        episode_id: Some(1),
        chapter_id,
        revision_id: None,
        task_id,
        item_type: "summary".into(),
        source: "ai".into(),
        content: content.into(),
        spoiler_level: "current_chapter".into(),
        content_version: "v1".into(),
        dedupe_key: dedupe_key.into(),
        published_at_ms: Some(id),
        created_at_ms: id,
    }
}

#[test]
fn watch_feed_identity_plan_prefers_valid_tmdb_episode_identity() {
    let context = MediaMetadataContext {
        media_path: "D:/media/episode-03.mp4".into(),
        group: stored_metadata(StoredMetadataKind::Series, 1234, None, None, None),
        item: Some(stored_metadata(
            StoredMetadataKind::Episode,
            5678,
            Some(1234),
            Some(2),
            Some(3),
        )),
        wiki: None,
        merged: None,
    };

    let plan = watch_feed_identity_plan(&context.media_path, Some(&context));
    assert_eq!(
        plan.authoritative,
        Some(WatchFeedIdentity {
            series_stable_id: "tmdb:tv:1234".into(),
            episode_stable_id: "s02e03".into(),
        })
    );
    assert_eq!(plan.legacy_episode_stable_id, "D:/media/episode-03.mp4");
}

#[test]
fn watch_feed_identity_plan_falls_back_when_library_context_is_incomplete() {
    let context = MediaMetadataContext {
        media_path: "D:/media/episode-03.mp4".into(),
        group: stored_metadata(StoredMetadataKind::Series, 1234, None, None, None),
        item: Some(stored_metadata(
            StoredMetadataKind::Episode,
            5678,
            Some(9999),
            Some(2),
            Some(3),
        )),
        wiki: None,
        merged: None,
    };

    let plan = watch_feed_identity_plan(&context.media_path, Some(&context));
    assert!(plan.authoritative.is_none());
    assert_eq!(
        plan.legacy_series_stable_id,
        "media-series:D:/media/episode-03.mp4"
    );
}

#[test]
fn watch_feed_merge_is_deterministic_and_authoritative_first() {
    let authoritative = vec![feed_item(10, "summary:1", "权威摘要")];
    let legacy = vec![
        feed_item(20, "summary:1", "旧摘要"),
        feed_item(21, "question:1", "旧问题"),
    ];

    let first = merge_watch_feed_item_records(&[authoritative.clone(), legacy.clone()]);
    let second = merge_watch_feed_item_records(&[authoritative, legacy]);

    assert_eq!(first, second);
    assert_eq!(
        first
            .iter()
            .map(|(source, item)| (*source, item.id, item.content.as_str()))
            .collect::<Vec<_>>(),
        vec![(0, 10, "权威摘要"), (1, 21, "旧问题")]
    );
}

#[test]
fn watch_feed_fallback_key_keeps_same_text_in_different_chapters_or_tasks() {
    let same_text_different_chapter = feed_item_in_scope(30, "", "相同内容", Some(1), Some(7));
    let same_text_different_task = feed_item_in_scope(31, "", "相同内容", Some(1), Some(8));
    let same_text_different_chapter_again =
        feed_item_in_scope(32, "", "相同内容", Some(2), Some(7));

    let merged = merge_watch_feed_item_records(&[
        vec![same_text_different_chapter],
        vec![same_text_different_task, same_text_different_chapter_again],
    ]);

    assert_eq!(
        merged.iter().map(|(_, item)| item.id).collect::<Vec<_>>(),
        vec![30, 31, 32]
    );
}

#[test]
fn watch_feed_dto_preserves_projection_links_and_spoiler_fields() {
    let item = WatchFeedItemRecord {
        id: 7,
        episode_id: Some(2),
        chapter_id: Some(3),
        revision_id: Some(4),
        task_id: Some(5),
        item_type: "chapter".to_string(),
        source: "ai".to_string(),
        content: "章节主线".to_string(),
        spoiler_level: "current_chapter".to_string(),
        content_version: "v1".to_string(),
        dedupe_key: "task:5:chapter-feed:1".to_string(),
        published_at_ms: Some(100),
        created_at_ms: 100,
    };
    let chapter = ChapterRecord {
        id: 3,
        episode_id: 2,
        stable_id: "chapter-1".to_string(),
        source: "ai".to_string(),
        start_ms: 1_000,
        end_ms: 2_000,
        spoiler_level: "current_chapter".to_string(),
        title: Some("初见".to_string()),
        mainline: Some("主线".to_string()),
        status: "ready".to_string(),
        created_at_ms: 100,
        updated_at_ms: 100,
    };

    let dto = map_watch_feed_item(
        &item,
        Some(&chapter),
        None,
        None,
        vec!["opaque-frame-1".to_string()],
        Some("opaque-cover-1".to_string()),
    );

    assert_eq!(dto.chapter_id, Some(3));
    assert_eq!(dto.revision_id, Some(4));
    assert_eq!(dto.spoiler_level, "current_chapter");
    assert_eq!(
        dto.chapter
            .as_ref()
            .and_then(|value| value.title.as_deref()),
        Some("初见")
    );
    assert_eq!(dto.screenshot_refs, vec!["opaque-frame-1"]);
    assert_eq!(dto.cover_ref.as_deref(), Some("opaque-cover-1"));
}

#[test]
fn watch_feed_asset_paths_become_opaque_resource_ids() {
    let assets = vec![
        ChapterAssetRecord {
            id: 11,
            chapter_id: 3,
            asset_type: "screenshot".to_string(),
            path: r"C:\private\frame.png".to_string(),
            content_hash: "frame-hash".to_string(),
            captured_at_ms: 1_000,
            width: None,
            height: None,
            source: "ai".to_string(),
            created_at_ms: 1_000,
        },
        ChapterAssetRecord {
            id: 12,
            chapter_id: 3,
            asset_type: "cover".to_string(),
            path: r"C:\private\cover.png".to_string(),
            content_hash: "cover-hash".to_string(),
            captured_at_ms: 1_100,
            width: None,
            height: None,
            source: "ai".to_string(),
            created_at_ms: 1_100,
        },
    ];

    let (screenshots, cover) = opaque_asset_refs(&assets);
    assert_eq!(screenshots, vec!["chapter-asset:11"]);
    assert_eq!(cover.as_deref(), Some("chapter-asset:12"));
    assert!(!screenshots
        .iter()
        .any(|reference| reference.contains("private")));
    assert!(!cover.unwrap_or_default().contains("private"));
}

#[test]
fn empty_watch_feed_response_is_safe_and_explicit() {
    let response = empty_watch_feed_response();
    assert_eq!(response.source, AcpWatchFeedSource::Empty);
    assert!(response.items.is_empty());
}

#[test]
fn chat_header_reflects_the_current_host_boundary_after_switching_presets() {
    use dawnsight_mcp::ChatSpoilerPreset::*;
    let mut anchor: dawnsight_mcp::PromptAnchor = serde_json::from_value(serde_json::json!({
        "mediaPath": "fixture.mp4", "positionMs": 42_000, "durationMs": 600_000, "sentAtMs": 1
    }))
    .unwrap();
    for (preset, expected) in [
        (Series, "全剧"),
        (Episode, "本集结束"),
        (Standard, "4:42"),
        (Strict, "1:12"),
        (NoPreview, "0:42"),
    ] {
        anchor.apply_chat_spoiler_preset(preset);
        assert!(chat_read_boundary(&anchor).contains(expected));
    }
}

#[test]
fn fold_context_text_includes_episode_metadata_when_populated() {
    let mut context = video_context();
    context.episode_overview = Some("第一line\n第二line".to_string());
    let folded = fold_context_text(&Some(context), "这里发生了什么？".to_string());
    assert!(folded.contains("【当前媒体】第一集｜本集：开端｜位置0:42 / 时长10:00"));
    assert!(folded.contains("【本集简介】第一line 第二line"));
    assert!(folded.ends_with("\n这里发生了什么？"));

    // Subsequent turns without media switch omit episode_title / episode_overview.
    let mut steady = video_context();
    steady.episode_title = None;
    steady.episode_overview = None;
    let steady_folded = fold_context_text(&Some(steady), "继续".to_string());
    assert!(!steady_folded.contains("｜本集："));
    assert!(!steady_folded.contains("【本集简介】"));
}
