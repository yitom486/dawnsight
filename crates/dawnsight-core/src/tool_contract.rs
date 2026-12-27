//! Canonical agent-tool contract, transport-free (Step 8).
//!
//! Identity, argument bounds, and stable result/error boundaries for Dawnsight's
//! agent tools. Deliberately dependency-free (`std` only): no MCP transport,
//! no JSON-RPC types, no snapshot IO, and no Cookie / signed-URL / absolute
//! path / CLI / stderr material. User-facing wording stays owned by each
//! domain (see [`crate::media_source`]); this module only fixes machine
//! boundaries so a future non-MCP caller gets byte-identical behavior.
//!
//! MCP (`dawnsight-mcp`) consumes this module for dispatch, arg clamping, and
//! `tools/list` parity. Transport envelopes, `ToolPolicy`, snapshot reads,
//! and domain service calls stay in MCP.

/// Tool identities (frozen; `tools/list`, `tools/call`, and policy share them).
pub const TOOL_PLAYBACK_CONTEXT: &str = "dawnsight_get_playback_context";
pub const TOOL_LIBRARY_CONTEXT: &str = "dawnsight_get_library_context";
pub const TOOL_EPISODE_INDEX: &str = "dawnsight_get_episode_index";
pub const TOOL_TRANSCRIPT_WINDOW: &str = "dawnsight_get_transcript_window";
pub const TOOL_SEARCH_TRANSCRIPT: &str = "dawnsight_search_transcript";
pub const TOOL_COLLECT_CHAPTER_EVIDENCE: &str = "dawnsight_collect_chapter_evidence";
pub const TOOL_EPISODE_TRANSCRIPT: &str = "dawnsight_get_episode_transcript";
pub const TOOL_AUDIO_MARKS: &str = "dawnsight_get_audio_marks";
pub const TOOL_SUBTITLE_CUES: &str = "dawnsight_get_subtitle_cues";
pub const TOOL_WRITE_SUBTITLE_TRACK: &str = "dawnsight_write_subtitle_track";
/// Optional per-request MCP extension. A capable adapter consumes MP4 resources
/// for a bounded time window. Single-frame requests always return JPEG.
pub const VIDEO_CLIP_EXTENSION: &str = "io.github.yitom486/video-clip";
/// Optional per-request MCP extension for native audio clip support.
pub const AUDIO_CLIP_EXTENSION: &str = "io.github.yitom486/audio-clip";
pub mod stills;
pub const TOOL_CAPTURE_FRAMES: &str = "dawnsight_capture_frames";
pub const TOOL_CAPTURE_VIDEO_CLIP: &str = "dawnsight_capture_video_clip";
pub const TOOL_CAPTURE_AUDIO_CLIP: &str = "dawnsight_capture_audio_clip";
pub const TOOL_PROPOSE_ANNOTATION: &str = "dawnsight_propose_video_annotation";
pub const TOOL_SEEK_PLAYBACK: &str = "dawnsight_seek_playback";
pub const TOOL_ENTITY_TIMELINE: &str = "dawnsight_get_entity_timeline";
pub const TOOL_QUERY_STORY: &str = "dawnsight_query_story";
pub const TOOL_RECORD_STORY_MEMORY: &str = "dawnsight_record_story_memory";
pub const TOOL_CREATE_CHAPTER_OUTLINE: &str = "dawnsight_create_chapter_outline";
pub const TOOL_CAPTURE_CHAPTER_EVIDENCE: &str = "dawnsight_capture_chapter_evidence";
pub const TOOL_UPDATE_CHAPTER_DRAFT: &str = "dawnsight_update_chapter_draft";
pub const TOOL_FINALIZE_CHAPTER_TASK: &str = "dawnsight_finalize_chapter_task";

pub const TOOL_SEARCH_WATCHED: &str = "dawnsight_search_watched";
/// Optional contextLines on a watched keyword search. Defaults to no extra
/// fields. Positive values add before/after cues in the same watched span.
pub const WATCHED_SEARCH_MAX_CONTEXT_LINES: usize = 2;
pub const TOOL_WATCHED_FRAME: &str = "dawnsight_watched_frame";
pub const TOOL_WATCHED_CONTEXT: &str = "dawnsight_watched_context";

