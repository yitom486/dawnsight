//! Main chat only. Opening a profile creates a private transport and update
//! sink. Switching tabs never changes the owner of an in-flight channel.
//! Only the durable ownership registry is shared across profiles.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

use super::{AcpError, AcpService, AcpStatus, AgentProfilesHint};
use crate::mcp::PromptSnapshotState;

pub(crate) struct MainChats {
    // Discovery cannot queue behind a long-running custom ACP prompt.
    catalog: AcpService,
    clients: Mutex<Option<HashMap<String, Arc<Chat>>>>,
}

pub(crate) struct Chat {
    pub service: Arc<AcpService>,
    pub snapshots: Mutex<PromptSnapshotState>,
    // Includes snapshot preparation and all validation retries, before and
    // between AcpService::prompt calls. Never hold this for interactive replies.
    dispatch: Mutex<()>,
    closed: AtomicBool,
}

impl Chat {
    pub fn begin(&self) -> Result<MutexGuard<'_, ()>, AcpError> {
        let guard = self.dispatch.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => AcpError::busy(),
            TryLockError::Poisoned(_) => AcpError::internal(Some("chat dispatch lock poisoned")),
        })?;
        self.service.reset_cancel();
        if self.closed.load(Ordering::Acquire) {
            self.service.request_cancel();
            return Err(AcpError::cancelled());
        }
        Ok(guard)
    }

    fn shutdown(&self) {
        self.closed.store(true, Ordering::Release);
        self.service.request_cancel();
        self.service.close_session_for_shutdown();
    }
}

impl Default for MainChats {
    fn default() -> Self {
        Self::new(AcpService::new())
    }
}

impl Drop for MainChats {
    fn drop(&mut self) {
        self.close_session_for_shutdown();
    }
}

impl MainChats {
    fn new(catalog: AcpService) -> Self {
        Self {
            catalog,
            clients: Mutex::new(Some(HashMap::new())),
        }
    }

