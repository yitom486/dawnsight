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
        question,
    )
    .unwrap()
}

fn cues(prompt: &str) -> Vec<Value> {
    let input: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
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
