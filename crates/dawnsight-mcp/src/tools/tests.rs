use super::*;
use crate::snapshot::{AgentCapabilities, ChapterTaskContext, CONTEXT_FILE_ENV};
use dawnsight_library::Database;
use dawnsight_media::frame_capture::{DEFAULT_FRAME_BUDGET, DEFAULT_SCENE_THRESHOLD};
use dawnsight_subtitle::model::{Cue, Transcript};
use serde_json::json;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

static CONTEXT_ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[test]
fn display_guides_work_without_media_and_only_return_the_selected_guide() {
    use dawnsight_core::prompt_contract::CHAPTER_RECAP_SKELETON;
    use dawnsight_core::tool_contract::{DISPLAY_GUIDE_KINDS, TOOL_DISPLAY_GUIDE};

    let empty = DawnsightMcpSnapshot::empty();
    for &kind in DISPLAY_GUIDE_KINDS {
        let result = handle_tool_call_with_context(
            &empty,
            None,
            TOOL_DISPLAY_GUIDE,
            &json!({ "kind": kind }),
        )
        .unwrap();
        assert_eq!(result["isError"], false);
        let payload: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(payload["kind"], kind);
        let guide = payload["instructions"].as_str().unwrap();
        match kind {
            "cards" => assert_eq!(guide, include_str!("../display_cards.md").trim()),
            "replay" => assert_eq!(guide, include_str!("../display_replay.md").trim()),
            "chapter_recap" => {
                assert!(guide.contains("用户明确要求") && guide.contains("本集证据"))
            }
            _ => panic!("unverified display guide"),
        }
        assert_eq!(
            guide.contains(CHAPTER_RECAP_SKELETON),
            kind == "chapter_recap"
        );
    }
}

#[test]
fn display_guide_rejects_unknown_fields_and_values_without_echoing_them() {
    for args in [
        Value::Null,
        json!(["cards"]),
        json!({}),
        json!({ "kind": 1 }),
        json!({ "kind": "" }),
        json!({ "kind": "cards " }),
        json!({ "kind": "private" }),
        json!({ "kind": "replay", "path": "private" }),
        json!({ "kind": "cards", "positionMs": 120 }),
    ] {
        assert_eq!(
            display_guide(&args),
            Err("请选择有效的展示说明类型".to_owned())
        );
    }
}

#[test]
fn tool_result_encoding_failure_hides_serializer_details() {
    let invalid_keys = std::collections::BTreeMap::from([((1, 2), "private")]);
    assert_eq!(
        text_result(&invalid_keys).unwrap_err(),
        "无法生成查询结果，请重试"
    );
}

fn context_env_lock() -> std::sync::MutexGuard<'static, ()> {
    CONTEXT_ENV_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn seek_snapshot() -> DawnsightMcpSnapshot {
    DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: r"D:\videos\demo.mp4".into(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 10_000,
            duration_ms: Some(60_000),
            sent_at_ms: 0,
            subtitle_choice_id: None,
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        ..DawnsightMcpSnapshot::empty()
    }
}

#[test]
fn chat_preset_caps_reading_without_broadening_clips_or_writes() {
    use crate::ChatSpoilerPreset::*;
    let mut a = seek_snapshot().anchor.unwrap();
    for (preset, extra) in [
        (NoPreview, 0),
        (Strict, 30_000),
        (Standard, 240_000),
        (Relaxed, 600_000),
        (Episode, u64::MAX),
        (Series, u64::MAX),
    ] {
        a.duration_ms = None;
        a.apply_chat_spoiler_preset(preset);
        assert_eq!(a.preview_through_ms(), 10_000u64.saturating_add(extra));
        assert_eq!(a.clip_through_ms(), 10_000);
        assert_eq!(a.story_write_cutoff_ms(), 10_000 + extra.min(240_000));
        a.duration_ms = Some(24_000);
        assert_eq!(a.preview_through_ms(), 10_000 + extra.min(14_000));
        let roundtrip: PromptAnchor =
            serde_json::from_value(serde_json::to_value(&a).unwrap()).unwrap();
        assert_eq!(roundtrip.preview_through_ms(), a.preview_through_ms());
    }
    a.position_ms = u64::MAX - 1;
    a.duration_ms = Some(0);
    a.apply_chat_spoiler_preset(Strict);
    assert_eq!(a.preview_through_ms(), u64::MAX);
    assert!(a.max_spoiler_scope.is_none());
}

struct RestoreContext(Option<std::ffi::OsString>);
impl Drop for RestoreContext {
    fn drop(&mut self) {
        if let Some(value) = &self.0 {
            std::env::set_var(CONTEXT_FILE_ENV, value);
        } else {
            std::env::remove_var(CONTEXT_FILE_ENV);
        }
    }
}

#[test]
fn selected_track_is_shared_until_context_or_source_changes() {
    let _guard = context_env_lock();
    let _restore = RestoreContext(std::env::var_os(CONTEXT_FILE_ENV));
    let root = std::env::temp_dir().join(format!(
        "dawnsight-track-{}-{}",
        std::process::id(),
        now_ms()
    ));
    fs::create_dir(&root).unwrap();
    let media = root.join("show.mkv");
    let sidecar = root.join("show.srt");
    let context = root.join("context.json");
    let selected = format!("sidecar:{}", sidecar.display());
    let mut snapshot = seek_snapshot();
    let anchor = snapshot.anchor.as_mut().unwrap();
    anchor.media_path = media.to_string_lossy().into_owned();
    anchor.subtitle_choice_id = Some(selected.clone());
    fs::write(&media, b"fixture").unwrap();
    fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:01,000\nFirst\n").unwrap();
    fs::write(&context, serde_json::to_vec(&snapshot).unwrap()).unwrap();
    std::env::set_var(CONTEXT_FILE_ENV, &context);
    let history = transcript::TranscriptHistory::default();
    history.observer()(Some(&snapshot));
    let load = || {
        let request = history.request();
        request.track(&snapshot, &selected).unwrap().unwrap();
        request
    };
    let held = load();
    let second = load();
    assert!(std::ptr::eq(
        held.track(&snapshot, &selected).unwrap().unwrap(),
        second.track(&snapshot, &selected).unwrap().unwrap(),
    ));
    assert!(second.track(&snapshot, "embedded:2").is_none());
    second.verify(&snapshot).unwrap();
    fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:01,000\nUpdated\n").unwrap();
    let current = load();
    assert!(held.verify(&snapshot).is_err());
    assert_eq!(
        current.track(&snapshot, &selected).unwrap().unwrap().cues[0].text,
        "Updated"
    );
    current.verify(&snapshot).unwrap();
    let revoked = load();
    history.observer()(None);
    assert!(revoked.verify(&snapshot).is_err());
    history.observer()(Some(&snapshot));
    let replaced = load();
    fs::write(&media, b"new fixture").unwrap();
    assert!(replaced.verify(&snapshot).is_err());
    let deleted = load();
    fs::remove_file(&sidecar).unwrap();
    assert!(deleted.verify(&snapshot).is_err());
    assert!(history.request().track(&snapshot, &selected).is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn only_verified_tracks_follow_new_chat_turns_and_late_readers_cannot_replace_them() {
    let _guard = context_env_lock();
    let _restore = RestoreContext(std::env::var_os(CONTEXT_FILE_ENV));
    let root = tempfile::tempdir().unwrap();
    let media = root.path().join("show.mkv");
    let sidecar = root.path().join("show.srt");
    let context = root.path().join("context.json");
    fs::write(&media, b"fixture").unwrap();
    fs::write(&sidecar, "1\n00:00:00,000 --> 00:00:01,000\nFirst\n").unwrap();
    std::env::set_var(CONTEXT_FILE_ENV, &context);
    let selected = format!("sidecar:{}", sidecar.display());
    let history = transcript::TranscriptHistory::default();
    let publish = |turn: u32| {
        let mut snapshot = seek_snapshot();
        let anchor = snapshot.anchor.as_mut().unwrap();
        anchor.media_path = media.to_string_lossy().into_owned();
        anchor.subtitle_choice_id = Some(selected.clone());
        anchor.position_ms += u64::from(turn) * 1000;
        anchor.sent_at_ms = turn.into();
        snapshot.session = Some(SessionPolicy {
            turn,
            media_path: Some(anchor.media_path.clone()),
            library_warmed_turn: 1,
            library_warm_every: 5,
        });
        fs::write(&context, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        history.observer()(Some(&snapshot));
        snapshot
    };
    let load = |snapshot: &DawnsightMcpSnapshot| {
        let request = history.request();
        // Keep the request alive while comparing the underlying allocations.
        let address =
            std::ptr::from_ref(request.track(snapshot, &selected).unwrap().unwrap()).addr();
        (request, address)
    };
    let first = publish(1);
    let (unverified, original) = load(&first);
    let cancelled = load(&first).0;
    assert!(cancelled.finish(&first, || true).is_err());
    let second = publish(2);
    let (late, verified) = load(&second);
    assert_ne!(original, verified);
    assert!(unverified.verify(&first).is_err());
    load(&second).0.verify(&second).unwrap();

    let slow_observer = history.observer();
    let third = publish(3);
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    start.wait();
                    let (request, address) = load(&third);
                    request.verify(&third).unwrap();
                    address
                })
            })
            .collect();
        for worker in workers {
            assert_eq!(worker.join().unwrap(), verified);
        }
    });
    assert!(slow_observer(Some(&second)).is_none());
    let delayed = history.request();
    assert!(delayed.track(&second, &selected).unwrap().is_err());
    assert!(late.verify(&second).is_err());
    let (current, address) = load(&third);
    assert_eq!(address, verified);
    let restarted = publish(1);
    let (new, fresh) = load(&restarted);
    assert_ne!(fresh, address);
    assert!(current.verify(&third).is_err());
    load(&restarted).0.verify(&restarted).unwrap();
    history.observer()(None);
    let next = publish(2);
    assert_ne!(load(&next).1, fresh);
    assert!(new.verify(&restarted).is_err());
}

