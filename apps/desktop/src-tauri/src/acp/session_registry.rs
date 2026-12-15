//! Lightweight local registry of ACP sessions owned by Dawnsight.
//!
//! Why this exists:
//! 1. Some ACP agents (such as Antigravity `agy acp`) ignore `session/list.cwd`
//!    or share one global history store across IDE/CLI workspaces. Tracking
//!    which `(profile_id, workspace, session_id)` tuples Dawnsight itself
//!    created or resumed guarantees external coding conversations never leak
//!    into Dawnsight's history sheet.
//! 2. `acp_session_hints` in SQLite keeps only one hint per profile globally.
//!    Switching from Drama A -> Drama B -> Drama A overwrites that single hint.
//!    Keeping `updated_at_ms` + `prompt_revision` per `(profile_id, workspace)`
//!    lets auto-resume pick the exact last Dawnsight session for the current
//!    media folder.
//!
//! Only metadata is stored here — never message transcripts.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::workspace::{default_session_cwd, resolve_agent_workspace, same_workspace};

const REGISTRY_SCHEMA_VERSION: u32 = 1;
const MAX_REGISTRY_RECORDS: usize = 1000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct OwnedSessionRecord {
    pub session_id: String,
    pub profile_id: String,
    pub workspace: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_revision: Option<String>,
    /// Last display hint delivered on a completed free chat turn. Independent of
    /// prompt_revision, which controls compatibility of session restoration.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_revision: Option<String>,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct RegistryFile {
    version: u32,
    #[serde(default)]
    sessions: Vec<OwnedSessionRecord>,
}

pub struct SessionRegistry {
    path: Option<PathBuf>,
    records: Mutex<Vec<OwnedSessionRecord>>,
}

impl SessionRegistry {
    /// Open the persistent default registry under Dawnsight's ACP workspace
    /// root, seeding once from existing `dawnsight.sqlite3` chat snapshots and
    /// hints when the file does not exist yet so pre-upgrade sessions survive.
    pub fn open_default() -> Self {
        let path = default_session_cwd().join("owned-sessions.json");
        let (records, should_persist) = load_or_seed(&path, legacy_database_path().as_deref());
        let registry = Self {
            path: Some(path),
            records: Mutex::new(records),
        };
        if should_persist {
            registry.persist_locked_best_effort();
        }
        registry
    }

    #[cfg(test)]
    pub fn in_memory() -> Self {
        Self {
            path: None,
            records: Mutex::new(Vec::new()),
        }
    }

    #[cfg(test)]
    pub fn open_at(path: PathBuf, legacy_db: Option<&Path>) -> Self {
        let (records, should_persist) = load_or_seed(&path, legacy_db);
        let registry = Self {
            path: Some(path),
            records: Mutex::new(records),
        };
        if should_persist {
            registry.persist_locked_best_effort();
        }
        registry
    }

    /// Record or refresh ownership of a Dawnsight session opened/resumed for
    /// `(profile_id, workspace)`.
    pub fn record(
        &self,
        profile_id: &str,
        workspace: &Path,
        session_id: &str,
        prompt_revision: Option<&str>,
    ) {
        let profile_id = profile_id.trim();
        let session_id = session_id.trim();
        let workspace_str = workspace.to_string_lossy();
        if profile_id.is_empty() || session_id.is_empty() || workspace_str.trim().is_empty() {
            return;
        }
        let Ok(mut guard) = self.records.lock() else {
            return;
        };
        let now = next_monotonic_ms(&guard);
        let revision = prompt_revision
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        if let Some(existing) = guard
            .iter_mut()
            .find(|item| item.profile_id == profile_id && item.session_id == session_id)
        {
            if !same_workspace(&existing.workspace, &workspace_str) {
                existing.display_revision = None;
            }
            existing.workspace = workspace_str.into_owned();
            existing.updated_at_ms = now;
            if revision.is_some() {
                existing.prompt_revision = revision;
            }
        } else {
            guard.push(OwnedSessionRecord {
                session_id: session_id.to_string(),
                profile_id: profile_id.to_string(),
                workspace: workspace_str.into_owned(),
                prompt_revision: revision,
                display_revision: None,
                updated_at_ms: now,
            });
        }
        prune_to_cap(&mut guard);
        self.write_snapshot_best_effort(&guard);
    }

    pub fn needs_display_hint(
        &self,
        profile_id: &str,
        workspace: &Path,
        session_id: &str,
        revision: &str,
    ) -> bool {
        let workspace = workspace.to_string_lossy();
        !self.records.lock().is_ok_and(|records| {
            records.iter().any(|item| {
                item.profile_id == profile_id
                    && item.session_id == session_id
                    && same_workspace(&item.workspace, &workspace)
                    && item.display_revision.as_deref() == Some(revision)
            })
        })
    }

