//! Chat session state machine over the `acp-engine` sidecar.
//!
//! On-demand only: the engine process spawns on first use and dies on app
//! exit. One live chat session at a time (guarded by `busy` for prompts).
//! Profile-to-runtime mapping, snapshot sync and MCP wiring mirror the
//! previous backend; the ACP wire itself lives in the engine.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::engine::SidecarEngine;
use super::environment::session_env;
use super::error::{AcpError, AcpErrorCode};
use super::model::{
    AcpEvent, AcpSessionModelOptions, AcpSessionOption, AcpStatus, AgentProfileStatus,
    AgentProfilesHint, AgentSessionInfo, AgentSessionListResult, PromptImage, ResumeOutcome,
    SavedSessionHint, SessionConfigKind, SessionConfigOption, SessionConfigValue, SessionKind,
};
use super::session_registry::SessionRegistry;
use super::settings::{AcpClientSettings, PermissionMode};
use super::steering::{confirms_live_turn, SteeringGate};
use super::updates::{content_blocks_text, project_permission_request, project_session_update};
use super::workspace::{resolve_agent_workspace, same_workspace};

const PROMPT_TIMEOUT_MS: u64 = 600_000;
const LOAD_TRANSCRIPT_TIMEOUT_SECS: u64 = 120;
const MAX_LOADED_TRANSCRIPT_TURNS: usize = 2_000;
const MAX_LOADED_TRANSCRIPT_MESSAGE_CHARS: usize = 64 * 1024;
const MAX_SESSION_LIST_PAGES: usize = 5;
const MAX_FILTERED_SESSIONS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PromptKind {
    FreeChat,
    Shortcut,
}

impl PromptKind {
    fn prepare(
        self,
        text: String,
        registry: &SessionRegistry,
        session: &LiveSession,
    ) -> (String, Option<&'static str>) {
        let revision = super::prompt_revision::display_revision();
        if self == Self::FreeChat
            && registry.needs_display_hint(
                &session.profile_id,
                &session.cwd,
                &session.session_id,
                revision,
            )
        {
            return (
                format!("{}\n{text}", dawnsight_mcp::CHAT_GENUI_GUIDANCE.trim_end()),
                Some(revision),
            );
        }
        (text, None)
    }
}

// Some agents use a truncated first prompt as the session title.
fn without_display_hint(text: &str) -> &str {
    let Some(body) = text.strip_prefix("<dawnsight-chat-display>") else {
        return text;
    };
    body.split_once("</dawnsight-chat-display>")
        .map(|(_, rest)| rest.trim_start_matches(['\r', '\n']))
        .unwrap_or_default()
}

/// One public, completed transcript message replayed by `session/load`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadedTurn {
    pub role: String,
    pub text: String,
}

impl LoadedTurn {
    fn new(role: &str, text: String) -> Option<Self> {
        let text = if role == "user" && text.starts_with("<dawnsight-chat-display>") {
            without_display_hint(&text).to_owned()
        } else {
            text
        };
        if text.trim().is_empty() {
            return None;
        }
        Some(Self {
            role: role.to_string(),
            text,
        })
    }
}

#[derive(Debug, Clone)]
pub struct LiveSession {
    pub session_id: String,
    pub profile_id: String,
    pub cwd: PathBuf,
    pub model_options: Option<AcpSessionModelOptions>,
    pub audio_prompts: bool,
    /// Engine generation that owns this session. A respawned engine holds
    /// no client or sessions, so a stale generation invalidates it.
    pub engine_gen: u64,
    inject_steering: bool,
}

#[derive(Clone)]
struct AgentConnection {
    profile_id: String,
    runtime: EngineRuntime,
    workspace: PathBuf,
    env: HashMap<String, String>,
    generation: u64,
}

pub struct AcpService {
    engine: SidecarEngine,
    busy: AtomicBool,
    cancel: std::sync::Arc<AtomicBool>,
    session: Mutex<Option<LiveSession>>,
    connected_runtime: Mutex<Option<AgentConnection>>,
    steering: SteeringGate,
    permission_mode: Mutex<PermissionMode>,
    registry: Arc<SessionRegistry>,
    // The agent's persistent workspace stays unchanged. Its MCP files and
    // seek inbox are private to this client, even for identical media paths.
    context_root: Option<tempfile::TempDir>,
    /// Serializes connect/open sequences (connect, new/switch chat, prompt
    /// setup, transcript load). The engine holds a single client: two
    /// concurrent connects disconnect each other and the loser reports a
    /// false failure; a connect racing a prompt also steals its update sink.
    /// Lock order is always busy -> exclusive, never the reverse.
    exclusive: Mutex<()>,
}

impl AcpService {
    #[cfg(test)]
    pub(crate) fn with_test_engine(engine: SidecarEngine) -> Self {
        Self::with_registry(engine, Arc::new(SessionRegistry::in_memory()), None)
    }

    pub fn new() -> Self {
        Self::with_registry(
            SidecarEngine::new(),
            Arc::new(SessionRegistry::open_default()),
            None,
        )
    }

    pub(super) fn new_profile(&self) -> Result<Self, AcpError> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("dawnsight-chat-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let root = builder
            .tempdir()
            .map_err(|e| AcpError::workspace_unavailable(Some(&e.to_string())))?;
        Ok(Self::with_registry(
            SidecarEngine::new(),
            self.registry.clone(),
            Some(root),
        ))
    }

    fn with_registry(
        engine: SidecarEngine,
        registry: Arc<SessionRegistry>,
        context_root: Option<tempfile::TempDir>,
    ) -> Self {
        Self {
            engine,
            busy: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
            session: Mutex::new(None),
            connected_runtime: Mutex::new(None),
            steering: SteeringGate::default(),
            permission_mode: Mutex::new(PermissionMode::Auto),
            registry,
            context_root,
            exclusive: Mutex::new(()),
        }
    }

    pub(crate) fn context_dir(&self, workspace: &Path) -> PathBuf {
        // resolve_agent_workspace always returns the root or its ws-<hash> slot.
        match (&self.context_root, workspace.file_name()) {
            (Some(root), Some(slot)) => root.path().join(slot),
            (Some(root), None) => root.path().to_owned(),
            (None, _) => workspace.to_owned(),
        }
    }

    pub(super) fn reset_cancel(&self) {
        self.cancel.store(false, Ordering::SeqCst);
    }

    // Main chat acquires its dispatch guard before preparing the prompt snapshot.
    // Do not erase a cancellation received during preparation or retry.
    fn prepare_operation(&self) -> Result<(), AcpError> {
        if self.context_root.is_none() {
            self.reset_cancel();
        }
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        Ok(())
    }

