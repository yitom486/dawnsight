//! In-process Rust ACP engine backed by `turnforge::runtime` and
//! `turnforge::native`, replacing the external Bun-compiled `acp-engine`
//! sidecar while preserving Dawnsight's JSON-RPC control surface.

mod catalog;
mod projection;
mod session;

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::mpsc as tokio_mpsc;

use super::error::AcpError;
use session::{worker_main, Command, WorkerShared};

const CANCEL_POLL_MS: u64 = 200;

struct WorkerHandle {
    tx: tokio_mpsc::UnboundedSender<Command>,
    thread: Option<JoinHandle<()>>,
}

struct Shared {
    shared: Arc<WorkerShared>,
    worker: Mutex<Option<WorkerHandle>>,
    alive: AtomicBool,
    retired: AtomicBool,
    gen: AtomicU64,
}

#[derive(Clone)]
pub(crate) struct NativeEngine {
    inner: Arc<Shared>,
}

impl NativeEngine {
    pub(crate) fn new() -> Self {
        Self {
            inner: Arc::new(Shared {
                shared: Arc::new(WorkerShared::new()),
                worker: Mutex::new(None),
                alive: AtomicBool::new(false),
                retired: AtomicBool::new(false),
                gen: AtomicU64::new(0),
            }),
        }
    }

    pub(crate) fn is_alive(&self) -> bool {
        self.inner.alive.load(Ordering::SeqCst)
    }

    pub(crate) fn agent_is_available(&self) -> bool {
        self.is_alive()
            && !self
                .inner
                .shared
                .upstream_disconnected
                .load(Ordering::SeqCst)
    }

    pub(crate) fn generation(&self) -> u64 {
        self.inner.gen.load(Ordering::SeqCst)
    }

    pub(super) fn update_sink(&self) -> &super::engine::UpdateSink {
        &self.inner.shared.update_sink
    }

