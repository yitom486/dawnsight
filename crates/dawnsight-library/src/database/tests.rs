use super::*;
use crate::model::{IndexedMediaFile, MediaGroup};
use rusqlite::params;

fn value_or_panic<T>(result: DatabaseResult<T>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("unexpected database error: {}", error.message),
    }
}

fn sqlite_or_panic<T>(result: rusqlite::Result<T>) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("unexpected sqlite error: {error}"),
    }
}

#[test]
fn migration_is_repeatable_and_creates_the_initial_schema() {
    let mut database = value_or_panic(Database::open_in_memory());
    assert_eq!(
        value_or_panic(database.schema_version()),
        CURRENT_SCHEMA_VERSION
    );
    assert!(database.migrate().is_ok());
    assert_eq!(
        value_or_panic(database.schema_version()),
        CURRENT_SCHEMA_VERSION
    );

    for table in [
        "series",
        "episodes",
        "episode_chapters",
        "chapter_assets",
        "chapter_revisions",
        "agent_tasks",
        "agent_attempts",
        "agent_task_chapters",
        "question_candidates",
        "watch_feed_items",
        "app_settings",
        "chat_snapshots",
        "acp_session_hints",
    ] {
        assert!(
            value_or_panic(database.table_exists(table)),
            "missing {table}"
        );
    }
}

#[test]
fn authoritative_tv_match_produces_path_independent_episode_identity() {
    let database = value_or_panic(Database::open_in_memory());
    let index = LibraryIndex {
        schema_version: 1,
        root: "D:/Media".into(),
        updated_at_ms: 1,
        files: vec![IndexedMediaFile {
            relative_path: "Example.Show/S01E02.mkv".into(),
            file_name: "S01E02.mkv".into(),
            size_bytes: 1,
            modified_at_ms: 1,
            group_key: "Example.Show".into(),
            season: Some(1),
            episode: Some(2),
        }],
        groups: vec![MediaGroup {
            key: "Example.Show".into(),
            display_name: "Example Show".into(),
            kind: MediaGroupKind::Series,
            files: vec!["Example.Show/S01E02.mkv".into()],
            manual_title: None,
            resolution: GroupResolution::Matched {
                tmdb_id: 42,
                media_type: MetadataMediaType::Tv,
            },
        }],
    };

    let identity = value_or_panic(
        database.episode_identity_for_media(&index, Path::new("d:/media/example.show/S01E02.mkv")),
    );
    assert_eq!(identity, Some(("tmdb:tv:42".into(), "s01e02".into())));
}

#[test]
fn unresolved_group_never_falls_back_to_a_path_identity() {
    let database = value_or_panic(Database::open_in_memory());
    let index = LibraryIndex {
        schema_version: 1,
        root: "D:/Media".into(),
        updated_at_ms: 1,
        files: vec![IndexedMediaFile {
            relative_path: "Unresolved/S01E02.mkv".into(),
            file_name: "S01E02.mkv".into(),
            size_bytes: 1,
            modified_at_ms: 1,
            group_key: "Unresolved".into(),
            season: Some(1),
            episode: Some(2),
        }],
        groups: vec![MediaGroup {
            key: "Unresolved".into(),
            display_name: "Unresolved".into(),
            kind: MediaGroupKind::Series,
            files: vec!["Unresolved/S01E02.mkv".into()],
            manual_title: None,
            resolution: GroupResolution::Pending,
        }],
    };

    let identity = value_or_panic(
        database.episode_identity_for_media(&index, Path::new("D:/Media/Unresolved/S01E02.mkv")),
    );
    assert_eq!(identity, None);
}

#[test]
fn get_or_create_episode_is_idempotent_and_identity_lookup_ignores_paths() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let series_id = value_or_panic(repository.insert_series(&NewSeries::new(
        "tmdb:tv:42",
        "Example Show",
        "library",
    )));
    let mut input = NewEpisode::new(series_id, "s01e02", "local");
    input.season_number = Some(1);
    input.episode_number = Some(2);

    let first = value_or_panic(repository.get_or_create_episode(&input));
    let second = value_or_panic(repository.get_or_create_episode(&input));
    assert_eq!(first.id, second.id);
    assert_eq!(
        value_or_panic(repository.get_episode_by_identity("tmdb:tv:42", "s01e02"))
            .map(|episode| episode.id),
        Some(first.id)
    );
}

#[test]
fn v1_task_data_survives_output_json_migration() {
    let connection = sqlite_or_panic(Connection::open_in_memory());
    sqlite_or_panic(connection.execute_batch(MIGRATION_1_SQL));
    sqlite_or_panic(connection.execute_batch(
        "CREATE TABLE schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );",
    ));
    sqlite_or_panic(connection.execute(
        "INSERT INTO schema_migrations(version, applied_at_ms) VALUES (1, 1)",
        [],
    ));
    sqlite_or_panic(connection.execute(
        "INSERT INTO agent_tasks(
            task_key, task_type, episode_id, chapter_id, status, session_id,
            prompt_version, output_contract_version, attempt_count, retry_count,
            max_attempts, validation_report, created_at_ms, updated_at_ms
         ) VALUES (?1, ?2, NULL, NULL, ?3, NULL, ?4, NULL, 0, 0, 3, NULL, 1, 1)",
        params!["legacy-task", "chapter_segment", "pending", "v1"],
    ));

    let mut database = Database { connection };
    value_or_panic(database.migrate());
    let task = value_or_panic(database.repository().get_agent_task_by_key("legacy-task"));
    let task = match task {
        Some(task) => task,
        None => panic!("legacy task was not preserved"),
    };
    assert_eq!(task.task_key, "legacy-task");
    assert_eq!(task.status, "pending");
    assert_eq!(task.output_json, None);
}

#[test]
fn future_schema_is_rejected_without_running_a_partial_migration() {
    let connection = sqlite_or_panic(Connection::open_in_memory());
    sqlite_or_panic(connection.execute_batch(
        "CREATE TABLE schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );
         INSERT INTO schema_migrations(version, applied_at_ms) VALUES (99, 1);",
    ));
    let mut database = Database { connection };
    let error = match database.migrate() {
        Ok(()) => panic!("future schema was accepted"),
        Err(error) => error,
    };
    assert_eq!(error.code, DatabaseErrorCode::UnsupportedSchema);
    assert!(value_or_panic(database.table_exists("schema_migrations")));
}

#[test]
fn foreign_keys_are_enforced() {
    let database = value_or_panic(Database::open_in_memory());
    let result = database.repository().insert_episode(&NewEpisode::new(
        999,
        "episode-without-series",
        "local",
    ));
    assert!(result.is_err());
    let error = match result {
        Ok(_) => panic!("foreign-key insert unexpectedly succeeded"),
        Err(error) => error,
    };
    assert_eq!(error.code, DatabaseErrorCode::ConstraintViolation);
    assert!(!error.message.contains("FOREIGN KEY"));
}

