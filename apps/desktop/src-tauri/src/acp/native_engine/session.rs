//! Async worker loop hosting a live `turnforge::runtime::SessionGroup` or
//! custom `turnforge::native::stdio::SessionGroup` on a dedicated Tokio
//! `LocalSet` thread.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::{mpsc as tokio_mpsc, oneshot, Notify};
use turnforge::native::{
    codex, stdio, ClientError, ElicitationMode, OpenMode, UrlDecision, UrlRequest,
};
use turnforge::runtime::{
    CloseSessionRequest, Launch, ListSessionsRequest, LoadSessionRequest, NativeTools,
    NewSessionRequest, PromptRequest, Protocol, QuotaStatusRequest, ResumeSessionRequest,
    SessionGroup, SessionId, TurnHandle,
};

use super::catalog::{list_runtimes, resolve_runtime, ResolvedRuntime};
use super::projection::{
    acp_config_options, build_prompt_blocks, capabilities_payload, codex_config_options,
    parse_mcp_servers, quota_payload, stdio_capabilities_payload, stop_reason_str, tagged_update,
    NativeProjector,
};

pub(super) struct Command {
    pub method: String,
    pub params: Value,
    pub reply: std_mpsc::Sender<Result<Value, String>>,
}

// IDs cross the UI boundary. A late answer must not match a request on
// another profile, or a newly opened instance of a previously closed one.
static NEXT_INTERACTION_ID: AtomicU64 = AtomicU64::new(1);

pub(super) struct WorkerShared {
    pub update_sink: super::super::engine::UpdateSink,
    pub upstream_disconnected: AtomicBool,
    pub connected: AtomicBool,
    pub active_turns: Mutex<HashMap<String, TurnHandle>>,
    pub custom_cancels: Mutex<HashMap<String, Arc<Notify>>>,
    pub pending_permissions: Mutex<HashMap<String, oneshot::Sender<Option<String>>>>,
    pub pending_elicitations: Mutex<HashMap<String, oneshot::Sender<Value>>>,
}