/// Ordinary chat only. A single `kind` selects static rendering instructions.
/// The result echoes `kind` and supplies `instructions`, never media or actions.
pub const TOOL_DISPLAY_GUIDE: &str = "dawnsight_get_display_guide";
pub const DISPLAY_GUIDE_CARDS: &str = "cards";
pub const DISPLAY_GUIDE_REPLAY: &str = "replay";
pub const DISPLAY_GUIDE_CHAPTER_RECAP: &str = "chapter_recap";
pub const DISPLAY_GUIDE_KINDS: &[&str] = &[
    DISPLAY_GUIDE_CARDS,
    DISPLAY_GUIDE_REPLAY,
    DISPLAY_GUIDE_CHAPTER_RECAP,
];

/// Every known tool, in `tools/list` declaration order.
pub const ALL_TOOLS: &[&str] = &[
    TOOL_PLAYBACK_CONTEXT,
    TOOL_LIBRARY_CONTEXT,
    TOOL_EPISODE_INDEX,
    TOOL_TRANSCRIPT_WINDOW,
    TOOL_SEARCH_TRANSCRIPT,
    TOOL_COLLECT_CHAPTER_EVIDENCE,
    TOOL_EPISODE_TRANSCRIPT,
    TOOL_AUDIO_MARKS,
    TOOL_SUBTITLE_CUES,
    TOOL_WRITE_SUBTITLE_TRACK,
    TOOL_CAPTURE_FRAMES,
    TOOL_CAPTURE_VIDEO_CLIP,
    TOOL_CAPTURE_AUDIO_CLIP,
    TOOL_PROPOSE_ANNOTATION,
    TOOL_SEEK_PLAYBACK,
    TOOL_ENTITY_TIMELINE,
    TOOL_QUERY_STORY,
    TOOL_RECORD_STORY_MEMORY,
    TOOL_CREATE_CHAPTER_OUTLINE,
    TOOL_CAPTURE_CHAPTER_EVIDENCE,
    TOOL_UPDATE_CHAPTER_DRAFT,
    TOOL_FINALIZE_CHAPTER_TASK,
    TOOL_SEARCH_WATCHED,
    TOOL_WATCHED_CONTEXT,
    TOOL_WATCHED_FRAME,
    TOOL_DISPLAY_GUIDE,
];

/// Explicitly scoped chapter work. New chat tools must not become chapter
/// capabilities by default. Screenshots go through the scoped evidence writer.
pub const CHAPTER_TASK_TOOLS: &[&str] = &[
    TOOL_PLAYBACK_CONTEXT,
    TOOL_TRANSCRIPT_WINDOW,
    TOOL_SEARCH_TRANSCRIPT,
    TOOL_COLLECT_CHAPTER_EVIDENCE,
    TOOL_QUERY_STORY,
    TOOL_RECORD_STORY_MEMORY,
    TOOL_CREATE_CHAPTER_OUTLINE,
    TOOL_CAPTURE_CHAPTER_EVIDENCE,
    TOOL_UPDATE_CHAPTER_DRAFT,
    TOOL_FINALIZE_CHAPTER_TASK,
];

/// Number of known tools (locked: adding a tool is a contract change).
pub const TOOL_COUNT: usize = 26;

