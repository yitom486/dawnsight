//! agentpools-backed [`dawnsight_core::AgentInvoker`] for background AI jobs.
//!
//! Subtitle workshop (translate/proofread) and the library resolver run
//! data-only isolated prompts through a per-job pool (4 workers, `acp-engine`
//! sidecar transport, unattended permissions). By default, workers share one
//! `acp-engine` sidecar process per job (`shared_process: true`); callers can
//! opt into isolated per-worker processes (`shared_process: false`). The pool is
//! owned by the calling command and drops cleanly when the job finishes.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use agentpools::{AgentPool, PoolConfig, SessionLease};
use agentpools_acp_engine::{
    AcpEngineBackend, AcpEngineConfig, AcpEngineError, AcpEnginePrompt, SharedAcpEngineBackend,
};
use dawnsight_core::{AgentConversation, AgentInvoker, AgentTaskError, IsolatedAgentTask};

use crate::acp::service::{AcpService, EngineRuntime};
use crate::agent_stub::AgentProfilesHint;

/// Workers per job pool (matches the previous workshop default).
pub const WORKSHOP_POOL_SIZE: usize = 4;

enum EnginePool {
    Shared(Arc<AgentPool<SharedAcpEngineBackend>>),
    Isolated(Arc<AgentPool<AcpEngineBackend>>),
}

impl EnginePool {
    fn acquire(&self) -> Result<PoolLease, AgentTaskError> {
        match self {
            Self::Shared(pool) => pool
                .acquire()
                .map(PoolLease::Shared)
                .map_err(map_acquire_error),
            Self::Isolated(pool) => pool
                .acquire()
                .map(PoolLease::Isolated)
                .map_err(map_acquire_error),
        }
    }
}

enum PoolLease {
    Shared(SessionLease<SharedAcpEngineBackend>),
    Isolated(SessionLease<AcpEngineBackend>),
}

impl PoolLease {
    fn ask(&mut self, prompt: AcpEnginePrompt) -> Result<String, AgentTaskError> {
        let response = match self {
            Self::Shared(lease) => lease.ask(prompt).map_err(map_task_error)?,
            Self::Isolated(lease) => lease.ask(prompt).map_err(map_task_error)?,
        };
        Ok(response.text)
    }

    fn finish(self) -> Result<(), AgentTaskError> {
        match self {
            Self::Shared(lease) => lease.finish().map_err(map_acquire_error),
            Self::Isolated(lease) => lease.finish().map_err(map_acquire_error),
        }
    }
}

pub struct PoolAgentInvoker {
    pool: EnginePool,
}

struct PoolConversation {
    lease: PoolLease,
}

/// Pool construction inputs. `mcp_servers` carries opaque ACP MCP server
/// objects for tool-using sessions (chapter agent); data-only workshops
/// pass an empty vec (previous NoTools behavior).
pub struct PoolSpec<'a> {
    pub profiles: &'a AgentProfilesHint,
    pub profile_id: &'a str,
    pub model_id: Option<&'a str>,
    pub reasoning_effort: Option<&'a str>,
    pub cwd: Option<&'a Path>,
    pub mcp_servers: Vec<serde_json::Value>,
    /// Optional Code Mode (PTC) override passed to `session/open.codeMode`.
    pub code_mode: Option<bool>,
    /// Share one `acp-engine` sidecar across pool workers by default
    /// (multi-threaded concurrency over a single sidecar process).
    /// Set `false` to isolate each worker in its own sidecar process.
    pub shared_process: bool,
}

