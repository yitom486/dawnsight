//! agentpools-backed [`dawnsight_core::AgentInvoker`] for background AI jobs
//! running over Dawnsight's in-process `turnforge` ACP engine.
//!
//! Subtitle workshop (translate/proofread) and the library resolver run
//! data-only isolated prompts through a per-job pool (4 workers, unattended
//! permissions). Each worker owns an in-process Rust `SidecarEngine` worker
//! thread and drops cleanly when the job finishes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::Duration;

use agentpools::{
    AgentBackend, AgentPool, AgentSession, CancellationToken, PoolConfig, SessionLease,
};
use dawnsight_core::{AgentConversation, AgentInvoker, AgentTaskError, IsolatedAgentTask};
use serde_json::{json, Value};

use crate::acp::service::{AcpService, EngineRuntime};
use crate::acp::SidecarEngine;
use crate::agent_stub::AgentProfilesHint;

/// Workers per job pool (matches the previous workshop default).
pub const WORKSHOP_POOL_SIZE: usize = 4;

const PROMPT_TIMEOUT_MS: u64 = 600_000;

/// Pool construction inputs. `mcp_servers` carries opaque ACP MCP server
/// objects for tool-using sessions; data-only workshops pass an empty vec.
pub struct PoolSpec<'a> {
    pub profiles: &'a AgentProfilesHint,
    pub profile_id: &'a str,
    pub model_id: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    pub mcp_servers: Vec<serde_json::Value>,
    /// Optional Code Mode (PTC) override passed to `session/open.codeMode`.
    pub code_mode: Option<bool>,
    /// Preserved for caller API compatibility; in-process Rust workers are
    /// lightweight threads and never spawn an external Bun sidecar.
    pub shared_process: bool,
}

#[derive(Clone, Debug)]
struct PoolEngineConfig {
    workspace: PathBuf,
    engine_runtime: String,
    custom_command: Option<String>,
    custom_args: Vec<String>,
    env: BTreeMap<String, String>,
    mcp_servers: Vec<Value>,
    code_mode: Option<bool>,
    host_capabilities: Value,
    auto_approve_permissions: bool,
    ephemeral: bool,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Debug)]
enum PoolBackendError {
    InvalidConfig(String),
    Cancelled,
    NoOutput,
    Failed(String),
}

impl std::fmt::Display for PoolBackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "invalid config: {msg}"),
            Self::Cancelled => write!(f, "cancelled"),
            Self::NoOutput => write!(f, "agent returned no text"),
            Self::Failed(msg) => write!(f, "{msg}"),
        }
    }
}

struct InProcessAcpBackend;

struct InProcessAcpSession {
    engine: SidecarEngine,
    session_id: String,
    ephemeral: bool,
}

impl AgentBackend for InProcessAcpBackend {
    type Config = PoolEngineConfig;
    type Request = String;
    type Response = String;
    type Error = PoolBackendError;
    type Session = InProcessAcpSession;

    fn open(&self, config: &Self::Config) -> Result<Self::Session, Self::Error> {
        self.open_with_cancellation(config, &CancellationToken::default())
    }

