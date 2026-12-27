//! In-process ACP engine driver backed by `turnforge` (with a `#[cfg(test)]`
//! stdio subprocess transport retained solely for mock-engine fixture tests).
//!
//! All production callers (`service.rs`, `watched.rs`, `isolated.rs`,
//! `discovery.rs`, `agent_pool.rs`) run on the compiled-in Rust engine — no
//! external `acp-engine` sidecar binary is spawned or bundled.

use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::Value;

use super::error::AcpError;
use super::native_engine::NativeEngine;

const REQUEST_TIMEOUT_SECS: u64 = 120;

/// The ACP engine is compiled in-process and is always available.
pub fn engine_binary_present() -> bool {
    true
}

/// Each engine has one update destination. Closing it wakes the reader after
/// all previously queued notes, including the last text chunk, have drained.
#[derive(Default)]
pub(super) struct UpdateSink(Mutex<Option<Arc<mpsc::Sender<Value>>>>);

impl UpdateSink {
    fn replace(&self, tx: Option<Arc<mpsc::Sender<Value>>>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = tx;
    }

    pub(super) fn clear(&self) {
        self.replace(None);
    }

    pub(super) fn emit(&self, note: Value) {
        if let Some(tx) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            let _ = tx.send(note);
        }
    }
}

/// Owned by the RPC worker, also dropped on spawn failure and unwind.
/// An obsolete worker must never close a newer call's destination.
pub(crate) struct UpdateGuard {
    engine: SidecarEngine,
    owner: Weak<mpsc::Sender<Value>>,
}

impl Drop for UpdateGuard {
    fn drop(&mut self) {
        let mut slot = self
            .engine
            .sink()
            .0
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if slot
            .as_ref()
            .is_some_and(|tx| self.owner.ptr_eq(&Arc::downgrade(tx)))
        {
            *slot = None;
        }
    }
}

#[derive(Clone)]
enum EngineInner {
    Native(NativeEngine),
    #[cfg(test)]
    Subprocess(test_subprocess::SubprocessEngine),
}

#[derive(Clone)]
pub struct SidecarEngine {
    inner: EngineInner,
}

