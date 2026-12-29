//! Dawnsight MCP server, snapshot, and tools (library crate).
//!
//! Tool provider for agents; never manages ACP sessions. Tool visibility is
//! governed by [`policy::McpToolProfile`]/[`policy::ToolPolicy`].

mod build;
pub mod control;
mod evidence;
mod evidence_scope;
pub use evidence_scope::{ChatSpoilerPreset, EvidenceScope};
mod executor;
mod policy;
pub mod replay;
mod server;
mod snapshot;
mod tools;

pub use build::{McpPromptContext, PromptSnapshotState, SnapshotBuildResult};
pub use policy::{tool_profile_from_env, McpToolProfile, ToolPolicy, TOOL_PROFILE_ENV};
pub use server::mcp_instructions_for_scope;

/// A short, versioned opt-in notice. Card templates live behind the chat guide tool.
pub const CHAT_GENUI_GUIDANCE: &str = include_str!("chat_genui.md");

/// Set to `1` by a chat host that supplies the display guidance in its prompt.
pub const HOST_CHAT_DISPLAY_ENV: &str = "DAWNSIGHT_MCP_HOST_CHAT_DISPLAY";

pub use snapshot::{
    read_chapter_task_context, read_snapshot, snapshot_path_for_cwd, sync_snapshot_capabilities,
    write_chapter_task_snapshot, write_snapshot, AgentCapabilities, ChapterTaskContext,
    CurrentEpisodeLite, DawnsightMcpSnapshot, OnlineMediaSnapshot, PromptAnchor, SessionPolicy,
    CONTEXT_FILE_ENV, LIBRARY_WARM_EVERY, SNAPSHOT_RELATIVE_PATH, SNAPSHOT_SCHEMA_VERSION,
};

use std::path::Path;

use serde_json::{json, Value};

/// Spawn args for the in-process Dawnsight MCP stdio server.
pub const MCP_SUBCOMMAND: &str = "--dawnsight-mcp";

/// Optional append-only diagnostic log path supplied by the desktop host.
///
/// MCP runs as a child of the Agent harness, so its stderr is not guaranteed
/// to reach Dawnsight's tracing subscriber. Diagnostics go to this file when
/// the host provides it; stderr is opt-in via [`TIMING_STDERR_ENV`].
pub const DIAGNOSTIC_LOG_ENV: &str = "DAWNSIGHT_MCP_DIAGNOSTIC_LOG";

/// Set to `1` / `true` to also print `[dawnsight-mcp-timing]` lines to stderr
/// (direct stdio probes). Off by default: the Agent harness owns this stderr
/// and would otherwise collect a line for every `tools/list` / `tools/call`.
pub const TIMING_STDERR_ENV: &str = "DAWNSIGHT_MCP_TIMING_STDERR";

/// Per-MCP-child correlation id supplied by the desktop ACP host.
///
/// This lets the host's `session/new|resume` registration log be matched to
/// the child process that later emits `initialize` and `tools/list` events.
pub const DIAGNOSTIC_ID_ENV: &str = "DAWNSIGHT_MCP_DIAGNOSTIC_ID";

pub fn run_if_invoked() -> bool {
    if std::env::args().any(|arg| arg == MCP_SUBCOMMAND) {
        if let Err(error) = server::run_stdio_server() {
            eprintln!("dawnsight mcp server failed: {error}");
            std::process::exit(1);
        }
        std::process::exit(0);
    }
    false
}

/// Host authorization for sending bounded audiovisual clips to a capable adapter.
pub const VIDEO_CLIPS_ENV: &str = "DAWNSIGHT_ALLOW_VIDEO_CLIPS";

/// Trusted SQLite database path supplied by the desktop host for incremental
/// cross-episode subtitle FTS5 indexing and structured story memory.
pub const DATABASE_PATH_ENV: &str = "DAWNSIGHT_MCP_DATABASE_PATH";

/// Forward the parent process's dynamic library search path on Linux/macOS so
/// `--dawnsight-mcp` child processes can still load bundled `libmpv` even when
/// an Agent harness sanitizes its MCP subprocess environment.
pub fn append_loader_library_path(env: &mut Vec<Value>) {
    #[cfg(target_os = "linux")]
    if let Some(value) = std::env::var_os("LD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
        env.push(json!({
            "name": "LD_LIBRARY_PATH",
            "value": value.to_string_lossy(),
        }));
    }
    #[cfg(target_os = "macos")]
    if let Some(value) = std::env::var_os("DYLD_LIBRARY_PATH").filter(|v| !v.is_empty()) {
        env.push(json!({
            "name": "DYLD_LIBRARY_PATH",
            "value": value.to_string_lossy(),
        }));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = env;
}

pub fn dawnsight_mcp_server_entry(snapshot_path: &Path) -> Value {
    let executable = std::env::current_exe()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| "dawnsight".into());
    let mut env = vec![json!({
        "name": CONTEXT_FILE_ENV,
        "value": snapshot_path.to_string_lossy(),
    })];
    if std::env::var(VIDEO_CLIPS_ENV).as_deref() == Ok("1") {
        env.push(json!({"name": VIDEO_CLIPS_ENV, "value": "1"}));
    }
    if let Some(resource_dir) = std::env::var_os(dawnsight_media::tools::RESOURCE_DIR_ENV) {
        env.push(json!({
            "name": dawnsight_media::tools::RESOURCE_DIR_ENV,
            "value": resource_dir.to_string_lossy(),
        }));
    }
    append_loader_library_path(&mut env);
    json!({
        "name": "dawnsight",
        "command": executable,
        "args": [MCP_SUBCOMMAND],
        "env": env
    })
}

pub fn dawnsight_mcp_servers(snapshot_path: &Path) -> Value {
    json!([dawnsight_mcp_server_entry(snapshot_path)])
}
