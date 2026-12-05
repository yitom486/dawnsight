//! Read-only watch-feed projection DTOs and query helpers for ACP commands.

use std::collections::{hash_map::Entry, HashMap, HashSet};

use crate::acp::AcpError;
use dawnsight_library::{
    ChapterAssetRecord, ChapterRecord, ChapterRevisionRecord, EpisodeRecord, MediaMetadataContext,
    QuestionCandidateRecord, Repository, StoredMetadataKind, WatchFeedItemRecord,
};

/// Read-only business projection for the AI watch-feed tab.
///
/// The DTO intentionally contains only domain data.  It never exposes a
/// SQLite connection, native resource handle, stderr, or a local asset path.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWatchFeedResponse {
    pub source: AcpWatchFeedSource,
    pub items: Vec<AcpWatchFeedItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum AcpWatchFeedSource {
    Sqlite,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWatchFeedItem {
    pub id: i64,
    pub episode_id: Option<i64>,
    pub chapter_id: Option<i64>,
    pub revision_id: Option<i64>,
    pub task_id: Option<i64>,
    pub item_type: String,
    pub source: String,
    pub content: String,
    pub spoiler_level: String,
    pub content_version: String,
    pub published_at_ms: Option<i64>,
    pub chapter: Option<AcpWatchFeedChapter>,
    pub revision: Option<AcpWatchFeedRevision>,
    pub question_candidate: Option<AcpWatchFeedQuestionCandidate>,
    /// Opaque resource references. Local filesystem paths never cross this boundary.
    pub screenshot_refs: Vec<String>,
    pub cover_ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWatchFeedChapter {
    pub id: i64,
    pub start_ms: i64,
    pub end_ms: i64,
    pub spoiler_level: String,
    pub title: Option<String>,
    pub mainline: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWatchFeedRevision {
    pub id: i64,
    pub revision_number: i64,
    pub revision_type: String,
    pub content: String,
    pub source: String,
    pub prompt_version: String,
    pub validation_report: Option<String>,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpWatchFeedQuestionCandidate {
    pub id: i64,
    pub question: String,
    pub source: String,
    pub spoiler_level: String,
    pub batch_key: Option<String>,
    pub is_user_defined: bool,
    pub selected_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WatchFeedIdentity {
    pub(super) series_stable_id: String,
    pub(super) episode_stable_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WatchFeedIdentityPlan {
    pub(super) authoritative: Option<WatchFeedIdentity>,
    pub(super) legacy_series_stable_id: String,
    pub(super) legacy_episode_stable_id: String,
}

#[derive(Debug, Clone)]
pub(super) struct WatchFeedEpisodeSource {
    episode: EpisodeRecord,
}

struct WatchFeedEpisodeProjection {
    items: Vec<WatchFeedItemRecord>,
    chapters_by_id: HashMap<i64, ChapterRecord>,
    revisions_by_id: HashMap<i64, ChapterRevisionRecord>,
    latest_revisions_by_chapter: HashMap<i64, ChapterRevisionRecord>,
    question_candidates: Vec<QuestionCandidateRecord>,
    assets_by_chapter: HashMap<i64, Vec<ChapterAssetRecord>>,
}

pub(super) fn watch_feed_identity_plan(
    media_path: &str,
    context: Option<&MediaMetadataContext>,
) -> WatchFeedIdentityPlan {
    let authoritative = context.and_then(|context| {
        let item = context.item.as_ref()?;
        let valid_episode = context.group.kind == StoredMetadataKind::Series
            && context.group.tmdb_id > 0
            && item.kind == StoredMetadataKind::Episode
            && item.tmdb_id > 0
            && item
                .series_tmdb_id
                .map(|series_tmdb_id| series_tmdb_id == context.group.tmdb_id)
                .unwrap_or(true)
            && item.season.is_some_and(|season| season > 0)
            && item.episode.is_some_and(|episode| episode > 0);
        if !valid_episode {
            return None;
        }

        let season = item.season?;
        let episode = item.episode?;
        Some(WatchFeedIdentity {
            series_stable_id: format!("tmdb:tv:{}", context.group.tmdb_id),
            episode_stable_id: format!("s{season:02}e{episode:02}"),
        })
    });

    WatchFeedIdentityPlan {
        authoritative,
        legacy_series_stable_id: format!("media-series:{media_path}"),
        legacy_episode_stable_id: media_path.to_string(),
    }
}

pub(super) fn resolve_watch_feed_episodes(
    repository: &Repository,
    plan: &WatchFeedIdentityPlan,
) -> Result<Vec<WatchFeedEpisodeSource>, AcpError> {
    let mut sources = Vec::with_capacity(2);

    if let Some(identity) = &plan.authoritative {
        let series = repository
            .get_series_by_stable_id(&identity.series_stable_id)
            .map_err(|error| watch_feed_database_error("read watch feed series", &error))?;
        if let Some(series) = series {
            if let Some(episode) = repository
                .get_episode_by_stable_id(series.id, &identity.episode_stable_id)
                .map_err(|error| watch_feed_database_error("read watch feed episode", &error))?
            {
                sources.push(WatchFeedEpisodeSource { episode });
            }
        }
    }

    let legacy_series = repository
        .get_series_by_stable_id(&plan.legacy_series_stable_id)
        .map_err(|error| watch_feed_database_error("read legacy watch feed series", &error))?;
    if let Some(series) = legacy_series {
        if let Some(episode) = repository
            .get_episode_by_stable_id(series.id, &plan.legacy_episode_stable_id)
            .map_err(|error| watch_feed_database_error("read legacy watch feed episode", &error))?
        {
            if sources.iter().all(|source| source.episode.id != episode.id) {
                sources.push(WatchFeedEpisodeSource { episode });
            }
        }
    }

    Ok(sources)
}

fn load_watch_feed_episode_projection(
    repository: &Repository,
    episode_id: i64,
) -> Result<WatchFeedEpisodeProjection, AcpError> {
    let items = repository
        .list_watch_feed_items_by_episode(episode_id)
        .map_err(|error| watch_feed_database_error("list watch feed items", &error))?;
    let chapters = repository
        .list_chapters_by_episode(episode_id)
        .map_err(|error| watch_feed_database_error("list watch feed chapters", &error))?;
    let question_candidates = repository
        .list_question_candidates_by_episode(episode_id)
        .map_err(|error| watch_feed_database_error("list watch feed questions", &error))?;

    let chapters_by_id: HashMap<_, _> = chapters
        .into_iter()
        .map(|chapter| (chapter.id, chapter))
        .collect();
    let mut revisions_by_id = HashMap::new();
    let mut latest_revisions_by_chapter = HashMap::new();
    let mut assets_by_chapter = HashMap::new();

    for chapter in chapters_by_id.values() {
        if let Some(revision) = repository
            .get_latest_chapter_revision(chapter.id)
            .map_err(|error| watch_feed_database_error("read latest chapter revision", &error))?
        {
            latest_revisions_by_chapter.insert(chapter.id, revision.clone());
            revisions_by_id.insert(revision.id, revision);
        }
        let assets = repository
            .list_chapter_assets_by_chapter(chapter.id)
            .map_err(|error| watch_feed_database_error("list chapter assets", &error))?;
        assets_by_chapter.insert(chapter.id, assets);
    }

    for item in &items {
        if let Some(revision_id) = item.revision_id {
            if let Entry::Vacant(entry) = revisions_by_id.entry(revision_id) {
                if let Some(revision) = repository
                    .get_chapter_revision(revision_id)
                    .map_err(|error| watch_feed_database_error("read chapter revision", &error))?
                {
                    entry.insert(revision);
                }
            }
        }
    }

    Ok(WatchFeedEpisodeProjection {
        items,
        chapters_by_id,
        revisions_by_id,
        latest_revisions_by_chapter,
        question_candidates,
        assets_by_chapter,
    })
}

fn watch_feed_item_dedupe_key(item: &WatchFeedItemRecord) -> String {
    if !item.dedupe_key.trim().is_empty() {
        return format!("dedupe:{}", item.dedupe_key);
    }
    format!(
        "fallback:{}:{}:{}:{}:{}:{}",
        item.item_type,
        item.chapter_id.unwrap_or_default(),
        item.task_id.unwrap_or_default(),
        item.content_version,
        item.spoiler_level,
        item.content
    )
}

pub(super) fn load_watch_feed_projection(
    repository: &Repository,
    sources: &[WatchFeedEpisodeSource],
) -> Result<Vec<AcpWatchFeedItem>, AcpError> {
    let projections = sources
        .iter()
        .map(|source| load_watch_feed_episode_projection(repository, source.episode.id))
        .collect::<Result<Vec<_>, _>>()?;
    let source_items = projections
        .iter()
        .map(|projection| projection.items.clone())
        .collect::<Vec<_>>();
    let selected = merge_watch_feed_item_records(&source_items);
    let mut mapped = Vec::with_capacity(selected.len());

    for (source_index, item) in selected {
        let projection = &projections[source_index];
        let chapter = item
            .chapter_id
            .and_then(|id| projection.chapters_by_id.get(&id));
        let revision = item
            .revision_id
            .and_then(|id| projection.revisions_by_id.get(&id))
            .or_else(|| {
                item.chapter_id
                    .and_then(|id| projection.latest_revisions_by_chapter.get(&id))
            });
        let question_candidate = projection.question_candidates.iter().find(|candidate| {
            item.item_type == "question"
                && candidate.episode_id == item.episode_id
                && candidate.chapter_id == item.chapter_id
                && candidate.task_id == item.task_id
                && candidate.question == item.content
        });
        let assets = item
            .chapter_id
            .and_then(|id| projection.assets_by_chapter.get(&id))
            .map(Vec::as_slice)
            .unwrap_or_default();
        let (screenshot_refs, cover_ref) = opaque_asset_refs(assets);
        mapped.push(map_watch_feed_item(
            &item,
            chapter,
            revision,
            question_candidate,
            screenshot_refs,
            cover_ref,
        ));
    }

    mapped.sort_by(|left, right| {
        left.published_at_ms
            .unwrap_or_default()
            .cmp(&right.published_at_ms.unwrap_or_default())
            .then_with(|| left.id.cmp(&right.id))
    });
    Ok(mapped)
}

/// Merge sources in caller order. The caller supplies authoritative data
/// before legacy data, so the first equivalent row wins deterministically.
pub(super) fn merge_watch_feed_item_records(
    sources: &[Vec<WatchFeedItemRecord>],
) -> Vec<(usize, WatchFeedItemRecord)> {
    let mut selected = Vec::new();
    let mut seen_dedupe_keys = HashSet::new();
    let mut seen_ids = HashSet::new();

    for (source_index, source) in sources.iter().enumerate() {
        for item in source {
            if !seen_ids.insert(item.id)
                || !seen_dedupe_keys.insert(watch_feed_item_dedupe_key(item))
            {
                continue;
            }
            selected.push((source_index, item.clone()));
        }
    }
    selected
}

pub(super) fn empty_watch_feed_response() -> AcpWatchFeedResponse {
    AcpWatchFeedResponse {
        source: AcpWatchFeedSource::Empty,
        items: Vec::new(),
    }
}

fn watch_feed_database_error(
    operation: &'static str,
    error: &dawnsight_library::DatabaseError,
) -> AcpError {
    tracing::warn!(
        code = ?error.code,
        details = ?error.details,
        operation,
        "watch feed database read failed"
    );
    AcpError::internal(Some(operation))
}

pub(super) fn map_watch_feed_item(
    item: &WatchFeedItemRecord,
    chapter: Option<&ChapterRecord>,
    revision: Option<&ChapterRevisionRecord>,
    question_candidate: Option<&QuestionCandidateRecord>,
    screenshot_refs: Vec<String>,
    cover_ref: Option<String>,
) -> AcpWatchFeedItem {
    AcpWatchFeedItem {
        id: item.id,
        episode_id: item.episode_id,
        chapter_id: item.chapter_id,
        revision_id: item.revision_id,
        task_id: item.task_id,
        item_type: item.item_type.clone(),
        source: item.source.clone(),
        content: item.content.clone(),
        spoiler_level: item.spoiler_level.clone(),
        content_version: item.content_version.clone(),
        published_at_ms: item.published_at_ms,
        chapter: chapter.map(|chapter| AcpWatchFeedChapter {
            id: chapter.id,
            start_ms: chapter.start_ms,
            end_ms: chapter.end_ms,
            spoiler_level: chapter.spoiler_level.clone(),
            title: chapter.title.clone(),
            mainline: chapter.mainline.clone(),
            status: chapter.status.clone(),
        }),
        revision: revision.map(|revision| AcpWatchFeedRevision {
            id: revision.id,
            revision_number: revision.revision_number,
            revision_type: revision.revision_type.clone(),
            content: revision.content.clone(),
            source: revision.source.clone(),
            prompt_version: revision.prompt_version.clone(),
            validation_report: revision.validation_report.clone(),
            status: revision.status.clone(),
        }),
        question_candidate: question_candidate.map(|candidate| AcpWatchFeedQuestionCandidate {
            id: candidate.id,
            question: candidate.question.clone(),
            source: candidate.source.clone(),
            spoiler_level: candidate.spoiler_level.clone(),
            batch_key: candidate.batch_key.clone(),
            is_user_defined: candidate.is_user_defined,
            selected_at_ms: candidate.selected_at_ms,
        }),
        screenshot_refs,
        cover_ref,
    }
}

pub(super) fn opaque_asset_refs(assets: &[ChapterAssetRecord]) -> (Vec<String>, Option<String>) {
    let screenshot_refs = assets
        .iter()
        .filter(|asset| asset.asset_type.eq_ignore_ascii_case("screenshot"))
        .map(opaque_asset_ref)
        .collect();
    let cover_ref = assets
        .iter()
        .find(|asset| asset.asset_type.eq_ignore_ascii_case("cover"))
        .map(opaque_asset_ref);
    (screenshot_refs, cover_ref)
}

/// Asset paths are native resources and never cross the Tauri business DTO.
/// The ID is enough for a later resource bridge to resolve them safely.
fn opaque_asset_ref(asset: &ChapterAssetRecord) -> String {
    format!("chapter-asset:{}", asset.id)
}
