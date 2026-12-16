use super::*;

fn fact(at: u64, summary: &str) -> StoryClaimInput {
    observed_claim(
        "fact",
        Some("小林"),
        None,
        None,
        "车票",
        summary,
        (1, 1, at),
    )
}

fn archive(db: &Database) -> StoryArchiveSnapshot {
    db.repository()
        .load_story_archive("s", StorySpoilerScope::FullSeries)
        .unwrap()
}

#[test]
fn inference_and_conflicting_quotes_cannot_pollute_existing_proof() {
    let mut db = Database::open_in_memory().unwrap();
    db.record_story_memory("s", &[], &[fact(2000, "在抽屉里")])
        .unwrap();
    let original = archive(&db);
    let mut guess = fact(3000, "可能丢了");
    guess.epistemic = "inferred".into();
    guess.confidence = 1.0;
    guess.source_agent = "chapter".into();
    let mut mismatch = fact(2000, "在车里");
    mismatch.evidence[0].quote = Some("不同的原句".into());
    let mut shifted = fact(2000, "不同区间");
    shifted.evidence[0].end_ms = Some(3000);
    let mut forged = guess.clone();
    forged.status = "confirmed".into();
    forged.title = "自我确认".into();
    let mut spoof = guess.clone();
    spoof.source_agent = USER_SOURCE_TAG.into();
    spoof.title = "冒充用户".into();
    let report = db
        .record_story_memory_batch("s", &[], &[guess, mismatch, shifted, forged, spoof])
        .unwrap();
    assert_eq!(report.rejected_count(), 5);
    assert_eq!(report.summary.claims_protected, 1);
    assert_eq!(report.summary.evidence_added, 0);
    assert_eq!(archive(&db), original);
}

#[test]
fn edited_versions_keep_their_own_evidence_and_never_report_an_automated_success() {
    let mut db = Database::open_in_memory().unwrap();
    db.record_story_memory("s", &[], &[fact(1000, "发现车票"), fact(5000, "查清来历")])
        .unwrap();
    let rows = archive(&db).claims;
    assert_eq!(rows.len(), 2);
    for row in &rows {
        db.user_update_story_claim(
            "s",
            row.id,
            &UserStoryClaimUpdate {
                title: row.title.clone(),
                summary: "用户校对".into(),
                status: "confirmed".into(),
                predicate: None,
            },
        )
        .unwrap();
        let before = archive(&db);
        let mut incoming = fact(row.revealed_ms, &row.summary);
        incoming.evidence[0].start_ms -= 100;
        let report = db
            .record_story_memory_batch("s", &[], &[incoming.clone()])
            .unwrap();
        assert_eq!(report.accepted_count(), 0);
        assert_eq!(report.rejected_count(), 1);
        assert_eq!(report.summary.claims_protected, 1);
        let summary = db.record_story_memory("s", &[], &[incoming]).unwrap();
        assert_eq!(summary.claims_protected, 1);
        assert_eq!(summary.claims_upserted, 0);
        assert_eq!(summary.evidence_added, 0);
        assert_eq!(archive(&db), before);
    }
}

#[test]
fn out_of_order_disclosures_and_superseded_rows_do_not_hide_earlier_facts() {
    let mut db = Database::open_in_memory().unwrap();
    // Same dedupe identity even when the later disclosure was imported first.
    let mut facts = [fact(5000, "查清来历"), fact(1000, "发现车票")];
    for row in &mut facts {
        row.subject_name = None;
    }
    db.record_story_memory("s", &[], &facts).unwrap();
    let query = |db: &Database, position_ms| {
        db.repository()
            .query_story_memory(
                "s",
                &StoryQueryParams {
                    query: None,
                    entity_names: vec![],
                    kinds: vec![],
                    limit: 1,
                    scope: StorySpoilerScope::UpToAnchor {
                        season: 1,
                        episode: 1,
                        position_ms,
                    },
                },
            )
            .unwrap()
    };
    assert_eq!(query(&db, 4000).claims[0].summary, "发现车票");
    let later = query(&db, 9000).claims.remove(0);
    db.user_update_story_claim(
        "s",
        later.id,
        &UserStoryClaimUpdate {
            title: later.title,
            summary: later.summary,
            status: "superseded".into(),
            predicate: None,
        },
    )
    .unwrap();
    let visible = query(&db, 9000);
    assert_eq!(visible.claims.len(), 1);
    assert_eq!(visible.claims[0].summary, "发现车票");
    assert_eq!(archive(&db).claims.len(), 2);
}

