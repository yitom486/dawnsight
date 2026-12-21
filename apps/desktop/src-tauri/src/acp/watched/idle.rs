//! One disconnected sidecar for successive watched questions. The process
//! owns no workspace, session or MCP grants while parked. Other uses of
//! Turns (local search, reports, backfill) never check out this slot.
use super::super::AgentProfileInput;
use super::*;

const IDLE: Duration = Duration::from_secs(60);

struct Parked {
    engine: SidecarEngine,
    profile: AgentProfileInput,
    expires: Instant,
    // Dropping this sender also releases the idle waiter on checkout.
    _wake: mpsc::Sender<()>,
}

#[derive(Default)]
pub(super) struct Idle(Mutex<Option<Parked>>);

impl Idle {
    pub(super) fn checkout(&self, profile: &AgentProfileInput) -> Option<SidecarEngine> {
        let parked = self.0.lock().ok()?.take()?;
        let current = parked.profile == *profile && parked.expires > Instant::now();
        if current && parked.engine.is_alive() {
            return Some(parked.engine);
        }
        parked.engine.shutdown();
        None
    }

    pub(super) fn park(self: &Arc<Self>, engine: &SidecarEngine, profile: &AgentProfileInput) {
        let Ok(mut slot) = self.0.lock() else {
            engine.shutdown();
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
            engine.shutdown();
            return;
        }
        *slot = Some(Parked {
            engine: engine.clone(),
            profile: profile.clone(),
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
            item.engine.shutdown();
        }
    }

    pub(super) fn close(&self) {
        if let Some(item) = self.0.lock().ok().and_then(|mut slot| slot.take()) {
            item.engine.shutdown();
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
                if (method === "session/delete") {
                    if (session) process.exit(1);
                    session = params.sessionId;
                    success = session !== "delete-failed";
                } else if (method === "client/disconnect") {
                    success = !!session && session !== "disconnect-failed";
                    session = undefined;
                }
                console.log(JSON.stringify({id, result: {success}}));
            });
        "#;
        let engine = SidecarEngine::for_test("node".into(), vec!["-e".into(), peer.into()]);
        engine.ensure_running().unwrap();
        let turns = Arc::new(Turns::default());
        let p = profile("a");
        turns.idle.park(&engine, &p);
        let lease = turns.acquire("q".into(), Some(&p)).unwrap();
        for id in ["delete-failed", "disconnect-failed", "ok"] {
            let session = Mutex::new(Some(id.to_owned()));
            assert_eq!(lease.disconnect(&session), id == "ok");
            assert!(session.into_inner().unwrap().is_none());
        }
    }

    #[test]
    fn expiry_only_reaps_idle_processes_and_never_crosses_profiles() {
        let idle = Arc::new(Idle::default());
        let p = profile("a");
        let engine = live();
        idle.park(&engine, &p);
        let active = idle.checkout(&p).unwrap();
        idle.expire(Instant::now() + IDLE);
        assert!(active.is_alive());
        idle.park(&active, &p);
        idle.expire(Instant::now() + IDLE);
        assert!(!engine.is_alive());
        assert!(idle.checkout(&p).is_none());

        let engine = live();
        idle.park(&engine, &p);
        assert!(idle.checkout(&profile("b")).is_none());
        assert!(!engine.is_alive());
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
            turns.idle.park(&engine, &p);
            let local = turns.begin("local".into()).unwrap();
            assert!(!local.1.engine.is_alive());
            drop(local);
            let lease = turns.acquire("q".into(), Some(&p)).unwrap();
            assert!(lease.1.engine.is_alive());
            lease.1.clean.store(clean, Ordering::SeqCst);
            if verified {
                lease.verified();
            }
            if cancelled {
                turns.cancel("q");
            }
            drop(lease);
            assert_eq!(engine.is_alive(), clean && verified && !cancelled);
            if engine.is_alive() {
                turns.shutdown();
                assert!(!engine.is_alive());
            }
        }
    }
}
