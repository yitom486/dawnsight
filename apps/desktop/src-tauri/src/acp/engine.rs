//! `acp-engine` sidecar driver (newline JSON-RPC over stdio).
//!
//! The engine is built from `@yitom/acp-client` (`scripts/build-acp-engine.mjs`)
//! and runs as a Tauri `externalBin` sidecar (on Linux a bundled data file, see
//! [`engine_candidates`]). This driver owns its process:
//! request/response matching, notification dispatch (session updates,
//! permission requests, status changes), lazy spawn and shutdown.
//!
//! Updates and permission requests are fanned out to the currently installed
//! update sink (one live chat call at a time, guarded by the service busy
//! flag). Everything else is traced.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use dawnsight_media::process::command;
use serde_json::Value;

use super::error::AcpError;

const REQUEST_TIMEOUT_SECS: u64 = 120;
const CANCEL_POLL_MS: u64 = 200;

type PendingTx = mpsc::Sender<Result<Value, String>>;

/// Resolve the sidecar binary path.
///
/// 1. `DAWNSIGHT_ACP_ENGINE` env override (absolute path, dev/tests).
/// 2. Then the first existing file from [`engine_candidates`].
pub fn resolve_engine_path() -> Result<PathBuf, AcpError> {
    if let Some(path) = std::env::var_os("DAWNSIGHT_ACP_ENGINE").map(PathBuf::from) {
        if path.is_file() {
            return Ok(path);
        }
        return Err(AcpError::spawn_failed(Some(&format!(
            "DAWNSIGHT_ACP_ENGINE is not a file: {}",
            path.display()
        ))));
    }
    let exe = std::env::current_exe().ok();
    let exe_dir = exe.as_deref().and_then(Path::parent);
    let cwd = std::env::current_dir().ok();
    engine_candidates(exe_dir, cwd.as_deref())
        .into_iter()
        .find(|candidate| candidate.is_file())
        .ok_or_else(|| {
            AcpError::not_configured(Some(
                "acp-engine sidecar binary is missing; run node scripts/build-acp-engine.mjs",
            ))
        })
}

/// Where the sidecar can live, in lookup order.
///
/// - Installed Windows/macOS builds: Tauri bundles `externalBin` next to the
///   main executable *without* the target-triple suffix (`acp-engine[.exe]`).
/// - `acp-engine-<triple>[.exe]` next to the executable or in `bin/`
///   (unbundled release builds and older layouts).
/// - Linux deb/rpm/AppImage: `tauri.linux.conf.json` ships it as
///   `/usr/share/dawnsight/acp-engine`, i.e. `../share/dawnsight` from the
///   executable. It is kept out of `usr/bin` because linuxdeploy rewrites the
///   rpath of everything there, which breaks the bun-compiled binary.
/// - Dev tree walk-up from the working directory: `src-tauri/bin/...`.
fn engine_candidates(exe_dir: Option<&Path>, cwd: Option<&Path>) -> Vec<PathBuf> {
    let file_name = engine_file_name();
    let bundled_name = if cfg!(windows) {
        "acp-engine.exe"
    } else {
        "acp-engine"
    };
    let mut candidates = Vec::new();
    if let Some(dir) = exe_dir {
        candidates.push(dir.join(bundled_name));
        candidates.push(dir.join(&file_name));
        candidates.push(dir.join("bin").join(&file_name));
        if cfg!(target_os = "linux") {
            candidates.push(
                dir.join("..")
                    .join("share")
                    .join("dawnsight")
                    .join("acp-engine"),
            );
        }
    }
    let mut dir = cwd;
    for _ in 0..6 {
        let Some(parent) = dir else { break };
        candidates.push(
            parent
                .join("apps")
                .join("desktop")
                .join("src-tauri")
                .join("bin")
                .join(&file_name),
        );
        candidates.push(parent.join("src-tauri").join("bin").join(&file_name));
        dir = parent.parent();
    }
    candidates
}

fn engine_file_name() -> String {
    let triple = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "x86_64-pc-windows-msvc",
        ("windows", "aarch64") => "aarch64-pc-windows-msvc",
        ("macos", "aarch64") => "aarch64-apple-darwin",
        ("macos", "x86_64") => "x86_64-apple-darwin",
        ("linux", "x86_64") => "x86_64-unknown-linux-gnu",
        ("linux", "aarch64") => "aarch64-unknown-linux-gnu",
        (os, arch) => return format!("acp-engine-{arch}-{os}"),
    };
    if std::env::consts::OS == "windows" {
        format!("acp-engine-{triple}.exe")
    } else {
        format!("acp-engine-{triple}")
    }
}