#[test]
fn chapter_bounds_and_agent_task_status_round_trip() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let series_id =
        value_or_panic(repository.insert_series(&NewSeries::new("series-1", "示例剧集", "online")));
    let episode_id = value_or_panic(repository.insert_episode(&NewEpisode::new(
        series_id,
        "episode-1",
        "online",
    )));

    let invalid_chapter = repository.insert_chapter(&NewChapter::new(
        episode_id,
        "chapter-invalid",
        100,
        100,
        "ai",
    ));
    assert!(invalid_chapter.is_err());
    assert_eq!(
        invalid_chapter.err().map(|error| error.message).as_deref(),
        Some("章节结束时间必须晚于开始时间")
    );

    let chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        episode_id,
        "chapter-1",
        100,
        1_000,
        "ai",
    )));
    let chapter = value_or_panic(repository.get_chapter(chapter_id));
    let chapter = match chapter {
        Some(chapter) => chapter,
        None => panic!("chapter was not persisted"),
    };
    assert_eq!((chapter.start_ms, chapter.end_ms), (100, 1_000));

    let mut task = NewAgentTask::new("task-1", "chapter_segment", "prompt-v1");
    task.episode_id = Some(episode_id);
    task.chapter_id = Some(chapter_id);
    let task_id = value_or_panic(repository.insert_agent_task(&task));
    assert!(value_or_panic(repository.update_agent_task_status(
        task_id,
        "validation_failure",
        2,
        1,
        Some("missing title"),
    )));
    let task = value_or_panic(repository.get_agent_task(task_id));
    let task = match task {
        Some(task) => task,
        None => panic!("task was not persisted"),
    };
    assert_eq!(task.status, "validation_failure");
    assert_eq!((task.attempt_count, task.retry_count), (2, 1));
    assert_eq!(task.max_attempts, 3);
    assert_eq!(task.validation_report.as_deref(), Some("missing title"));
}

#[test]
fn chapter_task_scope_is_idempotent_and_rejects_cross_task_reuse() {
    let mut database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let series_id =
        value_or_panic(repository.insert_series(&NewSeries::new("series-scope", "Scope", "local")));
    let episode_id = value_or_panic(repository.insert_episode(&NewEpisode::new(
        series_id,
        "episode-scope",
        "local",
    )));
    let mut task_input = NewAgentTask::new("chapter-scope-1", "chapter_generation", "prompt-v1");
    task_input.episode_id = Some(episode_id);
    task_input.status = "running".into();
    let task_id = value_or_panic(repository.insert_agent_task(&task_input));
    let attempt_id = value_or_panic(repository.insert_agent_attempt(&NewAgentAttempt::new(
        task_id,
        1,
        "initial",
        "running",
        "prompt-v1",
        1,
    )));
    assert!(attempt_id > 0);
    drop(repository);

    let mut chapter = NewChapter::new(episode_id, "outline-1", 0, 1_000, "chapter_agent_mcp");
    chapter.title = Some("Opening".into());
    let first = value_or_panic(database.transaction(|repo| {
        repo.upsert_draft_chapter_for_agent_task(task_id, episode_id, &chapter)
    }));
    let second = value_or_panic(database.transaction(|repo| {
        repo.upsert_draft_chapter_for_agent_task(task_id, episode_id, &chapter)
    }));
    assert_eq!(first.id, second.id);
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_chapters_by_agent_task(task_id, episode_id)
        )
        .len(),
        1
    );

    let mut replacement_input =
        NewChapter::new(episode_id, "outline-2", 1_000, 2_000, "chapter_agent_mcp");
    replacement_input.title = Some("Replacement".into());
    let replacement = value_or_panic(database.transaction(|repo| {
        let replacement =
            repo.upsert_draft_chapter_for_agent_task(task_id, episode_id, &replacement_input)?;
        repo.replace_agent_task_chapter_outline(task_id, episode_id, &[replacement.id])?;
        Ok(replacement)
    }));
    assert!(value_or_panic(database.repository().get_chapter(first.id)).is_none());
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_chapters_by_agent_task(task_id, episode_id)
        )
        .iter()
        .map(|chapter| chapter.id)
        .collect::<Vec<_>>(),
        vec![replacement.id]
    );

    let _asset = value_or_panic(database.transaction(|repo| {
        repo.insert_chapter_asset_for_agent_task(
            task_id,
            episode_id,
            &NewChapterAsset::new(
                replacement.id,
                "jpeg_frame",
                "chapter-assets/frame.jpg",
                "hash-1",
                1_200,
                "chapter_agent_mcp",
            ),
        )
    }));
    let mut first_revision_input = NewChapterRevision::new(
        replacement.id,
        1,
        "chapter_draft:retry-key",
        "old draft",
        "chapter_agent_mcp",
        "prompt-v1",
    );
    let first_revision = value_or_panic(database.transaction(|repo| {
        repo.insert_draft_revision_for_agent_task(task_id, episode_id, &first_revision_input)
    }));
    first_revision_input.validation_report = Some("updated".into());
    first_revision_input.content = "new draft".into();
    first_revision_input.revision_number = 2;
    let second_revision = value_or_panic(database.transaction(|repo| {
        repo.insert_draft_revision_for_agent_task(task_id, episode_id, &first_revision_input)
    }));
    assert_eq!(first_revision.id, second_revision.id);
    assert_eq!(second_revision.content, "new draft");

    let mut first_feed = NewWatchFeedItem::new(
        "mainline",
        "chapter_agent_mcp",
        "old feed",
        "episode",
        "prompt-v1",
        "chapter-feed:retry-key",
    );
    first_feed.episode_id = Some(episode_id);
    first_feed.chapter_id = Some(replacement.id);
    first_feed.revision_id = Some(first_revision.id);
    first_feed.task_id = Some(task_id);
    let first_feed_record = value_or_panic(database.transaction(|repo| {
        repo.insert_draft_feed_item_for_agent_task(task_id, episode_id, &first_feed)
    }));
    let mut second_feed = first_feed.clone();
    second_feed.content = "new feed".into();
    second_feed.revision_id = Some(second_revision.id);
    let second_feed_record = value_or_panic(database.transaction(|repo| {
        repo.insert_draft_feed_item_for_agent_task(task_id, episode_id, &second_feed)
    }));
    assert_eq!(first_feed_record.id, second_feed_record.id);
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_watch_feed_items_by_episode(episode_id)
        )
        .into_iter()
        .find(|item| item.dedupe_key == "chapter-feed:retry-key")
        .map(|item| item.content),
        Some("new feed".into())
    );

    let mut other = NewAgentTask::new("chapter-scope-2", "chapter_generation", "prompt-v1");
    other.episode_id = Some(episode_id);
    other.status = "running".into();
    let other_id = value_or_panic(database.repository().insert_agent_task(&other));
    let result = database.transaction(|repo| {
        repo.upsert_draft_chapter_for_agent_task(other_id, episode_id, &replacement_input)
    });
    assert!(result.is_err());
}