impl WorkerShared {
    pub(super) fn new() -> Self {
        Self {
            update_sink: Default::default(),
            upstream_disconnected: AtomicBool::new(false),
            connected: AtomicBool::new(false),
            active_turns: Mutex::new(HashMap::new()),
            custom_cancels: Mutex::new(HashMap::new()),
            pending_permissions: Mutex::new(HashMap::new()),
            pending_elicitations: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn emit(&self, notification: Value) {
        self.update_sink.emit(notification);
    }

    pub(super) fn respond_permission(&self, params: &Value) -> Result<Value, String> {
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "engine -32602: permission/respond requires requestId".to_string())?;
        let tx = self
            .pending_permissions
            .lock()
            .map_err(|_| "permission state poisoned".to_string())?
            .remove(request_id)
            .ok_or_else(|| {
                format!(
                    "engine -32007: permission request {request_id} not found or already resolved"
                )
            })?;
        let option_id = match params.pointer("/outcome/outcome").and_then(Value::as_str) {
            Some("selected") => params
                .pointer("/outcome/optionId")
                .and_then(Value::as_str)
                .map(str::to_string),
            _ => None,
        };
        let _ = tx.send(option_id);
        Ok(json!({ "success": true }))
    }

    pub(super) fn respond_elicitation(&self, params: &Value) -> Result<Value, String> {
        let request_id = params
            .get("requestId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "engine -32602: elicitation/respond requires requestId".to_string())?;
        let tx = self
            .pending_elicitations
            .lock()
            .map_err(|_| "elicitation state poisoned".to_string())?
            .remove(request_id)
            .ok_or_else(|| {
                format!(
                    "engine -32007: elicitation request {request_id} not found or already resolved"
                )
            })?;
        let response = params.get("response").cloned().unwrap_or(Value::Null);
        let _ = tx.send(response);
        Ok(json!({ "success": true }))
    }

    pub(super) fn cancel_session(&self, params: &Value) -> Result<Value, String> {
        let session_id = params
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Ok(turns) = self.active_turns.lock() {
            if let Some(handle) = turns.get(session_id) {
                handle.cancel();
            }
        }
        if let Ok(cancels) = self.custom_cancels.lock() {
            if let Some(notify) = cancels.get(session_id) {
                notify.notify_waiters();
            }
        }
        Ok(json!({ "success": true }))
    }

    pub(super) fn clear_pending(&self) {
        if let Ok(mut guard) = self.active_turns.lock() {
            for (_, handle) in guard.drain() {
                handle.cancel();
            }
        }
        if let Ok(mut guard) = self.custom_cancels.lock() {
            for (_, notify) in guard.drain() {
                notify.notify_waiters();
            }
        }
        if let Ok(mut guard) = self.pending_permissions.lock() {
            guard.clear();
        }
        if let Ok(mut guard) = self.pending_elicitations.lock() {
            guard.clear();
        }
    }
}

#[derive(Clone, Default)]
struct PendingOpenSettings {
    permission_mode: stdio::PermissionMode,
    trusted_tools: Vec<(String, String)>,
    ephemeral: bool,
    sandbox: codex::Sandbox,
    approval: codex::ApprovalPolicy,
    elicitation_form: bool,
    elicitation_url: bool,
    env: BTreeMap<String, String>,
}

struct ConnectSpec {
    runtime: ResolvedRuntime,
    workspace: PathBuf,
    elicitation_form: bool,
    elicitation_url: bool,
}

enum NextAction {
    Idle,
    Reconnect(ConnectSpec, std_mpsc::Sender<Result<Value, String>>),
    Shutdown,
}

pub(super) async fn worker_main(
    mut rx: tokio_mpsc::UnboundedReceiver<Command>,
    shared: Arc<WorkerShared>,
) {
    let mut pending_connect: Option<(ConnectSpec, std_mpsc::Sender<Result<Value, String>>)> = None;
    loop {
        let (spec, connect_reply) = if let Some(next) = pending_connect.take() {
            next
        } else {
            let Some(cmd) = rx.recv().await else {
                break;
            };
            match cmd.method.as_str() {
                "ping" => {
                    let _ = cmd.reply.send(Ok(json!({ "message": "pong" })));
                    continue;
                }
                "status/get" => {
                    let _ = cmd.reply.send(Ok(json!({ "connected": false })));
                    continue;
                }
                "runtimes/list" => {
                    let _ = cmd.reply.send(Ok(list_runtimes()));
                    continue;
                }
                "client/disconnect" => {
                    shared.connected.store(false, Ordering::SeqCst);
                    shared.upstream_disconnected.store(true, Ordering::SeqCst);
                    let _ = cmd
                        .reply
                        .send(Ok(json!({ "success": true, "status": "disconnected" })));
                    continue;
                }
                "client/connect" => match parse_connect_spec(&cmd.params) {
                    Ok(spec) => (spec, cmd.reply),
                    Err(err) => {
                        let _ = cmd.reply.send(Err(err));
                        continue;
                    }
                },
                "__shutdown__" => {
                    let _ = cmd.reply.send(Ok(json!({ "success": true })));
                    break;
                }
                other => {
                    let _ = cmd.reply.send(Err(format!(
                        "engine -32004: client not connected for {other}"
                    )));
                    continue;
                }
            }
        };

        let next = run_connected_client(spec, connect_reply, &mut rx, &shared).await;
        shared.connected.store(false, Ordering::SeqCst);
        shared.clear_pending();
        match next {
            NextAction::Idle => {}
            NextAction::Reconnect(next_spec, next_reply) => {
                pending_connect = Some((next_spec, next_reply));
            }
            NextAction::Shutdown => break,
        }
    }
}

fn parse_connect_spec(params: &Value) -> Result<ConnectSpec, String> {
    let runtime = resolve_runtime(params)?;
    let raw_workspace = params
        .get("workspaceRoot")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "client/connect requires workspaceRoot".to_string())?;
    let workspace = PathBuf::from(raw_workspace);
    if !workspace.is_absolute() {
        return Err(format!(
            "client/connect workspaceRoot must be absolute: {raw_workspace}"
        ));
    }
    let elicitation_form = params
        .pointer("/hostCapabilities/elicitation/form")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let elicitation_url = params
        .pointer("/hostCapabilities/elicitation/url")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(ConnectSpec {
        runtime,
        workspace,
        elicitation_form,
        elicitation_url,
    })
}

async fn run_connected_client(
    spec: ConnectSpec,
    connect_reply: std_mpsc::Sender<Result<Value, String>>,
    rx: &mut tokio_mpsc::UnboundedReceiver<Command>,
    shared: &Arc<WorkerShared>,
) -> NextAction {
    let elicitation_form = spec.elicitation_form;
    let elicitation_url = spec.elicitation_url;
    let workspace = spec.workspace;
    match spec.runtime {
        ResolvedRuntime::Builtin {
            recipe,
            program,
            env,
        } => {
            run_builtin_client(
                recipe,
                &program,
                env,
                workspace,
                elicitation_form,
                elicitation_url,
                connect_reply,
                rx,
                shared,
            )
            .await
        }
        ResolvedRuntime::CustomAcp {
            program,
            args,
            env,
            dialect,
        } => {
            run_custom_acp_client(
                program,
                args,
                env,
                dialect,
                workspace,
                elicitation_form,
                elicitation_url,
                connect_reply,
                rx,
                shared,
            )
            .await
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_builtin_client(
    recipe: &'static turnforge::runtime::Runtime,
    program: &Path,
    env: BTreeMap<String, String>,
    workspace: PathBuf,
    elicitation_form: bool,
    elicitation_url: bool,
    connect_reply: std_mpsc::Sender<Result<Value, String>>,
    rx: &mut tokio_mpsc::UnboundedReceiver<Command>,
    shared: &Arc<WorkerShared>,
) -> NextAction {
    let mut launch = Launch::new(recipe, program);
    launch.limits.setup = Duration::from_secs(60);
    launch.limits.turn = Duration::from_secs(600);
    launch.limits.idle = Some(Duration::from_secs(300));

    let open_settings = Arc::new(Mutex::new(PendingOpenSettings {
        elicitation_form,
        elicitation_url,
        env: env.clone(),
        ..PendingOpenSettings::default()
    }));

    let mut group = match launch.sessions(&workspace) {
        Ok(g) => g,
        Err(err) => {
            let _ = connect_reply.send(Err(format!("create session group: {err}")));
            return NextAction::Idle;
        }
    };

    match recipe.protocol {
        Protocol::Acp => {
            let settings_ref = Arc::clone(&open_settings);
            let shared_ref = Arc::clone(shared);
            group = match group.with_acp_services(move || {
                let s = settings_ref.lock().map(|g| g.clone()).unwrap_or_default();
                build_acp_session_options(&s, Arc::clone(&shared_ref))
            }) {
                Ok(g) => g,
                Err(err) => {
                    let _ = connect_reply.send(Err(format!("configure ACP services: {err}")));
                    return NextAction::Idle;
                }
            };
        }
        Protocol::Codex => {
            let settings_ref = Arc::clone(&open_settings);
            let shared_ref = Arc::clone(shared);
            group = match group.with_codex_config(move || {
                let s = settings_ref.lock().map(|g| g.clone()).unwrap_or_default();
                build_codex_config(&s, Arc::clone(&shared_ref))
            }) {
                Ok(g) => g,
                Err(err) => {
                    let _ = connect_reply.send(Err(format!("configure Codex options: {err}")));
                    return NextAction::Idle;
                }
            };
        }
        Protocol::Claude | Protocol::Pi => {
            let shared_ref = Arc::clone(shared);
            group = match group.with_native_tools(move || {
                let shared_for_review = Arc::clone(&shared_ref);
                NativeTools::default().with_claude_reviewer(move |approval| {
                    let shared = Arc::clone(&shared_for_review);
                    async move { request_claude_permission(&shared, approval).await }
                })
            }) {
                Ok(g) => g,
                Err(err) => {
                    let _ = connect_reply.send(Err(format!("configure native tools: {err}")));
                    return NextAction::Idle;
                }
            };
        }
    }

    let projector = Arc::new(Mutex::new(NativeProjector::default()));
    let shared_for_events = Arc::clone(shared);
    let projector_ref = Arc::clone(&projector);
    group.on_native_event(move |event| {
        if let Ok(mut proj) = projector_ref.lock() {
            for note in proj.project(&event) {
                shared_for_events.emit(note);
            }
        }
    });

    shared.connected.store(true, Ordering::SeqCst);
    shared.upstream_disconnected.store(false, Ordering::SeqCst);
    let _ = connect_reply.send(Ok(json!({ "status": "connected" })));

    let (done_tx, mut done_rx) = tokio_mpsc::unbounded_channel::<String>();

    loop {
        tokio::select! {
            biased;
            Some(finished_id) = done_rx.recv() => {
                if let Ok(mut turns) = shared.active_turns.lock() {
                    turns.remove(&finished_id);
                }
                // Reclaim checked-out route immediately after turn completes.
                let _ = group.active_turns();
            }
            maybe_cmd = rx.recv() => {
                let Some(cmd) = maybe_cmd else {
                    group.cancel_active();
                    let _ = group.disconnect().await;
                    return NextAction::Shutdown;
                };
                match cmd.method.as_str() {
                    "ping" => {
                        let _ = cmd.reply.send(Ok(json!({ "message": "pong" })));
                    }
                    "status/get" => {
                        let _ = cmd.reply.send(Ok(json!({ "connected": true })));
                    }
                    "runtimes/list" => {
                        let _ = cmd.reply.send(Ok(list_runtimes()));
                    }
                    "client/disconnect" => {
                        group.cancel_active();
                        let _ = group.disconnect().await;
                        shared.upstream_disconnected.store(true, Ordering::SeqCst);
                        let _ = cmd.reply.send(Ok(json!({ "success": true, "status": "disconnected" })));
                        return NextAction::Idle;
                    }
                    "client/connect" => match parse_connect_spec(&cmd.params) {
                        Ok(next_spec) => {
                            group.cancel_active();
                            let _ = group.disconnect().await;
                            return NextAction::Reconnect(next_spec, cmd.reply);
                        }
                        Err(err) => {
                            let _ = cmd.reply.send(Err(err));
                        }
                    },
                    "__shutdown__" => {
                        group.cancel_active();
                        let _ = group.disconnect().await;
                        let _ = cmd.reply.send(Ok(json!({ "success": true })));
                        return NextAction::Shutdown;
                    }
                    "session/open" => {
                        let res = handle_builtin_open(
                            &mut group,
                            recipe.protocol,
                            &workspace,
                            &open_settings,
                            &cmd.params,
                        )
                        .await;
                        if let Err(ref err) = res {
                            if is_transport_error(err) {
                                shared.upstream_disconnected.store(true, Ordering::SeqCst);
                            }
                        }
                        let _ = cmd.reply.send(res);
                    }
                    "session/capabilities" => {
                        let res = handle_builtin_capabilities(&mut group, &cmd.params);
                        let _ = cmd.reply.send(res);
                    }
                    "session/set_config" => {
                        let res = handle_builtin_set_config(
                            &mut group,
                            recipe.protocol,
                            &cmd.params,
                        )
                        .await;
                        let _ = cmd.reply.send(res);
                    }
                    "session/prompt" => {
                        handle_builtin_prompt(
                            &mut group,
                            &cmd.params,
                            cmd.reply,
                            Arc::clone(shared),
                            done_tx.clone(),
                        );
                    }
                    "session/steer" => {
                        handle_builtin_steer(&cmd.params, cmd.reply, Arc::clone(shared));
                    }
                    "session/cancel" => {
                        let _ = cmd.reply.send(shared.cancel_session(&cmd.params));
                    }
                    "session/list" => {
                        let res = handle_builtin_list(&mut group, &workspace, &cmd.params).await;
                        let _ = cmd.reply.send(res);
                    }
                    "session/close" => {
                        let res = handle_builtin_close(&mut group, &cmd.params).await;
                        let _ = cmd.reply.send(res);
                    }
                    "session/delete" => {
                        let res = handle_builtin_delete(&mut group, recipe.protocol, &cmd.params).await;
                        let _ = cmd.reply.send(res);
                    }
                    "session/quota" => {
                        let res = handle_builtin_quota(&mut group, &cmd.params).await;
                        let _ = cmd.reply.send(res);
                    }
                    "agent/request" => {
                        let res = handle_builtin_agent_request(
                            &mut group,
                            &workspace,
                            &open_settings,
                            &cmd.params,
                        )
                        .await;
                        let _ = cmd.reply.send(res);
                    }
                    other => {
                        let _ = cmd.reply.send(Err(format!(
                            "engine -32601: Method not found: {other}"
                        )));
                    }
                }
            }
        }
    }
}

async fn handle_builtin_open(
    group: &mut SessionGroup<'_>,
    protocol: Protocol,
    workspace: &Path,
    open_settings: &Arc<Mutex<PendingOpenSettings>>,
    params: &Value,
) -> Result<Value, String> {
    let permission_mode = parse_permission_mode(params.get("permissionMode"))?;
    let servers = parse_mcp_servers(params.get("mcpServers"))?;
    let had_mcp = !servers.is_empty();
    let trusted_tools = parse_trusted_mcp_tools(params.get("trustedMcpTools"));
    let (ephemeral, sandbox, approval) = parse_native_options(params.get("nativeOptions"));
    let code_mode_on = params.get("codeMode").and_then(Value::as_str) == Some("on");

    if let Ok(mut guard) = open_settings.lock() {
        guard.permission_mode = permission_mode;
        guard.trusted_tools = trusted_tools;
        guard.ephemeral = ephemeral;
        guard.sandbox = sandbox;
        guard.approval = approval;
    }

    let meta = if protocol == Protocol::Acp
        && code_mode_on
        && acp_supports_ptc(group.agent_capabilities().as_ref())
    {
        let mut map = serde_json::Map::new();
        map.insert("toolsMode".into(), json!("ptc"));
        Some(map)
    } else {
        None
    };

    let resume_id = params
        .get("resumeSessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut restore_method = "new";
    let mut session_restored = false;
    let mut restore_attempts = Vec::new();
    let session_id: SessionId;

    if let Some(target_id) = resume_id {
        let mut req = ResumeSessionRequest::new(
            SessionId::new(target_id.to_string()),
            workspace.to_path_buf(),
        )
        .mcp_servers(servers.clone());
        if let Some(m) = meta.clone() {
            req = req.meta(m);
        }
        match group.resume_session(req).await {
            Ok(_) => {
                session_id = SessionId::new(target_id.to_string());
                restore_method = "resume";
                session_restored = true;
            }
            Err(err) => {
                restore_attempts.push(json!({
                    "method": "resume",
                    "error": err.to_string(),
                }));
                let mut new_req =
                    NewSessionRequest::new(workspace.to_path_buf()).mcp_servers(servers);
                if let Some(m) = meta {
                    new_req = new_req.meta(m);
                }
                let opened = group
                    .new_session(new_req)
                    .await
                    .map_err(|e| format!("session/open failed: {e}"))?;
                session_id = opened.session_id;
            }
        }
    } else {
        let mut new_req = NewSessionRequest::new(workspace.to_path_buf()).mcp_servers(servers);
        if let Some(m) = meta {
            new_req = new_req.meta(m);
        }
        let opened = group
            .new_session(new_req)
            .await
            .map_err(|e| format!("session/open failed: {e}"))?;
        session_id = opened.session_id;
    }

    let config_options = build_builtin_config_options(group, protocol, &session_id).await;
    let snapshot = group
        .capabilities(&session_id)
        .map_err(|e| format!("capabilities failed: {e}"))?;
    let controls = group
        .controls(&session_id)
        .map_err(|e| format!("controls failed: {e}"))?;
    let caps_obj = capabilities_payload(session_id.0.as_ref(), &snapshot, controls);

    Ok(json!({
        "sessionId": session_id.0.as_ref(),
        "restoreMethod": restore_method,
        "configOptions": config_options,
        "controls": caps_obj["controls"],
        "capabilities": caps_obj["capabilities"],
        "openReport": {
            "sessionRestored": session_restored,
            "restoreAttempts": restore_attempts,
            "mcpStatus": if had_mcp { "accepted" } else { "none" },
        }
    }))
}

async fn build_builtin_config_options(
    group: &mut SessionGroup<'_>,
    protocol: Protocol,
    session_id: &SessionId,
) -> Value {
    match protocol {
        Protocol::Acp => group
            .capabilities(session_id)
            .map(|s| acp_config_options(&s.config))
            .unwrap_or_else(|_| json!([])),
        Protocol::Codex => {
            let current_effort = group.capabilities(session_id).ok().and_then(|s| s.thinking);
            let result: Result<(Vec<codex::Model>, String), ClientError> = group
                .run_codex(session_id, async |chat| {
                    let models = match chat.models().await {
                        Ok(list) => list.to_vec(),
                        Err(ClientError::MethodNotFound) => Vec::new(),
                        Err(err) => return Err(err),
                    };
                    let current_model = chat.model().to_string();
                    Ok((models, current_model))
                })
                .await;
            match result {
                Ok((models, current_model)) => {
                    codex_config_options(&models, &current_model, current_effort.as_deref())
                }
                Err(_) => json!([]),
            }
        }
        Protocol::Claude | Protocol::Pi => {
            let Ok(snapshot) = group.capabilities(session_id) else {
                return json!([]);
            };
            let mut out = Vec::new();
            if let Some(choices) = snapshot.model_choices {
                if !choices.is_empty() {
                    out.push(json!({
                        "id": "model",
                        "name": "Model",
                        "category": "model",
                        "type": "select",
                        "_dawnsightInferred": snapshot.model.is_none(),
                        "currentValue": snapshot.model.unwrap_or_else(|| choices[0].clone()),
                        "options": choices.into_iter().map(|m| json!({"value": m, "name": m})).collect::<Vec<_>>(),
                    }));
                }
            }
            Value::Array(out)
        }
    }
}

fn handle_builtin_capabilities(
    group: &mut SessionGroup<'_>,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "engine -32602: session/capabilities requires sessionId".to_string())?;
    let sid = SessionId::new(raw_id.to_string());
    let snapshot = group
        .capabilities(&sid)
        .map_err(|_| format!("engine -32004: unknown session {raw_id}"))?;
    let controls = group
        .controls(&sid)
        .map_err(|_| format!("engine -32004: unknown session {raw_id}"))?;
    Ok(capabilities_payload(raw_id, &snapshot, controls))
}

async fn handle_builtin_set_config(
    group: &mut SessionGroup<'_>,
    protocol: Protocol,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/set_config requires sessionId".to_string())?;
    let config_id = params
        .get("configId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/set_config requires configId".to_string())?;
    let value = params
        .get("value")
        .ok_or_else(|| "session/set_config requires value".to_string())?;
    let sid = SessionId::new(raw_id.to_string());

    match protocol {
        Protocol::Acp => {
            let opt_value = if let Some(b) = value.as_bool() {
                stdio::SessionConfigOptionValue::boolean(b)
            } else if let Some(s) = value.as_str() {
                stdio::SessionConfigOptionValue::value_id(s.to_string())
            } else {
                return Err("session/set_config value must be string or boolean".to_string());
            };
            group
                .set_config_option(&sid, config_id, opt_value)
                .await
                .map_err(|e| format!("session/set_config failed: {e}"))?;
        }
        Protocol::Codex => {
            let val_str = value
                .as_str()
                .ok_or_else(|| "Codex config value must be string".to_string())?;
            if config_id == "model" {
                let current_effort = group.capabilities(&sid).ok().and_then(|s| s.thinking);
                group
                    .run_codex(&sid, async move |chat| {
                        let models = chat.models().await?.to_vec();
                        let target = models
                            .iter()
                            .find(|m| m.model == val_str || m.id == val_str)
                            .ok_or(ClientError::Configuration)?;
                        let effort = current_effort
                            .as_deref()
                            .filter(|e| target.efforts.iter().any(|x| x == e))
                            .or(target.default_effort.as_deref())
                            .or_else(|| target.efforts.first().map(String::as_str))
                            .ok_or(ClientError::Configuration)?;
                        chat.select_model(&target.model, effort).await
                    })
                    .await
                    .map_err(|e| format!("Codex model switch failed: {e}"))?;
            } else {
                group
                    .set_thinking(&sid, val_str)
                    .await
                    .map_err(|e| format!("Codex effort switch failed: {e}"))?;
            }
        }
        Protocol::Claude | Protocol::Pi => {
            let val_str = value
                .as_str()
                .ok_or_else(|| "config value must be string".to_string())?;
            if config_id == "model" {
                group
                    .select_model(&sid, val_str)
                    .await
                    .map_err(|e| format!("model switch failed: {e}"))?;
            } else {
                group
                    .set_thinking(&sid, val_str)
                    .await
                    .map_err(|e| format!("thinking switch failed: {e}"))?;
            }
        }
    }

    let config_options = build_builtin_config_options(group, protocol, &sid).await;
    let snapshot = group
        .capabilities(&sid)
        .map_err(|e| format!("capabilities failed: {e}"))?;
    let controls = group
        .controls(&sid)
        .map_err(|e| format!("controls failed: {e}"))?;
    let caps_obj = capabilities_payload(raw_id, &snapshot, controls);
    Ok(json!({
        "configOptions": config_options,
        "controls": caps_obj["controls"],
        "capabilities": caps_obj["capabilities"],
    }))
}

fn handle_builtin_prompt(
    group: &mut SessionGroup<'_>,
    params: &Value,
    reply: std_mpsc::Sender<Result<Value, String>>,
    shared: Arc<WorkerShared>,
    done_tx: tokio_mpsc::UnboundedSender<String>,
) {
    let Some(raw_id) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        let _ = reply.send(Err("session/prompt requires sessionId".to_string()));
        return;
    };
    let blocks = match build_prompt_blocks(params) {
        Ok(b) => b,
        Err(err) => {
            let _ = reply.send(Err(err));
            return;
        }
    };
    let sid = SessionId::new(raw_id.to_string());
    let req = PromptRequest::new(sid, blocks);
    let (handle, future) = match group.start_turn(req) {
        Ok(pair) => pair,
        Err(err) => {
            let _ = reply.send(Err(format!("start_turn failed: {err}")));
            return;
        }
    };
    if let Ok(mut turns) = shared.active_turns.lock() {
        turns.insert(raw_id.to_string(), handle);
    }
    let session_key = raw_id.to_string();
    tokio::task::spawn_local(async move {
        let result = future.await;
        let _ = done_tx.send(session_key);
        let payload = match result {
            Ok(report) => Ok(json!({
                "result": {
                    "stopReason": stop_reason_str(report.response.stop_reason),
                }
            })),
            Err(ClientError::Cancelled) => Ok(json!({
                "result": {
                    "stopReason": "cancelled",
                }
            })),
            Err(err) => {
                if matches!(err, ClientError::Disconnected | ClientError::SessionClosed) {
                    shared.upstream_disconnected.store(true, Ordering::SeqCst);
                }
                Err(format!("session/prompt failed: {err}"))
            }
        };
        let _ = reply.send(payload);
    });
}

fn handle_builtin_steer(
    params: &Value,
    reply: std_mpsc::Sender<Result<Value, String>>,
    shared: Arc<WorkerShared>,
) {
    let Some(raw_id) = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
    else {
        let _ = reply.send(Err("session/steer requires sessionId".to_string()));
        return;
    };
    let Some(text) = params
        .get("promptText")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        let _ = reply.send(Err("session/steer requires promptText".to_string()));
        return;
    };
    let handle = shared
        .active_turns
        .lock()
        .ok()
        .and_then(|turns| turns.get(raw_id).cloned());
    let Some(handle) = handle else {
        let _ = reply.send(Err(
            "engine -32004: no steerable turn active for session".to_string()
        ));
        return;
    };
    let text = text.to_string();
    tokio::task::spawn_local(async move {
        let res = handle
            .steer(&text)
            .await
            .map(|_| json!({ "success": true }))
            .map_err(|e| format!("session/steer failed: {e}"));
        let _ = reply.send(res);
    });
}

async fn handle_builtin_list(
    group: &mut SessionGroup<'_>,
    workspace: &Path,
    params: &Value,
) -> Result<Value, String> {
    let cursor = params
        .get("cursor")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string);
    let req = ListSessionsRequest::new()
        .cwd(workspace.to_path_buf())
        .cursor(cursor);
    match group.list_sessions(req).await {
        Ok(page) => {
            let sessions: Vec<Value> = page
                .sessions
                .into_iter()
                .map(|s| {
                    json!({
                        "sessionId": s.session_id.0.as_ref(),
                        "cwd": s.cwd.to_string_lossy(),
                        "title": s.title,
                        "updatedAt": s.updated_at,
                    })
                })
                .collect();
            Ok(json!({
                "sessions": sessions,
                "nextCursor": page.next_cursor,
                "verified": true,
            }))
        }
        Err(ClientError::MethodNotFound) => Ok(json!({
            "sessions": [],
            "verified": false,
        })),
        Err(err) => Err(format!("session/list failed: {err}")),
    }
}

async fn handle_builtin_close(
    group: &mut SessionGroup<'_>,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/close requires sessionId".to_string())?;
    let sid = SessionId::new(raw_id.to_string());
    match group
        .close_session(CloseSessionRequest::new(sid.clone()))
        .await
    {
        Ok(_) => Ok(json!({ "success": true })),
        Err(ClientError::MethodNotFound) => {
            let _ = group.release(&sid).await;
            Ok(json!({ "success": true }))
        }
        Err(err) => Err(format!("session/close failed: {err}")),
    }
}

async fn handle_builtin_delete(
    group: &mut SessionGroup<'_>,
    protocol: Protocol,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/delete requires sessionId".to_string())?;
    let sid = SessionId::new(raw_id.to_string());
    let delete_res = match protocol {
        Protocol::Acp => group.run_acp(&sid, async |c| c.delete().await).await,
        Protocol::Codex => group.run_codex(&sid, async |c| c.delete().await).await,
        Protocol::Claude | Protocol::Pi => Err(ClientError::MethodNotFound),
    };
    let _ = group.release(&sid).await;
    match delete_res {
        Ok(()) | Err(ClientError::MethodNotFound) | Err(ClientError::ResourceNotFound) => {
            Ok(json!({ "success": true }))
        }
        Err(err) => Err(format!("session/delete failed: {err}")),
    }
}

async fn handle_builtin_quota(
    group: &mut SessionGroup<'_>,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/quota requires sessionId".to_string())?;
    let sid = SessionId::new(raw_id.to_string());
    match group.quota_status(&sid, QuotaStatusRequest::new()).await {
        Ok(resp) => Ok(quota_payload(&resp)),
        Err(ClientError::MethodNotFound) => Ok(json!({ "quota": null })),
        Err(err) => Err(format!("session/quota failed: {err}")),
    }
}

async fn handle_builtin_agent_request(
    group: &mut SessionGroup<'_>,
    workspace: &Path,
    open_settings: &Arc<Mutex<PendingOpenSettings>>,
    params: &Value,
) -> Result<Value, String> {
    let method = params
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if method != "session/load" {
        return Err(format!("engine -32601: unsupported agent/request {method}"));
    }
    let inner = params.get("params").unwrap_or(&Value::Null);
    let raw_id = inner
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/load requires sessionId".to_string())?;
    let servers = parse_mcp_servers(inner.get("mcpServers"))?;
    if let Ok(mut guard) = open_settings.lock() {
        guard.permission_mode = stdio::PermissionMode::Manual;
    }
    let req = LoadSessionRequest::new(SessionId::new(raw_id.to_string()), workspace.to_path_buf())
        .mcp_servers(servers);
    group
        .load_session(req)
        .await
        .map(|_| json!({}))
        .map_err(|e| format!("session/load failed: {e}"))
}

// ---- Custom ACP (`stdio::SessionGroup`) client -------------------------

#[allow(clippy::too_many_arguments)]
async fn run_custom_acp_client(
    program: PathBuf,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    dialect: turnforge::runtime::Dialect,
    workspace: PathBuf,
    elicitation_form: bool,
    elicitation_url: bool,
    connect_reply: std_mpsc::Sender<Result<Value, String>>,
    rx: &mut tokio_mpsc::UnboundedReceiver<Command>,
    shared: &Arc<WorkerShared>,
) -> NextAction {
    let mut group: Option<stdio::SessionGroup> = None;
    shared.connected.store(true, Ordering::SeqCst);
    shared.upstream_disconnected.store(false, Ordering::SeqCst);
    let _ = connect_reply.send(Ok(json!({ "status": "connected" })));

    while let Some(cmd) = rx.recv().await {
        match cmd.method.as_str() {
            "ping" => {
                let _ = cmd.reply.send(Ok(json!({ "message": "pong" })));
            }
            "status/get" => {
                let _ = cmd.reply.send(Ok(json!({ "connected": true })));
            }
            "runtimes/list" => {
                let _ = cmd.reply.send(Ok(list_runtimes()));
            }
            "client/disconnect" => {
                if let Some(g) = group.take() {
                    let _ = g.disconnect().await;
                }
                shared.upstream_disconnected.store(true, Ordering::SeqCst);
                let _ = cmd
                    .reply
                    .send(Ok(json!({ "success": true, "status": "disconnected" })));
                return NextAction::Idle;
            }
            "client/connect" => match parse_connect_spec(&cmd.params) {
                Ok(next_spec) => {
                    if let Some(g) = group.take() {
                        let _ = g.disconnect().await;
                    }
                    return NextAction::Reconnect(next_spec, cmd.reply);
                }
                Err(err) => {
                    let _ = cmd.reply.send(Err(err));
                }
            },
            "__shutdown__" => {
                if let Some(g) = group.take() {
                    let _ = g.disconnect().await;
                }
                let _ = cmd.reply.send(Ok(json!({ "success": true })));
                return NextAction::Shutdown;
            }
            "session/open" => {
                let res = handle_custom_open(
                    &mut group,
                    &program,
                    &args,
                    &env,
                    dialect,
                    &workspace,
                    elicitation_form,
                    elicitation_url,
                    &cmd.params,
                    Arc::clone(shared),
                )
                .await;
                if let Err(ref err) = res {
                    if is_transport_error(err) {
                        shared.upstream_disconnected.store(true, Ordering::SeqCst);
                    }
                }
                let _ = cmd.reply.send(res);
            }
            "session/capabilities" => {
                let res = handle_custom_capabilities(group.as_ref(), &cmd.params);
                let _ = cmd.reply.send(res);
            }
            "session/set_config" => {
                let res = handle_custom_set_config(group.as_mut(), &cmd.params).await;
                let _ = cmd.reply.send(res);
            }
            "session/prompt" => {
                let res =
                    handle_custom_prompt(group.as_mut(), &cmd.params, Arc::clone(shared)).await;
                let _ = cmd.reply.send(res);
            }
            "session/steer" => {
                let _ = cmd.reply.send(Err(
                    "engine -32004: no steerable turn active for session".to_string()
                ));
            }
            "session/cancel" => {
                let _ = cmd.reply.send(shared.cancel_session(&cmd.params));
            }
            "session/list" => {
                let agent = stdio::AcpAgentConfig::new(&program).args(&args).envs(&env);
                let cursor = cmd
                    .params
                    .get("cursor")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty());
                let res = match stdio::list_sessions(
                    agent,
                    &workspace,
                    false,
                    cursor,
                    stdio::Limits::default(),
                )
                .await
                {
                    Ok(page) => Ok(json!({
                        "sessions": page.sessions.into_iter().map(|s| json!({
                            "sessionId": s.id,
                            "cwd": workspace.to_string_lossy(),
                            "title": s.title,
                        })).collect::<Vec<_>>(),
                        "nextCursor": page.next_cursor,
                        "verified": true,
                    })),
                    Err(ClientError::MethodNotFound) => Ok(json!({
                        "sessions": [],
                        "verified": false,
                    })),
                    Err(err) => Err(format!("session/list failed: {err}")),
                };
                let _ = cmd.reply.send(res);
            }
            "session/close" => {
                let raw_id = cmd
                    .params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(g) = group.as_mut() {
                    let _ = g.run(raw_id, async |c| c.close().await).await;
                    let _ = g.release(raw_id);
                }
                let _ = cmd.reply.send(Ok(json!({ "success": true })));
            }
            "session/delete" => {
                let raw_id = cmd
                    .params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                if let Some(g) = group.as_mut() {
                    let _ = g.run(raw_id, async |c| c.delete().await).await;
                    let _ = g.release(raw_id);
                }
                let _ = cmd.reply.send(Ok(json!({ "success": true })));
            }
            "session/quota" => {
                let raw_id = cmd
                    .params
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let res = if let Some(g) = group.as_mut() {
                    match g
                        .run(raw_id, async |c| {
                            c.quota_status(QuotaStatusRequest::new()).await
                        })
                        .await
                    {
                        Ok(resp) => Ok(quota_payload(&resp)),
                        Err(ClientError::MethodNotFound) => Ok(json!({ "quota": null })),
                        Err(err) => Err(format!("session/quota failed: {err}")),
                    }
                } else {
                    Ok(json!({ "quota": null }))
                };
                let _ = cmd.reply.send(res);
            }
            other => {
                let _ = cmd
                    .reply
                    .send(Err(format!("engine -32601: Method not found: {other}")));
            }
        }
    }
    if let Some(g) = group.take() {
        let _ = g.disconnect().await;
    }
    NextAction::Shutdown
}

#[allow(clippy::too_many_arguments)]
async fn handle_custom_open(
    group: &mut Option<stdio::SessionGroup>,
    program: &Path,
    args: &[String],
    env: &BTreeMap<String, String>,
    dialect: turnforge::runtime::Dialect,
    workspace: &Path,
    elicitation_form: bool,
    elicitation_url: bool,
    params: &Value,
    shared: Arc<WorkerShared>,
) -> Result<Value, String> {
    let permission_mode = parse_permission_mode(params.get("permissionMode"))?;
    let servers = parse_mcp_servers(params.get("mcpServers"))?;
    let had_mcp = !servers.is_empty();
    let trusted_tools = parse_trusted_mcp_tools(params.get("trustedMcpTools"));
    let settings = PendingOpenSettings {
        permission_mode,
        trusted_tools,
        elicitation_form,
        elicitation_url,
        env: env.clone(),
        ..PendingOpenSettings::default()
    };
    let resume_id = params
        .get("resumeSessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let make_opts = |servers: Vec<turnforge::native::mcp::McpServer>| {
        let (mut opts, services) = build_acp_session_options(&settings, Arc::clone(&shared));
        opts.mcp_servers = servers;
        (opts, services.dialect(dialect))
    };

    let mut restore_method = "new";
    let mut session_restored = false;
    let mut restore_attempts = Vec::new();
    let session_id: String;

    if let Some(target_id) = resume_id {
        let attempt = if let Some(g) = group.as_mut() {
            let (opts, services) = make_opts(servers.clone());
            g.open_with_services(OpenMode::RestoreOnly(target_id), opts, services)
                .await
                .map(|opened| opened.id)
        } else {
            let agent = stdio::AcpAgentConfig::new(program).args(args).envs(env);
            let (opts, services) = make_opts(servers.clone());
            match stdio::Connection::open_with_services(
                agent,
                workspace,
                OpenMode::RestoreOnly(target_id),
                opts,
                None,
                services,
            )
            .await
            {
                Ok(conn) => {
                    let id = conn.opened().id.clone();
                    *group = Some(conn.into_sessions());
                    Ok(id)
                }
                Err(err) => Err(err),
            }
        };
        match attempt {
            Ok(id) => {
                session_id = id;
                restore_method = "resume";
                session_restored = true;
            }
            Err(err) => {
                restore_attempts.push(json!({
                    "method": "resume",
                    "error": err.to_string(),
                }));
                let (opts, services) = make_opts(servers);
                session_id = if let Some(g) = group.as_mut() {
                    g.open_with_services(OpenMode::New, opts, services)
                        .await
                        .map_err(|e| format!("session/open failed: {e}"))?
                        .id
                } else {
                    let agent = stdio::AcpAgentConfig::new(program).args(args).envs(env);
                    let conn = stdio::Connection::open_with_services(
                        agent,
                        workspace,
                        OpenMode::New,
                        opts,
                        None,
                        services,
                    )
                    .await
                    .map_err(|e| format!("session/open failed: {e}"))?;
                    let id = conn.opened().id.clone();
                    *group = Some(conn.into_sessions());
                    id
                };
            }
        }
    } else {
        let (opts, services) = make_opts(servers);
        session_id = if let Some(g) = group.as_mut() {
            g.open_with_services(OpenMode::New, opts, services)
                .await
                .map_err(|e| format!("session/open failed: {e}"))?
                .id
        } else {
            let agent = stdio::AcpAgentConfig::new(program).args(args).envs(env);
            let conn = stdio::Connection::open_with_services(
                agent,
                workspace,
                OpenMode::New,
                opts,
                None,
                services,
            )
            .await
            .map_err(|e| format!("session/open failed: {e}"))?;
            let id = conn.opened().id.clone();
            *group = Some(conn.into_sessions());
            id
        };
    }

    let g = group
        .as_ref()
        .ok_or_else(|| "session group missing after open".to_string())?;
    let chat = g
        .conversation(&session_id)
        .map_err(|e| format!("conversation lookup failed: {e}"))?;
    let config_options = acp_config_options(chat.config_options());
    let caps_obj = stdio_capabilities_payload(&session_id, chat);

    Ok(json!({
        "sessionId": session_id,
        "restoreMethod": restore_method,
        "configOptions": config_options,
        "controls": caps_obj["controls"],
        "capabilities": caps_obj["capabilities"],
        "openReport": {
            "sessionRestored": session_restored,
            "restoreAttempts": restore_attempts,
            "mcpStatus": if had_mcp { "accepted" } else { "none" },
        }
    }))
}

fn handle_custom_capabilities(
    group: Option<&stdio::SessionGroup>,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "engine -32602: session/capabilities requires sessionId".to_string())?;
    let chat = group
        .ok_or_else(|| format!("engine -32004: unknown session {raw_id}"))?
        .conversation(raw_id)
        .map_err(|_| format!("engine -32004: unknown session {raw_id}"))?;
    Ok(stdio_capabilities_payload(raw_id, chat))
}

