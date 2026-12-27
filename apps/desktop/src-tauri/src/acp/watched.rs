//! One private ACP connection per watched-dialogue question. Never install
//! a chapter auto-approver or publish raw updates to the chat transcript.
mod idle;
mod timing;
use super::{
    config,
    isolated::IsolatedSession,
    turn::{Reply, Spend},
    AcpClientSettings, AcpError, AcpService, AgentProfilesHint, SidecarEngine,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use dawnsight_core::tool_contract::{
    TOOL_SEARCH_WATCHED, TOOL_WATCHED_CONTEXT, TOOL_WATCHED_FRAME,
};
use dawnsight_mcp::{
    replay::{FrameInbox, FrameRequest, WatchedCatalog, MAX_WATCHED_RESPONSE_BYTES},
    McpToolProfile, CONTEXT_FILE_ENV, MCP_SUBCOMMAND, TOOL_PROFILE_ENV,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

const SERVER: &str = "dawnsight-watched";

pub(crate) type FrameReader<'a> =
    dyn FnMut(&FrameRequest, &dyn Fn() -> bool) -> Option<Vec<u8>> + 'a;

fn private_server(
    catalog: WatchedCatalog,
    visual: bool,
) -> std::io::Result<(tempfile::TempDir, Value)> {
    // The ACP working directory must not contain a browsable transcript.
    let mut builder = tempfile::Builder::new();
    builder.prefix("dawnsight-evidence-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir()?;
    let path = catalog.write(dir.path())?;
    #[cfg(not(test))]
    let executable = std::env::current_exe()?;
    // A libtest binary cannot dispatch --dawnsight-mcp.
    #[cfg(test)]
    let executable = evaluation::desktop_binary()?;
    let profile = if visual {
        McpToolProfile::WatchedVisual
    } else {
        McpToolProfile::Watched
    };
    let mut env = vec![
        json!({"name":CONTEXT_FILE_ENV,"value":path.to_str().ok_or_else(||std::io::Error::other("invalid catalog path"))?}),
        json!({"name":TOOL_PROFILE_ENV,"value":profile.env_value()}),
    ];
    dawnsight_mcp::append_loader_library_path(&mut env);
    let server = json!({"name":SERVER,
        "command":executable.to_str().ok_or_else(||std::io::Error::other("invalid executable path"))?,
        "args":[MCP_SUBCOMMAND],
        "env":env
    });
    Ok((dir, server))
}

// Notifications are not permission requests. Accept only calls that can be
// attributed to this turn's server, including interleaved progress updates.
#[derive(Default)]
struct Calls {
    active: HashMap<String, String>,
    frames: bool,
}
impl Calls {
    fn observe(&mut self, u: &Value) -> Result<(), AcpError> {
        let denied = || AcpError::bad_request("无法核验本次已看台词查询");
        let id = u["toolCallId"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or_else(denied)?;
        let raw = &u["rawInput"];
        if u["sessionUpdate"] == "tool_call" {
            let tool = raw["tool"]
                .as_str()
                .filter(|s| {
                    matches!(*s, TOOL_SEARCH_WATCHED | TOOL_WATCHED_CONTEXT)
                        || (self.frames && *s == TOOL_WATCHED_FRAME)
                })
                .ok_or_else(denied)?;
            if raw["type"] != "mcpToolCall"
                || raw["server"] != SERVER
                || self.active.contains_key(id)
            {
                return Err(denied());
            }
            self.active.insert(id.into(), tool.into());
        } else {
            let name = self.active.get(id).ok_or_else(denied)?;
            if !raw.is_null()
                && (raw["type"] != "mcpToolCall"
                    || raw["server"] != SERVER
                    || raw["tool"] != name.as_str())
            {
                return Err(denied());
            }
        }
        if matches!(u["status"].as_str(), Some("completed" | "failed")) {
            self.active.remove(id);
        }
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct Turns {
    current: Mutex<Option<Arc<Turn>>>,
    closed: AtomicBool,
    idle: Arc<idle::Idle>,
}

struct Turn {
    id: String,
    cancelled: AtomicBool,
    spend: Mutex<Spend>,
    engine: SidecarEngine,
    workspace: Mutex<Option<tempfile::TempDir>>,
    profile: Option<super::AgentProfileInput>,
    clean: AtomicBool,
    timing: timing::Timing,
    started: Instant,
    prepared: std::sync::atomic::AtomicU64,
    answered: std::sync::atomic::AtomicU64,
    verified: AtomicBool,
    #[cfg(test)]
    reads: Mutex<Vec<String>>,
}

pub(crate) struct Lease(Arc<Turns>, Arc<Turn>);

impl Turns {
    pub fn begin(self: &Arc<Self>, id: String) -> Result<Lease, AcpError> {
        self.acquire(id, None)
    }

    pub(crate) fn begin_question(
        self: &Arc<Self>,
        id: String,
        profiles: &AgentProfilesHint,
    ) -> Result<Lease, AcpError> {
        let profile = AcpService::resolve_profile(profiles, Some(&profiles.active_profile_id))?;
        self.acquire(id, Some(profile))
    }

    fn acquire(
        self: &Arc<Self>,
        id: String,
        profile: Option<&super::AgentProfileInput>,
    ) -> Result<Lease, AcpError> {
        let mut current = self.current.lock().map_err(|_| AcpError::internal(None))?;
        if self.closed.load(Ordering::SeqCst) {
            return Err(AcpError::cancelled());
        }
        if current.is_some() {
            return Err(AcpError::busy());
        }
        let started = Instant::now();
        let (engine, workspace) = profile
            .and_then(|p| self.idle.checkout(p))
            .map_or_else(|| (SidecarEngine::new(), None), |c| (c.engine, c.workspace));
        let turn = Arc::new(Turn {
            id,
            cancelled: AtomicBool::new(false),
            spend: Mutex::default(),
            engine,
            workspace: Mutex::new(workspace),
            profile: profile.cloned(),
            clean: AtomicBool::default(),
            timing: timing::Timing::default(),
            started,
            prepared: Default::default(),
            answered: Default::default(),
            verified: AtomicBool::default(),
            #[cfg(test)]
            reads: Mutex::default(),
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
        self.idle.close();
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let turn = &self.1;
        let verified = turn.verified.load(Ordering::SeqCst);
        let before_release = timing::micros(turn.started);
        let workspace = turn.workspace.lock().ok().and_then(|mut slot| slot.take());
        let mut unparked_workspace = None;
        let mut parked = false;
        if let Ok(mut slot) = self.0.current.lock() {
            let live = if workspace.is_some() {
                turn.engine.agent_is_available()
            } else {
                turn.engine.is_alive()
            };
            if let Some(profile) = &turn.profile {
                if verified
                    && turn.clean.load(Ordering::SeqCst)
                    && !turn.cancelled.load(Ordering::SeqCst)
                    && !self.0.closed.load(Ordering::SeqCst)
                    && live
                {
                    self.0.idle.park(&turn.engine, profile, workspace);
                    parked = true;
                } else {
                    unparked_workspace = workspace;
                }
            } else {
                unparked_workspace = workspace;
            }
            slot.take();
        } else {
            unparked_workspace = workspace;
        }
        if !parked {
            idle::shutdown_engine(&turn.engine, unparked_workspace);
        }
        if turn.profile.is_some() {
            let total = timing::micros(turn.started);
            let end = turn.answered.load(Ordering::Relaxed);
            tracing::info!(
                target: "dawnsight::watched",
                total_us = total,
                prepare_us = turn.prepared.load(Ordering::Relaxed),
                verify_us = if end == 0 { 0 } else { before_release.saturating_sub(end) },
                release_us = total.saturating_sub(before_release),
                story_us = turn.timing.story.load(Ordering::Relaxed),
                offer_us = turn.timing.offer.load(Ordering::Relaxed),
                acp = %turn.timing.report(),
                verified,
                cancelled = turn.cancelled.load(Ordering::SeqCst),
                "watched question"
            );
        }
    }
}

struct PrivatePrompt {
    text: String,
    images: Vec<super::PromptImage>,
    sound: Option<Vec<u8>>,
}

fn attach_sound(params: &mut Value, opened: &Value, wav: &[u8]) -> Result<(), AcpError> {
    if !super::audio::supported(opened) {
        return Err(AcpError::bad_request(
            "当前助手未确认支持原声，请更换助手或取消原声选项",
        ));
    }
    if !(45..=128044).contains(&wav.len()) || !wav.starts_with(b"RIFF") || &wav[8..12] != b"WAVE" {
        return Err(AcpError::bad_request("未取得有效的原声片段"));
    }
    params["blocks"] = json!([{"type":"audio","mimeType":"audio/wav","data":STANDARD.encode(wav)}]);
    Ok(())
}

impl Lease {
    pub fn spend(&self) -> Option<Spend> {
        self.1.spend.lock().ok()?.observed()
    }

    pub fn check(&self) -> Result<(), AcpError> {
        if self.1.cancelled.load(Ordering::SeqCst) {
            Err(AcpError::cancelled())
        } else {
            Ok(())
        }
    }

    pub(crate) fn record_story(&self, start: Instant) {
        self.1
            .timing
            .story
            .store(timing::micros(start), Ordering::Relaxed);
    }

    pub(crate) fn record_offer(&self, start: Instant) {
        self.1
            .timing
            .offer
            .fetch_add(timing::micros(start), Ordering::Relaxed);
    }

    /// Called after the host has checked the result and playback scope.
    pub(crate) fn verified(&self) {
        self.1.verified.store(true, Ordering::SeqCst);
    }

    pub fn ask(
        &self,
        profiles: &AgentProfilesHint,
        settings: &AcpClientSettings,
        prompt: String,
        catalog: WatchedCatalog,
        frames: Option<&mut FrameReader<'_>>,
    ) -> Result<String, AcpError> {
        self.1
            .prepared
            .store(timing::micros(self.1.started), Ordering::Relaxed);
        let result = self.private_prompt(
            profiles,
            settings,
            PrivatePrompt {
                text: prompt,
                images: vec![],
                sound: None,
            },
            Some(catalog),
            frames,
        );
        self.1
            .answered
            .store(timing::micros(self.1.started), Ordering::Relaxed);
        result
    }

    pub(crate) fn episode_session<'a>(
        &'a self,
        profiles: &'a AgentProfilesHint,
        model: Option<&str>,
    ) -> Result<EpisodeSession<'a>, AcpError> {
        self.check()?;
        Ok(EpisodeSession {
            lease: self,
            profile: AcpService::resolve_profile(profiles, Some(&profiles.active_profile_id))?,
            settings: AcpClientSettings {
                model_id: model.map(str::to_owned),
                ..Default::default()
            },
            workspace: tempfile::Builder::new()
                .prefix("dawnsight-backfill-")
                .tempdir()
                .map_err(|e| AcpError::workspace_unavailable(Some(&e.to_string())))?,
            session: Mutex::new(None),
            generation: None,
        })
    }

    /// A fresh tool-free session per transcript block. The owner uses a
    /// dedicated Turns instance, independent of watched questions and chat.
    pub(crate) fn analyze_subtitles(
        &self,
        profiles: &AgentProfilesHint,
        model: Option<&str>,
        prompt: String,
    ) -> Result<String, AcpError> {
        self.analyze_report(profiles, model, prompt, vec![])
    }

    pub(crate) fn analyze_report(
        &self,
        profiles: &AgentProfilesHint,
        model: Option<&str>,
        prompt: String,
        images: Vec<super::PromptImage>,
    ) -> Result<String, AcpError> {
        self.analyze_av(profiles, model, prompt, images, None)
    }

    pub(crate) fn analyze_av(
        &self,
        profiles: &AgentProfilesHint,
        model: Option<&str>,
        prompt: String,
        images: Vec<super::PromptImage>,
        sound: Option<Vec<u8>>,
    ) -> Result<String, AcpError> {
        super::model::validate_prompt_images(&images)?;
        let settings = AcpClientSettings {
            model_id: model.map(str::to_owned),
            reasoning_effort: None,
            ..Default::default()
        };
        self.private_prompt(
            profiles,
            &settings,
            PrivatePrompt {
                text: prompt,
                images,
                sound,
            },
            None,
            None,
        )
    }

    fn private_prompt(
        &self,
        profiles: &AgentProfilesHint,
        settings: &AcpClientSettings,
        prompt: PrivatePrompt,
        catalog: Option<WatchedCatalog>,
        frames: Option<&mut FrameReader<'_>>,
    ) -> Result<String, AcpError> {
        self.check()?;
        let profile = AcpService::resolve_profile(profiles, Some(&profiles.active_profile_id))?;
        let analysis = catalog.is_none();
        let ephemeral_codex = profile.kind == super::AgentKind::Codex;
        let keep_connected =
            !analysis && ephemeral_codex && self.1.profile.as_ref() == Some(profile);
        let checked_out = self
            .1
            .workspace
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let (workspace, already_connected) = match checked_out {
            Some(dir)
                if keep_connected
                    && self.1.engine.agent_is_available()
                    && idle::is_empty_dir(dir.path()) =>
            {
                (dir, true)
            }
            stale => {
                if stale.is_some() {
                    idle::shutdown_engine(&self.1.engine, stale);
                }
                let dir = tempfile::Builder::new()
                    .prefix("dawnsight-question-")
                    .tempdir()
                    .map_err(|e| AcpError::workspace_unavailable(Some(&e.to_string())))?;
                (dir, false)
            }
        };
        let (evidence, server) = match catalog {
            Some(catalog) => {
                let (dir, server) = private_server(catalog, frames.is_some())
                    .map_err(|e| AcpError::workspace_unavailable(Some(&e.to_string())))?;
                (Some(dir), Some(server))
            }
            None => (None, None),
        };
        let session = Mutex::new(None);
        let result = self.exchange(
            &session,
            || {
                self.run_prompt(
                    workspace.path(),
                    profile,
                    settings,
                    prompt,
                    server,
                    &session,
                    already_connected,
                )
            },
            evidence,
            frames,
            analysis,
        );
        let cleanup = Instant::now();
        if keep_connected && result.is_ok() && self.1.engine.agent_is_available() {
            let closed = self.close_session(&session);
            if closed && self.1.engine.agent_is_available() && idle::is_empty_dir(workspace.path())
            {
                if let Ok(mut slot) = self.1.workspace.lock() {
                    *slot = Some(workspace);
                    self.1.clean.store(true, Ordering::SeqCst);
                }
            } else {
                tracing::debug!(closed, "private connected codex will not be reused");
                self.disconnect_client();
                drop(workspace);
            }
        } else {
            let detached = self.disconnect(&session, ephemeral_codex);
            drop(workspace);
            if !analysis && result.is_ok() && detached && self.1.profile.as_ref() == Some(profile) {
                self.1.clean.store(true, Ordering::SeqCst);
            }
        }
        self.1
            .timing
            .cleanup
            .store(timing::micros(cleanup), Ordering::Relaxed);
        result
    }

    fn exchange(
        &self,
        session: &Mutex<Option<String>>,
        run: impl FnOnce() -> Result<(), AcpError> + Send,
        evidence: Option<tempfile::TempDir>,
        frames: Option<&mut FrameReader<'_>>,
        analysis: bool,
    ) -> Result<String, AcpError> {
        self.check()?;
        let engine = &self.1.engine;
        let (updates, rx) = engine.updates();
        std::thread::scope(|scope| {
            let (finished_tx, finished_rx) = mpsc::channel();
            let worker = scope.spawn(move || {
                let _updates = updates;
                let result = run();
                let _ = finished_tx.send(());
                result
            });
            let catalog_path = evidence
                .as_ref()
                .map(|dir| dawnsight_mcp::snapshot_path_for_cwd(dir.path()));
            let output = self.collect(
                &rx,
                session,
                || worker.is_finished(),
                Duration::from_secs(90),
                catalog_path.as_deref().zip(frames),
                analysis,
            );
            drop(rx);
            // Revoke new lookups before waiting for cancellation or teardown.
            let cleanup = evidence.map(tempfile::TempDir::close).transpose();
            if output.is_err() {
                self.1.cancelled.store(true, Ordering::SeqCst);
                // Native session/cancel only signals the active turn. Let the
                // prompt finish its interrupt handshake before disconnecting
                // the transport, with a bound for unresponsive providers.
                let id = session.lock().ok().and_then(|slot| slot.clone());
                let drained = worker.is_finished()
                    || id.is_some_and(|id| {
                        engine
                            .request_on_generation(
                                "session/cancel",
                                json!({"sessionId":id}),
                                Duration::from_secs(2),
                                engine.generation(),
                            )
                            .is_ok()
                            && finished_rx.recv_timeout(Duration::from_secs(2)).is_ok()
                    });
                if !drained && engine.is_alive() {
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
            if let Err(error) = cleanup {
                tracing::warn!(kind=?error.kind(),"watched evidence cleanup failed");
                if output.is_ok() {
                    return Err(AcpError::internal(None));
                }
            }
            let text = output?;
            done?;
            self.check()?;
            Ok(text)
        })
    }

    fn close_session(&self, session: &Mutex<Option<String>>) -> bool {
        let engine = &self.1.engine;
        if !engine.is_alive() {
            return false;
        }
        let generation = engine.generation();
        session
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .is_some_and(|id| {
                engine
                    .request_on_generation(
                        "session/close",
                        json!({"sessionId":id}),
                        Duration::from_secs(2),
                        generation,
                    )
                    .is_ok_and(|result| result["success"] == true)
            })
    }

    fn disconnect_client(&self) -> bool {
        let engine = &self.1.engine;
        if !engine.is_alive() {
            return false;
        }
        let generation = engine.generation();
        engine
            .request_on_generation(
                "client/disconnect",
                Value::Null,
                Duration::from_secs(2),
                generation,
            )
            .is_ok_and(|result| result["success"] == true)
    }

    fn disconnect(&self, session: &Mutex<Option<String>>, ephemeral: bool) -> bool {
        let engine = &self.1.engine;
        if !engine.is_alive() {
            return false;
        }
        let generation = engine.generation();
        let teardown = |method, params| {
            engine
                .request_on_generation(method, params, Duration::from_secs(2), generation)
                .is_ok_and(|result| result["success"] == true)
        };
        // Codex ephemeral threads have no on-disk rollout, so session/delete
        // (thread/archive) fails while session/close (thread/unsubscribe) cleanly
        // detaches the thread.
        let end_method = if ephemeral {
            "session/close"
        } else {
            "session/delete"
        };
        let ended = session
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
            .is_some_and(|id| teardown(end_method, json!({"sessionId":id})));
        // Always disconnect, even when deletion isn't supported. Only an
        // acknowledged clean detach makes the sidecar eligible for reuse.
        let detached = teardown("client/disconnect", Value::Null);
        if !ended || !detached {
            tracing::debug!(
                end_method,
                ended,
                detached,
                "private engine will not be reused"
            );
        }
        ended && detached
    }

    // Stick to the selected transport and generation. A cancellation during
    // connect must never start a replacement process or use a saved session.
    #[allow(clippy::too_many_arguments)]
    fn run_prompt(
        &self,
        workspace: &std::path::Path,
        profile: &super::AgentProfileInput,
        settings: &AcpClientSettings,
        PrivatePrompt {
            text: prompt,
            images,
            sound,
        }: PrivatePrompt,
        server: Option<Value>,
        session: &Mutex<Option<String>>,
        already_connected: bool,
    ) -> Result<(), AcpError> {
        self.check()?;
        let engine = &self.1.engine;
        let timing = &self.1.timing;
        let generation = if already_connected {
            timing.reused.store(true, Ordering::Relaxed);
            engine.generation()
        } else {
            let before = engine.generation();
            let start = Instant::now();
            engine.ensure_running()?;
            timing.spawn.store(timing::micros(start), Ordering::Relaxed);
            self.check()?;
            let generation = engine.generation();
            timing.reused.store(before == generation, Ordering::Relaxed);
            generation
        };
        let request = |method: &str, params| {
            self.check()?;
            let started = Instant::now();
            if method == "session/prompt" {
                if let Ok(mut slot) = timing.prompt_start.lock() {
                    *slot = Some(started);
                }
            }
            let result =
                engine.request_on_generation(method, params, Duration::from_secs(90), generation);
            timing.request(method, timing::micros(started));
            result
        };
        if !already_connected {
            let runtime = AcpService::runtime_for(profile)?;
            let params = IsolatedSession::connection_params(workspace, profile, &runtime, None);
            request("client/connect", params)?;
        }
        let analysis = server.is_none();
        let mut options = json!({
            "resumeSessionId":null, "mcpServers":server.into_iter().collect::<Vec<_>>(), "trustedMcpTools":[],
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
        if !analysis
            && opened
                .pointer("/openReport/mcpStatus")
                .and_then(Value::as_str)
                != Some("accepted")
        {
            return Err(AcpError::bad_request(
                "当前助手未接入已看台词查询，请检查助手配置",
            ));
        }
        let mut negotiated = &opened;
        let model_response;
        let effort_response;
        let mut advertised = config::response_options(&opened)?;
        if let Some(selection) = settings.model_selection() {
            if !selection.model_id.is_empty() {
                let key = config::model_config_id(&advertised);
                if !config::confirmed(&opened, key, &selection.model_id) {
                    let params = json!({"sessionId":id,"configId":key,"value":selection.model_id});
                    model_response = request("session/set_config", params)?;
                    negotiated = &model_response;
                    advertised = config::response_options(negotiated)?;
                }
                if analysis
                    && advertised.current_model_id.as_deref() != Some(selection.model_id.as_str())
                {
                    return Err(AcpError::bad_request(
                        "未能确认所选模型，已停止发送分析材料",
                    ));
                }
            }
            if let Some(effort) = selection.reasoning_effort {
                if let Some(key) = config::effort_config_id(&advertised, &effort)
                    .filter(|key| !config::confirmed(negotiated, key, &effort))
                {
                    effort_response = request(
                        "session/set_config",
                        json!({"sessionId":id,"configId":key,"value":effort}),
                    )?;
                    if effort_response.get("capabilities").is_some() {
                        negotiated = &effort_response;
                    }
                }
            }
        }
        let mut params = json!({"sessionId":id,"promptText":prompt,"timeoutMs":90000});
        if !images.is_empty() {
            if negotiated
                .pointer("/capabilities/imagePrompts")
                .and_then(Value::as_bool)
                != Some(true)
            {
                return Err(AcpError::visual_unavailable(
                    "当前助手未确认支持图片，请更换助手或选择仅字幕",
                ));
            }
            params["images"] = json!(images);
        }
        if let Some(wav) = sound {
            attach_sound(&mut params, negotiated, &wav)?;
        }
        let response = request("session/prompt", params)?;
        end_turn(response)
    }

    fn collect(
        &self,
        rx: &mpsc::Receiver<Value>,
        session: &Mutex<Option<String>>,
        finished: impl Fn() -> bool,
        timeout: Duration,
        mut frames: Option<(&std::path::Path, &mut FrameReader<'_>)>,
        analysis: bool,
    ) -> Result<String, AcpError> {
        let deadline = Instant::now() + timeout;
        let mut reply = None;
        let mut calls = Calls {
            frames: frames.is_some(),
            ..Default::default()
        };
        let mut inbox = FrameInbox::default();
        loop {
            self.check()?;
            if Instant::now() >= deadline {
                return Err(AcpError::bad_request(if analysis {
                    "补录分析超时，请稍后重试"
                } else {
                    "已看问答超时，请稍后重试"
                }));
            }
            let done = finished();
            if !done {
                if let Some((path, handler)) = &mut frames {
                    inbox
                        .poll_cancellable(path, |req, cancelled| {
                            handler(req, &|| {
                                cancelled()
                                    || self.check().is_err()
                                    || Instant::now() >= deadline
                                    || finished()
                            })
                        })
                        .map_err(|_| AcpError::visual_unavailable("本轮画面查询已中断"))?;
                }
            }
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
            if note["notification"] != "session/update" {
                return Err(AcpError::bad_request("本次任务不允许请求额外权限"));
            }
            let id = session.lock().map_err(|_| AcpError::internal(None))?;
            if id.is_none()
                || params["sessionId"].as_str() != id.as_deref()
                || params["isReplay"] == true
                || params.pointer("/_meta/isReplay") == Some(&Value::Bool(true))
            {
                continue;
            }
            let update = &params["update"];
            if matches!(
                update["sessionUpdate"].as_str(),
                Some("tool_call" | "tool_call_update")
            ) {
                if analysis {
                    return Err(AcpError::bad_request("字幕补录不允许调用额外工具"));
                }
                calls.observe(update)?;
                if update["sessionUpdate"] == "tool_call" {
                    self.1.timing.tools.fetch_add(1, Ordering::Relaxed);
                    #[cfg(test)]
                    self.1
                        .reads
                        .lock()
                        .unwrap()
                        .push(update["rawInput"]["tool"].as_str().unwrap().to_owned());
                }
                continue;
            }
            let stream = reply.get_or_insert_with(|| Reply::new(id.as_deref().unwrap_or_default()));
            let first = stream.text.is_empty();
            stream.update(params);
            if first && !stream.text.is_empty() {
                self.1.timing.text();
            }
            if stream.text.len()
                > if analysis {
                    32768
                } else {
                    MAX_WATCHED_RESPONSE_BYTES
                }
            {
                return Err(AcpError::no_output(None));
            }
        }
        if !calls.active.is_empty() {
            return Err(AcpError::no_output(None));
        }
        let mut reply = reply.unwrap_or_default();
        self.1
            .spend
            .lock()
            .map_err(|_| AcpError::internal(None))?
            .record(reply.spend.take());
        Ok(reply.answer())
    }
}

fn end_turn(response: Value) -> Result<(), AcpError> {
    if response
        .pointer("/result/stopReason")
        .and_then(Value::as_str)
        != Some("end_turn")
    {
        return Err(AcpError::no_output(None));
    }
    Ok(())
}

/// Created once per authorized episode. A draft-only replay never opens an ACP connection.
pub(crate) struct EpisodeSession<'a> {
    lease: &'a Lease,
    pub(crate) profile: &'a super::AgentProfileInput,
    settings: AcpClientSettings,
    workspace: tempfile::TempDir,
    session: Mutex<Option<String>>,
    generation: Option<u64>,
}
impl EpisodeSession<'_> {
    pub(crate) fn prompt(&mut self, text: String) -> Result<String, AcpError> {
        let engine = &self.lease.1.engine;
        let reply = self.lease.exchange(
            &self.session,
            || {
                self.lease.check()?;
                if let Some(generation) = self.generation {
                    let id = self
                        .session
                        .lock()
                        .map_err(|_| AcpError::internal(None))?
                        .clone()
                        .ok_or_else(|| AcpError::protocol(None))?;
                    end_turn(engine.request_on_generation(
                        "session/prompt",
                        json!({"sessionId":id,"promptText":text,"timeoutMs":90000}),
                        Duration::from_secs(90),
                        generation,
                    )?)
                } else {
                    self.lease.run_prompt(
                        self.workspace.path(),
                        self.profile,
                        &self.settings,
                        PrivatePrompt {
                            text,
                            images: vec![],
                            sound: None,
                        },
                        None,
                        &self.session,
                        false,
                    )
                }
            },
            None,
            None,
            true,
        )?;
        self.generation.get_or_insert(engine.generation());
        Ok(reply)
    }
}
impl Drop for EpisodeSession<'_> {
    fn drop(&mut self) {
        // A complete local replay has no connection to tear down.
        if self.generation.is_some() || self.session.get_mut().is_ok_and(|id| id.is_some()) {
            self.lease
                .disconnect(&self.session, self.profile.kind == super::AgentKind::Codex);
        }
    }
}

#[cfg(test)]
mod evaluation;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_questions_only_set_unconfirmed_controls() {
        use super::super::latency_tests::{fixture_calls, fixture_profiles};
        for (model, effort, expected) in [
            ("fixture-model", "high", vec![]),
            ("fixture-model-2", "medium", vec!["model"]),
            ("fixture-model-2", "max", vec!["model", "effort"]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("peer.jsonl");
            let profiles = fixture_profiles(&log);
            let turns = Arc::new(Turns::default());
            let lease = turns.begin_question("test".into(), &profiles).unwrap();
            let session = Mutex::default();
            let settings = AcpClientSettings {
                model_id: Some(model.into()),
                reasoning_effort: Some(effort.into()),
                ..Default::default()
            };
            // The local ACP peer records the advertised server without launching it.
            let result = lease.exchange(
                &session,
                || {
                    lease.run_prompt(
                        dir.path(),
                        &profiles.profiles[0],
                        &settings,
                        PrivatePrompt {
                            text: "fixture".into(),
                            images: vec![],
                            sound: None,
                        },
                        Some(json!({"name":SERVER, "command":"fixture-mcp", "args":[]})),
                        &session,
                        false,
                    )
                },
                None,
                None,
                false,
            );
            lease.disconnect(&session, false);
            assert_eq!(result.unwrap(), "ENGINE_OK");
            let calls = fixture_calls(&log);
            let writes: Vec<_> = calls
                .iter()
                .filter(|c| c["method"] == "session/set_config_option")
                .map(|c| c["params"]["configId"].as_str().unwrap())
                .collect();
            assert_eq!(writes, expected);
        }
    }

    #[test]
    fn only_interleaved_reads_from_our_server_are_accepted() {
        let mut calls = Calls::default();
        let start = |id: &str, server: &str, tool: &str| {
            json!({
                "sessionUpdate":"tool_call","toolCallId":id,
                "rawInput":{"type":"mcpToolCall","server":server,"tool":tool}
            })
        };
        let end = |id: &str| json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"});
        assert!(calls.observe(&end("unknown")).is_err());
        assert!(calls
            .observe(&start("frame", SERVER, TOOL_WATCHED_FRAME))
            .is_err());
        calls.frames = true;
        calls
            .observe(&start("frame", SERVER, TOOL_WATCHED_FRAME))
            .unwrap();
        calls.observe(&end("frame")).unwrap();
        assert!(calls
            .observe(&start("id", "other", TOOL_SEARCH_WATCHED))
            .is_err());
        assert!(calls
            .observe(&start("id", SERVER, "dawnsight_seek_playback"))
            .is_err());
        calls
            .observe(&start("first", SERVER, TOOL_WATCHED_CONTEXT))
            .unwrap();
        calls
            .observe(&start("second", SERVER, TOOL_SEARCH_WATCHED))
            .unwrap();
        let mut switched = end("first");
        switched["rawInput"] = start("first", SERVER, TOOL_SEARCH_WATCHED)["rawInput"].clone();
        assert!(calls.observe(&switched).is_err());
        calls.observe(&end("second")).unwrap();
        calls.observe(&end("first")).unwrap();
        assert!(calls.active.is_empty());
    }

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
        let read = || lease.collect(&rx, &session, || true, Duration::from_secs(1), None, false);
        assert_eq!(read().unwrap(), "ok");
        tx.send(json!({"notification":"permission/request"}))
            .unwrap();
        assert!(read().is_err());
        assert!(lease
            .collect(&rx, &session, || false, Duration::ZERO, None, false)
            .is_err());
    }
}

#[cfg(test)]
mod audio_tests {
    use super::*;
    #[test]
    fn sound_requires_positive_session_capabilities() {
        let mut wav = vec![0; 46];
        wav[..4].copy_from_slice(b"RIFF");
        wav[8..12].copy_from_slice(b"WAVE");
        for support in [
            "unknown",
            "unsupported",
            "transport-unavailable",
            "supported",
        ] {
            let opened = json!({"capabilities":{"audioPrompts":true,"audioPromptSupport":support}});
            let mut params = json!({});
            let result = attach_sound(&mut params, &opened, &wav);
            assert_eq!(result.is_ok(), support == "supported");
            assert_eq!(params.get("blocks").is_some(), support == "supported");
        }
    }
}