#[test]
fn agent_task_key_lifecycle_is_idempotent_and_persists_session() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let mut input = NewAgentTask::new("episode-1:chapter-1:segment", "chapter_segment", "v1");
    input.max_attempts = 3;

    let first = value_or_panic(repository.get_or_create_agent_task(&input));
    let second = value_or_panic(repository.get_or_create_agent_task(&input));
    assert_eq!(first.id, second.id);
    assert!(value_or_panic(
        repository.is_agent_task_active(&input.task_key)
    ));

    assert!(value_or_panic(repository.update_agent_task_session_id(
        &input.task_key,
        Some("session-1"),
    )));
    assert!(value_or_panic(repository.update_agent_task_status_by_key(
        &input.task_key,
        "validation_failure",
        1,
        1,
        Some("标题缺失"),
    )));

    let task = value_or_panic(repository.get_agent_task_by_key(&input.task_key));
    let task = match task {
        Some(task) => task,
        None => panic!("task was not persisted by key"),
    };
    assert_eq!(task.id, first.id);
    assert_eq!(task.session_id.as_deref(), Some("session-1"));
    assert_eq!((task.attempt_count, task.retry_count), (1, 1));
    assert_eq!(task.validation_report.as_deref(), Some("标题缺失"));
    assert!(value_or_panic(repository.get_active_agent_task_by_key(&input.task_key)).is_some());
}

#[test]
fn completed_agent_task_persists_structured_output() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let input = NewAgentTask::new("output-task", "chapter_segmentation", "1.0");
    let created = value_or_panic(repository.get_or_create_agent_task(&input));
    let claimed = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    assert_eq!(claimed.as_ref().map(|task| task.attempt_count), Some(1));

    assert!(value_or_panic(repository.complete_agent_task(
        created.id,
        "succeeded",
        1,
        0,
        None,
        r#"{"chapters":[]}"#,
    )));
    let persisted = value_or_panic(repository.get_agent_task(created.id));
    let persisted = match persisted {
        Some(task) => task,
        None => panic!("completed task was not persisted"),
    };
    assert_eq!(persisted.status, "succeeded");
    assert_eq!(persisted.output_json.as_deref(), Some(r#"{"chapters":[]}"#));
}

#[test]
fn read_projection_lists_are_episode_scoped_and_select_latest_revision() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let series_id = value_or_panic(repository.insert_series(&NewSeries::new(
        "projection-series",
        "投影测试",
        "local",
    )));
    let episode_id = value_or_panic(repository.insert_episode(&NewEpisode::new(
        series_id,
        "episode-1",
        "local",
    )));
    let other_episode_id = value_or_panic(repository.insert_episode(&NewEpisode::new(
        series_id,
        "episode-2",
        "local",
    )));
    let chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        episode_id,
        "chapter-1",
        1_000,
        2_000,
        "ai",
    )));
    let second_chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        episode_id,
        "chapter-2",
        2_000,
        3_000,
        "ai",
    )));
    let other_chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        other_episode_id,
        "chapter-other",
        0,
        1_000,
        "ai",
    )));

    let first_revision_id = value_or_panic(repository.insert_chapter_revision(
        &NewChapterRevision::new(chapter_id, 1, "generated", "旧版本", "ai", "v1"),
    ));
    let mut latest_revision =
        NewChapterRevision::new(chapter_id, 2, "revision", "新版本", "ai", "v2");
    latest_revision.status = "accepted".to_string();
    let latest_revision_id = value_or_panic(repository.insert_chapter_revision(&latest_revision));

    let _screenshot_id = value_or_panic(repository.insert_chapter_asset(&NewChapterAsset::new(
        chapter_id,
        "screenshot",
        "opaque-screenshot-resource",
        "hash-screenshot",
        1_500,
        "ai",
    )));
    let _cover_id = value_or_panic(repository.insert_chapter_asset(&NewChapterAsset::new(
        chapter_id,
        "cover",
        "opaque-cover-resource",
        "hash-cover",
        1_600,
        "ai",
    )));

    let mut candidate = NewQuestionCandidate::new(
        "这一章的看点是什么？",
        "ai",
        "current_chapter",
        "projection-question",
    );
    candidate.episode_id = Some(episode_id);
    candidate.chapter_id = Some(chapter_id);
    let _candidate_id = value_or_panic(repository.insert_question_candidate(&candidate));

    let mut first_feed = NewWatchFeedItem::new(
        "chapter",
        "ai",
        "章节主线",
        "current_chapter",
        "v1",
        "projection-feed-1",
    );
    first_feed.episode_id = Some(episode_id);
    first_feed.chapter_id = Some(chapter_id);
    first_feed.revision_id = Some(first_revision_id);
    first_feed.published_at_ms = Some(20);
    value_or_panic(repository.insert_watch_feed_item(&first_feed));

    let mut second_feed =
        NewWatchFeedItem::new("recap", "ai", "前情提要", "none", "v1", "projection-feed-2");
    second_feed.episode_id = Some(episode_id);
    second_feed.chapter_id = Some(second_chapter_id);
    second_feed.published_at_ms = Some(10);
    value_or_panic(repository.insert_watch_feed_item(&second_feed));

    let mut other_feed = NewWatchFeedItem::new(
        "chapter",
        "ai",
        "其他集内容",
        "full_media",
        "v1",
        "projection-feed-other",
    );
    other_feed.episode_id = Some(other_episode_id);
    other_feed.chapter_id = Some(other_chapter_id);
    value_or_panic(repository.insert_watch_feed_item(&other_feed));

    let chapters = value_or_panic(repository.list_chapters_by_episode(episode_id));
    assert_eq!(
        chapters
            .iter()
            .map(|chapter| chapter.id)
            .collect::<Vec<_>>(),
        vec![chapter_id, second_chapter_id]
    );
    let feed = value_or_panic(repository.list_watch_feed_items_by_episode(episode_id));
    assert_eq!(feed.len(), 2);
    assert_eq!(feed[0].content, "前情提要");
    assert_eq!(feed[1].content, "章节主线");
    assert_eq!(
        value_or_panic(repository.list_watch_feed_items_by_episode(other_episode_id)).len(),
        1
    );

    let latest = value_or_panic(repository.get_latest_chapter_revision(chapter_id));
    assert_eq!(
        latest.as_ref().map(|revision| revision.id),
        Some(latest_revision_id)
    );
    assert_eq!(
        value_or_panic(repository.list_question_candidates_by_episode(episode_id)).len(),
        1
    );
    assert_eq!(
        value_or_panic(repository.list_question_candidates_by_chapter(chapter_id)).len(),
        1
    );
    assert!(
        value_or_panic(repository.list_question_candidates_by_chapter(second_chapter_id))
            .is_empty()
    );
    let assets = value_or_panic(repository.list_chapter_assets_by_chapter(chapter_id));
    assert_eq!(assets.len(), 2);
    assert_eq!(assets[0].asset_type, "screenshot");
    assert_eq!(assets[1].asset_type, "cover");
}

