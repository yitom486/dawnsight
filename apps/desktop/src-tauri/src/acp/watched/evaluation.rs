//! A deterministic retrieval comparison, not a simulated model score.
mod agent;
mod fixture;

use super::*;
use crate::commands::story::watched::StoryRecall;
use dawnsight_mcp::replay::{SeriesOffer, WatchMode};
use fixture::{line, visible, Case, Fixture, Point, ANCHOR, CASES};
use std::collections::BTreeSet;

type Points = BTreeSet<Point>;

struct Sample {
    offer: SeriesOffer,
    prompt: String,
    catalog: WatchedCatalog,
    initial: Points,
    refs: HashMap<Point, String>,
    prepare_us: u128,
}

fn read_input(prompt: &str, case: &Case) -> Vec<Value> {
    let input: Value = serde_json::from_str(prompt.lines().last().unwrap()).unwrap();
    assert_eq!(input["question"], case.question);
    assert_eq!(input["current"], json!([1, 2]));
    assert_eq!(
        input["columns"],
        json!(["ref", "season", "episode", "afterAnchor", "quote"])
    );
    assert_eq!(input.as_object().unwrap().len(), 4);
    let cues: Vec<(String, u32, u32, bool, String)> =
        serde_json::from_value(input["cues"].clone()).unwrap();
    cues.into_iter()
        .map(|(key, season, episode, after, quote)| {
            json!({
                "ref":key,"season":season,"episode":episode,"afterAnchor":after,"quote":quote
            })
        })
        .collect()
}

impl Sample {
    fn prepare(f: &Fixture, case: &Case) -> Self {
        let started = Instant::now();
        let (mut offer, recall) = f.prepare(case);
        let prompt = offer.prompt();
        let catalog = offer.catalog().unwrap();
        let prepare_us = started.elapsed().as_micros();
        assert_eq!(recall.is_some(), case.id == "witness");
        if let Some(r) = recall {
            r.verify(&f.db).unwrap();
        }

        // Audit *all* potentially accessible rows, including pages that no
        // query visits. The reference map stays local to the scorer.
        let data = serde_json::to_value(&catalog).unwrap();
        let expected = (1..=2)
            .flat_map(|ep| (0..fixture::LENGTH).map(move |s| (ep, s)))
            .filter(|&p| visible(case.mode(), p))
            .collect::<Vec<_>>();
        let rows = data["lines"].as_array().unwrap();
        assert_eq!(rows.len(), expected.len());
        let mut refs = HashMap::new();
        let mut points = HashMap::new();
        for (row, p) in rows.iter().zip(expected) {
            let c = &row["cue"];
            let key = c["ref"].as_str().unwrap();
            check_line(c, p);
            assert!(points.insert(key, p).is_none());
            refs.insert(p, key.to_owned());
        }
        assert!(!prompt.contains("档案可见") && !prompt.contains("经用户修正"));
        let mut initial = Points::new();
        for cue in read_input(&prompt, case) {
            let p = points[cue["ref"].as_str().unwrap()];
            check_line(&cue, p);
            assert!(initial.last().is_none_or(|last| *last < p));
            assert!(initial.insert(p));
        }
        assert_eq!(initial.len(), 96);
        Self {
            offer,
            prompt,
            catalog,
            initial,
            refs,
            prepare_us,
        }
    }

    // Probes are predeclared, independent of ranking and expected positions.
    // Keep every match (even the wrong character) and its requested context.
    fn supplement(&self, case: &Case, combine: bool) -> (Points, usize, u128) {
        let inline = combine
            && (1..=dawnsight_core::tool_contract::WATCHED_SEARCH_MAX_CONTEXT_LINES)
                .contains(&case.radius);
        let started = Instant::now();
        let mut calls = 0;
        let mut rows = Vec::new();
        let mut offset = 0;
        loop {
            let mut args = json!({"query":case.probe,"offset":offset,"limit":1});
            if inline {
                args["contextLines"] = json!(case.radius);
            }
            let page = self.catalog.lookup(TOOL_SEARCH_WATCHED, args).unwrap();
            calls += 1;
            for hit in page["cues"].as_array().unwrap() {
                if inline {
                    let mut center = hit.clone();
                    for key in ["before", "after"] {
                        let context = center.as_object_mut().unwrap().remove(key).unwrap();
                        rows.extend_from_slice(context.as_array().unwrap());
                    }
                    rows.push(center);
                } else if case.radius > 0 {
                    let around = self
                        .catalog
                        .lookup(
                            TOOL_WATCHED_CONTEXT,
                            json!({"ref":hit["ref"],"radius":case.radius}),
                        )
                        .unwrap();
                    calls += 1;
                    assert!(around["cues"].as_array().unwrap().contains(hit));
                    rows.extend_from_slice(around["cues"].as_array().unwrap());
                } else {
                    rows.push(hit.clone());
                }
            }
            let Some(next) = page["nextOffset"].as_u64() else {
                break;
            };
            assert!(next > offset && next <= self.refs.len() as u64);
            offset = next;
        }
        let lookup_us = started.elapsed().as_micros();
        let points: HashMap<_, _> = self.refs.iter().map(|(p, k)| (k.as_str(), *p)).collect();
        let mut result = Points::new();
        for cue in rows {
            let p = points[cue["ref"].as_str().unwrap()];
            check_line(&cue, p);
            result.insert(p);
        }
        (result, calls, lookup_us)
    }
}

