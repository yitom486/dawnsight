use super::*;
use crate::{PromptAnchor, SessionPolicy};
use serde_json::json;
use std::{fs, path::PathBuf};

mod followup;

struct Fixture {
    dir: PathBuf,
    snapshot: DawnsightMcpSnapshot,
    active: MediaSource,
    policy: ToolPolicy,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("dawnsight-replay-{}-{name}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("episode.mkv").to_string_lossy().into_owned();
        let track = dir.join("episode.srt");
        fs::write(&path, b"local test media").unwrap();
        fs::write(&track, "1\n00:00:01,000 --> 00:00:03,000\n我没到场。\n\n2\n00:00:05,000 --> 00:00:06,500\n签收单在这里。\n\n3\n00:00:06,900 --> 00:00:07,200\n未来台词\n").unwrap();
        let mut snapshot = DawnsightMcpSnapshot::empty();
        snapshot.anchor = Some(PromptAnchor {
            media_path: path.clone(),
            media_title: None,
            library_root: None,
            group_key: Some("show".into()),
            season: Some(1),
            episode: Some(6),
            position_ms: 6_500,
            duration_ms: Some(9_000),
            sent_at_ms: 123,
            subtitle_choice_id: Some(format!("sidecar:{}", track.display())),
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: Some("full_series".into()),
        });
        snapshot.session = Some(SessionPolicy {
            turn: 1,
            media_path: Some(path.clone()),
            library_warmed_turn: 1,
            library_warm_every: 5,
        });
        Self {
            dir,
            snapshot,
            active: MediaSource::Local { path },
            policy: ToolPolicy::new(McpToolProfile::Chat),
        }
    }

    fn turn(&self) -> ReplayTurn {
        ReplayTurn::freeze(&self.snapshot, &self.active, self.policy).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.dir).unwrap();
    }
}

fn cite(source: &Citation) -> Value {
    json!({"mediaId": source.media_id, "sourceRef": source.source_ref,
           "startMs": source.start_ms, "endMs": source.end_ms,
           "claim": "dialogue", "explanation": "解释这句台词"})
}

#[test]
fn mixed_sources_use_original_cues_in_explanation_order() {
    let f = Fixture::new("mixed");
    let mut turn = f.turn();
    let search = turn
        .collect(TOOL_SEARCH_TRANSCRIPT, &json!({"query": "签收单"}))
        .unwrap();
    let chapter = turn
        .collect(
            TOOL_COLLECT_CHAPTER_EVIDENCE,
            &json!({"startMs":0,"endMs":6500}),
        )
        .unwrap();
    let chat = turn.collect(TOOL_TRANSCRIPT_WINDOW, &json!({})).unwrap();
    let mut missing = cite(&chapter[0]);
    missing["sourceRef"] = json!("invented");
    let mut fake = cite(&chapter[0]);
    fake["endMs"] = json!(3050);
    let mut visual = cite(&chapter[0]);
    visual["claim"] = json!("visual");
    assert_eq!(chat.len(), 2);
    let mut future = cite(&chat[1]);
    future["endMs"] = json!(6501);
    let input = [
        cite(&search[0]),
        missing,
        fake,
        visual,
        cite(&chat[0]),
        cite(&chapter[1]),
        future,
    ];
    let answer = turn.resolve(&f.active, f.policy, None, "她发现了矛盾。", &input);
    assert_eq!(
        answer,
        turn.resolve(&f.active, f.policy, None, "她发现了矛盾。", &input)
    );
    assert_eq!(answer.text, "她发现了矛盾。");
    assert_eq!(answer.total_ms, 3500);
    assert_eq!(
        answer
            .segments
            .iter()
            .map(|s| (s.source.tool, s.source.start_ms, s.source.end_ms))
            .collect::<Vec<_>>(),
        [
            (TOOL_SEARCH_TRANSCRIPT, 5000, 6500),
            (TOOL_TRANSCRIPT_WINDOW, 1000, 3000)
        ]
    );
    assert_eq!(
        answer
            .omitted
            .iter()
            .map(|o| (o.index, o.reason))
            .collect::<Vec<_>>(),
        [
            (1, Reason::Unavailable),
            (2, Reason::Mismatch),
            (3, Reason::WrongEvidence),
            (5, Reason::Duplicate),
            (6, Reason::BeyondAnchor)
        ]
    );
    assert!(!serde_json::to_string(&answer)
        .unwrap()
        .contains("episode.mkv"));
}

#[test]
fn no_authority_from_paths_cards_other_turns_or_bad_ranges() {
    let f = Fixture::new("invalid");
    let mut turn = f.turn();
    let original = cite(
        &turn
            .collect(TOOL_SEARCH_TRANSCRIPT, &json!({"query":"到场"}))
            .unwrap()[0],
    );
    let other_fixture = Fixture::new("other");
    let mut other = other_fixture.turn();
    let mut forged = cite(
        &other
            .collect(TOOL_SEARCH_TRANSCRIPT, &json!({"query":"到场"}))
            .unwrap()[0],
    );
    forged["mediaId"] = original["mediaId"].clone();
    let mut candidates = vec![forged, json!({"startMs":1000,"endMs":3000,"label":"卡片"})];
    for (key, value) in [
        ("mediaId", json!("other")),
        ("startMs", json!(3000)),
        ("startMs", json!(4000)),
        ("startMs", json!(-1)),
        ("endMs", json!(9001)),
        ("mediaPath", json!(f.active.media_id())),
        ("explanation", json!(" ")),
    ] {
        let mut item = original.clone();
        item[key] = value;
        candidates.push(item);
    }
    let answer = turn.resolve(&f.active, f.policy, None, "文字保留", &candidates);
    assert_eq!(answer.text, "文字保留");
    assert_eq!(answer.total_ms, 0);
    assert!(answer.segments.is_empty());
    assert_eq!(answer.omitted.len(), candidates.len());
    assert!(turn
        .collect(TOOL_SEEK_PLAYBACK, &json!({"positionMs":0}))
        .is_err());
    assert!(turn.collect(TOOL_EPISODE_TRANSCRIPT, &json!({})).is_err());
}