fn seed_episode_pair(database: &Database) -> (i64, i64) {
    let repository = database.repository();
    let legacy_series = value_or_panic(repository.insert_series(&NewSeries::new(
        "media-series:C:/media/show/s01e01.mkv",
        "Legacy Show",
        "local",
    )));
    let authoritative_series = value_or_panic(repository.insert_series(&NewSeries::new(
        "tmdb:tv:42",
        "Authoritative Show",
        "tmdb",
    )));
    let legacy_episode = value_or_panic(repository.insert_episode(&NewEpisode::new(
        legacy_series,
        "s01e01",
        "local",
    )));
    let mut authoritative_input = NewEpisode::new(authoritative_series, "s01e01", "tmdb");
    authoritative_input.season_number = Some(1);
    authoritative_input.episode_number = Some(1);
    authoritative_input.title = Some("Episode 1".to_string());
    let authoritative_episode = value_or_panic(repository.insert_episode(&authoritative_input));
    (legacy_episode, authoritative_episode)
}

#[test]
fn legacy_episode_migration_handles_missing_source_without_writes() {
    let mut database = value_or_panic(Database::open_in_memory());
    let legacy_series = value_or_panic(database.repository().insert_series(&NewSeries::new(
        "media-series:legacy",
        "Legacy",
        "local",
    )));
    let legacy_episode = value_or_panic(database.repository().insert_episode(&NewEpisode::new(
        legacy_series,
        "s01e01",
        "local",
    )));

    let missing_authoritative = LegacyEpisodeMigration::new(legacy_episode, 9_002);
    let report = value_or_panic(database.migrate_legacy_episode(&missing_authoritative));
    assert_eq!(report.status, EpisodeMigrationStatus::AuthoritativeMissing);
    assert!(value_or_panic(database.repository().get_episode(legacy_episode)).is_some());

    let mut authoritative_only = value_or_panic(Database::open_in_memory());
    let authoritative_series = value_or_panic(
        authoritative_only
            .repository()
            .insert_series(&NewSeries::new("tmdb:tv:42", "Show", "tmdb")),
    );
    let mut authoritative_input = NewEpisode::new(authoritative_series, "s01e01", "tmdb");
    authoritative_input.season_number = Some(1);
    authoritative_input.episode_number = Some(1);
    let authoritative_episode = value_or_panic(
        authoritative_only
            .repository()
            .insert_episode(&authoritative_input),
    );
    let report = value_or_panic(
        authoritative_only
            .migrate_legacy_episode(&LegacyEpisodeMigration::new(9_001, authoritative_episode)),
    );
    assert_eq!(report.status, EpisodeMigrationStatus::LegacyMissing);
}

#[test]
fn legacy_episode_migration_moves_projection_and_preserves_unrewritable_task() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);
    let repository = database.repository();

    let mut chapter = NewChapter::new(legacy_episode, "chapter-1", 0, 10_000, "ai");
    chapter.title = Some("主线".to_string());
    let chapter_id = value_or_panic(repository.insert_chapter(&chapter));
    let _asset_id = value_or_panic(repository.insert_chapter_asset(&NewChapterAsset::new(
        chapter_id,
        "cover",
        "opaque-cover",
        "hash-1",
        1,
        "ai",
    )));
    let _revision_id = value_or_panic(repository.insert_chapter_revision(
        &NewChapterRevision::new(chapter_id, 1, "initial", "content", "ai", "v1"),
    ));

    let mut task_input = NewAgentTask::new("legacy-task-key", "chapter_segmentation", "v1");
    task_input.episode_id = Some(legacy_episode);
    let task = value_or_panic(repository.get_or_create_agent_task(&task_input));
    let _attempt_id = value_or_panic(repository.insert_agent_attempt(&NewAgentAttempt::new(
        task.id,
        1,
        "chapter_segmentation",
        "succeeded",
        "v1",
        1,
    )));

    let mut question = NewQuestionCandidate::new("接下来会发生什么？", "ai", "none", "q-1");
    question.episode_id = Some(legacy_episode);
    question.chapter_id = Some(chapter_id);
    question.task_id = Some(task.id);
    let _question_id = value_or_panic(repository.insert_question_candidate(&question));

    let mut feed = NewWatchFeedItem::new("chapter", "ai", "主线", "none", "v1", "feed-1");
    feed.episode_id = Some(legacy_episode);
    feed.chapter_id = Some(chapter_id);
    feed.task_id = Some(task.id);
    let _feed_id = value_or_panic(repository.insert_watch_feed_item(&feed));
    drop(repository);

    let report = value_or_panic(
        database.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        )),
    );
    assert_eq!(
        report.status,
        EpisodeMigrationStatus::MergedWithPreservedTasks
    );
    assert_eq!(report.moved_chapters, 1);
    assert_eq!(report.moved_questions, 1);
    assert_eq!(report.moved_feed_items, 1);
    assert_eq!(report.preserved_task_keys, vec!["legacy-task-key"]);

    let repository = database.repository();
    let chapters = value_or_panic(repository.list_chapters_by_episode(authoritative_episode));
    assert_eq!(chapters.len(), 1);
    assert_eq!(
        value_or_panic(repository.list_chapter_assets_by_chapter(chapter_id)).len(),
        1
    );
    assert!(value_or_panic(repository.get_latest_chapter_revision(chapter_id)).is_some());
    assert_eq!(
        value_or_panic(repository.list_question_candidates_by_episode(authoritative_episode)).len(),
        1
    );
    assert_eq!(
        value_or_panic(repository.list_watch_feed_items_by_episode(authoritative_episode)).len(),
        1
    );
    let preserved_task = value_or_panic(repository.get_agent_task_by_key("legacy-task-key"));
    assert_eq!(
        preserved_task.as_ref().and_then(|task| task.episode_id),
        Some(legacy_episode)
    );
    drop(repository);

    let repeated = value_or_panic(
        database.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        )),
    );
    assert_eq!(
        repeated.status,
        EpisodeMigrationStatus::MergedWithPreservedTasks
    );
    assert_eq!(repeated.moved_chapters, 0);
    assert_eq!(repeated.moved_questions, 0);
    assert_eq!(repeated.moved_feed_items, 0);
}

#[test]
fn legacy_episode_migration_can_rename_only_an_explicitly_safe_task_key() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);
    let repository = database.repository();
    let mut task_input = NewAgentTask::new("legacy-task-key", "chapter_segmentation", "v1");
    task_input.episode_id = Some(legacy_episode);
    let task = value_or_panic(repository.get_or_create_agent_task(&task_input));
    drop(repository);

    let mut migration = LegacyEpisodeMigration::new(legacy_episode, authoritative_episode);
    migration.task_key_migrations.push(AgentTaskKeyMigration {
        task_id: task.id,
        new_task_key: "chapter-segmentation:identity:tmdb:tv:42:s01e01".to_string(),
    });
    let report = value_or_panic(database.migrate_legacy_episode(&migration));
    assert_eq!(report.status, EpisodeMigrationStatus::Merged);
    assert_eq!(report.renamed_tasks, 1);
    let moved = value_or_panic(
        database
            .repository()
            .get_agent_task_by_key("chapter-segmentation:identity:tmdb:tv:42:s01e01"),
    );
    assert_eq!(
        moved.as_ref().and_then(|task| task.episode_id),
        Some(authoritative_episode)
    );
}

