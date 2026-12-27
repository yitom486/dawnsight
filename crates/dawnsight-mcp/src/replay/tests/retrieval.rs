use super::*;

fn episode(name: &str, episode: u32, lines: usize, text: impl Fn(usize) -> String) -> Fixture {
    let mut f = Fixture::new(name);
    let track = (0..lines)
        .map(|i| {
            let clock = format!("{:02}:{:02}:{:02}", i / 3600, i / 60 % 60, i % 60);
            format!("{}\n{clock},000 --> {clock},800\n{}\n\n", i + 1, text(i))
        })
        .collect::<String>();
    fs::write(f.dir.join("episode.srt"), track).unwrap();
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.episode = Some(episode);
    anchor.position_ms = lines as u64 * 1000;
    anchor.duration_ms = Some(anchor.position_ms);
    f
}

fn offer(f: &Fixture, question: &str, mode: WatchMode, spans: &[(u64, u64)]) -> WatchedOffer {
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback(spans.iter().map(|&(a, b)| ("local", false, a, b)))
        .unwrap();
    WatchedOffer::prepare(
        &f.snapshot,
        &f.active,
        &f.turn().revision,
        mode,
        db.watched("local").unwrap(),
        &WatchedQuery::ask(question),
        &Default::default(),
    )
    .unwrap()
}

fn cues(prompt: &str) -> Vec<Value> {
    let input = watched_input(prompt);
    input["cues"].as_array().unwrap().clone()
}