#[test]
fn rechecks_track_file_and_current_authority() {
    let f = Fixture::new("expired");
    let mut turn = f.turn();
    let input = [cite(
        &turn
            .collect(TOOL_SEARCH_TRANSCRIPT, &json!({"query":"到场"}))
            .unwrap()[0],
    )];
    let no_tools = ToolPolicy::new(McpToolProfile::NoTools);
    let remote = MediaSource::Remote {
        url: "https://example.invalid/media".into(),
    };
    for (active, policy) in [
        (&remote, f.policy),
        (&f.active, no_tools),
        (
            &f.active,
            ToolPolicy::for_chapter_task(McpToolProfile::Chat),
        ),
    ] {
        assert!(ReplayTurn::freeze(&f.snapshot, active, policy).is_err());
        assert!(turn
            .resolve(active, policy, None, "文字", &input)
            .segments
            .is_empty());
    }
    fs::write(
        f.dir.join("episode.srt"),
        "1\n00:00:01,000 --> 00:00:03,000\n台词已修改\n",
    )
    .unwrap();
    assert_eq!(
        turn.resolve(&f.active, f.policy, None, "文字", &input)
            .omitted[0]
            .reason,
        Reason::Unavailable
    );
    fs::remove_file(f.dir.join("episode.mkv")).unwrap();
    assert_eq!(
        turn.resolve(&f.active, f.policy, None, "文字", &input)
            .omitted[0]
            .reason,
        Reason::MediaChanged
    );
}

#[test]
fn archive_requires_authoritative_episode_and_live_claim() {
    use dawnsight_library::{
        model::IndexedMediaFile, Database, GroupResolution, LibraryIndex, MediaGroup,
        MediaGroupKind, MetadataMediaType, StoryClaimInput, StoryEvidenceInput, StorySpoilerScope,
        UserStoryClaimUpdate,
    };
    let f = Fixture::new("archive");
    let mut turn = f.turn();
    let mut db = Database::open_in_memory().unwrap();
    let mut index = LibraryIndex {
        schema_version: 1,
        root: f.dir.to_string_lossy().into_owned(),
        updated_at_ms: 1,
        files: vec![IndexedMediaFile {
            relative_path: "episode.mkv".into(),
            file_name: "episode.mkv".into(),
            size_bytes: 16,
            modified_at_ms: 1,
            group_key: "show".into(),
            season: Some(1),
            episode: Some(6),
        }],
        groups: vec![MediaGroup {
            key: "show".into(),
            display_name: "show".into(),
            kind: MediaGroupKind::Series,
            files: vec!["episode.mkv".into()],
            manual_title: None,
            resolution: GroupResolution::Matched {
                tmdb_id: 42,
                media_type: MetadataMediaType::Tv,
            },
        }],
    };
    let series = "tmdb:tv:42";
    let evidence = |episode, start, end, quote: &str| StoryEvidenceInput {
        season: 1,
        episode,
        start_ms: start,
        end_ms: Some(end),
        quote: Some(quote.into()),
        media_type: "subtitle".into(),
    };
    let claim = StoryClaimInput {
        kind: "event".into(),
        epistemic: "observed".into(),
        status: "active".into(),
        subject_name: None,
        object_name: None,
        predicate: None,
        title: "签收单".into(),
        summary: "找到签收单".into(),
        revealed_season: 1,
        revealed_episode: 6,
        revealed_ms: 6500,
        occurred_season: None,
        occurred_episode: None,
        occurred_ms: None,
        confidence: 1.0,
        source_agent: "chat".into(),
        evidence: vec![
            evidence(5, 1000, 3000, "我没到场。"),
            evidence(6, 1000, 3000, "伪造台词"),
            evidence(6, 5000, 6500, "签收单在这里。"),
        ],
    };
    db.record_story_memory(series, &[], &[claim]).unwrap();
    let archive = StorySource {
        database: &db,
        index: &index,
    };
    let citations = turn.collect_story(archive).unwrap();
    assert_eq!(citations.len(), 1);
    assert_eq!(citations[0].start_ms, 5000);
    let input = [cite(&citations[0])];
    let resolve = |db: &Database, idx: &LibraryIndex| {
        turn.resolve(
            &f.active,
            f.policy,
            Some(StorySource {
                database: db,
                index: idx,
            }),
            "档案",
            &input,
        )
    };
    assert_eq!(resolve(&db, &index).total_ms, 1500);
    index.files[0].episode = Some(5);
    assert!(resolve(&db, &index).segments.is_empty());
    index.files[0].episode = Some(6);
    let claim_id = db
        .repository()
        .load_story_archive(series, StorySpoilerScope::FullSeries)
        .unwrap()
        .claims[0]
        .id;
    // Adopting the exact wording changes only the source.
    db.user_update_story_claim(
        series,
        claim_id,
        &UserStoryClaimUpdate {
            title: "签收单".into(),
            summary: "找到签收单".into(),
            status: "active".into(),
            predicate: None,
        },
    )
    .unwrap();
    assert!(resolve(&db, &index).segments.is_empty());
    db.user_update_story_claim(
        series,
        claim_id,
        &UserStoryClaimUpdate {
            title: "更正".into(),
            summary: "签收人仍有疑问".into(),
            status: "confirmed".into(),
            predicate: None,
        },
    )
    .unwrap();
    assert!(resolve(&db, &index).segments.is_empty());
    assert_eq!(
        turn.collect_story(StorySource {
            database: &db,
            index: &index
        })
        .unwrap()
        .len(),
        1
    );
}