async fn handle_custom_set_config(
    group: Option<&mut stdio::SessionGroup>,
    params: &Value,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/set_config requires sessionId".to_string())?;
    let config_id = params
        .get("configId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/set_config requires configId".to_string())?;
    let value = params
        .get("value")
        .ok_or_else(|| "session/set_config requires value".to_string())?;
    let opt_value = if let Some(b) = value.as_bool() {
        stdio::SessionConfigOptionValue::boolean(b)
    } else if let Some(s) = value.as_str() {
        stdio::SessionConfigOptionValue::value_id(s.to_string())
    } else {
        return Err("session/set_config value must be string or boolean".to_string());
    };
    let g = group.ok_or_else(|| format!("engine -32004: unknown session {raw_id}"))?;
    let key = config_id.to_string();
    g.run(raw_id, async move |chat| {
        chat.set_config_option(&key, opt_value).await
    })
    .await
    .map_err(|e| format!("session/set_config failed: {e}"))?;
    let chat = g
        .conversation(raw_id)
        .map_err(|e| format!("conversation lookup failed: {e}"))?;
    let config_options = acp_config_options(chat.config_options());
    let caps_obj = stdio_capabilities_payload(raw_id, chat);
    Ok(json!({
        "configOptions": config_options,
        "controls": caps_obj["controls"],
        "capabilities": caps_obj["capabilities"],
    }))
}