fn build_engine_config<F>(spec: &PoolSpec<'_>, resolve_engine: F) -> Result<AcpEngineConfig, String>
where
    F: FnOnce() -> Result<PathBuf, String>,
{
    let profile = spec
        .profiles
        .profiles
        .iter()
        .find(|profile| profile.id == spec.profile_id)
        .ok_or_else(|| "agent profile is missing".to_string())?;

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
                // Bare command names resolve via PATH (with platform extension
                // handling); the resolved absolute path is what gets spawned, since
                // `std::process::Command` does not apply PATHEXT itself on Windows.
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

    let engine_path = resolve_engine()?;
    let mut config = AcpEngineConfig::new(workspace);
    config.program = engine_path;
    config.engine_runtime = engine_runtime;
    config.custom_command = custom_command;
    config.custom_args = custom_args;
    config.env = profile
        .env
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    config.mcp_servers = spec.mcp_servers.clone();
    config.code_mode = spec.code_mode;
    config.host_capabilities = Some(serde_json::json!({
        "elicitation": { "form": false, "url": false }
    }));
    // Background jobs have no UI permission roundtrip.
    config.auto_approve_permissions = true;
    config.ephemeral = true;
    if let Some(model) = spec.model_id.filter(|id| !id.trim().is_empty()) {
        config.model = Some(model.trim().to_string());
    }
    if let Some(effort) = spec.reasoning_effort.filter(|id| !id.trim().is_empty()) {
        config.effort = Some(effort.trim().to_string());
    }
    Ok(config)
}

fn build_pool_with_engine<F>(
    spec: &PoolSpec<'_>,
    resolve_engine: F,
) -> Result<PoolAgentInvoker, String>
where
    F: FnOnce() -> Result<PathBuf, String>,
{
    let config = build_engine_config(spec, resolve_engine)?;
    let pool_config = PoolConfig {
        workers: WORKSHOP_POOL_SIZE,
        max_queued: 128,
    };
    let pool = if spec.shared_process {
        let pool = AgentPool::new(SharedAcpEngineBackend::new(), config, pool_config)
            .map_err(|error| format!("create agent pool: {error}"))?;
        EnginePool::Shared(Arc::new(pool))
    } else {
        let pool = AgentPool::new(AcpEngineBackend, config, pool_config)
            .map_err(|error| format!("create agent pool: {error}"))?;
        EnginePool::Isolated(Arc::new(pool))
    };
    Ok(PoolAgentInvoker { pool })
}

/// Build a per-job pool invoker from an explicit profile selection.
///
/// `model_id` and `reasoning_effort` are fixed for the whole job (pool-level
/// session config).
pub fn build_pool(spec: &PoolSpec<'_>) -> Result<PoolAgentInvoker, String> {
    build_pool_with_engine(spec, || {
        crate::acp::engine::resolve_engine_path().map_err(|error| error.to_string())
    })
}

/// Build a data-only workshop pool (no MCP tools). Kept for subtitle and
/// library callers.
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

fn map_engine_error(error: &AcpEngineError) -> AgentTaskError {
    match error {
        AcpEngineError::InvalidConfig(_) => AgentTaskError::NotConfigured {
            details: Some(error.to_string()),
        },
        AcpEngineError::Cancelled => AgentTaskError::Failed {
            details: Some("已取消".to_string()),
        },
        AcpEngineError::NoOutput => AgentTaskError::NoOutput {
            details: Some(error.to_string()),
        },
        _ => AgentTaskError::Failed {
            details: Some(error.to_string()),
        },
    }
}

fn map_task_error(error: agentpools::TaskError<AcpEngineError>) -> AgentTaskError {
    match error {
        agentpools::TaskError::Open(inner) | agentpools::TaskError::Run { source: inner, .. } => {
            map_engine_error(&inner)
        }
        agentpools::TaskError::Cancelled => AgentTaskError::Failed {
            details: Some("已取消".to_string()),
        },
        agentpools::TaskError::WorkerStopped => AgentTaskError::Failed {
            details: Some("agent worker stopped".to_string()),
        },
    }
}

fn map_acquire_error(error: agentpools::AcquireError<AcpEngineError>) -> AgentTaskError {
    match error {
        agentpools::AcquireError::Open(inner) => map_engine_error(&inner),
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
        let lease = self.pool.acquire()?;
        let mut conversation = PoolConversation { lease };
        let text = conversation.prompt(task)?;
        conversation.lease.finish()?;
        Ok(text)
    }

    fn open_conversation<'a>(
        &'a self,
        _task_label: Option<String>,
    ) -> Result<Box<dyn AgentConversation + 'a>, AgentTaskError> {
        let lease = self.pool.acquire()?;
        Ok(Box::new(PoolConversation { lease }))
    }
}

