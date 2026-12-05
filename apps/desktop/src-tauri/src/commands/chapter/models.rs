//! Request, snapshot, identity, and error DTOs for durable chapter commands.

use crate::agent_stub::AgentProfilesHint;
use dawnsight_ai::prompts::{SpoilerBoundary, ValidationReport};
use dawnsight_library::DatabaseError;
use serde::{Deserialize, Serialize};

/// Broadcast projection for a durable chapter task. The database snapshot is
/// still authoritative; this event only lets a mounted panel react without
/// waiting for its next status poll.
pub(crate) const CHAPTER_PROGRESS_EVENT: &str = "chapter-segmentation-progress";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChapterProgressEvent {
    pub task_key: String,
    pub task_id: i64,
    pub attempt_id: Option<i64>,
    pub phase: String,
    pub message: String,
    pub attempt_count: i64,
    pub max_attempts: i64,
    pub sequence: i64,
    pub committed: bool,
    pub updated_at_ms: i64,
}

/// Stable identity supplied by the user-triggered chapter segmentation entry
/// point.  It is intentionally independent from the active chat session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterSegmentationRequest {
    pub media_path: String,
    pub episode_key: String,
    #[serde(default)]
    pub episode_identity: Option<ChapterEpisodeIdentity>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub profiles: Option<AgentProfilesHint>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub subtitle_choice_id: Option<String>,
    #[serde(default)]
    pub position_ms: Option<u64>,
    #[serde(default)]
    pub spoiler_boundary: Option<SpoilerBoundary>,
    #[serde(default)]
    pub resegment: bool,
}

/// Identity supplied by the library-backed desktop entry point.
///
/// `Authoritative` is reserved for a matched TMDb TV episode with explicit
/// season/episode metadata. `Legacy` is intentional compatibility state: the
/// task remains path-based when the library context is absent or incomplete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ChapterEpisodeIdentity {
    Authoritative {
        series_stable_id: String,
        episode_stable_id: String,
        season: u32,
        episode: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        series_title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    Legacy {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
}

pub(super) type AuthoritativeParts<'a> =
    (&'a str, &'a str, u32, u32, Option<&'a str>, Option<&'a str>);

impl ChapterEpisodeIdentity {
    pub(super) fn validate(&self) -> Result<(), ChapterCommandError> {
        let Self::Authoritative {
            series_stable_id,
            episode_stable_id,
            season,
            episode,
            ..
        } = self
        else {
            return Ok(());
        };
        if !is_positive_tmdb_tv_stable_id(series_stable_id)
            || series_stable_id != series_stable_id.trim()
            || episode_stable_id != episode_stable_id.trim()
            || *season == 0
            || *episode == 0
            || episode_stable_id != &format!("s{season:02}e{episode:02}")
        {
            return Err(ChapterCommandError::invalid("章节身份信息不完整"));
        }
        Ok(())
    }

    pub(super) fn authoritative_parts(&self) -> Option<AuthoritativeParts<'_>> {
        if self.validate().is_err() {
            return None;
        }
        match self {
            Self::Authoritative {
                series_stable_id,
                episode_stable_id,
                season,
                episode,
                series_title,
                title,
            } => Some((
                series_stable_id.trim(),
                episode_stable_id.trim(),
                *season,
                *episode,
                series_title
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty()),
                title
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty()),
            )),
            Self::Legacy { .. } => None,
        }
    }
}

fn is_positive_tmdb_tv_stable_id(value: &str) -> bool {
    let Some(tmdb_id) = value.strip_prefix("tmdb:tv:") else {
        return false;
    };
    !tmdb_id.is_empty()
        && tmdb_id.bytes().all(|byte| byte.is_ascii_digit())
        && tmdb_id.parse::<u64>().map(|id| id > 0).unwrap_or(false)
}

/// Safe failure information persisted inside the existing task report column.
/// The nested validation report remains a Rust-side artifact; the UI receives
/// only the derived business summary below.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PersistedChapterFailure {
    pub code: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_report: Option<ValidationReport>,
}

/// Durable business snapshot returned to the UI. Native diagnostics and raw
/// validation reports stay in the task record/logs and are never serialized
/// through this boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterSegmentationSnapshot {
    pub id: i64,
    pub task_key: String,
    pub task_type: String,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub episode_identity: ChapterEpisodeIdentity,
    pub status: String,
    pub session_id: Option<String>,
    pub prompt_version: String,
    pub output_contract_version: Option<String>,
    pub attempt_count: i64,
    pub retry_count: i64,
    pub max_attempts: i64,
    pub failure_code: Option<String>,
    pub failure_message: Option<String>,
    pub validation_summary: Option<String>,
    pub can_retry: bool,
    pub retry_action: Option<String>,
    pub agent_configured: bool,
    pub output_json: Option<String>,
    pub draft_chapters: Vec<ChapterDraftSnapshot>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Small, durable chapter-task projection for the chapters panel.  It is
/// intentionally independent from the legacy task output JSON so an outline
/// can be rendered before the Agent session has finished.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterDraftSnapshot {
    pub id: i64,
    pub stable_id: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub title: Option<String>,
    pub mainline: Option<String>,
    pub status: String,
    pub updated_at_ms: i64,
    pub detail: Option<ChapterDetailSnapshot>,
}

/// Stable, user-facing projection of the chapter content stored across the
/// latest revision, feed items, question candidates, and chapter assets.
/// Paths and raw JSON deliberately never cross this Tauri boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterDetailSnapshot {
    pub recap: Option<String>,
    pub watch_points: Vec<String>,
    pub mainline: Option<String>,
    pub outlook: Option<String>,
    pub questions: Vec<String>,
    pub draft_key: Option<String>,
    pub evidence_asset_refs: Vec<String>,
    pub cover_asset_ref: Option<String>,
    pub assets: Vec<ChapterAssetSnapshot>,
    pub revision_number: Option<i64>,
    pub revision_status: Option<String>,
    pub source: Option<String>,
    pub prompt_version: Option<String>,
    pub content_version: Option<String>,
}

/// Opaque resource reference for a chapter image.  The local asset path stays
/// inside the Rust repository and is intentionally not part of this DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterAssetSnapshot {
    pub resource_ref: String,
    pub kind: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub captured_at_ms: i64,
}

/// Image bytes returned only to the mounted desktop UI. Agent sessions never
/// call this command and only receive the opaque resource reference above.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterAssetData {
    pub mime: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FailureProjection {
    pub(super) code: String,
    pub(super) message: String,
    pub(super) summary: Option<String>,
}

/// Stable business error shape for both chapter commands.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChapterCommandError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

impl ChapterCommandError {
    pub(super) fn invalid(message: &'static str) -> Self {
        Self {
            code: "InvalidInput".to_string(),
            message: message.to_string(),
            details: None,
        }
    }

    pub(super) fn not_found() -> Self {
        Self {
            code: "NotFound".to_string(),
            message: "尚未开始该媒体的 AI 分段".to_string(),
            details: None,
        }
    }

    pub(super) fn storage(error: DatabaseError) -> Self {
        tracing::warn!(
            code = ?error.code,
            details = ?error.details,
            "chapter segmentation storage operation failed"
        );
        Self {
            code: "StorageError".to_string(),
            message: "章节分段任务暂时不可用，请重试".to_string(),
            details: error.details,
        }
    }

    pub(super) fn internal(details: impl Into<String>) -> Self {
        let details = details.into();
        tracing::error!(details = %details, "chapter segmentation command failed");
        Self {
            code: "InternalError".to_string(),
            message: "内部错误，请重试".to_string(),
            details: Some(details),
        }
    }
}