async fn handle_custom_prompt(
    group: Option<&mut stdio::SessionGroup>,
    params: &Value,
    shared: Arc<WorkerShared>,
) -> Result<Value, String> {
    let raw_id = params
        .get("sessionId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "session/prompt requires sessionId".to_string())?;
    let blocks = build_prompt_blocks(params)?;
    let g = group.ok_or_else(|| format!("engine -32004: unknown session {raw_id}"))?;
    let notify = Arc::new(Notify::new());
    if let Ok(mut cancels) = shared.custom_cancels.lock() {
        cancels.insert(raw_id.to_string(), Arc::clone(&notify));
    }
    let session_key = raw_id.to_string();
    let shared_emit = Arc::clone(&shared);
    let result = g
        .run(raw_id, async move |chat| {
            let sid = session_key.clone();
            chat.prompt_blocks_until(blocks, notify.notified(), move |text| {
                shared_emit.emit(tagged_update(
                    &sid,
                    json!({
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": text },
                    }),
                ));
            })
            .await
        })
        .await;
    if let Ok(mut cancels) = shared.custom_cancels.lock() {
        cancels.remove(raw_id);
    }
    match result {
        Ok(reason) => Ok(json!({
            "result": {
                "stopReason": stop_reason_str(reason),
            }
        })),
        Err(ClientError::Cancelled) => Ok(json!({
            "result": {
                "stopReason": "cancelled",
            }
        })),
        Err(err) => {
            if matches!(err, ClientError::Disconnected | ClientError::SessionClosed) {
                shared.upstream_disconnected.store(true, Ordering::SeqCst);
            }
            Err(format!("session/prompt failed: {err}"))
        }
    }
}

// ---- Builders for ACP / Codex host callbacks ---------------------------

fn build_acp_session_options(
    settings: &PendingOpenSettings,
    shared: Arc<WorkerShared>,
) -> (stdio::SessionOptions, stdio::ClientServices) {
    let mut permissions = stdio::Permissions::new(settings.permission_mode);
    for (server, tool) in &settings.trusted_tools {
        permissions = permissions.trust_tool(server.clone(), tool.clone());
    }
    let shared_perm = Arc::clone(&shared);
    permissions = permissions.with_reviewer(move |review| {
        let shared = Arc::clone(&shared_perm);
        async move { request_acp_permission(&shared, review).await }
    });

    let forms = if settings.elicitation_form || settings.elicitation_url {
        let mut handler = if settings.elicitation_form {
            let shared_form = Arc::clone(&shared);
            stdio::FormHandler::new(move |req| {
                let shared = Arc::clone(&shared_form);
                async move { request_acp_form(&shared, req).await }
            })
        } else {
            stdio::FormHandler::default()
        };
        if settings.elicitation_url {
            let shared_url = Arc::clone(&shared);
            handler = handler.with_url(move |req| {
                let shared = Arc::clone(&shared_url);
                async move { request_url_elicitation(&shared, req).await }
            });
        }
        Some(handler)
    } else {
        None
    };

    let limits = stdio::Limits {
        setup: Duration::from_secs(60),
        turn: Duration::from_secs(600),
        idle: Some(Duration::from_secs(300)),
        ..stdio::Limits::default()
    };

    let options = stdio::SessionOptions {
        limits,
        mcp_servers: Vec::new(),
        permissions,
        forms,
    };

    let services = stdio::ClientServices::default();
    (options, services)
}

fn build_codex_config(settings: &PendingOpenSettings, shared: Arc<WorkerShared>) -> codex::Config {
    let mut config = codex::Config::default();
    config.environment = settings.env.clone();
    config.sandbox = settings.sandbox;
    config.approval = settings.approval;
    config.ephemeral = settings.ephemeral;
    config.limits.setup = Duration::from_secs(60);
    config.limits.turn = Duration::from_secs(600);
    config.limits.idle = Some(Duration::from_secs(300));
    for (server, tool) in &settings.trusted_tools {
        config = config.trust_tool(server.clone(), tool.clone());
    }
    let shared_rev = Arc::clone(&shared);
    config = config.with_reviewer(move |approval| {
        let shared = Arc::clone(&shared_rev);
        async move { request_codex_permission(&shared, approval).await }
    });
    if settings.elicitation_form {
        let shared_form = Arc::clone(&shared);
        config = config.with_mcp_form(move |form| {
            let shared = Arc::clone(&shared_form);
            async move { request_codex_form(&shared, form).await }
        });
    }
    if settings.elicitation_url {
        let shared_url = Arc::clone(&shared);
        config = config.with_mcp_url(move |req| {
            let shared = Arc::clone(&shared_url);
            async move { request_url_elicitation(&shared, req).await }
        });
    }
    config
}

async fn request_acp_permission(
    shared: &Arc<WorkerShared>,
    review: stdio::Review,
) -> Option<String> {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("perm_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.insert(request_id.clone(), tx);
    }
    let tool_call = &review.request.tool_call;
    let options: Vec<Value> = review
        .request
        .options
        .iter()
        .map(|opt| {
            json!({
                "optionId": opt.option_id.to_string(),
                "name": opt.name,
                "kind": serde_json::to_value(opt.kind).unwrap_or(Value::Null),
            })
        })
        .collect();
    let mut payload = json!({
        "requestId": request_id,
        "sessionId": review.request.session_id.to_string(),
        "toolCall": {
            "id": tool_call.tool_call_id.to_string(),
            "title": tool_call.fields.title,
            "kind": tool_call.fields.kind.and_then(|k| serde_json::to_value(k).ok()),
        },
        "params": {
            "options": options,
        },
    });
    if let Some(non_auto) = review.params.get("nonAutoApprovable") {
        payload["nonAutoApprovable"] = non_auto.clone();
    }
    if let Some(warn) = review.params.get("securityWarning") {
        payload["securityWarning"] = warn.clone();
    }
    shared.emit(json!({
        "notification": "permission/request",
        "params": payload,
    }));
    let decision = rx.await.ok().flatten();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.remove(&request_id);
    }
    decision
}