#[test]
fn frozen_scope_does_not_expand_or_follow_another_episode() {
    let mut f = Fixture::new("scope");
    let mut turn = f.turn();
    f.snapshot.anchor.as_mut().unwrap().position_ms = 9000;
    assert!(turn
        .collect(TOOL_SEARCH_TRANSCRIPT, &json!({"query":"未来"}))
        .unwrap()
        .is_empty());
    assert!(turn
        .collect(
            TOOL_TRANSCRIPT_WINDOW,
            &json!({"subtitleChoiceId":"embedded:9"})
        )
        .is_err());
    assert_eq!(
        turn.capture_video(1000, 3000).unwrap_err(),
        Reason::Unauthorized
    );
    let input = [cite(
        &turn.collect(TOOL_TRANSCRIPT_WINDOW, &json!({})).unwrap()[0],
    )];
    let other = Fixture::new("another-episode");
    assert_eq!(
        turn.resolve(&other.active, f.policy, None, "", &input)
            .omitted[0]
            .reason,
        Reason::MediaChanged
    );
    fs::write(f.dir.join("episode.mkv"), b"replacement").unwrap();
    assert_eq!(
        turn.resolve(&f.active, f.policy, None, "", &input).omitted[0].reason,
        Reason::MediaChanged
    );
    f.snapshot.anchor.as_mut().unwrap().duration_ms = None;
    assert!(matches!(
        ReplayTurn::freeze(&f.snapshot, &f.active, f.policy),
        Err(Reason::InvalidRange)
    ));
    f.snapshot.anchor.as_mut().unwrap().duration_ms = Some(9000);
    f.snapshot.session.as_mut().unwrap().media_path = Some(other.active.media_id());
    assert!(matches!(
        ReplayTurn::freeze(&f.snapshot, &f.active, f.policy),
        Err(Reason::Unauthorized)
    ));
}

#[cfg(feature = "test-support")]
#[test]
fn visual_requires_successful_capture_with_consent() {
    // Scope fixture environment to a child, keeping concurrent policy tests independent.
    const CHILD: &str = "DAWNSIGHT_REPLAY_CAPTURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "replay::tests::visual_requires_successful_capture_with_consent",
            ])
            .env(CHILD, "1")
            .env(crate::VIDEO_CLIPS_ENV, "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let mut f = Fixture::new("visual");
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: true,
    });
    std::env::set_var("DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR", &f.dir);
    let mut turn = f.turn();
    assert_eq!(
        turn.capture_video(1000, 3000).unwrap_err(),
        Reason::Unavailable
    );
    assert!(turn.entries.is_empty());
    fs::write(f.dir.join("clip.mp4"), b"fixture video").unwrap();
    assert_eq!(
        turn.capture_video(6000, 6501).unwrap_err(),
        Reason::BeyondAnchor
    );
    let (source, _) = turn.capture_video(1000, 3000).unwrap();
    let mut visual = cite(&source);
    visual["claim"] = json!("visual");
    let answer = turn.resolve(
        &f.active,
        f.policy,
        None,
        "画面",
        &[visual.clone(), cite(&source)],
    );
    assert_eq!(answer.total_ms, 2000);
    assert_eq!(answer.omitted[0].reason, Reason::WrongEvidence);
    std::env::remove_var(crate::VIDEO_CLIPS_ENV);
    assert_eq!(
        turn.resolve(&f.active, f.policy, None, "画面", &[visual])
            .omitted[0]
            .reason,
        Reason::Unauthorized
    );
}

#[test]
fn deleting_an_earlier_cue_only_invalidates_that_citation() {
    let f = Fixture::new("renumbered");
    let mut turn = f.turn();
    let lines = turn.collect(TOOL_TRANSCRIPT_WINDOW, &json!({})).unwrap();
    let input = [cite(&lines[0]), cite(&lines[1])];
    fs::write(
        f.dir.join("episode.srt"),
        "1\n00:00:05,000 --> 00:00:06,500\n签收单在这里。\n",
    )
    .unwrap();
    let answer = turn.resolve(&f.active, f.policy, None, "文字", &input);
    assert_eq!(answer.omitted.len(), 1);
    assert_eq!(answer.omitted[0].index, 0);
    assert_eq!(answer.total_ms, 1500);
    assert_eq!(
        answer.segments[0].source.quote.as_deref(),
        Some("签收单在这里。")
    );
}