/// True for the canonical names, false for anything else (including the
/// historical `Unknown tool` path, which MCP preserves verbatim).
pub fn is_known_tool(name: &str) -> bool {
    matches!(
        name,
        TOOL_PLAYBACK_CONTEXT
            | TOOL_LIBRARY_CONTEXT
            | TOOL_EPISODE_INDEX
            | TOOL_TRANSCRIPT_WINDOW
            | TOOL_SEARCH_TRANSCRIPT
            | TOOL_COLLECT_CHAPTER_EVIDENCE
            | TOOL_EPISODE_TRANSCRIPT
            | TOOL_AUDIO_MARKS
            | TOOL_SUBTITLE_CUES
            | TOOL_WRITE_SUBTITLE_TRACK
            | TOOL_CAPTURE_FRAMES
            | TOOL_CAPTURE_VIDEO_CLIP
            | TOOL_CAPTURE_AUDIO_CLIP
            | TOOL_PROPOSE_ANNOTATION
            | TOOL_SEEK_PLAYBACK
            | TOOL_ENTITY_TIMELINE
            | TOOL_QUERY_STORY
            | TOOL_RECORD_STORY_MEMORY
            | TOOL_CREATE_CHAPTER_OUTLINE
            | TOOL_CAPTURE_CHAPTER_EVIDENCE
            | TOOL_UPDATE_CHAPTER_DRAFT
            | TOOL_SEARCH_WATCHED
            | TOOL_WATCHED_CONTEXT
            | TOOL_WATCHED_FRAME
            | TOOL_DISPLAY_GUIDE
            | TOOL_FINALIZE_CHAPTER_TASK
    )
}

/// Exposure tier guiding top-level vs Code Mode (PTC) organization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTier {
    /// High-frequency, multimodal perception, or side-effecting primary tools.
    Primary,
    /// Cross-episode retrieval, bulk aggregation, and signal pre-filtering
    /// well suited for programmatic orchestration in Code Mode (PTC).
    CodeMode,
    /// Task-scoped tools exposed only inside dedicated workshop/chapter tasks.
    Scoped,
}

/// Classify a known Dawnsight tool into its exposure tier.
pub fn tool_tier(name: &str) -> Option<ToolTier> {
    match name {
        TOOL_PLAYBACK_CONTEXT
        | TOOL_TRANSCRIPT_WINDOW
        | TOOL_SEARCH_TRANSCRIPT
        | TOOL_QUERY_STORY
        | TOOL_RECORD_STORY_MEMORY
        | TOOL_CAPTURE_FRAMES
        | TOOL_CAPTURE_VIDEO_CLIP
        | TOOL_CAPTURE_AUDIO_CLIP
        | TOOL_SEEK_PLAYBACK
        | TOOL_DISPLAY_GUIDE
        | TOOL_PROPOSE_ANNOTATION => Some(ToolTier::Primary),
        TOOL_LIBRARY_CONTEXT
        | TOOL_EPISODE_INDEX
        | TOOL_ENTITY_TIMELINE
        | TOOL_EPISODE_TRANSCRIPT
        | TOOL_COLLECT_CHAPTER_EVIDENCE
        | TOOL_AUDIO_MARKS => Some(ToolTier::CodeMode),
        TOOL_SUBTITLE_CUES
        | TOOL_WRITE_SUBTITLE_TRACK
        | TOOL_CREATE_CHAPTER_OUTLINE
        | TOOL_CAPTURE_CHAPTER_EVIDENCE
        | TOOL_UPDATE_CHAPTER_DRAFT
        | TOOL_SEARCH_WATCHED
        | TOOL_WATCHED_CONTEXT
        | TOOL_WATCHED_FRAME
        | TOOL_FINALIZE_CHAPTER_TASK => Some(ToolTier::Scoped),
        _ => None,
    }
}

// --- Argument bounds (frozen; mirror the MCP `inputSchema` limits) ---

/// Transcript/audio window default (each side, seconds).
pub const WINDOW_DEFAULT_BEFORE_SEC: u32 = 60;
/// Transcript/audio window default (each side, seconds).
pub const WINDOW_DEFAULT_AFTER_SEC: u32 = 60;
/// Transcript/audio window cap (each side, seconds).
pub const WINDOW_MAX_SEC: u32 = 300;

/// Capture window default (each side, seconds; single frame at center).
pub const CAPTURE_DEFAULT_BEFORE_SEC: u32 = 0;
/// Capture window default (each side, seconds).
pub const CAPTURE_DEFAULT_AFTER_SEC: u32 = 0;
/// Capture window cap (each side, seconds).
pub const CAPTURE_MAX_SEC: u32 = 7;

/// Subtitle-cues paging default page size.
pub const SUBTITLE_CUES_DEFAULT_LIMIT: usize = 80;
/// Subtitle-cues paging cap.
pub const SUBTITLE_CUES_MAX_LIMIT: usize = 200;

