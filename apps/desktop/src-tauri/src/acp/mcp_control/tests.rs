use super::*;
use serde_json::Value;
use std::time::Instant;

fn inbox(dir: &Path) -> Inbox {
    Inbox {
        dir: dir.to_owned(),
        sent_at_ms: 1,
        turn: 2,
        seen: HashMap::new(),
    }
}

fn request(at: u64) -> Value {
    json!({
        "kind": "seek", "positionMs": 192_000, "requestedAtMs": at,
        "nonce": "first", "anchorSentAtMs": 1, "turn": 2
    })
}

#[test]
fn reject_bad_scope_stale_future_or_malformed_control_before_seek() {
    let dir = tempfile::tempdir().unwrap();
    let mut inbox = inbox(dir.path());
    let path = dir.path().join(REQUEST_FILE);
    let now = 100_000;
    for (key, value) in [
        ("kind", json!("other")),
        ("positionMs", Value::Null),
        ("nonce", json!("")),
        ("anchorSentAtMs", json!(0)),
        ("turn", json!(1)),
        ("requestedAtMs", json!(now - 8_000)),
        ("requestedAtMs", json!(now + 1)),
    ] {
        let mut data = request(now);
        data[key] = value;
        control::publish(&path, &data).unwrap();
        inbox.process(now.into(), |_| panic!("unexpected seek for {key}"));
    }
    assert!(!dir.path().join(RESULT_FILE).exists());
    assert!(inbox.seen.is_empty());
}

#[test]
fn duplicate_notifications_do_not_replay_even_after_32_requests() {
    let dir = tempfile::tempdir().unwrap();
    let mut inbox = inbox(dir.path());
    let path = dir.path().join(REQUEST_FILE);
    let mut data = request(100_000);
    for i in 0..34 {
        data["nonce"] = json!(format!("seek-{i}"));
        control::publish(&path, &data).unwrap();
        inbox.process(100_000, |_| None);
        inbox.process(100_000, |_| panic!("repeated seek"));
    }
    data["nonce"] = json!("seek-0");
    control::publish(&path, &data).unwrap();
    inbox.process(100_500, |_| panic!("replayed first seek"));
    assert_eq!(inbox.seen.len(), 34);
    let reply = control::read::<Value>(&dir.path().join(RESULT_FILE)).unwrap();
    assert_eq!(reply["status"], "error");
    assert_eq!(reply["nonce"], "seek-33");
    data["nonce"] = json!("next");
    data["requestedAtMs"] = json!(108_000);
    control::publish(&path, &data).unwrap();
    inbox.process(108_000, |_| Some(10));
    assert_eq!(inbox.seen.len(), 1);
}

#[test]
fn watcher_handles_preexisting_request_atomic_replacement_and_prompt_end() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(REQUEST_FILE);
    let result = dir.path().join(RESULT_FILE);
    let (wake, rx) = sync_channel(1);
    let _watch = control::watch_file(&result, wake.clone());
    let mut data = request(now_ms() as u64);
    control::publish(&path, &data).unwrap();
    let watcher = inbox(dir.path())
        .listen(|request, _| Some(clamp_position(request.position_ms, 60_000)))
        .unwrap();
    let wait_for = |nonce: &str, expected: u64| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(value) = control::read::<Value>(&result).filter(|v| v["nonce"] == nonce) {
                assert_eq!(value["status"], "ok");
                assert_eq!(value["landedPositionMs"], expected);
                return;
            }
            assert!(Instant::now() < deadline, "missing receipt for {nonce}");
            let _ = rx.recv_timeout(Duration::from_millis(100));
        }
    };
    wait_for("first", 60_000);
    data["nonce"] = json!("second");
    data["positionMs"] = json!(10_000);
    control::publish(&path, &data).unwrap();
    wait_for("second", 10_000);
    let signal = watcher.wake.clone();
    drop(watcher);
    assert!(matches!(
        signal.try_send(()),
        Err(std::sync::mpsc::TrySendError::Disconnected(()))
    ));
    assert_eq!(clamp_position(70_000, 0), 70_000);
}

#[test]
fn control_file_seeks_alhazen_and_cannot_move_a_reopened_video() {
    const VIDEO: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../crates/dawnsight-player/tests/fixtures/seek.webm"
    );
    let dir = tempfile::tempdir().unwrap();
    let state = Arc::new(AppState::new());
    let open = || {
        state
            .with_player(|p| {
                p.open_source(
                    dawnsight_player::MediaSource::parse(VIDEO).unwrap(),
                    None,
                    None,
                    None,
                    Some(0),
                    true,
                )?;
                Ok(p.control_epoch(VIDEO).unwrap())
            })
            .unwrap()
    };
    let frames = state
        .with_player(|p| p.attach_headless_alhazen_backend())
        .unwrap();
    let epoch = open();
    let worker = state.clone();
    let watcher = inbox(dir.path())
        .listen(move |req, stopped| {
            execute(&worker, VIDEO, epoch, req, || {
                !stopped.load(Ordering::Acquire)
            })
        })
        .unwrap();
    let send = |nonce: &str| {
        let mut data = request(now_ms() as u64);
        data["nonce"] = json!(nonce);
        data["positionMs"] = json!(1300);
        control::publish(&dir.path().join(REQUEST_FILE), &data).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(reply) = control::read::<Value>(&dir.path().join(RESULT_FILE))
                .filter(|r| r["nonce"] == nonce)
            {
                return reply;
            }
            assert!(Instant::now() < deadline, "missing receipt for {nonce}");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    assert_eq!(send("current")["landedPositionMs"], 1300);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !frames
        .current_frame()
        .is_some_and(|frame| frame.pts() == Duration::from_millis(1300))
    {
        assert!(
            Instant::now() < deadline,
            "Alhazen did not present the target frame"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_ne!(open(), epoch);
    assert_eq!(send("after-reopen")["status"], "error");
    drop(watcher);
    state
        .with_player(|p| {
            assert_eq!(p.get_position(), 0);
            p.shutdown();
            Ok(())
        })
        .unwrap();
}
