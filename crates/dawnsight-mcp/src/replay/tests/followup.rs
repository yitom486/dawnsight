use super::*;
use crate::PromptSnapshotState;
use std::sync::{Arc, Mutex};

fn session() -> Mutex<PromptSnapshotState> {
    Mutex::new(PromptSnapshotState {
        turn: 1,
        ..Default::default()
    })
}

fn prepare(f: &Fixture, state: &Mutex<PromptSnapshotState>) -> Result<ReplayOffer, Reason> {
    ReplayOffer::prepare_for_chat(state, &f.snapshot, &f.active, 1, "profile", &f.dir, || true)
}

fn card(offer: &ReplayOffer) -> String {
    let key = offer
        .hint
        .split_once("5000=")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap();
    let value = json!({"id":"a","type":"VideoMoment","props":{
        "startMs":5000,"sourceRef":key,"quote":"签收单在这里。"
    }});
    format!("原文\n```gen-ui\n{{\"meta\":{{\"root\":\"a\"}}}}\n{value}\n```")
}

#[test]
fn follow_up_reuses_parsing_but_never_windows_references_or_playback_proof() {
    let mut f = Fixture::new("follow-up");
    let state = session();
    let parsed = || state.lock().unwrap().dialogue.parsed().unwrap();
    let first = prepare(&f, &state).unwrap();
    let old = parsed();
    assert!(!format!("{:?}", state.lock().unwrap()).contains("签收单"));
    assert!(first.hint.contains("1000=") && !first.hint.contains("6900="));
    let original = card(&first);
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.position_ms = 7500;
    anchor.transcript_window_radius_sec = Some(2);
    f.snapshot.session.as_mut().unwrap().turn = 2;
    state.lock().unwrap().turn = 2;
    let second = prepare(&f, &state).unwrap();
    assert!(Arc::ptr_eq(&old, &parsed()));
    assert!(!second.hint.contains("1000=") && second.hint.contains("6900="));
    assert_ne!(card(&second), original);
    assert!(second.bind(&f.active, &original).unwrap().1.is_none());

    let pending = prepare(&f, &state).unwrap();
    let response = card(&pending);
    let plan = first.bind(&f.active, &original).unwrap().1.unwrap();
    let path = f.dir.join("episode.srt");
    let file = fs::File::options().write(true).open(&path).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    let changed = fs::read_to_string(&path)
        .unwrap()
        .replace("签收单", "新内容");
    fs::write(&path, changed).unwrap();
    file.set_modified(modified).unwrap();
    assert!(pending.bind(&f.active, &response).unwrap().1.is_none());
    assert!(plan.recheck(&f.active, None).is_err());
    prepare(&f, &state).unwrap();
    assert!(!Arc::ptr_eq(&old, &parsed()));
    assert!(parsed().cues.iter().any(|c| c.text.contains("新内容")));
    fs::remove_file(path).unwrap();
    assert!(prepare(&f, &state).is_err());
    assert!(state.lock().unwrap().dialogue.parsed().is_none());
}

#[test]
fn cache_is_scoped_to_the_profile_session_media_load_and_track() {
    let mut f = Fixture::new("follow-up-scope");
    let state = session();
    let parsed = || state.lock().unwrap().dialogue.parsed().unwrap();
    prepare(&f, &state).unwrap();
    let mut previous = parsed();
    for (epoch, profile, workspace) in [
        (2, "profile", &f.dir),
        (2, "other", &f.dir),
        (2, "other", &f.dir.join("new")),
    ] {
        ReplayOffer::prepare_for_chat(
            &state,
            &f.snapshot,
            &f.active,
            epoch,
            profile,
            workspace,
            || true,
        )
        .unwrap();
        assert!(!Arc::ptr_eq(&previous, &parsed()));
        previous = parsed();
    }
    prepare(&f, &state).unwrap();
    let old = parsed();
    let other = f.dir.join("episode.zh.srt");
    fs::copy(f.dir.join("episode.srt"), &other).unwrap();
    f.snapshot.anchor.as_mut().unwrap().subtitle_choice_id =
        Some(format!("sidecar:{}", other.display()));
    prepare(&f, &state).unwrap();
    assert!(!Arc::ptr_eq(&old, &parsed()));
    f.snapshot.session.as_mut().unwrap().media_path = None;
    assert!(matches!(prepare(&f, &state), Err(Reason::Unauthorized)));
    assert!(state.lock().unwrap().dialogue.parsed().is_none());
}