#[test]
fn canonical_name_and_alias_compete_only_after_disclosure() {
    let mut db = Database::open_in_memory().unwrap();
    let entity = |name: &str, aliases| StoryEntityInput {
        name: name.into(),
        kind: "character".into(),
        aliases,
        summary: None,
        first_seen_season: Some(1),
        first_seen_episode: Some(1),
        first_seen_ms: Some(100),
        source: "chat".into(),
    };
    db.record_story_memory(
        "s",
        &[
            entity("小林", vec![]),
            entity(
                "另一个人",
                vec![
                    StoryAliasInput::revealed("小林", 1, 1, 5000),
                    StoryAliasInput::revealed("秘密称呼", 1, 1, 6000),
                ],
            ),
        ],
        &[],
    )
    .unwrap();
    let mut hidden = fact(3000, "不知道身份");
    hidden.subject_name = Some("秘密称呼".into());
    let result = db
        .record_story_memory_batch("s", &[], &[fact(1000, "之前"), hidden, fact(7000, "之后")])
        .unwrap();
    assert_eq!(result.accepted_count(), 3);
    assert!(result.claim_results[0].warnings.is_empty());
    for row in &result.claim_results[1..] {
        assert_eq!(row.warnings.len(), 1);
        assert!(!row.warnings[0].contains("另一个人"));
    }
    let data = archive(&db);
    assert_eq!(data.entities.len(), 2);
    for row in data.claims {
        assert_eq!(
            row.subject_name.as_deref(),
            (row.summary == "之前").then_some("小林")
        );
    }
    let result = db
        .record_story_memory_batch("s", &[entity("小林", vec![])], &[])
        .unwrap();
    assert_eq!(result.rejected_count(), 0); // Explicit appearance before the alias reveal.
    let mut collision = entity("小林", vec![]);
    collision.first_seen_ms = Some(6000);
    let result = db
        .record_story_memory_batch("s", &[collision], &[])
        .unwrap();
    assert_eq!(result.rejected_count(), 1);
    assert_eq!(archive(&db).entities.len(), 2);
}

#[test]
fn locked_entity_reports_only_new_aliases_and_keeps_prior_reveal_times() {
    let mut db = Database::open_in_memory().unwrap();
    let mut entity = StoryEntityInput {
        name: "小林".into(),
        kind: "character".into(),
        summary: None,
        first_seen_season: Some(1),
        first_seen_episode: Some(1),
        first_seen_ms: Some(1000),
        aliases: vec![StoryAliasInput::revealed("林记者", 1, 1, 5000)],
        source: "chat".into(),
    };
    db.record_story_memory("s", &[entity.clone()], &[]).unwrap();
    let id = archive(&db).entities[0].id;
    db.user_update_story_entity(
        "s",
        id,
        &UserStoryEntityUpdate {
            display_name: entity.name.clone(),
            kind: entity.kind.clone(),
            summary: Some("校对".into()),
        },
    )
    .unwrap();
    entity.first_seen_ms = Some(100);
    entity.summary = Some("覆盖".into());
    entity.aliases[0].revealed_ms = Some(2000);
    let report = db
        .record_story_memory_batch("s", &[entity.clone()], &[])
        .unwrap();
    assert_eq!(report.rejected_count(), 1);
    entity
        .aliases
        .push(StoryAliasInput::revealed("小林记者", 1, 1, 2500));
    let report = db.record_story_memory_batch("s", &[entity], &[]).unwrap();
    assert_eq!(report.accepted_count(), 1);
    assert_eq!(report.summary.entities_upserted, 0);
    assert_eq!(report.summary.aliases_added, 1);
    assert_eq!(report.entity_results[0].warnings.len(), 1);
    let snapshot = db
        .repository()
        .load_story_archive(
            "s",
            StorySpoilerScope::UpToAnchor {
                season: 1,
                episode: 1,
                position_ms: 3000,
            },
        )
        .unwrap();
    assert_eq!(snapshot.entities[0].first_seen_ms, Some(1000));
    assert_eq!(snapshot.entities[0].summary.as_deref(), Some("校对"));
    assert_eq!(snapshot.entities[0].aliases, ["小林记者"]);
}