#[test]
fn omission_messages_are_safe_to_display() {
    use Reason::*;
    for reason in [
        Unauthorized,
        MediaChanged,
        Unavailable,
        InvalidRange,
        BeyondAnchor,
        Malformed,
        Mismatch,
        WrongEvidence,
        Duplicate,
    ] {
        let message = reason.message();
        assert!(message.chars().any(|c| ('一'..='龥').contains(&c)));
        for detail in ["/", "dawnsight", "ffmpeg", "stderr", "serde"] {
            assert!(!message.contains(detail));
        }
    }
}

#[test]
fn chat_offer_limits_only_complete_eligible_cues_and_preserves_source_order() {
    let mut f = Fixture::new("dense");
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.position_ms = 45_000;
    anchor.duration_ms = Some(60_000);
    let mut track = String::new();
    for i in 1..=46 {
        let text = if i == 43 {
            "长".repeat(500)
        } else {
            format!("台词{i}")
        };
        track.push_str(&format!(
            "{i}\n00:00:{i:02},000 --> 00:00:{i:02},900\n{text}\n\n"
        ));
    }
    fs::write(f.dir.join("episode.srt"), track).unwrap();
    let offer = ReplayOffer::prepare(&f.snapshot, &f.active).unwrap();
    assert!(!offer.hint.contains("台词1"));
    assert!(!offer.hint.contains("episode.srt"));
    let starts: Vec<_> = offer
        .hint
        .split_whitespace()
        .skip(1)
        .map(|pair| pair.split_once('=').unwrap().0.parse::<u64>().unwrap())
        .collect();
    let expected: Vec<_> = (12..=44).filter(|i| *i != 43).map(|i| i * 1000).collect();
    assert_eq!(starts, expected);
}

#[test]
fn chat_offer_binds_only_this_turn_and_rechecks_selection() {
    let f = Fixture::new("chat");
    let offer = ReplayOffer::prepare(&f.snapshot, &f.active).unwrap();
    assert!(!offer.hint.contains("未来台词"));
    let ids = offer
        .hint
        .split_whitespace()
        .skip(1)
        .map(|s| s.split_once('=').unwrap().1)
        .collect::<Vec<_>>();
    let card = json!({"id":"a","type":"FrameStrip","props":{"frames":[
        {"startMs":5000,"sourceRef":ids[1],"quote":"签收单在这里。"},
        {"startMs":1000,"sourceRef":ids[0],"quote":"改写"},
        {"startMs":1000,"sourceRef":ids[0],"quote":"我没到场。"},
        {"startMs":1000,"sourceRef":ids[0],"quote":"我没到场。","path":"other"}
    ]}});
    let answer = format!("原文\n```gen-ui\n{{\"meta\":{{\"root\":\"a\"}}}}\n{card}\n```");
    let (other, plan) = ReplayOffer::prepare(&f.snapshot, &f.active)
        .unwrap()
        .bind(&f.active, &answer)
        .unwrap();
    assert!(plan.is_none() && other.segments.is_empty());
    let (preview, plan) = offer.bind(&f.active, &answer).unwrap();
    assert_eq!((preview.total_ms, preview.omissions.len()), (3500, 2));
    let plan = plan.unwrap();
    assert_eq!(
        plan.recheck(&f.active, None).unwrap(),
        vec![(5000, 6500), (1000, 3000)]
    );
    assert_eq!(
        plan.recheck(&f.active, Some(1)).unwrap(),
        vec![(1000, 3000)]
    );
    assert!(plan.recheck(&f.active, Some(2)).is_err());
    fs::remove_file(f.dir.join("episode.srt")).unwrap();
    assert!(plan.recheck(&f.active, None).is_err());
}

#[test]
fn no_replay_from_plain_time_unclosed_or_unreachable_card() {
    let f = Fixture::new("no-card");
    for text in ["[00:01]", "```gen-ui\n{\"meta\":{\"root\":\"v\"}}\n{\"id\":\"v\",\"type\":\"VideoMoment\",\"props\":{\"sourceRef\":\"x\"}}", "```gen-ui\n{\"meta\":{\"root\":\"other\"}}\n{\"id\":\"v\",\"type\":\"VideoMoment\",\"props\":{\"sourceRef\":\"x\"}}\n```"] {
        assert!(ReplayOffer::prepare(&f.snapshot,&f.active).unwrap().bind(&f.active,text).is_none());
    }
}

// Decode the public prompt exactly as a reader following its columns would.
// Preserve the field-level assertions shared by single and multi-episode cases.
fn watched_input(prompt: &str) -> Value {
    assert!(
        prompt.starts_with("Dawnsight watched-dialogue.v4\n")
            || prompt.starts_with("Dawnsight watched-visual.v2\n")
    );
    let mut input: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
    let series = input.get("current").is_some();
    let columns = if series {
        vec!["ref", "season", "episode", "afterAnchor", "quote"]
    } else {
        vec!["ref", "afterAnchor", "quote"]
    };
    assert_eq!(input["columns"], json!(columns));
    assert_eq!(input.as_object().unwrap().len(), if series { 4 } else { 3 });
    for cue in input["cues"].as_array_mut().unwrap() {
        let row = cue.as_array().unwrap();
        assert_eq!(row.len(), columns.len());
        let mut line = serde_json::Map::new();
        for (name, field) in columns.iter().zip(row) {
            assert!(match *name {
                "ref" | "quote" => field.is_string(),
                "afterAnchor" => field.is_boolean(),
                _ => field.is_u64(),
            });
            line.insert((*name).to_owned(), field.clone());
        }
        *cue = Value::Object(line);
    }
    input
}

