//! App-side ACP adapters.
//!
//! Warm chat-snapshot state and all MCP/library IO live here so the
//! sidecar engine stays a generic transport. Session launch itself is owned
//! by `@yitom/acp-client` (compiled to the `acp-engine` sidecar).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use super::{AcpError, SessionEnvironment, SessionKind, VideoPromptContext};

use crate::library::MediaLibraryService;
use crate::mcp::{
    read_snapshot, snapshot_path_for_cwd, sync_snapshot_capabilities,
    write_chapter_task_snapshot as write_scoped_snapshot, write_snapshot, AgentCapabilities,
    ChapterTaskContext, DawnsightMcpSnapshot, PromptAnchor, PromptSnapshotState,
};

/// MCP-backed [`SessionEnvironment`] for sidecar sessions.
pub struct AppSessionEnvironment;

static MCP_DIAGNOSTIC_SEQUENCE: AtomicU64 = AtomicU64::new(1);

fn next_mcp_diagnostic_id() -> String {
    let sequence = MCP_DIAGNOSTIC_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let unix_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default();
    format!("{}-{unix_ms}-{sequence}", std::process::id())
}

impl SessionEnvironment for AppSessionEnvironment {
    fn snapshot_path(&self, cwd: &Path, kind: SessionKind) -> PathBuf {
        match kind {
            SessionKind::Chapter => cwd.join(".dawnsight").join("chapter-agent-context.json"),
            SessionKind::Chat | SessionKind::Workshop => snapshot_path_for_cwd(cwd),
        }
    }

    fn sync_snapshot(&self, snapshot_path: &Path, vision_capable: bool) -> Result<(), String> {
        sync_snapshot_capabilities(snapshot_path, vision_capable)
    }

    fn mcp_servers(
        &self,
        snapshot_path: &Path,
        kind: SessionKind,
        allow_video_clips: Option<bool>,
    ) -> serde_json::Value {
        let profile = mcp_profile_for_session(kind);
        let diagnostic_id = next_mcp_diagnostic_id();
        tracing::info!(
            diagnostic_id = %diagnostic_id,
            profile = %profile.env_value(),
            session_kind = ?kind,
            snapshot = %snapshot_path.display(),
            "prepared Dawnsight MCP server environment"
        );
        let mut servers = crate::mcp::dawnsight_mcp_servers(snapshot_path);
        let consent = if kind == SessionKind::Chat {
            allow_video_clips
        } else {
            Some(false)
        };
        if let Some(env) = servers
            .as_array_mut()
            .and_then(|list| list.first_mut())
            .and_then(|server| server.get_mut("env"))
            .and_then(serde_json::Value::as_array_mut)
        {
            if let Some(allow) = consent {
                env.retain(|item| item["name"] != crate::mcp::VIDEO_CLIPS_ENV);
                env.push(serde_json::json!({
                    "name": crate::mcp::VIDEO_CLIPS_ENV, "value": if allow { "1" } else { "0" }
                }));
            }
            env.push(serde_json::json!({
                "name": crate::mcp::TOOL_PROFILE_ENV,
                "value": profile.env_value(),
            }));
            env.push(serde_json::json!({
                "name": crate::mcp::DIAGNOSTIC_LOG_ENV,
                "value": crate::commands::system::log_dir()
                    .join("dawnsight-mcp.log")
                    .to_string_lossy(),
            }));
            env.push(serde_json::json!({
                "name": crate::mcp::DIAGNOSTIC_ID_ENV,
                "value": diagnostic_id,
            }));
            if let Some(data_dir) = crate::commands::system::data_dir() {
                env.push(serde_json::json!({
                    "name": crate::mcp::DATABASE_PATH_ENV,
                    "value": data_dir
                        .join("dawnsight")
                        .join("dawnsight.sqlite3")
                        .to_string_lossy(),
                }));
            }
        }
        servers
    }

    fn snapshot_vision_capable(&self, workspace: &Path) -> Option<bool> {
        read_snapshot(&snapshot_path_for_cwd(workspace))
            .ok()
            .and_then(|snapshot| {
                snapshot
                    .capabilities
                    .map(|capabilities| capabilities.vision_capable)
            })
    }
}

