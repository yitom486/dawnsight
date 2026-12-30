//! Player state machine, snapshot, and events.

use serde::{Deserialize, Serialize};

use crate::error::PlayerError;
use dawnsight_core::MediaSourceKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub enum PlayerState {
    Idle,
    Loading,
    Ready,
    Playing,
    Paused,
    Ended,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayStatus {
    pub id: u64,
    pub index: usize,
    pub count: usize,
    pub return_ms: u64,
    pub restore_failed: bool,
    pub returning: bool,
    #[serde(default)]
    pub archive_anchor: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_position_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayerSnapshot {
    #[serde(default)]
    pub replay: Option<ReplayStatus>,
    #[serde(default)]
    pub revision: u64,
    pub status: PlayerState,
    pub current_time_ms: u64,
    pub duration_ms: u64,
    pub volume: f64,
    pub rate: f64,
    /// Playback target shown to UI (local path or original URL).
    pub current_file: Option<String>,
    /// Stable id for notes / history (`path` or `youtube:…` / `bilibili:…`).
    #[serde(default)]
    pub media_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media_version: Option<String>,
    #[serde(default)]
    pub source_kind: Option<MediaSourceKind>,
    /// Active online format id when `source_kind` is remote; local stays `None`.
    #[serde(default)]
    pub playback_format_id: Option<String>,
    /// yt-dlp duration for UI only — not proof that mpv demux succeeded.
    #[serde(default)]
    pub duration_hint_ms: Option<u64>,
    /// True when native GPU video renders beneath the transparent WebView (React owns overlays).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub underlay: Option<bool>,
    /// Positive values delay cues without changing the playback clock.
    #[serde(default)]
    pub subtitle_delay_ms: i32,
    pub error: Option<PlayerError>,
}

impl PlayerSnapshot {
    pub fn idle() -> Self {
        Self {
            status: PlayerState::Idle,
            current_time_ms: 0,
            duration_ms: 0,
            volume: 100.0,
            rate: 1.0,
            current_file: None,
            media_version: None,
            media_id: None,
            source_kind: None,
            playback_format_id: None,
            duration_hint_ms: None,
            underlay: None,
            subtitle_delay_ms: 0,
            error: None,
            replay: None,
            revision: 0,
        }
    }
}

/// Sampled once from the playback clock. A style-only change is a real delta.
#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) struct SubtitleFrame {
    pub lines: Vec<String>,
    pub ass: Option<AssFrame>,
    pub native: bool,
}

/// Colors are packed 0xRRGGBBAA. All distances are in script units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssRun {
    pub text: String,
    pub font: Option<String>,
    pub size: Option<f32>,
    pub color: u32,
    pub outline_color: u32,
    pub shadow_color: u32,
    pub outline: f32,
    pub shadow: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strikeout: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssLine {
    pub runs: Vec<AssRun>,
    pub layer: u32,
    pub alignment: u8,
    pub left: u32,
    pub right: u32,
    pub vertical: u32,
    pub position: Option<AssPoint>,
    pub opacity: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssFrame {
    pub width: u32,
    pub height: u32,
    pub video_aspect: f64,
    pub lines: Vec<AssLine>,
}

/// Rust → React stream events (Tauri Channel).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(
    tag = "type",
    content = "payload",
    rename_all = "PascalCase",
    rename_all_fields = "camelCase"
)]
pub enum PlayerEvent {
    ReplayChanged {
        snapshot: Box<PlayerSnapshot>,
        message: Option<String>,
    },
    StateChanged {
        status: PlayerState,
    },
    PositionChanged {
        position_ms: u64,
    },
    DurationChanged {
        duration_ms: u64,
    },
    FileLoaded {
        path: String,
        duration_ms: u64,
    },
    Ended,
    Error {
        error: PlayerError,
    },
    /// Active subtitle lines sampled from the playback clock (Underlay mode).
    SubtitlesChanged {
        lines: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ass: Option<AssFrame>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native: Option<bool>,
    },
    /// A single click on the default native video zone, after Win32 arbitration.
    SurfaceClick,
    /// A double-click on the default native video zone, after Win32 arbitration.
    SurfaceDoubleClick,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_snapshot_keeps_page_url_without_sensitive_fields() {
        let snapshot = PlayerSnapshot {
            status: PlayerState::Paused,
            current_time_ms: 10_000,
            duration_ms: 0,
            volume: 100.0,
            rate: 1.0,
            current_file: Some("https://www.youtube.com/watch?v=abc".into()),
            media_version: None,
            media_id: Some("youtube:abc".into()),
            source_kind: Some(MediaSourceKind::Remote),
            playback_format_id: Some("22".into()),
            duration_hint_ms: Some(60_000),
            underlay: None,
            subtitle_delay_ms: 0,
            error: None,
            replay: None,
            revision: 0,
        };
        let text = serde_json::to_value(&snapshot)
            .expect("serialize")
            .to_string()
            .to_lowercase();
        // Functional identity survives.
        assert!(text.contains("watch?v=abc"), "page url: {text}");
        assert!(text.contains("youtube:abc"), "media id: {text}");
        // Backend-only network material never crosses into the UI snapshot.
        for banned in [
            "cookie",
            "sig=",
            "signed",
            "ytdl_cli",
            "cookies-file",
            "yt-dlp.exe",
            "stderr",
            "--cookies",
        ] {
            assert!(!text.contains(banned), "banned {banned}: {text}");
        }
    }
}