fn watched_offer(f: &Fixture, mode: WatchMode) -> WatchedOffer {
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([
        ("a", false, 1_000, 2_000),
        ("a", false, 2_001, 3_000),
        ("a", true, 0, 9_000),
        ("other", false, 0, 9_000),
        ("a", false, 5_000, 6_500),
        ("a", false, 6_900, 7_200),
    ])
    .unwrap();
    WatchedOffer::prepare(
        &f.snapshot,
        &f.active,
        &f.turn().revision,
        mode,
        db.watched("a").unwrap(),
        &WatchedQuery::ask("问题"),
        &Default::default(),
    )
    .unwrap()
}

#[test]
fn watched_prompt_filters_before_numbering_and_preserves_anchor_on_rewatch() {
    let f = Fixture::new("watched");
    let strict = watched_offer(&f, WatchMode::Strict);
    let prompt = strict.prompt();
    assert!(prompt.contains("签收单"));
    for denied in [
        "我没到场",
        "未来台词",
        "episode.mkv",
        "sidecar:",
        "show",
        "6500",
    ] {
        assert!(!prompt.contains(denied));
    }
    let rewatch = watched_offer(&f, WatchMode::Rewatch);
    let prompt = rewatch.prompt();
    assert!(!prompt.contains("我没到场"));
    let input: Value = watched_input(&prompt);
    assert_eq!(input["cues"][1]["quote"], "未来台词");
    let answer = json!({"refs":[input["cues"][1]["ref"]]}).to_string();
    assert!(strict.select(&f.active, &answer).is_err());
    let (_, plan) = rewatch.select(&f.active, &answer).unwrap().unwrap();
    assert_eq!(plan.anchor_ms(), 6500);
    assert_eq!(plan.recheck(&f.active, None).unwrap(), [(6900, 7200)]);
    fs::write(f.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(&f.active, None).is_err());
}

#[test]
fn watched_keyword_neighbors_keep_their_own_proof_and_require_a_live_track() {
    let f = Fixture::new("combined-search");
    fs::write(f.dir.join("episode.srt"),
        "1\n00:00:05,000 --> 00:00:05,400\n第一句\n\n2\n00:00:05,400 --> 00:00:05,900\n暗号\n\n3\n00:00:05,900 --> 00:00:06,500\n第三句\n\n4\n00:00:06,900 --> 00:00:07,200\n未来台词\n").unwrap();
    let mut offer = watched_offer(&f, WatchMode::Strict);
    let catalog = offer.catalog().unwrap();
    let result = catalog
        .lookup(
            TOOL_SEARCH_WATCHED,
            json!({"query":"暗号","contextLines":2}),
        )
        .unwrap();
    assert_eq!(result["total"], 1);
    let hit = &result["cues"][0];
    assert_eq!(hit["before"][0]["quote"], "第一句");
    assert_eq!(hit["after"][0]["quote"], "第三句");
    assert!(!result.to_string().contains("未来台词"));
    let selection = json!({"refs":[hit["after"][0]["ref"],hit["before"][0]["ref"]]});
    let (_, plan) = offer
        .select(&f.active, &selection.to_string())
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.recheck(&f.active, None).unwrap(),
        [(5900, 6500), (5000, 5400)]
    );
    fs::write(f.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(&f.active, None).is_err());
}