async fn request_codex_permission(shared: &Arc<WorkerShared>, approval: codex::Approval) -> bool {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("perm_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.insert(request_id.clone(), tx);
    }
    let session_id = approval
        .params
        .get("threadId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let item_id = approval
        .params
        .get("itemId")
        .and_then(Value::as_str)
        .unwrap_or(&request_id);
    shared.emit(json!({
        "notification": "permission/request",
        "params": {
            "requestId": request_id,
            "sessionId": session_id,
            "toolCall": {
                "id": item_id,
                "title": approval.method,
            },
            "params": {
                "options": [
                    { "optionId": "allow_once", "name": "允许一次", "kind": "allow_once" },
                    { "optionId": "reject_once", "name": "拒绝", "kind": "reject_once" },
                ],
            },
        },
    }));
    let selected = rx.await.ok().flatten();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.remove(&request_id);
    }
    selected.as_deref() == Some("allow_once")
}

async fn request_claude_permission(
    shared: &Arc<WorkerShared>,
    approval: turnforge::runtime::ClaudeApproval,
) -> bool {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("perm_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.insert(request_id.clone(), tx);
    }
    shared.emit(json!({
        "notification": "permission/request",
        "params": {
            "requestId": request_id,
            "sessionId": approval.session_id,
            "toolCall": {
                "id": approval.request_id,
                "title": approval.tool,
            },
            "params": {
                "options": [
                    { "optionId": "allow_once", "name": "允许一次", "kind": "allow_once" },
                    { "optionId": "reject_once", "name": "拒绝", "kind": "reject_once" },
                ],
            },
        },
    }));
    let selected = rx.await.ok().flatten();
    if let Ok(mut pending) = shared.pending_permissions.lock() {
        pending.remove(&request_id);
    }
    selected.as_deref() == Some("allow_once")
}