impl AgentConversation for PoolConversation {
    fn prompt(&mut self, task: IsolatedAgentTask) -> Result<String, AgentTaskError> {
        self.lease.ask(AcpEnginePrompt::text(task.prompt))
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
            ("codex", crate::acp::AgentKind::Codex, "codex-acp"),
            ("claude", crate::acp::AgentKind::Claude, "claude"),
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
            let cfg = build_engine_config(&spec, || Ok(PathBuf::from("/mock/acp-engine")))
                .expect("builtin profile builds config");
            assert_eq!(cfg.engine_runtime, expected_runtime);
            assert!(cfg.custom_command.is_none());
            assert_eq!(cfg.model.as_deref(), Some("gpt-5"));
            assert_eq!(cfg.effort.as_deref(), Some("high"));
            assert!(cfg.auto_approve_permissions);
            assert!(cfg.ephemeral);
            assert_eq!(
                cfg.host_capabilities,
                Some(serde_json::json!({ "elicitation": { "form": false, "url": false } }))
            );
            assert_eq!(cfg.env.get("API_KEY").map(String::as_str), Some("secret"));
        }
    }

    #[test]
    fn custom_profile_preserves_args_and_splits_inline_tokens() {
        let exe = std::env::current_exe().expect("current exe");
        let exe_str = exe.to_string_lossy().into_owned();

        // Direct existing binary path + explicit args
        let mut p1 = profile("custom", &exe_str);
        p1.args = vec!["--flag".to_string(), "val".to_string()];
        let hint1 = hint_with(p1);
        let cfg1 = build_engine_config(
            &PoolSpec {
                profiles: &hint1,
                profile_id: "custom",
                model_id: None,
                reasoning_effort: None,
                cwd: None,
                mcp_servers: Vec::new(),
                code_mode: None,
                shared_process: true,
            },
            || Ok(exe.clone()),
        )
        .expect("direct path custom builds");
        assert_eq!(cfg1.engine_runtime, "custom");
        assert_eq!(cfg1.custom_command.as_deref(), Some(exe_str.as_str()));
        assert_eq!(cfg1.custom_args, vec!["--flag", "val"]);

        // Inline whitespace tokens (only when exe path has no spaces)
        if !exe_str.contains(' ') {
            let mut p2 = profile("custom", &format!("{exe_str} --inline"));
            p2.args = vec!["--extra".to_string()];
            let hint2 = hint_with(p2);
            let cfg2 = build_engine_config(
                &PoolSpec {
                    profiles: &hint2,
                    profile_id: "custom",
                    model_id: None,
                    reasoning_effort: None,
                    cwd: None,
                    mcp_servers: Vec::new(),
                    code_mode: None,
                    shared_process: true,
                },
                || Ok(exe.clone()),
            )
            .expect("inline tokens custom builds");
            assert_eq!(cfg2.engine_runtime, "custom");
            assert_eq!(cfg2.custom_command.as_deref(), Some(exe_str.as_str()));
            assert_eq!(cfg2.custom_args, vec!["--inline", "--extra"]);
        }
    }

    #[test]
    fn build_pool_supports_shared_default_and_isolated_override() {
        let mut p = profile("codex", "");
        p.kind = crate::acp::AgentKind::Codex;
        let hint = hint_with(p);
        let exe = std::env::current_exe().expect("current exe");

        let shared = build_pool_with_engine(
            &PoolSpec {
                profiles: &hint,
                profile_id: "codex",
                model_id: None,
                reasoning_effort: Some("medium"),
                cwd: None,
                mcp_servers: Vec::new(),
                code_mode: None,
                shared_process: true,
            },
            || Ok(exe.clone()),
        )
        .expect("shared pool builds");
        assert!(matches!(shared.pool, EnginePool::Shared(_)));

        let isolated = build_pool_with_engine(
            &PoolSpec {
                profiles: &hint,
                profile_id: "codex",
                model_id: None,
                reasoning_effort: Some("medium"),
                cwd: None,
                mcp_servers: Vec::new(),
                code_mode: None,
                shared_process: false,
            },
            || Ok(exe),
        )
        .expect("isolated pool builds");
        assert!(matches!(isolated.pool, EnginePool::Isolated(_)));
    }

    /// Live smoke: subtitle-workshop path against real Codex (needs
    /// `bunx` + codex login; network). Run explicitly:
    /// `cargo test -p dawnsight-app --lib -- --ignored workshop_codex_smoke`.
    #[test]
    #[ignore = "needs logged-in codex CLI and network"]
    fn workshop_codex_smoke_prompt_roundtrip() {
        let hint_json = serde_json::json!({
            "activeProfileId": "codex",
            "profiles": [{
                "id": "codex",
                "name": "ChatGPT",
                "kind": "Codex",
                "command": "bunx.exe",
                "args": ["@agentclientprotocol/codex-acp@latest"],
                "env": {},
            }],
        });
        let hint: AgentProfilesHint = serde_json::from_value(hint_json).expect("codex hint parses");
        let invoker =
            workshop_invoker(&hint, "codex", None, None, None).expect("codex pool builds");
        let mut conversation = invoker
            .open_conversation(Some("workshop-codex-smoke".to_string()))
            .expect("codex lease acquired");
        let reply = conversation
            .prompt(dawnsight_core::IsolatedAgentTask {
                prompt: "Translate to Simplified Chinese. Reply with ONLY the translation: \"Good morning\"".to_string(),
                bootstrap_prompt: None,
                profile_id: "codex".to_string(),
                model_id: None,
                reasoning_effort: None,
                task_label: Some("workshop-codex-smoke".to_string()),
                retry_task_label: None,
            })
            .expect("codex prompt answers");
        assert!(!reply.trim().is_empty(), "codex returned no text");
        assert!(
            reply
                .chars()
                .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
            "expected Chinese translation, got: {reply}"
        );
    }

    #[test]
    fn agent_errors_map_to_business_variants() {
        let not_configured = map_engine_error(&AcpEngineError::InvalidConfig("bad"));
        assert!(matches!(
            not_configured,
            AgentTaskError::NotConfigured { .. }
        ));
        let no_output = map_engine_error(&AcpEngineError::NoOutput);
        assert!(matches!(no_output, AgentTaskError::NoOutput { .. }));
        let failed = map_engine_error(&AcpEngineError::Timeout("prompt"));
        assert!(matches!(failed, AgentTaskError::Failed { .. }));
        let cancelled = map_task_error(agentpools::TaskError::Cancelled);
        assert!(matches!(cancelled, AgentTaskError::Failed { .. }));
    }
}