#[test]
fn legacy_episode_migration_keeps_both_tasks_when_new_key_is_occupied() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);
    let repository = database.repository();
    let mut legacy_input = NewAgentTask::new("legacy-task-key", "chapter_segmentation", "v1");
    legacy_input.episode_id = Some(legacy_episode);
    let legacy_task = value_or_panic(repository.get_or_create_agent_task(&legacy_input));
    let mut authoritative_input = NewAgentTask::new(
        "chapter-segmentation:identity:tmdb:tv:42:s01e01",
        "chapter_segmentation",
        "v1",
    );
    authoritative_input.episode_id = Some(authoritative_episode);
    let _authoritative_task =
        value_or_panic(repository.get_or_create_agent_task(&authoritative_input));
    drop(repository);

    let mut migration = LegacyEpisodeMigration::new(legacy_episode, authoritative_episode);
    migration.task_key_migrations.push(AgentTaskKeyMigration {
        task_id: legacy_task.id,
        new_task_key: authoritative_input.task_key,
    });
    let report = value_or_panic(database.migrate_legacy_episode(&migration));
    assert_eq!(report.status, EpisodeMigrationStatus::Conflict);
    assert!(report
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic == "迁移后的任务标识已被占用"));
    let preserved = value_or_panic(
        database
            .repository()
            .get_agent_task_by_key("legacy-task-key"),
    );
    assert_eq!(
        preserved.as_ref().and_then(|task| task.episode_id),
        Some(legacy_episode)
    );
}

#[test]
fn legacy_episode_migration_conflict_keeps_both_projection_sources() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);
    let repository = database.repository();
    let _legacy_chapter = value_or_panic(repository.insert_chapter(&NewChapter::new(
        legacy_episode,
        "same-stable-id",
        0,
        10_000,
        "ai",
    )));
    let _authoritative_chapter = value_or_panic(repository.insert_chapter(&NewChapter::new(
        authoritative_episode,
        "same-stable-id",
        20_000,
        30_000,
        "ai",
    )));
    drop(repository);

    let report = value_or_panic(
        database.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        )),
    );
    assert_eq!(report.status, EpisodeMigrationStatus::Conflict);
    assert!(report
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic == "章节标识存在冲突"));
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_chapters_by_episode(legacy_episode)
        )
        .len(),
        1
    );
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_chapters_by_episode(authoritative_episode)
        )
        .len(),
        1
    );
}

#[test]
fn legacy_episode_migration_detects_duplicate_watch_feed_key_before_writes() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);

    // This test fixture emulates an older database that allowed duplicate
    // feed keys. The production schema remains globally UNIQUE; the
    // migration must still protect such legacy data before reparenting.
    sqlite_or_panic(database.connection.execute_batch(
        "PRAGMA foreign_keys = OFF;
         ALTER TABLE watch_feed_items RENAME TO watch_feed_items_unique;
         CREATE TABLE watch_feed_items (
             id INTEGER PRIMARY KEY,
             episode_id INTEGER,
             chapter_id INTEGER,
             revision_id INTEGER,
             task_id INTEGER,
             item_type TEXT NOT NULL,
             source TEXT NOT NULL,
             content TEXT NOT NULL,
             spoiler_level TEXT NOT NULL,
             content_version TEXT NOT NULL,
             dedupe_key TEXT NOT NULL,
             published_at_ms INTEGER,
             created_at_ms INTEGER NOT NULL,
             FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE,
             FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE,
             FOREIGN KEY (revision_id) REFERENCES chapter_revisions(id) ON DELETE SET NULL,
             FOREIGN KEY (task_id) REFERENCES agent_tasks(id) ON DELETE SET NULL
         );
         INSERT INTO watch_feed_items
         SELECT id, episode_id, chapter_id, revision_id, task_id, item_type, source,
                content, spoiler_level, content_version, dedupe_key,
                published_at_ms, created_at_ms
         FROM watch_feed_items_unique;
         DROP TABLE watch_feed_items_unique;
         PRAGMA foreign_keys = ON;",
    ));

    let repository = database.repository();
    let mut legacy_feed =
        NewWatchFeedItem::new("chapter", "legacy", "旧来源", "none", "v1", "same-feed-key");
    legacy_feed.episode_id = Some(legacy_episode);
    value_or_panic(repository.insert_watch_feed_item(&legacy_feed));
    let mut authoritative_feed = NewWatchFeedItem::new(
        "chapter",
        "authoritative",
        "新来源",
        "none",
        "v1",
        "same-feed-key",
    );
    authoritative_feed.episode_id = Some(authoritative_episode);
    value_or_panic(repository.insert_watch_feed_item(&authoritative_feed));
    drop(repository);

    let report = value_or_panic(
        database.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        )),
    );
    assert_eq!(report.status, EpisodeMigrationStatus::Conflict);
    assert!(report
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic == "观剧流幂等键存在冲突"));
    let legacy_items = value_or_panic(
        database
            .repository()
            .list_watch_feed_items_by_episode(legacy_episode),
    );
    let authoritative_items = value_or_panic(
        database
            .repository()
            .list_watch_feed_items_by_episode(authoritative_episode),
    );
    assert_eq!(legacy_items.len(), 1);
    assert_eq!(authoritative_items.len(), 1);
}

#[test]
fn legacy_episode_migration_rolls_back_when_outer_transaction_is_interrupted() {
    let mut database = value_or_panic(Database::open_in_memory());
    let (legacy_episode, authoritative_episode) = seed_episode_pair(&database);
    let repository = database.repository();
    let _chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        legacy_episode,
        "chapter-1",
        0,
        10_000,
        "ai",
    )));
    drop(repository);

    let result: DatabaseResult<()> = database.transaction(|repository| {
        let report = repository.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        ))?;
        assert_eq!(report.status, EpisodeMigrationStatus::Merged);
        Err(DatabaseError::invalid_input("模拟事务中断"))
    });
    assert!(result.is_err());
    assert_eq!(
        value_or_panic(
            database
                .repository()
                .list_chapters_by_episode(legacy_episode)
        )
        .len(),
        1
    );
    assert!(value_or_panic(
        database
            .repository()
            .list_chapters_by_episode(authoritative_episode)
    )
    .is_empty());

    let recovered = value_or_panic(
        database.migrate_legacy_episode(&LegacyEpisodeMigration::new(
            legacy_episode,
            authoritative_episode,
        )),
    );
    assert_eq!(recovered.status, EpisodeMigrationStatus::Merged);
}