pub fn engine_binary_present() -> bool {
    resolve_engine_path().is_ok()
}

struct Running {
    child: Child,
    stdin: ChildStdin,
}

struct Shared {
    next_id: AtomicU64,
    slots: Mutex<HashMap<u64, PendingTx>>,
    running: Mutex<Option<Running>>,
    update_sink: Mutex<Option<mpsc::Sender<Value>>>,
    alive: AtomicBool,
    upstream_disconnected: AtomicBool,
    steering_runtimes: Mutex<(u64, Vec<String>)>,
    /// Incremented on every fresh spawn. Lets the service tell a live
    /// engine from a respawned one holding no client or sessions.
    gen: AtomicU64,
}

#[derive(Clone)]
pub struct SidecarEngine {
    shared: Arc<Shared>,
    #[cfg(test)]
    test_command: Option<(PathBuf, Vec<String>)>,
}

impl SidecarEngine {
    pub fn new() -> Self {
        Self {
            #[cfg(test)]
            test_command: None,
            shared: Arc::new(Shared {
                next_id: AtomicU64::new(1),
                slots: Mutex::new(HashMap::new()),
                running: Mutex::new(None),
                update_sink: Mutex::new(None),
                alive: AtomicBool::new(false),
                upstream_disconnected: AtomicBool::new(false),
                steering_runtimes: Mutex::default(),
                gen: AtomicU64::new(0),
            }),
        }
    }

    pub fn is_alive(&self) -> bool {
        self.shared.alive.load(Ordering::SeqCst)
    }

