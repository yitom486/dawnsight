//! App-provided session environment for ACP spawn paths.
//!
//! App-side ACP assembly never touches the Dawnsight MCP snapshot or file library
//! directly. The app installs one [`SessionEnvironment`] at startup; all
//! `session/new|resume` wiring and snapshot capability IO go through it.
//! Chat snapshot build/write/reset live in the app adapter instead.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use serde_json::Value;

use super::error::AcpError;
use super::model::SessionKind;

/// Generalized MCP/session surroundings, implemented once by the app.
pub trait SessionEnvironment: Send + Sync + 'static {
    /// Snapshot file location for a session cwd.
    fn snapshot_path(&self, cwd: &Path, kind: SessionKind) -> PathBuf;
    /// Record session capabilities (e.g. vision) into the snapshot file.
    fn sync_snapshot(&self, snapshot_path: &Path, vision_capable: bool) -> Result<(), String>;
    /// Generalized MCP server spec for `session/new|resume`.
    /// Select the MCP server profile by the explicit session purpose. The
    /// host owns the mapping from session kind to its tool policy.
    fn mcp_servers(
        &self,
        snapshot_path: &Path,
        kind: SessionKind,
        allow_video_clips: Option<bool>,
    ) -> Value;
    /// Vision flag previously recorded for a workspace, if any.
    fn snapshot_vision_capable(&self, workspace: &Path) -> Option<bool>;
}

static DEFAULT_ENVIRONMENT: OnceLock<Arc<dyn SessionEnvironment>> = OnceLock::new();

/// Called once by the app at startup. Later calls keep the first install.
pub fn set_default_environment(env: Arc<dyn SessionEnvironment>) -> bool {
    DEFAULT_ENVIRONMENT.set(env).is_ok()
}

pub(crate) fn session_env() -> Result<Arc<dyn SessionEnvironment>, AcpError> {
    DEFAULT_ENVIRONMENT
        .get()
        .cloned()
        .ok_or_else(|| AcpError::internal(Some("ACP session environment is not configured")))
}