#[test]
fn long_track_retrieves_early_name_and_middle_word_with_original_context_and_times() {
    let f = episode("long", 6, 3600, |i| match i {
        5 => "小林藏起了那张票。".into(),
        1798 => "The PASSPORT was in the bag.".into(),
        _ => format!("背景台词{i}"),
    });
    let ask = |q: &str| offer(&f, q, WatchMode::Strict, &[(0, 3_600_000)]);
    // Without matching terms the baseline remains exactly the nearest 96.
    let baseline = cues(&ask("无关提问").prompt());
    assert_eq!(baseline.len(), 96);
    assert_eq!(baseline[0]["quote"], "背景台词3504");
    assert!(!baseline
        .iter()
        .any(|c| c["quote"].as_str().unwrap().contains("小林")));
    assert!(ask("谁提到了「票」？")
        .prompt()
        .contains("小林藏起了那张票。"));
    let ranked = ask("小林把 passport 放哪里了？");
    let result = cues(&ranked.prompt());
    assert_eq!(result.len(), 96);
    let lines = result
        .iter()
        .map(|c| c["quote"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        &lines[..6],
        [
            "背景台词4",
            "小林藏起了那张票。",
            "背景台词6",
            "背景台词1797",
            "The PASSPORT was in the bag.",
            "背景台词1799"
        ]
    );
    assert_eq!(lines.last(), Some(&"背景台词3599"));
    let answer = json!({"refs":[result[4]["ref"],result[1]["ref"]]}).to_string();
    let (_, plan) = ranked.select(&f.active, &answer).unwrap().unwrap();
    assert_eq!(
        plan.recheck(&f.active, None).unwrap(),
        [(1798000, 1798800), (5000, 5800)]
    );
}

#[test]
fn matching_never_bridges_a_watch_gap_or_moves_the_spoiler_cutoff() {
    let mut f = episode("gaps", 1, 500, |i| match i {
        2 => "左侧隔着空洞".into(),
        3 => "车票在这里".into(),
        4 => "右侧连续看过".into(),
        5 => "车票没看完".into(),
        6 => "车票完全跳过".into(),
        480 => "车票二刷可见".into(),
        _ => format!("路人{i}"),
    });
    f.snapshot.anchor.as_mut().unwrap().position_ms = 400000;
    let ask = |mode| offer(&f, "车票", mode, &[(0, 2999), (3000, 5700), (7000, 500000)]);
    let strict = ask(WatchMode::Strict);
    let prompt = strict.prompt();
    for denied in ["左侧隔着空洞", "车票没看完", "车票完全跳过", "车票二刷可见"]
    {
        assert!(!prompt.contains(denied));
    }
    assert!(prompt.contains("车票在这里") && prompt.contains("右侧连续看过"));
    let later = cues(&ask(WatchMode::Rewatch).prompt());
    let future = later.iter().find(|c| c["quote"] == "车票二刷可见").unwrap();
    assert_eq!(future["afterAnchor"], true);
    assert!(!later.iter().any(|c| c["quote"] == "车票完全跳过"));
    assert!(strict
        .select(&f.active, &json!({"refs":[future["ref"]]}).to_string())
        .is_err());
}

#[test]
fn pronoun_follow_up_needs_a_literal_hit_and_a_continuous_watched_span() {
    let f = episode("pronoun", 1, 500, |i| match i {
        20 => "阿月抵达码头。".into(),
        22 => "他拿着一只箱子。".into(),
        23 => "她举起一面小旗。".into(),
        24 => "她又唱了歌。".into(),
        _ => format!("背景{i}"),
    });
    let ask = |q, spans: &[(u64, u64)]| offer(&f, q, WatchMode::Strict, spans);
    let question = "她在码头做了什么？";
    let all = &[(0, 500000)];
    let candidate = ask(question, all);
    let prompt = candidate.prompt();
    assert!(prompt.contains("她举起一面小旗"));
    assert!(!prompt.contains("他拿着") && !prompt.contains("她又唱了歌"));
    let rows = cues(&prompt);
    assert_eq!(rows.len(), 96);
    let key = &rows
        .iter()
        .find(|c| c["quote"] == "她举起一面小旗。")
        .unwrap()["ref"];
    let (_, plan) = candidate
        .select(&f.active, &json!({"refs":[key]}).to_string())
        .unwrap()
        .unwrap();
    assert_eq!(plan.recheck(&f.active, None).unwrap(), [(23000, 23800)]);
    for unrelated in ["谁在码头？", "她在哪里？", "他在码头做了什么？"] {
        assert!(!ask(unrelated, all).prompt().contains("她举起一面小旗"));
    }
    // Both lines are visible, but even a one-millisecond skip separates them.
    let split = ask(question, &[(0, 22999), (23000, 500000)]).prompt();
    assert!(split.contains("码头") && !split.contains("她举起一面小旗"));
}

#[test]
fn four_long_episodes_keep_rare_hits_and_do_not_authorize_discarded_quotes() {
    let fixtures = (1..=4)
        .map(|e| {
            episode(&format!("four-{e}"), e, 500, |i| {
                if i == 5 {
                    format!("小林留下暗号{e}")
                } else {
                    format!("小林重复提到小林 {i}")
                }
            })
        })
        .collect::<Vec<_>>();
    let parts = fixtures
        .iter()
        .enumerate()
        .map(|(i, f)| {
            (
                (1, i as u32 + 1),
                offer(f, "小林的暗号", WatchMode::Strict, &[(0, 500000)]),
            )
        })
        .collect::<Vec<_>>();
    let full = cues(&parts[0].1.prompt());
    let series = SeriesOffer::new((1, 4), parts).unwrap();
    let result = cues(&series.prompt());
    assert_eq!(result.len(), 96);
    for e in 1..=4 {
        assert_eq!(result.iter().filter(|c| c["episode"] == e).count(), 24);
        assert!(result
            .iter()
            .any(|c| c["quote"] == format!("小林留下暗号{e}")));
    }
    let discarded = full
        .iter()
        .find(|v| !result.iter().any(|c| c["ref"] == v["ref"]))
        .unwrap();
    assert!(series
        .select(&json!({"refs":[result[0]["ref"],discarded["ref"]]}).to_string())
        .is_err());
}

#[test]
fn long_quotes_share_a_character_limit_without_cutting_a_line() {
    let line = "证".repeat(480);
    let a = episode("dense-a", 1, 160, |_| line.clone());
    let b = episode("dense-b", 2, 160, |_| line.clone());
    let ask = |f| offer(f, "证据", WatchMode::Strict, &[(0, 160000)]);
    assert_eq!(cues(&ask(&a).prompt()).len(), 25);
    let series = SeriesOffer::new((1, 2), vec![((1, 1), ask(&a)), ((1, 2), ask(&b))]).unwrap();
    let result = cues(&series.prompt());
    assert_eq!(result.len(), 25);
    assert!(result.iter().all(|c| c["quote"] == line));
    assert_eq!(result.iter().filter(|c| c["episode"] == 1).count(), 13);
}

// Keep the same full offer path, visibility and input budgets for comparisons.
// Timing is diagnostic only: scheduling and build profiles vary across machines.
#[test]
fn paraphrase_retrieval_sample() {
    let f = episode("paraphrases", 1, 1200, |i| match i {
        5 => "你上当了。".into(),
        65 => "我得马上辞职。".into(),
        134 => "她已经去世了。".into(),
        246 => "这事必须保密。".into(),
        452 => "林医生去了车站。".into(),
        _ => format!("背景对白{i}"),
    });
    let cases = [
        ("他何时被骗", "你上当了。"),
        ("离职原因", "我得马上辞职。"),
        ("什么时候过世", "她已经去世了。"),
        ("谁要求守口如瓶", "这事必须保密。"),
        ("林医生在哪", "林医生去了车站。"),
        ("他去哪了", "林医生去了车站。"),
    ];
    let mut times = Vec::new();
    let mut found = Vec::new();
    let mut total = 0;
    for (question, expected) in cases {
        let mut result = Vec::new();
        for _ in 0..5 {
            let start = std::time::Instant::now();
            let prompt = offer(&f, question, WatchMode::Strict, &[(0, 1_200_000)]).prompt();
            times.push(start.elapsed().as_micros());
            result = cues(&prompt);
        }
        assert_eq!(result.len(), 96);
        found.push(result.iter().any(|c| c["quote"] == expected));
        total += result.len();
    }
    times.sort_unstable();
    eprintln!(
        "sample hits={found:?} other={}/{} median_us={}",
        total - found.iter().filter(|&&v| v).count(),
        total,
        times[times.len() / 2]
    );
    assert_eq!(found, [true, true, true, true, true, false]);
}

fn local(f: &Fixture, text: &str, mode: WatchMode, spans: &[(u64, u64)]) -> WatchedOffer {
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback(spans.iter().map(|&(a, b)| ("local", false, a, b)))
        .unwrap();
    WatchedOffer::prepare(
        &f.snapshot,
        &f.active,
        &f.turn().revision,
        mode,
        db.watched("local").unwrap(),
        &WatchedQuery::local(text).unwrap(),
        &Default::default(),
    )
    .unwrap()
}

#[test]
fn local_phrases_are_literal_private_and_rechecked() {
    let mut f = episode("local-phrases", 1, 160, |i| match i {
        1 => "这位是林医生。".into(),
        2 => "DR. Lin 来了。".into(),
        3 => "林医生不会出现。".into(),
        5 => "上当了。".into(),
        130 => "小林到了。".into(),
        _ => "背景对白".into(),
    });
    f.snapshot.anchor.as_mut().unwrap().position_ms = 120000;
    let search = |text, mode| local(&f, text, mode, &[(0, 3500), (4000, 160000)]);
    let names = " 林医生 ｜dr. LIN|小林|林医生";
    let strict = search(names, WatchMode::Strict);
    assert!(strict.select(&f.active, r#"{"refs":[]}"#).is_err());
    for text in [
        "被骗",
        "林医生不会出现",
        "小林",
        ".*",
        "背景%",
        "小林 林医生",
    ] {
        assert!(search(text, WatchMode::Strict)
            .local_page(&f.active, 0)
            .unwrap()
            .is_none());
    }
    for text in [
        "",
        "a|",
        "|a",
        "a||b",
        "1|2|3|4|5|6|7|8|9",
        &"a".repeat(121),
    ] {
        assert!(WatchedQuery::local(text).is_err());
    }
    let (_, plan) = search(names, WatchMode::Strict)
        .local_page(&f.active, 0)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.recheck(&f.active, None).unwrap(),
        [(1000, 1800), (2000, 2800)]
    );
    let (_, later) = search(names, WatchMode::Rewatch)
        .local_page(&f.active, 0)
        .unwrap()
        .unwrap();
    assert_eq!(
        later.recheck(&f.active, Some(2)).unwrap(),
        [(130000, 130800)]
    );
    fs::write(f.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(&f.active, None).is_err());
}

#[test]
fn local_series_distributes_six_results_and_allows_episodes_without_a_match() {
    let a = episode("search-a", 1, 1000, |i| format!("早班车 {i}"));
    let b = episode("search-b", 2, 1000, |i| format!("晚班车 {i}"));
    let search = |text: &str| {
        let part = |ep, f: &Fixture| (ep, local(f, text, WatchMode::Strict, &[(0, 1000000)]));
        SeriesOffer::new((1, 2), vec![part((1, 1), &a), part((1, 2), &b)]).unwrap()
    };
    assert!(search("不存在").local_page(0).unwrap().is_none());
    let (first, plan) = search("早班车").local_page(0).unwrap().unwrap();
    assert_eq!(first.segments.len(), 6);
    assert!(first.segments.iter().all(|s| s.episode == Some((1, 1))));
    assert_eq!(plan.recheck(Some(0)).unwrap(), [((1, 1), 994000, 994800)]);
    let (both, _) = search("班车").local_page(0).unwrap().unwrap();
    assert_eq!(both.segments.len(), 6);
    assert_eq!(both.segments[2].episode, Some((1, 1)));
    assert_eq!(both.segments[3].episode, Some((1, 2)));
}

#[test]
fn archive_priority_requires_exact_authorized_live_dialogue_and_never_expands_local_search() {
    let mut f = episode("witness", 1, 200, |i| format!("背景台词{i}"));
    f.snapshot.anchor.as_mut().unwrap().position_ms = 190_000;
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("local", false, 0, 2800), ("local", false, 4000, 200_000)])
        .unwrap();
    let hints = DialogueHints {
        cues: HashMap::from([
            ((0, 800, "背景台词0"), HintRef::Witness(901)),
            ((1000, 1800, "改过的台词"), HintRef::Witness(902)),
            ((2000, 2799, "背景台词2"), HintRef::Witness(903)),
            ((3000, 3800, "背景台词3"), HintRef::Witness(904)),
            ((195000, 195800, "背景台词195"), HintRef::Witness(905)),
        ]),
        aliases: Vec::new(),
    };
    let prepare = |query: WatchedQuery, mode| {
        WatchedOffer::prepare(
            &f.snapshot,
            &f.active,
            &f.turn().revision,
            mode,
            db.watched("local").unwrap(),
            &query,
            &hints,
        )
        .unwrap()
    };
    let strict = prepare(WatchedQuery::ask("小林"), WatchMode::Strict);
    assert_eq!(
        strict.hint_ids().collect::<Vec<_>>(),
        [HintRef::Witness(901)]
    );
    let input = cues(&strict.prompt());
    assert_eq!(input.len(), 96);
    assert_eq!(input[0]["quote"], "背景台词0");
    assert!(!strict.prompt().contains("改过的台词"));
    let again = prepare(WatchedQuery::ask("小林"), WatchMode::Rewatch);
    assert_eq!(
        again.hint_ids().collect::<Vec<_>>(),
        [HintRef::Witness(905), HintRef::Witness(901)]
    );
    let local = prepare(WatchedQuery::local("小林").unwrap(), WatchMode::Rewatch);
    assert_eq!(local.hint_ids().count(), 0);
    assert!(local.local_page(&f.active, 0).unwrap().is_none());

    // Verified alias hints boost authorized live cues without leaking into
    // the prompt text or affecting local literal search.
    let mut alias_ep = episode("alias-boost", 1, 200, |i| match i {
        21 => "投递地定在青屿，寄件人是周禾。".into(),
        11 => "周岚把包裹寄到了北川。".into(),
        _ => format!("背景对白{i}"),
    });
    alias_ep.snapshot.anchor.as_mut().unwrap().position_ms = 190_000;
    let mut alias_db = dawnsight_library::Database::open_in_memory().unwrap();
    alias_db
        .record_playback([("local", false, 0, 200_000)])
        .unwrap();
    let alias_hints = DialogueHints {
        cues: HashMap::new(),
        aliases: vec![AliasHint {
            id: 77,
            term: "周禾",
        }],
    };
    let boosted = WatchedOffer::prepare(
        &alias_ep.snapshot,
        &alias_ep.active,
        &alias_ep.turn().revision,
        WatchMode::Strict,
        alias_db.watched("local").unwrap(),
        &WatchedQuery::ask("阿禾最后把包裹寄到了哪里？"),
        &alias_hints,
    )
    .unwrap();
    assert_eq!(boosted.hint_ids().collect::<Vec<_>>(), [HintRef::Alias(77)]);
    assert!(boosted.prompt().contains("投递地定在青屿，寄件人是周禾。"));
    let local_alias = WatchedOffer::prepare(
        &alias_ep.snapshot,
        &alias_ep.active,
        &alias_ep.turn().revision,
        WatchMode::Strict,
        alias_db.watched("local").unwrap(),
        &WatchedQuery::local("阿禾").unwrap(),
        &alias_hints,
    )
    .unwrap();
    assert_eq!(local_alias.hint_ids().count(), 0);
    assert!(local_alias
        .local_page(&alias_ep.active, 0)
        .unwrap()
        .is_none());
}