#[test]
fn snapshot_lifetime_clears_the_track_without_another_chat_offer() {
    use crate::McpPromptContext;
    use dawnsight_library::MediaLibraryService;

    let mut f = Fixture::new("follow-up-lifetime");
    let library = MediaLibraryService::new();
    let state = Mutex::new(PromptSnapshotState::default());
    let anchor = f.snapshot.anchor.as_ref().unwrap();
    let mut context = McpPromptContext {
        media_path: Some(anchor.media_path.clone()),
        subtitle_choice_id: anchor.subtitle_choice_id.clone(),
        duration_ms: anchor.duration_ms,
        position_ms: Some(anchor.position_ms),
        ..Default::default()
    };
    let next = |ctx: &McpPromptContext| {
        state
            .lock()
            .unwrap()
            .next_snapshot(Some(ctx), &library, false)
            .unwrap()
            .snapshot
    };
    f.snapshot = next(&context);
    prepare(&f, &state).unwrap();
    let parsed = state.lock().unwrap().dialogue.parsed().unwrap();
    f.snapshot = next(&context);
    prepare(&f, &state).unwrap();
    assert!(Arc::ptr_eq(
        &parsed,
        &state.lock().unwrap().dialogue.parsed().unwrap()
    ));
    state.lock().unwrap().reset();
    assert!(state.lock().unwrap().dialogue.parsed().is_none());
    f.snapshot = next(&context);
    prepare(&f, &state).unwrap();
    assert!(!Arc::ptr_eq(
        &parsed,
        &state.lock().unwrap().dialogue.parsed().unwrap()
    ));
    context.subtitle_choice_id = None;
    next(&context);
    assert!(state.lock().unwrap().dialogue.parsed().is_none());
}

#[test]
fn late_preparation_cannot_repopulate_a_reset_or_cancelled_chat() {
    let f = Fixture::new("follow-up-reset");
    let state = session();
    for reset in [false, true] {
        prepare(&f, &state).unwrap();
        let result = ReplayOffer::prepare_for_chat(
            &state,
            &f.snapshot,
            &f.active,
            1,
            "profile",
            &f.dir,
            || {
                if reset {
                    let mut guard = state.try_lock().unwrap();
                    guard.reset();
                    // A new conversation can start again from the same turn number.
                    guard.turn = 1;
                }
                reset
            },
        );
        assert!(result.is_err());
        assert!(state.lock().unwrap().dialogue.parsed().is_none());
    }
}

#[test]
fn long_track_follow_up_matches_fresh_selection() {
    use std::{fmt::Write, time::Instant};

    let rounds = std::env::var("DAWNSIGHT_REPLAY_BENCH_ROUNDS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1)
        .clamp(1, 100);
    let count = if rounds > 1 { 20_000 } else { 400 };
    let mut f = Fixture::new("follow-up-long");
    let mut srt = String::new();
    for i in 0..count {
        let stamp = format!("{:02}:{:02}:{:02}", i / 3600, i / 60 % 60, i % 60);
        writeln!(srt, "{}\n{stamp},000 --> {stamp},800\n台词{i}\n", i + 1).unwrap();
    }
    fs::write(f.dir.join("episode.srt"), srt).unwrap();
    let anchor = f.snapshot.anchor.as_mut().unwrap();
    anchor.duration_ms = Some(count * 1000);
    anchor.position_ms = count * 500;
    let state = session();
    prepare(&f, &state).unwrap();
    let parsed = state.lock().unwrap().dialogue.parsed().unwrap();
    let starts = |offer: ReplayOffer| {
        offer
            .hint
            .split_whitespace()
            .skip(1)
            .map(|s| s.split_once('=').unwrap().0.parse::<u64>().unwrap())
            .collect::<Vec<_>>()
    };
    let mut cold = Vec::new();
    let mut warm = Vec::new();
    for turn in 2..=rounds + 1 {
        f.snapshot.anchor.as_mut().unwrap().position_ms += 1000;
        f.snapshot.session.as_mut().unwrap().turn = turn;
        state.lock().unwrap().turn = turn;
        let start = Instant::now();
        let fresh = ReplayOffer::prepare(&f.snapshot, &f.active).unwrap();
        cold.push(start.elapsed().as_micros());
        let start = Instant::now();
        let cached = prepare(&f, &state).unwrap();
        warm.push(start.elapsed().as_micros());
        assert_eq!(starts(fresh), starts(cached));
        assert!(Arc::ptr_eq(
            &parsed,
            &state.lock().unwrap().dialogue.parsed().unwrap()
        ));
    }
    if rounds > 1 {
        cold.sort_unstable();
        warm.sort_unstable();
        let mid = rounds as usize / 2;
        eprintln!(
            "replay {count} cues, {rounds} rounds, median µs: fresh={}, follow-up={}",
            cold[mid], warm[mid]
        );
    }
}