    /// The sidecar can survive its Agent subprocess. A disconnected Agent
    /// invalidates cached sessions even if the sidecar PID is still alive.
    pub fn agent_is_available(&self) -> bool {
        self.is_alive() && !self.shared.upstream_disconnected.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn for_test(program: PathBuf, args: Vec<String>) -> Self {
        Self {
            test_command: Some((program, args)),
            ..Self::new()
        }
    }

    /// Current engine generation (0 = never spawned).
    pub fn generation(&self) -> u64 {
        self.shared.gen.load(Ordering::SeqCst)
    }

    pub fn supports_steering(&self, runtime: &str, generation: u64) -> bool {
        self.shared
            .steering_runtimes
            .lock()
            .ok()
            .is_some_and(|capabilities| {
                capabilities.0 == generation && capabilities.1.iter().any(|id| id == runtime)
            })
    }

    /// Install the notification sink for the current call (prompt / load).
    pub fn set_update_sink(&self, tx: mpsc::Sender<Value>) {
        if let Ok(mut sink) = self.shared.update_sink.lock() {
            *sink = Some(tx);
        }
    }

    pub fn clear_update_sink(&self) {
        if let Ok(mut sink) = self.shared.update_sink.lock() {
            *sink = None;
        }
    }

    /// Spawn the engine if it is not running. Cheap to call repeatedly.
    pub fn ensure_running(&self) -> Result<(), AcpError> {
        let mut guard = self
            .shared
            .running
            .lock()
            .map_err(|_| AcpError::internal(Some("engine state mutex poisoned")))?;
        if let Some(running) = guard.as_mut() {
            if matches!(running.child.try_wait(), Ok(None)) && self.is_alive() {
                return Ok(());
            }
            // Serialize reaping and replacement. A second caller must not
            // discard a sidecar that was just spawned by the first.
            self.fail_all_pending("acp-engine process exited");
            let _ = running.child.kill();
            let _ = running.child.wait();
            *guard = None;
        }
        #[cfg(test)]
        let (path, args) = match &self.test_command {
            Some((path, args)) => (path.clone(), args.clone()),
            None => (resolve_engine_path()?, Vec::new()),
        };
        #[cfg(not(test))]
        let (path, args) = (resolve_engine_path()?, Vec::<String>::new());
        let mut child = command(&path)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| {
                AcpError::spawn_failed(Some(&format!("start {}: {error}", path.display())))
            })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::spawn_failed(Some("acp-engine stdin unavailable")))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::spawn_failed(Some("acp-engine stdout unavailable")))?;
        let stderr = child.stderr.take();
        let generation = self.shared.gen.fetch_add(1, Ordering::SeqCst) + 1;
        self.shared
            .upstream_disconnected
            .store(false, Ordering::SeqCst);
        self.shared.alive.store(true, Ordering::SeqCst);
        self.spawn_reader(stdout, generation);
        if let Some(stderr) = stderr {
            // Engine diagnostics must never vanish into a null pipe again:
            // a silent connect failure once cost a full blind debug round.
            std::thread::Builder::new()
                .name("acp-engine-stderr".into())
                .spawn(move || {
                    let reader = BufReader::new(stderr);
                    for line in reader.lines().map_while(Result::ok) {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            tracing::debug!(engine_stderr = %trimmed, "acp-engine");
                        }
                    }
                })
                .ok();
        }
        *guard = Some(Running { child, stdin });
        tracing::info!(engine = %path.display(), "acp-engine sidecar started");
        Ok(())
    }

    fn spawn_reader(&self, stdout: std::process::ChildStdout, generation: u64) {
        let shared = Arc::clone(&self.shared);
        std::thread::Builder::new()
            .name("acp-engine-reader".into())
            .spawn(move || {
                let reader = BufReader::new(stdout);
                for line in reader.lines() {
                    if shared.gen.load(Ordering::SeqCst) != generation {
                        break;
                    }
                    let line = match line {
                        Ok(line) => line,
                        Err(error) => {
                            tracing::warn!(%error, "acp-engine stdout read failed");
                            break;
                        }
                    };
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let value: Value = match serde_json::from_str(trimmed) {
                        Ok(value) => value,
                        Err(error) => {
                            tracing::debug!(%error, "acp-engine skipping non-JSON stdout line");
                            continue;
                        }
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
                                    .unwrap_or("acp-engine request failed");
                                let code =
                                    error.get("code").and_then(Value::as_i64).unwrap_or(-32000);
                                let _ = tx.send(Err(format!("engine {code}: {message}")));
                            } else {
                                let _ = tx.send(Err("engine response without result".to_string()));
                            }
                        }
                    } else if let Some(method) = value.get("method").and_then(Value::as_str) {
                        match method {
                            "ready" => {
                                tracing::info!("acp-engine ready");
                            }
                            "dawnsight/runtime_capabilities" => {
                                if let Some(runtimes) =
                                    value.pointer("/params/steering").and_then(Value::as_array)
                                {
                                    if let Ok(mut capabilities) = shared.steering_runtimes.lock() {
                                        if generation >= capabilities.0 {
                                            *capabilities = (
                                                generation,
                                                runtimes
                                                    .iter()
                                                    .filter_map(Value::as_str)
                                                    .map(str::to_owned)
                                                    .collect(),
                                            );
                                        }
                                    }
                                }
                            }
                            "session/update"
                            | "permission/request"
                            | "elicitation/request"
                            | "elicitation/cancelled" => {
                                let params = value.get("params").cloned().unwrap_or(Value::Null);
                                // Tag notifications so the service can route them.
                                let tagged = serde_json::json!({
                                    "notification": method,
                                    "params": params,
                                });
                                if let Ok(guard) = shared.update_sink.lock() {
                                    if let Some(tx) = guard.as_ref() {
                                        let _ = tx.send(tagged);
                                    }
                                }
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
                                tracing::debug!(params = ?value.get("params"), "engine status");
                            }
                            "stderr/line" => {
                                if let Some(line) = value
                                    .get("params")
                                    .and_then(|params| params.get("line"))
                                    .and_then(Value::as_str)
                                {
                                    tracing::debug!(agent_stderr = %line, "agent stderr");
                                }
                            }
                            _ => {
                                tracing::debug!(method, "ignoring engine notification");
                            }
                        }
                    }
                }
                if let Ok(_lifecycle) = shared.running.lock() {
                    if shared.gen.load(Ordering::SeqCst) == generation {
                        if shared.alive.swap(false, Ordering::SeqCst) {
                            tracing::warn!(generation, "acp-engine reader stopped unexpectedly");
                        }
                        if let Ok(mut guard) = shared.slots.lock() {
                            for (_, tx) in guard.drain() {
                                let _ = tx.send(Err("acp-engine process exited".to_string()));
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
            .map_err(|error| AcpError::protocol(Some(&format!("write engine stdin: {error}"))))?;
        Ok(())
    }

    /// Send a request and wait for its response (bounded by `timeout`).
    pub fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AcpError> {
        self.ensure_running()?;
        self.request_inner(method, params, timeout, None)
    }

    /// Use the existing peer only; a new process doesn't own its active turn.
    pub fn request_on_generation(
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

    /// Default-timeout request shorthand for quick control calls.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, AcpError> {
        self.request(method, params, Duration::from_secs(REQUEST_TIMEOUT_SECS))
    }

    /// Long-running request (prompt): polls the cancel flag while waiting so
    /// `acp_cancel` resolves promptly; the late engine response is dropped.
    pub fn request_cancellable(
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
        // Encoding an image prompt can take long enough for a user to cancel.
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

    /// Terminate the engine (app shutdown). Best effort, never blocks.
    pub fn shutdown(&self) {
        let child = self.shared.running.lock().ok().and_then(|mut guard| {
            self.fail_all_pending("engine shutting down");
            guard.take()
        });
        if let Some(mut running) = child {
            let _ = running.child.kill();
            let _ = running.child.wait();
        }
        self.clear_update_sink();
    }
}

impl Default for SidecarEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("dawnsight-engine-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    #[test]
    fn cancelled_prompt_never_starts_the_sidecar() {
        let engine = SidecarEngine::new();
        let cancel = AtomicBool::new(true);
        let error = engine
            .request_cancellable("session/prompt", Value::Null, &cancel)
            .unwrap_err();
        assert_eq!(error.code, crate::acp::AcpErrorCode::Cancelled);
        assert_eq!(engine.generation(), 0);
        assert!(engine.shared.slots.lock().unwrap().is_empty());
    }

    #[test]
    fn bundled_name_next_to_the_executable_is_tried_first() {
        let exe_dir = Path::new("install");
        let candidates = engine_candidates(Some(exe_dir), None);
        let bundled = if cfg!(windows) {
            "acp-engine.exe"
        } else {
            "acp-engine"
        };
        assert_eq!(candidates[0], exe_dir.join(bundled));
        assert_eq!(candidates[1], exe_dir.join(engine_file_name()));
    }

    #[test]
    fn linux_looks_in_share_and_other_platforms_do_not() {
        let exe_dir = Path::new("usr").join("bin");
        let share = exe_dir
            .join("..")
            .join("share")
            .join("dawnsight")
            .join("acp-engine");
        let candidates = engine_candidates(Some(&exe_dir), None);
        assert_eq!(candidates.contains(&share), cfg!(target_os = "linux"));
    }

    /// Regression for 0.4.2: an installed build has `acp-engine[.exe]`
    /// (triple stripped by the bundler) beside the app and no dev tree.
    #[test]
    fn installed_layout_resolves_the_bundled_sidecar() {
        let install = scratch_dir("installed");
        let bundled = install.join(if cfg!(windows) {
            "acp-engine.exe"
        } else {
            "acp-engine"
        });
        std::fs::write(&bundled, b"stub").expect("stub sidecar");

        let found = engine_candidates(Some(&install), None)
            .into_iter()
            .find(|candidate| candidate.is_file());

        assert_eq!(found.as_deref(), Some(bundled.as_path()));
        let _ = std::fs::remove_dir_all(&install);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_package_layout_resolves_the_share_sidecar() {
        let root = scratch_dir("linux-package");
        let bin = root.join("usr").join("bin");
        let share = root.join("usr").join("share").join("dawnsight");
        std::fs::create_dir_all(&bin).expect("bin");
        std::fs::create_dir_all(&share).expect("share");
        std::fs::write(share.join("acp-engine"), b"stub").expect("stub sidecar");

        let found = engine_candidates(Some(&bin), None)
            .into_iter()
            .find(|candidate| candidate.is_file())
            .expect("sidecar found");

        assert_eq!(
            std::fs::canonicalize(found).expect("canonical"),
            std::fs::canonicalize(share.join("acp-engine")).expect("canonical")
        );
        let _ = std::fs::remove_dir_all(&root);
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

    fn test_engine() -> Option<SidecarEngine> {
        if resolve_engine_path().is_err() {
            return None;
        }
        Some(SidecarEngine::new())
    }

    #[test]
    fn engine_resolves_bundled_binary() {
        if test_engine().is_none() {
            eprintln!("SKIP: acp-engine binary not built; run node scripts/build-acp-engine.mjs");
        }
    }

    #[test]
    fn engine_answers_ping() {
        let Some(engine) = test_engine() else {
            eprintln!("SKIP: acp-engine binary missing");
            return;
        };
        let response = engine
            .request("ping", Value::Null, Duration::from_secs(30))
            .expect("engine ping");
        assert_eq!(
            response.get("message").and_then(Value::as_str),
            Some("pong")
        );
        engine.shutdown();
    }

    #[test]
    fn engine_lists_runtimes() {
        let Some(engine) = test_engine() else {
            eprintln!("SKIP: acp-engine binary missing");
            return;
        };
        let response = engine
            .request("runtimes/list", Value::Null, Duration::from_secs(30))
            .expect("engine runtimes/list");
        let runtimes = response
            .get("runtimes")
            .and_then(Value::as_array)
            .expect("runtimes array");
        assert!(!runtimes.is_empty());
        assert!(runtimes
            .iter()
            .any(|entry| entry.get("id").and_then(Value::as_str).is_some()));
        engine.shutdown();
    }

    /// Full driver roundtrip against real Codex: connect -> open -> prompt.
    /// This is the test that would have caught the `.data` vs `.value`
    /// contract break. Needs the engine binary, Codex login and network.
    /// Run explicitly:
    /// `cargo test -p dawnsight-app --lib -- --ignored engine_codex_roundtrip`.
    #[test]
    #[ignore = "needs acp-engine binary + logged-in codex + network (~2min)"]
    fn engine_codex_roundtrip() {
        let Some(engine) = test_engine() else {
            eprintln!("SKIP: acp-engine binary missing");
            return;
        };
        let workspace =
            std::env::temp_dir().join(format!("dawnsight-engine-test-{}", std::process::id()));
        std::fs::create_dir_all(&workspace).expect("test workspace");
        roundtrip_on(&engine, &workspace);
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&workspace);
    }

    /// CJK media directories hash to an ASCII agent workspace; the prompt
    /// must answer in seconds, not minutes (regression: 117s on a raw CJK
    /// cwd with the same model/prompt). Same live requirements as above.
    /// Run explicitly:
    /// `cargo test -p dawnsight-app --lib -- --ignored engine_cjk_workspace_roundtrip`.
    #[test]
    #[ignore = "needs acp-engine binary + logged-in codex + network (~2min)"]
    fn engine_cjk_workspace_roundtrip() {
        let Some(engine) = test_engine() else {
            eprintln!("SKIP: acp-engine binary missing");
            return;
        };
        let media_dir =
            std::env::temp_dir().join(format!("dawnsight-cjk-电视剧测试-{}", std::process::id()));
        std::fs::create_dir_all(&media_dir).expect("cjk media dir");
        let workspace = crate::acp::workspace::resolve_agent_workspace(media_dir.to_str())
            .expect("hashed workspace");
        assert!(
            workspace.to_string_lossy().is_ascii(),
            "agent workspace must be ASCII, got {}",
            workspace.display()
        );
        let started = std::time::Instant::now();
        roundtrip_on(&engine, &workspace);
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(90),
            "CJK-hashed workspace prompt took too long: {elapsed:?}"
        );
        engine.shutdown();
        let _ = std::fs::remove_dir_all(&media_dir);
        let _ = std::fs::remove_dir_all(&workspace);
    }

    fn roundtrip_on(engine: &SidecarEngine, workspace: &std::path::Path) {
        let connected = engine
            .request(
                "client/connect",
                serde_json::json!({
                    "runtime": "codex-acp",
                    "workspaceRoot": workspace.to_string_lossy(),
                    "clientInfo": { "name": "dawnsight-test", "version": "0.0.0" },
                }),
                Duration::from_secs(150),
            )
            .expect("engine client/connect");
        assert_eq!(
            connected.get("status").and_then(Value::as_str),
            Some("connected")
        );
        let opened = engine
            .request(
                "session/open",
                serde_json::json!({ "resumeSessionId": null, "mcpServers": [] }),
                Duration::from_secs(150),
            )
            .expect("engine session/open");
        let session_id = opened
            .get("sessionId")
            .and_then(Value::as_str)
            .expect("open returns sessionId")
            .to_string();
        assert!(!session_id.is_empty());
        let answered = engine
            .request(
                "session/prompt",
                serde_json::json!({
                    "sessionId": session_id,
                    "promptText": "Reply with exactly: ENGINE_OK",
                    "timeoutMs": 120000,
                }),
                Duration::from_secs(180),
            )
            .expect("engine session/prompt");
        assert!(
            answered.get("result").is_some(),
            "prompt returns a result, got: {answered}"
        );
        let _ = engine.call("client/disconnect", Value::Null);
    }
}