#[test]
fn explicit_phrases_distinguish_word_order_without_authorizing_hidden_or_partial_lines() {
    let mut f = episode("phrase-order", 1, 1200, |i| match i {
        0 => "Blue Station 未看".into(),
        2 => "Blue Station 已看".into(),
        8 => "Blue Station 跨界".into(),
        12 => "甲乙丙丁".into(),
        1198 => "Blue Station 后续".into(),
        _ => format!("Station Blue 乙丙丁甲乙丙 {i}"),
    });
    f.snapshot.anchor.as_mut().unwrap().position_ms = 1_197_000;
    let ask = |q| offer(&f, q, WatchMode::Strict, &[(1000, 8500), (9000, 1_200_000)]).prompt();
    assert!(!ask("Blue Station").contains("Blue Station 已看"));
    for q in [
        "「blue STATION」和“甲乙丙丁”",
        r#""blue station"和「甲乙丙丁」"#,
    ] {
        let prompt = ask(q);
        assert_eq!(cues(&prompt).len(), 96);
        assert!(prompt.contains("Blue Station 已看"));
        assert!(cues(&prompt).iter().any(|c| c["quote"] == "甲乙丙丁"));
        assert!(!prompt.contains("未看") && !prompt.contains("跨界") && !prompt.contains("后续"));
    }
    assert!(!ask("「Blue Station").contains("Blue Station 已看"));
}

