//! Integration gate for the in-process `turnforge` ACP engine against local
//! deterministic protocol fixtures (no credentials, no network, no external
//! Bun `acp-engine` binary).

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use dawnsight_lib::acp::SidecarEngine;
use serde_json::{json, Value};

fn wait_notice(
    rx: &mpsc::Receiver<Value>,
    method: &str,
    predicate: impl Fn(&Value) -> bool,
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for {method}");
        let note = rx
            .recv_timeout(remaining)
            .expect("notification channel closed while waiting");
        if note.get("notification").and_then(Value::as_str) == Some(method)
            && predicate(note.get("params").unwrap_or(&Value::Null))
        {
            return note["params"].clone();
        }
    }
}

#[test]
fn custom_acp_fixture_covers_handshake_prompt_permission_elicitation_resume_and_av() {
    let workspace = tempfile::Builder::new()
        .prefix("dawnsight-native-acp-")
        .tempdir()
        .expect("workspace");
    let fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-acp-agent.mjs");
    let node = which::which("node").expect("node runtime for fixture");
    let log_path = workspace.path().join("fixture.ndjson");

    let engine = SidecarEngine::new();
    let ping = engine.call("ping", Value::Null).expect("ping");
    assert_eq!(ping["message"], "pong");

    let runtimes = engine
        .call("runtimes/list", Value::Null)
        .expect("runtimes/list");
    assert!(runtimes["runtimes"]
        .as_array()
        .expect("runtimes array")
        .iter()
        .any(|r| r["id"] == "codex-native"));

    let connect = |mode: &str| {
        engine
            .call(
                "client/connect",
                json!({
                    "runtime": "custom",
                    "workspaceRoot": workspace.path().to_string_lossy(),
                    "hostCapabilities": { "elicitation": { "form": true, "url": true } },
                    "customCommand": node.to_string_lossy(),
                    "customArgs": [
                        fixture.to_string_lossy(),
                        log_path.to_string_lossy(),
                        mode,
                    ],
                }),
            )
            .expect("client/connect")
    };

    assert_eq!(connect("native")["status"], "connected");

    // Invalid permissionMode must be rejected before opening.
    let bad_mode = engine.call("session/open", json!({ "permissionMode": "invalid" }));
    assert!(bad_mode.is_err(), "invalid permissionMode should error");

    let opened = engine
        .call(
            "session/open",
            json!({ "mcpServers": [], "codeMode": "off", "permissionMode": "manual" }),
        )
        .expect("session/open");
    assert_eq!(opened["restoreMethod"], "new");
    assert_eq!(opened["controls"]["steering"], "queue");
    let session_id = opened["sessionId"].as_str().expect("sessionId").to_string();
    assert!(opened["configOptions"]
        .as_array()
        .expect("configOptions")
        .iter()
        .any(|opt| opt["id"] == "model"));

    let caps = engine
        .call("session/capabilities", json!({ "sessionId": session_id }))
        .expect("session/capabilities");
    assert_eq!(caps["sessionId"], session_id);
    assert_eq!(caps["controls"], opened["controls"]);

    // 1. Standard prompt streaming.
    let (tx, rx) = mpsc::channel();
    engine.set_update_sink(tx);
    let reply = engine
        .call(
            "session/prompt",
            json!({ "sessionId": session_id, "promptText": "fixture ping", "timeoutMs": 5000 }),
        )
        .expect("prompt ping");
    assert_eq!(reply["result"]["stopReason"], "end_turn");
    wait_notice(&rx, "session/update", |p| {
        p.pointer("/update/content/text").and_then(Value::as_str) == Some("ENGINE_OK")
    });

    // 2. Permission request roundtrip + duplicate response rejected with -32007.
    let engine_perm = engine.clone();
    let sid_perm = session_id.clone();
    let perm_worker = std::thread::spawn(move || {
        engine_perm.call(
            "session/prompt",
            json!({ "sessionId": sid_perm, "promptText": "fixture approval", "timeoutMs": 10000 }),
        )
    });
    let perm_req = wait_notice(&rx, "permission/request", |_| true);
    assert_eq!(perm_req["sessionId"], session_id);
    let decision = json!({
        "requestId": perm_req["requestId"],
        "outcome": { "outcome": "selected", "optionId": "no" },
    });
    engine
        .call("permission/respond", decision.clone())
        .expect("permission/respond");
    let perm_reply = perm_worker
        .join()
        .expect("perm thread")
        .expect("perm prompt");
    assert_eq!(perm_reply["result"]["stopReason"], "end_turn");
    wait_notice(&rx, "session/update", |p| {
        p.pointer("/update/content/text").and_then(Value::as_str) == Some("DECISION:no")
    });
    let dup = engine
        .call("permission/respond", decision)
        .expect_err("duplicate permission response must fail");
    assert!(
        dup.details.as_deref().is_some_and(|d| d.contains("-32007")),
        "expected -32007 in details, got {:?}",
        dup.details
    );

    // 3. Form elicitation roundtrip.
    let engine_form = engine.clone();
    let sid_form = session_id.clone();
    let form_worker = std::thread::spawn(move || {
        engine_form.call(
            "session/prompt",
            json!({ "sessionId": sid_form, "promptText": "fixture question", "timeoutMs": 10000 }),
        )
    });
    let form_req = wait_notice(&rx, "elicitation/request", |_| true);
    assert_eq!(form_req["mode"], "form");
    assert_eq!(
        form_req["params"]["requestedSchema"]["properties"]["topic"]["title"],
        "Track"
    );
    engine
        .call(
            "elicitation/respond",
            json!({
                "requestId": form_req["requestId"],
                "response": { "action": "accept", "content": { "topic": "Japanese" } },
            }),
        )
        .expect("elicitation/respond");
    let form_reply = form_worker
        .join()
        .expect("form thread")
        .expect("form prompt");
    assert_eq!(form_reply["result"]["stopReason"], "end_turn");
    wait_notice(&rx, "session/update", |p| {
        p.pointer("/update/content/text").and_then(Value::as_str) == Some("ANSWER:Japanese")
    });
    engine.clear_update_sink();

    // 4. Disconnect + reconnect + strict resume.
    assert_eq!(
        engine
            .call("client/disconnect", Value::Null)
            .expect("disconnect")["success"],
        true
    );
    assert_eq!(
        engine.call("status/get", Value::Null).expect("status")["connected"],
        false
    );
    assert_eq!(connect("native")["status"], "connected");
    let resumed = engine
        .call(
            "session/open",
            json!({ "resumeSessionId": session_id, "mcpServers": [] }),
        )
        .expect("resume");
    assert_eq!(resumed["restoreMethod"], "resume");
    assert_eq!(resumed["sessionId"], session_id);
    assert_eq!(
        engine
            .call(
                "session/prompt",
                json!({ "sessionId": session_id, "promptText": "fixture ping", "timeoutMs": 5000 }),
            )
            .expect("resumed prompt")["result"]["stopReason"],
        "end_turn"
    );
    engine
        .call("client/disconnect", Value::Null)
        .expect("disconnect");

    // 5. Ordered multimodal (text + image + audio) blocks.
    assert_eq!(connect("av")["status"], "connected");
    let av = engine
        .call(
            "session/open",
            json!({ "mcpServers": [], "codeMode": "off" }),
        )
        .expect("av open");
    assert_eq!(av["capabilities"]["imagePrompts"], true);
    assert_eq!(av["capabilities"]["audioPrompts"], true);
    assert_eq!(av["capabilities"]["audioPromptSupport"], "supported");
    let sound = json!({ "type": "audio", "mimeType": "audio/wav", "data": "UklGRg==" });
    engine
        .call(
            "session/prompt",
            json!({
                "sessionId": av["sessionId"],
                "promptText": "fixture AV",
                "images": [{ "mimeType": "image/jpeg", "data": "/9j/2Q==" }],
                "blocks": [sound],
            }),
        )
        .expect("av prompt");
    let log = std::fs::read_to_string(&log_path).expect("fixture log");
    let last_prompt = log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .rfind(|row| row["method"] == "session/prompt")
        .expect("prompt log entry");
    let block_types: Vec<&str> = last_prompt["params"]["prompt"]
        .as_array()
        .expect("prompt blocks")
        .iter()
        .filter_map(|b| b["type"].as_str())
        .collect();
    assert_eq!(block_types, ["text", "image", "audio"]);

    engine.shutdown();
}