#[test]
fn watched_rejects_generated_prose_card_data_and_stale_sources() {
    let f = Fixture::new("watched-invalid");
    for bad in [
        r#"{"refs":[],"caption":"未来"}"#,
        r#"{"refs":["other"]}"#,
        "解释",
        "\x60\x60\x60gen-ui",
    ] {
        assert!(watched_offer(&f, WatchMode::Strict)
            .select(&f.active, bad)
            .is_err());
    }
    let offer = watched_offer(&f, WatchMode::Strict);
    assert!(offer.select(&f.active, r#"{"refs":[]}"#).unwrap().is_none());
    let offer = watched_offer(&f, WatchMode::Strict);
    fs::write(f.dir.join("episode.mkv"), "replaced").unwrap();
    assert!(offer.select(&f.active, r#"{"refs":[]}"#).is_err());
}

#[test]
fn watched_series_keeps_clocks_separate_and_rechecks_interleaved_refs() {
    let mut a = Fixture::new("series-a");
    let mut b = Fixture::new("series-b");
    a.snapshot.anchor.as_mut().unwrap().episode = Some(1);
    b.snapshot.anchor.as_mut().unwrap().episode = Some(2);
    let parts = |mode| {
        vec![
            ((1, 2), watched_offer(&b, mode)),
            ((1, 1), watched_offer(&a, mode)),
        ]
    };
    assert!(SeriesOffer::new((1, 1), parts(WatchMode::Strict)).is_err());
    let strict = SeriesOffer::new((1, 2), parts(WatchMode::Strict)).unwrap();
    let prompt = strict.prompt();
    for forbidden in ["episode.mkv", "sidecar:", "我没到场", "未来台词", "startMs"] {
        assert!(!prompt.contains(forbidden));
    }
    let input: Value = watched_input(&prompt);
    let key = &input["cues"][0]["ref"];
    assert!(strict
        .select(&json!({"refs":[key,key]}).to_string())
        .is_err());
    let offer = SeriesOffer::new((1, 1), parts(WatchMode::Rewatch)).unwrap();
    let input: Value = watched_input(&offer.prompt());
    let c = &input["cues"];
    assert_eq!(c[0]["afterAnchor"], false);
    assert_eq!(c[2]["afterAnchor"], true);
    let (preview, plan) = offer
        .select(&json!({"refs":[c[2]["ref"],c[0]["ref"],c[3]["ref"]]}).to_string())
        .unwrap()
        .unwrap();
    assert_eq!(preview.replay.segments[1].episode, Some((1, 1)));
    assert_eq!(preview.replay.total_ms, 3300);
    assert_eq!(
        plan.recheck(None).unwrap(),
        [
            ((1, 2), 5000, 6500),
            ((1, 1), 5000, 6500),
            ((1, 2), 6900, 7200)
        ]
    );
    assert_eq!(plan.recheck(Some(1)).unwrap(), [((1, 1), 5000, 6500)]);
    assert!(plan.recheck(Some(3)).is_err());
    fs::write(a.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(None).is_err());
}

#[test]
fn watched_series_rejects_swapped_coordinates_and_guessed_refs_outside_the_budget() {
    let mut a = Fixture::new("budget-a");
    let b = Fixture::new("budget-b");
    a.snapshot.anchor.as_mut().unwrap().episode = Some(5);
    let long = (0..96)
        .map(|i| {
            format!(
                "{}\n00:00:05,{:03} --> 00:00:05,{:03}\n第{}句\n\n",
                i + 1,
                i * 10,
                i * 10 + 8,
                i
            )
        })
        .collect::<String>();
    fs::write(a.dir.join("episode.srt"), long).unwrap();
    let strict = |f: &Fixture| watched_offer(f, WatchMode::Strict);
    assert!(SeriesOffer::new((1, 6), vec![((1, 6), strict(&a)), ((1, 5), strict(&b))]).is_err());
    let first = strict(&a);
    let original: Value = watched_input(&first.prompt());
    let guessed = &original["cues"][0]["ref"];
    let offer = SeriesOffer::new((1, 6), vec![((1, 5), first), ((1, 6), strict(&b))]).unwrap();
    let input: Value = watched_input(&offer.prompt());
    let cues = input["cues"].as_array().unwrap();
    assert_eq!(cues.len(), 96);
    assert_eq!(cues[0]["quote"], "第1句");
    assert_eq!(cues[95]["episode"], 6);
    assert!(offer
        .select(&json!({"refs":[cues[95]["ref"],guessed]}).to_string())
        .is_err());
}

mod retrieval;

#[test]
fn visual_interval_is_recent_contiguous_and_clipped_to_the_anchor() {
    use chat::recent_interval;
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([
        ("a", false, 0, 6000),
        ("a", false, 6010, 8000),
        ("a", true, 8000, 10000),
    ])
    .unwrap();
    let coverage = db.watched("a").unwrap();
    assert_eq!(recent_interval(&coverage, 5500), Ok((1500, 5500)));
    assert_eq!(
        recent_interval(&coverage, 6500),
        Err(Reason::InsufficientViewing)
    );
    assert_eq!(recent_interval(&coverage, 8170), Ok((6010, 8000)));
    assert_eq!(
        recent_interval(&coverage, 9000),
        Err(Reason::InsufficientViewing)
    );
    assert_eq!(
        recent_interval(&coverage, 0),
        Err(Reason::InsufficientViewing)
    );
}

#[test]
fn visual_chat_needs_permission_vision_and_current_file() {
    let mut f = Fixture::new("visual-permission");
    let file = f.turn().revision;
    let prepare = |f: &Fixture, allow| {
        ReplayOffer::prepare_visual(&f.snapshot, &f.active, &file, &Default::default(), allow).err()
    };
    assert_eq!(prepare(&f, true), Some(Reason::Unauthorized));
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: false,
    });
    assert_eq!(prepare(&f, false), Some(Reason::Unauthorized));
    assert_eq!(prepare(&f, true), Some(Reason::InsufficientViewing));
    fs::write(f.dir.join("episode.mkv"), b"changed").unwrap();
    assert_eq!(prepare(&f, true), Some(Reason::MediaChanged));
}

#[test]
#[ignore = "requires ffmpeg with lavfi and libx264"]
fn visual_chat_real_video_without_subtitles() {
    let mut f = Fixture::new("visual-real");
    f.snapshot.anchor.as_mut().unwrap().subtitle_choice_id = None;
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: false,
    });
    let path = f.dir.join("episode.mkv");
    assert!(std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=24",
            "-t",
            "8",
            "-c:v",
            "libx264",
            "-threads",
            "1"
        ])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("a", false, 500, 8000)]).unwrap();
    let (offer, frames) = ReplayOffer::prepare_visual(
        &f.snapshot,
        &f.active,
        &f.turn().revision,
        &db.watched("a").unwrap(),
        true,
    )
    .unwrap();
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|frame| frame.starts_with("/9j/")));
    assert!(frames.windows(2).all(|pair| pair[0] != pair[1]));
    assert!(!offer.hint.contains("episode.mkv"));
    let times = offer
        .hint
        .split_once("取样位置约为 ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .split('、')
        .map(|value| value.parse::<u64>().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(times.len(), 4);
    assert_eq!(times[0], 2500);
    assert_eq!(times[3], 6417);
    assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    let (preview, plan) = offer.bind(&f.active, "回看 7000–9000 ms").unwrap();
    assert_eq!(
        serde_json::to_value(preview).unwrap()["segments"][0]["visual"],
        true
    );
    let plan = plan.unwrap();
    assert_eq!(plan.visual_file(), Some(&f.turn().revision));
    assert_eq!(plan.recheck(&f.active, None).unwrap(), vec![(2500, 6500)]);
    fs::write(path, b"changed").unwrap();
    assert_eq!(plan.recheck(&f.active, None), Err(Reason::MediaChanged));
}

#[test]
#[ignore = "requires ffmpeg with lavfi and libx264"]
fn visual_recall_only_offers_confirmed_watched_clips() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let mut f = Fixture::new("visual-recall");
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.position_ms = 138000;
    anchor.duration_ms = Some(140000);
    anchor.subtitle_choice_id = None;
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: false,
    });
    let path = f.dir.join("episode.mkv");
    assert!(std::process::Command::new("ffmpeg")
        .args(["-y","-loglevel","error","-f","lavfi","-i",
            "testsrc2=size=320x180:rate=12,trim=end_frame=1,loop=loop=-1:size=1:start=0,setpts=N/(12*TB),drawbox=w=iw:h=ih:color=black:t=fill:enable='between(t,40,120)'",
            "-t","140","-g","24","-c:v","libx264","-threads","1","-preset","ultrafast"])
        .arg(&path).status().unwrap().success());
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    let file = f.turn().revision;
    let cancel = AtomicBool::new(false);
    let recall = |coverage| {
        ReplayOffer::visual_question(&f.snapshot, &f.active, &file, coverage, true, true, &cancel)
    };
    db.record_playback([
        ("a", false, 0, 12000),
        ("a", true, 24000, 28000),
        ("a", false, 134000, 138000),
        ("a", false, 139000, 140000),
    ])
    .unwrap();
    let recent = db.watched("a").unwrap();
    assert_eq!(recall(&recent).err(), Some(Reason::NoEarlierViewing));
    db.record_playback([("a", false, 70000, 73000)]).unwrap();
    let black = db.watched("a").unwrap();
    assert_eq!(recall(&black).err(), Some(Reason::NoVisualMatch));
    db.record_playback([("a", false, 30000, 34000)]).unwrap();
    let watched = db.watched("a").unwrap();
    let (offer, frames) = recall(&watched).unwrap();
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|f| f.starts_with("/9j/")));
    assert!(offer.hint.contains("整体画面相似"));
    assert!(!offer.hint.contains("episode.mkv"));
    assert!(offer.visual_covered(&watched));
    assert!(!offer.visual_covered(&recent));
    let (_, plan) = offer.bind(&f.active, "回看 24000–28000 ms").unwrap();
    let plan = plan.unwrap();
    assert_eq!(
        plan.recheck(&f.active, None).unwrap(),
        [(30000, 34000), (134000, 138000)]
    );
    cancel.store(true, Ordering::SeqCst);
    assert_eq!(recall(&watched).err(), Some(Reason::VisualSearchCancelled));
    fs::write(path, b"replaced").unwrap();
    assert_eq!(plan.recheck(&f.active, None), Err(Reason::MediaChanged));
}