// The comparison uses identical files, query terms and budgets. Each step
// adds one signal. The hint map represents a desktop-verified witness.
#[test]
fn watched_retrieval_comparison() {
    let f = episode("comparison", 1, 1200, |i| match i {
        10 => "Blue Station 跳过".into(),
        240 => "门铃响了。".into(),
        250 => "Blue Station 开放".into(),
        260 => "等我回来。".into(),
        270 => "北海公园。".into(),
        _ => format!("Station Blue {i}"),
    });
    let mut db = dawnsight_library::Database::open_in_memory().unwrap();
    db.record_playback([("local", false, 220_000, 1_200_000)])
        .unwrap();
    let cases = [
        ("小林知情了吗", "门铃响了。"),
        ("「Blue Station」", "Blue Station 开放"),
        ("谁在告别", "等我回来。"),
        ("北海公园在哪", "北海公园。"),
    ];
    for (step, expected) in [1, 2, 3, 4].into_iter().enumerate() {
        let mut times = vec![];
        let mut recalled = 0;
        let mut total = 0;
        for (q, target) in cases {
            let mut hints = DialogueHints::default();
            if step >= 1 && q.contains("小林") {
                hints
                    .cues
                    .insert((240_000, 240_800, "门铃响了。"), HintRef::Witness(7));
            }
            let question = if step < 2 {
                q.replace(['「', '」'], "")
            } else {
                q.to_owned()
            };
            let mut result = vec![];
            for _ in 0..5 {
                let start = std::time::Instant::now();
                let mut coverage = db.watched("local").unwrap();
                if step >= 3 && q == "谁在告别" {
                    coverage = coverage.within(230_000, 290_000);
                }
                let prompt = WatchedOffer::prepare(
                    &f.snapshot,
                    &f.active,
                    &f.turn().revision,
                    WatchMode::Strict,
                    coverage,
                    &WatchedQuery::ask(&question),
                    &hints,
                )
                .unwrap()
                .prompt();
                times.push(start.elapsed().as_micros());
                assert!(!prompt.contains("跳过"));
                result = cues(&prompt);
            }
            total += result.len();
            recalled += usize::from(result.iter().any(|c| c["quote"] == target));
        }
        times.sort_unstable();
        eprintln!(
            "step={step} hits={recalled}/4 other={}/{} median_us={}",
            total - recalled,
            total,
            times[times.len() / 2]
        );
        assert_eq!(recalled, expected);
    }
}