/// Write-track batch cap (cues per call).
pub const WRITE_CUES_MAX: usize = 2000;
/// Write-track `lang` token schema bounds (`minLength`/`maxLength`).
pub const WRITE_LANG_MIN_LEN: usize = 1;
/// Write-track `lang` token schema bounds.
pub const WRITE_LANG_MAX_LEN: usize = 24;

/// `season`/`episode` lower bound (schema `minimum: 1`).
pub const SEASON_EPISODE_MIN: u32 = 1;

/// Scene-detection threshold clamp range.
pub const SCENE_THRESHOLD_MIN: f32 = 0.1;
/// Scene-detection threshold clamp range.
pub const SCENE_THRESHOLD_MAX: f32 = 0.9;

// --- Pure argument resolution (no transport types) ---

/// Resolve `(before_sec, after_sec)` from optional `radiusSec`/`beforeSec`/
/// `afterSec` (already extracted from transport args). `radiusSec` wins and
/// mirrors to both sides; each side caps at [`WINDOW_MAX_SEC`].
pub fn resolve_window(
    before_sec: Option<u64>,
    after_sec: Option<u64>,
    radius_sec: Option<u64>,
    default_before: u32,
    default_after: u32,
) -> (u32, u32) {
    if let Some(radius) = radius_sec {
        let radius = radius.min(u64::from(WINDOW_MAX_SEC)) as u32;
        return (radius, radius);
    }
    let before = before_sec
        .map(|value| value.min(u64::from(WINDOW_MAX_SEC)) as u32)
        .unwrap_or(default_before);
    let after = after_sec
        .map(|value| value.min(u64::from(WINDOW_MAX_SEC)) as u32)
        .unwrap_or(default_after);
    (before, after)
}

/// Resolve the capture window (defaults single-frame, each side capped at
/// [`CAPTURE_MAX_SEC`]).
pub fn resolve_capture_window(
    before_sec: Option<u64>,
    after_sec: Option<u64>,
    radius_sec: Option<u64>,
) -> (u32, u32) {
    let (before, after) = resolve_window(
        before_sec,
        after_sec,
        radius_sec,
        CAPTURE_DEFAULT_BEFORE_SEC,
        CAPTURE_DEFAULT_AFTER_SEC,
    );
    (before.min(CAPTURE_MAX_SEC), after.min(CAPTURE_MAX_SEC))
}

/// Resolve the time center: explicit `centerMs` wins, else `atSec * 1000`,
/// else the frozen anchor; clamped down to `duration_ms` when known.
pub fn resolve_center_ms(
    center_ms: Option<u64>,
    at_sec: Option<u64>,
    default_center_ms: u64,
    duration_ms: Option<u64>,
) -> u64 {
    let center = if let Some(ms) = center_ms {
        ms
    } else if let Some(sec) = at_sec {
        sec.saturating_mul(1000)
    } else {
        default_center_ms
    };
    duration_ms.map_or(center, |duration| center.min(duration))
}

/// Clamp a cues page offset (missing means `0`).
pub fn clamp_cues_offset(offset: Option<u64>) -> usize {
    offset.unwrap_or(0) as usize
}

/// Clamp a cues page limit (missing means [`SUBTITLE_CUES_DEFAULT_LIMIT`],
/// capped at [`SUBTITLE_CUES_MAX_LIMIT`]).
pub fn clamp_cues_limit(limit: Option<u64>) -> usize {
    limit
        .map(|value| value.min(SUBTITLE_CUES_MAX_LIMIT as u64) as usize)
        .unwrap_or(SUBTITLE_CUES_DEFAULT_LIMIT)
}

/// Slice a cue list into one page. Returns `(start, count, has_more)` where
/// `start`/`count` index the caller's slice. Never panics on `offset` past
/// the end (yields an empty page with `has_more == false`).
pub fn paginate(total: usize, offset: usize, limit: usize) -> (usize, usize, bool) {
    let start = offset.min(total);
    let count = limit.min(total.saturating_sub(start));
    let has_more = start.saturating_add(count) < total;
    (start, count, has_more)
}