    fn lock_exclusive(&self) -> Result<std::sync::MutexGuard<'_, ()>, AcpError> {
        self.exclusive
            .lock()
            .map_err(|_| AcpError::internal(Some("ACP operation mutex poisoned")))
    }

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst)
    }

    pub(crate) fn prompt_active(&self) -> bool {
        self.is_busy() && !self.cancel.load(Ordering::SeqCst)
    }

    fn lock_busy(&self) -> Result<BusyGuard<'_>, AcpError> {
        if self
            .busy
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .is_err()
        {
            return Err(AcpError::busy());
        }
        Ok(BusyGuard { busy: &self.busy })
    }

    // ---- profiles ------------------------------------------------------

    pub(crate) fn resolve_profile<'a>(
        prepared: &'a AgentProfilesHint,
        profile_id: Option<&str>,
    ) -> Result<&'a super::model::AgentProfileInput, AcpError> {
        let wanted = profile_id
            .filter(|id| !id.trim().is_empty())
            .unwrap_or(&prepared.active_profile_id);
        let normalized = Self::profile_id_for_runtime_id(wanted);
        prepared
            .profiles
            .iter()
            .find(|profile| profile.id == wanted || profile.id == normalized)
            .ok_or_else(|| AcpError::not_configured(Some("selected agent profile is missing")))
    }

    /// Map a profile to the preferred engine runtime id (or a custom program + args).
    /// ChatGPT (Codex) and Claude always prefer native CLI transports; ACP bridge
    /// runtimes (`codex-acp` / `claude`) are reserved as automatic fallbacks.
    pub(crate) fn runtime_for(
        profile: &super::model::AgentProfileInput,
    ) -> Result<EngineRuntime, AcpError> {
        use super::model::AgentKind;
        match profile.kind {
            AgentKind::Codex => Ok(EngineRuntime::Builtin("codex-native".to_string())),
            AgentKind::Claude => Ok(EngineRuntime::Builtin("claude-native".to_string())),
            AgentKind::Cursor => Ok(EngineRuntime::Builtin("cursor-cli".to_string())),
            AgentKind::Gemini => Ok(EngineRuntime::Builtin("gemini".to_string())),
            AgentKind::Copilot => Ok(EngineRuntime::Builtin("copilot".to_string())),
            AgentKind::OpenCode => Ok(EngineRuntime::Builtin("opencode".to_string())),
            AgentKind::DeepSeek => Ok(EngineRuntime::Builtin("deepseek".to_string())),
            AgentKind::Custom => {
                let program = profile.command.trim().to_string();
                if program.is_empty() {
                    // runtimes/list returns registry ids, not launch commands.
                    // The sidecar validates the id and owns the launch spec.
                    let id = profile.id.trim();
                    if !id.is_empty() && id != "custom" {
                        return Ok(EngineRuntime::Builtin(id.to_string()));
                    }
                    return Err(AcpError::not_configured(Some(
                        "custom agent profile has empty command",
                    )));
                }
                Ok(EngineRuntime::Custom(program, profile.args.clone()))
            }
        }
    }

    /// ACP bridge fallback runtime when a native CLI runtime cannot start.
    pub(crate) fn acp_fallback_runtime_for(runtime: &EngineRuntime) -> Option<&'static str> {
        match runtime {
            EngineRuntime::Builtin(id) if id == "codex-native" => Some("codex-acp"),
            EngineRuntime::Builtin(id) if id == "claude-native" => Some("claude"),
            _ => None,
        }
    }

    // ---- status --------------------------------------------------------

    pub fn status(&self, profiles: &AgentProfilesHint) -> AcpStatus {
        let active_profile_id = profiles.active_profile_id.clone();
        let mut status = AcpStatus {
            available: false,
            adapter_found: false,
            codex_found: false,
            codex_config_found: false,
            active_profile_id: active_profile_id.clone(),
            profiles: Vec::new(),
            cli_path: None,
            codex_path: None,
            message: String::new(),
            hint: String::new(),
            responses_only_note:
                "Agent 经由内置 Rust turnforge 引擎连接，模型经 Codex config.toml（Responses API）。"
                    .to_string(),
            session_active: false,
            busy: self.busy.load(Ordering::SeqCst),
            session_model_options: None,
            audio_prompts: false,
            live_profile_id: None,
            live_session_id: None,
            live_cwd: None,
        };
        if !super::engine::engine_binary_present() {
            status.message = "ACP 引擎缺失".to_string();
            status.hint = "运行 node scripts/build-acp-engine.mjs 构建 acp-engine".to_string();
            // Engine-only lineup: with no engine there is nothing to offer.
            // App-side copies are never echoed back, so they cannot linger as
            // duplicate rows once the engine is back.
            status.profiles = Vec::new();
            return status;
        }
        status.adapter_found = true;
        // The engine runtime registry is the only lineup source. It supplies
        // ids, names and auth probes, and owns built-in launch specs. The app
        // keeps no agent matrix of its own; anything the engine does not
        // report is not offered, so stale app-side copies can never resurface
        // as duplicate dropdown rows.
        let runtimes = self.engine.ensure_running().ok().and_then(|_| {
            self.engine
                .call("runtimes/list", Value::Null)
                .ok()
                .and_then(|value| value.get("runtimes").cloned())
        });
        let runtime_entries: Vec<&Value> = runtimes
            .as_ref()
            .and_then(|list| list.as_array())
            .map(|list| list.iter().collect())
            .unwrap_or_default();
        let mut any_available = false;
        let mut by_product_id: HashMap<String, usize> = HashMap::new();
        for entry in &runtime_entries {
            let Some(engine_id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            let id = Self::profile_id_for_runtime_id(engine_id);
            let available = entry
                .get("looksLoggedIn")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            any_available |= available;
            let kind = Self::kind_for_runtime_id(engine_id);
            if matches!(kind, super::model::AgentKind::Codex) && available {
                status.codex_found = true;
            }
            let is_native_preferred = matches!(engine_id, "codex-native" | "claude-native");
            let unified_name = match id {
                "codex" => Some("ChatGPT"),
                "claude" => Some("Claude"),
                _ => None,
            };
            let unified_description = match id {
                "codex" => Some("优先原生直连本机 Codex CLI，未安装时自动回退到 ACP 桥接"),
                "claude" => Some("优先原生直连本机 Claude Code CLI，未安装时自动回退到 ACP 桥接"),
                _ => None,
            };
            let command = entry
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let args: Vec<String> = entry
                .get("args")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let auth_hint = entry
                .get("authHint")
                .and_then(Value::as_str)
                .map(str::to_string);

            if let Some(&existing_idx) = by_product_id.get(id) {
                if let Some(existing) = status.profiles.get_mut(existing_idx) {
                    existing.available |= available;
                    if is_native_preferred {
                        if !command.is_empty() {
                            existing.command = command;
                            existing.args = args;
                        }
                        if auth_hint.is_some() {
                            existing.auth_hint = auth_hint;
                        }
                    }
                    if let Some(name) = unified_name {
                        existing.name = name.to_string();
                    }
                    if let Some(description) = unified_description {
                        existing.description = Some(description.to_string());
                    }
                }
                continue;
            }

            let idx = status.profiles.len();
            by_product_id.insert(id.to_string(), idx);
            status.profiles.push(AgentProfileStatus {
                id: id.to_string(),
                name: unified_name
                    .map(str::to_string)
                    .or_else(|| {
                        entry
                            .get("name")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_else(|| id.to_string()),
                kind,
                command,
                args,
                env: std::collections::HashMap::new(),
                available,
                resolved_command: None,
                description: unified_description.map(str::to_string).or_else(|| {
                    entry
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                }),
                auth_hint,
            });
        }
        status.available = any_available;
        if any_available {
            status.message = "Agent 可用".to_string();
        } else {
            status.message = "未检测到已登录的 Agent".to_string();
            status.hint =
                "请先完成对应 Agent 的登录（Codex / Claude / Cursor 等）后重试".to_string();
        }
        self.apply_live_status(&mut status, profiles);
        status
    }

    pub(super) fn apply_live_status(&self, status: &mut AcpStatus, profiles: &AgentProfilesHint) {
        status.busy = self.is_busy();
        if let Ok(guard) = self.session.lock() {
            if let Some(session) = guard.as_ref() {
                if session.engine_gen == self.engine.generation()
                    && self.engine.agent_is_available()
                {
                    // Changed launch commands or credentials must not make
                    // a stale connection appear reusable in the picker.
                    if let Some(profile) = profiles
                        .profiles
                        .iter()
                        .find(|p| p.id == session.profile_id)
                    {
                        if !Self::runtime_for(profile).is_ok_and(|runtime| {
                            self.has_connection(&runtime, &session.cwd, profile)
                        }) {
                            return;
                        }
                    }
                    status.live_profile_id = Some(session.profile_id.clone());
                    if session.profile_id == status.active_profile_id {
                        status.session_active = true;
                        status.live_session_id = Some(session.session_id.clone());
                        status.live_cwd = Some(session.cwd.to_string_lossy().into_owned());
                        status.session_model_options = session.model_options.clone();
                        status.audio_prompts = session.audio_prompts;
                    }
                }
            }
        }
    }

    /// Map an engine runtime id to the local agent kind. Unknown future
    /// runtimes fall through to Custom so a new engine release needs no
    /// backend change to appear in the lineup.
    fn kind_for_runtime_id(id: &str) -> super::model::AgentKind {
        use super::model::AgentKind;
        match id {
            "codex-native" | "codex-acp" | "codex" => AgentKind::Codex,
            "claude-native" | "claude" | "claude-sdk" => AgentKind::Claude,
            "cursor-cli" => AgentKind::Cursor,
            "deepseek" => AgentKind::DeepSeek,
            "gemini" => AgentKind::Gemini,
            "copilot" => AgentKind::Copilot,
            "opencode" => AgentKind::OpenCode,
            _ => AgentKind::Custom,
        }
    }

    /// Map an engine runtime id to the stable Dawnsight profile id. The engine
    /// owns transport ids (`codex-native`, `codex-acp`, `claude-native`, `claude-sdk`,
    /// `cursor-cli`); persisted hints, snapshots and the UI unify on product ids
    /// (`codex`, `claude`, `cursor`). Unknown ids pass through unchanged.
    pub(crate) fn profile_id_for_runtime_id(id: &str) -> &str {
        match id {
            "codex-native" | "codex-acp" => "codex",
            "claude-native" | "claude-sdk" => "claude",
            "cursor-cli" => "cursor",
            _ => id,
        }
    }

    // ---- connect -------------------------------------------------------

    fn mcp_servers_for(&self, workspace: &std::path::Path, settings: &AcpClientSettings) -> Value {
        let env = match session_env() {
            Ok(env) => env,
            Err(_) => return Value::Array(Vec::new()),
        };
        let snapshot_path = env.snapshot_path(&self.context_dir(workspace), SessionKind::Chat);
        if let Err(error) = env.sync_snapshot(&snapshot_path, settings.vision_capable) {
            // Never expose a stale snapshot when the new capabilities didn't persist.
            tracing::warn!(%error, "unable to sync chat context, omitting MCP tools");
            return Value::Array(Vec::new());
        }
        let servers = env.mcp_servers(
            &snapshot_path,
            SessionKind::Chat,
            settings.allow_video_clips,
        );
        if servers.is_array() {
            servers
        } else {
            Value::Array(Vec::new())
        }
    }

    fn engine_connect(
        &self,
        runtime: &EngineRuntime,
        workspace: &std::path::Path,
        profile: &super::model::AgentProfileInput,
        on_event: &mut dyn FnMut(AcpEvent),
    ) -> Result<(), AcpError> {
        on_event(AcpEvent::Started);
        on_event(AcpEvent::Progress {
            message: format!("正在连接 Agent 运行时（{}）…", profile.name),
        });
        let fallback = Self::acp_fallback_runtime_for(runtime);
        let build_params = |target: &EngineRuntime, fallback_id: Option<&str>| -> Value {
            let (runtime_param, custom_command, custom_args): (Value, Option<String>, Vec<String>) =
                match target {
                    EngineRuntime::Builtin(id) => (json!(id), None, Vec::new()),
                    EngineRuntime::Custom(program, args) => {
                        (json!("custom"), Some(program.clone()), args.clone())
                    }
                };
            let mut params = serde_json::json!({
                "runtime": runtime_param,
                "workspaceRoot": workspace.to_string_lossy(),
                "clientInfo": { "name": "dawnsight-desktop", "version": env!("CARGO_PKG_VERSION") },
                "hostCapabilities": { "elicitation": { "form": true, "url": true } },
                "elicitationTimeoutMs": 90000,
            });
            if let Some(fallback_runtime) = fallback_id {
                params["fallbackRuntime"] = json!(fallback_runtime);
            }
            if let Some(cmd) = custom_command {
                params["customCommand"] = json!(cmd);
                params["customArgs"] = json!(custom_args);
            }
            if !profile.env.is_empty() {
                params["env"] = json!(profile.env);
            }
            params
        };

        let primary_result =
            self.call_with_updates("client/connect", build_params(runtime, fallback), on_event);
        match primary_result {
            Ok(_) => Ok(()),
            Err(primary_error) => {
                if let Some(fallback_id) = fallback {
                    tracing::warn!(
                        primary_runtime = ?runtime,
                        fallback_runtime = fallback_id,
                        code = ?primary_error.code,
                        details = ?primary_error.details,
                        "native engine connect failed; falling back to ACP bridge"
                    );
                    on_event(AcpEvent::Progress {
                        message: format!(
                            "未检测到本机原生 CLI，正在回退到 ACP 桥接（{}）…",
                            profile.name
                        ),
                    });
                    let fallback_runtime = EngineRuntime::Builtin(fallback_id.to_string());
                    let fallback_result = self.call_with_updates(
                        "client/connect",
                        build_params(&fallback_runtime, None),
                        on_event,
                    );
                    return fallback_result.map(|_| ()).map_err(|error| {
                        tracing::warn!(
                            code = ?error.code,
                            details = ?error.details,
                            "ACP fallback client/connect failed"
                        );
                        if error.code == AcpErrorCode::NotConfigured {
                            error
                        } else {
                            AcpError::spawn_failed(error.details.as_deref())
                        }
                    });
                }
                tracing::warn!(
                    code = ?primary_error.code,
                    details = ?primary_error.details,
                    "engine client/connect failed"
                );
                if primary_error.code == AcpErrorCode::NotConfigured {
                    Err(primary_error)
                } else {
                    Err(AcpError::spawn_failed(primary_error.details.as_deref()))
                }
            }
        }
    }

    /// Open/connect can also ask the user a question. Forward notifications
    /// while the RPC is pending instead of waiting for the question to time out.
    fn call_with_updates(
        &self,
        method: &str,
        params: Value,
        on_event: &mut dyn FnMut(AcpEvent),
    ) -> Result<Value, AcpError> {
        let (updates, rx) = self.engine.updates();
        std::thread::scope(|scope| {
            let worker = scope.spawn(move || {
                let _updates = updates;
                self.engine.call(method, params)
            });
            for note in rx {
                self.route_notification(&note, on_event);
            }
            worker
                .join()
                .map_err(|_| AcpError::internal(Some("ACP worker panicked")))?
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn open_session(
        &self,
        workspace: &std::path::Path,
        profile: &super::model::AgentProfileInput,
        resume_session_id: Option<&str>,
        resumed_prompt_revision: Option<&str>,
        mut mcp_servers: Value,
        code_mode: super::settings::CodeModePreference,
        model_selection: Option<super::model::AcpSessionModelSelection>,
        on_event: &mut dyn FnMut(AcpEvent),
    ) -> Result<LiveSession, AcpError> {
        super::adapter::configure_chat_display(&mut mcp_servers, resume_session_id);
        let result = self.call_with_updates(
            "session/open",
            json!({
                // The sidecar only requests PTC when the agent advertises it and codeMode is "on".
                "codeMode": code_mode.wire_value(),
                "permissionMode": "manual",
                "resumeSessionId": resume_session_id,
                "mcpServers": mcp_servers,
            }),
            on_event,
        );
        let result = result.inspect_err(|error| {
            tracing::warn!(
                code = ?error.code,
                details = ?error.details,
                "engine session/open failed"
            );
        })?;
        let session_id = result
            .get("sessionId")
            .and_then(Value::as_str)
            .ok_or_else(|| AcpError::protocol(Some("engine session/open without sessionId")))?
            .to_string();
        let restore_method = result
            .get("restoreMethod")
            .and_then(Value::as_str)
            .unwrap_or("new");
        let selection = model_selection.as_ref();
        let model_options = Some(super::config::apply_initial_options(
            &self.engine,
            &session_id,
            &result,
            selection.map(|s| s.model_id.as_str()),
            selection.and_then(|s| s.reasoning_effort.as_deref()),
            on_event,
        )?);
        let resume = session_restore_outcome(&result, resume_session_id);
        let saved_prompt_revision = if resume == Some(ResumeOutcome::Resumed) {
            resumed_prompt_revision.map(str::to_string)
        } else {
            Some(super::prompt_revision::current_system_prompt_revision().to_string())
        };
        if let Some(requested_id) = resume_session_id {
            if requested_id != session_id
                && matches!(
                    resume,
                    Some(ResumeOutcome::Unavailable | ResumeOutcome::NotRestored)
                )
                && is_session_permanently_missing(&result)
            {
                self.registry.remove(Some(&profile.id), requested_id);
            }
        }
        self.registry.record(
            &profile.id,
            workspace,
            &session_id,
            saved_prompt_revision.as_deref(),
        );
        // A model override may change the input modalities after session/open.
        let audio_prompts = if selection.is_some() {
            self.engine
                .call("session/capabilities", json!({"sessionId":session_id}))
                .is_ok_and(|caps| super::audio::supported(&caps))
        } else {
            super::audio::supported(&result)
        };
        let session = LiveSession {
            session_id: session_id.clone(),
            profile_id: profile.id.clone(),
            cwd: workspace.to_path_buf(),
            model_options,
            audio_prompts,
            inject_steering: super::steering::allows_injection(&result),
            engine_gen: self.engine.generation(),
        };
        tracing::debug!(
            session_id = %session.session_id,
            profile_id = %session.profile_id,
            restore_method = ?restore_method,
            "engine session opened"
        );
        if let Ok(mut guard) = self.session.lock() {
            *guard = Some(session.clone());
        }
        on_event(AcpEvent::SessionSaved {
            session_id,
            profile_id: profile.id.clone(),
            cwd: workspace.to_string_lossy().into_owned(),
            prompt_revision: saved_prompt_revision,
            resume,
        });
        on_event(AcpEvent::Progress {
            message: "Agent 已就绪".into(),
        });
        Ok(session)
    }

    fn has_connection(
        &self,
        runtime: &EngineRuntime,
        workspace: &Path,
        profile: &super::model::AgentProfileInput,
    ) -> bool {
        self.engine.agent_is_available()
            && self
                .connected_runtime
                .lock()
                .ok()
                .is_some_and(|connection| {
                    connection.as_ref().is_some_and(|key| {
                        key.generation == self.engine.generation()
                            && key.profile_id == profile.id
                            && &key.runtime == runtime
                            && key.workspace.as_path() == workspace
                            && key.env == profile.env
                    })
                })
    }

    fn ensure_runtime_connected(
        &self,
        runtime: &EngineRuntime,
        workspace: &Path,
        profile: &super::model::AgentProfileInput,
        on_event: &mut dyn FnMut(AcpEvent),
    ) -> Result<(), AcpError> {
        if self.has_connection(runtime, workspace, profile) {
            return Ok(());
        }
        if let Ok(mut guard) = self.connected_runtime.lock() {
            *guard = None;
        }
        self.engine_connect(runtime, workspace, profile, on_event)?;
        if let Ok(mut guard) = self.connected_runtime.lock() {
            *guard = Some(AgentConnection {
                profile_id: profile.id.clone(),
                runtime: runtime.clone(),
                workspace: workspace.to_path_buf(),
                env: profile.env.clone(),
                generation: self.engine.generation(),
            });
        }
        Ok(())
    }

    /// Warm up Agent process + session without sending a prompt.
    #[allow(clippy::too_many_arguments)]
    pub fn connect<F>(
        &self,
        cwd: Option<String>,
        profile_id: Option<String>,
        saved_session: Option<SavedSessionHint>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        mut on_event: F,
    ) -> Result<(), AcpError>
    where
        F: FnMut(AcpEvent),
    {
        if self.is_busy() {
            return Err(AcpError::busy());
        }
        let _exclusive = self.lock_exclusive()?;
        self.prepare_operation()?;
        if let Ok(mut guard) = self.permission_mode.lock() {
            *guard = client_settings.permission_mode;
        }
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        let profile = Self::resolve_profile(&profiles, profile_id.as_deref())?;
        let runtime = Self::runtime_for(profile)?;
        // Same live session on the same engine generation: nothing to do
        // beyond capability sync. A generation mismatch means the engine
        // respawned and the recorded session is a ghost: fall through and
        // reconnect instead of declaring a false "connected".
        {
            let guard = self
                .session
                .lock()
                .map_err(|_| AcpError::internal(Some("ACP session mutex poisoned")))?;
            if let Some(session) = guard.as_ref() {
                if session.profile_id == profile.id
                    && session.cwd == workspace
                    && session.engine_gen == self.engine.generation()
                    && self.has_connection(&runtime, &workspace, profile)
                {
                    drop(guard);
                    let mcp_servers = self.mcp_servers_for(&workspace, &client_settings);
                    let _ = mcp_servers;
                    on_event(AcpEvent::Progress {
                        message: "Agent 已连接".into(),
                    });
                    return Ok(());
                }
            }
        }
        self.drop_live_session();
        self.ensure_runtime_connected(&runtime, &workspace, profile, &mut on_event)?;
        let mcp_servers = self.mcp_servers_for(&workspace, &client_settings);
        let expected_prompt_revision = super::prompt_revision::current_system_prompt_revision();
        let (resume_id, resumed_prompt_revision) = self.resolve_auto_resume(
            saved_session.as_ref(),
            &profile.id,
            &workspace,
            Some(expected_prompt_revision),
        );
        let _session = self.open_session(
            &workspace,
            profile,
            resume_id.as_deref(),
            resumed_prompt_revision.as_deref(),
            mcp_servers,
            client_settings.code_mode,
            client_settings.model_selection(),
            &mut on_event,
        )?;
        Ok(())
    }

    /// Start a fresh chat session (new conversation on the live client).
    pub fn new_chat<F>(
        &self,
        cwd: Option<String>,
        profile_id: Option<String>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        mut on_event: F,
    ) -> Result<(), AcpError>
    where
        F: FnMut(AcpEvent),
    {
        if self.is_busy() {
            return Err(AcpError::busy());
        }
        let _exclusive = self.lock_exclusive()?;
        self.prepare_operation()?;
        if let Ok(mut guard) = self.permission_mode.lock() {
            *guard = client_settings.permission_mode;
        }
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        let profile = Self::resolve_profile(&profiles, profile_id.as_deref())?.clone();
        on_event(AcpEvent::Progress {
            message: "正在开始新对话…".into(),
        });
        self.drop_live_session();
        self.ensure_runtime_connected(
            &Self::runtime_for(&profile)?,
            &workspace,
            &profile,
            &mut on_event,
        )?;
        let mcp_servers = self.mcp_servers_for(&workspace, &client_settings);
        let _session = self.open_session(
            &workspace,
            &profile,
            None,
            None,
            mcp_servers,
            client_settings.code_mode,
            client_settings.model_selection(),
            &mut on_event,
        )?;
        on_event(AcpEvent::Progress {
            message: "已开启新对话".into(),
        });
        Ok(())
    }

    /// Switch the visible conversation (resume-or-create on the live client).
    pub fn switch_session<F>(
        &self,
        cwd: Option<String>,
        profile_id: Option<String>,
        saved_session: Option<SavedSessionHint>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        mut on_event: F,
    ) -> Result<(), AcpError>
    where
        F: FnMut(AcpEvent),
    {
        self.connect_inner(
            cwd,
            profile_id,
            saved_session,
            client_settings,
            profiles,
            "正在切换对话…",
            &mut on_event,
        )
    }

    /// Honor a saved-session hint only when it belongs to this profile,
    /// resolves to this workspace, and (when enforced on auto-resume) matches
    /// the current system prompt revision. Cross-profile/cross-directory or
    /// stale-prompt hints are silently dropped so upgrades open fresh sessions.
    fn resume_id_for(
        hint: Option<&SavedSessionHint>,
        profile_id: &str,
        workspace: &std::path::Path,
        expected_prompt_revision: Option<&str>,
    ) -> Option<String> {
        let hint = hint?;
        if hint.profile_id != profile_id || hint.session_id.trim().is_empty() {
            return None;
        }
        let workspace_str = workspace.to_string_lossy();
        let workspace_matches = same_workspace(&hint.cwd, &workspace_str)
            || resolve_agent_workspace(Some(&hint.cwd))
                .ok()
                .is_some_and(|resolved| {
                    same_workspace(&resolved.to_string_lossy(), &workspace_str)
                });
        if !workspace_matches {
            return None;
        }
        if let Some(expected) = expected_prompt_revision {
            if !super::prompt_revision::is_auto_resume_compatible(
                hint.prompt_revision.as_deref(),
                expected,
            ) {
                tracing::info!(
                    profile_id,
                    expected_prompt_revision = expected,
                    saved_prompt_revision = ?hint.prompt_revision,
                    "skipping ACP auto-resume due to breaking system prompt contract change"
                );
                return None;
            }
        }
        Some(hint.session_id.clone())
    }

    /// Resolve the session to auto-resume for `(profile_id, workspace)`.
    /// Prefers an explicit matching `saved_session` hint; if the single
    /// per-profile hint points at a different media folder (or is absent),
    /// falls back to the most recently used Dawnsight-owned session recorded
    /// for this `(profile_id, workspace)`.
    fn resolve_auto_resume(
        &self,
        saved_session: Option<&SavedSessionHint>,
        profile_id: &str,
        workspace: &Path,
        expected_prompt_revision: Option<&str>,
    ) -> (Option<String>, Option<String>) {
        if let Some(id) = Self::resume_id_for(
            saved_session,
            profile_id,
            workspace,
            expected_prompt_revision,
        ) {
            let rev = saved_session.and_then(|hint| hint.prompt_revision.clone());
            return (Some(id), rev);
        }
        if let Some(record) =
            self.registry
                .latest_for(profile_id, workspace, expected_prompt_revision)
        {
            return (Some(record.session_id), record.prompt_revision);
        }
        (None, None)
    }

    #[allow(clippy::too_many_arguments)]
    fn connect_inner(
        &self,
        cwd: Option<String>,
        profile_id: Option<String>,
        saved_session: Option<SavedSessionHint>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        progress: &str,
        on_event: &mut dyn FnMut(AcpEvent),
    ) -> Result<(), AcpError> {
        if self.is_busy() {
            return Err(AcpError::busy());
        }
        let _exclusive = self.lock_exclusive()?;
        self.prepare_operation()?;
        if let Ok(mut guard) = self.permission_mode.lock() {
            *guard = client_settings.permission_mode;
        }
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        let profile = Self::resolve_profile(&profiles, profile_id.as_deref())?.clone();
        on_event(AcpEvent::Progress {
            message: progress.to_string(),
        });
        self.drop_live_session();
        self.ensure_runtime_connected(
            &Self::runtime_for(&profile)?,
            &workspace,
            &profile,
            on_event,
        )?;
        let mcp_servers = self.mcp_servers_for(&workspace, &client_settings);
        let resume_id = Self::resume_id_for(saved_session.as_ref(), &profile.id, &workspace, None);
        let resumed_prompt_revision = resume_id.as_ref().and(
            saved_session
                .as_ref()
                .and_then(|h| h.prompt_revision.as_deref()),
        );
        let _session = self.open_session(
            &workspace,
            &profile,
            resume_id.as_deref(),
            resumed_prompt_revision,
            mcp_servers,
            client_settings.code_mode,
            client_settings.model_selection(),
            on_event,
        )?;
        Ok(())
    }

    // ---- prompt --------------------------------------------------------

    /// Send one prompt on the live session (connecting first when needed).
    #[allow(clippy::too_many_arguments)]
    pub fn prompt<F>(
        &self,
        text: String,
        cwd: Option<String>,
        profile_id: Option<String>,
        images: Vec<PromptImage>,
        saved_session: Option<SavedSessionHint>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        kind: PromptKind,
        on_event: F,
    ) -> Result<String, AcpError>
    where
        F: FnMut(AcpEvent),
    {
        if text.trim().is_empty() && images.is_empty() {
            return Err(AcpError::bad_request("消息不能为空"));
        }
        super::model::validate_prompt_images(&images)?;
        self.prompt_prepared(
            cwd,
            profile_id,
            saved_session,
            client_settings,
            profiles,
            kind,
            None,
            |_, _| Ok((text, images)),
            on_event,
        )
    }

    /// Prepare live media under the same busy/cancel guard as the prompt,
    /// after any slow connection setup and just before dispatch.
    #[allow(clippy::too_many_arguments)]
    pub fn prompt_prepared<F>(
        &self,
        cwd: Option<String>,
        profile_id: Option<String>,
        saved_session: Option<SavedSessionHint>,
        client_settings: AcpClientSettings,
        profiles: AgentProfilesHint,
        kind: PromptKind,
        recording: Option<super::audio::ChatRecording>,
        prepare: impl FnOnce(
            &AcpClientSettings,
            &AtomicBool,
        ) -> Result<(String, Vec<PromptImage>), AcpError>,
        mut on_event: F,
    ) -> Result<String, AcpError>
    where
        F: FnMut(AcpEvent),
    {
        let _guard = self.lock_busy()?;
        let _exclusive = self.lock_exclusive()?;
        self.prepare_operation()?;
        if let Ok(mut guard) = self.permission_mode.lock() {
            *guard = client_settings.permission_mode;
        }
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        let profile = Self::resolve_profile(&profiles, profile_id.as_deref())?.clone();
        let runtime = Self::runtime_for(&profile)?;
        // Reuse the live session only when it belongs to this
        // profile+workspace on the current engine generation.
        let engine_gen = self.engine.generation();
        let live = self
            .session
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|session| {
                session.profile_id == profile.id
                    && session.cwd == workspace
                    && session.engine_gen == engine_gen
                    && self.has_connection(&runtime, &workspace, &profile)
            });
        let session = match live {
            Some(session) => session,
            None if recording.is_some() => {
                return Err(AcpError::bad_request(
                    "录音所属的对话已断开，请重连后重新录音",
                ))
            }
            None => {
                self.drop_live_session();
                self.ensure_runtime_connected(&runtime, &workspace, &profile, &mut on_event)?;
                let mcp_servers = self.mcp_servers_for(&workspace, &client_settings);
                let expected_prompt_revision =
                    super::prompt_revision::current_system_prompt_revision();
                let (resume_id, resumed_prompt_revision) = self.resolve_auto_resume(
                    saved_session.as_ref(),
                    &profile.id,
                    &workspace,
                    Some(expected_prompt_revision),
                );
                self.open_session(
                    &workspace,
                    &profile,
                    resume_id.as_deref(),
                    resumed_prompt_revision.as_deref(),
                    mcp_servers,
                    client_settings.code_mode,
                    client_settings.model_selection(),
                    &mut on_event,
                )?
            }
        };

        if self.cancel.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        let audio = recording
            .map(|recording| recording.into_block(&session))
            .transpose()?;
        let input = prepare(&client_settings, &self.cancel);
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        let (text, images) = input?;
        super::model::validate_prompt_images(&images)?;
        let (text, display_revision) = kind.prepare(text, &self.registry, &session);
        let images_param: Vec<Value> = images
            .iter()
            .map(|image| json!({ "mimeType": image.mime_type, "data": image.data }))
            .collect();
        let (updates, rx) = self.engine.updates();
        let engine = self.engine.clone();
        let session_id = session.session_id.clone();
        let cancel_flag = std::sync::Arc::clone(&self.cancel);
        let worker = std::thread::Builder::new()
            .name("acp-engine-prompt".into())
            .spawn(move || {
                let _updates = updates;
                let mut params = json!({
                    "sessionId": session_id,
                    "promptText": text,
                    "timeoutMs": PROMPT_TIMEOUT_MS,
                    "images": images_param,
                });
                if let Some(block) = audio {
                    params["blocks"] = Value::Array(vec![block]);
                }
                engine.request_cancellable("session/prompt", params, &cancel_flag)
            })
            .map_err(|_| AcpError::internal(Some("spawn prompt worker failed")))?;

        let can_steer = kind == PromptKind::FreeChat
            && session.inject_steering
            && session.engine_gen == self.engine.generation();
        let mut steering_lease = None;
        let mut full_text = super::turn::Reply::new(&session.session_id);
        for note in rx {
            if can_steer
                && steering_lease.is_none()
                && !worker.is_finished()
                && confirms_live_turn(&note, &session.session_id)
            {
                steering_lease = self
                    .steering
                    .begin(session.session_id.clone(), session.engine_gen);
                if let Some(lease) = steering_lease.as_ref() {
                    on_event(AcpEvent::SteeringReady {
                        turn_token: lease.token.clone(),
                    });
                }
            }
            self.route_notification_text(&note, &mut on_event, &mut full_text);
        }
        let full_text = full_text.text;
        drop(steering_lease);
        let response = worker
            .join()
            .map_err(|_| AcpError::internal(Some("prompt worker thread panicked")))?;
        match response {
            Ok(response) => {
                let stop_reason = response
                    .get("result")
                    .and_then(|result| result.get("stopReason"))
                    .and_then(Value::as_str)
                    .map(str::to_string);
                // A stopReason of `cancelled` with the flag set is a cancel,
                // not a protocol failure.
                if stop_reason.as_deref() == Some("cancelled") && self.cancel.load(Ordering::SeqCst)
                {
                    on_event(AcpEvent::Failed {
                        code: format!("{:?}", AcpErrorCode::Cancelled),
                        message: AcpError::cancelled().message,
                    });
                    return Err(AcpError::cancelled());
                }
                if full_text.trim().is_empty() {
                    on_event(AcpEvent::Failed {
                        code: format!("{:?}", AcpErrorCode::NoOutput),
                        message: AcpError::no_output(None).message,
                    });
                    return Err(AcpError::no_output(Some("agent returned no text")));
                }
                let delivered = display_revision.filter(|_| {
                    matches!(stop_reason.as_deref(), None | Some("end_turn"))
                        && !self.cancel.load(Ordering::SeqCst)
                });
                self.registry.complete_turn(
                    &session.profile_id,
                    &session.cwd,
                    &session.session_id,
                    delivered,
                );
                on_event(AcpEvent::Finished {
                    replay: None,
                    text: full_text.clone(),
                    stop_reason,
                });
                Ok(full_text)
            }
            Err(error) => {
                if error.code == AcpErrorCode::Cancelled {
                    on_event(AcpEvent::Failed {
                        code: format!("{:?}", AcpErrorCode::Cancelled),
                        message: error.message.clone(),
                    });
                    return Err(error);
                }
                on_event(AcpEvent::Failed {
                    code: format!("{:?}", error.code),
                    message: error.message.clone(),
                });
                Err(error)
            }
        }
    }

    /// Route one engine notification: forward projected events, return them.
    fn route_notification_collect(&self, note: &Value) -> Vec<AcpEvent> {
        match note.get("notification").and_then(Value::as_str) {
            Some("elicitation/request" | "elicitation/cancelled") => {
                elicitation_event(note).into_iter().collect()
            }
            Some("permission/request") => {
                match project_permission_request(note.get("params").unwrap_or(&Value::Null)) {
                    Some(event) => vec![event],
                    None => Vec::new(),
                }
            }
            _ => Vec::new(),
        }
    }

    fn permission_mode_auto(&self) -> bool {
        self.permission_mode
            .lock()
            .map(|guard| *guard == PermissionMode::Auto)
            .unwrap_or(true)
    }

    /// Auto-approve one engine permission request (Auto mode only).
    ///
    /// Mirrors the previous backend: Auto answers one-shot allow without
    /// bothering the UI and emits `PermissionResolved{auto}` for consistency.
    /// Returns true when answered here; false means the caller must forward
    /// the request to the UI (Ask mode or unusable payload).
    fn auto_approve_permission(&self, note: &Value, on_event: &mut dyn FnMut(AcpEvent)) -> bool {
        if !self.permission_mode_auto() {
            return false;
        }
        let params = note.get("params").unwrap_or(&Value::Null);
        if params.get("nonAutoApprovable").and_then(Value::as_bool) == Some(true)
            || params
                .get("securityWarning")
                .is_some_and(|warning| !warning.is_null())
        {
            return false;
        }
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::to_string);
        let tool_call_id = params
            .get("toolCall")
            .and_then(|call| call.get("id"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let options: Vec<(String, String)> = params
            .get("params")
            .and_then(|inner| inner.get("options"))
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|option| {
                        let id = option
                            .get("optionId")
                            .and_then(Value::as_str)
                            .or_else(|| option.get("id").and_then(Value::as_str))?;
                        let kind = option.get("kind").and_then(Value::as_str).unwrap_or("");
                        Some((id.to_string(), kind.to_string()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Prefer one-shot allow, then any allow*, then the first option.
        let option_id = options
            .iter()
            .find(|(_, kind)| kind == "allow_once")
            .or_else(|| options.iter().find(|(_, kind)| kind.starts_with("allow")))
            .or_else(|| options.first())
            .map(|(id, _)| id.clone());
        let (Some(request_id), Some(option_id)) = (request_id, option_id) else {
            return false;
        };
        on_event(AcpEvent::PermissionResolved {
            tool_call_id,
            decision: "auto".to_string(),
        });
        let engine = self.engine.clone();
        let generation = engine.generation();
        let cancel = self.cancel.clone();
        std::thread::Builder::new()
            .name("acp-permission-auto".into())
            .spawn(move || {
                if cancel.load(Ordering::SeqCst) {
                    return;
                }
                let _ = engine.request_on_generation(
                    "permission/respond",
                    json!({
                        "requestId": request_id,
                        "outcome": { "outcome": "selected", "optionId": option_id },
                    }),
                    Duration::from_secs(5),
                    generation,
                );
            })
            .ok();
        true
    }

    fn route_notification(&self, note: &Value, on_event: &mut dyn FnMut(AcpEvent)) {
        if note["notification"] == "session/update" {
            // Session restoration is outside a live prompt.
            for event in project_session_update(&note["params"]) {
                on_event(event);
            }
        } else if note["notification"] != "permission/request"
            || !self.auto_approve_permission(note, on_event)
        {
            for event in self.route_notification_collect(note) {
                on_event(event);
            }
        }
    }

    /// Route one engine notification, accumulating assistant text. Auto mode
    /// answers permission requests inline instead of stalling the turn.
    fn route_notification_text(
        &self,
        note: &Value,
        on_event: &mut dyn FnMut(AcpEvent),
        full_text: &mut super::turn::Reply,
    ) {
        if note["notification"] == "session/update" {
            for event in full_text.update(&note["params"]) {
                on_event(event);
            }
        } else {
            self.route_notification(note, on_event);
        }
    }

    // ---- control -------------------------------------------------------

    /// Soft-cancel: set flag + best-effort `session/cancel`.
    pub fn request_cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Ok(guard) = self.session.lock() {
            if let Some(session) = guard.as_ref() {
                let _ = self.engine.request_on_generation(
                    "session/cancel",
                    json!({ "sessionId": session.session_id }),
                    Duration::from_secs(3),
                    session.engine_gen,
                );
            }
        }
    }

    pub fn close_session(&self) -> Result<(), AcpError> {
        self.cancel.store(true, Ordering::SeqCst);
        let _ = self.engine.call("client/disconnect", Value::Null);
        self.drop_live_session();
        if let Ok(mut guard) = self.connected_runtime.lock() {
            *guard = None;
        }
        self.cancel.store(false, Ordering::SeqCst);
        Ok(())
    }

    pub fn close_session_for_shutdown(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.engine.retire();
        self.drop_live_session();
    }

    fn drop_live_session(&self) {
        if let Ok(mut guard) = self.session.lock() {
            *guard = None;
        }
    }

    pub fn respond_permission(
        &self,
        request_id: &str,
        option_id: Option<String>,
    ) -> Result<(), AcpError> {
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AcpError::bad_request("该权限请求已失效或不存在"));
        }
        let outcome = match option_id.filter(|id| !id.trim().is_empty()) {
            Some(id) => json!({ "outcome": "selected", "optionId": id }),
            None => json!({ "outcome": "cancelled" }),
        };
        self.engine
            .request_on_generation(
                "permission/respond",
                json!({ "requestId": request_id, "outcome": outcome }),
                Duration::from_secs(5),
                self.engine.generation(),
            )
            .map(|_| ())
            .map_err(|_| AcpError::bad_request("该权限请求已失效或不存在"))
    }

    pub fn steer_active_turn(&self, turn_token: &str, text: &str) -> Result<(), AcpError> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > 16_000 {
            return Err(AcpError::bad_request("纠偏内容须为 1 到 16000 字"));
        }
        // Hold the lease while dispatching, so a late IPC call cannot move
        // from the acknowledged turn to the next turn of the same session.
        let active = self.steering.active_for(turn_token);
        let turn = active
            .as_ref()
            .and_then(|turn| turn.as_ref())
            .filter(|_| !self.cancel.load(Ordering::SeqCst) && self.engine.agent_is_available())
            .ok_or_else(|| AcpError::bad_request("当前回合已结束或不能纠偏"))?;
        let result = self.engine.request_on_generation(
            "session/steer",
            json!({ "sessionId": turn.session_id, "promptText": text }),
            Duration::from_secs(5),
            turn.engine_gen,
        );
        result.map(|_| ()).map_err(|error| {
            tracing::debug!(details = ?error.details, "native ACP steering failed");
            AcpError::bad_request("未确认纠偏送达，输入已保留")
        })
    }

    /// Only sample the active chat session. Reading quota must not connect
    /// an Agent, disturb an in-flight turn, or leak state after a switch.
    pub fn session_quota(
        &self,
        profile_id: &str,
        session_id: &str,
    ) -> Result<Option<super::quota::SessionQuota>, AcpError> {
        let generation = self.engine.generation();
        let matches_session = || {
            self.engine.agent_is_available()
                && self.engine.generation() == generation
                && self.session.lock().ok().is_some_and(|session| {
                    session.as_ref().is_some_and(|session| {
                        session.profile_id == profile_id
                            && session.session_id == session_id
                            && session.engine_gen == generation
                    })
                })
        };
        // The session lock is only held during the check, never during the
        // optional provider network call.
        if self.is_busy() || !matches_session() {
            return Ok(None);
        }
        let response = self.engine.request_on_generation(
            "session/quota",
            json!({ "sessionId": session_id }),
            Duration::from_secs(24),
            generation,
        );
        if !matches_session() {
            return Ok(None);
        }
        response.map(|response| super::quota::project_session_quota(&response))
    }

    pub fn respond_elicitation(&self, request_id: &str, response: Value) -> Result<(), AcpError> {
        let generation = self.engine.generation();
        let valid = match response.get("action").and_then(Value::as_str) {
            Some("accept") => response.get("content").is_none_or(Value::is_object),
            Some("cancel" | "decline") => response.get("content").is_none(),
            _ => false,
        };
        if !valid
            || self.cancel.load(Ordering::SeqCst)
            || !request_id.starts_with("elicit_")
            || request_id.len() > 128
            || response.to_string().len() > 16 * 1024
            || !self.engine.agent_is_available()
        {
            return Err(AcpError::bad_request("该提问已失效或回答格式无效"));
        }
        self.engine
            .request_on_generation(
                "elicitation/respond",
                json!({"requestId": request_id, "response": response}),
                Duration::from_secs(5),
                generation,
            )
            .map(|_| ())
            .map_err(|_| AcpError::bad_request("未能提交回答，请确认提问仍有效"))
    }

    // ---- sessions ------------------------------------------------------

    pub fn list_agent_sessions(
        &self,
        profile_id: Option<&str>,
        cwd: Option<&str>,
    ) -> Result<AgentSessionListResult, AcpError> {
        let connected = self
            .connected_runtime
            .lock()
            .ok()
            .and_then(|guard| guard.clone());
        let live = self.session.lock().ok().and_then(|guard| guard.clone());
        // Never spawn an agent just to list: without a matching connection
        // on the current engine generation there is nothing authoritative
        // to report.
        let engine_gen = self.engine.generation();
        let generation_ok = connected
            .as_ref()
            .is_some_and(|key| key.generation == engine_gen)
            && live
                .as_ref()
                .is_none_or(|session| session.engine_gen == engine_gen);
        let usable = match (&connected, &live, profile_id) {
            (Some(_), Some(session), Some(requested)) if session.profile_id != requested => false,
            (Some(_), _, _) => generation_ok && self.engine.agent_is_available(),
            _ => false,
        };
        if !usable {
            return Ok(AgentSessionListResult::default());
        }
        // Normalize the hint the same way sessions are created, otherwise
        // the agent's cwd filter never matches hashed workspaces.
        let workspace = match cwd.filter(|hint| !hint.trim().is_empty()) {
            Some(hint) => match resolve_agent_workspace(Some(hint)) {
                Ok(workspace) => workspace,
                Err(_) => return Ok(AgentSessionListResult::default()),
            },
            None => live
                .as_ref()
                .map(|session| session.cwd.clone())
                .unwrap_or_default(),
        };
        let effective_profile_id = profile_id
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .or_else(|| live.as_ref().map(|session| session.profile_id.as_str()))
            .or_else(|| connected.as_ref().map(|conn| conn.profile_id.as_str()))
            .unwrap_or("");
        let mut sessions = Vec::new();
        let mut seen_ids = HashSet::new();
        let mut seen_cursors = HashSet::new();
        let mut cursor: Option<String> = None;
        let mut verified = true;
        let mut truncated = false;

        for page in 0..MAX_SESSION_LIST_PAGES {
            let mut params = json!({ "cwd": workspace.to_string_lossy() });
            if let Some(current_cursor) = cursor.as_deref() {
                params["cursor"] = json!(current_cursor);
            }
            let response = self.engine.call("session/list", params)?;
            if page == 0 {
                verified = response
                    .get("verified")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
            }
            let raw_items: Vec<AgentSessionInfo> = response
                .get("sessions")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|item| {
                            serde_json::from_value::<AgentSessionInfo>(item.clone()).ok()
                        })
                        .collect()
                })
                .unwrap_or_default();
            sessions.extend(filter_owned_sessions(
                raw_items,
                effective_profile_id,
                &workspace,
                &self.registry,
                live.as_ref(),
                &mut seen_ids,
            ));

            let next_cursor = response
                .get("nextCursor")
                .or_else(|| response.get("cursor"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            match next_cursor {
                Some(next)
                    if sessions.len() < MAX_FILTERED_SESSIONS
                        && page + 1 < MAX_SESSION_LIST_PAGES
                        && seen_cursors.insert(next.clone()) =>
                {
                    cursor = Some(next);
                }
                Some(_) => {
                    truncated = true;
                    break;
                }
                None => break,
            }
        }
        // Keep the active live conversation visible in History even if the agent's
        // session/list hasn't flushed it yet or paginated past it.
        if let Some(active) = live.as_ref() {
            if active.profile_id == effective_profile_id
                && same_workspace(&active.cwd.to_string_lossy(), &workspace.to_string_lossy())
                && seen_ids.insert(active.session_id.clone())
            {
                sessions.insert(
                    0,
                    AgentSessionInfo {
                        session_id: active.session_id.clone(),
                        cwd: active.cwd.to_string_lossy().into_owned(),
                        title: None,
                        updated_at: None,
                        kind: Some("chat".to_string()),
                    },
                );
            }
        }
        Ok(AgentSessionListResult {
            sessions,
            verified,
            truncated,
        })
    }

    pub fn delete_session(
        &self,
        profile_id: Option<String>,
        session_id: String,
    ) -> Result<(), AcpError> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err(AcpError::bad_request("会话标识不能为空"));
        }
        let mut live_profile: Option<String> = None;
        if let Ok(guard) = self.session.lock() {
            if let Some(session) = guard
                .as_ref()
                .filter(|session| session.engine_gen == self.engine.generation())
            {
                if let Some(requested) = profile_id.as_deref().filter(|id| !id.trim().is_empty()) {
                    if session.profile_id != requested {
                        return Err(AcpError::bad_request(
                            "该对话属于其他 Agent，请先切换到对应 Agent 再删除",
                        ));
                    }
                }
                if session.session_id == session_id {
                    return Err(AcpError::bad_request("不能删除正在使用的对话"));
                }
                live_profile = Some(session.profile_id.clone());
            }
        }
        let _ = self
            .engine
            .call("session/delete", json!({ "sessionId": session_id }));
        let owner_profile = profile_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .or(live_profile.as_deref());
        self.registry.remove(owner_profile, session_id);
        Ok(())
    }

    /// Replay a stored thread's text via agent `session/load`.
    pub fn load_session_transcript(
        &self,
        profile_id: Option<String>,
        session_id: String,
        cwd: Option<String>,
    ) -> Result<Vec<LoadedTurn>, AcpError> {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return Err(AcpError::bad_request("会话标识不能为空"));
        }
        let _guard = self.lock_busy()?;
        let _exclusive = self.lock_exclusive()?;
        self.prepare_operation()?;
        let engine_gen = self.engine.generation();
        let live = self
            .session
            .lock()
            .map_err(|_| AcpError::internal(Some("ACP session mutex poisoned")))?
            .clone()
            .filter(|session| session.engine_gen == engine_gen)
            .ok_or_else(|| AcpError::protocol(Some("no active agent session")))?;
        if let Some(requested) = profile_id.as_deref().filter(|id| !id.trim().is_empty()) {
            if live.profile_id != requested {
                return Err(AcpError::bad_request(
                    "该对话属于其他 Agent，请先切换到对应 Agent 再查看",
                ));
            }
        }
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        if live.cwd != workspace
            || !self
                .registry
                .owns_in_workspace(&live.profile_id, &workspace, session_id)
        {
            return Err(AcpError::bad_request("该对话不属于当前助手或工作区"));
        }
        // A transcript replay only needs text. It must not publish new tools
        // or change the live prompt's media context or vision permission.
        let (updates, rx) = self.engine.updates();
        let engine = self.engine.clone();
        let params = json!({
            "method": "session/load",
            "params": {
                "sessionId": session_id,
                "cwd": workspace.to_string_lossy(),
                "mcpServers": [],
            },
        });
        let worker = std::thread::Builder::new()
            .name("acp-engine-load".into())
            .spawn(move || {
                let _updates = updates;
                engine.call("agent/request", params)
            })
            .map_err(|_| AcpError::internal(Some("spawn load worker failed")))?;
        let deadline =
            std::time::Instant::now() + Duration::from_secs(LOAD_TRANSCRIPT_TIMEOUT_SECS);
        let mut projector = LoadTranscriptProjector::default();
        let mut load_error: Option<AcpError> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                load_error = Some(AcpError::cancelled());
                break;
            }
            if std::time::Instant::now() > deadline {
                load_error = Some(AcpError::protocol(Some("session/load timed out")));
                break;
            }
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(note) => projector.push(&note),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // A cancelled load can still stream history while its RPC winds down.
        drop(rx);
        let response = worker
            .join()
            .map_err(|_| AcpError::internal(Some("load worker thread panicked")))?;
        if let Some(error) = load_error {
            return Err(error);
        }
        match response {
            Ok(_) => {
                let prefix: String = session_id.chars().take(8).collect();
                let notes_seen = projector.notes_seen;
                let user_chunks = projector.user_chunks;
                let agent_chunks = projector.agent_chunks;
                let ignored_notes = projector.ignored_notes;
                let truncated = projector.truncated;
                let saturated = projector.saturated;
                let turns = projector.finish();
                let (user_turns, agent_turns) = turns.iter().fold((0, 0), |(u, a), turn| {
                    if turn.role == "user" {
                        (u + 1, a)
                    } else {
                        (u, a + 1)
                    }
                });
                tracing::info!(
                    session_id_prefix = %prefix,
                    notes_seen,
                    user_chunks,
                    agent_chunks,
                    ignored_notes,
                    user_turns,
                    agent_turns,
                    truncated,
                    saturated,
                    "session/load replay projected",
                );
                Ok(turns)
            }
            Err(error) => Err(AcpError::protocol(error.details.as_deref())),
        }
    }

    // ---- model options -------------------------------------------------

    pub fn set_session_model<F>(
        &self,
        model_id: Option<String>,
        reasoning_effort: Option<String>,
        mut on_event: F,
    ) -> Result<AcpSessionModelOptions, AcpError>
    where
        F: FnMut(AcpEvent),
    {
        let _exclusive = self.lock_exclusive()?;
        let session_id = self.live_session_id()?;
        let mut latest = self.session.lock().ok().and_then(|session| {
            session
                .as_ref()
                .and_then(|session| session.model_options.clone())
        });
        if let Some(id) = model_id.as_deref().filter(|value| !value.trim().is_empty()) {
            on_event(AcpEvent::Progress {
                message: format!("正在切换模型到 {id}…"),
            });
            let response = self.engine.call(
                "session/set_config",
                json!({ "sessionId": session_id, "configId": latest.as_ref().map(super::config::model_config_id).unwrap_or("model"), "value": id }),
            )?;
            latest = Some(self.apply_session_options(&response)?);
        }
        if let Some(effort) = reasoning_effort
            .as_deref()
            .filter(|value| !value.trim().is_empty())
        {
            on_event(AcpEvent::Progress {
                message: format!("正在设置推理深度到 {effort}…"),
            });
            let config_id = latest
                .as_ref()
                .and_then(|options| super::config::effort_config_id(options, effort))
                .ok_or_else(|| AcpError::bad_request("该模型不支持所选思考档"))?;
            let response = self.engine.call(
                "session/set_config",
                json!({
                    "sessionId": session_id,
                    "configId": config_id,
                    "value": effort,
                }),
            )?;
            latest = Some(self.apply_session_options(&response)?);
        }
        let mut latest = latest.ok_or_else(|| AcpError::protocol(Some("no model options")))?;
        // Fill gaps the engine omits (it only returns what changed).
        if latest.current_model_id.is_none() {
            latest.current_model_id = model_id.filter(|id| !id.trim().is_empty());
        }
        if latest.current_reasoning_effort.is_none() {
            latest.current_reasoning_effort =
                reasoning_effort.filter(|value| !value.trim().is_empty());
        }
        if let Ok(mut guard) = self.session.lock() {
            if let Some(session) = guard.as_mut() {
                session.model_options = Some(latest.clone());
            }
        }
        Ok(latest)
    }

    pub fn set_session_config<F>(
        &self,
        config_id: String,
        value: String,
        mut on_event: F,
    ) -> Result<AcpSessionModelOptions, AcpError>
    where
        F: FnMut(AcpEvent),
    {
        let _exclusive = self.lock_exclusive()?;
        let config_id = config_id.trim().to_string();
        if config_id.is_empty() {
            return Err(AcpError::bad_request("配置项 id 不能为空"));
        }
        let session_id = self.live_session_id()?;
        on_event(AcpEvent::Progress {
            message: format!("正在设置 {config_id} 到 {value}…"),
        });
        let parsed: Value = if value.eq_ignore_ascii_case("true") {
            json!(true)
        } else if value.eq_ignore_ascii_case("false") {
            json!(false)
        } else {
            json!(value)
        };
        let response = self.engine.call(
            "session/set_config",
            json!({ "sessionId": session_id, "configId": config_id, "value": parsed }),
        )?;
        self.apply_session_options(&response)
    }

    fn apply_session_options(&self, response: &Value) -> Result<AcpSessionModelOptions, AcpError> {
        let options = super::config::response_options(response)?;
        if let Ok(mut guard) = self.session.lock() {
            if let Some(session) = guard.as_mut() {
                session.audio_prompts = super::audio::supported(response);
                session.model_options = Some(options.clone());
            }
        }
        Ok(options)
    }

    fn live_session_id(&self) -> Result<String, AcpError> {
        let engine_gen = self.engine.generation();
        self.session
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
            .filter(|session| session.engine_gen == engine_gen)
            .map(|session| session.session_id)
            .ok_or_else(|| AcpError::protocol(Some("no active agent session")))
    }
}