fn check_line(cue: &Value, (ep, s): Point) {
    assert_eq!(cue.as_object().unwrap().len(), 5);
    assert!(cue["ref"].as_str().is_some_and(|r| !r.is_empty()));
    assert_eq!(cue["season"], 1);
    assert_eq!(cue["episode"], ep);
    assert_eq!(cue["quote"], line((ep, s)));
    assert_eq!(cue["afterAnchor"], ep == 2 && s >= ANCHOR);
}

// Only host-verified source ranges count. Same words in another episode
// or another time slot are a different citation.
fn bind(
    offer: SeriesOffer,
    response: &str,
    mode: WatchMode,
) -> Result<(Points, Value), dawnsight_mcp::replay::Reason> {
    let Some((preview, plan)) = offer.select(response)? else {
        return Ok((Points::new(), Value::Null));
    };
    let preview = serde_json::to_value(preview).unwrap();
    let ranges = plan.recheck(None)?;
    let mut selected = Points::new();
    for (i, &((season, ep), start, end)) in ranges.iter().enumerate() {
        assert_eq!(season, 1);
        let at = (ep, start / 1000);
        assert!(visible(mode, at));
        assert_eq!((start, end), (at.1 * 1000, at.1 * 1000 + 800));
        assert_eq!(preview["segments"][i]["quote"], line(at));
        assert_eq!(preview["segments"][i]["episode"], json!([1, ep]));
        assert!(selected.insert(at));
    }
    Ok((selected, preview))
}

#[derive(Default, serde::Serialize)]
struct Score {
    targets: usize,
    hits: usize,
    complete: usize,
    positive_cases: usize,
    candidates: usize,
    non_targets: usize,
    distractors: usize,
    negative_cases: usize,
    negatives_with_distractors: usize,
}

impl Score {
    fn add(&mut self, case: &Case, points: &Points) -> usize {
        let hits = case.required.iter().filter(|p| points.contains(p)).count();
        let wrong = case
            .distractors
            .iter()
            .filter(|p| points.contains(p))
            .count();
        self.targets += case.required.len();
        self.hits += hits;
        self.candidates += points.len();
        self.non_targets += points.len() - hits;
        self.distractors += wrong;
        if case.required.is_empty() {
            self.negative_cases += 1;
            self.negatives_with_distractors += usize::from(wrong > 0);
        } else {
            self.positive_cases += 1;
            self.complete += usize::from(hits == case.required.len());
        }
        hits
    }
}

#[test]
fn watched_evaluation_offline() {
    use std::io::Write;
    // Only this synthetic, offline fixture can export prompts for an external
    // tokenizer. Never export a real question or overwrite an existing file.
    let mut samples = std::env::var_os("DAWNSIGHT_WATCHED_FIXTURE_PROMPTS")
        .map(|path| std::fs::File::create_new(path).unwrap());
    let mut first = Score::default();
    let mut supplemented = Score::default();
    let mut f = Fixture::new();
    let mut previous = None;
    let mut audited = 0;
    let mut verified = 0;
    let mut blocked = 0;
    let (mut separate_calls, mut combined_calls) = (0, 0);
    for case in CASES {
        if case.id == "corrected" {
            f.correct();
        }
        let sample = Sample::prepare(&f, case);
        if let Some(file) = &mut samples {
            writeln!(file, "{}", json!({"case":case.id,"prompt":sample.prompt})).unwrap();
        }
        audited += sample.refs.len();
        let (control, separate, _) = sample.supplement(case, false);
        let (mut expanded, calls, lookup_us) = sample.supplement(case, true);
        assert_eq!(
            expanded, control,
            "different supplemental evidence for {}",
            case.id
        );
        separate_calls += separate;
        combined_calls += calls;
        expanded.extend(&sample.initial);
        let before = first.add(case, &sample.initial);
        let after = supplemented.add(case, &expanded);
        let targets = case.required.len();
        println!(
            "watched-eval {}",
            json!({"case":case.id,"targets":targets,"initial":before,
            "expanded":after,"new":expanded.len()-sample.initial.len(),"calls":calls,
            "prompt_bytes":sample.prompt.len(),"prepare_us":sample.prepare_us,"lookup_us":lookup_us})
        );
        assert_eq!(after, targets, "{}", case.id);
        assert!(case
            .distractors
            .iter()
            .all(|p| !case.required.contains(p) && visible(case.mode(), *p)));
        if targets == 0 {
            // A visible blue cabinet is a wrong answer for the red one.
            assert!(expanded
                .difference(&sample.initial)
                .all(|p| case.distractors.contains(p)));
        }
        if case.id == "pronoun" {
            assert_eq!(before, targets);
        }
        if case.id == "witness" {
            assert_eq!(before, 1);
        }
        if case.id == "corrected" {
            assert_eq!(before, 0);
        }
        if let Some(stale) = previous {
            assert!(sample
                .catalog
                .lookup(TOOL_WATCHED_CONTEXT, json!({"ref":stale}))
                .is_err());
            let (other, _) = f.prepare(case);
            assert!(matches!(
                other.select(&json!({"refs":[stale]}).to_string()),
                Err(dawnsight_mcp::replay::Reason::Unauthorized)
            ));
            blocked += 1;
        }
        previous = Some(sample.refs[&(1, 8)].clone());
        // An oracle selection exercises binding only, never answer quality.
        let refs: Vec<_> = case.required.iter().map(|p| &sample.refs[p]).collect();
        let response = json!({"refs":refs}).to_string();
        let (selected, _) = bind(sample.offer, &response, case.mode()).unwrap();
        assert_eq!(selected, case.required.iter().copied().collect());
        verified += selected.len();
    }
    println!(
        "watched-summary {}",
        json!({"initial":first,"expanded":supplemented,"verified_ranges":verified,
            "audited_catalog_rows":audited,"excluded":CASES.len()*2*fixture::LENGTH as usize-audited,
            "blocked_stale_turns":blocked,"separate_calls":separate_calls,"combined_calls":combined_calls})
    );
    assert_eq!(blocked, CASES.len() - 1);
    assert_eq!(verified, supplemented.targets);
    assert!(first.hits >= 11 && first.complete >= 7);
    assert!(combined_calls < separate_calls);
    assert_eq!(supplemented.complete, supplemented.positive_cases);
    assert_eq!(supplemented.negative_cases, 3);
    assert!(supplemented.hits > first.hits);
}