    /// Only connect, new/switch and prompt may allocate a client. The caller's
    /// profile hint is resolved once, independently of the visible tab.
    pub fn open(
        &self,
        profiles: &AgentProfilesHint,
        requested: Option<&str>,
    ) -> Result<Arc<Chat>, AcpError> {
        let id = &AcpService::resolve_profile(profiles, requested)?.id;
        if id.trim().is_empty() {
            return Err(AcpError::bad_request("请先选择助手"));
        }
        let mut guard = self.clients.lock().map_err(|_| AcpError::internal(None))?;
        let clients = guard.as_mut().ok_or_else(AcpError::cancelled)?;
        if let Some(client) = clients.get(id) {
            return Ok(client.clone());
        }
        let client = Arc::new(Chat {
            service: Arc::new(self.catalog.new_profile()?),
            snapshots: Mutex::default(),
            dispatch: Mutex::default(),
            closed: AtomicBool::new(false),
        });
        clients.insert(id.clone(), client.clone());
        Ok(client)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Chat>> {
        self.clients.lock().ok()?.as_ref()?.get(id).cloned()
    }

    pub fn require(&self, id: &str) -> Result<Arc<Chat>, AcpError> {
        self.get(id)
            .ok_or_else(|| AcpError::bad_request("该助手会话已关闭，请重新连接"))
    }

    pub fn status(&self, profiles: &AgentProfilesHint) -> AcpStatus {
        let mut status = self.catalog.status(profiles);
        if let Some(client) = self.get(&profiles.active_profile_id) {
            client.service.apply_live_status(&mut status, profiles);
        }
        status
    }

    pub fn close(&self, id: &str) -> Result<(), AcpError> {
        let client = self
            .clients
            .lock()
            .map_err(|_| AcpError::internal(None))?
            .as_mut()
            .and_then(|clients| clients.remove(id));
        if let Some(client) = client {
            client.shutdown();
        }
        Ok(())
    }

    pub fn request_cancel(&self) {
        let clients = self.clients.lock().ok().and_then(|guard| {
            guard
                .as_ref()
                .map(|m| m.values().cloned().collect::<Vec<_>>())
        });
        for client in clients.into_iter().flatten() {
            client.service.request_cancel();
        }
    }

    pub fn close_session_for_shutdown(&self) {
        let Some(clients) = self
            .clients
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        else {
            return;
        };
        for client in clients.into_values() {
            client.shutdown();
        }
        self.catalog.close_session_for_shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acp::latency_tests::{fixture_calls, fixture_profiles};
    use crate::acp::{
        AcpClientSettings, AcpErrorCode, AcpEvent, PermissionMode, PromptKind, SidecarEngine,
    };
    use std::path::Path;
    use std::sync::mpsc;
    use std::time::Duration;

    fn pool() -> MainChats {
        MainChats::new(AcpService::with_test_engine(SidecarEngine::new()))
    }

    fn profile(root: &Path, id: &str) -> AgentProfilesHint {
        let mut hint = fixture_profiles(&root.join(id));
        hint.active_profile_id = id.into();
        hint.profiles[0].id = id.into();
        hint
    }

    fn send(
        chat: &Chat,
        hint: AgentProfilesHint,
        text: &str,
        event: impl FnMut(AcpEvent),
    ) -> Result<String, AcpError> {
        let _guard = chat.begin()?;
        chat.service.prompt(
            text.into(),
            None,
            None,
            vec![],
            None,
            AcpClientSettings {
                permission_mode: PermissionMode::Ask,
                ..Default::default()
            },
            hint,
            PromptKind::Shortcut,
            event,
        )
    }

    #[test]
    fn mcp_permissions_and_files_live_only_as_long_as_their_chat() {
        let dir = tempfile::tempdir().unwrap();
        let chats = pool();
        let start = |id, vision| {
            let chat = chats.open(&profile(dir.path(), id), None).unwrap();
            let context = chat.service.context_dir(dir.path());
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let root = context.parent().unwrap().metadata().unwrap();
                assert_eq!(root.permissions().mode() & 0o077, 0);
            }
            crate::acp::adapter::sync_mcp_capabilities(&context, vision).unwrap();
            let path = dawnsight_mcp::snapshot_path_for_cwd(&context);
            (chat, path)
        };
        let (first, a) = start("first", false);
        let (second, b) = start("second", true);
        let vision = |path: &Path| {
            dawnsight_mcp::read_snapshot(path)
                .unwrap()
                .capabilities
                .unwrap()
                .vision_capable
        };
        assert!(!vision(&a));
        assert!(vision(&b));
        drop(first);
        chats.close("first").unwrap();
        assert!(!a.exists());
        assert!(vision(&b));
        drop(second);
        drop(chats);
        assert!(!b.exists());
    }

    #[test]
    fn live_audio_is_an_ordered_acp_block_only_on_the_explicit_turn() {
        use crate::acp::audio::ChatRecording;
        use base64::{engine::general_purpose::STANDARD, Engine};
        use dawnsight_media::alhazen_audio::encode_wav_pcm16_mono;
        let dir = tempfile::tempdir().unwrap();
        let chats = pool();
        let mut hint = profile(dir.path(), "voice");
        hint.profiles[0].args.push("av".into());
        let chat = chats.open(&hint, None).unwrap();
        send(&chat, hint.clone(), "first", |_| {}).unwrap();
        let live = chats.status(&hint);
        assert!(live.audio_prompts);
        let data = STANDARD.encode(encode_wav_pcm16_mono(&[0.1; 4000], 16000).unwrap());
        let recording = ChatRecording {
            data: data.clone(),
            session_id: live.live_session_id.unwrap(),
            model_id: live.session_model_options.unwrap().current_model_id,
        };
        {
            let _turn = chat.begin().unwrap();
            chat.service
                .prompt_prepared(
                    None,
                    None,
                    None,
                    AcpClientSettings::default(),
                    hint.clone(),
                    PromptKind::FreeChat,
                    Some(recording),
                    |_, _| Ok(("listen".into(), vec![])),
                    |_| {},
                )
                .unwrap();
        }
        send(&chat, hint, "last", |_| {}).unwrap();
        let calls = fixture_calls(&dir.path().join("voice"));
        let prompts: Vec<_> = calls
            .iter()
            .filter(|c| c["method"] == "session/prompt")
            .map(|c| c["params"]["prompt"].as_array().unwrap())
            .collect();
        assert_eq!(prompts.len(), 3);
        assert_eq!(prompts[0].len(), 1);
        assert_eq!(prompts[1].len(), 2);
        assert!(prompts[1][0]["text"].as_str().unwrap().ends_with("listen"));
        assert_eq!(prompts[1][1]["type"], "audio");
        assert_eq!(prompts[1][1]["mimeType"], "audio/wav");
        assert_eq!(prompts[1][1]["data"], data);
        assert_eq!(prompts[2].len(), 1);
        assert_eq!(prompts[2][0]["text"], "last");
        chats.close_session_for_shutdown();
    }

    #[test]
    fn hot_switch_reuses_both_agents_without_shared_mcp_or_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let a = profile(dir.path(), "first");
        let b = profile(dir.path(), "second");
        let chats = pool();
        assert!(!chats.status(&a).session_active);
        assert!(chats.get("first").is_none());
        let first = chats.open(&a, None).unwrap();
        assert!(chats.get("second").is_none());
        assert_eq!(send(&first, a.clone(), "A", |_| {}).unwrap(), "ENGINE_OK");
        let original = chats.status(&a);
        assert!(original.session_active);
        assert!(original.live_session_id.is_some());
        assert!(original.live_cwd.is_some());
        assert!(!chats.status(&b).session_active);
        let second = chats.open(&b, None).unwrap();
        assert_eq!(send(&second, b.clone(), "B", |_| {}).unwrap(), "ENGINE_OK");
        let workspace = Path::new(original.live_cwd.as_deref().unwrap());
        assert_ne!(
            first.service.context_dir(workspace),
            second.service.context_dir(workspace)
        );
        assert_eq!(chats.status(&b).live_cwd, original.live_cwd);
        let back = chats.open(&a, None).unwrap();
        assert!(Arc::ptr_eq(&first, &back));
        assert_eq!(chats.status(&a).live_session_id, original.live_session_id);
        assert_eq!(send(&back, a.clone(), "A2", |_| {}).unwrap(), "ENGINE_OK");
        assert!(back
            .service
            .load_session_transcript(Some("first".into()), "unowned-session".into(), None)
            .is_err());
        let mut changed = a.clone();
        changed.profiles[0].env.insert("CHANGED".into(), "1".into());
        assert!(!chats.status(&changed).session_active);
        chats.close("first").unwrap();
        assert!(chats.get("first").is_none());
        assert!(first.begin().is_err());
        assert!(chats.status(&b).session_active);
        chats.close_session_for_shutdown();
        assert!(chats.open(&a, None).is_err());
        assert!(second.begin().is_err());
        for (id, turns) in [("first", 2), ("second", 1)] {
            let calls = fixture_calls(&dir.path().join(id));
            let count = |method: &str| calls.iter().filter(|v| v["method"] == method).count();
            assert_eq!(count("initialize"), 1);
            assert_eq!(count("session/new"), 1);
            assert_eq!(count("session/resume"), 0);
            assert_eq!(count("session/prompt"), turns);
        }
    }

