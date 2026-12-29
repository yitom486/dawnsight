//! Immutable host decisions, independent of the focus and of later player ticks.
//! A model can request a narrower window, never supply a grant.
use crate::PromptAnchor;
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::{spoiler_cutoff_ms, WatchCoverage};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct EvidenceScope {
    pub media_version: Option<String>,
    pub subtitle_delay_ms: i32,
    pub audio_stream_index: Option<u32>,
    // Only the native host can extend a clip beyond the focus, and only
    // for an exact, fully watched cue from the active track.
    selected_end_ms: Option<u64>,
}

impl EvidenceScope {
    pub fn new(version: Option<String>, delay: i32, audio: Option<u32>) -> Self {
        Self {
            media_version: version,
            subtitle_delay_ms: delay,
            audio_stream_index: audio,
            selected_end_ms: None,
        }
    }

    pub fn cue_span(&self, start: u64, end: u64) -> (u64, u64) {
        let delay = i64::from(self.subtitle_delay_ms);
        (
            start.min(start.saturating_add_signed(delay)),
            end.max(end.saturating_add_signed(delay)),
        )
    }

    pub fn watched_span(&self, start: u64, end: u64) -> Option<(u64, u64)> {
        Some((
            start.checked_add_signed(i64::from(self.subtitle_delay_ms.min(0)))?,
            end.checked_add_signed(i64::from(self.subtitle_delay_ms.max(0)))?,
        ))
    }

    pub fn raw_center(&self, display: u64) -> u64 {
        display.saturating_add_signed(-i64::from(self.subtitle_delay_ms))
    }
}

impl PromptAnchor {
    pub fn focus_cutoff_ms(&self) -> u64 {
        spoiler_cutoff_ms(self.position_ms, self.duration_ms)
    }

    pub fn preview_through_ms(&self) -> u64 {
        match self.max_spoiler_scope.as_deref() {
            Some("full_series" | "full_media" | "episode" | "up_to_episode") => {
                self.duration_ms.filter(|v| *v > 0).unwrap_or(u64::MAX)
            }
            _ => self.focus_cutoff_ms(),
        }
    }

    /// A full cue must end on both its source and displayed timelines.
    pub fn raw_cue_limit_ms(&self) -> u64 {
        self.preview_through_ms()
            .saturating_sub(self.evidence.subtitle_delay_ms.max(0) as u64)
    }

    pub fn clip_through_ms(&self) -> u64 {
        self.evidence
            .selected_end_ms
            .unwrap_or(self.position_ms)
            .min(self.preview_through_ms())
    }

    pub fn partial_episode(&self) -> bool {
        self.preview_through_ms() < self.duration_ms.filter(|v| *v > 0).unwrap_or(u64::MAX)
    }

    pub fn media_matches(&self) -> bool {
        self.evidence.media_version.as_ref().is_none_or(|expected| {
            FileRevision::read(Path::new(&self.media_path)).is_ok_and(|f| f.version() == *expected)
        })
    }

    pub fn verify_selection(&mut self, end: u64, coverage: &WatchCoverage) -> bool {
        self.evidence.selected_end_ms = None;
        let Some((left, right)) = self.evidence.watched_span(self.position_ms, end) else {
            return false;
        };
        if end <= self.position_ms
            || right > self.preview_through_ms()
            || !coverage.covers(left, right)
        {
            return false;
        }
        let Some(choice) = self.subtitle_choice_id.as_deref() else {
            return false;
        };
        let Ok(track) = crate::tools::load_tool_transcript(Path::new(&self.media_path), choice)
        else {
            return false;
        };
        if track.choice_id != choice
            || !track
                .cues
                .iter()
                .any(|c| c.start_ms == self.position_ms && c.end_ms == end)
        {
            return false;
        }
        self.evidence.selected_end_ms = Some(end);
        true
    }
}