// Time the lookup stage only, with the live track already parsed. The
// indexed branch is diagnostic: never use its pre-coverage result cap
// to choose evidence for an actual watched question.
fn compare_lookup(indexed: bool) {
    use dawnsight_library::{Database, StorySpoilerScope, SubtitleCueInput};
    let f = episode(
        if indexed { "fts-lookup" } else { "live-lookup" },
        1,
        1200,
        |i| match i {
            0..=219 => format!("蓝色车票 {i}"),
            240 => "蓝色车票 目标".into(),
            250 => "白色行李 目标".into(),
            _ => format!("背景台词 {i}"),
        },
    );
    let live = f.turn().cues().unwrap();
    let mut db = Database::open_in_memory().unwrap();
    db.record_playback([("local", false, 220_000, 1_200_000)])
        .unwrap();
    let coverage = db.watched("local").unwrap();
    if indexed {
        let rows = live
            .iter()
            .map(|c| SubtitleCueInput {
                cue_index: c.index,
                start_ms: c.start_ms,
                end_ms: c.end_ms,
                text: c.text.clone(),
            })
            .collect::<Vec<_>>();
        db.sync_episode_subtitle_index("series", 1, 1, "sidecar:episode.srt", "v1:test", &rows)
            .unwrap();
    }
    for phrase in ["白色行李", "蓝色车票"] {
        let mut times = Vec::new();
        for _ in 0..21 {
            let start = std::time::Instant::now();
            let results = if indexed {
                db.repository()
                    .search_series_subtitles(
                        "series",
                        phrase,
                        StorySpoilerScope::UpToAnchor {
                            season: 1,
                            episode: 1,
                            position_ms: 1_200_000,
                        },
                        200,
                    )
                    .unwrap()
                    .into_iter()
                    .filter(|h| coverage.covers(h.start_ms, h.end_ms))
                    .filter(|h| {
                        live.iter().any(|c| {
                            c.index == h.cue_index
                                && c.start_ms == h.start_ms
                                && c.end_ms == h.end_ms
                                && c.text == h.text
                        })
                    })
                    .map(|h| h.start_ms)
                    .collect::<Vec<_>>()
            } else {
                live.iter()
                    .filter(|c| {
                        coverage.covers(c.start_ms, c.end_ms)
                            && c.text.to_lowercase().contains(phrase)
                    })
                    .map(|c| c.start_ms)
                    .collect::<Vec<_>>()
            };
            times.push(start.elapsed().as_micros());
            match (phrase, indexed) {
                ("蓝色车票", true) => assert!(results.is_empty()),
                ("蓝色车票", false) => assert_eq!(results, [240_000]),
                _ => assert_eq!(results, [250_000]),
            }
        }
        times.sort_unstable();
        eprintln!(
            "lookup indexed={indexed} phrase={phrase} median_us={}",
            times[10]
        );
    }
}

#[test]
fn watched_lookup_scan() {
    compare_lookup(false);
}

#[test]
fn watched_lookup_fts() {
    compare_lookup(true);
}