async fn request_acp_form(
    shared: &Arc<WorkerShared>,
    req: stdio::CreateElicitationRequest,
) -> stdio::FormAnswer {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("elicit_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.insert(request_id.clone(), tx);
    }
    let schema = match &req.mode {
        ElicitationMode::Form(form) => serde_json::to_value(&form.requested_schema).ok(),
        _ => None,
    };
    shared.emit(json!({
        "notification": "elicitation/request",
        "params": {
            "requestId": request_id,
            "mode": "form",
            "message": req.message,
            "params": {
                "requestedSchema": schema,
            },
        },
    }));
    let response = tokio::time::timeout(Duration::from_secs(90), rx)
        .await
        .ok()
        .and_then(Result::ok);
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.remove(&request_id);
    }
    parse_form_answer(response)
}

async fn request_codex_form(shared: &Arc<WorkerShared>, form: codex::McpForm) -> codex::FormAnswer {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("elicit_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.insert(request_id.clone(), tx);
    }
    let schema = serde_json::to_value(&form.requested_schema).ok();
    shared.emit(json!({
        "notification": "elicitation/request",
        "params": {
            "requestId": request_id,
            "mode": "form",
            "message": form.message,
            "params": {
                "requestedSchema": schema,
            },
        },
    }));
    let response = tokio::time::timeout(Duration::from_secs(90), rx)
        .await
        .ok()
        .and_then(Result::ok);
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.remove(&request_id);
    }
    parse_form_answer(response)
}