    pub(crate) fn ensure_running(&self) -> Result<(), AcpError> {
        let mut guard = self
            .inner
            .worker
            .lock()
            .map_err(|_| AcpError::internal(Some("native engine mutex poisoned")))?;
        // A profile close must also cover calls that were preparing their
        // request before shutdown and still hold an engine clone.
        if self.inner.retired.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        if let Some(worker) = guard.as_ref() {
            if !worker.tx.is_closed() && self.is_alive() {
                return Ok(());
            }
        }
        let (tx, rx) = tokio_mpsc::unbounded_channel();
        let worker_shared = Arc::clone(&self.inner.shared);
        let inner_alive = Arc::clone(&self.inner);
        let generation = self.inner.gen.fetch_add(1, Ordering::SeqCst) + 1;
        worker_shared
            .upstream_disconnected
            .store(false, Ordering::SeqCst);
        worker_shared.connected.store(false, Ordering::SeqCst);
        self.inner.alive.store(true, Ordering::SeqCst);

        let thread = std::thread::Builder::new()
            .name("dawnsight-turnforge-acp".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(error) => {
                        tracing::error!(%error, "failed to create turnforge tokio runtime");
                        inner_alive.alive.store(false, Ordering::SeqCst);
                        return;
                    }
                };
                let local = tokio::task::LocalSet::new();
                rt.block_on(local.run_until(worker_main(rx, worker_shared)));
                if inner_alive.gen.load(Ordering::SeqCst) == generation {
                    inner_alive.alive.store(false, Ordering::SeqCst);
                }
            })
            .map_err(|error| {
                self.inner.alive.store(false, Ordering::SeqCst);
                AcpError::spawn_failed(Some(&format!("spawn native ACP worker: {error}")))
            })?;

        *guard = Some(WorkerHandle {
            tx,
            thread: Some(thread),
        });
        tracing::info!(generation, "in-process turnforge ACP engine started");
        Ok(())
    }

    pub(crate) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AcpError> {
        self.ensure_running()?;
        self.request_inner(method, params, timeout, None)
    }

    pub(crate) fn request_on_generation(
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
        if self.inner.retired.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        if expected_generation.is_some_and(|g| g != self.generation()) {
            return Err(AcpError::protocol(Some("acp-engine generation changed")));
        }
        // Fast-path interactive responses and cancellation directly so they can
        // never queue behind a blocking custom-ACP turn.
        match method {
            "permission/respond" => {
                return self
                    .inner
                    .shared
                    .respond_permission(&params)
                    .map_err(|msg| AcpError::protocol(Some(&msg)));
            }
            "elicitation/respond" => {
                return self
                    .inner
                    .shared
                    .respond_elicitation(&params)
                    .map_err(|msg| AcpError::protocol(Some(&msg)));
            }
            "session/cancel" => {
                return self
                    .inner
                    .shared
                    .cancel_session(&params)
                    .map_err(|msg| AcpError::protocol(Some(&msg)));
            }
            _ => {}
        }

        let tx = {
            let guard = self
                .inner
                .worker
                .lock()
                .map_err(|_| AcpError::internal(Some("native engine mutex poisoned")))?;
            if expected_generation.is_some_and(|g| g != self.generation()) {
                return Err(AcpError::protocol(Some("acp-engine generation changed")));
            }
            guard
                .as_ref()
                .map(|w| w.tx.clone())
                .ok_or_else(|| AcpError::protocol(Some("acp-engine is not running")))?
        };
        let (reply_tx, reply_rx) = std_mpsc::channel();
        tx.send(Command {
            method: method.to_string(),
            params,
            reply: reply_tx,
        })
        .map_err(|_| AcpError::protocol(Some("acp-engine worker closed")))?;

        match reply_rx.recv_timeout(timeout) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(message)) => Err(AcpError::protocol(Some(&message))),
            Err(std_mpsc::RecvTimeoutError::Timeout) => Err(AcpError::protocol(Some(&format!(
                "engine request {method} timed out"
            )))),
            Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                Err(AcpError::protocol(Some("engine response channel closed")))
            }
        }
    }

    pub(crate) fn request_cancellable(
        &self,
        method: &str,
        params: Value,
        cancel: &AtomicBool,
    ) -> Result<Value, AcpError> {
        if cancel.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        self.ensure_running()?;
        if cancel.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        let tx = {
            let guard = self
                .inner
                .worker
                .lock()
                .map_err(|_| AcpError::internal(Some("native engine mutex poisoned")))?;
            guard
                .as_ref()
                .map(|w| w.tx.clone())
                .ok_or_else(|| AcpError::protocol(Some("acp-engine is not running")))?
        };
        let (reply_tx, reply_rx) = std_mpsc::channel();
        tx.send(Command {
            method: method.to_string(),
            params,
            reply: reply_tx,
        })
        .map_err(|_| AcpError::protocol(Some("acp-engine worker closed")))?;

        loop {
            if cancel.load(Ordering::SeqCst) {
                return Err(AcpError::cancelled());
            }
            match reply_rx.recv_timeout(Duration::from_millis(CANCEL_POLL_MS)) {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(message)) => {
                    if cancel.load(Ordering::SeqCst) {
                        return Err(AcpError::cancelled());
                    }
                    return Err(AcpError::protocol(Some(&message)));
                }
                Err(std_mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std_mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(AcpError::protocol(Some("engine response channel closed")));
                }
            }
        }
    }

    pub(crate) fn retire(&self) {
        self.inner.retired.store(true, Ordering::SeqCst);
        self.shutdown();
    }

    pub(crate) fn shutdown(&self) {
        self.inner.shared.clear_pending();
        let worker = self
            .inner
            .worker
            .lock()
            .ok()
            .and_then(|mut guard| guard.take());
        self.inner.alive.store(false, Ordering::SeqCst);
        self.inner
            .shared
            .upstream_disconnected
            .store(true, Ordering::SeqCst);
        self.inner.shared.connected.store(false, Ordering::SeqCst);
        if let Some(mut handle) = worker {
            let (reply_tx, reply_rx) = std_mpsc::channel();
            let _ = handle.tx.send(Command {
                method: "__shutdown__".to_string(),
                params: json!(null),
                reply: reply_tx,
            });
            drop(handle.tx);
            let _ = reply_rx.recv_timeout(Duration::from_secs(3));
            if let Some(thread) = handle.thread.take() {
                let _ = thread.join();
            }
        }
        self.update_sink().clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_chat_engine_cannot_be_restarted_by_an_outstanding_clone() {
        let engine = NativeEngine::new();
        engine.ensure_running().unwrap();
        let stale = engine.clone();
        let generation = engine.generation();
        engine.retire();
        assert!(stale.ensure_running().is_err());
        assert!(!stale.agent_is_available());
        assert_eq!(stale.generation(), generation);
    }
}