/// Machine-readable `season`/`episode` validation. Domains map each variant
/// to their own fixed wording (MCP keeps `缺少 season` / `缺少 episode` /
/// `season 与 episode 须大于 0` byte-identical).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeasonEpisodeError {
    MissingSeason,
    MissingEpisode,
    NonPositive,
}

/// Validate required `season` + `episode` (schema `minimum: 1`).
pub fn validate_season_episode(
    season: Option<u64>,
    episode: Option<u64>,
) -> Result<(u32, u32), SeasonEpisodeError> {
    let season = season.ok_or(SeasonEpisodeError::MissingSeason)? as u32;
    let episode = episode.ok_or(SeasonEpisodeError::MissingEpisode)? as u32;
    if season < SEASON_EPISODE_MIN || episode < SEASON_EPISODE_MIN {
        return Err(SeasonEpisodeError::NonPositive);
    }
    Ok((season, episode))
}

/// Machine-readable write-batch size validation. Domains keep their own
/// wording (`cues 不能为空` / `单次写入字幕过多，请分批` in MCP).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteCuesError {
    Empty,
    TooMany,
}

/// Validate a write-track batch length (schema `minItems: 1`, cap
/// [`WRITE_CUES_MAX`]).
pub fn validate_write_cues_len(len: usize) -> Result<(), WriteCuesError> {
    if len == 0 {
        return Err(WriteCuesError::Empty);
    }
    if len > WRITE_CUES_MAX {
        return Err(WriteCuesError::TooMany);
    }
    Ok(())
}

/// Opt-in scene sampling: only `"scene"` (any case) enables it.
pub fn is_scene_mode(mode: Option<&str>) -> bool {
    mode.is_some_and(|mode| mode.eq_ignore_ascii_case("scene"))
}

/// Default audio stream index (0 = first audio track in container).
pub const DEFAULT_AUDIO_TRACK_INDEX: u32 = 0;
/// Maximum allowed audio stream index.
pub const MAX_AUDIO_TRACK_INDEX: u32 = 31;

/// Default backward window (seconds) for `dawnsight_capture_video_clip`.
pub const VIDEO_CLIP_DEFAULT_BEFORE_SEC: u32 = 4;
/// Default forward window (seconds) for `dawnsight_capture_video_clip`.
pub const VIDEO_CLIP_DEFAULT_AFTER_SEC: u32 = 0;