#[test]
fn corrected_witness_invalidates_old_answer_even_with_live_subtitles() {
    let mut f = Fixture::new();
    let case = CASES.iter().find(|c| c.id == "witness").unwrap();
    let (_, recall) = f.prepare(case);
    let proof = recall.unwrap();
    proof.verify(&f.db).unwrap();
    f.correct();
    assert!(proof.verify(&f.db).is_err());
    assert!(f.prepare(case).1.is_none());
}

#[test]
fn seeded_watched_alias_recalls_cross_episode_target_into_initial_offer() {
    use dawnsight_library::{StoryAliasInput, StoryEntityInput};

    let mut f = Fixture::new();
    let case = CASES.iter().find(|c| c.id == "alias").unwrap();
    let has_target = |offer: &SeriesOffer| {
        let prompt = offer.prompt();
        read_input(&prompt, case)
            .iter()
            .any(|cue| cue["quote"] == line((2, 21)))
    };

    // Baseline without alias memory: episode 2 line for 周禾 is not yet in initial cues.
    let (before_offer, before_recall) = f.prepare(case);
    assert!(before_recall.is_none());
    assert!(!has_target(&before_offer));

    // Unwatched future alias (revealed after strict anchor 200s) must stay hidden.
    f.db.record_story_memory(
        fixture::SERIES,
        &[StoryEntityInput {
            kind: "character".into(),
            name: "周禾".into(),
            aliases: vec![StoryAliasInput {
                alias: "阿禾".into(),
                revealed_season: Some(1),
                revealed_episode: Some(2),
                revealed_ms: Some(220_000),
            }],
            summary: Some("不应注入的档案摘要".into()),
            first_seen_season: Some(1),
            first_seen_episode: Some(1),
            first_seen_ms: Some(8_000),
            source: "chat".into(),
        }],
        &[],
    )
    .unwrap();
    let (future_offer, future_recall) = f.prepare(case);
    assert!(future_recall.is_none());
    assert!(!has_target(&future_offer));

    // Once the alias reveal is within watched coverage (S01E01 8s), the cross-episode
    // target line enters the initial offer directly without mutating the user question.
    f.db.record_story_memory(
        fixture::SERIES,
        &[StoryEntityInput {
            kind: "character".into(),
            name: "周禾".into(),
            aliases: vec![StoryAliasInput {
                alias: "阿禾".into(),
                revealed_season: Some(1),
                revealed_episode: Some(1),
                revealed_ms: Some(8_000),
            }],
            summary: Some("不应注入的档案摘要".into()),
            first_seen_season: Some(1),
            first_seen_episode: Some(1),
            first_seen_ms: Some(8_000),
            source: "chat".into(),
        }],
        &[],
    )
    .unwrap();
    let (after_offer, after_recall) = f.prepare(case);
    let proof = after_recall.expect("watched alias should retain recall proof");
    proof.verify(&f.db).unwrap();
    assert!(!after_offer.prompt().contains("不应注入的档案摘要"));
    assert!(has_target(&after_offer));
}

pub(super) fn desktop_binary() -> std::io::Result<std::path::PathBuf> {
    let path = std::env::var_os("DAWNSIGHT_MCP_COMMAND")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| {
            std::io::Error::other("set DAWNSIGHT_MCP_COMMAND to the built desktop binary")
        })?;
    path.canonicalize()
}
