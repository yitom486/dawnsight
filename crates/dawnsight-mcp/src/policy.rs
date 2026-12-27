//! Explicit MCP tool profiles (M6).
//!
//! Previously the tool set was driven only by scattered snapshot capability
//! booleans, and `tools/call` trusted whatever name the client sent.
//! Now [`McpToolProfile`]/[`ToolPolicy`] own the central tool directory:
//! `tools/list` advertises it and `tools/call` enforces it, so a hand-written
//! name for an unauthorized tool is rejected instead of executed.
//!
//! Snapshot booleans still describe a Chat session (`AgentCapabilities`);
//! profiles decide which slice of the directory applies. Tool JSON schemas
//! and handler logic are unchanged.

use super::snapshot::DawnsightMcpSnapshot;
use super::tools::{subtitle_workshop_enabled, video_annotations_enabled, vision_capable};

// Canonical tool identities live in `dawnsight-core` (transport-free); this
// module keeps the MCP-side re-export so existing `policy::TOOL_*` paths and
// `tools/list` order stay byte-identical.
pub use dawnsight_core::tool_contract::{
    TOOL_AUDIO_MARKS, TOOL_CAPTURE_AUDIO_CLIP, TOOL_CAPTURE_FRAMES, TOOL_CAPTURE_VIDEO_CLIP,
    TOOL_COLLECT_CHAPTER_EVIDENCE, TOOL_DISPLAY_GUIDE, TOOL_ENTITY_TIMELINE, TOOL_EPISODE_INDEX,
    TOOL_EPISODE_TRANSCRIPT, TOOL_LIBRARY_CONTEXT, TOOL_PLAYBACK_CONTEXT, TOOL_PROPOSE_ANNOTATION,
    TOOL_QUERY_STORY, TOOL_RECORD_STORY_MEMORY, TOOL_SEARCH_TRANSCRIPT, TOOL_SEARCH_WATCHED,
    TOOL_SEEK_PLAYBACK, TOOL_SUBTITLE_CUES, TOOL_TRANSCRIPT_WINDOW, TOOL_WATCHED_CONTEXT,
    TOOL_WATCHED_FRAME, TOOL_WRITE_SUBTITLE_TRACK,
};

/// Env var carrying the profile into the MCP server process.
pub const TOOL_PROFILE_ENV: &str = "DAWNSIGHT_MCP_TOOL_PROFILE";

/// Which tool set an agent session/task may see and call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum McpToolProfile {
    /// Long-lived chat session: existing capabilities (default).
    #[default]
    Chat,
    /// Requires a trusted chapter snapshot, even if the file is replaced mid-session.
    Chapter,
    /// Private, filtered dialogue for a single question.
    Watched,
    /// Single private question with explicit frame consent.
    WatchedVisual,
    /// Subtitle workshop entry: subtitle read/write tools only.
    SubtitleWorkshop,
    /// Constrained metadata task: no Dawnsight MCP tools by default.
    MetadataResolver,
    /// Explicitly tool-free session/task.
    NoTools,
}

impl McpToolProfile {
    pub fn env_value(&self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Chapter => "chapter",
            Self::WatchedVisual => "watched-visual",
            Self::Watched => "watched",
            Self::SubtitleWorkshop => "subtitle-workshop",
            Self::MetadataResolver => "metadata-resolver",
            Self::NoTools => "no-tools",
        }
    }

    pub fn from_env_value(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "chapter" => Self::Chapter,
            "watched-visual" => Self::WatchedVisual,
            "watched" => Self::Watched,
            "subtitle-workshop" | "subtitle_workshop" | "workshop" => Self::SubtitleWorkshop,
            "metadata-resolver" | "metadata_resolver" | "resolver" => Self::MetadataResolver,
            "no-tools" | "no_tools" | "notools" | "none" => Self::NoTools,
            _ => Self::Chat,
        }
    }
}

/// Host authorization for sending bounded local audio clips in main chat.
pub(crate) fn audio_clips_allowed(
    profile: McpToolProfile,
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: bool,
) -> bool {
    profile == McpToolProfile::Chat
        && !chapter_task
        && snapshot.online.is_none()
        && std::env::var(crate::VIDEO_CLIPS_ENV).as_deref() == Ok("1")
}

/// Client capability metadata selects representation only; it cannot grant access.
pub(crate) fn video_clips_allowed(
    profile: McpToolProfile,
    snapshot: &DawnsightMcpSnapshot,
    chapter_task: bool,
) -> bool {
    audio_clips_allowed(profile, snapshot, chapter_task) && vision_capable(snapshot)
}