#[test]
fn seek_tool_refuses_without_anchor() {
    let snapshot = DawnsightMcpSnapshot::empty();
    let err = seek_playback(
        &snapshot,
        &json!({ "positionMs": 1_000 }),
        &Cancellation::new(crate::executor::JobKind::Write),
    )
    .expect_err("no anchor must refuse");
    assert!(err.contains("没有打开的视频"));
}

#[test]
fn entity_timeline_aggregates_hits_and_skips_failed_transcripts() {
    let episodes = vec![
        EpisodeScanInput {
            season: 1,
            episode: 1,
            media_file_name: "S01E01.mkv".into(),
            transcript: Err("无字幕".into()),
            notes: Vec::new(),
        },
        EpisodeScanInput {
            notes: vec![(30_000, "焕金与崔雄的关系线：重逢后的和解".into())],
            ..seek_scan_helper(
                1,
                2,
                &[("焕金说了一句台词", 1_000), ("焕金与崔雄再次相见", 5_000)],
            )
        },
    ];
    let (aggregated, skipped) =
        aggregate_entity_timeline(&["焕金".to_string(), "不存在角色".to_string()], &episodes);
    assert_eq!(aggregated[0].name, "焕金");
    assert_eq!(aggregated[0].hits.len(), 1);
    assert_eq!(aggregated[0].hits[0].season, 1);
    assert_eq!(aggregated[0].hits[0].episode, 2);
    assert_eq!(aggregated[0].hits[0].first_seen_ms, 1_000);
    assert_eq!(aggregated[0].hits[0].occurrences, 2);
    // 用户确认批注与台词命中独立：正文提到名字即回带。
    assert_eq!(aggregated[0].annotations.len(), 1);
    assert_eq!(aggregated[0].annotations[0].episode, 2);
    assert_eq!(aggregated[0].annotations[0].position_ms, 30_000);
    assert!(aggregated[0].annotations[0].body.contains("崔雄"));
    // 无命中的名字也原样返回（0 命中即「没有出现」，不编造）。
    assert!(aggregated[1].hits.is_empty());
    assert!(aggregated[1].annotations.is_empty());
    assert_eq!(skipped, vec![(1, 1, "无字幕".to_string())]);
}

fn seek_scan_helper(season: u32, episode: u32, cues: &[(&str, u64)]) -> EpisodeScanInput {
    let transcript = Transcript {
        source_path: format!("S{:02}E{:02}.mkv", season, episode),
        choice_id: "embedded:0".into(),
        stream_index: None,
        language: None,
        codec_name: None,
        cues: cues
            .iter()
            .map(|(text, start)| Cue {
                index: 0,
                start_ms: *start,
                end_ms: *start + 1,
                text: (*text).into(),
            })
            .collect(),
    };
    EpisodeScanInput {
        season,
        episode,
        media_file_name: format!("S{:02}E{:02}.mkv", season, episode),
        transcript: Ok(transcript),
        notes: Vec::new(),
    }
}

#[test]
fn entity_timeline_requires_names() {
    let snapshot = seek_snapshot();
    let err = entity_timeline(&snapshot, None, &json!({})).expect_err("names required");
    assert!(err.contains("names"));
}