#[test]
fn visual_chat_native_alhazen_without_ffmpeg() {
    let mut f = Fixture::new("visual-alhazen");
    let fixture_src = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
    let path = f.dir.join("episode.mkv");
    fs::copy(&fixture_src, &path).expect("copy dual-audio.mkv fixture");
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.position_ms = 6_500;
    anchor.duration_ms = Some(12_000);
    anchor.subtitle_choice_id = None;
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: false,
    });

    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("a", false, 500, 8_000)]).unwrap();
    let watched = db.watched("a").unwrap();
    let revision = f.turn().revision;
    let (offer, frames) =
        ReplayOffer::prepare_visual(&f.snapshot, &f.active, &revision, &watched, true)
            .expect("prepare_visual natively via alhazen-core without ffmpeg");
    assert_eq!(frames.len(), 4);
    assert!(frames.iter().all(|frame| frame.starts_with("/9j/")));
    // A busy or incomplete presenter must leave the ordinary, offline
    // answer and its authorized time range unchanged.
    let mut requested = None;
    let (fallback, images) = ReplayOffer::visual_question_with_history(
        &f.snapshot,
        &f.active,
        &revision,
        &watched,
        true,
        false,
        &std::sync::atomic::AtomicBool::new(false),
        |start, end| {
            requested = Some((start, end));
            None
        },
    )
    .unwrap();
    assert_eq!(requested, Some((2500, 6500)));
    assert_eq!(images, frames);
    assert!(fallback.visual_covered(&watched));
    assert!(!offer.hint.contains("episode.mkv"));
    assert!(offer.visual_covered(&watched));
    let (preview, plan) = offer.bind(&f.active, "回看 7000–9000 ms").unwrap();
    assert_eq!(
        serde_json::to_value(preview).unwrap()["segments"][0]["visual"],
        true
    );
    let plan = plan.unwrap();
    assert_eq!(plan.recheck(&f.active, None).unwrap(), vec![(2500, 6500)]);
}

