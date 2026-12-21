//! One idle sidecar slot for successive watched questions.
//!
//! For Codex ephemeral threads, a cleanly closed (`session/close`) connected
//! sidecar and its verified-empty workspace may remain parked for 60 seconds
//! so consecutive questions skip the multi-second `client/connect` bootstrap
//! while still opening a fresh ephemeral thread and per-turn MCP server.
//! Other profiles park only a disconnected sidecar without a workspace.
//! Other uses of `Turns` (local search, reports, backfill) never check out
//! this slot.
use super::super::AgentProfileInput;
use super::*;

const IDLE: Duration = Duration::from_secs(60);

pub(super) struct CheckedOut {
    pub(super) engine: SidecarEngine,
    pub(super) workspace: Option<tempfile::TempDir>,
}

struct Parked {
    engine: SidecarEngine,
    profile: AgentProfileInput,
    workspace: Option<tempfile::TempDir>,
    expires: Instant,
    // Dropping this sender also releases the idle waiter on checkout.
    _wake: mpsc::Sender<()>,
}

impl Parked {
    fn shutdown(self) {
        shutdown_engine(&self.engine, self.workspace);
    }
}

pub(super) fn is_empty_dir(path: &std::path::Path) -> bool {
    std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
}

pub(super) fn shutdown_engine(engine: &SidecarEngine, workspace: Option<tempfile::TempDir>) {
    if workspace.is_some() && engine.is_alive() {
        let generation = engine.generation();
        let _ = engine.request_on_generation(
            "client/disconnect",
            Value::Null,
            Duration::from_secs(2),
            generation,
        );
    }
    engine.shutdown();
    drop(workspace);
}

#[derive(Default)]
pub(super) struct Idle(Mutex<Option<Parked>>);

impl Idle {
    pub(super) fn checkout(&self, profile: &AgentProfileInput) -> Option<CheckedOut> {
        let parked = self.0.lock().ok()?.take()?;
        let current = parked.profile == *profile && parked.expires > Instant::now();
        let usable = match &parked.workspace {
            Some(dir) => parked.engine.agent_is_available() && is_empty_dir(dir.path()),
            None => parked.engine.is_alive(),
        };
        if current && usable {
            return Some(CheckedOut {
                engine: parked.engine,
                workspace: parked.workspace,
            });
        }
        parked.shutdown();
        None
    }

    pub(super) fn park(
        self: &Arc<Self>,
        engine: &SidecarEngine,
        profile: &AgentProfileInput,
        workspace: Option<tempfile::TempDir>,
    ) {
        let Ok(mut slot) = self.0.lock() else {
            shutdown_engine(engine, workspace);
            return;
        };
        let (tx, rx) = mpsc::channel();
        let weak = Arc::downgrade(self);
        let expires = Instant::now() + IDLE;
        let waiter = std::thread::Builder::new()
            .name("watched-idle".into())
            .spawn(move || {
                if let Err(mpsc::RecvTimeoutError::Timeout) = rx.recv_timeout(IDLE) {
                    if let Some(idle) = weak.upgrade() {
                        idle.expire(Instant::now());
                    }
                }
            });
        if waiter.is_err() || slot.is_some() {
            drop(slot);
            shutdown_engine(engine, workspace);
            return;
        }
        *slot = Some(Parked {
            engine: engine.clone(),
            profile: profile.clone(),
            workspace,
            expires,
            _wake: tx,
        });
    }

    // An old timeout must not shut down a checked-out or re-parked process.
    fn expire(&self, now: Instant) {
        let expired = self.0.lock().ok().and_then(|mut slot| {
            if slot.as_ref().is_some_and(|item| item.expires <= now) {
                slot.take()
            } else {
                None
            }
        });
        if let Some(item) = expired {
            item.shutdown();
        }
    }

    pub(super) fn close(&self) {
        if let Some(item) = self.0.lock().ok().and_then(|mut slot| slot.take()) {
            item.shutdown();
        }
    }
}