    fn open_with_cancellation(
        &self,
        config: &Self::Config,
        cancellation: &CancellationToken,
    ) -> Result<Self::Session, Self::Error> {
        if cancellation.is_cancelled() {
            return Err(PoolBackendError::Cancelled);
        }
        let engine = SidecarEngine::new();
        engine
            .ensure_running()
            .map_err(|e| PoolBackendError::Failed(e.details.unwrap_or(e.message)))?;

        let mut connect_params = json!({
            "runtime": config.engine_runtime,
            "workspaceRoot": config.workspace.to_string_lossy(),
            "clientInfo": { "name": "dawnsight-desktop", "version": env!("CARGO_PKG_VERSION") },
            "hostCapabilities": config.host_capabilities,
        });
        if let Some(cmd) = &config.custom_command {
            connect_params["customCommand"] = json!(cmd);
            connect_params["customArgs"] = json!(config.custom_args);
        }
        if !config.env.is_empty() {
            connect_params["env"] = json!(config.env);
        }
        if let Err(err) = engine.call("client/connect", connect_params) {
            engine.shutdown();
            let detail = err.details.unwrap_or(err.message);
            if err.code == crate::acp::AcpErrorCode::NotConfigured {
                return Err(PoolBackendError::InvalidConfig(detail));
            }
            return Err(PoolBackendError::Failed(detail));
        }

        let mut open_params = json!({
            "resumeSessionId": Value::Null,
            "mcpServers": config.mcp_servers,
            "permissionMode": if config.auto_approve_permissions { "auto" } else { "manual" },
        });
        if let Some(enabled) = config.code_mode {
            open_params["codeMode"] = json!(if enabled { "on" } else { "off" });
        }
        if config.engine_runtime == "codex-native" {
            open_params["nativeOptions"] = json!({
                "ephemeral": config.ephemeral,
                "sandbox": "read-only",
                "approvalPolicy": "never",
            });
        }
        let opened = match engine.call("session/open", open_params) {
            Ok(resp) => resp,
            Err(err) => {
                engine.shutdown();
                return Err(PoolBackendError::Failed(err.details.unwrap_or(err.message)));
            }
        };
        let Some(session_id) = opened
            .get("sessionId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
        else {
            engine.shutdown();
            return Err(PoolBackendError::Failed(
                "session/open response missing sessionId".to_string(),
            ));
        };

        let mut advertised = crate::acp::config::response_options(&opened).ok();
        if let Some(model) = &config.model {
            let config_id = advertised
                .as_ref()
                .map(crate::acp::config::model_config_id)
                .unwrap_or("model");
            if let Ok(resp) = engine.call(
                "session/set_config",
                json!({ "sessionId": session_id, "configId": config_id, "value": model }),
            ) {
                advertised = crate::acp::config::response_options(&resp)
                    .ok()
                    .or(advertised);
            }
        }
        if let Some(effort) = &config.effort {
            if let Some(config_id) = advertised
                .as_ref()
                .and_then(|opts| crate::acp::config::effort_config_id(opts, effort))
            {
                let _ = engine.call(
                    "session/set_config",
                    json!({ "sessionId": session_id, "configId": config_id, "value": effort }),
                );
            }
        }

        Ok(InProcessAcpSession {
            engine,
            session_id,
            ephemeral: config.ephemeral,
        })
    }
}

impl AgentSession<String, String, PoolBackendError> for InProcessAcpSession {
    fn run(
        &mut self,
        prompt: String,
        cancellation: &CancellationToken,
    ) -> Result<String, PoolBackendError> {
        if cancellation.is_cancelled() {
            return Err(PoolBackendError::Cancelled);
        }
        let (tx, rx) = mpsc::channel();
        self.engine.set_update_sink(tx);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let engine = self.engine.clone();
        let session_id = self.session_id.clone();
        let flag_for_worker = Arc::clone(&cancel_flag);
        let worker = std::thread::Builder::new()
            .name("acp-pool-prompt".into())
            .spawn(move || {
                engine.request_cancellable(
                    "session/prompt",
                    json!({
                        "sessionId": session_id,
                        "promptText": prompt,
                        "timeoutMs": PROMPT_TIMEOUT_MS,
                    }),
                    &flag_for_worker,
                )
            })
            .map_err(|e| PoolBackendError::Failed(format!("spawn pool prompt: {e}")))?;

        let mut text = String::new();
        loop {
            if cancellation.is_cancelled() {
                cancel_flag.store(true, Ordering::SeqCst);
                let _ = self.engine.request(
                    "session/cancel",
                    json!({ "sessionId": self.session_id }),
                    Duration::from_secs(2),
                );
                break;
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(note) => {
                    if note.get("notification").and_then(Value::as_str)
                        == Some("permission/request")
                    {
                        auto_approve(&self.engine, note.get("params").unwrap_or(&Value::Null));
                    } else if note.get("notification").and_then(Value::as_str)
                        == Some("session/update")
                    {
                        for ev in crate::acp::updates::project_session_update(
                            note.get("params").unwrap_or(&Value::Null),
                        ) {
                            if let crate::acp::AcpEvent::AgentMessage { text: chunk } = ev {
                                text.push_str(&chunk);
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if worker.is_finished() {
                        while let Ok(note) = rx.try_recv() {
                            if note.get("notification").and_then(Value::as_str)
                                == Some("session/update")
                            {
                                for ev in crate::acp::updates::project_session_update(
                                    note.get("params").unwrap_or(&Value::Null),
                                ) {
                                    if let crate::acp::AcpEvent::AgentMessage { text: chunk } = ev {
                                        text.push_str(&chunk);
                                    }
                                }
                            }
                        }
                        break;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        self.engine.clear_update_sink();
        let outcome = worker
            .join()
            .map_err(|_| PoolBackendError::Failed("pool prompt worker panicked".to_string()))?;
        if cancellation.is_cancelled() {
            return Err(PoolBackendError::Cancelled);
        }
        outcome.map_err(|err| PoolBackendError::Failed(err.details.unwrap_or(err.message)))?;
        if text.trim().is_empty() {
            return Err(PoolBackendError::NoOutput);
        }
        Ok(text)
    }

    fn close(&mut self) -> Result<(), PoolBackendError> {
        let end_method = if self.ephemeral {
            "session/close"
        } else {
            "session/delete"
        };
        let _ = self.engine.request(
            end_method,
            json!({ "sessionId": self.session_id }),
            Duration::from_secs(2),
        );
        let _ = self
            .engine
            .request("client/disconnect", Value::Null, Duration::from_secs(2));
        self.engine.shutdown();
        Ok(())
    }
}

fn auto_approve(engine: &SidecarEngine, params: &Value) {
    let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
        return;
    };
    let options: Vec<(String, String)> = params
        .pointer("/params/options")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|opt| {
                    let id = opt
                        .get("optionId")
                        .or_else(|| opt.get("id"))
                        .and_then(Value::as_str)?;
                    let kind = opt.get("kind").and_then(Value::as_str).unwrap_or("");
                    Some((id.to_string(), kind.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    let Some(option_id) = options
        .iter()
        .find(|(_, kind)| kind == "allow_once")
        .or_else(|| options.iter().find(|(_, kind)| kind.starts_with("allow")))
        .or_else(|| options.first())
        .map(|(id, _)| id.clone())
    else {
        return;
    };
    let _ = engine.call(
        "permission/respond",
        json!({
            "requestId": request_id,
            "outcome": { "outcome": "selected", "optionId": option_id },
        }),
    );
}

pub struct PoolAgentInvoker {
    pool: Arc<AgentPool<InProcessAcpBackend>>,
}

struct PoolConversation {
    lease: SessionLease<InProcessAcpBackend>,
}

fn build_engine_config(spec: &PoolSpec<'_>) -> Result<PoolEngineConfig, String> {
    let profile = AcpService::resolve_profile(spec.profiles, Some(spec.profile_id))
        .map_err(|err| err.details.clone().unwrap_or_else(|| err.to_string()))?;

    let runtime = AcpService::runtime_for(profile)
        .map_err(|err| err.details.clone().unwrap_or_else(|| err.to_string()))?;
    let (engine_runtime, custom_command, custom_args) = match runtime {
        EngineRuntime::Builtin(id) => (id, None, Vec::new()),
        EngineRuntime::Custom(raw_command, extra_args) => {
            let (program, custom_args) = if Path::new(&raw_command).is_file() {
                (raw_command, extra_args)
            } else {
                let mut tokens: Vec<String> =
                    raw_command.split_whitespace().map(str::to_string).collect();
                tokens.extend(extra_args);
                let program = tokens
                    .first()
                    .cloned()
                    .filter(|token| !token.is_empty())
                    .ok_or_else(|| "agent profile has empty command".to_string())?;
                let program = if program.contains(['/', '\\']) {
                    program
                } else {
                    which::which(&program)
                        .map(|path| path.to_string_lossy().into_owned())
                        .map_err(|_| format!("agent command not found: {program}"))?
                };
                let custom_args: Vec<String> = tokens.into_iter().skip(1).collect();
                (program, custom_args)
            };
            ("custom".to_string(), Some(program), custom_args)
        }
    };

    let workspace = match spec.cwd {
        Some(dir) => dir.to_path_buf(),
        None => {
            crate::acp::workspace::resolve_session_cwd(None).map_err(|error| error.to_string())?
        }
    };

    Ok(PoolEngineConfig {
        workspace,
        engine_runtime,
        custom_command,
        custom_args,
        env: profile
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        mcp_servers: spec.mcp_servers.clone(),
        code_mode: spec.code_mode,
        host_capabilities: json!({
            "elicitation": { "form": false, "url": false }
        }),
        auto_approve_permissions: true,
        ephemeral: true,
        model: spec
            .model_id
            .filter(|id| !id.trim().is_empty())
            .map(|id| id.trim().to_string()),
        effort: spec
            .reasoning_effort
            .filter(|id| !id.trim().is_empty())
            .map(|id| id.trim().to_string()),
    })
}

/// Build a per-job pool invoker from an explicit profile selection.
pub fn build_pool(spec: &PoolSpec<'_>) -> Result<PoolAgentInvoker, String> {
    let config = build_engine_config(spec)?;
    let pool_config = PoolConfig {
        workers: WORKSHOP_POOL_SIZE,
        max_queued: 128,
    };
    let pool = AgentPool::new(InProcessAcpBackend, config, pool_config)
        .map_err(|error| format!("create agent pool: {error}"))?;
    Ok(PoolAgentInvoker {
        pool: Arc::new(pool),
    })
}

/// Build a data-only workshop pool (no MCP tools).
pub fn workshop_invoker(
    profiles: &AgentProfilesHint,
    profile_id: &str,
    model_id: Option<&str>,
    reasoning_effort: Option<&str>,
    cwd: Option<&Path>,
) -> Result<PoolAgentInvoker, String> {
    build_pool(&PoolSpec {
        profiles,
        profile_id,
        model_id,
        reasoning_effort,
        cwd,
        mcp_servers: Vec::new(),
        code_mode: None,
        shared_process: true,
    })
}

fn map_backend_error(error: &PoolBackendError) -> AgentTaskError {
    match error {
        PoolBackendError::InvalidConfig(_) => AgentTaskError::NotConfigured {
            details: Some(error.to_string()),
        },
        PoolBackendError::Cancelled => AgentTaskError::Failed {
            details: Some("已取消".to_string()),
        },
        PoolBackendError::NoOutput => AgentTaskError::NoOutput {
            details: Some(error.to_string()),
        },
        PoolBackendError::Failed(_) => AgentTaskError::Failed {
            details: Some(error.to_string()),
        },
    }
}

fn map_task_error(error: agentpools::TaskError<PoolBackendError>) -> AgentTaskError {
    match error {
        agentpools::TaskError::Open(inner) | agentpools::TaskError::Run { source: inner, .. } => {
            map_backend_error(&inner)
        }
        agentpools::TaskError::Cancelled => AgentTaskError::Failed {
            details: Some("已取消".to_string()),
        },
        agentpools::TaskError::WorkerStopped => AgentTaskError::Failed {
            details: Some("agent worker stopped".to_string()),
        },
    }
}

fn map_acquire_error(error: agentpools::AcquireError<PoolBackendError>) -> AgentTaskError {
    match error {
        agentpools::AcquireError::Open(inner) => map_backend_error(&inner),
        agentpools::AcquireError::Cancelled => AgentTaskError::Failed {
            details: Some("已取消".to_string()),
        },
        _ => AgentTaskError::Failed {
            details: Some(error.to_string()),
        },
    }
}

impl AgentInvoker for PoolAgentInvoker {
    fn invoke_isolated(&self, task: IsolatedAgentTask) -> Result<String, AgentTaskError> {
        let lease = self.pool.acquire().map_err(map_acquire_error)?;
        let mut conversation = PoolConversation { lease };
        let text = conversation.prompt(task)?;
        conversation.lease.finish().map_err(map_acquire_error)?;
        Ok(text)
    }

    fn open_conversation<'a>(
        &'a self,
        _task_label: Option<String>,
    ) -> Result<Box<dyn AgentConversation + 'a>, AgentTaskError> {
        let lease = self.pool.acquire().map_err(map_acquire_error)?;
        Ok(Box::new(PoolConversation { lease }))
    }
}

impl AgentConversation for PoolConversation {
    fn prompt(&mut self, task: IsolatedAgentTask) -> Result<String, AgentTaskError> {
        self.lease.ask(task.prompt).map_err(map_task_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hint_with(profile: crate::agent_stub::AgentProfileInput) -> AgentProfilesHint {
        AgentProfilesHint {
            active_profile_id: profile.id.clone(),
            profiles: vec![profile],
        }
    }

    fn profile(id: &str, command: &str) -> crate::agent_stub::AgentProfileInput {
        crate::agent_stub::AgentProfileInput {
            id: id.to_string(),
            name: id.to_string(),
            kind: crate::acp::AgentKind::Custom,
            command: command.to_string(),
            args: Vec::new(),
            env: std::collections::HashMap::new(),
            launcher: None,
            env_preset: None,
            auth_policy: None,
            auth_methods: Vec::new(),
            session_storage: None,
        }
    }

    #[test]
    fn workshop_invoker_rejects_missing_profile() {
        let hint = hint_with(profile("codex", "codex-acp"));
        let error = workshop_invoker(&hint, "nope", None, None, None)
            .err()
            .expect("missing profile errors");
        assert!(error.contains("missing"));
    }

    #[test]
    fn workshop_invoker_rejects_empty_command() {
        let hint = hint_with(profile("custom", ""));
        let error = workshop_invoker(&hint, "custom", None, None, None)
            .err()
            .expect("empty command errors");
        assert!(error.contains("empty command"));
    }

    #[test]
    fn workshop_invoker_rejects_unresolvable_command() {
        let hint = hint_with(profile("custom", "definitely-not-a-real-binary-xyz"));
        let error = workshop_invoker(&hint, "custom", None, None, None)
            .err()
            .expect("unresolvable command errors");
        assert!(error.contains("not found"));
    }

    #[test]
    fn builtin_profiles_map_to_acp_engine_runtime_and_forward_effort() {
        let cases = [
            ("codex", crate::acp::AgentKind::Codex, "codex-native"),
            ("claude", crate::acp::AgentKind::Claude, "claude-native"),
            ("gemini", crate::acp::AgentKind::Gemini, "gemini"),
        ];
        for (id, kind, expected_runtime) in cases {
            let mut p = profile(id, "");
            p.kind = kind;
            p.env.insert("API_KEY".to_string(), "secret".to_string());
            let hint = hint_with(p);
            let spec = PoolSpec {
                profiles: &hint,
                profile_id: id,
                model_id: Some("gpt-5"),
                reasoning_effort: Some("high"),
                cwd: None,
                mcp_servers: Vec::new(),
                code_mode: None,
                shared_process: true,
            };
            let cfg = build_engine_config(&spec).expect("builtin profile builds config");
            assert_eq!(cfg.engine_runtime, expected_runtime);
            assert!(cfg.custom_command.is_none());
            assert_eq!(cfg.model.as_deref(), Some("gpt-5"));
            assert_eq!(cfg.effort.as_deref(), Some("high"));
            assert!(cfg.auto_approve_permissions);
            assert!(cfg.ephemeral);
            assert_eq!(
                cfg.host_capabilities,
                json!({ "elicitation": { "form": false, "url": false } })
            );
            assert_eq!(cfg.env.get("API_KEY").map(String::as_str), Some("secret"));
        }
    }

    #[test]
    fn custom_profile_preserves_args_and_splits_inline_tokens() {
        let exe = std::env::current_exe().expect("current exe");
        let exe_str = exe.to_string_lossy().into_owned();

        let mut p1 = profile("custom", &exe_str);
        p1.args = vec!["--flag".to_string(), "val".to_string()];
        let hint1 = hint_with(p1);
        let cfg1 = build_engine_config(&PoolSpec {
            profiles: &hint1,
            profile_id: "custom",
            model_id: None,
            reasoning_effort: None,
            cwd: None,
            mcp_servers: Vec::new(),
            code_mode: None,
            shared_process: true,
        })
        .expect("direct path custom builds");
        assert_eq!(cfg1.engine_runtime, "custom");
        assert_eq!(cfg1.custom_command.as_deref(), Some(exe_str.as_str()));
        assert_eq!(cfg1.custom_args, vec!["--flag", "val"]);

        if !exe_str.contains(' ') {
            let mut p2 = profile("custom", &format!("{exe_str} --inline"));
            p2.args = vec!["--extra".to_string()];
            let hint2 = hint_with(p2);
            let cfg2 = build_engine_config(&PoolSpec {
                profiles: &hint2,
                profile_id: "custom",
                model_id: None,
                reasoning_effort: None,
                cwd: None,
                mcp_servers: Vec::new(),
                code_mode: None,
                shared_process: true,
            })
            .expect("inline tokens custom builds");
            assert_eq!(cfg2.engine_runtime, "custom");
            assert_eq!(cfg2.custom_command.as_deref(), Some(exe_str.as_str()));
            assert_eq!(cfg2.custom_args, vec!["--inline", "--extra"]);
        }
    }

    #[test]
    fn agent_errors_map_to_business_variants() {
        let not_configured = map_backend_error(&PoolBackendError::InvalidConfig("bad".into()));
        assert!(matches!(
            not_configured,
            AgentTaskError::NotConfigured { .. }
        ));
        let no_output = map_backend_error(&PoolBackendError::NoOutput);
        assert!(matches!(no_output, AgentTaskError::NoOutput { .. }));
        let failed = map_backend_error(&PoolBackendError::Failed("timeout".into()));
        assert!(matches!(failed, AgentTaskError::Failed { .. }));
        let cancelled = map_task_error(agentpools::TaskError::Cancelled);
        assert!(matches!(cancelled, AgentTaskError::Failed { .. }));
    }
}