fn mcp_profile_for_session(kind: SessionKind) -> crate::mcp::McpToolProfile {
    match kind {
        SessionKind::Workshop => crate::mcp::McpToolProfile::NoTools,
        SessionKind::Chat => crate::mcp::McpToolProfile::Chat,
        SessionKind::Chapter => crate::mcp::McpToolProfile::Chapter,
    }
}

/// FreeChat supplies the versioned hint on the first ordinary prompt. Keep the
/// MCP fallback when resuming, since an agent may have compacted its history.
pub(super) fn configure_chat_display(servers: &mut serde_json::Value, resume_id: Option<&str>) {
    if resume_id.is_some() {
        return;
    }
    let Some(env) = servers
        .as_array_mut()
        .and_then(|list| list.iter_mut().find(|server| server["name"] == "dawnsight"))
        .and_then(|server| server.get_mut("env"))
        .and_then(serde_json::Value::as_array_mut)
    else {
        return;
    };
    if env.iter().any(|entry| {
        entry["name"] == crate::mcp::TOOL_PROFILE_ENV
            && entry["value"] == crate::mcp::McpToolProfile::Chat.env_value()
    }) {
        env.push(serde_json::json!({
            "name": crate::mcp::HOST_CHAT_DISPLAY_ENV, "value": "1"
        }));
    }
}

/// Installed once at startup; sidecar `session/open` wiring uses it.
pub fn install_session_environment() -> bool {
    super::environment::set_default_environment(Arc::new(AppSessionEnvironment))
}

/// Seed an isolated chapter session with its complete durable scope.
///
/// The MCP server treats the snapshot as the authority for task/attempt/
/// episode ownership. The database path is supplied by the desktop command
/// rather than by Agent arguments.
pub fn write_chapter_task_snapshot(
    cwd: &Path,
    media_path: &Path,
    position_ms: u64,
    duration_ms: u64,
    subtitle_choice_id: Option<&str>,
    chapter_task: ChapterTaskContext,
) -> Result<PathBuf, AcpError> {
    let environment = AppSessionEnvironment;
    let snapshot_path = environment.snapshot_path(cwd, SessionKind::Chapter);
    let library_root = dawnsight_library::discover_library_root_for_media(media_path);
    let indexed = library_root.as_ref().and_then(|root| {
        let index = dawnsight_library::load_library_index(root).ok()??;
        let (file, _group) =
            dawnsight_library::resolve_media_in_index(&index, media_path, root).ok()??;
        Some((file.group_key.clone(), file.season, file.episode))
    });
    let snapshot = DawnsightMcpSnapshot {
        schema_version: crate::mcp::SNAPSHOT_SCHEMA_VERSION,
        anchor: Some(PromptAnchor {
            media_path: media_path.to_string_lossy().into_owned(),
            media_title: None,
            library_root: library_root
                .as_ref()
                .map(|root| root.to_string_lossy().into_owned()),
            group_key: indexed.as_ref().map(|(key, _, _)| key.clone()),
            season: indexed.as_ref().and_then(|(_, season, _)| *season),
            episode: indexed.as_ref().and_then(|(_, _, episode)| *episode),
            position_ms,
            duration_ms: Some(duration_ms),
            sent_at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|duration| duration.as_millis())
                .unwrap_or_default(),
            subtitle_choice_id: subtitle_choice_id
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string),
            transcript_window_radius_sec: None,
            max_spoiler_scope: Some(match chapter_task.spoiler_boundary.trim() {
                "full_series" => "full_series".to_string(),
                "full_media" | "episode" | "up_to_episode" => "up_to_episode".to_string(),
                _ => "up_to_anchor".to_string(),
            }),
        }),
        current_episode: None,
        library: None,
        session: None,
        capabilities: Some(AgentCapabilities {
            vision_capable: true,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: false,
        }),
        online: None,
        updated_at_ms: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_millis())
            .unwrap_or_default(),
    };
    write_scoped_snapshot(&snapshot_path, &snapshot, &chapter_task)
        .map_err(|error| AcpError::internal(Some(&error)))?;
    Ok(snapshot_path)
}