    /// Only acknowledge the hint after a successful, nonempty answer.
    pub fn complete_turn(
        &self,
        profile_id: &str,
        workspace: &Path,
        session_id: &str,
        display_revision: Option<&str>,
    ) {
        let Ok(mut guard) = self.records.lock() else {
            return;
        };
        let now = next_monotonic_ms(&guard);
        let workspace = workspace.to_string_lossy();
        if let Some(item) = guard.iter_mut().find(|item| {
            item.profile_id == profile_id
                && item.session_id == session_id
                && same_workspace(&item.workspace, &workspace)
        }) {
            item.updated_at_ms = now;
            if let Some(revision) = display_revision {
                item.display_revision = Some(revision.to_owned());
            }
            self.write_snapshot_best_effort(&guard);
        }
    }

    /// Remove a deleted or defunct session from ownership tracking.
    pub fn remove(&self, profile_id: Option<&str>, session_id: &str) {
        let session_id = session_id.trim();
        if session_id.is_empty() {
            return;
        }
        let Ok(mut guard) = self.records.lock() else {
            return;
        };
        let before = guard.len();
        guard.retain(|item| {
            if item.session_id != session_id {
                return true;
            }
            match profile_id.map(str::trim).filter(|id| !id.is_empty()) {
                Some(target) => item.profile_id != target,
                None => false,
            }
        });
        if guard.len() != before {
            self.write_snapshot_best_effort(&guard);
        }
    }

    /// Whether `(profile_id, session_id)` is owned by Dawnsight in `workspace`.
    pub fn owns_in_workspace(&self, profile_id: &str, workspace: &Path, session_id: &str) -> bool {
        let profile_id = profile_id.trim();
        let session_id = session_id.trim();
        if profile_id.is_empty() || session_id.is_empty() {
            return false;
        }
        let workspace_str = workspace.to_string_lossy();
        let Ok(guard) = self.records.lock() else {
            return false;
        };
        guard.iter().any(|item| {
            item.profile_id == profile_id
                && item.session_id == session_id
                && same_workspace(&item.workspace, &workspace_str)
        })
    }

    /// Pick the most recently used Dawnsight session for `(profile_id, workspace)`
    /// that satisfies `expected_prompt_revision` (when enforced on auto-resume).
    pub fn latest_for(
        &self,
        profile_id: &str,
        workspace: &Path,
        expected_prompt_revision: Option<&str>,
    ) -> Option<OwnedSessionRecord> {
        let profile_id = profile_id.trim();
        if profile_id.is_empty() {
            return None;
        }
        let workspace_str = workspace.to_string_lossy();
        let guard = self.records.lock().ok()?;
        guard
            .iter()
            .filter(|item| {
                item.profile_id == profile_id && same_workspace(&item.workspace, &workspace_str)
            })
            .filter(|item| match expected_prompt_revision {
                Some(expected) => super::prompt_revision::is_auto_resume_compatible(
                    item.prompt_revision.as_deref(),
                    expected,
                ),
                None => true,
            })
            .max_by_key(|item| item.updated_at_ms)
            .cloned()
    }

    fn persist_locked_best_effort(&self) {
        if let Ok(guard) = self.records.lock() {
            self.write_snapshot_best_effort(&guard);
        }
    }

    fn write_snapshot_best_effort(&self, records: &[OwnedSessionRecord]) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                tracing::warn!(path = %parent.display(), %error, "failed to create session registry dir");
                return;
            }
        }
        let payload = RegistryFile {
            version: REGISTRY_SCHEMA_VERSION,
            sessions: records.to_vec(),
        };
        let Ok(serialized) = serde_json::to_vec_pretty(&payload) else {
            return;
        };
        let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));
        if let Err(error) = std::fs::write(&tmp_path, serialized) {
            tracing::warn!(path = %tmp_path.display(), %error, "failed to write session registry temp file");
            return;
        }
        if let Err(error) = std::fs::rename(&tmp_path, path) {
            // Windows rename fails if destination already exists on older FS;
            // replace best-effort without losing the new file.
            let _ = std::fs::remove_file(path);
            if let Err(retry_error) = std::fs::rename(&tmp_path, path) {
                let _ = std::fs::remove_file(&tmp_path);
                tracing::warn!(
                    path = %path.display(),
                    first_error = %error,
                    %retry_error,
                    "failed to replace session registry file"
                );
            }
        }
    }
}

