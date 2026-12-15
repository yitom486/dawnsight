//! Deterministic revision fingerprint for compiled-in system and task prompts.
//!
//! System/task instructions are compiled into the binary and non-editable by
//! users. The fingerprint tracks changes, while compatible contract versions
//! retain history. Free chat display guidance is refreshed independently.

use std::sync::OnceLock;

use dawnsight_ai::prompts::{PromptVersion, TaskId, PROMPT_REPOSITORY_VERSION};
use dawnsight_mcp::{mcp_instructions_for_scope, McpToolProfile};
use sha2::{Digest, Sha256};

static CURRENT_SYSTEM_PROMPT_REVISION: OnceLock<String> = OnceLock::new();

pub fn display_revision() -> &'static str {
    static REVISION: OnceLock<String> = OnceLock::new();
    REVISION.get_or_init(|| {
        let text = dawnsight_mcp::CHAT_GENUI_GUIDANCE.replace("\r\n", "\n");
        format!("{:x}", Sha256::digest(text.as_bytes()))
    })
}

/// Stable fingerprint for the current binary's compiled system & task prompts.
pub fn current_system_prompt_revision() -> &'static str {
    CURRENT_SYSTEM_PROMPT_REVISION
        .get_or_init(compute_current_revision)
        .as_str()
}

/// Whether a saved session's `prompt_revision` is compatible with auto-resume
/// under `expected_revision`.
///
/// Minor wording or MCP tool description tweaks within the same breaking
/// `PROMPT_REPOSITORY_VERSION` (e.g. `v1.1-aaaa` -> `v1.1-bbbb`) keep ongoing
/// drama conversations resumable across app upgrades, while legacy (`None`)
/// or major contract version bumps (`v1.0-*` vs `v1.1-*`) still reset cleanly.
fn contract_version_prefix(revision: &str) -> Option<&str> {
    let (prefix, hash) = revision.split_once('-')?;
    let digits = prefix.strip_prefix('v')?;
    if !digits.is_empty()
        && digits.as_bytes()[0].is_ascii_digit()
        && !hash.is_empty()
        && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        Some(prefix)
    } else {
        None
    }
}

pub fn is_auto_resume_compatible(saved_revision: Option<&str>, expected_revision: &str) -> bool {
    let Some(saved) = saved_revision.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let expected = expected_revision.trim();
    if saved == expected {
        return true;
    }
    match (
        contract_version_prefix(saved),
        contract_version_prefix(expected),
    ) {
        (Some(saved_ver), Some(expected_ver)) => saved_ver == expected_ver,
        _ => false,
    }
}

fn compute_current_revision() -> String {
    let mut parts: Vec<String> = Vec::new();
    for task_id in TaskId::ALL {
        let def = task_id.definition();
        parts.push(format!(
            "task:{}\0ver:{}\0role:{}\0obj:{}\0eb:{}\0contract:{}\0skel:{}\0rules:{}\0slots:{}",
            def.task_id.as_str(),
            def.version,
            def.role,
            def.objective,
            def.evidence_boundary,
            def.output_contract_version,
            def.output_skeleton.unwrap_or(""),
            def.task_rules,
            def.dynamic_slots.join(","),
        ));
    }
    for (label, profile, chapter_task, workshop) in [
        ("mcp:chat", McpToolProfile::Chat, false, false),
        ("mcp:chat-chapter", McpToolProfile::Chat, true, false),
        ("mcp:chat-workshop", McpToolProfile::Chat, false, true),
        (
            "mcp:subtitle-workshop",
            McpToolProfile::SubtitleWorkshop,
            false,
            true,
        ),
    ] {
        let instructions =
            mcp_instructions_for_scope(profile, chapter_task, workshop).unwrap_or_default();
        parts.push(format!("{label}\0{instructions}"));
    }
    compute_revision(PROMPT_REPOSITORY_VERSION, &parts)
}

fn compute_revision(version: PromptVersion, parts: &[String]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!("prompt_repo:{version}\0").as_bytes());
    for part in parts {
        hasher.update(part.as_bytes());
        hasher.update([0_u8]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        hex.push_str(&format!("{byte:02x}"));
    }
    format!("v{version}-{hex}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_revision_is_deterministic_and_version_prefixed() {
        let first = current_system_prompt_revision();
        let second = current_system_prompt_revision();
        assert_eq!(first, second);
        let expected_prefix = format!("v{PROMPT_REPOSITORY_VERSION}-");
        assert!(
            first.starts_with(&expected_prefix),
            "revision {first} should start with {expected_prefix}"
        );
        assert_eq!(first.len(), expected_prefix.len() + 16);
    }

    #[test]
    fn auto_resume_compatible_survives_minor_wording_tweaks_but_resets_major_bumps() {
        assert!(is_auto_resume_compatible(
            Some("v1.1-0123456789abcdef"),
            "v1.1-fedcba9876543210"
        ));
        assert!(!is_auto_resume_compatible(None, "v1.1-fedcba9876543210"));
        assert!(!is_auto_resume_compatible(
            Some("v1.0-0123456789abcdef"),
            "v1.1-fedcba9876543210"
        ));
        assert!(!is_auto_resume_compatible(Some("rev-1"), "rev-2"));
        assert!(is_auto_resume_compatible(Some("rev-2"), "rev-2"));
    }

    #[test]
    fn revision_changes_when_any_prompt_input_changes() {
        let base = compute_revision(
            PROMPT_REPOSITORY_VERSION,
            &["task:a\0rules".to_string(), "mcp:chat\0inst".to_string()],
        );
        let changed_task = compute_revision(
            PROMPT_REPOSITORY_VERSION,
            &["task:a\0rules v2".to_string(), "mcp:chat\0inst".to_string()],
        );
        let changed_mcp = compute_revision(
            PROMPT_REPOSITORY_VERSION,
            &["task:a\0rules".to_string(), "mcp:chat\0inst v2".to_string()],
        );
        assert_ne!(base, changed_task);
        assert_ne!(base, changed_mcp);
    }
}