#[test]
fn local_pages_keep_identical_quotes_in_distinct_episodes_without_repeating_or_skipping() {
    let files =
        [3, 4, 7, 9].map(|n| episode(&format!("page-{n}"), n, n as usize, |_| "同一句".into()));
    let series = || {
        SeriesOffer::new(
            (1, 9),
            files
                .iter()
                .map(|f| {
                    let ep = f.snapshot.anchor.as_ref().unwrap().episode.unwrap();
                    (
                        (1, ep),
                        local(f, "同一句|同一", WatchMode::Strict, &[(0, 10000)]),
                    )
                })
                .collect(),
        )
        .unwrap()
    };
    assert_eq!(series().local_count(), 23);
    let mut unique = HashSet::new();
    for (n, expected) in [6, 6, 6, 5].into_iter().enumerate() {
        let (preview, plan) = series().local_page(n).unwrap().unwrap();
        let ranges = plan.recheck(None).unwrap();
        assert_eq!(preview.segments.len(), expected);
        assert_eq!(ranges.len(), expected);
        assert!(plan.recheck(Some(expected)).is_err());
        if n == 1 {
            assert_eq!(
                ranges.iter().map(|((_, ep), _, _)| *ep).collect::<Vec<_>>(),
                [3, 4, 7, 7, 9, 9]
            );
        }
        for range in ranges {
            assert!(unique.insert(range));
        }
    }
    assert_eq!(unique.len(), 23);
    assert!(series().local_page(4).is_err());
    assert!(series().local_page(usize::MAX).is_err());
}

#[test]
fn single_page_navigation_is_stable_filters_first_and_reissues_the_plan() {
    let f = episode("page-single", 1, 15, |i| format!("台词{i}"));
    let find = || local(&f, "台词", WatchMode::Strict, &[(0, 3800), (5000, 14999)]);
    assert_eq!(find().local_count(), 14);
    let page = |n| find().local_page(&f.active, n).unwrap().unwrap();
    let (first, a) = page(0);
    let (_, b) = page(1);
    let (_, c) = page(2);
    let (again, d) = page(0);
    assert_ne!(first.id, again.id);
    assert_eq!(
        a.recheck(&f.active, None).unwrap(),
        d.recheck(&f.active, None).unwrap()
    );
    let starts = |p: &ReplayPlan| {
        p.recheck(&f.active, None)
            .unwrap()
            .into_iter()
            .map(|r| r.0)
            .collect::<Vec<_>>()
    };
    assert_eq!(starts(&a), [9000, 10000, 11000, 12000, 13000, 14000]);
    assert_eq!(starts(&b), [2000, 3000, 5000, 6000, 7000, 8000]);
    assert_eq!(starts(&c), [0, 1000]);
    assert!(find().local_page(&f.active, 3).is_err());
    assert!(offer(&f, "台词", WatchMode::Strict, &[(0, 15000)])
        .local_page(&f.active, 0)
        .is_err());
}

#[test]
fn catalog_binds_only_this_turns_whole_seen_dialogue_and_revalidates_the_original() {
    let mut f = episode("supplement", 1, 150, |i| format!("line-{i}！"));
    f.snapshot.anchor.as_mut().unwrap().position_ms = 149000;
    let prepare = || offer(&f, "无关", WatchMode::Strict, &[(0, 1700), (3000, 150000)]);
    let mut first = prepare();
    let initial = cues(&first.prompt());
    assert_eq!(initial.len(), 96);
    let path = first.catalog().unwrap().write(&f.dir).unwrap();
    assert!(first.catalog().is_err());
    let data = fs::read_to_string(&path).unwrap();
    for forbidden in [
        "line-1！",
        "line-2！",
        "line-149！",
        "episode.srt",
        "startMs",
        "mediaPath",
        "无关",
    ] {
        assert!(!data.contains(forbidden));
    }
    let catalog: Value = serde_json::from_str(&data).unwrap();
    let lines = catalog["lines"].as_array().unwrap();
    assert_eq!(lines.len(), 147);
    assert_eq!(lines.last().unwrap()["cue"], initial[95]);
    let extra = &lines[0]["cue"]["ref"];
    assert!(extra.as_str().unwrap().starts_with("w-"));
    let answer = json!({"refs":[extra]}).to_string();
    let mut second = prepare();
    second.catalog().unwrap();
    assert!(second.select(&f.active, &answer).is_err());
    let (preview, plan) = first.select(&f.active, &answer).unwrap().unwrap();
    assert_eq!(preview.replay.segments.len(), 1);
    assert_eq!(plan.recheck(&f.active, None).unwrap(), [(0, 800)]);
    fs::write(f.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(&f.active, None).is_err());
}

