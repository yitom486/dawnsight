//! One private ACP connection per watched-dialogue question. Never install
//! a chapter auto-approver or publish raw updates to the chat transcript.
use super::{
    config, isolated::IsolatedSession, updates::project_session_update, AcpClientSettings,
    AcpError, AcpEvent, AcpService, AgentProfilesHint, SidecarEngine,
};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Turns {
    current: Mutex<Option<Arc<Turn>>>,
    closed: AtomicBool,
}

struct Turn {
    id: String,
    cancelled: AtomicBool,
    engine: SidecarEngine,
}

pub(crate) struct Lease(Arc<Turns>, Arc<Turn>);

impl Turns {
    pub fn begin(self: &Arc<Self>, id: String) -> Result<Lease, AcpError> {
        let mut current = self.current.lock().map_err(|_| AcpError::internal(None))?;
        if self.closed.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        if current.is_some() {
            return Err(AcpError::busy());
        }
        let turn = Arc::new(Turn {
            id,
            cancelled: AtomicBool::new(false),
            engine: SidecarEngine::new(),
        });
        *current = Some(turn.clone());
        Ok(Lease(self.clone(), turn))
    }

    pub fn cancel(&self, id: &str) {
        if let Ok(current) = self.current.lock() {
            if let Some(turn) = current.as_ref().filter(|t| t.id == id) {
                turn.cancelled.store(true, Ordering::SeqCst);
            }
        }
    }

    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(current) = self.current.lock() {
            if let Some(turn) = current.as_ref() {
                turn.cancelled.store(true, Ordering::SeqCst);
                turn.engine.shutdown();
            }
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.1.engine.shutdown();
        if let Ok(mut slot) = self.0.current.lock() {
            slot.take();
        }
    }
}

impl Lease {
    pub fn check(&self) -> Result<(), AcpError> {
        if self.1.cancelled.load(Ordering::SeqCst) {
            Err(AcpError::cancelled())
        } else {
            Ok(())
        }
    }

    pub fn ask(
        &self,
        profiles: &AgentProfilesHint,
        settings: &AcpClientSettings,
        prompt: String,
    ) -> Result<String, AcpError> {
        self.check()?;
        let profile = AcpService::resolve_profile(profiles, Some(&profiles.active_profile_id))?;
        let workspace = tempfile::Builder::new()
            .prefix("dawnsight-question-")
            .tempdir()
            .map_err(|e| AcpError::workspace_unavailable(Some(&e.to_string())))?;
        let engine = &self.1.engine;
        let (tx, rx) = mpsc::channel();
        engine.set_update_sink(tx);
        let session = Mutex::new(None::<String>);
        let result = std::thread::scope(|scope| {
            let worker = scope
                .spawn(|| self.run_prompt(workspace.path(), profile, settings, prompt, &session));
            let output = self.collect(
                &rx,
                &session,
                || worker.is_finished(),
                Duration::from_secs(90),
            );
            if output.is_err() {
                self.1.cancelled.store(true, Ordering::SeqCst);
                if let Some(id) = session.lock().ok().and_then(|slot| slot.clone()) {
                    let _ = engine.request_on_generation(
                        "session/cancel",
                        json!({"sessionId":id}),
                        Duration::from_secs(2),
                        engine.generation(),
                    );
                }
                if !worker.is_finished() && engine.is_alive() {
                    let _ = engine.request_on_generation(
                        "client/disconnect",
                        Value::Null,
                        Duration::from_secs(2),
                        engine.generation(),
                    );
                    engine.shutdown();
                }
            }
            let done = worker.join().map_err(|_| AcpError::internal(None))?;
            let text = output?;
            done?;
            self.check()?;
            Ok(text)
        });
        engine.clear_update_sink();
        if engine.is_alive() {
            let gen_id = engine.generation();
            if let Some(id) = session.into_inner().ok().flatten() {
                if engine
                    .request_on_generation(
                        "session/delete",
                        json!({"sessionId":id}),
                        Duration::from_secs(2),
                        gen_id,
                    )
                    .is_err()
                {
                    tracing::warn!("watched question session cleanup unconfirmed");
                }
            }
            let _ = engine.request_on_generation(
                "client/disconnect",
                Value::Null,
                Duration::from_secs(2),
                gen_id,
            );
        }
        result
    }

