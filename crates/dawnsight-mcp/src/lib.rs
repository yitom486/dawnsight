//! Dawnsight MCP server, snapshot, and tools (library crate).
//!
//! Tool provider for agents; never manages ACP sessions. Tool visibility is
//! governed by [`policy::McpToolProfile`]/[`policy::ToolPolicy`].

mod build;
mod evidence;
mod executor;
mod policy;
pub mod replay;
mod server;
mod snapshot;
mod tools;

pub use build::{McpPromptContext, PromptSnapshotState, SnapshotBuildResult};
pub use policy::{tool_profile_from_env, McpToolProfile, ToolPolicy, TOOL_PROFILE_ENV};
pub use server::mcp_instructions_for_scope;

/// One source for MCP discovery and the per-session ACP compatibility hint.
pub const CHAT_GENUI_GUIDANCE: &str = include_str!("chat_genui.md");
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