#[test]
fn entity_timeline_enforces_spoiler_scope_and_uses_fts5_index_across_sidecars() {
    let _context_guard = context_env_lock();
    let suffix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let root = std::env::temp_dir().join(format!("dawnsight-fts-timeline-{suffix}"));
    let dawnsight_dir = root.join(".dawnsight");
    std::fs::create_dir_all(&dawnsight_dir).expect("mkdir");
    let ep1 = root.join("Demo.S01E01.mkv");
    let ep2 = root.join("Demo.S01E02.mkv");
    std::fs::write(&ep1, b"ep1").expect("ep1");
    std::fs::write(&ep2, b"ep2").expect("ep2");
    std::fs::write(
        root.join("Demo.S01E01.zh.srt"),
        "1\n00:00:05,000 --> 00:00:07,000\n吴贞喜第一次出现\n\n2\n00:02:00,000 --> 00:02:02,000\n吴贞喜在两分钟后继续对话\n\n3\n00:08:00,000 --> 00:08:02,000\n吴贞喜在第一集末尾揭晓秘密\n",
    )
    .expect("ep1 srt");
    std::fs::write(
        root.join("Demo.S01E02.zh.srt"),
        "1\n00:00:10,000 --> 00:00:12,000\n吴贞喜在第二集再次现身\n",
    )
    .expect("ep2 srt");
    let index = serde_json::json!({
        "schemaVersion": 1,
        "root": root.to_string_lossy(),
        "updatedAtMs": 1,
        "files": [
            {
                "relativePath": "Demo.S01E01.mkv",
                "fileName": "Demo.S01E01.mkv",
                "sizeBytes": 3,
                "modifiedAtMs": 1,
                "groupKey": "Demo",
                "season": 1,
                "episode": 1
            },
            {
                "relativePath": "Demo.S01E02.mkv",
                "fileName": "Demo.S01E02.mkv",
                "sizeBytes": 3,
                "modifiedAtMs": 1,
                "groupKey": "Demo",
                "season": 1,
                "episode": 2
            }
        ],
        "groups": [
            {
                "key": "Demo",
                "displayName": "Demo",
                "kind": "series",
                "files": ["Demo.S01E01.mkv", "Demo.S01E02.mkv"],
                "resolution": { "state": "pending" }
            }
        ]
    });
    std::fs::write(dawnsight_dir.join("index.json"), index.to_string()).expect("index");

    let db_path = root.join("dawnsight.sqlite3");
    let previous_db = std::env::var(crate::DATABASE_PATH_ENV).ok();
    std::env::set_var(crate::DATABASE_PATH_ENV, &db_path);

    let mut snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: ep1.to_string_lossy().into_owned(),
            media_title: Some("Demo S01E01".into()),
            library_root: Some(root.to_string_lossy().into_owned()),
            group_key: Some("Demo".into()),
            season: Some(1),
            episode: Some(1),
            position_ms: 20_000,
            duration_ms: Some(600_000),
            sent_at_ms: 1,
            subtitle_choice_id: Some(format!(
                "sidecar:{}",
                root.join("Demo.S01E01.zh.srt").to_string_lossy()
            )),
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        ..DawnsightMcpSnapshot::empty()
    };

    // Default scope (up_to_anchor with +4 min within-episode grace):
    // S01E01 <= 4m20s (2 occurrences: 00:05 + 02:00) included, 08:00 & S01E02 excluded!
    let anchor_res = entity_timeline(&snapshot, None, &json!({ "names": ["吴贞喜"] }))
        .expect("default anchor timeline");
    let anchor_payload: Value =
        serde_json::from_str(anchor_res["content"][0]["text"].as_str().expect("text"))
            .expect("json");
    assert_eq!(anchor_payload["indexed"], json!(true));
    assert_eq!(anchor_payload["spoilerScope"], json!("up_to_anchor"));
    assert_eq!(anchor_payload["scopeClamped"], json!(false));
    assert_eq!(anchor_payload["entities"][0]["episodeCount"], json!(1));
    assert_eq!(
        anchor_payload["entities"][0]["episodes"][0]["occurrences"],
        json!(2)
    );

    // Model requesting full_series WITHOUT host max_spoiler_scope authorization is clamped!
    let clamped_res = entity_timeline(
        &snapshot,
        None,
        &json!({ "names": ["吴贞喜"], "scope": "full_series" }),
    )
    .expect("clamped full_series timeline");
    let clamped_payload: Value =
        serde_json::from_str(clamped_res["content"][0]["text"].as_str().expect("text"))
            .expect("json");
    assert_eq!(clamped_payload["spoilerScope"], json!("up_to_anchor"));
    assert_eq!(clamped_payload["maxAllowedScope"], json!("up_to_anchor"));
    assert_eq!(clamped_payload["scopeClamped"], json!(true));
    assert_eq!(clamped_payload["entities"][0]["episodeCount"], json!(1));

    // The same FTS index must honor a change of read ceiling in both directions.
    for (preset, count) in [
        (crate::ChatSpoilerPreset::Relaxed, 3),
        (crate::ChatSpoilerPreset::Strict, 1),
    ] {
        snapshot
            .anchor
            .as_mut()
            .unwrap()
            .apply_chat_spoiler_preset(preset);
        let response = entity_timeline(
            &snapshot,
            None,
            &json!({"names":["吴贞喜"],"scope":"full_series"}),
        )
        .unwrap();
        let data: Value =
            serde_json::from_str(response["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(data["scopeClamped"], true);
        assert_eq!(data["entities"][0]["episodeCount"], 1);
        assert_eq!(data["entities"][0]["episodes"][0]["occurrences"], count);
    }

    // Once host explicitly authorizes full_series on the frozen snapshot, full_series spans both episodes.
    snapshot
        .anchor
        .as_mut()
        .unwrap()
        .apply_chat_spoiler_preset(crate::ChatSpoilerPreset::Series);
    let full_res = entity_timeline(
        &snapshot,
        None,
        &json!({ "names": ["吴贞喜"], "scope": "full_series" }),
    )
    .expect("full series timeline");
    let full_payload: Value =
        serde_json::from_str(full_res["content"][0]["text"].as_str().expect("text")).expect("json");
    assert_eq!(full_payload["indexed"], json!(true));
    assert_eq!(full_payload["spoilerScope"], json!("full_series"));
    assert_eq!(full_payload["scopeClamped"], json!(false));
    assert_eq!(full_payload["entities"][0]["episodeCount"], json!(2));
    assert_eq!(
        full_payload["entities"][0]["episodes"][0]["occurrences"],
        json!(3)
    );
    assert_eq!(
        full_payload["entities"][0]["episodes"][1]["episode"],
        json!(2)
    );
    assert_eq!(
        full_payload["entities"][0]["episodes"][1]["occurrences"],
        json!(1)
    );

    // Invalid scope is rejected cleanly
    let bad = entity_timeline(
        &snapshot,
        None,
        &json!({ "names": ["吴贞喜"], "scope": "invalid" }),
    )
    .expect_err("invalid scope");
    assert!(bad.contains("scope"));

    if let Some(prev) = previous_db {
        std::env::set_var(crate::DATABASE_PATH_ENV, prev);
    } else {
        std::env::remove_var(crate::DATABASE_PATH_ENV);
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn seek_tool_requires_position() {
    let err = seek_playback(
        &seek_snapshot(),
        &json!({}),
        &Cancellation::new(crate::executor::JobKind::Write),
    )
    .expect_err("missing positionMs must refuse");
    assert!(err.contains("positionMs"));
}

/// Full round trip: tool writes the control file, a fake host watcher
/// confirms with the same nonce, and the tool reports the landed position.
/// Env var is restored afterwards (same convention as the capture chain).
#[test]
fn seek_tool_round_trips_through_control_file() {
    let _context_guard = context_env_lock();
    let dir = std::env::temp_dir().join(format!("dawnsight-seek-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("seek temp dir");
    let previous = std::env::var(CONTEXT_FILE_ENV).ok();
    std::env::set_var(
        CONTEXT_FILE_ENV,
        dir.join(".dawnsight").join("agent-context.json"),
    );

    let seek_dir = dir.clone();
    let fake_host = std::thread::spawn(move || {
        let control = seek_dir.join(".dawnsight").join("mcp-control.json");
        let mut seen = String::new();
        for _ in 0..40 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            if let Ok(text) = std::fs::read_to_string(&control) {
                if text != seen {
                    seen = text;
                    break;
                }
            }
        }
        assert!(!seen.is_empty(), "control file never appeared");
        let value: Value = serde_json::from_str(&seen).expect("control json");
        let nonce = value.get("nonce").and_then(Value::as_str).expect("nonce");
        assert_eq!(
            value.get("positionMs").and_then(Value::as_u64),
            Some(42_000)
        );
        std::fs::write(
            seek_dir.join(".dawnsight").join("mcp-control-result.json"),
            serde_json::to_string(&json!({
                "nonce": nonce,
                "status": "ok",
                "landedPositionMs": 42_000,
            }))
            .expect("result json"),
        )
        .expect("write result");
    });

    let result = seek_playback(
        &seek_snapshot(),
        &json!({ "positionMs": 42_000 }),
        &Cancellation::new(crate::executor::JobKind::Write),
    )
    .expect("seek round trip");
    let _ = fake_host.join();
    let text = result
        .pointer("/content/0/text")
        .and_then(Value::as_str)
        .expect("text payload");
    assert!(text.contains("42000"), "landed position reported: {text}");

    match previous {
        Some(value) => std::env::set_var(CONTEXT_FILE_ENV, value),
        None => std::env::remove_var(CONTEXT_FILE_ENV),
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn capture_tool_refuses_without_vision() {
    let snapshot = DawnsightMcpSnapshot {
        capabilities: Some(AgentCapabilities {
            vision_capable: false,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: true,
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    let err = capture_frame_tool(&snapshot, &json!({}), &Arc::new(AtomicBool::new(false)))
        .expect_err("vision gate");
    assert!(err.contains("识图"));
}

/// P7-S1 chain shape: text(anchor) + image/text(frame label) pairs.
/// Needs ffmpeg; SKIP otherwise (same convention as the codec matrix).
#[test]
fn capture_tool_returns_labeled_image_blocks() {
    let _context_guard = context_env_lock();
    let dir = std::env::temp_dir().join(format!("dawnsight-capture-chain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("chain temp dir");
    let media = dir.join("chain-20s.mp4");
    if !create_synthetic_video(&media, 20) {
        eprintln!("SKIP capture chain: ffmpeg not vendored on this machine");
        return;
    }

    // snapshot_cwd() follows DAWNSIGHT_MCP_CONTEXT_FILE; restore afterwards.
    let previous = std::env::var(CONTEXT_FILE_ENV).ok();
    std::env::set_var(
        CONTEXT_FILE_ENV,
        dir.join(".dawnsight").join("agent-context.json"),
    );
    let snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: media.to_string_lossy().into_owned(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 10_000,
            duration_ms: None,
            sent_at_ms: 7,
            subtitle_choice_id: None,
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        capabilities: Some(AgentCapabilities {
            vision_capable: true,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: true,
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    let result = capture_frame_tool(
        &snapshot,
        &json!({ "beforeSec": 2, "afterSec": 2 }),
        &Arc::new(AtomicBool::new(false)),
    );
    match previous {
        Some(value) => std::env::set_var(CONTEXT_FILE_ENV, value),
        None => std::env::remove_var(CONTEXT_FILE_ENV),
    }
    let value = result.expect("capture chain");
    let content = value
        .get("content")
        .and_then(Value::as_array)
        .expect("content blocks");
    // text(anchor) + 5 × (image + label).
    assert_eq!(content.len(), 1 + 5 * 2, "blocks: {content:?}");
    assert!(content[0]
        .get("text")
        .and_then(Value::as_str)
        .is_some_and(|text| text.contains("anchorMs") && text.contains("centerMs")));
    let mut labels = Vec::new();
    for pair in content[1..].chunks(2) {
        let (image, label) = (&pair[0], &pair[1]);
        assert_eq!(image.get("type").and_then(Value::as_str), Some("image"));
        assert_eq!(
            image.get("mimeType").and_then(Value::as_str),
            Some("image/jpeg")
        );
        let data = image.get("data").and_then(Value::as_str).unwrap_or("");
        assert!(data.starts_with("/9j/"), "expected JPEG bytes");
        assert_eq!(label.get("type").and_then(Value::as_str), Some("text"));
        labels.push(
            label
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
    }
    assert_eq!(
        labels,
        vec![
            "frame 0 @ 8.0s",
            "frame 1 @ 9.0s",
            "frame 2 @ 10.0s",
            "frame 3 @ 11.0s",
            "frame 4 @ 12.0s",
        ]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_capture_mode_and_threshold() {
    assert!(parse_capture_mode(&json!({ "mode": "scene" })));
    assert!(parse_capture_mode(&json!({ "mode": "Scene" })));
    assert!(!parse_capture_mode(&json!({})));
    assert!(!parse_capture_mode(&json!({ "mode": "uniform" })));
    assert_eq!(parse_scene_threshold(&json!({})), DEFAULT_SCENE_THRESHOLD);
    assert_eq!(
        parse_scene_threshold(&json!({ "sceneThreshold": 0.7 })),
        0.7
    );
    assert_eq!(
        parse_scene_threshold(&json!({ "sceneThreshold": 5.0 })),
        0.9
    );
    assert_eq!(
        parse_scene_threshold(&json!({ "sceneThreshold": -1.0 })),
        0.1
    );
    assert_eq!(
        parse_scene_threshold(&json!({ "sceneThreshold": "high" })),
        DEFAULT_SCENE_THRESHOLD
    );
}

/// P7-M1 scene chain: cuts merge into the grid, budget still caps.
/// Needs ffmpeg; SKIP otherwise.
#[test]
fn capture_tool_scene_mode_merges_cuts() {
    let _context_guard = context_env_lock();
    let ffmpeg = match dawnsight_media::tools::resolve_ffmpeg() {
        Ok(path) => path,
        Err(_) => {
            eprintln!("SKIP scene chain: ffmpeg not vendored on this machine");
            return;
        }
    };
    let dir = std::env::temp_dir().join(format!("dawnsight-scene-chain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("chain temp dir");
    let media = dir.join("cut.mp4");
    let status = dawnsight_media::process::command(&ffmpeg)
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "color=c=red:duration=2:size=320x240:rate=10",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:duration=2:size=320x240:rate=10",
            "-filter_complex",
            "[0:v][1:v]concat=n=2:v=1",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-an",
        ])
        .arg(&media)
        .output()
        .expect("spawn ffmpeg");
    assert!(status.status.success(), "cut fixture failed to encode");

    let previous = std::env::var(CONTEXT_FILE_ENV).ok();
    std::env::set_var(
        CONTEXT_FILE_ENV,
        dir.join(".dawnsight").join("agent-context.json"),
    );
    let snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: media.to_string_lossy().into_owned(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 2_000,
            duration_ms: Some(4_000),
            sent_at_ms: 9,
            subtitle_choice_id: None,
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        capabilities: Some(AgentCapabilities {
            vision_capable: true,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: true,
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    let result = capture_frame_tool(
        &snapshot,
        &json!({ "beforeSec": 2, "afterSec": 2, "mode": "scene" }),
        &Arc::new(AtomicBool::new(false)),
    );
    match previous {
        Some(value) => std::env::set_var(CONTEXT_FILE_ENV, value),
        None => std::env::remove_var(CONTEXT_FILE_ENV),
    }
    let value = result.expect("scene chain");
    let content = value
        .get("content")
        .and_then(Value::as_array)
        .expect("content blocks");
    // text(anchor) + N × (image + label), N within budget and ≥ coverage.
    assert!(!content.is_empty());
    let images = content
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("image"))
        .count();
    assert!((1..=DEFAULT_FRAME_BUDGET.max_frames).contains(&images));
    let labels: Vec<String> = content
        .iter()
        .filter_map(|block| {
            (block.get("type").and_then(Value::as_str) == Some("text"))
                .then(|| {
                    block
                        .get("text")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string()
                })
                .filter(|text| text.starts_with("frame "))
        })
        .collect();
    assert_eq!(labels.len(), images);
    let mut sorted = labels.clone();
    sorted.sort();
    assert_eq!(labels, sorted, "frame labels stay time-ordered");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn parse_radius_argument() {
    let (before, after) = parse_window_args(&json!({ "radiusSec": 3 }), 60, 60);
    assert_eq!((before, after), (3, 3));
}

#[test]
fn transcript_window_uses_anchor_preference_when_window_is_omitted() {
    let mut snapshot = online_snapshot_with_transcript();
    snapshot
        .anchor
        .as_mut()
        .expect("anchor")
        .transcript_window_radius_sec = Some(15);

    let value = transcript_window(&snapshot, &json!({})).expect("preferred window");
    let payload = tool_text_payload(&value);
    assert_eq!(payload.get("beforeSec").and_then(Value::as_u64), Some(15));
    assert_eq!(payload.get("afterSec").and_then(Value::as_u64), Some(15));
}

#[test]
fn transcript_window_explicit_args_override_anchor_preference() {
    let mut snapshot = online_snapshot_with_transcript();
    snapshot
        .anchor
        .as_mut()
        .expect("anchor")
        .transcript_window_radius_sec = Some(15);

    let value = transcript_window(&snapshot, &json!({ "radiusSec": 3 })).expect("explicit window");
    let payload = tool_text_payload(&value);
    assert_eq!(payload.get("beforeSec").and_then(Value::as_u64), Some(3));
    assert_eq!(payload.get("afterSec").and_then(Value::as_u64), Some(3));
}

#[test]
fn parse_asymmetric_window() {
    let (before, after) = parse_window_args(&json!({ "beforeSec": 3, "afterSec": 2 }), 60, 60);
    assert_eq!((before, after), (3, 2));
}

#[test]
fn parse_time_center_defaults_to_anchor() {
    assert_eq!(
        parse_time_center_ms(&json!({}), 125_000, Some(3_600_000)),
        125_000
    );
}

#[test]
fn parse_time_center_accepts_center_ms() {
    assert_eq!(
        parse_time_center_ms(&json!({ "centerMs": 90_000 }), 125_000, None),
        90_000
    );
}

#[test]
fn parse_time_center_accepts_at_sec() {
    assert_eq!(
        parse_time_center_ms(&json!({ "atSec": 120 }), 125_000, None),
        120_000
    );
}

#[test]
fn parse_time_center_prefers_center_ms_over_at_sec() {
    assert_eq!(
        parse_time_center_ms(&json!({ "centerMs": 60_000, "atSec": 120 }), 125_000, None,),
        60_000
    );
}

#[test]
fn parse_time_center_clamps_to_duration() {
    assert_eq!(
        parse_time_center_ms(&json!({ "centerMs": 9_000_000 }), 125_000, Some(3_600_000)),
        3_600_000
    );
}

#[test]
fn episode_transcript_default_center_matches_anchor_episode() {
    let anchor = PromptAnchor {
        media_path: "Show/S01E02.mkv".into(),
        media_title: None,
        library_root: None,
        group_key: Some("Show".into()),
        season: Some(1),
        episode: Some(2),
        position_ms: 88_000,
        duration_ms: None,
        sent_at_ms: 1,
        subtitle_choice_id: None,
        transcript_window_radius_sec: None,
        evidence: Default::default(),
        max_spoiler_scope: None,
    };
    assert_eq!(episode_transcript_default_center(&anchor, 1, 2), 88_000);
    assert_eq!(episode_transcript_default_center(&anchor, 1, 3), 0);
}

#[test]
fn parse_required_season_episode_rejects_missing_fields() {
    assert!(parse_required_season_episode(&json!({})).is_err());
    assert!(parse_required_season_episode(&json!({ "season": 1 })).is_err());
}

#[test]
fn parse_required_season_episode_accepts_positive_values() {
    assert_eq!(
        parse_required_season_episode(&json!({ "season": 2, "episode": 5 })).expect("values"),
        (2, 5)
    );
}

#[test]
fn online_transcript_lines_are_windowed_without_reading_a_media_path() {
    let cues = vec![
        Cue {
            index: 1,
            start_ms: 1_000,
            end_ms: 2_000,
            text: "before".into(),
        },
        Cue {
            index: 2,
            start_ms: 9_000,
            end_ms: 11_000,
            text: "active".into(),
        },
        Cue {
            index: 3,
            start_ms: 30_000,
            end_ms: 31_000,
            text: "after".into(),
        },
    ];
    let lines = transcript_lines_from_cues(&cues, 10_000, 2, 2);
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].text, "active");
}

fn online_snapshot_with_transcript() -> DawnsightMcpSnapshot {
    use crate::snapshot::OnlineMediaSnapshot;
    use dawnsight_subtitle::{SubtitleChoice, SubtitleSource, Transcript};
    DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: "https://www.youtube.com/watch?v=abc".into(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 10_000,
            duration_ms: None,
            sent_at_ms: 1,
            subtitle_choice_id: Some("online:en".into()),
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        capabilities: Some(AgentCapabilities {
            vision_capable: false,
            subtitle_workshop_enabled: true,
            video_annotations_enabled: true,
        }),
        online: Some(OnlineMediaSnapshot {
            media_id: "youtube:abc".into(),
            title: Some("Demo".into()),
            duration_ms: Some(60_000),
            webpage_url: Some("https://www.youtube.com/watch?v=abc".into()),
            extractor: Some("youtube".into()),
            chapters: vec![],
            subtitles: vec![SubtitleChoice {
                id: "online:en".into(),
                source: SubtitleSource::Sidecar,
                label: "在线 · en".into(),
                supported: true,
                stream_index: None,
                external_path: None,
                codec_name: Some("vtt".into()),
                language: Some("en".into()),
            }],
            transcript: Some(Transcript {
                source_path: "https://www.youtube.com/watch?v=abc".into(),
                choice_id: "online:en".into(),
                stream_index: None,
                language: Some("en".into()),
                codec_name: Some("vtt".into()),
                cues: vec![
                    Cue {
                        index: 1,
                        start_ms: 1_000,
                        end_ms: 2_000,
                        text: "before".into(),
                    },
                    Cue {
                        index: 2,
                        start_ms: 9_000,
                        end_ms: 11_000,
                        text: "active".into(),
                    },
                    Cue {
                        index: 3,
                        start_ms: 30_000,
                        end_ms: 31_000,
                        text: "after".into(),
                    },
                ],
            }),
        }),
        ..DawnsightMcpSnapshot::empty()
    }
}

fn tool_text_payload(value: &Value) -> Value {
    let text = value
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .expect("text block");
    serde_json::from_str(text).expect("tool payload JSON")
}

#[test]
fn read_only_evidence_tools_never_fall_back_to_a_different_online_track() {
    let mut snapshot = online_snapshot_with_transcript();
    snapshot.anchor.as_mut().unwrap().subtitle_choice_id = Some("online:zh".into());
    let search = crate::evidence::search_transcript(&snapshot, &json!({"query": "active"}));
    assert!(search.unwrap_err().contains("尚未缓存"));
    let evidence = crate::evidence::collect_chapter_evidence(
        &snapshot,
        &json!({"startMs": 0, "endMs": 20_000}),
    )
    .unwrap();
    let evidence = tool_text_payload(&evidence);
    assert_eq!(evidence["subtitleStatus"], "unavailable");
    assert_eq!(evidence["evidence"], json!([]));
    assert!(!evidence.to_string().contains("https://"));
}

#[test]
fn online_transcript_window_uses_cached_cues_with_time_range() {
    let snapshot = online_snapshot_with_transcript();
    let value = transcript_window(&snapshot, &json!({ "beforeSec": 2, "afterSec": 2 }))
        .expect("online window");
    let payload = tool_text_payload(&value);
    let lines = payload
        .get("lines")
        .and_then(Value::as_array)
        .expect("lines");
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0].get("text").and_then(Value::as_str), Some("active"));
    assert_eq!(lines[0].get("startMs").and_then(Value::as_u64), Some(9_000));
    let text = serde_json::to_string(&value)
        .expect("serialize")
        .to_lowercase();
    assert!(!text.contains("signed"), "no signed URL: {text}");
    assert!(!text.contains("cookie"), "no cookie: {text}");
}

#[test]
fn online_transcript_window_rejects_choice_mismatch_without_network() {
    let snapshot = online_snapshot_with_transcript();
    let err = transcript_window(&snapshot, &json!({ "subtitleChoiceId": "online:xx" }))
        .expect_err("mismatched choice");
    assert!(
        err.contains("尚未缓存") || err.contains("未选择"),
        "stable error: {err}"
    );
}

#[test]
fn downloaded_cache_transcript_window_reads_process_cache() {
    // Regression: the Transcript UI auto-selects a downloaded track
    // (`cache:<provider>:<lang>`, living in the process cache, not beside
    // the media), and the AI context carries that same id. The tool must
    // resolve it like `subtitle_load_choice` does — previously it only
    // knew `embedded:` / `sidecar:` and answered "无法提取字幕".
    // The download cache root follows APPDATA on Windows; redirect it so
    // the test never touches the user's real subtitle cache.
    let dir = std::env::temp_dir().join(format!("dawnsight-mcp-cache-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let previous = std::env::var_os("APPDATA");
    std::env::set_var("APPDATA", &dir);
    let outcome = (|| {
        let candidate = dawnsight_ytdl::provider::SubtitleCandidate {
            provider: "subdl".into(),
            language: "en".into(),
            release_name: "demo".into(),
            size_bytes: 60,
            format: "srt".into(),
            season: None,
            episode: None,
            download_url: "https://example.invalid/sub.srt".into(),
            cached: true,
        };
        let media = "D:\\movie\\demo-cache-test.mp4";
        let stored = dawnsight_ytdl::provider::store_download(
            media,
            &candidate,
            b"1\n00:00:01,000 --> 00:00:02,000\nHello downloaded\n",
        )
        .map_err(|error| error.message.clone())?;
        assert_eq!(stored.choice_id, "cache:subdl:en");
        let snapshot = DawnsightMcpSnapshot {
            anchor: Some(PromptAnchor {
                media_path: media.into(),
                media_title: None,
                library_root: None,
                group_key: None,
                season: None,
                episode: None,
                position_ms: 1_500,
                duration_ms: None,
                sent_at_ms: 1,
                subtitle_choice_id: Some(stored.choice_id.clone()),
                transcript_window_radius_sec: None,
                evidence: Default::default(),
                max_spoiler_scope: None,
            }),
            ..DawnsightMcpSnapshot::empty()
        };
        transcript_window(&snapshot, &json!({}))
    })();
    match previous {
        Some(value) => std::env::set_var("APPDATA", value),
        None => std::env::remove_var("APPDATA"),
    }
    let _ = std::fs::remove_dir_all(&dir);
    let payload = tool_text_payload(&outcome.expect("cached window"));
    let lines = payload
        .get("lines")
        .and_then(Value::as_array)
        .expect("lines");
    assert_eq!(lines.len(), 1);
    assert_eq!(
        lines[0].get("text").and_then(Value::as_str),
        Some("Hello downloaded")
    );
}

#[test]
fn online_transcript_window_requires_cache_without_crawling() {
    let mut snapshot = online_snapshot_with_transcript();
    if let Some(online) = snapshot.online.as_mut() {
        online.transcript = None;
    }
    let err = transcript_window(&snapshot, &json!({})).expect_err("missing transcript");
    assert!(
        err.contains("尚未缓存"),
        "cache miss is a business error: {err}"
    );
}

#[test]
fn online_subtitle_cues_paginates_with_same_semantics() {
    let snapshot = online_snapshot_with_transcript();
    let value =
        subtitle_cues(&snapshot, &json!({ "offset": 0, "limit": 2 })).expect("online cues page 1");
    let payload = tool_text_payload(&value);
    assert_eq!(
        payload.get("choiceId").and_then(Value::as_str),
        Some("online:en")
    );
    assert_eq!(payload.get("total").and_then(Value::as_u64), Some(3));
    assert_eq!(
        payload.get("cues").and_then(Value::as_array).map(Vec::len),
        Some(2)
    );
    assert_eq!(payload.get("hasMore").and_then(Value::as_bool), Some(true));
    let first = payload
        .get("cues")
        .and_then(Value::as_array)
        .and_then(|cues| cues.first())
        .expect("first cue");
    assert_eq!(first.get("startMs").and_then(Value::as_u64), Some(1_000));
    assert_eq!(first.get("endMs").and_then(Value::as_u64), Some(2_000));
    assert_eq!(first.get("text").and_then(Value::as_str), Some("before"));

    let second =
        subtitle_cues(&snapshot, &json!({ "offset": 2, "limit": 2 })).expect("online cues page 2");
    let payload = tool_text_payload(&second);
    assert_eq!(
        payload.get("cues").and_then(Value::as_array).map(Vec::len),
        Some(1)
    );
    assert_eq!(payload.get("hasMore").and_then(Value::as_bool), Some(false));
    let text = serde_json::to_string(&second)
        .expect("serialize")
        .to_lowercase();
    assert!(!text.contains("signed"), "no signed URL: {text}");
    assert!(!text.contains("cookie"), "no cookie: {text}");
}

#[test]
fn online_subtitle_cues_validates_choice_and_cache() {
    let snapshot = online_snapshot_with_transcript();
    let err = subtitle_cues(
        &snapshot,
        &json!({ "subtitleChoiceId": "sidecar:/tmp/x.srt" }),
    )
    .expect_err("unknown choice");
    assert!(
        err.contains("未选择") || err.contains("尚未缓存"),
        "choice error: {err}"
    );

    let mut missing = online_snapshot_with_transcript();
    if let Some(online) = missing.online.as_mut() {
        online.transcript = None;
    }
    let err = subtitle_cues(&missing, &json!({})).expect_err("missing transcript");
    assert!(err.contains("尚未缓存"), "cache miss: {err}");
}

#[test]
fn online_tool_results_hide_paths_urls_and_cookies() {
    let snapshot = online_snapshot_with_transcript();
    let window = transcript_window(&snapshot, &json!({})).expect("window");
    let cues = subtitle_cues(&snapshot, &json!({})).expect("cues");
    for value in [&window, &cues] {
        let text = serde_json::to_string(value)
            .expect("serialize")
            .to_lowercase();
        assert!(!text.contains("cookie"), "no cookie: {text}");
        assert!(!text.contains("sig="), "no signature: {text}");
        assert!(!text.contains("signed"), "no signed URL: {text}");
    }
    // Snapshot itself must not carry absolute cache paths for online tracks.
    let snap_json = serde_json::to_value(&snapshot.online).expect("online snapshot serializes");
    let snap_text = snap_json.to_string().to_lowercase();
    assert!(!snap_text.contains("cookie"), "snapshot: {snap_text}");
}

#[test]
fn playback_context_preserves_page_url_without_sensitive_fields() {
    let snapshot = online_snapshot_with_transcript();
    let value = playback_context(&snapshot).expect("playback context");
    let payload = tool_text_payload(&value);
    let online = payload.get("online").expect("online block");
    assert_eq!(
        online.get("mediaId").and_then(Value::as_str),
        Some("youtube:abc")
    );
    assert_eq!(
        online.get("webpageUrl").and_then(Value::as_str),
        Some("https://www.youtube.com/watch?v=abc")
    );
    assert_eq!(
        online.get("transcriptAvailable").and_then(Value::as_bool),
        Some(true)
    );
    let text = serde_json::to_string(&value)
        .expect("serialize")
        .to_lowercase();
    for banned in [
        "cookie",
        "sig=",
        "signed",
        "stderr",
        "--cookies",
        "ytdl_cli",
        "cookies-file",
        "yt-dlp.exe",
    ] {
        assert!(!text.contains(banned), "banned {banned}: {text}");
    }
}

#[test]
fn online_capture_returns_stable_error_without_file_access() {
    // Online anchor is a page URL, never a local file: capture must fail
    // with the stable business error, not a raw IO path.
    let mut snapshot = online_snapshot_with_transcript();
    snapshot.capabilities = Some(AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: true,
    });
    let err = capture_frame_tool(&snapshot, &json!({}), &Arc::new(AtomicBool::new(false)))
        .expect_err("online capture");
    assert_eq!(err, "无法获取当前画面");
}

#[test]
fn vision_gate_stays_closed_for_online_snapshot() {
    let mut snapshot = online_snapshot_with_transcript();
    snapshot.capabilities = Some(AgentCapabilities {
        vision_capable: false,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: true,
    });
    assert!(!vision_capable(&snapshot));
    let err = capture_frame_tool(&snapshot, &json!({}), &Arc::new(AtomicBool::new(false)))
        .expect_err("vision gate");
    assert!(err.contains("识图"));
}

/// P7-M2 tool shape on a synthetic gap fixture. Needs ffmpeg; SKIP otherwise.
#[test]
fn audio_marks_tool_returns_silence_window() {
    let ffmpeg = match dawnsight_media::tools::resolve_ffmpeg() {
        Ok(path) => path,
        Err(_) => {
            eprintln!("SKIP audio marks tool: ffmpeg not vendored on this machine");
            return;
        }
    };
    let dir = std::env::temp_dir().join(format!("dawnsight-audio-tool-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("tool temp dir");
    let media = dir.join("gap.m4a");
    let status = dawnsight_media::process::command(&ffmpeg)
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=44100:cl=stereo:d=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-filter_complex",
            "[0:a][1:a][2:a]concat=n=3:v=0:a=1",
            "-c:a",
            "aac",
            "-vn",
        ])
        .arg(&media)
        .output()
        .expect("spawn ffmpeg");
    assert!(status.status.success(), "gap fixture failed to encode");

    let snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: media.to_string_lossy().into_owned(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms: 3_000,
            duration_ms: None,
            sent_at_ms: 11,
            subtitle_choice_id: None,
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        capabilities: Some(AgentCapabilities {
            vision_capable: false,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: true,
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    let value = audio_marks(
        &snapshot,
        &json!({ "beforeSec": 3, "afterSec": 3 }),
        &AtomicBool::new(false),
    )
    .expect("audio marks");
    let text = value
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .expect("text block");
    let parsed: Value = serde_json::from_str(text).expect("marks JSON");
    let silences = parsed
        .get("silences")
        .and_then(Value::as_array)
        .expect("silences");
    assert_eq!(silences.len(), 1, "marks: {text}");
    let start = silences[0]
        .get("startMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let end = silences[0]
        .get("endMs")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    assert!((start as i64 - 2000).abs() < 400, "marks: {text}");
    assert!((end as i64 - 4000).abs() < 400, "marks: {text}");
    assert!(parsed.get("peaks").and_then(Value::as_array).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn chapter_evidence_result_exposes_mcp_images_without_local_paths() {
    let metadata = json!({
        "assets": [{
            "assetId": 42,
            "timestampMs": 1200,
            "visualContext": "本地媒体在 1200ms 的 JPEG 画面证据"
        }]
    });
    let result =
        chapter_evidence_result(&metadata, &[vec![0xff, 0xd8, 0xff]]).expect("evidence result");
    let blocks = result
        .get("content")
        .and_then(Value::as_array)
        .expect("content blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["text"], metadata.to_string());
    assert_eq!(blocks[1].get("type").and_then(Value::as_str), Some("image"));
    assert_eq!(
        blocks[1].get("mimeType").and_then(Value::as_str),
        Some("image/jpeg")
    );
    assert!(blocks[1].get("data").and_then(Value::as_str).is_some());
    let serialized = serde_json::to_string(&result).expect("serialize result");
    assert!(!serialized.contains("chapter-assets"));
    assert!(!serialized.contains(".jpg"));
}

struct ChapterToolFixture {
    dir: PathBuf,
    context: ChapterTaskContext,
    task_id: i64,
    attempt_id: i64,
    episode_id: i64,
}

impl Drop for ChapterToolFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn chapter_tool_fixture() -> ChapterToolFixture {
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "dawnsight-mcp-chapter-tools-{}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&dir).expect("fixture directory");
    let database_path = dir.join("dawnsight.sqlite3");
    let media_path = dir.join("episode.mkv");
    fs::write(&media_path, b"dummy media").expect("dummy media");

    let (task_id, attempt_id, episode_id) = {
        let database = Database::open(&database_path).expect("fixture database");
        let repository = database.repository();
        let series_id = repository
            .insert_series(&dawnsight_library::NewSeries::new(
                "fixture-series",
                "Fixture Series",
                "test",
            ))
            .expect("fixture series");
        let mut episode = dawnsight_library::NewEpisode::new(series_id, "fixture-episode", "test");
        episode.duration_ms = Some(10_000);
        let episode_id = repository
            .insert_episode(&episode)
            .expect("fixture episode");
        let mut task = dawnsight_library::NewAgentTask::new(
            "fixture-chapter-task",
            "chapter_generation",
            "chapter-prompt-v1",
        );
        task.episode_id = Some(episode_id);
        task.status = "running".into();
        let task_id = repository.insert_agent_task(&task).expect("fixture task");
        let attempt_id = repository
            .insert_agent_attempt(&dawnsight_library::NewAgentAttempt::new(
                task_id,
                1,
                "initial",
                "running",
                "chapter-prompt-v1",
                1,
            ))
            .expect("fixture attempt");
        (task_id, attempt_id, episode_id)
    };

    ChapterToolFixture {
        dir,
        context: ChapterTaskContext {
            task_id,
            attempt_id,
            episode_id,
            database_path: database_path.to_string_lossy().into_owned(),
            media_path: media_path.to_string_lossy().into_owned(),
            duration_ms: 10_000,
            spoiler_boundary: "episode".into(),
            prompt_version: "chapter-prompt-v1".into(),
        },
        task_id,
        attempt_id,
        episode_id,
    }
}

fn chapter_tool_payload(value: &Value) -> Value {
    let text = value
        .get("content")
        .and_then(Value::as_array)
        .and_then(|blocks| blocks.first())
        .and_then(|block| block.get("text"))
        .and_then(Value::as_str)
        .expect("chapter tool text result");
    serde_json::from_str(text).expect("chapter tool JSON payload")
}

fn invoke_chapter_tool(
    fixture: &ChapterToolFixture,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    invoke_chapter_tool_with_context(&fixture.context, name, args)
}

fn invoke_chapter_tool_with_context(
    context: &ChapterTaskContext,
    name: &str,
    args: Value,
) -> Result<Value, String> {
    handle_tool_call_with_context(&DawnsightMcpSnapshot::empty(), Some(context), name, &args)
}

fn create_synthetic_video(path: &Path, duration_sec: u32) -> bool {
    let ffmpeg = match dawnsight_media::tools::resolve_ffmpeg() {
        Ok(path) => path,
        Err(_) => return false,
    };
    let status = dawnsight_media::process::command(&ffmpeg)
        .args([
            "-y",
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc=duration={duration_sec}:size=640x360:rate=30"),
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
            "-pix_fmt",
            "yuv420p",
            "-an",
        ])
        .arg(path)
        .output()
        .expect("spawn ffmpeg");
    assert!(
        status.status.success(),
        "synthetic fixture failed to encode"
    );
    true
}

fn chapter_scope_args(_fixture: &ChapterToolFixture) -> Value {
    json!({})
}

#[test]
fn direct_capture_handler_persists_asset_and_returns_mcp_image() {
    let fixture = chapter_tool_fixture();
    let media_path = fixture.dir.join("capture-2s.mp4");
    if !create_synthetic_video(&media_path, 2) {
        eprintln!("SKIP chapter evidence capture: ffmpeg not vendored on this machine");
        return;
    }
    let context = ChapterTaskContext {
        media_path: media_path.to_string_lossy().into_owned(),
        ..fixture.context.clone()
    };

    let mut outline_args = chapter_scope_args(&fixture);
    outline_args["chapters"] = json!([{
        "stableId": "scene-capture",
        "startMs": 0,
        "endMs": 1_500,
        "title": "Captured scene"
    }]);
    let outline = invoke_chapter_tool_with_context(
        &context,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        outline_args,
    )
    .expect("outline");
    let chapter_id = chapter_tool_payload(&outline)["chapters"][0]["chapterId"]
        .as_i64()
        .expect("chapter id");

    let mut capture_args = chapter_scope_args(&fixture);
    capture_args["chapterId"] = json!(chapter_id);
    capture_args["timestampsMs"] = json!([1_000]);
    let result = invoke_chapter_tool_with_context(
        &context,
        dawnsight_core::tool_contract::TOOL_CAPTURE_CHAPTER_EVIDENCE,
        capture_args,
    )
    .expect("chapter evidence capture");
    let blocks = result
        .get("content")
        .and_then(Value::as_array)
        .expect("MCP content blocks");
    let image = blocks
        .iter()
        .find(|block| block.get("type").and_then(Value::as_str) == Some("image"))
        .expect("MCP image block");
    assert_eq!(
        image.get("mimeType").and_then(Value::as_str),
        Some("image/jpeg")
    );
    assert!(image
        .get("data")
        .and_then(Value::as_str)
        .is_some_and(|data| data.starts_with("/9j/")));
    let serialized = serde_json::to_string(&result).expect("serialize MCP result");
    assert!(!serialized.contains("chapter-assets"));
    assert!(!serialized.contains("capture-2s.mp4"));

    let database = Database::open(&fixture.context.database_path).expect("reopen fixture db");
    let assets = database
        .repository()
        .list_chapter_assets_by_chapter(chapter_id)
        .expect("chapter assets");
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].asset_type, "jpeg_frame");
    assert_eq!(assets[0].source, "chapter_agent_mcp");
    assert!(Path::new(&assets[0].path).is_file());
}

#[test]
fn direct_outline_handler_persists_idempotent_stable_chapter_mapping() {
    let fixture = chapter_tool_fixture();
    let mut args = chapter_scope_args(&fixture);
    args["chapters"] = json!([{
        "stableId": "scene-001",
        "startMs": 0,
        "endMs": 4_000,
        "title": "Opening"
    }]);

    let first = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        args.clone(),
    )
    .expect("first outline");
    let first_payload = chapter_tool_payload(&first);
    let first_id = first_payload["chapters"][0]["chapterId"]
        .as_i64()
        .expect("first chapter id");
    let second = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        args,
    )
    .expect("idempotent outline");
    let second_id = chapter_tool_payload(&second)["chapters"][0]["chapterId"]
        .as_i64()
        .expect("second chapter id");
    assert_eq!(first_id, second_id);

    let database = Database::open(&fixture.context.database_path).expect("reopen fixture db");
    let chapters = database
        .repository()
        .list_chapters_by_agent_task(fixture.task_id, fixture.episode_id)
        .expect("task chapters");
    assert_eq!(chapters.len(), 1);
    assert_eq!(chapters[0].id, first_id);
    assert_eq!(chapters[0].stable_id, "scene-001");
}

#[test]
fn direct_update_asset_and_finalize_handlers_persist_and_publish_atomically() {
    let fixture = chapter_tool_fixture();
    let mut outline_args = chapter_scope_args(&fixture);
    outline_args["chapters"] = json!([{
        "stableId": "scene-final",
        "startMs": 0,
        "endMs": 5_000,
        "title": "Final scene"
    }]);
    let outline = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        outline_args,
    )
    .expect("outline");
    let chapter_id = chapter_tool_payload(&outline)["chapters"][0]["chapterId"]
        .as_i64()
        .expect("chapter id");

    let asset_path = fixture.dir.join("durable-frame.jpg");
    fs::write(&asset_path, b"jpeg fixture").expect("fixture asset");
    let database = Database::open(&fixture.context.database_path).expect("open fixture db");
    let asset = database
        .repository()
        .insert_chapter_asset(&dawnsight_library::NewChapterAsset::new(
            chapter_id,
            "jpeg_frame",
            asset_path.to_string_lossy().into_owned(),
            "fixture-hash",
            1_000,
            "test",
        ))
        .expect("persistent asset");
    drop(database);

    let mut update_args = chapter_scope_args(&fixture);
    update_args["chapterId"] = json!(chapter_id);
    update_args["mainline"] = json!("The durable chapter draft.");
    update_args["recap"] = json!("A short recap.");
    update_args["highlights"] = json!(["Key highlight to watch."]);
    update_args["outlook"] = json!("Outlook for the upcoming story.");
    update_args["questions"] = json!(["What changes next?"]);
    update_args["evidenceAssetIds"] = json!([asset]);
    update_args["draftKey"] = json!("draft-001");
    let update = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_UPDATE_CHAPTER_DRAFT,
        update_args,
    )
    .expect("chapter update");
    assert_eq!(chapter_tool_payload(&update)["status"], "draft");

    let finalize = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_FINALIZE_CHAPTER_TASK,
        chapter_scope_args(&fixture),
    )
    .expect("chapter finalize");
    assert_eq!(chapter_tool_payload(&finalize)["status"], "published");

    let database = Database::open(&fixture.context.database_path).expect("reopen published db");
    let repository = database.repository();
    assert_eq!(
        repository
            .get_agent_task(fixture.task_id)
            .expect("task")
            .expect("task row")
            .status,
        "succeeded"
    );
    assert_eq!(
        repository
            .get_agent_attempt(fixture.attempt_id)
            .expect("attempt")
            .expect("attempt row")
            .status,
        "succeeded"
    );
    assert_eq!(
        repository
            .get_chapter(chapter_id)
            .expect("chapter")
            .expect("chapter row")
            .status,
        "ready"
    );
    assert_eq!(
        repository
            .get_latest_chapter_revision(chapter_id)
            .expect("revision")
            .expect("revision row")
            .status,
        "accepted"
    );
    assert!(repository
        .list_watch_feed_items_by_episode(fixture.episode_id)
        .expect("feed")
        .iter()
        .any(|item| item.chapter_id == Some(chapter_id) && item.published_at_ms.is_some()));
}

#[test]
fn incremental_patch_heals_incomplete_draft_after_targeted_finalize_validation() {
    let fixture = chapter_tool_fixture();
    let mut outline_args = chapter_scope_args(&fixture);
    outline_args["chapters"] = json!([
        {
            "stableId": "scene-01",
            "startMs": 0,
            "endMs": 2_500,
            "title": "Scene 1"
        },
        {
            "stableId": "scene-02",
            "startMs": 2_500,
            "endMs": 5_000,
            "title": "Scene 2"
        }
    ]);
    let outline = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        outline_args,
    )
    .expect("outline");
    let chapter_ids: Vec<i64> = chapter_tool_payload(&outline)["chapters"]
        .as_array()
        .expect("chapters array")
        .iter()
        .map(|c| c["chapterId"].as_i64().expect("id"))
        .collect();
    assert_eq!(chapter_ids.len(), 2);

    let asset_path = fixture.dir.join("frame-incremental.jpg");
    fs::write(&asset_path, b"jpeg").expect("asset write");
    let database = Database::open(&fixture.context.database_path).expect("open db");
    let asset1 = database
        .repository()
        .insert_chapter_asset(&dawnsight_library::NewChapterAsset::new(
            chapter_ids[0],
            "jpeg_frame",
            asset_path.to_string_lossy().into_owned(),
            "hash-1",
            1_000,
            "test",
        ))
        .expect("asset 1");
    let asset2 = database
        .repository()
        .insert_chapter_asset(&dawnsight_library::NewChapterAsset::new(
            chapter_ids[1],
            "jpeg_frame",
            asset_path.to_string_lossy().into_owned(),
            "hash-2",
            3_000,
            "test",
        ))
        .expect("asset 2");
    drop(database);

    // 完整写入第 1 章
    let mut ch1_args = chapter_scope_args(&fixture);
    ch1_args["chapterId"] = json!(chapter_ids[0]);
    ch1_args["mainline"] = json!("Scene 1 mainline plot.");
    ch1_args["highlights"] = json!(["Scene 1 highlight."]);
    ch1_args["outlook"] = json!("Scene 1 outlook.");
    ch1_args["questions"] = json!(["Scene 1 question?"]);
    ch1_args["evidenceAssetIds"] = json!([asset1]);
    ch1_args["draftKey"] = json!("draft-v1");
    invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_UPDATE_CHAPTER_DRAFT,
        ch1_args,
    )
    .expect("ch1 update");

    // 第 2 章最初只写入了 mainline 和截图，遗漏了 recap, highlights, outlook, questions
    let mut ch2_initial = chapter_scope_args(&fixture);
    ch2_initial["chapterId"] = json!(chapter_ids[1]);
    ch2_initial["mainline"] = json!("Scene 2 initial mainline.");
    ch2_initial["evidenceAssetIds"] = json!([asset2]);
    ch2_initial["draftKey"] = json!("draft-v1");
    invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_UPDATE_CHAPTER_DRAFT,
        ch2_initial,
    )
    .expect("ch2 initial update");

    // 此时执行终验，必须被拦截并返回针对第 2 章缺失项的精准报错报告
    let finalize_err = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_FINALIZE_CHAPTER_TASK,
        chapter_scope_args(&fixture),
    )
    .expect_err("finalize must fail when fields are missing");

    assert!(finalize_err.contains("章节发布校验未通过"));
    assert!(finalize_err.contains(&format!("chapterId={}", chapter_ids[1])));
    assert!(finalize_err.contains("recap"));
    assert!(finalize_err.contains("highlights"));
    assert!(finalize_err.contains("outlook"));
    assert!(finalize_err.contains("questions"));
    assert!(finalize_err.contains("增量补全"));

    // 模型根据报错，针对第 2 章进行增量写入：缺什么补什么，无需重发 mainline 和 evidenceAssetIds
    let mut ch2_patch = chapter_scope_args(&fixture);
    ch2_patch["chapterId"] = json!(chapter_ids[1]);
    ch2_patch["recap"] = json!("Scene 2 recap connecting to Scene 1.");
    ch2_patch["highlights"] = json!(["Scene 2 new highlight."]);
    ch2_patch["outlook"] = json!("Scene 2 outlook.");
    ch2_patch["questions"] = json!(["Scene 2 question?"]);
    ch2_patch["draftKey"] = json!("draft-v2-patch");
    let patch_res = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_UPDATE_CHAPTER_DRAFT,
        ch2_patch,
    )
    .expect("ch2 patch update must succeed");
    assert_eq!(chapter_tool_payload(&patch_res)["status"], "draft");

    // 再次终验，此时应顺利通过并发布
    let finalize_ok = invoke_chapter_tool(
        &fixture,
        dawnsight_core::tool_contract::TOOL_FINALIZE_CHAPTER_TASK,
        chapter_scope_args(&fixture),
    )
    .expect("finalize must succeed after incremental repair");
    assert_eq!(chapter_tool_payload(&finalize_ok)["status"], "published");
}

#[test]
fn direct_chapter_handlers_reject_cross_task_and_cross_episode_scope() {
    let fixture = chapter_tool_fixture();
    let mut cross_task = chapter_scope_args(&fixture);
    cross_task["chapters"] = json!([{
        "stableId": "cross-task",
        "startMs": 0,
        "endMs": 1_000,
        "title": "Rejected"
    }]);
    let cross_task_context = ChapterTaskContext {
        task_id: fixture.task_id + 1,
        ..fixture.context.clone()
    };
    let error = invoke_chapter_tool_with_context(
        &cross_task_context,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        cross_task,
    )
    .expect_err("cross-task outline must be rejected");
    assert_eq!(error, "章节任务不存在");

    let mut cross_episode = chapter_scope_args(&fixture);
    cross_episode["chapters"] = json!([{
        "stableId": "cross-episode",
        "startMs": 0,
        "endMs": 1_000,
        "title": "Rejected"
    }]);
    let cross_episode_context = ChapterTaskContext {
        episode_id: fixture.episode_id + 1,
        ..fixture.context.clone()
    };
    let error = invoke_chapter_tool_with_context(
        &cross_episode_context,
        dawnsight_core::tool_contract::TOOL_CREATE_CHAPTER_OUTLINE,
        cross_episode,
    )
    .expect_err("cross-episode outline must be rejected");
    assert_eq!(error, "当前章节任务 scope 无效");
}