/// Resolve the serving profile from the process environment.
/// Unset or unknown values fall back to [`McpToolProfile::Chat`],
/// preserving pre-policy behavior.
pub fn tool_profile_from_env() -> McpToolProfile {
    McpToolProfile::from_env_value(&std::env::var(TOOL_PROFILE_ENV).unwrap_or_default())
}

// Central tool directory (canonical names in `dawnsight-core`; `tool_json` in
// `server.rs` and the `handle_tool_call` dispatch in `tools.rs` consume them).
/// Tools visible under `profile`, in `tools/list` order.
pub fn allowed_tool_names(
    profile: McpToolProfile,
    snapshot: &DawnsightMcpSnapshot,
) -> Vec<&'static str> {
    allowed_tool_names_for_chapter_task(profile, snapshot, false)
}

pub fn allowed_tool_names_for_chapter_task(
    profile: McpToolProfile,
    snapshot: &DawnsightMcpSnapshot,
    chapter_task_enabled: bool,
) -> Vec<&'static str> {
    let media_clips_enabled = std::env::var(crate::VIDEO_CLIPS_ENV).as_deref() == Ok("1");
    allowed_tool_names_for_scope(profile, snapshot, chapter_task_enabled, media_clips_enabled)
}

pub fn allowed_tool_names_for_scope(
    profile: McpToolProfile,
    snapshot: &DawnsightMcpSnapshot,
    chapter_task_enabled: bool,
    media_clips_enabled: bool,
) -> Vec<&'static str> {
    match profile {
        McpToolProfile::MetadataResolver | McpToolProfile::NoTools => Vec::new(),
        McpToolProfile::WatchedVisual => vec![
            TOOL_SEARCH_WATCHED,
            TOOL_WATCHED_CONTEXT,
            TOOL_WATCHED_FRAME,
        ],
        McpToolProfile::Watched => vec![TOOL_SEARCH_WATCHED, TOOL_WATCHED_CONTEXT],
        McpToolProfile::SubtitleWorkshop => {
            vec![TOOL_SUBTITLE_CUES, TOOL_WRITE_SUBTITLE_TRACK]
        }
        // Legacy hosts sent "chat" for chapter jobs. Restrict them as well.
        McpToolProfile::Chat | McpToolProfile::Chapter if chapter_task_enabled => {
            dawnsight_core::tool_contract::CHAPTER_TASK_TOOLS.to_vec()
        }
        McpToolProfile::Chapter => Vec::new(),
        McpToolProfile::Chat => {
            let mut tools = vec![
                TOOL_PLAYBACK_CONTEXT,
                TOOL_SEEK_PLAYBACK,
                TOOL_LIBRARY_CONTEXT,
                TOOL_EPISODE_INDEX,
                TOOL_ENTITY_TIMELINE,
                TOOL_TRANSCRIPT_WINDOW,
                TOOL_SEARCH_TRANSCRIPT,
                TOOL_COLLECT_CHAPTER_EVIDENCE,
                TOOL_EPISODE_TRANSCRIPT,
                TOOL_AUDIO_MARKS,
                TOOL_QUERY_STORY,
                TOOL_RECORD_STORY_MEMORY,
            ];
            if subtitle_workshop_enabled(snapshot) {
                tools.push(TOOL_SUBTITLE_CUES);
                tools.push(TOOL_WRITE_SUBTITLE_TRACK);
            }
            if vision_capable(snapshot) {
                tools.push(TOOL_CAPTURE_FRAMES);
            }
            if media_clips_enabled && snapshot.online.is_none() {
                if vision_capable(snapshot) {
                    tools.push(TOOL_CAPTURE_VIDEO_CLIP);
                }
                tools.push(TOOL_CAPTURE_AUDIO_CLIP);
            }
            if video_annotations_enabled(snapshot) {
                tools.push(TOOL_PROPOSE_ANNOTATION);
            }
            tools.push(TOOL_DISPLAY_GUIDE);
            tools
        }
    }
}

fn is_known_tool(name: &str) -> bool {
    dawnsight_core::tool_contract::is_known_tool(name)
}

/// Policy wrapper used by both `tools/list` and `tools/call`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolPolicy {
    pub profile: McpToolProfile,
    pub chapter_task_enabled: bool,
    host_clip_consent: Option<bool>,
}

impl ToolPolicy {
    pub fn new(profile: McpToolProfile) -> Self {
        Self {
            profile,
            chapter_task_enabled: false,
            host_clip_consent: None,
        }
    }

    pub(crate) fn for_snapshot(profile: McpToolProfile, chapter_task: bool) -> Self {
        if chapter_task && profile == McpToolProfile::Chat {
            // Older desktop builds sent the chat profile for chapter tasks.
            Self::for_chapter_task(McpToolProfile::Chapter)
        } else if chapter_task {
            Self::for_chapter_task(profile)
        } else {
            Self::new(profile)
        }
    }