impl SidecarEngine {
    pub fn new() -> Self {
        Self {
            inner: EngineInner::Native(NativeEngine::new()),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(program: std::path::PathBuf, args: Vec<String>) -> Self {
        Self {
            inner: EngineInner::Subprocess(test_subprocess::SubprocessEngine::new(program, args)),
        }
    }

    pub fn is_alive(&self) -> bool {
        match &self.inner {
            EngineInner::Native(native) => native.is_alive(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.is_alive(),
        }
    }

    /// True when the engine is running and its upstream Agent connection has
    /// not disconnected.
    pub fn agent_is_available(&self) -> bool {
        match &self.inner {
            EngineInner::Native(native) => native.agent_is_available(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.agent_is_available(),
        }
    }

    /// Current engine generation (0 = never started).
    pub fn generation(&self) -> u64 {
        match &self.inner {
            EngineInner::Native(native) => native.generation(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.generation(),
        }
    }

    fn sink(&self) -> &UpdateSink {
        match &self.inner {
            EngineInner::Native(native) => native.update_sink(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.update_sink(),
        }
    }

    pub(crate) fn updates(&self) -> (UpdateGuard, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::channel();
        let tx = Arc::new(tx);
        let guard = UpdateGuard {
            engine: self.clone(),
            owner: Arc::downgrade(&tx),
        };
        self.sink().replace(Some(tx));
        (guard, rx)
    }

    pub fn set_update_sink(&self, tx: mpsc::Sender<Value>) {
        self.sink().replace(Some(Arc::new(tx)));
    }

    pub fn clear_update_sink(&self) {
        self.sink().clear();
    }

    /// Start the engine worker if not already running. Cheap to call repeatedly.
    pub fn ensure_running(&self) -> Result<(), AcpError> {
        match &self.inner {
            EngineInner::Native(native) => native.ensure_running(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.ensure_running(),
        }
    }

    /// Send a request and wait for its response (bounded by `timeout`).
    pub fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AcpError> {
        match &self.inner {
            EngineInner::Native(native) => native.request(method, params, timeout),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.request(method, params, timeout),
        }
    }

    /// Send a request bound to the specified engine generation only.
    pub fn request_on_generation(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        generation: u64,
    ) -> Result<Value, AcpError> {
        match &self.inner {
            EngineInner::Native(native) => {
                native.request_on_generation(method, params, timeout, generation)
            }
            #[cfg(test)]
            EngineInner::Subprocess(sub) => {
                sub.request_on_generation(method, params, timeout, generation)
            }
        }
    }

    /// Default-timeout request shorthand for quick control calls.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        self.request(method, params, Duration::from_secs(REQUEST_TIMEOUT_SECS))
    }

    /// Long-running request (prompt): polls `cancel` while waiting so
    /// `acp_cancel` resolves promptly.
    pub fn request_cancellable(
        &self,
        method: &str,
        params: Value,
        cancel: &AtomicBool,
    ) -> Result<Value, AcpError> {
        match &self.inner {
            EngineInner::Native(native) => native.request_cancellable(method, params, cancel),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.request_cancellable(method, params, cancel),
        }
    }

    /// Disallow restarts by outstanding clones after closing a main chat.
    pub(super) fn retire(&self) {
        match &self.inner {
            EngineInner::Native(native) => native.retire(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.shutdown(),
        }
    }

    /// Stop the current worker, allowing explicit reuse by other domains.
    pub fn shutdown(&self) {
        match &self.inner {
            EngineInner::Native(native) => native.shutdown(),
            #[cfg(test)]
            EngineInner::Subprocess(sub) => sub.shutdown(),
        }
    }
}

impl Default for SidecarEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod test_subprocess {
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::path::PathBuf;
    use std::process::{Child, ChildStdin, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    use dawnsight_media::process::command;
    use serde_json::Value;

    use super::super::error::AcpError;

    const CANCEL_POLL_MS: u64 = 200;
    type PendingTx = mpsc::Sender<Result<Value, String>>;

    struct Running {
        child: Child,
        stdin: ChildStdin,
    }

    struct Shared {
        next_id: AtomicU64,
        slots: Mutex<HashMap<u64, PendingTx>>,
        running: Mutex<Option<Running>>,
        update_sink: super::UpdateSink,
        alive: AtomicBool,
        upstream_disconnected: AtomicBool,
        gen: AtomicU64,
    }

    #[derive(Clone)]
    pub(super) struct SubprocessEngine {
        shared: Arc<Shared>,
        program: PathBuf,
        args: Vec<String>,
    }

    impl SubprocessEngine {
        pub(super) fn new(program: PathBuf, args: Vec<String>) -> Self {
            Self {
                program,
                args,
                shared: Arc::new(Shared {
                    next_id: AtomicU64::new(1),
                    slots: Mutex::new(HashMap::new()),
                    running: Mutex::new(None),
                    update_sink: Default::default(),
                    alive: AtomicBool::new(false),
                    upstream_disconnected: AtomicBool::new(false),
                    gen: AtomicU64::new(0),
                }),
            }
        }

        pub(super) fn is_alive(&self) -> bool {
            self.shared.alive.load(Ordering::SeqCst)
        }

        pub(super) fn agent_is_available(&self) -> bool {
            self.is_alive() && !self.shared.upstream_disconnected.load(Ordering::SeqCst)
        }

        pub(super) fn generation(&self) -> u64 {
            self.shared.gen.load(Ordering::SeqCst)
        }

        pub(super) fn update_sink(&self) -> &super::UpdateSink {
            &self.shared.update_sink
        }

        pub(super) fn ensure_running(&self) -> Result<(), AcpError> {
            let mut guard = self
                .shared
                .running
                .lock()
                .map_err(|_| AcpError::internal(Some("engine state mutex poisoned")))?;
            if let Some(running) = guard.as_mut() {
                if matches!(running.child.try_wait(), Ok(None)) && self.is_alive() {
                    return Ok(());
                }
                self.fail_all_pending("test mock engine process exited");
                let _ = running.child.kill();
                let _ = running.child.wait();
                *guard = None;
            }
            let mut child = command(&self.program)
                .args(&self.args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .map_err(|error| {
                    AcpError::spawn_failed(Some(&format!(
                        "start {}: {error}",
                        self.program.display()
                    )))
                })?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| AcpError::spawn_failed(Some("mock engine stdin unavailable")))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| AcpError::spawn_failed(Some("mock engine stdout unavailable")))?;
            let generation = self.shared.gen.fetch_add(1, Ordering::SeqCst) + 1;
            self.shared
                .upstream_disconnected
                .store(false, Ordering::SeqCst);
            self.shared.alive.store(true, Ordering::SeqCst);
            self.spawn_reader(stdout, generation);
            *guard = Some(Running { child, stdin });
            Ok(())
        }

        fn spawn_reader(&self, stdout: std::process::ChildStdout, generation: u64) {
            let shared = Arc::clone(&self.shared);
            std::thread::Builder::new()
                .name("acp-mock-engine-reader".into())
                .spawn(move || {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines() {
                        if shared.gen.load(Ordering::SeqCst) != generation {
                            break;
                        }
                        let Ok(line) = line else { break };
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                            continue;
                        };
                        if let Some(id) = value.get("id").and_then(Value::as_u64) {
                            let tx = shared
                                .slots
                                .lock()
                                .ok()
                                .and_then(|mut guard| guard.remove(&id));
                            if let Some(tx) = tx {
                                if let Some(result) = value.get("result") {
                                    let _ = tx.send(Ok(result.clone()));
                                } else if let Some(error) = value.get("error") {
                                    let message = error
                                        .get("message")
                                        .and_then(Value::as_str)
                                        .unwrap_or("mock engine request failed");
                                    let code =
                                        error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                                    let _ = tx.send(Err(format!("engine {code}: {message}")));
                                } else {
                                    let _ =
                                        tx.send(Err("engine response without result".to_string()));
                                }
                            }
                        } else if let Some(method) = value.get("method").and_then(Value::as_str) {
                            match method {
                                "session/update"
                                | "permission/request"
                                | "elicitation/request"
                                | "elicitation/cancelled" => {
                                    let params =
                                        value.get("params").cloned().unwrap_or(Value::Null);
                                    let tagged = serde_json::json!({
                                        "notification": method,
                                        "params": params,
                                    });
                                    shared.update_sink.emit(tagged);
                                }
                                "status/change" => {
                                    if let Ok(_lifecycle) = shared.running.lock() {
                                        if shared.gen.load(Ordering::SeqCst) == generation {
                                            match value
                                                .pointer("/params/status")
                                                .and_then(Value::as_str)
                                            {
                                                Some("disconnected" | "error") => shared
                                                    .upstream_disconnected
                                                    .store(true, Ordering::SeqCst),
                                                Some("connected") => shared
                                                    .upstream_disconnected
                                                    .store(false, Ordering::SeqCst),
                                                _ => {}
                                            }
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    if let Ok(_lifecycle) = shared.running.lock() {
                        if shared.gen.load(Ordering::SeqCst) == generation {
                            shared.alive.store(false, Ordering::SeqCst);
                            if let Ok(mut guard) = shared.slots.lock() {
                                for (_, tx) in guard.drain() {
                                    let _ = tx.send(Err("mock engine process exited".to_string()));
                                }
                            }
                        }
                    }
                })
                .ok();
        }

        fn fail_all_pending(&self, reason: &str) {
            if let Ok(mut guard) = self.shared.slots.lock() {
                for (_, tx) in guard.drain() {
                    let _ = tx.send(Err(reason.to_string()));
                }
            }
            self.shared.alive.store(false, Ordering::SeqCst);
        }

        fn send_line(&self, line: &str, expected_generation: Option<u64>) -> Result<(), AcpError> {
            let mut guard = self
                .shared
                .running
                .lock()
                .map_err(|_| AcpError::internal(Some("engine state mutex poisoned")))?;
            if expected_generation.is_some_and(|generation| generation != self.generation()) {
                return Err(AcpError::protocol(Some("acp-engine generation changed")));
            }
            let running = guard
                .as_mut()
                .ok_or_else(|| AcpError::protocol(Some("acp-engine is not running")))?;
            running
                .stdin
                .write_all(line.as_bytes())
                .and_then(|_| running.stdin.write_all(b"\n"))
                .and_then(|_| running.stdin.flush())
                .map_err(|error| AcpError::protocol(Some(&format!("write stdin: {error}"))))?;
            Ok(())
        }

        pub(super) fn request(
            &self,
            method: &str,
            params: Value,
            timeout: Duration,
        ) -> Result<Value, AcpError> {
            self.ensure_running()?;
            self.request_inner(method, params, timeout, None)
        }

        pub(super) fn request_on_generation(
            &self,
            method: &str,
            params: Value,
            timeout: Duration,
            generation: u64,
        ) -> Result<Value, AcpError> {
            self.request_inner(method, params, timeout, Some(generation))
        }

        fn request_inner(
            &self,
            method: &str,
            params: Value,
            timeout: Duration,
            expected_generation: Option<u64>,
        ) -> Result<Value, AcpError> {
            let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel();
            if let Ok(mut guard) = self.shared.slots.lock() {
                guard.insert(id, tx);
            }
            let line = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            })
            .to_string();
            if let Err(error) = self.send_line(&line, expected_generation) {
                if let Ok(mut guard) = self.shared.slots.lock() {
                    guard.remove(&id);
                }
                return Err(error);
            }
            match rx.recv_timeout(timeout) {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(message)) => Err(AcpError::protocol(Some(&message))),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Ok(mut guard) = self.shared.slots.lock() {
                        guard.remove(&id);
                    }
                    Err(AcpError::protocol(Some(&format!(
                        "engine request {method} timed out"
                    ))))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Err(AcpError::protocol(Some("engine response channel closed")))
                }
            }
        }

        pub(super) fn request_cancellable(
            &self,
            method: &str,
            params: Value,
            cancel: &AtomicBool,
        ) -> Result<Value, AcpError> {
            if cancel.load(Ordering::SeqCst) {
                return Err(AcpError::cancelled());
            }
            self.ensure_running()?;
            let id = self.shared.next_id.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel();
            if let Ok(mut guard) = self.shared.slots.lock() {
                guard.insert(id, tx);
            }
            let line = serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            })
            .to_string();
            if cancel.load(Ordering::SeqCst) {
                if let Ok(mut guard) = self.shared.slots.lock() {
                    guard.remove(&id);
                }
                return Err(AcpError::cancelled());
            }
            if let Err(error) = self.send_line(&line, None) {
                if let Ok(mut guard) = self.shared.slots.lock() {
                    guard.remove(&id);
                }
                return Err(error);
            }
            loop {
                if cancel.load(Ordering::SeqCst) {
                    if let Ok(mut guard) = self.shared.slots.lock() {
                        guard.remove(&id);
                    }
                    return Err(AcpError::cancelled());
                }
                match rx.recv_timeout(Duration::from_millis(CANCEL_POLL_MS)) {
                    Ok(Ok(value)) => return Ok(value),
                    Ok(Err(message)) => {
                        if cancel.load(Ordering::SeqCst) {
                            return Err(AcpError::cancelled());
                        }
                        return Err(AcpError::protocol(Some(&message)));
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        return Err(AcpError::protocol(Some("engine response channel closed")));
                    }
                }
            }
        }

        pub(super) fn shutdown(&self) {
            let child = self.shared.running.lock().ok().and_then(|mut guard| {
                self.fail_all_pending("engine shutting down");
                guard.take()
            });
            if let Some(mut running) = child {
                let _ = running.child.kill();
                let _ = running.child.wait();
            }
            self.shared.update_sink.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dawnsight-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn worker_exit_drains_updates_and_does_not_detach_a_newer_call() {
        let engine = SidecarEngine::new();
        let (old, previous) = engine.updates();
        engine.sink().emit(Value::from(1));
        let (current, rx) = engine.updates();
        drop(old);
        assert_eq!(previous.try_recv(), Ok(Value::from(1)));
        assert_eq!(previous.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        engine.sink().emit(Value::from(2));
        engine.sink().emit(Value::from(3));
        drop(current);
        assert_eq!(rx.try_recv(), Ok(Value::from(2)));
        assert_eq!(rx.try_recv(), Ok(Value::from(3)));
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn panicking_worker_closes_its_channel_even_without_updates() {
        let engine = SidecarEngine::new();
        let (guard, rx) = engine.updates();
        let worker = std::thread::spawn(move || {
            let _guard = guard;
            panic!("simulated request failure");
        });
        assert!(worker.join().is_err());
        assert_eq!(rx.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn cancelled_prompt_never_starts_the_engine() {
        let engine = SidecarEngine::new();
        let cancel = AtomicBool::new(true);
        let error = engine
            .request_cancellable("session/prompt", Value::Null, &cancel)
            .unwrap_err();
        assert_eq!(error.code, crate::acp::AcpErrorCode::Cancelled);
        assert_eq!(engine.generation(), 0);
    }

    #[test]
    fn native_engine_answers_ping_and_lists_runtimes() {
        assert!(engine_binary_present());
        let engine = SidecarEngine::new();
        let response = engine
            .request("ping", Value::Null, Duration::from_secs(5))
            .expect("engine ping");
        assert_eq!(
            response.get("message").and_then(Value::as_str),
            Some("pong")
        );
        let list = engine
            .request("runtimes/list", Value::Null, Duration::from_secs(5))
            .expect("engine runtimes/list");
        let runtimes = list
            .get("runtimes")
            .and_then(Value::as_array)
            .expect("runtimes array");
        assert!(runtimes
            .iter()
            .any(|entry| entry.get("id").and_then(Value::as_str) == Some("codex-native")));
        engine.shutdown();
    }

    #[test]
    fn agent_disconnect_does_not_mean_sidecar_exit_and_replacement_stays_alive() {
        let root = scratch_dir("reconnect");
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-engine.mjs");
        let engine = SidecarEngine::for_test(
            PathBuf::from("node"),
            vec![
                fixture.to_string_lossy().into_owned(),
                root.join("calls.ndjson").to_string_lossy().into_owned(),
            ],
        );
        let timeout = Duration::from_secs(5);
        let status = |name| {
            engine
                .request(
                    "fixture/agent-status",
                    serde_json::json!({"status": name}),
                    timeout,
                )
                .unwrap();
        };
        status("connected");
        let old_generation = engine.generation();
        assert!(engine.agent_is_available());
        status("disconnected");
        assert!(engine.is_alive());
        assert!(!engine.agent_is_available());
        assert_eq!(engine.generation(), old_generation);
        status("connected");
        assert!(engine.agent_is_available());
        assert!(engine
            .request("fixture/exit", Value::Null, timeout)
            .is_err());
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let engine = engine.clone();
                std::thread::spawn(move || engine.request("ping", Value::Null, timeout))
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap().unwrap()["message"], "pong");
        }
        assert!(engine.is_alive());
        assert_eq!(engine.generation(), old_generation + 1);
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&root);
    }
}