    #[test]
    fn simultaneous_permissions_status_and_cancellation_are_profile_scoped() {
        let dir = tempfile::tempdir().unwrap();
        let chats = pool();
        let a = profile(dir.path(), "first");
        let b = profile(dir.path(), "second");
        let first = chats.open(&a, None).unwrap();
        let second = chats.open(&b, None).unwrap();
        let ask = |chat: Arc<Chat>, hint| {
            let (tx, rx) = mpsc::channel();
            let task = std::thread::spawn(move || {
                send(&chat, hint, "fixture approval", |event| {
                    if let AcpEvent::PermissionRequest { request_id, .. } = event {
                        tx.send(request_id).unwrap();
                    }
                })
            });
            (task, rx)
        };
        let (one, rx_a) = ask(first.clone(), a.clone());
        let (two, rx_b) = ask(second.clone(), b.clone());
        let request_a = rx_a.recv_timeout(Duration::from_secs(15)).unwrap();
        let request_b = rx_b.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_ne!(request_a, request_b);
        assert!(chats.status(&a).busy && chats.status(&b).busy);
        assert_eq!(first.begin().unwrap_err().code, AcpErrorCode::Busy);
        assert!(second
            .service
            .respond_permission(&request_a, Some("yes".into()))
            .is_err());
        first.service.request_cancel();
        assert!(first
            .service
            .respond_permission(&request_a, Some("yes".into()))
            .is_err());
        assert_eq!(
            one.join().unwrap().unwrap_err().code,
            AcpErrorCode::Cancelled
        );
        assert!(!chats.status(&a).busy && chats.status(&b).busy);
        second
            .service
            .respond_permission(&request_b, Some("no".into()))
            .unwrap();
        assert_eq!(two.join().unwrap().unwrap(), "DECISION:no");
        assert!(!chats.status(&b).busy);
        chats.close_session_for_shutdown();
    }
}