/// Default backward window (seconds) for `dawnsight_capture_audio_clip`.
pub const AUDIO_CLIP_DEFAULT_BEFORE_SEC: u32 = 10;
/// Default forward window (seconds) for `dawnsight_capture_audio_clip`.
pub const AUDIO_CLIP_DEFAULT_AFTER_SEC: u32 = 0;
/// Maximum audio clip duration (seconds).
pub const AUDIO_CLIP_MAX_DURATION_SEC: u32 = 60;
/// Maximum encoded audio clip size (bytes).
pub const AUDIO_CLIP_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Quality presets for `dawnsight_capture_video_clip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VideoClipQuality {
    /// Silent MP4 up to 240×134 at 3 fps, max 20s, max 4 MiB (token-saving motion overview).
    Low,
    /// Silent MP4 up to 320×180 at 4 fps, max 15s, max 6 MiB (balanced default).
    #[default]
    Standard,
    /// Silent MP4 up to 384×216 at 5 fps, max 10s, max 8 MiB.
    High,
}

impl VideoClipQuality {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "low" => Some(Self::Low),
            "standard" | "medium" => Some(Self::Standard),
            "high" => Some(Self::High),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Standard => "standard",
            Self::High => "high",
        }
    }

    pub fn max_duration_sec(self) -> u32 {
        match self {
            Self::Low => 20,
            Self::Standard => 15,
            Self::High => 10,
        }
    }

    pub fn max_bytes(self) -> u64 {
        match self {
            Self::Low => 4 * 1024 * 1024,
            Self::Standard => 6 * 1024 * 1024,
            Self::High => 8 * 1024 * 1024,
        }
    }

    pub fn step_down(self) -> Option<Self> {
        match self {
            Self::High => Some(Self::Standard),
            Self::Standard => Some(Self::Low),
            Self::Low => None,
        }
    }
}

/// Output format options for `dawnsight_capture_audio_clip`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AudioClipFormat {
    /// Legacy wire value. No MP3 encoder is bundled.
    Mp3,
    /// Uncompressed 16 kHz mono PCM.
    #[default]
    Wav,
}

impl AudioClipFormat {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "mp3" => Some(Self::Mp3),
            "wav" => Some(Self::Wav),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }

    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Mp3 => "audio/mpeg",
            Self::Wav => "audio/wav",
        }
    }
}

/// Validation failure for media clip interval arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipIntervalError {
    BeyondMedia,
    MissingPair,
    InvalidRange,
    ExceedsSpoilerAnchor,
    ExceedsMaxDuration,
}

/// Resolve and validate `[start_ms, end_ms)` for a native video or audio clip.
///
/// Accepts either an explicit `(start_ms, end_ms)` pair OR a relative window
/// around `center_ms` (`before_sec`, `after_sec`). Enforces `end_ms > start_ms`,
/// spoiler cap (`end_ms <= anchor_ms`), media duration, and `max_duration_sec`.
#[allow(clippy::too_many_arguments)]
pub fn resolve_clip_interval(
    explicit_start_ms: Option<u64>,
    explicit_end_ms: Option<u64>,
    center_ms: u64,
    before_sec: u32,
    after_sec: u32,
    anchor_ms: u64,
    duration_ms: Option<u64>,
    max_duration_sec: u32,
) -> Result<(u64, u64), ClipIntervalError> {
    let (start_ms, end_ms) = match (explicit_start_ms, explicit_end_ms) {
        (Some(start), Some(end)) => (start, end),
        (Some(_), None) | (None, Some(_)) => return Err(ClipIntervalError::MissingPair),
        (None, None) => (
            center_ms.saturating_sub(u64::from(before_sec) * 1000),
            center_ms.saturating_add(u64::from(after_sec) * 1000),
        ),
    };
    if end_ms <= start_ms {
        return Err(ClipIntervalError::InvalidRange);
    }
    if end_ms > anchor_ms {
        return Err(ClipIntervalError::ExceedsSpoilerAnchor);
    }
    if duration_ms.is_some_and(|duration| end_ms > duration) {
        return Err(ClipIntervalError::BeyondMedia);
    }
    if end_ms - start_ms > u64::from(max_duration_sec) * 1000 {
        return Err(ClipIntervalError::ExceedsMaxDuration);
    }
    Ok((start_ms, end_ms))
}

/// Clamp a scene threshold into [`SCENE_THRESHOLD_MIN`]..=[`SCENE_THRESHOLD_MAX`];
/// missing/invalid callers pass `None` and get `default`.
pub fn clamp_scene_threshold(value: Option<f64>, default: f32) -> f32 {
    value
        .map(|value| (value as f32).clamp(SCENE_THRESHOLD_MIN, SCENE_THRESHOLD_MAX))
        .unwrap_or(default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tool_identities_are_frozen() {
        assert_eq!(ALL_TOOLS.len(), TOOL_COUNT);
        let set: HashSet<&str> = ALL_TOOLS.iter().copied().collect();
        assert_eq!(set.len(), TOOL_COUNT, "tool names must be unique");
        for name in ALL_TOOLS {
            assert!(!name.trim().is_empty());
            assert!(
                name.starts_with("dawnsight_"),
                "tool name must keep the dawnsight_ prefix: {name}"
            );
            assert!(is_known_tool(name));
        }
        assert!(!is_known_tool("dawnsight_do_anything"));
        assert!(!is_known_tool(""));
    }

    #[test]
    fn contract_carries_no_transport_or_secret_material() {
        // Tripwire: names and bounds must never smuggle Cookie / signed-URL /
        // path / CLI / stderr / JSON-RPC vocabulary into the shared contract.
        let mut text = ALL_TOOLS.join("\n").to_lowercase();
        text.push_str(&format!(
            "{WINDOW_MAX_SEC}{CAPTURE_MAX_SEC}{SUBTITLE_CUES_MAX_LIMIT}{WRITE_CUES_MAX}"
        ));
        for banned in [
            "cookie",
            "sig=",
            "signed",
            "stderr",
            "yt-dlp",
            "ffmpeg",
            "mpv-cookies",
            "cookies.txt",
            "--cookies",
            "jsonrpc",
            "json-rpc",
            "serde_json",
            "tauri",
            "libmpv",
        ] {
            assert!(!text.contains(banned), "banned {banned} in contract");
        }
    }

    #[test]
    fn core_manifest_has_no_reverse_dependencies() {
        let manifest = include_str!("../Cargo.toml").to_lowercase();
        for banned in [
            "dawnsight-mcp",
            "dawnsight-acp",
            "dawnsight-library",
            "dawnsight-media",
            "dawnsight-player",
            "dawnsight-notes",
            "dawnsight-subtitle",
            "tauri",
            "libmpv",
            "serde_json",
        ] {
            assert!(
                !manifest.contains(banned),
                "core must not depend on {banned}: {manifest}"
            );
        }
    }

    #[test]
    fn window_resolution_matches_mcp_semantics() {
        assert_eq!(
            resolve_window(None, None, Some(3), 60, 60),
            (3, 3),
            "radiusSec mirrors"
        );
        assert_eq!(
            resolve_window(Some(3), Some(2), None, 60, 60),
            (3, 2),
            "asymmetric window"
        );
        assert_eq!(
            resolve_window(None, None, None, 60, 60),
            (60, 60),
            "defaults"
        );
        assert_eq!(
            resolve_window(Some(999), Some(999), None, 60, 60),
            (300, 300),
            "each side caps at 300"
        );
        assert_eq!(
            resolve_window(None, None, Some(999), 60, 60),
            (300, 300),
            "radius caps at 300"
        );
    }

    #[test]
    fn capture_window_matches_mcp_semantics() {
        assert_eq!(resolve_capture_window(None, None, None), (0, 0));
        assert_eq!(resolve_capture_window(Some(2), Some(2), None), (2, 2));
        assert_eq!(
            resolve_capture_window(Some(99), Some(99), None),
            (7, 7),
            "capture caps at 7"
        );
    }

    #[test]
    fn center_resolution_matches_mcp_semantics() {
        assert_eq!(
            resolve_center_ms(None, None, 125_000, Some(3_600_000)),
            125_000
        );
        assert_eq!(resolve_center_ms(Some(90_000), None, 125_000, None), 90_000);
        assert_eq!(resolve_center_ms(None, Some(120), 125_000, None), 120_000);
        assert_eq!(
            resolve_center_ms(Some(60_000), Some(120), 125_000, None),
            60_000,
            "centerMs beats atSec"
        );
        assert_eq!(
            resolve_center_ms(Some(9_000_000), None, 125_000, Some(3_600_000)),
            3_600_000,
            "clamps to duration"
        );
    }

    #[test]
    fn cues_paging_matches_mcp_semantics() {
        assert_eq!(clamp_cues_offset(None), 0);
        assert_eq!(clamp_cues_limit(None), 80);
        assert_eq!(clamp_cues_limit(Some(2)), 2);
        assert_eq!(clamp_cues_limit(Some(999)), 200);
        assert_eq!(paginate(3, 0, 2), (0, 2, true));
        assert_eq!(paginate(3, 2, 2), (2, 1, false));
        assert_eq!(paginate(3, 99, 2), (3, 0, false));
        assert_eq!(paginate(0, 0, 80), (0, 0, false));
    }

    #[test]
    fn season_episode_bounds_match_schema() {
        assert_eq!(validate_season_episode(Some(2), Some(5)), Ok((2, 5)));
        assert_eq!(
            validate_season_episode(None, Some(1)),
            Err(SeasonEpisodeError::MissingSeason)
        );
        assert_eq!(
            validate_season_episode(Some(1), None),
            Err(SeasonEpisodeError::MissingEpisode)
        );
        assert_eq!(
            validate_season_episode(Some(0), Some(1)),
            Err(SeasonEpisodeError::NonPositive)
        );
    }

    #[test]
    fn write_batch_bounds_match_schema() {
        assert_eq!(validate_write_cues_len(0), Err(WriteCuesError::Empty));
        assert!(validate_write_cues_len(1).is_ok());
        assert!(validate_write_cues_len(WRITE_CUES_MAX).is_ok());
        assert_eq!(
            validate_write_cues_len(WRITE_CUES_MAX + 1),
            Err(WriteCuesError::TooMany)
        );
    }

    #[test]
    fn scene_helpers_match_mcp_semantics() {
        assert!(is_scene_mode(Some("scene")));
        assert!(is_scene_mode(Some("Scene")));
        assert!(!is_scene_mode(None));
        assert!(!is_scene_mode(Some("uniform")));
        assert_eq!(clamp_scene_threshold(None, 0.4), 0.4);
        assert_eq!(clamp_scene_threshold(Some(0.7), 0.4), 0.7);
        assert_eq!(clamp_scene_threshold(Some(5.0), 0.4), 0.9);
        assert_eq!(clamp_scene_threshold(Some(-1.0), 0.4), 0.1);
    }

    #[test]
    fn every_tool_has_an_explicit_tier() {
        for name in ALL_TOOLS {
            assert!(
                tool_tier(name).is_some(),
                "every known tool must belong to a tier: {name}"
            );
        }
        assert_eq!(tool_tier(TOOL_CAPTURE_VIDEO_CLIP), Some(ToolTier::Primary));
        assert_eq!(tool_tier(TOOL_CAPTURE_AUDIO_CLIP), Some(ToolTier::Primary));
        assert_eq!(tool_tier(TOOL_CAPTURE_FRAMES), Some(ToolTier::Primary));
        assert_eq!(tool_tier(TOOL_DISPLAY_GUIDE), Some(ToolTier::Primary));
        assert_eq!(tool_tier(TOOL_AUDIO_MARKS), Some(ToolTier::CodeMode));
        assert_eq!(tool_tier(TOOL_ENTITY_TIMELINE), Some(ToolTier::CodeMode));
        assert_eq!(tool_tier(TOOL_SUBTITLE_CUES), Some(ToolTier::Scoped));
        assert_eq!(tool_tier("unknown"), None);
    }

    #[test]
    fn clip_interval_enforces_spoiler_cap_and_duration_budget() {
        for (start, end) in [(Some(10_000), Some(20_000)), (None, None)] {
            assert_eq!(
                resolve_clip_interval(start, end, 20_000, 10, 0, 20_000, Some(19_999), 15),
                Err(ClipIntervalError::BeyondMedia)
            );
        }
        assert_eq!(
            resolve_clip_interval(
                Some(10_000),
                Some(20_000),
                30_000,
                4,
                0,
                30_000,
                Some(60_000),
                15
            ),
            Ok((10_000, 20_000))
        );
        assert_eq!(
            resolve_clip_interval(None, None, 20_000, 4, 0, 20_000, Some(60_000), 15),
            Ok((16_000, 20_000))
        );
        assert_eq!(
            resolve_clip_interval(Some(10_000), None, 20_000, 4, 0, 20_000, Some(60_000), 15),
            Err(ClipIntervalError::MissingPair)
        );
        assert_eq!(
            resolve_clip_interval(
                Some(20_000),
                Some(10_000),
                20_000,
                4,
                0,
                20_000,
                Some(60_000),
                15
            ),
            Err(ClipIntervalError::InvalidRange)
        );
        assert_eq!(
            resolve_clip_interval(
                Some(15_000),
                Some(25_000),
                20_000,
                4,
                0,
                20_000,
                Some(60_000),
                15
            ),
            Err(ClipIntervalError::ExceedsSpoilerAnchor)
        );
        assert_eq!(
            resolve_clip_interval(
                Some(0),
                Some(20_000),
                20_000,
                4,
                0,
                20_000,
                Some(60_000),
                15
            ),
            Err(ClipIntervalError::ExceedsMaxDuration)
        );
    }
}