#[test]
fn startup_recovery_releases_only_interrupted_chapter_tasks() {
    let mut database = value_or_panic(Database::open_in_memory());
    let chapter_input = NewAgentTask::new("recover-chapter", "chapter_segmentation", "1.0");
    let chapter_task = value_or_panic(
        database
            .repository()
            .get_or_create_agent_task(&chapter_input),
    );
    let chapter_claim = value_or_panic(
        database
            .repository()
            .claim_agent_task_by_key(&chapter_input.task_key),
    );
    assert!(chapter_claim.is_some());
    let chapter_attempt = NewAgentAttempt::new(
        chapter_task.id,
        1,
        "chapter_segmentation",
        "running",
        "1.0",
        1,
    );
    let chapter_attempt_id =
        value_or_panic(database.repository().insert_agent_attempt(&chapter_attempt));

    let other_input = NewAgentTask::new("recover-other", "subtitle_translation", "1.0");
    let other_task = value_or_panic(database.repository().get_or_create_agent_task(&other_input));
    let other_claim = value_or_panic(
        database
            .repository()
            .claim_agent_task_by_key(&other_input.task_key),
    );
    assert!(other_claim.is_some());

    assert_eq!(
        value_or_panic(database.recover_interrupted_agent_tasks()),
        1
    );
    let chapter = value_or_panic(database.repository().get_agent_task(chapter_task.id));
    assert_eq!(
        chapter.as_ref().map(|task| task.status.as_str()),
        Some("validation_failure")
    );
    assert_eq!(
        chapter
            .as_ref()
            .and_then(|task| task.validation_report.as_deref()),
        Some("应用关闭时章节任务中断，可重新执行")
    );
    let attempt = value_or_panic(database.repository().get_agent_attempt(chapter_attempt_id));
    assert_eq!(
        attempt.as_ref().map(|attempt| attempt.status.as_str()),
        Some("interrupted")
    );

    let other = value_or_panic(database.repository().get_agent_task(other_task.id));
    assert_eq!(
        other.as_ref().map(|task| task.status.as_str()),
        Some("running")
    );
}

#[test]
fn claim_agent_task_by_key_claims_pending_once_and_rejects_duplicate_claim() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let input = NewAgentTask::new("claim-once", "chapter_segment", "v1");
    let created = value_or_panic(repository.get_or_create_agent_task(&input));

    let claimed = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    let claimed = match claimed {
        Some(task) => task,
        None => panic!("pending task was not claimed"),
    };
    assert_eq!(claimed.id, created.id);
    assert_eq!(claimed.status, "running");
    assert_eq!(claimed.attempt_count, 1);

    assert!(value_or_panic(repository.claim_agent_task_by_key(&input.task_key)).is_none());
    let persisted = value_or_panic(repository.get_agent_task_by_key(&input.task_key));
    let persisted = match persisted {
        Some(task) => task,
        None => panic!("claimed task was not persisted"),
    };
    assert_eq!(persisted.attempt_count, 1);
    assert_eq!(persisted.status, "running");
}

#[test]
fn claim_agent_task_by_key_can_reclaim_validation_failure() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let input = NewAgentTask::new("claim-validation-failure", "chapter_segment", "v1");
    value_or_panic(repository.get_or_create_agent_task(&input));

    let first = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    assert_eq!(first.as_ref().map(|task| task.attempt_count), Some(1));
    assert!(value_or_panic(repository.update_agent_task_status_by_key(
        &input.task_key,
        "validation_failure",
        1,
        1,
        Some("缺少章节证据"),
    )));

    let second = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    let second = match second {
        Some(task) => task,
        None => panic!("validation failure task was not reclaimed"),
    };
    assert_eq!(second.status, "running");
    assert_eq!(second.attempt_count, 2);
    assert_eq!(second.retry_count, 1);
}

#[test]
fn claim_agent_task_by_key_rejects_claim_after_max_attempts() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let mut input = NewAgentTask::new("claim-max-attempts", "chapter_segment", "v1");
    input.max_attempts = 2;
    value_or_panic(repository.get_or_create_agent_task(&input));

    let first = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    assert_eq!(first.as_ref().map(|task| task.attempt_count), Some(1));
    assert!(value_or_panic(repository.update_agent_task_status_by_key(
        &input.task_key,
        "validation_failure",
        1,
        1,
        Some("需要重试"),
    )));

    let second = value_or_panic(repository.claim_agent_task_by_key(&input.task_key));
    assert_eq!(second.as_ref().map(|task| task.attempt_count), Some(2));
    assert!(value_or_panic(repository.update_agent_task_status_by_key(
        &input.task_key,
        "validation_failure",
        2,
        2,
        Some("仍然缺少证据"),
    )));

    assert!(value_or_panic(repository.claim_agent_task_by_key(&input.task_key)).is_none());
    let persisted = value_or_panic(repository.get_agent_task_by_key(&input.task_key));
    let persisted = match persisted {
        Some(task) => task,
        None => panic!("max-attempt task was not persisted"),
    };
    assert_eq!(persisted.attempt_count, persisted.max_attempts);
    assert_eq!(persisted.status, "validation_failure");
}

#[test]
fn reset_agent_task_for_rerun_purges_chapters_and_resets_pending() {
    let mut database = value_or_panic(Database::open_in_memory());
    let series_id = value_or_panic(database.repository().insert_series(&NewSeries::new(
        "series-rerun",
        "Series Rerun",
        "test",
    )));
    let episode_id = value_or_panic(
        database
            .repository()
            .get_or_create_episode(&NewEpisode::new(series_id, "ep-rerun", "test")),
    )
    .id;
    let task_input = NewAgentTask::new("rerun-task", "chapter_segmentation", "v1");
    let task = value_or_panic(database.repository().get_or_create_agent_task(&task_input));
    value_or_panic(
        database
            .repository()
            .update_agent_task_scope(task.id, Some(episode_id), None),
    );

    let _attempt_id = value_or_panic(database.repository().insert_agent_attempt(
        &NewAgentAttempt::new(
            task.id,
            1,
            "chapter_segmentation",
            "running",
            "v1",
            now_ms(),
        ),
    ));
    let chapter_input = NewChapter::new(episode_id, "ch-01", 0, 1000, "agent");
    let chapter = value_or_panic(database.repository().upsert_draft_chapter_for_agent_task(
        task.id,
        episode_id,
        &chapter_input,
    ));
    let revision_input =
        NewChapterRevision::new(chapter.id, 1, "draft", "test content", "agent", "1.0");
    value_or_panic(
        database
            .repository()
            .insert_chapter_revision(&revision_input),
    );

    value_or_panic(database.repository().complete_agent_task(
        task.id,
        "succeeded",
        1,
        0,
        None,
        r#"{"chapters":[]}"#,
    ));
    let completed = value_or_panic(database.repository().get_agent_task(task.id)).unwrap();
    assert_eq!(completed.status, "succeeded");
    assert!(!value_or_panic(
        database
            .repository()
            .list_chapters_by_agent_task(task.id, episode_id)
    )
    .is_empty());

    let reset = value_or_panic(database.reset_agent_task_for_rerun(task.id));
    assert_eq!(reset.status, "pending");
    assert_eq!(reset.attempt_count, 0);
    assert_eq!(reset.retry_count, 0);
    assert!(reset.validation_report.is_none());
    assert!(reset.output_json.is_none());

    let chapters = value_or_panic(
        database
            .repository()
            .list_chapters_by_agent_task(task.id, episode_id),
    );
    assert!(chapters.is_empty());

    let reclaimed = value_or_panic(
        database
            .repository()
            .claim_agent_task_by_key(&task_input.task_key),
    );
    assert!(reclaimed.is_some());
    assert_eq!(reclaimed.unwrap().attempt_count, 1);
}