    // Stick to the selected transport and generation. A cancellation during
    // connect must never start a replacement process or use a saved session.
    fn run_prompt(
        &self,
        workspace: &std::path::Path,
        profile: &super::AgentProfileInput,
        settings: &AcpClientSettings,
        prompt: String,
        session: &Mutex<Option<String>>,
    ) -> Result<(), AcpError> {
        self.check()?;
        let engine = &self.1.engine;
        let runtime = AcpService::runtime_for(profile)?;
        let params = IsolatedSession::connection_params(workspace, profile, &runtime, None);
        engine.ensure_running()?;
        let generation = engine.generation();
        let request = |method, params| {
            self.check()?;
            engine.request_on_generation(method, params, Duration::from_secs(90), generation)
        };
        request("client/connect", params)?;
        let mut options = json!({
            "resumeSessionId":null, "mcpServers":[], "trustedMcpTools":[],
            "codeMode":"off", "suppressReplayUpdates":true
        });
        if profile.kind == super::AgentKind::Codex {
            options["nativeOptions"] =
                json!({"ephemeral":true,"sandbox":"read-only","approvalPolicy":"untrusted"});
        }
        let opened = request("session/open", options)?;
        let id = opened["sessionId"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| AcpError::protocol(None))?;
        *session.lock().map_err(|_| AcpError::internal(None))? = Some(id.to_owned());
        let mut advertised = config::response_options(&opened)?;
        if let Some(selection) = settings.model_selection() {
            if !selection.model_id.is_empty() {
                let params = json!({"sessionId":id,"configId":config::model_config_id(&advertised),"value":selection.model_id});
                advertised = config::response_options(&request("session/set_config", params)?)?;
            }
            if let Some(effort) = selection.reasoning_effort {
                if let Some(key) = config::effort_config_id(&advertised, &effort) {
                    request(
                        "session/set_config",
                        json!({"sessionId":id,"configId":key,"value":effort}),
                    )?;
                }
            }
        }
        let response = request(
            "session/prompt",
            json!({"sessionId":id,"promptText":prompt,"timeoutMs":90000}),
        )?;
        if response
            .pointer("/result/stopReason")
            .and_then(Value::as_str)
            != Some("end_turn")
        {
            return Err(AcpError::no_output(None));
        }
        Ok(())
    }

    fn collect(
        &self,
        rx: &mpsc::Receiver<Value>,
        session: &Mutex<Option<String>>,
        finished: impl Fn() -> bool,
        timeout: Duration,
    ) -> Result<String, AcpError> {
        let deadline = Instant::now() + timeout;
        let mut text = String::new();
        loop {
            self.check()?;
            if Instant::now() >= deadline {
                return Err(AcpError::bad_request("已看问答超时，请稍后重试"));
            }
            let done = finished();
            let note = match rx.recv_timeout(if done {
                Duration::ZERO
            } else {
                Duration::from_millis(50)
            }) {
                Ok(note) => note,
                Err(mpsc::RecvTimeoutError::Timeout) if !done => continue,
                Err(_) => break,
            };
            let params = &note["params"];
            if note["notification"] != "session/update"
                || matches!(
                    params
                        .pointer("/update/sessionUpdate")
                        .and_then(Value::as_str),
                    Some("tool_call" | "tool_call_update")
                )
            {
                return Err(AcpError::bad_request(
                    "已看问答不允许调用工具或请求额外权限",
                ));
            }
            let id = session.lock().map_err(|_| AcpError::internal(None))?;
            if id.is_none()
                || params["sessionId"].as_str() != id.as_deref()
                || params["isReplay"] == true
                || params.pointer("/_meta/isReplay") == Some(&Value::Bool(true))
            {
                continue;
            }
            for event in project_session_update(params) {
                if let AcpEvent::AgentMessage { text: chunk } = event {
                    if text.len() + chunk.len() > 2048 {
                        return Err(AcpError::no_output(None));
                    }
                    text.push_str(&chunk);
                }
            }
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancellation_is_owned_and_shutdown_is_terminal() {
        let turns = Arc::new(Turns::default());
        let lease = turns.begin("one".into()).unwrap();
        assert!(turns.begin("two".into()).is_err());
        turns.cancel("other");
        lease.check().unwrap();
        turns.cancel("one");
        assert!(lease.check().is_err());
        drop(lease);
        let next = turns.begin("two".into()).unwrap();
        turns.cancel("one");
        next.check().unwrap();
        turns.shutdown();
        assert!(next.check().is_err());
        drop(next);
        assert!(turns.begin("three".into()).is_err());
    }

    #[test]
    fn refuses_permissions_timeouts_and_ignores_other_sessions_and_history() {
        let turns = Arc::new(Turns::default());
        let lease = turns.begin("one".into()).unwrap();
        let (tx, rx) = mpsc::channel();
        let session = Mutex::new(Some("own".to_string()));
        for (id, replay, text) in [
            ("other", false, "secret"),
            ("own", true, "old"),
            ("own", false, "ok"),
        ] {
            tx.send(json!({"notification":"session/update","params":{"sessionId":id,"isReplay":replay,"update":{"sessionUpdate":"agent_message_chunk","content":[{"type":"text","text":text}]}}})).unwrap();
        }
        let read = || lease.collect(&rx, &session, || true, Duration::from_secs(1));
        assert_eq!(read().unwrap(), "ok");
        tx.send(json!({"notification":"permission/request"}))
            .unwrap();
        assert!(read().is_err());
        assert!(lease
            .collect(&rx, &session, || false, Duration::ZERO)
            .is_err());
    }
}