/// Build the next chat prompt snapshot (warm library policy).
/// Converts the ACP prompt context into MCP's own generic input (M7).
pub fn build_prompt_snapshot(
    snapshots: &Mutex<PromptSnapshotState>,
    library: &MediaLibraryService,
    context: Option<&VideoPromptContext>,
    vision_capable: bool,
) -> Result<(DawnsightMcpSnapshot, bool), AcpError> {
    let context = context.map(|context| crate::mcp::McpPromptContext {
        media_path: context.media_path.clone(),
        media_title: context.media_title.clone(),
        position_ms: context.position_ms,
        duration_ms: context.duration_ms,
        subtitle_choice_id: context.subtitle_choice_id.clone(),
        transcript_window_radius_sec: context.transcript_window_radius_sec,
        max_spoiler_scope: None,
    });
    let mut guard = snapshots
        .lock()
        .map_err(|_| AcpError::internal(Some("prompt snapshot mutex poisoned")))?;
    let built = guard
        .next_snapshot(context.as_ref(), library, vision_capable)
        .map_err(|error| AcpError::internal(error.details.as_deref()))?;
    Ok((built.snapshot, built.media_changed))
}

/// Persist the chat prompt snapshot.
pub fn write_prompt_snapshot(
    cwd: &Path,
    snapshot: &DawnsightMcpSnapshot,
) -> Result<PathBuf, AcpError> {
    let path = snapshot_path_for_cwd(cwd);
    write_snapshot(&path, snapshot).map_err(|details| AcpError::internal(Some(&details)))?;
    Ok(path)
}

/// Record session capabilities.
pub fn sync_mcp_capabilities(cwd_hint: Option<&str>, vision_capable: bool) -> Result<(), AcpError> {
    let workspace = super::workspace::resolve_agent_workspace(cwd_hint)?;
    let path = snapshot_path_for_cwd(&workspace);
    sync_snapshot_capabilities(&path, vision_capable)
        .map_err(|details| AcpError::internal(Some(&details)))
}

/// Clear chat snapshot warm state (close / new chat).
pub fn reset_prompt_snapshot_state(snapshots: &Mutex<PromptSnapshotState>) {
    if let Ok(mut guard) = snapshots.lock() {
        guard.reset();
    }
}

#[cfg(test)]
mod server_env_tests {
    use super::*;

    #[test]
    fn only_new_chat_promises_to_deliver_display_guidance() {
        for (kind, resume) in [
            (SessionKind::Chat, None),
            (SessionKind::Chat, Some("existing")),
            (SessionKind::Chapter, None),
            (SessionKind::Workshop, None),
        ] {
            let mut servers =
                AppSessionEnvironment.mcp_servers(Path::new("fixture.json"), kind, None);
            configure_chat_display(&mut servers, resume);
            let mut flags = servers[0]["env"]
                .as_array()
                .expect("env")
                .iter()
                .filter(|entry| entry["name"] == crate::mcp::HOST_CHAT_DISPLAY_ENV);
            if kind == SessionKind::Chat && resume.is_none() {
                assert_eq!(flags.next().expect("host display flag")["value"], "1");
            }
            assert!(flags.next().is_none());
        }
    }

    #[test]
    fn only_chat_can_grant_clip_access() {
        for (kind, allow, expected, profile) in [
            (SessionKind::Chat, true, "1", "chat"),
            (SessionKind::Chat, false, "0", "chat"),
            (SessionKind::Chapter, true, "0", "chapter"),
            (SessionKind::Workshop, true, "0", "no-tools"),
        ] {
            let servers =
                AppSessionEnvironment.mcp_servers(Path::new("fixture.json"), kind, Some(allow));
            let env = servers[0]["env"].as_array().expect("env");
            assert!(env
                .iter()
                .any(|entry| entry["name"] == crate::mcp::TOOL_PROFILE_ENV
                    && entry["value"] == profile));
            let values: Vec<_> = env
                .iter()
                .filter(|entry| entry["name"] == crate::mcp::VIDEO_CLIPS_ENV)
                .filter_map(|entry| entry["value"].as_str())
                .collect();
            assert_eq!(values, vec![expected]);
        }
    }
}