#[test]
fn agent_task_max_attempts_allows_boundary_and_rejects_overflow() {
    let database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let mut input = NewAgentTask::new("task-with-limit", "chapter_segment", "v1");
    input.max_attempts = 2;
    let task_id = value_or_panic(repository.insert_agent_task(&input));

    let attempt_two = NewAgentAttempt::new(task_id, 2, "validation_retry", "running", "v1", 200);
    assert!(value_or_panic(repository.insert_agent_attempt(&attempt_two)) > 0);
    assert!(value_or_panic(repository.update_agent_task_status(
        task_id,
        "validation_failure",
        2,
        1,
        Some("仍缺少标题"),
    )));
    assert!(!value_or_panic(
        repository.is_agent_task_active(&input.task_key)
    ));

    let overflow = repository.update_agent_task_status(task_id, "running", 3, 2, None);
    let error = match overflow {
        Ok(_) => panic!("attempt limit was not enforced"),
        Err(error) => error,
    };
    assert_eq!(error.code, DatabaseErrorCode::InvalidInput);
    assert_eq!(error.message, "任务已达到最大尝试次数，无法继续执行");
    assert!(error.details.is_none());

    let overflow_attempt =
        NewAgentAttempt::new(task_id, 3, "validation_retry", "running", "v1", 300);
    let error = match repository.insert_agent_attempt(&overflow_attempt) {
        Ok(_) => panic!("attempt insert limit was not enforced"),
        Err(error) => error,
    };
    assert_eq!(error.code, DatabaseErrorCode::InvalidInput);
    assert_eq!(error.message, "任务已达到最大尝试次数，无法继续执行");

    let task = value_or_panic(repository.get_agent_task_by_key(&input.task_key));
    let task = match task {
        Some(task) => task,
        None => panic!("task disappeared after rejected update"),
    };
    assert_eq!(task.attempt_count, 2);
    assert_eq!(task.status, "validation_failure");
}

#[test]
fn failed_chapter_task_transaction_rolls_back_all_related_writes() {
    let mut database = value_or_panic(Database::open_in_memory());
    let repository = database.repository();
    let series_id = value_or_panic(repository.insert_series(&NewSeries::new(
        "rollback-series",
        "回滚剧集",
        "local",
    )));
    let episode_id = value_or_panic(repository.insert_episode(&NewEpisode::new(
        series_id,
        "rollback-episode",
        "local",
    )));
    let chapter_id = value_or_panic(repository.insert_chapter(&NewChapter::new(
        episode_id,
        "rollback-chapter",
        0,
        1_000,
        "ai",
    )));
    let task_id = value_or_panic(repository.insert_agent_task(&NewAgentTask::new(
        "rollback-task",
        "chapter_segment",
        "v1",
    )));

    let result: DatabaseResult<()> = database.transaction(|repository| {
        let revision_id = repository.insert_chapter_revision(&NewChapterRevision::new(
            chapter_id,
            1,
            "generated",
            "章节主线",
            "ai",
            "v1",
        ))?;
        let mut feed_item =
            NewWatchFeedItem::new("recap", "ai", "前情提要", "none", "v1", "rollback-feed");
        feed_item.episode_id = Some(episode_id);
        feed_item.chapter_id = Some(chapter_id);
        feed_item.revision_id = Some(revision_id);
        feed_item.task_id = Some(task_id);
        let _ = repository.insert_watch_feed_item(&feed_item)?;
        repository.update_agent_task_status(task_id, "succeeded", 1, 0, None)?;
        Err(DatabaseError::invalid_input("故意失败"))
    });
    assert!(result.is_err());

    let repository = database.repository();
    let task = value_or_panic(repository.get_agent_task(task_id));
    let task = match task {
        Some(task) => task,
        None => panic!("task was unexpectedly removed"),
    };
    assert_eq!(task.status, "pending");
    assert_eq!(task.attempt_count, 0);
    assert!(value_or_panic(repository.get_chapter_revision(1)).is_none());
    assert!(value_or_panic(repository.get_watch_feed_item(1)).is_none());
}

#[test]
fn failed_transaction_rolls_back_all_repository_writes() {
    let mut database = value_or_panic(Database::open_in_memory());
    let result: DatabaseResult<()> = database.transaction(|repository| {
        let _ = repository.insert_series(&NewSeries::new("rolled-back", "回滚", "local"))?;
        Err(DatabaseError::invalid_input("故意失败"))
    });
    assert!(result.is_err());

    let series = value_or_panic(database.repository().get_series(1));
    assert!(series.is_none());
}