async fn request_url_elicitation(shared: &Arc<WorkerShared>, req: UrlRequest) -> UrlDecision {
    let seq = NEXT_INTERACTION_ID.fetch_add(1, Ordering::Relaxed);
    let request_id = format!("elicit_{seq}");
    let (tx, rx) = oneshot::channel();
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.insert(request_id.clone(), tx);
    }
    shared.emit(json!({
        "notification": "elicitation/request",
        "params": {
            "requestId": request_id,
            "mode": "url",
            "message": req.message,
            "params": {
                "url": req.url.as_str(),
            },
        },
    }));
    let response = tokio::time::timeout(Duration::from_secs(90), rx)
        .await
        .ok()
        .and_then(Result::ok);
    if let Ok(mut pending) = shared.pending_elicitations.lock() {
        pending.remove(&request_id);
    }
    match response
        .as_ref()
        .and_then(|v| v.get("action"))
        .and_then(Value::as_str)
    {
        Some("accept") => UrlDecision::Accept,
        Some("decline") => UrlDecision::Decline,
        _ => UrlDecision::Cancel,
    }
}

fn parse_form_answer(response: Option<Value>) -> stdio::FormAnswer {
    let Some(val) = response else {
        return stdio::FormAnswer::Cancel;
    };
    match val.get("action").and_then(Value::as_str) {
        Some("decline") => stdio::FormAnswer::Decline,
        Some("accept") => {
            let mut fields = BTreeMap::new();
            if let Some(obj) = val.get("content").and_then(Value::as_object) {
                for (k, v) in obj {
                    if let Some(s) = v.as_str() {
                        fields.insert(k.clone(), stdio::Field::String(s.to_string()));
                    } else if let Some(b) = v.as_bool() {
                        fields.insert(k.clone(), stdio::Field::Boolean(b));
                    } else if let Some(i) = v.as_i64() {
                        fields.insert(k.clone(), stdio::Field::Integer(i));
                    } else if let Some(f) = v.as_f64() {
                        fields.insert(k.clone(), stdio::Field::Number(f));
                    } else if let Some(arr) = v.as_array() {
                        let list: Vec<String> = arr
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                        fields.insert(k.clone(), stdio::Field::StringArray(list));
                    }
                }
            }
            stdio::FormAnswer::Submit(fields)
        }
        _ => stdio::FormAnswer::Cancel,
    }
}