fn load_or_seed(path: &Path, legacy_db: Option<&Path>) -> (Vec<OwnedSessionRecord>, bool) {
    if path.is_file() {
        match std::fs::read_to_string(path) {
            Ok(raw) => match serde_json::from_str::<RegistryFile>(&raw) {
                Ok(parsed) => {
                    let mut records = parsed.sessions;
                    prune_to_cap(&mut records);
                    return (records, false);
                }
                Err(error) => {
                    tracing::warn!(path = %path.display(), %error, "corrupt session registry; re-seeding");
                }
            },
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "failed to read session registry");
            }
        }
    }
    let seeded = seed_from_legacy_database(legacy_db);
    let has_seeded = !seeded.is_empty();
    (seeded, has_seeded)
}

fn legacy_database_path() -> Option<PathBuf> {
    let base = crate::commands::system::data_dir()?;
    Some(base.join("dawnsight").join("dawnsight.sqlite3"))
}

fn seed_from_legacy_database(db_path: Option<&Path>) -> Vec<OwnedSessionRecord> {
    let Some(path) = db_path.filter(|candidate| candidate.is_file()) else {
        return Vec::new();
    };
    let database = match dawnsight_library::Database::open(path) {
        Ok(db) => db,
        Err(error) => {
            tracing::debug!(details = ?error.details, "skipping legacy chat session seed");
            return Vec::new();
        }
    };
    let rows = match database.list_known_chat_sessions() {
        Ok(rows) => rows,
        Err(error) => {
            tracing::debug!(details = ?error.details, "failed to list legacy chat sessions");
            return Vec::new();
        }
    };
    let mut seeded = Vec::new();
    for row in rows {
        let profile_id = row.profile_id.trim();
        let session_id = row.session_id.trim();
        if profile_id.is_empty() || session_id.is_empty() {
            continue;
        }
        let workspace = if row.cwd.trim().is_empty() {
            match resolve_agent_workspace(None) {
                Ok(dir) => dir.to_string_lossy().into_owned(),
                Err(_) => continue,
            }
        } else {
            match resolve_agent_workspace(Some(&row.cwd)) {
                Ok(dir) => dir.to_string_lossy().into_owned(),
                // Directory may have been removed or moved; preserve raw spelling
                // so a hashed slot still matches if recreated.
                Err(_) => row.cwd.trim().to_string(),
            }
        };
        seeded.push(OwnedSessionRecord {
            session_id: session_id.to_string(),
            profile_id: profile_id.to_string(),
            workspace,
            prompt_revision: row.prompt_revision,
            display_revision: None,
            updated_at_ms: row.updated_at_ms,
        });
    }
    prune_to_cap(&mut seeded);
    seeded
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn next_monotonic_ms(records: &[OwnedSessionRecord]) -> i64 {
    let clock = now_ms();
    let max_existing = records
        .iter()
        .map(|item| item.updated_at_ms)
        .max()
        .unwrap_or(0);
    clock.max(max_existing.saturating_add(1))
}

fn prune_to_cap(records: &mut Vec<OwnedSessionRecord>) {
    if records.len() <= MAX_REGISTRY_RECORDS {
        return;
    }
    records.sort_by_key(|a| std::cmp::Reverse(a.updated_at_ms));
    records.truncate(MAX_REGISTRY_RECORDS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_hint_survives_resume_and_upgrades_without_losing_history() {
        let registry = SessionRegistry::in_memory();
        let ws = Path::new("/tmp/dawnsight-display");
        registry.record("agy", ws, "id", Some("v1.1-abc"));
        let pending = |rev| registry.needs_display_hint("agy", ws, "id", rev);
        assert!(pending("a"));
        registry.complete_turn("agy", ws, "id", None); // shortcut
        assert!(pending("a"));
        registry.complete_turn("agy", ws, "id", Some("a"));
        registry.record("agy", ws, "id", Some("v1.1-abc"));
        registry.complete_turn("agy", ws, "id", None);
        assert!(!pending("a"));
        assert!(pending("b"));
        assert!(registry.needs_display_hint("codex", ws, "id", "a"));
        assert!(registry.needs_display_hint("agy", ws, "other", "a"));
        assert!(registry.needs_display_hint("agy", Path::new("/tmp/other"), "id", "a"));
        assert_eq!(
            registry
                .latest_for("agy", ws, Some("v1.1-def"))
                .map(|r| r.session_id),
            Some("id".into())
        );
    }

    #[test]
    fn tracks_ownership_and_latest_per_profile_and_workspace() {
        let registry = SessionRegistry::in_memory();
        let ws_a = PathBuf::from("/tmp/dawnsight-ws-a");
        let ws_b = PathBuf::from("/tmp/dawnsight-ws-b");

        registry.record("antigravity-cli", &ws_a, "ses_a1", Some("rev-1"));
        registry.record("antigravity-cli", &ws_b, "ses_b1", Some("rev-1"));
        registry.record("antigravity-cli", &ws_a, "ses_a2", Some("rev-2"));
        registry.record("codex", &ws_a, "ses_codex", Some("rev-2"));

        assert!(registry.owns_in_workspace("antigravity-cli", &ws_a, "ses_a1"));
        assert!(registry.owns_in_workspace("antigravity-cli", &ws_a, "ses_a2"));
        assert!(!registry.owns_in_workspace("antigravity-cli", &ws_a, "ses_b1"));
        assert!(!registry.owns_in_workspace("antigravity-cli", &ws_a, "ses_codex"));
        assert!(!registry.owns_in_workspace("antigravity-cli", &ws_a, "foreign_ide_session"));

        assert_eq!(
            registry
                .latest_for("antigravity-cli", &ws_a, Some("rev-2"))
                .map(|r| r.session_id),
            Some("ses_a2".to_string())
        );
        assert_eq!(
            registry
                .latest_for("antigravity-cli", &ws_b, Some("rev-1"))
                .map(|r| r.session_id),
            Some("ses_b1".to_string())
        );
        // Stale prompt revision is filtered out on auto-resume.
        assert!(registry
            .latest_for("antigravity-cli", &ws_b, Some("rev-2"))
            .is_none());

        // Touching an older session promotes it as the latest for that workspace.
        registry.record("antigravity-cli", &ws_a, "ses_a1", Some("rev-2"));
        assert_eq!(
            registry
                .latest_for("antigravity-cli", &ws_a, Some("rev-2"))
                .map(|r| r.session_id),
            Some("ses_a1".to_string())
        );

        // Removing a deleted session revokes ownership and drops it from auto-resume.
        registry.remove(Some("antigravity-cli"), "ses_a1");
        assert!(!registry.owns_in_workspace("antigravity-cli", &ws_a, "ses_a1"));
        assert_eq!(
            registry
                .latest_for("antigravity-cli", &ws_a, Some("rev-2"))
                .map(|r| r.session_id),
            Some("ses_a2".to_string())
        );
    }

    #[test]
    fn persists_to_disk_and_seeds_from_legacy_sqlite_once() {
        let dir = std::env::temp_dir().join(format!(
            "dawnsight-session-registry-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let media_dir = dir.join("drama-a");
        std::fs::create_dir_all(&media_dir).expect("mkdir media");
        let resolved_ws = resolve_agent_workspace(media_dir.to_str()).expect("resolve ws");

        let db_path = dir.join("dawnsight.sqlite3");
        let db = dawnsight_library::Database::open(&db_path).expect("open db");
        db.snapshot_upsert(
            "antigravity-cli",
            "legacy_snap_1",
            media_dir.to_str(),
            "draft",
            "[]",
        )
        .expect("seed snapshot");
        db.hint_upsert(
            "antigravity-cli",
            "legacy_hint_1",
            &resolved_ws.to_string_lossy(),
            Some("rev-legacy"),
        )
        .expect("seed hint");
        drop(db);

        let reg_path = dir.join("owned-sessions.json");
        let first = SessionRegistry::open_at(reg_path.clone(), Some(&db_path));
        assert!(first.owns_in_workspace("antigravity-cli", &resolved_ws, "legacy_snap_1"));
        assert!(first.owns_in_workspace("antigravity-cli", &resolved_ws, "legacy_hint_1"));
        assert!(reg_path.is_file());

        first.record(
            "antigravity-cli",
            &resolved_ws,
            "new_ses_1",
            Some("rev-new"),
        );
        first.complete_turn("antigravity-cli", &resolved_ws, "new_ses_1", Some("a"));
        drop(first);

        let reopened = SessionRegistry::open_at(reg_path, Some(&db_path));
        assert!(reopened.owns_in_workspace("antigravity-cli", &resolved_ws, "new_ses_1"));
        assert!(!reopened.needs_display_hint("antigravity-cli", &resolved_ws, "new_ses_1", "a"));
        assert!(reopened.needs_display_hint("antigravity-cli", &resolved_ws, "legacy_snap_1", "a"));
        assert!(reopened.owns_in_workspace("antigravity-cli", &resolved_ws, "legacy_snap_1"));
        assert_eq!(
            reopened
                .latest_for("antigravity-cli", &resolved_ws, Some("rev-new"))
                .map(|r| r.session_id),
            Some("new_ses_1".to_string())
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