#[test]
fn chat_snapshot_upsert_replaces_and_isolates_by_composite_key() {
    let database = value_or_panic(Database::open_in_memory());

    let first = value_or_panic(database.snapshot_upsert(
        "codex",
        "session-a",
        Some("D:/work/show"),
        "草稿一",
        r#"[{"role":"user","text":"你好"}]"#,
    ));
    assert_eq!(first.profile_id, "codex");
    assert_eq!(first.session_id, "session-a");
    assert_eq!(first.cwd.as_deref(), Some("D:/work/show"));
    assert_eq!(first.draft, "草稿一");

    let second = value_or_panic(database.snapshot_upsert(
        "codex",
        "session-a",
        None,
        "草稿二",
        r#"[{"role":"user","text":"继续"}]"#,
    ));
    assert_eq!(second.draft, "草稿二");
    assert_eq!(second.turns_json, r#"[{"role":"user","text":"继续"}]"#);
    assert_eq!(second.cwd, None);

    let other_session = value_or_panic(database.snapshot_upsert(
        "codex",
        "session-b",
        Some("D:/work/other"),
        "另一会话草稿",
        r#"[]"#,
    ));
    assert_eq!(other_session.session_id, "session-b");

    let other_profile = value_or_panic(database.snapshot_upsert(
        "claude",
        "session-a",
        None,
        "其他配置草稿",
        r#"[]"#,
    ));
    assert_eq!(other_profile.profile_id, "claude");

    let loaded = value_or_panic(database.snapshot_get("codex", "session-a"));
    let loaded = match loaded {
        Some(snapshot) => snapshot,
        None => panic!("snapshot was not persisted"),
    };
    assert_eq!(loaded.draft, "草稿二");

    assert!(value_or_panic(
        database.snapshot_delete("codex", "session-a")
    ));
    assert!(
        value_or_panic(database.snapshot_get("codex", "session-a")).is_none(),
        "deleted snapshot must disappear"
    );
    assert!(!value_or_panic(
        database.snapshot_delete("codex", "session-a")
    ));
    // Composite-key isolation: deleting one pair keeps the others.
    assert!(
        value_or_panic(database.snapshot_get("codex", "session-b")).is_some(),
        "other session must survive"
    );
    assert!(
        value_or_panic(database.snapshot_get("claude", "session-a")).is_some(),
        "other profile must survive"
    );
}

#[test]
fn chat_snapshot_keeps_sent_turns_after_composer_is_cleared() {
    let database = value_or_panic(Database::open_in_memory());
    let turns = r#"[{"role":"user","text":"继续"}]"#;
    value_or_panic(database.snapshot_upsert("codex", "sent", None, "", turns));
    let saved = value_or_panic(database.snapshot_get("codex", "sent"));
    assert_eq!(
        saved.map(|snapshot| snapshot.turns_json).as_deref(),
        Some(turns)
    );
}

#[test]
fn chat_snapshot_rejects_empty_draft_and_malformed_turns() {
    let database = value_or_panic(Database::open_in_memory());

    let empty_draft = database.snapshot_upsert("codex", "s1", None, "   ", r#"[]"#);
    assert_eq!(
        empty_draft.err().map(|error| error.message).as_deref(),
        Some("聊天草稿不能为空")
    );

    let dirty_json = database.snapshot_upsert("codex", "s1", None, "草稿", "{不是json");
    assert_eq!(
        dirty_json.err().map(|error| error.message).as_deref(),
        Some("聊天记录格式无效，无法保存")
    );

    let non_array = database.snapshot_upsert("codex", "s1", None, "草稿", r#"{"a":1}"#);
    assert_eq!(
        non_array.err().map(|error| error.message).as_deref(),
        Some("聊天记录格式无效，无法保存")
    );

    let empty_turns = database.snapshot_upsert("codex", "s1", None, "草稿", "  ");
    assert_eq!(
        empty_turns.err().map(|error| error.message).as_deref(),
        Some("聊天记录不能为空")
    );

    let empty_profile = database.snapshot_upsert("", "s1", None, "草稿", r#"[]"#);
    assert_eq!(
        empty_profile.err().map(|error| error.message).as_deref(),
        Some("Agent 配置标识不能为空")
    );

    assert!(
        value_or_panic(database.snapshot_get("codex", "s1")).is_none(),
        "rejected payloads must not leave rows behind"
    );
}

#[test]
fn chat_session_hint_keeps_single_row_per_profile() {
    let database = value_or_panic(Database::open_in_memory());

    let first =
        value_or_panic(database.hint_upsert("codex", "session-1", "D:/work/a", Some("v1.1-abc")));
    assert_eq!(first.session_id, "session-1");
    assert_eq!(first.prompt_revision.as_deref(), Some("v1.1-abc"));

    let second = value_or_panic(database.hint_upsert("codex", "session-2", "D:/work/b", None));
    assert_eq!(second.profile_id, "codex");
    assert_eq!(second.session_id, "session-2");
    assert_eq!(second.cwd, "D:/work/b");
    assert_eq!(second.prompt_revision, None);

    let loaded = value_or_panic(database.hint_get("codex"));
    let loaded = match loaded {
        Some(hint) => hint,
        None => panic!("hint was not persisted"),
    };
    assert_eq!(loaded.session_id, "session-2");
    assert_eq!(loaded.prompt_revision, None);

    // Other profiles are independent rows.
    let _ = value_or_panic(database.hint_upsert("claude", "session-9", "", Some("v1.1-xyz")));
    assert_eq!(
        value_or_panic(database.hint_get("codex")).map(|hint| hint.session_id),
        Some("session-2".to_string())
    );
    assert_eq!(
        value_or_panic(database.hint_get("claude")).and_then(|hint| hint.prompt_revision),
        Some("v1.1-xyz".to_string())
    );

    assert!(value_or_panic(database.hint_delete("codex")));
    assert!(value_or_panic(database.hint_get("codex")).is_none());
    assert!(!value_or_panic(database.hint_delete("codex")));
    assert!(
        value_or_panic(database.hint_get("claude")).is_some(),
        "other profile hint must survive"
    );

    let empty_session = database.hint_upsert("codex", "  ", "", None);
    assert_eq!(
        empty_session.err().map(|error| error.message).as_deref(),
        Some("Agent 会话标识不能为空")
    );
}

#[test]
fn v4_session_hints_survive_prompt_revision_migration_with_none() {
    let connection = sqlite_or_panic(Connection::open_in_memory());
    sqlite_or_panic(connection.execute_batch(MIGRATION_1_SQL));
    sqlite_or_panic(
        connection.execute_batch("ALTER TABLE agent_tasks ADD COLUMN output_json TEXT;"),
    );
    sqlite_or_panic(connection.execute_batch(MIGRATION_3_SQL));
    sqlite_or_panic(connection.execute_batch(MIGRATION_4_SQL));
    sqlite_or_panic(connection.execute_batch(
        "CREATE TABLE schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at_ms INTEGER NOT NULL
        );
        INSERT INTO schema_migrations(version, applied_at_ms) VALUES (1, 1), (2, 1), (3, 1), (4, 1);",
    ));
    sqlite_or_panic(connection.execute(
        "INSERT INTO acp_session_hints(profile_id, session_id, cwd, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4)",
        params!["codex", "legacy-session", "D:/work", 100_i64],
    ));

    let mut database = Database { connection };
    value_or_panic(database.migrate());
    assert_eq!(
        value_or_panic(database.schema_version()),
        CURRENT_SCHEMA_VERSION
    );

    let hint = value_or_panic(database.hint_get("codex")).expect("legacy hint should survive");
    assert_eq!(hint.session_id, "legacy-session");
    assert_eq!(hint.cwd, "D:/work");
    assert_eq!(hint.prompt_revision, None);
}

#[test]
fn list_known_chat_sessions_merges_snapshots_and_hints_without_empty_ids() {
    let database = value_or_panic(Database::open_in_memory());
    value_or_panic(database.snapshot_upsert("codex", "", Some("D:/a"), "draft", "[]"));
    value_or_panic(database.snapshot_upsert("codex", "ses-snap", Some("D:/a"), "draft", "[]"));
    value_or_panic(database.snapshot_upsert("codex", "ses-both", Some("D:/a"), "draft", "[]"));
    value_or_panic(database.hint_upsert("codex", "ses-both", "D:/a-ws", Some("rev-1")));
    value_or_panic(database.hint_upsert("antigravity-cli", "ses-hint", "D:/b-ws", Some("rev-2")));

    let known = value_or_panic(database.list_known_chat_sessions());
    assert_eq!(known.len(), 3);
    let both = known
        .iter()
        .find(|row| row.session_id == "ses-both")
        .expect("merged row");
    assert_eq!(both.cwd, "D:/a-ws");
    assert_eq!(both.prompt_revision.as_deref(), Some("rev-1"));
    assert!(known.iter().any(|row| row.session_id == "ses-snap"));
    assert!(known.iter().any(|row| row.session_id == "ses-hint"));
}