fn parse_permission_mode(value: Option<&Value>) -> Result<stdio::PermissionMode, String> {
    match value.and_then(Value::as_str) {
        None | Some("manual") => Ok(stdio::PermissionMode::Manual),
        Some("auto") => Ok(stdio::PermissionMode::Auto),
        Some("session") => Ok(stdio::PermissionMode::Session),
        Some(other) => Err(format!("Invalid permissionMode: {other}")),
    }
}

fn parse_trusted_mcp_tools(value: Option<&Value>) -> Vec<(String, String)> {
    let Some(arr) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| {
            if let (Some(s), Some(t)) = (
                item.get("server").and_then(Value::as_str),
                item.get("tool").and_then(Value::as_str),
            ) {
                return Some((s.to_string(), t.to_string()));
            }
            item.as_str()
                .and_then(|pair| pair.split_once('/'))
                .map(|(s, t)| (s.to_string(), t.to_string()))
        })
        .collect()
}

fn parse_native_options(value: Option<&Value>) -> (bool, codex::Sandbox, codex::ApprovalPolicy) {
    let Some(obj) = value.and_then(Value::as_object) else {
        return (
            false,
            codex::Sandbox::ReadOnly,
            codex::ApprovalPolicy::OnRequest,
        );
    };
    let ephemeral = obj
        .get("ephemeral")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let sandbox = match obj.get("sandbox").and_then(Value::as_str) {
        Some("workspace-write") => codex::Sandbox::WorkspaceWrite,
        _ => codex::Sandbox::ReadOnly,
    };
    let approval = match obj.get("approvalPolicy").and_then(Value::as_str) {
        Some("never") => codex::ApprovalPolicy::Never,
        _ => codex::ApprovalPolicy::OnRequest,
    };
    (ephemeral, sandbox, approval)
}

fn acp_supports_ptc(caps: Option<&turnforge::runtime::AgentCapabilities>) -> bool {
    let Some(meta) = caps.and_then(|c| c.meta.as_ref()) else {
        return false;
    };
    meta.get("toolsMode")
        .and_then(|tm| tm.get("values"))
        .and_then(Value::as_array)
        .is_some_and(|vals| vals.iter().any(|v| v.as_str() == Some("ptc")))
}

fn is_transport_error(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("disconnected") || lower.contains("session closed")
}
