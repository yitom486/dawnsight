//! Opt-in only. Preserve the desktop's normal permissions, cancellation,
//! timeout, tool policy and model prompt. Never install an auto-approver.
use super::*;
use std::{env, fs::OpenOptions, io::Write};

fn grade(case: &Case, selected: &Points, initial: &Points) -> Value {
    let relevant = case
        .required
        .iter()
        .filter(|p| selected.contains(p))
        .count();
    json!({
        "required":case.required.len(),
        "matched":relevant,
        "missing":case.required.len()-relevant,
        "extra":selected.len()-relevant,
        "distractors":case.distractors.iter().filter(|p|selected.contains(p)).count(),
        "outside_initial":selected.difference(initial).count(),
        "exact":relevant==case.required.len() && selected.len()==relevant,
        "abstained":selected.is_empty(),
    })
}

#[test]
fn valid_proof_is_not_a_correct_answer() {
    let case = CASES.iter().find(|c| c.id == "repeated").unwrap();
    let fixture = Fixture::new();
    let sample = Sample::prepare(&fixture, case);
    let wrong = sample.refs[&(1, 46)].clone();
    let (points, _) = bind(
        sample.offer,
        &json!({"refs":[wrong]}).to_string(),
        case.mode(),
    )
    .unwrap();
    let score = grade(case, &points, &sample.initial);
    assert_eq!(score["distractors"], 1);
    assert_eq!(score["missing"], 2);
    assert_eq!(score["exact"], false);
    let negative = CASES.iter().find(|c| c.id == "partial").unwrap();
    assert_eq!(
        grade(negative, &Points::new(), &sample.initial)["exact"],
        true
    );
    assert_eq!(
        grade(negative, &Points::from([(2, 42)]), &sample.initial)["exact"],
        false
    );
}

#[test]
#[ignore = "explicitly authorized Codex evaluation only, consumes model quota"]
fn watched_evaluation_agent() {
    let count = match env::var("DAWNSIGHT_WATCHED_EVAL").as_deref() {
        Ok("3") => 3,
        Ok("12") => CASES.len(),
        _ => panic!("select 3 or 12 questions explicitly"),
    };
    desktop_binary().unwrap();
    let profiles: AgentProfilesHint = serde_json::from_value(json!({
        "activeProfileId":"codex",
        "profiles":[{"id":"codex","name":"Codex","kind":"Codex","command":"codex"}]
    }))
    .unwrap();
    let settings = AcpClientSettings {
        permission_mode: crate::acp::PermissionMode::Ask,
        vision_capable: false,
        model_id: env::var("DAWNSIGHT_WATCHED_MODEL").ok(),
        reasoning_effort: env::var("DAWNSIGHT_WATCHED_EFFORT").ok(),
        ..Default::default()
    };
    // Interpretation is untrusted text for manual review. Write only verified
    // answers to a new local file, never stdout, prompts, paths or raw errors.
    let path = env::var_os("DAWNSIGHT_WATCHED_REPORT").expect("choose a fresh JSONL file");
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut report = opts.open(path).unwrap();
    let turns = Arc::new(Turns::default());
    let mut f = Fixture::new();
    let mut invalid = 0;
    for case in &CASES[..count] {
        if case.id == "corrected" {
            f.correct();
        }
        let sample = Sample::prepare(&f, case);
        let lease = turns.begin_question(case.id.to_owned(), &profiles).unwrap();
        let start = Instant::now();
        let response = lease.ask(&profiles, &settings, sample.prompt, sample.catalog, None);
        let reads = lease.1.reads.lock().unwrap().clone();
        let mut result = json!({"fixture":env::var("DAWNSIGHT_EVAL_PEER").as_deref()==Ok("1"),"case":case.id,"tools":reads,"agent_ms":start.elapsed().as_millis(),
            "acp":lease.1.timing.report(),
            "model_requested":settings.model_id,"effort_requested":settings.reasoning_effort,"prepare_us":sample.prepare_us,
            "mode":if case.mode()==WatchMode::Strict {"strict"} else {"rewatch"},
            "initial_hits":case.required.iter().filter(|p|sample.initial.contains(p)).count()});
        match response {
            Err(e) => {
                result["transport_error"] = json!(e.code);
                writeln!(report, "{result}").unwrap();
                panic!("ACP stopped on {} ({:?})", case.id, e.code);
            }
            Ok(text) => match bind(sample.offer, &text, case.mode()) {
                Err(reason) => {
                    invalid += 1;
                    result["rejected"] = json!(reason);
                }
                Ok((selected, preview)) => {
                    lease.verified();
                    result["citation_score"] = grade(case, &selected, &sample.initial);
                    result["review"] = json!({"question":case.question,"rubric":case.review,
                        "required":case.required,"segments":preview["segments"],
                        "interpretation":preview["interpretation"]});
                }
            },
        }
        writeln!(report, "{result}").unwrap();
        drop(lease);
        println!(
            "watched-agent {} calls={} ms={} valid={}",
            case.id,
            reads.len(),
            result["agent_ms"],
            result.get("rejected").is_none()
        );
    }
    assert_eq!(invalid, 0, "some agent replies failed host verification");
}
