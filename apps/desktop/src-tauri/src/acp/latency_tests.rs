//! Offline timing probe. The raw ACP peer returns a fixed chunk immediately.
//! Never use a real model or the user's session registry in this test.
use super::{
    AcpClientSettings, AcpEvent, AcpService, AgentProfilesHint, PromptKind, SidecarEngine,
};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

pub(super) fn fixture_profiles(log: &std::path::Path) -> AgentProfilesHint {
    let script = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/config-acp-agent.mjs");
    let node = which::which("node").expect("Node fixture");
    serde_json::from_value(json!({
        "activeProfileId":"fixture", "profiles":[{
            "id":"fixture","name":"Fixture","kind":"Custom","command":node,
            "args":[script,log],"env":{}
        }]
    }))
    .unwrap()
}

pub(super) fn fixture_calls(log: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(log)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn isolated_chapter_only_configures_the_changed_effort() {
    use super::isolated::{IsolatedSession, IsolatedSessionSpec};
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("peer.jsonl");
    let profiles = fixture_profiles(&log);
    let spec = IsolatedSessionSpec {
        profiles: &profiles,
        profile_id: "fixture",
        workspace: dir.path(),
        mcp_servers: json!([]),
        code_mode: None,
        model_id: Some("fixture-model"),
        reasoning_effort: Some("low"),
    };
    let task = IsolatedSession::open(&spec, &mut |_| {}).unwrap();
    assert_eq!(
        task.prompt("fixture".into(), &mut |_| {}).unwrap(),
        "ENGINE_OK"
    );
    task.close();
    let calls = fixture_calls(&log);
    let changes: Vec<_> = calls
        .iter()
        .filter(|c| c["method"] == "session/set_config_option")
        .collect();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0]["params"]["configId"], "variant");
    assert_eq!(changes[0]["params"]["value"], "low");
}

#[test]
fn chat_first_answer_offline() {
    let rounds = std::env::var("DAWNSIGHT_ACP_BENCH_ROUNDS")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 100);
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    let mut writes = 0;
    for _ in 0..rounds {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("peer.jsonl");
        let profiles = fixture_profiles(&log);
        let service = AcpService::with_test_engine(SidecarEngine::new());
        for samples in [&mut cold, &mut warm] {
            let mut first = None;
            let mut finished = None;
            let mut chunks = String::new();
            let start = Instant::now();
            let result = service
                .prompt(
                    "fixture".into(),
                    Some(dir.path().to_string_lossy().into_owned()),
                    None,
                    vec![],
                    None,
                    AcpClientSettings {
                        model_id: Some("fixture-model".into()),
                        reasoning_effort: Some("high".into()),
                        ..Default::default()
                    },
                    profiles.clone(),
                    PromptKind::FreeChat,
                    |event| match event {
                        AcpEvent::AgentMessage { text } if !text.is_empty() => {
                            assert!(finished.is_none());
                            first.get_or_insert_with(|| start.elapsed());
                            chunks.push_str(&text);
                        }
                        AcpEvent::Finished { text, .. } => {
                            assert!(first.is_some());
                            assert!(finished.replace(start.elapsed()).is_none());
                            assert_eq!(text, chunks);
                        }
                        _ => {}
                    },
                )
                .unwrap();
            assert_eq!(result, "ENGINE_OK");
            assert_eq!(chunks, result);
            samples.push((first.unwrap(), finished.unwrap()));
        }
        service.close_session_for_shutdown();
        let calls = fixture_calls(&log);
        let count = |name: &str| calls.iter().filter(|c| c["method"] == name).count();
        assert_eq!(count("session/new"), 1);
        let prompts: Vec<_> = calls
            .iter()
            .filter(|call| call["method"] == "session/prompt")
            .map(|call| {
                call["params"]["prompt"][0]["text"]
                    .as_str()
                    .expect("prompt text")
            })
            .collect();
        let first = format!("{}\nfixture", dawnsight_mcp::CHAT_GENUI_GUIDANCE.trim_end());
        assert_eq!(prompts, [first.as_str(), "fixture"]);
        writes += count("session/set_config_option");
    }
    assert_eq!(writes, 0, "peer already confirmed both requested options");
    for (label, times) in [("cold", cold), ("warm", warm)] {
        let stats = |mut samples: Vec<Duration>| {
            samples.sort();
            [50, 95].map(|p| samples[(p * rounds).div_ceil(100) - 1].as_micros())
        };
        eprintln!(
            "offline ACP {label} n={rounds} first_us={:?} finished_us={:?} writes={writes}",
            stats(times.iter().map(|s| s.0).collect()),
            stats(times.iter().map(|s| s.1).collect())
        );
    }
}