#[cfg(unix)]
#[test]
fn native_codex_fixture_covers_model_audio_capability_and_in_turn_steering() {
    use std::os::unix::fs::PermissionsExt;

    let workspace = tempfile::Builder::new()
        .prefix("dawnsight-native-codex-")
        .tempdir()
        .expect("workspace");
    let node = which::which("node").expect("node runtime");
    let codex_fixture =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/native-codex-steer.mjs");
    let wrapper = workspace.path().join("codex");
    std::fs::write(
        &wrapper,
        format!(
            "#!/bin/sh\nexec '{}' '{}' \"$@\"\n",
            node.display(),
            codex_fixture.display()
        ),
    )
    .expect("write codex wrapper");
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700))
        .expect("chmod wrapper");

    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let new_path = format!(
        "{}:{}",
        workspace.path().display(),
        old_path.to_string_lossy()
    );
    // Integration test runs in its own process; temporarily prepend fixture bin dir.
    unsafe {
        std::env::set_var("PATH", &new_path);
    }

    let engine = SidecarEngine::new();
    let connected = engine
        .call(
            "client/connect",
            json!({
                "runtime": "codex-native",
                "workspaceRoot": workspace.path().to_string_lossy(),
            }),
        )
        .expect("codex connect");
    assert_eq!(connected["status"], "connected");

    let opened = engine
        .call("session/open", json!({ "permissionMode": "manual" }))
        .expect("codex open");
    assert_eq!(opened["controls"]["steering"], "inject");
    assert_eq!(opened["controls"]["rewind"], "conversation");
    let session_id = opened["sessionId"].as_str().expect("sessionId").to_string();
    assert_eq!(opened["capabilities"]["audioPromptSupport"], "unsupported");

    for value in ["av", "text"] {
        let selected = engine
            .call(
                "session/set_config",
                json!({ "sessionId": session_id, "configId": "model", "value": value }),
            )
            .expect("switch model");
        let want_audio = value == "av";
        assert_eq!(selected["capabilities"]["audioPrompts"], want_audio);
        assert_eq!(
            selected["capabilities"]["audioPromptSupport"],
            if want_audio {
                "supported"
            } else {
                "unsupported"
            }
        );
        let live = engine
            .call("session/capabilities", json!({ "sessionId": session_id }))
            .expect("session/capabilities");
        assert_eq!(live["capabilities"]["audioPrompts"], want_audio);

        // Exercise the actual native encoder on both sides of the model switch.
        use base64::{engine::general_purpose::STANDARD, Engine};
        let pcm = [0.125; 4_000];
        let wav = dawnsight_media::alhazen_audio::encode_wav_pcm16_mono(&pcm, 16_000).unwrap();
        let response = engine.call(
            "session/prompt",
            json!({
                "sessionId": session_id,
                "promptText": "listen",
                "blocks": [{ "type": "audio", "mimeType": "audio/wav", "data": STANDARD.encode(wav) }]
            }),
        );
        if want_audio {
            assert_eq!(response.unwrap()["result"]["stopReason"], "end_turn");
        } else {
            assert!(response.is_err(), "must refuse audio on the text model");
        }
    }

    // Steering outside an active turn must fail.
    let early = engine.call(
        "session/steer",
        json!({ "sessionId": session_id, "promptText": "not yet" }),
    );
    assert!(early.is_err(), "steer before turn should fail");

    let (tx, rx) = mpsc::channel();
    engine.set_update_sink(tx);
    let engine_prompt = engine.clone();
    let sid_prompt = session_id.clone();
    let prompt_worker = std::thread::spawn(move || {
        engine_prompt.call(
            "session/prompt",
            json!({ "sessionId": sid_prompt, "promptText": "start" }),
        )
    });

    wait_notice(&rx, "session/update", |p| {
        p.pointer("/update/content/text").and_then(Value::as_str) == Some("STEER_READY")
    });
    engine
        .call(
            "session/steer",
            json!({ "sessionId": session_id, "promptText": "only this chapter" }),
        )
        .expect("in-turn steer");
    wait_notice(&rx, "session/update", |p| {
        p.pointer("/update/content/text").and_then(Value::as_str) == Some("STEER_APPLIED")
    });
    let completed = prompt_worker
        .join()
        .expect("prompt thread")
        .expect("codex prompt");
    assert_eq!(completed["result"]["stopReason"], "end_turn");

    // Steering after turn completion must fail.
    let late = engine.call(
        "session/steer",
        json!({ "sessionId": session_id, "promptText": "too late" }),
    );
    assert!(late.is_err(), "steer after turn should fail");

    engine.clear_update_sink();
    engine
        .call("client/disconnect", Value::Null)
        .expect("disconnect");
    engine.shutdown();
    unsafe {
        std::env::set_var("PATH", old_path);
    }
}