#[test]
fn presented_frames_require_authorized_watched_media_and_recheck_after_read() {
    use dawnsight_media::{alhazen_video::RgbFrame, frame_capture::VisualSample};
    use std::sync::atomic::AtomicBool;
    let mut f = Fixture::new("visual-presented");
    f.snapshot.capabilities = Some(crate::AgentCapabilities {
        vision_capable: true,
        subtitle_workshop_enabled: false,
        video_annotations_enabled: false,
    });
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("a", false, 500, 8000)]).unwrap();
    let watched = db.watched("a").unwrap();
    let revision = f.turn().revision;
    let cancel = AtomicBool::new(false);
    let present = |start, end| {
        assert_eq!((start, end), (2500, 6500));
        VisualSample::from_presented(
            &vec![0; 4 * 64 * 36 * 3],
            4000,
            || false,
            |indices| {
                Some(indices.map(|i| RgbFrame {
                    pts_ms: i as u64 * 1000,
                    width: 2,
                    height: 2,
                    data: vec![42; 12],
                }))
            },
        )
    };
    // The placeholder file is deliberately not decodable.
    let (offer, images) = ReplayOffer::visual_question_with_history(
        &f.snapshot,
        &f.active,
        &revision,
        &watched,
        true,
        false,
        &cancel,
        present,
    )
    .unwrap();
    assert!(offer.visual_covered(&watched));
    assert_eq!(images.len(), 4);
    assert!(images.iter().all(|image| image.starts_with("/9j/")));
    for (allowed, coverage, reason) in [
        (false, &watched, Reason::Unauthorized),
        (
            true,
            &db.watched("other").unwrap(),
            Reason::InsufficientViewing,
        ),
    ] {
        let result = ReplayOffer::visual_question_with_history(
            &f.snapshot,
            &f.active,
            &revision,
            coverage,
            allowed,
            false,
            &cancel,
            |_, _| panic!("not authorized"),
        );
        assert_eq!(result.err(), Some(reason));
    }
    let result = ReplayOffer::visual_question_with_history(
        &f.snapshot,
        &f.active,
        &revision,
        &watched,
        true,
        false,
        &cancel,
        |_, _| {
            cancel.store(true, Ordering::Relaxed);
            None
        },
    );
    assert_eq!(result.err(), Some(Reason::VisualSearchCancelled));
    cancel.store(false, Ordering::Relaxed);
    let result = ReplayOffer::visual_question_with_history(
        &f.snapshot,
        &f.active,
        &revision,
        &watched,
        true,
        false,
        &cancel,
        |start, end| {
            fs::write(f.dir.join("episode.mkv"), b"changed").unwrap();
            present(start, end)
        },
    );
    assert_eq!(result.err(), Some(Reason::MediaChanged));
}

#[test]
fn selected_cue_extends_only_clip_evidence_after_exact_complete_watch_proof() {
    let mut f = Fixture::new("selection-proof");
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("a", false, 5_000, 6_500), ("hole", false, 5_000, 6_499)])
        .unwrap();
    let a = f.snapshot.anchor.as_mut().unwrap();
    a.position_ms = 5_000;
    a.max_spoiler_scope = None;
    let covered = db.watched("a").unwrap();
    assert!(!a.verify_selection(6_500, &db.watched("hole").unwrap()));
    assert!(!a.verify_selection(6_400, &covered));
    assert_eq!(a.clip_through_ms(), 5_000);
    a.apply_chat_spoiler_preset(crate::ChatSpoilerPreset::NoPreview);
    assert!(!a.verify_selection(6_500, &covered));
    assert_eq!(a.clip_through_ms(), 5_000);
    a.apply_chat_spoiler_preset(crate::ChatSpoilerPreset::Standard);
    assert!(a.verify_selection(6_500, &covered));
    assert_eq!((a.position_ms, a.clip_through_ms()), (5_000, 6_500));
    let turn = f.turn();
    assert!(turn.range(5_000, 6_500).is_ok());
    assert_eq!(turn.range(5_000, 6_501), Err(Reason::BeyondAnchor));
    let offer = ReplayOffer::prepare(&f.snapshot, &f.active).unwrap();
    assert!(offer.hint.contains("5000="));
    assert!(!offer.hint.contains("6900="));
}

#[test]
fn delayed_cue_requires_both_source_and_display_coverage_in_each_mode() {
    for delay in [-100, 100] {
        let mut f = Fixture::new(&format!("shifted-{delay}"));
        let a = f.snapshot.anchor.as_mut().unwrap();
        a.evidence = crate::EvidenceScope::new(None, delay, None);
        assert!(!watched_offer(&f, WatchMode::Strict)
            .prompt()
            .contains("签收单"));
        assert!(!watched_offer(&f, WatchMode::Rewatch)
            .prompt()
            .contains("签收单"));
    }
}

#[test]
fn a_replacement_at_the_same_path_invalidates_the_frozen_subject() {
    let mut f = Fixture::new("versioned");
    let version = f.turn().revision.version();
    let a = f.snapshot.anchor.as_mut().unwrap();
    a.evidence = crate::EvidenceScope::new(Some(version), 0, None);
    assert!(a.media_matches());
    fs::write(&a.media_path, b"new file").unwrap();
    assert!(!a.media_matches());
    assert!(matches!(
        ReplayTurn::freeze(&f.snapshot, &f.active, f.policy),
        Err(Reason::MediaChanged)
    ));
}