#[test]
fn interpreted_series_numbers_first_use_and_never_plays_prose() {
    let a = episode("interpreted-a", 1, 3, |i| format!("前集{i}"));
    let b = episode("interpreted-b", 2, 3, |i| format!("本集{i}"));
    let part = |f| offer(f, "为什么", WatchMode::Strict, &[(0, 3000)]);
    let series = SeriesOffer::new((1, 2), vec![((1, 1), part(&a)), ((1, 2), part(&b))]).unwrap();
    let lines = cues(&series.prompt());
    let current = &lines[5]["ref"];
    let earlier = &lines[1]["ref"];
    let response = json!({"interpretation":[
        {"text":"  可能与前集有关。 ","refs":[current,earlier]},
        {"text":"目前无法确认动机。","refs":[earlier,current]},
    ]});
    let (preview, plan) = series.select(&response.to_string()).unwrap().unwrap();
    let payload = serde_json::to_value(preview).unwrap();
    assert_eq!(
        payload["interpretation"],
        json!([
            {"text":"可能与前集有关。","sources":[1,2]},
            {"text":"目前无法确认动机。","sources":[2,1]},
        ])
    );
    assert_eq!(payload["segments"][0]["quote"], "本集2");
    assert_eq!(payload["segments"][1]["quote"], "前集1");
    assert_eq!(payload["totalMs"], 1600);
    assert_eq!(
        plan.recheck(None).unwrap(),
        [((1, 2), 2000, 2800), ((1, 1), 1000, 1800)]
    );
    assert_eq!(plan.recheck(Some(1)).unwrap(), [((1, 1), 1000, 1800)]);
    fs::write(a.dir.join("episode.srt"), "").unwrap();
    assert!(plan.recheck(None).is_err());
}

#[test]
fn interpretation_rejects_unbound_parts_and_bad_proof_as_a_unit() {
    let f = episode("invalid-explanation", 1, 8, |i| format!("台词{i}"));
    let prepare = || offer(&f, "为什么", WatchMode::Strict, &[(0, 8000)]);
    for n in 0..11 {
        let turn = prepare();
        let keys: Vec<_> = cues(&turn.prompt())
            .into_iter()
            .map(|l| l["ref"].clone())
            .collect();
        let valid = json!({"text":"解读","refs":[keys[0]]});
        let invalid = match n {
            0 => json!({"text":"未引用","refs":[]}),
            1 => json!({"text":"另一轮","refs":["foreign"]}),
            2 => json!({"text":"  ","refs":[keys[0]]}),
            3 => json!({"text":"越界","refs":keys[1..7]}),
            4 => json!({"text":"重复","refs":[keys[1],keys[1]]}),
            5 => json!({"text":"伪造卡片","refs":[keys[1]],"startMs":0}),
            6 => json!({"text":"伪造编号","refs":[keys[1]],"sources":[1]}),
            7 => json!({"text":"x".repeat(MAX_WATCHED_RESPONSE_BYTES),"refs":[keys[0]]}),
            8 => json!({"text":"a\u{202e}b","refs":[keys[0]]}),
            9 => json!({"text":"注入","refs":[keys[1]],"mediaPath":"fake"}),
            _ => json!({"text":"缺少来源"}),
        };
        let response = json!({"interpretation":[valid,invalid]});
        assert!(
            turn.select(&f.active, &response.to_string()).is_err(),
            "case {n}"
        );
    }
    for bad in [
        json!({"interpretation":[]}),
        json!({"refs":[],"interpretation":[]}),
        json!({"refs":[],"text":"无依据"}),
    ] {
        assert!(prepare().select(&f.active, &bad.to_string()).is_err());
    }
    let turn = prepare();
    let key = cues(&turn.prompt())[0]["ref"].clone();
    fs::write(f.dir.join("episode.srt"), "").unwrap();
    let response = json!({"interpretation":[{"text":"解读","refs":[key]}]});
    assert!(turn.select(&f.active, &response.to_string()).is_err());
}