    pub fn for_chapter_task(profile: McpToolProfile) -> Self {
        Self {
            profile,
            chapter_task_enabled: true,
            host_clip_consent: None,
        }
    }

    // In-process desktop capture has no per-session MCP child environment.
    pub(crate) fn visual_chat(allow_clips: bool) -> Self {
        Self {
            host_clip_consent: Some(allow_clips),
            ..Self::new(McpToolProfile::Chat)
        }
    }

    pub fn tools(&self, snapshot: &DawnsightMcpSnapshot) -> Vec<&'static str> {
        if let Some(enabled) = self.host_clip_consent {
            return allowed_tool_names_for_scope(
                self.profile,
                snapshot,
                self.chapter_task_enabled,
                enabled,
            );
        }
        if self.chapter_task_enabled {
            allowed_tool_names_for_chapter_task(self.profile, snapshot, true)
        } else {
            allowed_tool_names(self.profile, snapshot)
        }
    }

    /// Authorize one `tools/call`. Unknown names keep the historical
    /// `Unknown tool` error; known-but-unauthorized names are rejected.
    pub fn check(&self, snapshot: &DawnsightMcpSnapshot, name: &str) -> Result<(), String> {
        if self.tools(snapshot).contains(&name) {
            return Ok(());
        }
        if is_known_tool(name) {
            return Err("该工具未对当前任务开放".to_string());
        }
        Err(format!("Unknown tool: {name}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{AgentCapabilities, DawnsightMcpSnapshot, SNAPSHOT_SCHEMA_VERSION};
    use dawnsight_core::tool_contract::{
        TOOL_CAPTURE_CHAPTER_EVIDENCE, TOOL_CREATE_CHAPTER_OUTLINE, TOOL_FINALIZE_CHAPTER_TASK,
        TOOL_UPDATE_CHAPTER_DRAFT,
    };

    fn snapshot_with(vision: bool, workshop: bool, annotations: bool) -> DawnsightMcpSnapshot {
        DawnsightMcpSnapshot {
            schema_version: SNAPSHOT_SCHEMA_VERSION,
            anchor: None,
            current_episode: None,
            library: None,
            session: None,
            capabilities: Some(AgentCapabilities {
                vision_capable: vision,
                subtitle_workshop_enabled: workshop,
                video_annotations_enabled: annotations,
            }),
            online: None,
            updated_at_ms: 0,
        }
    }

    #[test]
    fn profile_parses_env_values_with_chat_default() {
        assert_eq!(McpToolProfile::from_env_value("chat"), McpToolProfile::Chat);
        assert_eq!(
            McpToolProfile::from_env_value("subtitle-workshop"),
            McpToolProfile::SubtitleWorkshop
        );
        assert_eq!(
            McpToolProfile::from_env_value("metadata-resolver"),
            McpToolProfile::MetadataResolver
        );
        assert_eq!(
            McpToolProfile::from_env_value("no-tools"),
            McpToolProfile::NoTools
        );
        assert_eq!(McpToolProfile::from_env_value(""), McpToolProfile::Chat);
        assert_eq!(
            McpToolProfile::from_env_value("something-new"),
            McpToolProfile::Chat
        );
    }

    #[test]
    fn chat_keeps_existing_capability_behavior() {
        let plain = snapshot_with(false, false, true);
        let names = allowed_tool_names(McpToolProfile::Chat, &plain);
        assert_eq!(
            names,
            vec![
                TOOL_PLAYBACK_CONTEXT,
                TOOL_SEEK_PLAYBACK,
                TOOL_LIBRARY_CONTEXT,
                TOOL_EPISODE_INDEX,
                TOOL_ENTITY_TIMELINE,
                TOOL_TRANSCRIPT_WINDOW,
                TOOL_SEARCH_TRANSCRIPT,
                TOOL_COLLECT_CHAPTER_EVIDENCE,
                TOOL_EPISODE_TRANSCRIPT,
                TOOL_AUDIO_MARKS,
                TOOL_QUERY_STORY,
                TOOL_RECORD_STORY_MEMORY,
                TOOL_PROPOSE_ANNOTATION,
                TOOL_DISPLAY_GUIDE,
            ]
        );
        let full = snapshot_with(true, true, true);
        let names = allowed_tool_names(McpToolProfile::Chat, &full);
        assert!(names.contains(&TOOL_SUBTITLE_CUES));
        assert!(names.contains(&TOOL_WRITE_SUBTITLE_TRACK));
        assert!(names.contains(&TOOL_CAPTURE_FRAMES));
    }

    #[test]
    fn display_guide_is_only_available_in_ordinary_chat() {
        let snapshot = DawnsightMcpSnapshot::empty();
        let chat = ToolPolicy::new(McpToolProfile::Chat);
        assert!(chat.check(&snapshot, TOOL_DISPLAY_GUIDE).is_ok());
        for policy in [
            ToolPolicy::for_snapshot(McpToolProfile::Chat, true),
            ToolPolicy::new(McpToolProfile::Chapter),
            ToolPolicy::for_chapter_task(McpToolProfile::Chapter),
            ToolPolicy::new(McpToolProfile::Watched),
            ToolPolicy::new(McpToolProfile::WatchedVisual),
            ToolPolicy::new(McpToolProfile::SubtitleWorkshop),
            ToolPolicy::new(McpToolProfile::MetadataResolver),
            ToolPolicy::new(McpToolProfile::NoTools),
        ] {
            assert!(!policy.tools(&snapshot).contains(&TOOL_DISPLAY_GUIDE));
            assert_eq!(
                policy.check(&snapshot, TOOL_DISPLAY_GUIDE),
                Err("该工具未对当前任务开放".to_owned())
            );
        }
    }

    #[test]
    fn chapter_tools_require_the_explicit_task_scope() {
        let snapshot = snapshot_with(true, true, true);
        let ordinary = allowed_tool_names(McpToolProfile::Chat, &snapshot);
        assert!(!ordinary.contains(&TOOL_CREATE_CHAPTER_OUTLINE));
        let scoped = allowed_tool_names_for_chapter_task(McpToolProfile::Chat, &snapshot, true);
        assert_eq!(scoped, dawnsight_core::tool_contract::CHAPTER_TASK_TOOLS);
        assert_eq!(
            McpToolProfile::from_env_value("chapter"),
            McpToolProfile::Chapter
        );
        assert_eq!(
            ToolPolicy::for_chapter_task(McpToolProfile::Chapter).tools(&snapshot),
            scoped
        );
        assert!(ToolPolicy::new(McpToolProfile::Chapter)
            .tools(&snapshot)
            .is_empty());
        assert!(scoped.contains(&TOOL_CREATE_CHAPTER_OUTLINE));
        assert!(scoped.contains(&TOOL_CAPTURE_CHAPTER_EVIDENCE));
        assert!(scoped.contains(&TOOL_UPDATE_CHAPTER_DRAFT));
        assert!(scoped.contains(&TOOL_FINALIZE_CHAPTER_TASK));
        assert!(
            allowed_tool_names_for_chapter_task(McpToolProfile::NoTools, &snapshot, true)
                .is_empty()
        );
    }

    #[test]
    fn workshop_lists_only_subtitle_tools() {
        let snapshot = snapshot_with(true, true, true);
        assert_eq!(
            allowed_tool_names(McpToolProfile::SubtitleWorkshop, &snapshot),
            vec![TOOL_SUBTITLE_CUES, TOOL_WRITE_SUBTITLE_TRACK]
        );
    }

    #[test]
    fn resolver_and_no_tools_list_nothing() {
        let snapshot = snapshot_with(true, true, true);
        assert!(allowed_tool_names(McpToolProfile::MetadataResolver, &snapshot).is_empty());
        assert!(allowed_tool_names(McpToolProfile::NoTools, &snapshot).is_empty());
    }

    #[test]
    fn unauthorized_call_is_rejected() {
        let snapshot = snapshot_with(false, false, true);
        let chat = ToolPolicy::new(McpToolProfile::Chat);
        assert!(chat.check(&snapshot, TOOL_TRANSCRIPT_WINDOW).is_ok());
        // Hand-written workshop name on a non-workshop snapshot.
        assert!(chat.check(&snapshot, TOOL_WRITE_SUBTITLE_TRACK).is_err());
        // Vision-gated tool without vision.
        assert!(chat.check(&snapshot, TOOL_CAPTURE_FRAMES).is_err());
        let none = ToolPolicy::new(McpToolProfile::NoTools);
        assert!(none.check(&snapshot, TOOL_PLAYBACK_CONTEXT).is_err());
        for name in [
            TOOL_SEARCH_TRANSCRIPT,
            TOOL_COLLECT_CHAPTER_EVIDENCE,
            TOOL_QUERY_STORY,
            TOOL_RECORD_STORY_MEMORY,
        ] {
            assert!(chat.check(&snapshot, name).is_ok());
            assert!(none.check(&snapshot, name).is_err());
            assert!(ToolPolicy::new(McpToolProfile::SubtitleWorkshop)
                .check(&snapshot, name)
                .is_err());
        }
        // Unknown names keep the historical error.
        let err = none
            .check(&snapshot, "dawnsight_do_anything")
            .expect_err("unknown");
        assert!(err.contains("Unknown tool"));
    }
}