impl Drop for Idle {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str) -> AgentProfileInput {
        serde_json::from_value(json!({"id":id,"name":"Test","kind":"Codex","command":"codex"}))
            .unwrap()
    }

    fn live() -> SidecarEngine {
        let engine = SidecarEngine::for_test(
            "node".into(),
            vec!["-e".into(), "process.stdin.resume()".into()],
        );
        engine.ensure_running().unwrap();
        engine
    }

    #[test]
    fn cleanup_requires_both_acknowledgements_and_consumes_the_session() {
        let peer = r#"
            const lines = require("readline").createInterface({input: process.stdin});
            let session;
            lines.on("line", line => {
                const {id, method, params} = JSON.parse(line);
                let success = false;
                if (method === "session/delete" || method === "session/close") {
                    if (session) process.exit(1);
                    session = params.sessionId;
                    const expected = session.startsWith("close-") ? "session/close" : "session/delete";
                    success = method === expected && !session.endsWith("-failed");
                } else if (method === "client/disconnect") {
                    success = !!session && session !== "disconnect-failed" && session !== "close-disconnect-failed";
                    session = undefined;
                }
                console.log(JSON.stringify({id, result: {success}}));
            });
        "#;
        let engine = SidecarEngine::for_test("node".into(), vec!["-e".into(), peer.into()]);
        engine.ensure_running().unwrap();
        let turns = Arc::new(Turns::default());
        let p = profile("a");
        turns.idle.park(&engine, &p, None);
        let lease = turns.acquire("q".into(), Some(&p)).unwrap();
        for (id, ephemeral, ok) in [
            ("delete-failed", false, false),
            ("disconnect-failed", false, false),
            ("ok", false, true),
            ("close-failed", true, false),
            ("close-disconnect-failed", true, false),
            ("close-ok", true, true),
        ] {
            let session = Mutex::new(Some(id.to_owned()));
            assert_eq!(lease.disconnect(&session, ephemeral), ok);
            assert!(session.into_inner().unwrap().is_none());
        }
        let session = Mutex::new(Some("close-only".to_owned()));
        assert!(lease.close_session(&session));
        assert!(session.into_inner().unwrap().is_none());
    }

    #[test]
    fn expiry_only_reaps_idle_processes_and_never_crosses_profiles() {
        let idle = Arc::new(Idle::default());
        let p = profile("a");
        let engine = live();
        idle.park(&engine, &p, None);
        let active = idle.checkout(&p).unwrap().engine;
        idle.expire(Instant::now() + IDLE);
        assert!(active.is_alive());
        idle.park(&active, &p, None);
        idle.expire(Instant::now() + IDLE);
        assert!(!engine.is_alive());
        assert!(idle.checkout(&p).is_none());

        let engine = live();
        idle.park(&engine, &p, None);
        assert!(idle.checkout(&profile("b")).is_none());
        assert!(!engine.is_alive());
    }

    #[test]
    fn connected_workspace_requires_empty_dir_and_cleans_up_on_rejection() {
        let idle = Arc::new(Idle::default());
        let p = profile("a");

        // Dirty workspace must never be reused and must be removed on checkout.
        let engine = live();
        let ws = tempfile::Builder::new()
            .prefix("dawnsight-question-")
            .tempdir()
            .unwrap();
        let dirty_path = ws.path().to_path_buf();
        std::fs::write(dirty_path.join("leftover"), b"x").unwrap();
        idle.park(&engine, &p, Some(ws));
        assert!(idle.checkout(&p).is_none());
        assert!(!engine.is_alive());
        assert!(!dirty_path.exists());

        // Empty workspace is reused while fresh, then removed on idle close.
        let engine = live();
        let ws = tempfile::Builder::new()
            .prefix("dawnsight-question-")
            .tempdir()
            .unwrap();
        let clean_path = ws.path().to_path_buf();
        idle.park(&engine, &p, Some(ws));
        let checked = idle.checkout(&p).unwrap();
        assert!(checked.workspace.is_some());
        assert!(clean_path.exists());
        idle.park(&checked.engine, &p, checked.workspace);
        idle.close();
        assert!(!engine.is_alive());
        assert!(!clean_path.exists());
    }

    #[test]
    fn only_clean_verified_questions_can_reuse_a_process() {
        let turns = Arc::new(Turns::default());
        let p = profile("a");
        for (clean, verified, cancelled) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
            (true, true, false),
        ] {
            let engine = live();
            let ws = tempfile::Builder::new()
                .prefix("dawnsight-question-")
                .tempdir()
                .unwrap();
            let ws_path = ws.path().to_path_buf();
            turns.idle.park(&engine, &p, Some(ws));
            let local = turns.begin("local".into()).unwrap();
            assert!(!local.1.engine.is_alive());
            drop(local);
            let lease = turns.acquire("q".into(), Some(&p)).unwrap();
            assert!(lease.1.engine.is_alive());
            assert!(lease.1.workspace.lock().unwrap().is_some());
            lease.1.clean.store(clean, Ordering::SeqCst);
            if verified {
                lease.verified();
            }
            if cancelled {
                turns.cancel("q");
            }
            drop(lease);
            let expected_alive = clean && verified && !cancelled;
            assert_eq!(engine.is_alive(), expected_alive);
            assert_eq!(ws_path.exists(), expected_alive);
            if engine.is_alive() {
                turns.shutdown();
                assert!(!engine.is_alive());
                assert!(!ws_path.exists());
            }
        }
    }
}