#[test]
#[ignore = "requires ffmpeg with lavfi and libx264"]
fn visual_watched_agent_can_follow_supplemental_refs_across_episodes_only_while_live() {
    let a = episode("agent-frame-a", 1, 110, |i| format!("背景台词{i}"));
    let mut b = episode("agent-frame-b", 2, 5, |i| format!("当前台词{i}"));
    b.snapshot.anchor.as_mut().unwrap().position_ms = 3000;
    for (fixture, color) in [(&a, "red"), (&b, "blue")] {
        assert!(std::process::Command::new("ffmpeg")
            .args([
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                &format!("color={color}:size=160x90:rate=10"),
                "-t",
                "110",
                "-g",
                "10",
                "-c:v",
                "libx264",
                "-threads",
                "1"
            ])
            .arg(fixture.dir.join("episode.mkv"))
            .status()
            .unwrap()
            .success());
    }
    let first = offer(&a, "问", WatchMode::Strict, &[(0, 110000)]);
    let second = offer(&b, "问", WatchMode::Strict, &[(0, 800), (2000, 5000)]);
    let mut turn = SeriesOffer::new((1, 2), vec![((1, 1), first), ((1, 2), second)]).unwrap();
    assert!(!turn.prompt().contains("dawnsight_watched_frame"));
    let prompt = turn.question_prompt(true);
    assert!(prompt.contains("dawnsight_watched_frame"));
    let catalog = turn.catalog().unwrap();
    let mut all = Vec::new();
    for offset in (0..110).step_by(24) {
        let result = catalog
            .lookup(
                TOOL_SEARCH_WATCHED,
                json!({"episode":1,"limit":24,"offset":offset}),
            )
            .unwrap();
        all.extend(result["cues"].as_array().unwrap().clone());
    }
    let old = &all
        .iter()
        .find(|c| !prompt.contains(c["ref"].as_str().unwrap()))
        .unwrap()["ref"];
    let visible = catalog
        .lookup(TOOL_SEARCH_WATCHED, json!({"episode":2}))
        .unwrap();
    let cues = visible["cues"].as_array().unwrap();
    assert_eq!(cues.len(), 2);
    assert_eq!(cues[1]["quote"], "当前台词2");
    let here = &cues[1]["ref"];
    let read = |key: &Value, position: &str| {
        serde_json::from_value::<FrameRequest>(json!({"ref":key,"position":position})).unwrap()
    };
    let before = read(old, "early");
    let after = read(here, "late");
    assert!(turn
        .frame(&read(&json!("forged"), "middle"), |_, _, _| true, || false)
        .is_none());
    assert!(turn.frame(&before, |_, _, _| false, || false).is_none());
    assert!(turn.frame(&after, |_, _, _| true, || true).is_none());
    let calls = std::cell::Cell::new(0);
    assert!(turn
        .frame(
            &before,
            |_, _, _| {
                calls.set(calls.get() + 1);
                calls.get() == 1
            },
            || false
        )
        .is_none());
    assert_eq!(calls.get(), 2);
    let red = turn
        .frame(&before, |file, _, _| file == &a.turn().revision, || false)
        .unwrap();
    let blue = turn
        .frame(
            &after,
            |file, x, y| file == &b.turn().revision && (x, y) == (2000, 2800),
            || false,
        )
        .unwrap();
    assert_ne!(red, blue);
    let response = json!({"refs":[here,old,cues[0]["ref"]]}).to_string();
    let (answer, plan) = turn.select(&response).unwrap().unwrap();
    let preview = serde_json::to_value(answer).unwrap();
    assert_eq!(preview["segments"][0]["visual"], true);
    assert_eq!(preview["segments"][1]["visual"], true);
    assert!(preview["segments"][2].get("visual").is_none());
    assert_eq!(plan.recheck(Some(0)).unwrap(), [((1, 2), 2000, 2800)]);
    assert_eq!(plan.recheck(Some(1)).unwrap()[0].0, (1, 1));
    fs::write(a.dir.join("episode.srt"), "changed").unwrap();
    assert!(plan.recheck(None).is_err());
}

#[test]
fn watched_frame_hits_still_require_current_coverage_track_and_file() {
    let f = episode("watched-repeat", 1, 1, |_| "原始台词".into());
    let mut turn = offer(&f, "问", WatchMode::Strict, &[(0, 800)]);
    let key = cues(&turn.prompt())[0]["ref"].clone();
    let read = |position| {
        serde_json::from_value::<FrameRequest>(json!({"ref":key,"position":position})).unwrap()
    };
    let middle = read("middle");
    let live = |_: &FileRevision, start, end| (start, end) == (0, 800);
    let decode = |_: &std::path::Path, at, end| {
        assert_eq!((at, end), (400, 800));
        Some(vec![1, 2, 3])
    };
    let miss = |_: &std::path::Path, _, _| None;
    let first = turn.frame_with(&middle, live, || false, decode).unwrap();
    assert_eq!(turn.frame_with(&middle, live, || false, miss), Some(first));
    assert!(turn
        .frame_with(&read("late"), live, || false, miss)
        .is_none());
    assert!(turn.frame_with(&middle, live, || true, miss).is_none());
    let calls = std::cell::Cell::new(0);
    assert!(turn
        .frame_with(
            &middle,
            |_, _, _| {
                calls.set(calls.get() + 1);
                calls.get() == 1
            },
            || false,
            miss
        )
        .is_none());
    assert_eq!(calls.get(), 2);
    assert!(turn.frame_with(&middle, live, || false, miss).is_none());
    assert!(turn.frame_with(&middle, live, || false, decode).is_some());
    let track = f.dir.join("episode.srt");
    let original = fs::read(&track).unwrap();
    fs::write(&track, "1\n00:00:00,000 --> 00:00:00,800\n替换\n").unwrap();
    assert!(turn.frame_with(&middle, live, || false, miss).is_none());
    fs::write(&track, original).unwrap();
    assert!(turn.frame_with(&middle, live, || false, decode).is_some());
    fs::write(f.dir.join("episode.mkv"), "changed media").unwrap();
    assert!(turn.frame_with(&middle, live, || false, miss).is_none());
}