fn session_restore_outcome(opened: &Value, requested: Option<&str>) -> Option<ResumeOutcome> {
    let requested = requested?;
    let same_session = opened.get("sessionId").and_then(Value::as_str) == Some(requested);
    let restored = opened
        .get("openReport")
        .and_then(|report| report.get("sessionRestored"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| {
            matches!(
                opened.get("restoreMethod").and_then(Value::as_str),
                Some("resume" | "load")
            )
        });
    if same_session && restored {
        return Some(ResumeOutcome::Resumed);
    }
    let occupied = opened
        .pointer("/openReport/restoreAttempts")
        .and_then(Value::as_array)
        .is_some_and(|attempts| {
            attempts.iter().any(|attempt| {
                attempt
                    .get("error")
                    .and_then(Value::as_str)
                    .is_some_and(|error| {
                        let error = error.to_ascii_lowercase();
                        error.contains("session is already active")
                            || error.contains("session is already in use")
                    })
            })
        });
    Some(if occupied {
        ResumeOutcome::Occupied
    } else {
        ResumeOutcome::NotRestored
    })
}

/// Only treat a failed restore as permanently gone when the agent explicitly
/// reports the session is missing/deleted/unknown. Transient timeouts, network
/// glitches, or active-session locks must NOT erase `SessionRegistry` ownership
/// (otherwise valid threads vanish permanently from History).
fn is_session_permanently_missing(opened: &Value) -> bool {
    opened
        .pointer("/openReport/restoreAttempts")
        .and_then(Value::as_array)
        .is_some_and(|attempts| {
            attempts.iter().any(|attempt| {
                attempt
                    .get("error")
                    .and_then(Value::as_str)
                    .is_some_and(|error| {
                        let lower = error.to_ascii_lowercase();
                        lower.contains("not found")
                            || lower.contains("does not exist")
                            || lower.contains("no such session")
                            || lower.contains("unknown session")
                            || lower.contains("session deleted")
                            || lower.contains("session expired")
                            || lower.contains("invalid session")
                    })
            })
        })
}

fn elicitation_event(note: &Value) -> Option<AcpEvent> {
    let params = note.get("params")?;
    let request_id = params.get("requestId")?.as_str()?;
    if !request_id.starts_with("elicit_") || request_id.len() > 128 {
        return None;
    }
    if note.get("notification")?.as_str()? == "elicitation/cancelled" {
        return Some(AcpEvent::ElicitationCancelled {
            request_id: request_id.to_owned(),
        });
    }
    let mode = params.get("mode")?.as_str()?;
    if !matches!(mode, "form" | "url") {
        return None;
    }
    Some(AcpEvent::ElicitationRequest {
        request_id: request_id.to_owned(),
        message: params
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .chars()
            .take(2000)
            .collect(),
        mode: mode.to_owned(),
        schema: params
            .pointer("/params/requestedSchema")
            .filter(|schema| schema.is_object() && schema.to_string().len() <= 16 * 1024)
            .cloned(),
        url: params
            .pointer("/params/url")
            .and_then(Value::as_str)
            .filter(|url| url.len() <= 2048)
            .map(str::to_owned),
    })
}

struct BusyGuard<'a> {
    busy: &'a AtomicBool,
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.busy.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EngineRuntime {
    Builtin(String),
    Custom(String, Vec<String>),
}

/// Convert the engine `modelOptions` projection into [`AcpSessionModelOptions`].
pub(crate) fn convert_engine_model_options(
    value: &Value,
) -> Result<AcpSessionModelOptions, AcpError> {
    let option = |item: &Value| {
        Some(AcpSessionOption {
            value: item.get("value")?.as_str()?.to_string(),
            name: item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
            description: item
                .get("description")
                .and_then(Value::as_str)
                .map(str::to_string),
        })
    };
    let models = value
        .get("models")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(option).collect())
        .unwrap_or_default();
    let mut reasoning_efforts = Vec::new();
    let mut extra_options = Vec::new();
    if let Some(items) = value.get("extra_options").and_then(Value::as_array) {
        for item in items {
            let id = item.get("id").and_then(Value::as_str).unwrap_or("");
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            let kind = item.get("kind");
            let select = kind.and_then(|kind| kind.get("Select"));
            let boolean = kind.and_then(|kind| kind.get("Boolean"));
            if id == "reasoning_effort" {
                if let Some(select) = select {
                    for entry in select
                        .get("options")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(option)
                    {
                        reasoning_efforts.push(entry);
                    }
                }
            }
            let kind = if let Some(select) = select {
                SessionConfigKind::Select {
                    options: select
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|entries| {
                            entries
                                .iter()
                                .filter_map(|entry| {
                                    Some(SessionConfigValue {
                                        value: entry.get("value")?.as_str()?.to_string(),
                                        name: entry
                                            .get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("")
                                            .to_string(),
                                        description: entry
                                            .get("description")
                                            .and_then(Value::as_str)
                                            .map(str::to_string),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    current: select
                        .get("current")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }
            } else if let Some(boolean) = boolean {
                SessionConfigKind::Boolean {
                    current: boolean
                        .get("current")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                }
            } else {
                SessionConfigKind::Unsupported
            };
            extra_options.push(SessionConfigOption {
                id: id.to_string(),
                name,
                description: None,
                category: None,
                kind,
            });
        }
    }
    Ok(AcpSessionModelOptions {
        models,
        reasoning_efforts,
        current_model_id: value
            .get("current_model_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        current_reasoning_effort: value
            .get("current_reasoning_effort")
            .and_then(Value::as_str)
            .map(str::to_string),
        extra_options,
    })
}

/// Accumulates `session/load` history replay into public turns.
#[derive(Default)]
struct LoadTranscriptProjector {
    turns: Vec<LoadedTurn>,
    pending_role: Option<String>,
    pending_text: String,
    notes_seen: usize,
    user_chunks: usize,
    agent_chunks: usize,
    ignored_notes: usize,
    truncated: bool,
    saturated: bool,
}

impl LoadTranscriptProjector {
    fn push(&mut self, note: &Value) {
        self.notes_seen += 1;
        let params = note.get("params").unwrap_or(note);
        let update = params.get("update").unwrap_or(params);
        let kind = update.get("sessionUpdate").and_then(Value::as_str);
        let (role, text) = match kind {
            Some("user_message_chunk") => {
                self.user_chunks += 1;
                ("user", content_blocks_text(update.get("content")))
            }
            Some("agent_message_chunk") => {
                self.agent_chunks += 1;
                ("agent", content_blocks_text(update.get("content")))
            }
            _ => {
                self.ignored_notes += 1;
                return;
            }
        };
        if text.is_empty() {
            return;
        }
        match self.pending_role.as_deref() {
            Some(current) if current == role => {
                self.pending_text.push_str(&text);
            }
            _ => {
                self.flush();
                self.pending_role = Some(role.to_string());
                self.pending_text = text;
            }
        }
        if self.pending_text.len() > MAX_LOADED_TRANSCRIPT_MESSAGE_CHARS {
            // Byte truncation panics on non-char-boundaries (fatal for CJK
            // histories); walk back to one instead of losing the whole load.
            let mut end = MAX_LOADED_TRANSCRIPT_MESSAGE_CHARS;
            while !self.pending_text.is_char_boundary(end) {
                end -= 1;
            }
            self.pending_text.truncate(end);
            self.truncated = true;
        }
    }

    fn flush(&mut self) {
        if let Some(role) = self.pending_role.take() {
            if self.turns.len() < MAX_LOADED_TRANSCRIPT_TURNS {
                if let Some(turn) = LoadedTurn::new(&role, std::mem::take(&mut self.pending_text)) {
                    self.turns.push(turn);
                }
            } else {
                self.saturated = true;
            }
            self.pending_text.clear();
        }
    }

    fn finish(mut self) -> Vec<LoadedTurn> {
        self.flush();
        self.turns
    }
}

/// Filter `session/list` results down to Dawnsight-owned sessions in `workspace`.
///
/// Check Dawnsight ownership (`SessionRegistry` or active `live` session in
/// `(profile_id, workspace)`) FIRST so agents that normalize or alter `item.cwd`
/// (e.g. Windows `file:///` URIs, `/C:/...`, or agent default dirs) can never
/// wipe out Dawnsight's own sessions. Foreign IDE/CLI sessions and sessions
/// belonging to other drama folders are neither owned nor live in `workspace`
/// and remain strictly excluded.
fn filter_owned_sessions(
    items: Vec<AgentSessionInfo>,
    profile_id: &str,
    workspace: &Path,
    registry: &SessionRegistry,
    live: Option<&LiveSession>,
    seen_ids: &mut HashSet<String>,
) -> Vec<AgentSessionInfo> {
    let workspace_str = workspace.to_string_lossy();
    let mut kept = Vec::new();
    for mut item in items {
        let session_id = item.session_id.trim();
        if session_id.is_empty() || !seen_ids.insert(session_id.to_string()) {
            continue;
        }
        if let Some(title) = item.title.as_deref() {
            if title.starts_with("<dawnsight-chat-display>") {
                let cleaned = without_display_hint(title);
                item.title = (!cleaned.is_empty()).then(|| cleaned.to_owned());
            }
        }
        let is_live = live.is_some_and(|active| {
            active.profile_id == profile_id
                && active.session_id == session_id
                && same_workspace(&active.cwd.to_string_lossy(), &workspace_str)
        });
        let is_owned = registry.owns_in_workspace(profile_id, workspace, session_id);
        if is_owned || is_live {
            kept.push(item);
            continue;
        }
        let item_cwd = item.cwd.trim();
        let is_tagged_chat = item.kind.as_deref() == Some("chat")
            && !item_cwd.is_empty()
            && same_workspace(item_cwd, &workspace_str);
        if is_tagged_chat {
            kept.push(item);
        }
    }
    kept
}

impl Default for AcpService {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_guidance_is_retryable_scoped_and_hidden_in_replay() {
        let registry = SessionRegistry::in_memory();
        let session = ghost_session();
        registry.record(&session.profile_id, &session.cwd, &session.session_id, None);
        let prepare = |kind: PromptKind| kind.prepare("继续".into(), &registry, &session);
        let plain = ("继续".to_string(), None);
        assert_eq!(without_display_hint("<dawnsight-chat-display>以下是播"), "");
        assert_eq!(without_display_hint("剧情回顾"), "剧情回顾");
        assert_eq!(prepare(PromptKind::Shortcut), plain);
        // A thread created before the switch to optional guides receives
        // the updated preference once, without replacing the thread.
        registry.complete_turn(
            &session.profile_id,
            &session.cwd,
            &session.session_id,
            Some("previous-card-default"),
        );
        let (text, revision) = prepare(PromptKind::FreeChat);
        assert!(text.contains(dawnsight_mcp::CHAT_GENUI_GUIDANCE.trim_end()));
        assert!(text.contains("dawnsight_get_display_guide"));
        assert!(!text.contains("```"));
        assert!(!text.contains("回答先用一句话"));
        assert_eq!(prepare(PromptKind::FreeChat).0, text);
        assert_eq!(
            LoadedTurn::new("user", text.clone()).map(|turn| turn.text),
            Some("继续".into())
        );
        assert_eq!(
            LoadedTurn::new("agent", text.clone()).map(|turn| turn.text),
            Some(text)
        );
        registry.complete_turn(
            &session.profile_id,
            &session.cwd,
            &session.session_id,
            revision,
        );
        assert_eq!(prepare(PromptKind::FreeChat), plain);
    }

    #[test]
    fn only_canonical_audio_for_the_selected_live_model_is_accepted() {
        use crate::acp::audio::ChatRecording;
        use base64::{engine::general_purpose::STANDARD, Engine};
        use dawnsight_media::alhazen_audio::encode_wav_pcm16_mono;
        let mut session = ghost_session();
        session.model_options = Some(AcpSessionModelOptions {
            current_model_id: Some("voice-model".into()),
            ..Default::default()
        });
        let wav = encode_wav_pcm16_mono(&[0.125; 4000], 16000).unwrap();
        let recording = || ChatRecording {
            data: STANDARD.encode(&wav),
            session_id: "ghost".into(),
            model_id: Some("voice-model".into()),
        };
        assert!(recording().into_block(&session).is_err());
        session.audio_prompts = true;
        let accepted = recording().into_block(&session).unwrap();
        assert_eq!(
            accepted,
            json!({
                "type": "audio", "mimeType": "audio/wav", "data": STANDARD.encode(&wav)
            })
        );
        for rejected in [
            ChatRecording {
                data: "not audio".into(),
                ..recording()
            },
            ChatRecording {
                data: STANDARD.encode(b"RIFF"),
                ..recording()
            },
            ChatRecording {
                session_id: "old".into(),
                ..recording()
            },
            ChatRecording {
                model_id: Some("other".into()),
                ..recording()
            },
            ChatRecording {
                model_id: None,
                ..recording()
            },
        ] {
            assert!(rejected.into_block(&session).is_err());
        }
    }

    fn ghost_session() -> LiveSession {
        LiveSession {
            session_id: "ghost".to_string(),
            profile_id: "opencode".to_string(),
            cwd: PathBuf::from("C:\\ghost"),
            model_options: None,
            inject_steering: false,
            audio_prompts: false,
            // Never-spawned engine sits at generation 0; any recorded
            // session from a dead engine is stale by construction.
            engine_gen: u64::MAX,
        }
    }

    #[test]
    fn restore_report_does_not_claim_new_session_or_unknown_failure_is_resumed_or_deleted() {
        assert_eq!(
            session_restore_outcome(
                &json!({"sessionId":"a","restoreMethod":"resume"}),
                Some("a")
            ),
            Some(ResumeOutcome::Resumed)
        );
        assert_eq!(
            session_restore_outcome(
                &json!({"sessionId":"b","restoreMethod":"resume"}),
                Some("a")
            ),
            Some(ResumeOutcome::NotRestored)
        );
        assert_eq!(
            session_restore_outcome(
                &json!({"sessionId":"b","restoreMethod":"new","openReport":{"restoreAttempts":[{"error":"Session is already in use"}]}}),
                Some("a")
            ),
            Some(ResumeOutcome::Occupied)
        );
        assert_eq!(
            session_restore_outcome(&json!({"sessionId":"b","restoreMethod":"new"}), None),
            None
        );
    }

    #[test]
    fn projects_agent_questions_and_cancellation_with_correlated_id() {
        let note = json!({"notification":"elicitation/request","params":{"requestId":"elicit_test","mode":"form","message":"Which chapter?","params":{"requestedSchema":{"type":"object"}}}});
        assert!(
            matches!(elicitation_event(&note), Some(AcpEvent::ElicitationRequest { request_id, schema: Some(_), .. }) if request_id == "elicit_test")
        );
        assert!(
            matches!(elicitation_event(&json!({"notification":"elicitation/cancelled","params":{"requestId":"elicit_test"}})), Some(AcpEvent::ElicitationCancelled { request_id }) if request_id == "elicit_test")
        );
    }

    #[test]
    fn stale_generation_invalidates_ghost_session() {
        let service = AcpService::new();
        assert_eq!(service.engine.generation(), 0);
        *service.session.lock().expect("session lock") = Some(ghost_session());
        // `live_session_id` never touches the engine process: pure state check.
        assert!(service.live_session_id().is_err());
    }

    #[test]
    fn resume_hint_is_namespaced_by_profile_workspace_and_prompt_revision() {
        let media_dir = std::env::temp_dir().join("dawnsight-acp-hint-test");
        std::fs::create_dir_all(&media_dir).expect("mkdir");
        let media_hint = media_dir.to_str().expect("utf8").to_string();
        let workspace = resolve_agent_workspace(Some(&media_hint)).expect("workspace");
        let current_rev = super::super::prompt_revision::current_system_prompt_revision();
        let hint = SavedSessionHint {
            session_id: "ses_1".to_string(),
            profile_id: "codex".to_string(),
            cwd: media_hint,
            prompt_revision: Some(current_rev.to_string()),
        };
        // Matching profile + directory + current prompt revision: honored.
        assert_eq!(
            AcpService::resume_id_for(Some(&hint), "codex", &workspace, Some(current_rev)),
            Some("ses_1".to_string())
        );
        // Foreign profile: dropped.
        assert!(
            AcpService::resume_id_for(Some(&hint), "opencode", &workspace, Some(current_rev))
                .is_none()
        );
        // Same profile but foreign directory: dropped.
        let other = resolve_agent_workspace(None).expect("default root");
        if other != workspace {
            assert!(
                AcpService::resume_id_for(Some(&hint), "codex", &other, Some(current_rev))
                    .is_none()
            );
        }
        // Pre-upgrade hint (missing prompt_revision) or stale prompt_revision: dropped on auto-resume.
        let legacy_hint = SavedSessionHint {
            prompt_revision: None,
            ..hint.clone()
        };
        assert!(AcpService::resume_id_for(
            Some(&legacy_hint),
            "codex",
            &workspace,
            Some(current_rev)
        )
        .is_none());
        let stale_hint = SavedSessionHint {
            prompt_revision: Some("v1.0-oldrev".to_string()),
            ..hint.clone()
        };
        assert!(AcpService::resume_id_for(
            Some(&stale_hint),
            "codex",
            &workspace,
            Some(current_rev)
        )
        .is_none());
        // Explicit user history selection (`expected_prompt_revision = None`): allowed for viewing/switching.
        assert_eq!(
            AcpService::resume_id_for(Some(&legacy_hint), "codex", &workspace, None),
            Some("ses_1".to_string())
        );
        assert_eq!(
            AcpService::resume_id_for(Some(&stale_hint), "codex", &workspace, None),
            Some("ses_1".to_string())
        );
        // Already-hashed workspace emitted by SessionSaved must round-trip without double-hashing.
        let hashed_hint = SavedSessionHint {
            cwd: workspace.to_string_lossy().into_owned(),
            ..hint.clone()
        };
        assert_eq!(
            AcpService::resume_id_for(Some(&hashed_hint), "codex", &workspace, Some(current_rev)),
            Some("ses_1".to_string())
        );
        // Empty id: dropped.
        let empty = SavedSessionHint {
            session_id: "  ".to_string(),
            profile_id: "codex".to_string(),
            cwd: hint.cwd.clone(),
            prompt_revision: Some(current_rev.to_string()),
        };
        assert!(
            AcpService::resume_id_for(Some(&empty), "codex", &workspace, Some(current_rev))
                .is_none()
        );
        // Missing hint: dropped.
        assert!(AcpService::resume_id_for(None, "codex", &workspace, Some(current_rev)).is_none());
        let _ = std::fs::remove_dir_all(&media_dir);
    }

    #[test]
    fn auto_resume_falls_back_to_per_workspace_registry_when_global_hint_moved() {
        let dir = std::env::temp_dir().join(format!(
            "dawnsight-acp-autoresume-test-{}",
            std::process::id()
        ));
        let drama_a = dir.join("drama-a");
        let drama_b = dir.join("drama-b");
        std::fs::create_dir_all(&drama_a).expect("mkdir a");
        std::fs::create_dir_all(&drama_b).expect("mkdir b");
        let ws_a = resolve_agent_workspace(drama_a.to_str()).expect("ws a");
        let ws_b = resolve_agent_workspace(drama_b.to_str()).expect("ws b");
        let current_rev = super::super::prompt_revision::current_system_prompt_revision();

        let service = AcpService::with_test_engine(SidecarEngine::new());
        service
            .registry
            .record("antigravity-cli", &ws_a, "ses_a1", Some(current_rev));
        service
            .registry
            .record("antigravity-cli", &ws_b, "ses_b1", Some(current_rev));

        // Global per-profile hint currently points at Drama B, but user returned to Drama A.
        let hint_for_b = SavedSessionHint {
            session_id: "ses_b1".to_string(),
            profile_id: "antigravity-cli".to_string(),
            cwd: ws_b.to_string_lossy().into_owned(),
            prompt_revision: Some(current_rev.to_string()),
        };
        let (resume_id, resume_rev) = service.resolve_auto_resume(
            Some(&hint_for_b),
            "antigravity-cli",
            &ws_a,
            Some(current_rev),
        );
        assert_eq!(resume_id.as_deref(), Some("ses_a1"));
        assert_eq!(resume_rev.as_deref(), Some(current_rev));

        // Switching to a brand-new folder never resumes Drama A or Drama B.
        let drama_c = dir.join("drama-c");
        std::fs::create_dir_all(&drama_c).expect("mkdir c");
        let ws_c = resolve_agent_workspace(drama_c.to_str()).expect("ws c");
        let (none_id, _) = service.resolve_auto_resume(
            Some(&hint_for_b),
            "antigravity-cli",
            &ws_c,
            Some(current_rev),
        );
        assert!(none_id.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn filter_owned_sessions_drops_foreign_ide_and_other_workspace_sessions() {
        let dir =
            std::env::temp_dir().join(format!("dawnsight-acp-filter-test-{}", std::process::id()));
        let drama_a = dir.join("drama-a");
        let drama_b = dir.join("drama-b");
        std::fs::create_dir_all(&drama_a).expect("mkdir a");
        std::fs::create_dir_all(&drama_b).expect("mkdir b");
        let ws_a = resolve_agent_workspace(drama_a.to_str()).expect("ws a");
        let ws_b = resolve_agent_workspace(drama_b.to_str()).expect("ws b");
        let ws_a_str = ws_a.to_string_lossy().into_owned();
        let ws_b_str = ws_b.to_string_lossy().into_owned();

        let registry = SessionRegistry::in_memory();
        registry.record("antigravity-cli", &ws_a, "ds_a1", Some("rev-1"));
        registry.record("antigravity-cli", &ws_b, "ds_b1", Some("rev-1"));

        let live = LiveSession {
            session_id: "ds_live".to_string(),
            profile_id: "antigravity-cli".to_string(),
            cwd: ws_a.clone(),
            model_options: None,
            inject_steering: false,
            audio_prompts: false,
            engine_gen: 1,
        };

        let raw = vec![
            // Owned Dawnsight session in ws_a with real cwd -> KEEP
            AgentSessionInfo {
                session_id: "ds_a1".to_string(),
                cwd: ws_a_str.clone(),
                title: Some("韩剧第 1 集讨论".to_string()),
                updated_at: Some("2026-12-12T15:00:00Z".to_string()),
                kind: None,
            },
            // Owned Dawnsight session in ws_a even if agent returns empty cwd -> KEEP
            AgentSessionInfo {
                session_id: "ds_live".to_string(),
                cwd: String::new(),
                title: Some("当前新对话".to_string()),
                updated_at: Some("2026-12-12T15:10:00Z".to_string()),
                kind: None,
            },
            // Foreign Antigravity CLI project with its own cwd -> DROP
            AgentSessionInfo {
                session_id: "ide_autumnflow".to_string(),
                cwd: "D:\\projects\\autumnflow".to_string(),
                title: Some("Autumnflow Application Code Analysis".to_string()),
                updated_at: Some("2026-12-12T15:04:00Z".to_string()),
                kind: None,
            },
            // Foreign Antigravity CLI session even if agent stamps requested ws_a onto cwd -> DROP
            AgentSessionInfo {
                session_id: "ide_stamped".to_string(),
                cwd: ws_a_str.clone(),
                title: Some("Current Project Review Evaluation".to_string()),
                updated_at: Some("2026-12-12T15:05:00Z".to_string()),
                kind: None,
            },
            // Foreign Antigravity CLI session with empty cwd -> DROP
            AgentSessionInfo {
                session_id: "ide_empty_cwd".to_string(),
                cwd: String::new(),
                title: Some("General Greeting".to_string()),
                updated_at: Some("2026-12-12T14:28:00Z".to_string()),
                kind: None,
            },
            // Dawnsight session belonging to Drama B -> DROP
            AgentSessionInfo {
                session_id: "ds_b1".to_string(),
                cwd: ws_b_str,
                title: Some("另一部剧的讨论".to_string()),
                updated_at: Some("2026-12-12T14:00:00Z".to_string()),
                kind: None,
            },
            // Pre-registry Dawnsight-tagged chat session in ws_a -> KEEP
            AgentSessionInfo {
                session_id: "ds_legacy_kind".to_string(),
                cwd: ws_a_str,
                title: Some("老版本对话".to_string()),
                updated_at: Some("2026-12-11T10:00:00Z".to_string()),
                kind: Some("chat".to_string()),
            },
        ];

        let mut seen = HashSet::new();
        let kept = filter_owned_sessions(
            raw,
            "antigravity-cli",
            &ws_a,
            &registry,
            Some(&live),
            &mut seen,
        );
        let ids: Vec<&str> = kept.iter().map(|item| item.session_id.as_str()).collect();
        assert_eq!(ids, vec!["ds_a1", "ds_live", "ds_legacy_kind"]);

        // Owned and live Dawnsight sessions survive even when the agent returns a
        // mangled / default / URI-formatted cwd (Windows agy acp regression guard).
        let mut mangled_seen = HashSet::new();
        let mangled = filter_owned_sessions(
            vec![
                AgentSessionInfo {
                    session_id: "ds_a1".to_string(),
                    cwd: "file:///c%3A/Users/default-agent-home".to_string(),
                    title: Some("韩剧第 1 集讨论".to_string()),
                    updated_at: Some("2026-12-12T15:00:00Z".to_string()),
                    kind: None,
                },
                AgentSessionInfo {
                    session_id: "ds_live".to_string(),
                    cwd: "/c:/other-cwd".to_string(),
                    title: Some("当前新对话".to_string()),
                    updated_at: Some("2026-12-12T15:10:00Z".to_string()),
                    kind: None,
                },
                AgentSessionInfo {
                    session_id: "ide_foreign".to_string(),
                    cwd: "file:///c%3A/Users/default-agent-home".to_string(),
                    title: Some("External IDE Chat".to_string()),
                    updated_at: Some("2026-12-12T15:11:00Z".to_string()),
                    kind: None,
                },
            ],
            "antigravity-cli",
            &ws_a,
            &registry,
            Some(&live),
            &mut mangled_seen,
        );
        let mangled_ids: Vec<&str> = mangled
            .iter()
            .map(|item| item.session_id.as_str())
            .collect();
        assert_eq!(mangled_ids, vec!["ds_a1", "ds_live"]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn permanent_missing_detection_preserves_registry_on_transient_errors() {
        let missing = serde_json::json!({
            "openReport": {
                "restoreAttempts": [
                    { "method": "resume", "ok": false, "error": "Session not found" }
                ]
            }
        });
        assert!(is_session_permanently_missing(&missing));

        let transient_timeout = serde_json::json!({
            "openReport": {
                "restoreAttempts": [
                    { "method": "resume", "ok": false, "error": "Request timed out after 30s" }
                ]
            }
        });
        assert!(!is_session_permanently_missing(&transient_timeout));

        let occupied = serde_json::json!({
            "openReport": {
                "restoreAttempts": [
                    { "method": "resume", "ok": false, "error": "Session is already active" }
                ]
            }
        });
        assert!(!is_session_permanently_missing(&occupied));
    }

    fn permission_note() -> serde_json::Value {
        serde_json::json!({
            "notification": "permission/request",
            "params": {
                "requestId": "req_1",
                "sessionId": "ses_1",
                "toolCall": { "id": "t1", "title": "read file" },
                "params": {
                    "options": [
                        { "optionId": "allow_once", "name": "Allow once", "kind": "allow_once" },
                        { "optionId": "deny", "name": "Deny", "kind": "deny" },
                    ],
                },
            },
        })
    }

    #[test]
    fn ask_mode_forwards_permission_to_ui() {
        let service = AcpService::new();
        *service.permission_mode.lock().expect("mode lock") = PermissionMode::Ask;
        let mut events = Vec::new();
        // Ask mode never answers inline: false tells the caller to forward
        // the request event to the UI.
        assert!(!service
            .auto_approve_permission(&permission_note(), &mut |event| { events.push(event) }));
        assert!(events.is_empty());
    }

    #[test]
    fn auto_mode_does_not_approve_protected_requests() {
        let service = AcpService::new();
        for flag in ["nonAutoApprovable", "securityWarning"] {
            let mut note = permission_note();
            note["params"][flag] = json!(true);
            assert!(!service.auto_approve_permission(&note, &mut |_| {
                panic!("protected permission was answered automatically");
            }));
        }
    }

    #[test]
    fn auto_mode_approves_without_ui_event() {
        let service = AcpService::new();
        *service.permission_mode.lock().expect("mode lock") = PermissionMode::Auto;
        let mut events = Vec::new();
        // Well-formed request in Auto mode is answered inline (a worker
        // thread responds to the engine); the UI only sees the resolution.
        // Skipped when the engine binary is absent to avoid spawning nothing.
        if !super::super::engine::engine_binary_present() {
            eprintln!("SKIP: acp-engine binary missing");
            return;
        }
        assert!(service
            .auto_approve_permission(&permission_note(), &mut |event| { events.push(event) }));
        assert!(matches!(
            events.as_slice(),
            [AcpEvent::PermissionResolved { .. }]
        ));
        std::thread::sleep(std::time::Duration::from_secs(2));
    }

    /// Live regression for the Auto-approve path: a prompt that drives the
    /// agent into dawnsight MCP tools must answer in minutes, not stall on
    /// an unanswered permission request. Needs engine + codex login + network.
    /// Run explicitly (the suite skips it by default).
    #[test]
    #[ignore = "needs acp-engine binary + logged-in codex + network (~4min)"]
    fn prompt_with_mcp_tools_auto_approves() {
        crate::acp::adapter::install_session_environment();
        let service = AcpService::new();
        assert!(service.permission_mode_auto());
        let hint: AgentProfilesHint = serde_json::from_value(serde_json::json!({
            "activeProfileId": "codex",
            "profiles": [{
                "id": "codex",
                "name": "ChatGPT",
                "kind": "Codex",
                "command": "bunx.exe",
                "args": ["@agentclientprotocol/codex-acp@latest"],
                "env": {},
            }],
        }))
        .expect("codex hint parses");
        let workspace = std::env::temp_dir().join(format!(
            "dawnsight-auto-approve-test-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&workspace).expect("test workspace");
        let workspace_text = workspace.to_str().expect("utf8").to_string();
        let started = std::time::Instant::now();
        let text = service
            .prompt(
                "调用 dawnsight MCP 工具查询当前媒体信息，然后用一句话中文总结你看到了什么。"
                    .to_string(),
                Some(workspace_text),
                Some("codex".to_string()),
                Vec::new(),
                None,
                AcpClientSettings::default(),
                hint,
                PromptKind::FreeChat,
                |event| {
                    if let AcpEvent::Failed { code, message } = &event {
                        panic!("prompt failed event: {code} {message}");
                    }
                },
            )
            .expect("prompt answers");
        let elapsed = started.elapsed();
        assert!(!text.trim().is_empty(), "prompt returned no text");
        assert!(
            elapsed < std::time::Duration::from_secs(300),
            "tool-call prompt stalled: {elapsed:?}"
        );
        service.close_session_for_shutdown();
        let _ = std::fs::remove_dir_all(&workspace);
    }

    #[test]
    fn auto_mode_without_options_falls_back_to_ui() {
        let service = AcpService::new();
        *service.permission_mode.lock().expect("mode lock") = PermissionMode::Auto;
        let note = serde_json::json!({
            "notification": "permission/request",
            "params": { "requestId": "req_9", "params": { "options": [] } },
        });
        let mut events = Vec::new();
        assert!(!service.auto_approve_permission(&note, &mut |event| { events.push(event) }));
        assert!(events.is_empty());
    }

    /// Live contract: the status lineup comes from the built-in Rust engine
    /// runtime registry (ids, names, empty launch specs), never from a
    /// hardcoded matrix, and custom-kind built-ins such as `antigravity-cli`
    /// and `pi-native` route through `EngineRuntime::Builtin` so provider
    /// dialects and native protocols stay intact.
    #[test]
    fn status_lineup_comes_from_engine_registry() {
        let service = AcpService::new();
        let hint = AgentProfilesHint {
            active_profile_id: "codex".to_string(),
            profiles: Vec::new(),
        };
        let status = service.status(&hint);
        assert!(status.adapter_found);
        let ids: Vec<&str> = status
            .profiles
            .iter()
            .map(|profile| profile.id.as_str())
            .collect();
        // Engine transport ids surface as stable product ids.
        for expected in [
            "codex",
            "claude",
            "cursor",
            "deepseek",
            "gemini",
            "copilot",
            "opencode",
            "antigravity-cli",
            "pi-native",
        ] {
            assert!(
                ids.contains(&expected),
                "engine lineup missing {expected}: {ids:?}"
            );
        }
        // The registry returns product metadata; the native engine resolves
        // executables and provider dialects at connect time.
        for profile_id in ["codex", "antigravity-cli", "pi-native"] {
            let entry = status
                .profiles
                .iter()
                .find(|profile| profile.id == profile_id)
                .unwrap_or_else(|| panic!("{profile_id} entry missing"));
            assert!(
                entry.command.is_empty() && entry.args.is_empty(),
                "{profile_id} must expose empty command/args so runtime_for selects Builtin"
            );
        }
        let codex = status
            .profiles
            .iter()
            .find(|profile| profile.id == "codex")
            .expect("codex entry");
        let codex_input = serde_json::from_value(serde_json::to_value(codex).unwrap()).unwrap();
        let runtime = AcpService::runtime_for(&codex_input).unwrap();
        assert_eq!(runtime, EngineRuntime::Builtin("codex-native".to_string()));
        assert_eq!(
            AcpService::acp_fallback_runtime_for(&runtime),
            Some("codex-acp")
        );
        let agy = status
            .profiles
            .iter()
            .find(|profile| profile.id == "antigravity-cli")
            .expect("antigravity-cli entry");
        let agy_input = serde_json::from_value(serde_json::to_value(agy).unwrap()).unwrap();
        assert_eq!(
            AcpService::runtime_for(&agy_input).unwrap(),
            EngineRuntime::Builtin("antigravity-cli".to_string())
        );
        let pi = status
            .profiles
            .iter()
            .find(|profile| profile.id == "pi-native")
            .expect("pi-native entry");
        let pi_input = serde_json::from_value(serde_json::to_value(pi).unwrap()).unwrap();
        assert_eq!(
            AcpService::runtime_for(&pi_input).unwrap(),
            EngineRuntime::Builtin("pi-native".to_string())
        );
        service.close_session_for_shutdown();
    }

    /// Engine-only lineup: app-side hint entries never surface in status.
    /// Runs without the engine binary (that is exactly the path under test);
    /// skips when a binary is present since the live registry takes over.
    #[test]
    fn status_without_engine_reports_empty_lineup() {
        if super::super::engine::engine_binary_present() {
            eprintln!("SKIP: acp-engine binary present, live registry owns lineup");
            return;
        }
        let service = AcpService::new();
        let hint = AgentProfilesHint {
            active_profile_id: "codex".to_string(),
            profiles: vec![
                crate::acp::model::AgentProfileInput {
                    id: "codex".to_string(),
                    name: "ChatGPT".to_string(),
                    kind: crate::acp::model::AgentKind::Codex,
                    command: "bunx".to_string(),
                    args: vec!["pkg".to_string()],
                    env: std::collections::HashMap::new(),
                    launcher: None,
                    env_preset: None,
                    auth_policy: None,
                    auth_methods: Vec::new(),
                    session_storage: None,
                },
                crate::acp::model::AgentProfileInput {
                    id: "stale-copy".to_string(),
                    name: "ChatGPT".to_string(),
                    kind: crate::acp::model::AgentKind::Custom,
                    command: String::new(),
                    args: Vec::new(),
                    env: std::collections::HashMap::new(),
                    launcher: None,
                    env_preset: None,
                    auth_policy: None,
                    auth_methods: Vec::new(),
                    session_storage: None,
                },
            ],
        };
        let status = service.status(&hint);
        assert!(!status.adapter_found);
        assert!(status.profiles.is_empty());
        service.close_session_for_shutdown();
    }

    #[test]
    fn commandless_engine_registry_profile_uses_its_runtime_id() {
        let mut profile: super::super::model::AgentProfileInput = serde_json::from_value(json!({
            "id": "codex-native", "name": "Codex native", "kind": "Custom", "command": ""
        }))
        .unwrap();
        assert_eq!(
            AcpService::runtime_for(&profile).unwrap(),
            EngineRuntime::Builtin("codex-native".to_string())
        );
        profile.command = "/custom/codex".to_string();
        assert_eq!(
            AcpService::runtime_for(&profile).unwrap(),
            EngineRuntime::Custom("/custom/codex".to_string(), vec![])
        );
    }

    #[test]
    fn runtime_ids_translate_to_stable_product_ids() {
        assert_eq!(
            AcpService::profile_id_for_runtime_id("codex-native"),
            "codex"
        );
        assert_eq!(AcpService::profile_id_for_runtime_id("codex-acp"), "codex");
        assert_eq!(
            AcpService::profile_id_for_runtime_id("claude-native"),
            "claude"
        );
        assert_eq!(
            AcpService::profile_id_for_runtime_id("claude-sdk"),
            "claude"
        );
        assert_eq!(AcpService::profile_id_for_runtime_id("claude"), "claude");
        assert_eq!(
            AcpService::profile_id_for_runtime_id("cursor-cli"),
            "cursor"
        );
        assert_eq!(
            AcpService::profile_id_for_runtime_id("opencode"),
            "opencode"
        );
        // Unknown future ids (e.g. `opencode-v2`) pass through so new engine
        // releases need no backend change.
        assert_eq!(
            AcpService::profile_id_for_runtime_id("opencode-v2"),
            "opencode-v2"
        );
    }

    #[test]
    fn codex_and_claude_prefer_native_with_acp_fallback() {
        let codex: super::super::model::AgentProfileInput = serde_json::from_value(json!({
            "id": "codex", "name": "ChatGPT", "kind": "Codex", "command": ""
        }))
        .unwrap();
        let codex_rt = AcpService::runtime_for(&codex).unwrap();
        assert_eq!(codex_rt, EngineRuntime::Builtin("codex-native".to_string()));
        assert_eq!(
            AcpService::acp_fallback_runtime_for(&codex_rt),
            Some("codex-acp")
        );

        let claude: super::super::model::AgentProfileInput = serde_json::from_value(json!({
            "id": "claude", "name": "Claude", "kind": "Claude", "command": ""
        }))
        .unwrap();
        let claude_rt = AcpService::runtime_for(&claude).unwrap();
        assert_eq!(
            claude_rt,
            EngineRuntime::Builtin("claude-native".to_string())
        );
        assert_eq!(
            AcpService::acp_fallback_runtime_for(&claude_rt),
            Some("claude")
        );

        // Legacy saved profile ids still resolve to the unified product entries.
        let hint = AgentProfilesHint {
            active_profile_id: "codex-native".to_string(),
            profiles: vec![codex, claude],
        };
        assert_eq!(
            AcpService::resolve_profile(&hint, None).unwrap().id,
            "codex"
        );
        assert_eq!(
            AcpService::resolve_profile(&hint, Some("claude-native"))
                .unwrap()
                .id,
            "claude"
        );
        assert_eq!(
            AcpService::resolve_profile(&hint, Some("claude-sdk"))
                .unwrap()
                .id,
            "claude"
        );
    }
}
