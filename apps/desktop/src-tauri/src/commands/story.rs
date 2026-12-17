//! Tauri commands for the user-facing 「剧情档案」 (Story Archive) workspace.
//!
//! Reads and manages structured story memory from Dawnsight's shared SQLite
//! database while strictly enforcing spoiler boundaries and locking user
//! corrections (`source = "user"` / `source_agent = "user"`) against future
//! automated agent overwrites.

pub(crate) mod backfill;
pub(crate) mod knowledge;
pub(crate) mod research;
pub(crate) mod watched;
use std::collections::HashSet;
use std::path::Path;
use tauri::Manager;

use dawnsight_library::{
    discover_library_root_for_media, load_library_index, parse_filename, resolve_media_in_index,
    resolve_series_stable_id, spoiler_cutoff_ms, Database, DatabaseError, DatabaseErrorCode,
    MediaGroupKind, MediaMetadataContext, StoredMetadataKind, StoryArchiveSnapshot,
    StoryClaimRecord, StoryClearReport, StoryEntityInput, StoryEntityRecord, StoryEvidenceRecord,
    StorySpoilerScope, UserStoryClaimUpdate, UserStoryEntityUpdate, USER_SOURCE_TAG,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::library::{LibraryError, LibraryErrorCode};
use crate::state::{watch::open_library_database as open_story_db, AppState};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryCoverageDto {
    pub watched_ms: Option<u64>,
    pub total_episodes: usize,
    pub episodes_in_scope: usize,
    pub indexed_subtitle_episodes: usize,
    pub analyzed_chapter_episodes: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryStatsDto {
    pub entity_count: usize,
    pub event_count: usize,
    pub relation_count: usize,
    pub foreshadow_open_count: usize,
    pub foreshadow_resolved_count: usize,
    pub inferred_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryEntityDto {
    pub id: i64,
    pub kind: String,
    pub display_name: String,
    pub aliases: Vec<String>,
    pub summary: Option<String>,
    pub first_seen_season: Option<u32>,
    pub first_seen_episode: Option<u32>,
    pub first_seen_ms: Option<u64>,
    pub source: String,
    pub user_locked: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryEvidenceDto {
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
    pub quote: Option<String>,
    pub media_type: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrenceDto {
    pub season: u32,
    pub episode: u32,
    pub position_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryClaimDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub occurred: Option<OccurrenceDto>,
    pub id: i64,
    pub kind: String,
    pub epistemic: String,
    pub status: String,
    pub subject_name: Option<String>,
    pub object_name: Option<String>,
    pub predicate: Option<String>,
    pub title: String,
    pub summary: String,
    pub revealed_season: u32,
    pub revealed_episode: u32,
    pub revealed_ms: u64,
    pub confidence: f64,
    pub source_agent: String,
    pub user_locked: bool,
    pub evidence: Vec<StoryEvidenceDto>,
    pub known_by: Vec<knowledge::KnownBy>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryArchiveDto {
    pub series_stable_id: String,
    pub series_title: String,
    pub is_series: bool,
    pub current_season: u32,
    pub current_episode: u32,
    pub position_ms: u64,
    pub scope_mode: String,
    pub coverage: StoryCoverageDto,
    pub stats: StoryStatsDto,
    pub entities: Vec<StoryEntityDto>,
    pub claims: Vec<StoryClaimDto>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryClearReportDto {
    pub claims_deleted: usize,
    pub entities_deleted: usize,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryClaimUpdateInput {
    pub media_path: String,
    pub claim_id: i64,
    pub title: String,
    pub summary: String,
    pub status: String,
    pub predicate: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoryEntityUpdateInput {
    pub media_path: String,
    pub entity_id: i64,
    pub display_name: String,
    pub kind: String,
    pub summary: Option<String>,
}

struct ResolvedMediaSeries {
    index: Option<(std::path::PathBuf, dawnsight_library::LibraryIndex)>,
    series_stable_id: String,
    series_title: String,
    is_series: bool,
    current_season: u32,
    current_episode: u32,
    episodes: Vec<(u32, u32)>,
    metadata: Option<MediaMetadataContext>,
}

fn map_db_error(context: &str, error: DatabaseError) -> LibraryError {
    tracing::warn!(
        context,
        code = ?error.code,
        details = ?error.details,
        "story archive database operation failed"
    );
    match error.code {
        DatabaseErrorCode::InvalidInput => LibraryError {
            code: LibraryErrorCode::InvalidInput,
            message: error.message,
            details: error.details,
        },
        _ => LibraryError::storage_failed(error.details.as_deref()),
    }
}

fn resolve_media_series(
    service: &crate::library::MediaLibraryService,
    media_path: &str,
) -> Result<ResolvedMediaSeries, LibraryError> {
    let trimmed = media_path.trim();
    if trimmed.is_empty() {
        return Err(LibraryError::invalid_input("请先打开要查看剧情档案的视频"));
    }
    let path = Path::new(trimmed);
    let is_remote = trimmed.starts_with("http://") || trimmed.starts_with("https://");

    if is_remote {
        let series_stable_id = resolve_series_stable_id(None, None, Some(trimmed), path);
        return Ok(ResolvedMediaSeries {
            series_stable_id,
            series_title: "当前在线视频".to_string(),
            is_series: false,
            current_season: 1,
            current_episode: 1,
            episodes: vec![(1, 1)],
            metadata: None,
            index: None,
        });
    }

    let root = discover_library_root_for_media(path);
    let index = root
        .as_deref()
        .and_then(|root_dir| load_library_index(root_dir).ok().flatten());
    let resolved = match (root.as_deref(), index.as_ref()) {
        (Some(root_dir), Some(idx)) => resolve_media_in_index(idx, path, root_dir).ok().flatten(),
        _ => None,
    };

    let group_key = resolved.as_ref().map(|(_, group)| group.key.clone());
    let metadata = service
        .context_for_media(trimmed.to_string())
        .ok()
        .flatten();

    let mut series_stable_id =
        resolve_series_stable_id(index.as_ref(), group_key.as_deref(), None, path);
    if !series_stable_id.starts_with("tmdb:") {
        if let Some(ctx) = metadata.as_ref() {
            if ctx.group.tmdb_id > 0 {
                series_stable_id = match ctx.group.kind {
                    StoredMetadataKind::Movie => format!("tmdb:movie:{}", ctx.group.tmdb_id),
                    StoredMetadataKind::Series | StoredMetadataKind::Episode => {
                        format!("tmdb:tv:{}", ctx.group.tmdb_id)
                    }
                };
            }
        }
    }

    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let parsed = parse_filename(&file_name);

    let current_season = resolved
        .as_ref()
        .and_then(|(file, _)| file.season)
        .or(parsed.season)
        .unwrap_or(1);
    let current_episode = resolved
        .as_ref()
        .and_then(|(file, _)| file.episode)
        .or(parsed.episode)
        .unwrap_or(1);

    let is_series = resolved
        .as_ref()
        .is_some_and(|(_, group)| group.kind == MediaGroupKind::Series)
        || metadata
            .as_ref()
            .is_some_and(|ctx| ctx.group.kind == StoredMetadataKind::Series)
        || parsed.episode.is_some();

    let series_title = metadata
        .as_ref()
        .and_then(|ctx| {
            ctx.group
                .title_zh
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .or_else(|| {
                    let t = ctx.group.title.trim();
                    if t.is_empty() {
                        None
                    } else {
                        Some(t)
                    }
                })
        })
        .map(str::to_string)
        .or_else(|| {
            resolved
                .as_ref()
                .map(|(_, group)| group.display_name.trim())
                .filter(|title| !title.is_empty())
                .map(str::to_string)
        })
        .or_else(|| {
            let title = parsed.key.trim();
            if title.is_empty() {
                None
            } else {
                Some(title.to_string())
            }
        })
        .or_else(|| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().to_string())
        })
        .unwrap_or_else(|| "当前视频".to_string());

    let mut episode_set: HashSet<(u32, u32)> = HashSet::new();
    if let (Some(idx), Some(key)) = (index.as_ref(), group_key.as_deref()) {
        for file in idx.files.iter().filter(|file| file.group_key == key) {
            if let Some(ep) = file.episode {
                episode_set.insert((file.season.unwrap_or(1), ep));
            }
        }
    }
    if episode_set.is_empty() {
        episode_set.insert((current_season, current_episode));
    }
    let mut episodes: Vec<(u32, u32)> = episode_set.into_iter().collect();
    episodes.sort_unstable();

    Ok(ResolvedMediaSeries {
        series_stable_id,
        series_title,
        is_series,
        current_season,
        current_episode,
        episodes,
        metadata,
        index: root.zip(index),
    })
}

fn sanitize_neutral_character_name(raw: &str) -> Option<String> {
    let primary = raw
        .split(['/', '／', '|'])
        .next()
        .unwrap_or(raw)
        .trim()
        .trim_end_matches(['(', '（', '[', '【']);
    let cleaned = primary.trim();
    if cleaned.is_empty() || cleaned.chars().count() > 60 {
        return None;
    }
    Some(cleaned.to_string())
}

fn seed_neutral_cast_from_metadata(
    database: &mut Database,
    series_stable_id: &str,
    metadata: &MediaMetadataContext,
) -> Result<(), LibraryError> {
    if database
        .repository()
        .has_seeded_story_entities(series_stable_id)
        .map_err(|e| map_db_error("read neutral cast", e))?
    {
        return Ok(());
    }
    let mut seeds = Vec::new();
    let mut seen = HashSet::new();

    if let Some(wiki) = metadata.wiki.as_ref() {
        for character in wiki.zh_cast.iter().chain(wiki.characters.iter()).take(32) {
            let Some(name) = sanitize_neutral_character_name(&character.name) else {
                continue;
            };
            let key = dawnsight_library::normalize_story_key(&name);
            if key.is_empty() || !seen.insert(key) {
                continue;
            }
            let actor = character.actor.trim();
            seeds.push(StoryEntityInput {
                name,
                kind: "character".to_string(),
                aliases: Vec::new(),
                summary: (!actor.is_empty()).then(|| format!("演员：{actor}")),
                first_seen_season: None,
                first_seen_episode: None,
                first_seen_ms: None,
                source: "metadata_cast".to_string(),
            });
        }
    }

    for member in metadata.group.cast.iter().take(24) {
        let Some(name) = sanitize_neutral_character_name(&member.character) else {
            continue;
        };
        let key = dawnsight_library::normalize_story_key(&name);
        if key.is_empty() || !seen.insert(key) {
            continue;
        }
        let actor = member.name.trim();
        seeds.push(StoryEntityInput {
            name,
            kind: "character".to_string(),
            aliases: Vec::new(),
            summary: (!actor.is_empty()).then(|| format!("演员：{actor}")),
            first_seen_season: None,
            first_seen_episode: None,
            first_seen_ms: None,
            source: "metadata_cast".to_string(),
        });
    }

    if !seeds.is_empty() {
        database
            .seed_story_entities(series_stable_id, &seeds)
            .map_err(|e| map_db_error("seed neutral cast", e))?;
    }
    Ok(())
}

/// Cache-only. Opening a file does not authorize analysis or start an ACP engine.
#[tauri::command]
pub(crate) async fn story_prepare(
    app: tauri::AppHandle,
    media_path: String,
) -> Result<Option<String>, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let (epoch, file, _) = watched::active(&state, &media_path)?;
        let resolved = resolve_media_series(&state.library, &media_path)?;
        if !resolved.is_series || !resolved.series_stable_id.starts_with("tmdb:tv:") {
            return Ok(None);
        }
        let mut db = open_story_db()?;
        if watched::active(&state, &media_path)?.0 != epoch
            || dawnsight_core::media_source::FileRevision::read(&file.canonical)
                .ok()
                .as_ref()
                != Some(&*file)
        {
            return Ok(None);
        }
        if let Some(metadata) = resolved.metadata.as_ref() {
            seed_neutral_cast_from_metadata(&mut db, &resolved.series_stable_id, metadata)?;
        }
        Ok(Some(resolved.series_stable_id))
    })
    .await
    .map_err(|_| LibraryError::internal(None))?
}

fn parse_scope_mode(
    scope_mode: Option<&str>,
    season: u32,
    episode: u32,
    position_ms: u64,
) -> (StorySpoilerScope, &'static str) {
    match scope_mode
        .map(str::trim)
        .unwrap_or("up_to_anchor")
        .to_ascii_lowercase()
        .as_str()
    {
        "current_episode" | "up_to_episode" => (
            StorySpoilerScope::UpToEpisode { season, episode },
            "current_episode",
        ),
        "full_series" => (StorySpoilerScope::FullSeries, "full_series"),
        _ => (
            StorySpoilerScope::UpToAnchor {
                season,
                episode,
                position_ms: spoiler_cutoff_ms(position_ms, None),
            },
            "up_to_anchor",
        ),
    }
}

fn map_entity_dto(entity: StoryEntityRecord) -> StoryEntityDto {
    let user_locked = entity.source == USER_SOURCE_TAG;
    StoryEntityDto {
        id: entity.id,
        kind: entity.kind,
        display_name: entity.display_name,
        aliases: entity.aliases,
        summary: entity.summary,
        first_seen_season: entity.first_seen_season,
        first_seen_episode: entity.first_seen_episode,
        first_seen_ms: entity.first_seen_ms,
        source: entity.source,
        user_locked,
    }
}

fn map_evidence_dto(item: StoryEvidenceRecord) -> StoryEvidenceDto {
    StoryEvidenceDto {
        season: item.season,
        episode: item.episode,
        start_ms: item.start_ms,
        end_ms: item.end_ms,
        quote: item.quote,
        media_type: item.media_type,
    }
}

fn map_claim_dto(claim: StoryClaimRecord, scope: Option<StorySpoilerScope>) -> StoryClaimDto {
    // Only expose a complete, in-scope occurrence. An edit response has
    // no authorized viewing scope and must not reveal additional moments.
    let occurred = scope.and_then(|limit| {
        let season = claim.occurred_season?;
        let episode = claim.occurred_episode?;
        let position_ms = claim.occurred_ms?;
        limit
            .allows_moment(season, episode, position_ms)
            .then_some(OccurrenceDto {
                season,
                episode,
                position_ms,
            })
    });
    let user_locked = claim.source_agent == USER_SOURCE_TAG;
    StoryClaimDto {
        occurred,
        id: claim.id,
        kind: claim.kind,
        epistemic: claim.epistemic,
        status: claim.status,
        subject_name: claim.subject_name,
        object_name: claim.object_name,
        predicate: claim.predicate,
        title: claim.title,
        summary: claim.summary,
        revealed_season: claim.revealed_season,
        revealed_episode: claim.revealed_episode,
        revealed_ms: claim.revealed_ms,
        confidence: claim.confidence,
        source_agent: claim.source_agent,
        user_locked,
        known_by: Vec::new(),
        evidence: claim.evidence.into_iter().map(map_evidence_dto).collect(),
    }
}

fn build_archive_dto(
    resolved: &ResolvedMediaSeries,
    position_ms: u64,
    scope: StorySpoilerScope,
    scope_mode: &str,
    snapshot: StoryArchiveSnapshot,
) -> StoryArchiveDto {
    let episodes_in_scope = resolved
        .episodes
        .iter()
        .filter(|(s, e)| scope.allows_moment(*s, *e, 0))
        .count();

    let mut event_count = 0;
    let mut relation_count = 0;
    let mut foreshadow_open_count = 0;
    let mut foreshadow_resolved_count = 0;
    let mut inferred_count = 0;

    for claim in &snapshot.claims {
        match claim.kind.as_str() {
            "relation" => relation_count += 1,
            "foreshadow" => {
                if claim.status == "resolved" || claim.status == "superseded" {
                    foreshadow_resolved_count += 1;
                } else {
                    foreshadow_open_count += 1;
                }
            }
            _ => event_count += 1,
        }
        if claim.epistemic == "inferred" && !claim.is_user_confirmed() {
            inferred_count += 1;
        }
    }

    let entities: Vec<StoryEntityDto> = snapshot.entities.into_iter().map(map_entity_dto).collect();
    let claims: Vec<StoryClaimDto> = snapshot
        .claims
        .into_iter()
        .map(|item| map_claim_dto(item, Some(scope)))
        .collect();

    StoryArchiveDto {
        series_stable_id: resolved.series_stable_id.clone(),
        series_title: resolved.series_title.clone(),
        is_series: resolved.is_series,
        current_season: resolved.current_season,
        current_episode: resolved.current_episode,
        position_ms,
        scope_mode: scope_mode.to_string(),
        coverage: StoryCoverageDto {
            watched_ms: None,
            total_episodes: resolved.episodes.len(),
            episodes_in_scope,
            indexed_subtitle_episodes: snapshot.indexed_subtitle_episodes,
            analyzed_chapter_episodes: snapshot.analyzed_chapter_episodes,
        },
        stats: StoryStatsDto {
            entity_count: entities.len(),
            event_count,
            relation_count,
            foreshadow_open_count,
            foreshadow_resolved_count,
            inferred_count,
        },
        entities,
        claims,
    }
}

#[tauri::command]
pub async fn story_archive_get(
    app: tauri::AppHandle,
    media_path: String,
    position_ms: u64,
    scope_mode: Option<String>,
) -> Result<StoryArchiveDto, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let mode = scope_mode
            .as_deref()
            .unwrap_or("up_to_anchor")
            .trim()
            .to_ascii_lowercase();
        if matches!(mode.as_str(), "strict" | "rewatch") {
            let (epoch, file, actual) = watched::active(&state, &media_path)?;
            state.flush_watched()?;
            let resolved = resolve_media_series(&state.library, &media_path)?;
            let db = open_story_db()?;
            let dto = watched::archive(&db, &resolved, &file, actual.min(position_ms), &mode)?;
            let (now, _, position) = watched::active(&state, &media_path)?;
            if now != epoch
                || (mode == "strict" && position < dto.position_ms)
                || dawnsight_core::media_source::FileRevision::read(Path::new(&media_path))
                    .ok()
                    .as_ref()
                    != Some(&file)
            {
                return Err(LibraryError::invalid_input(
                    "播放内容已变化，请刷新剧情档案",
                ));
            }
            return Ok(dto);
        }
        if !matches!(
            mode.as_str(),
            "up_to_anchor" | "up_to_episode" | "current_episode" | "full_series"
        ) {
            return Err(LibraryError::invalid_input("请选择有效的剧情档案范围"));
        }
        let resolved = resolve_media_series(&state.library, &media_path)?;
        let mut database = open_story_db()?;
        if let Some(ref metadata) = resolved.metadata {
            if let Err(error) =
                seed_neutral_cast_from_metadata(&mut database, &resolved.series_stable_id, metadata)
            {
                tracing::warn!(details=?error.details, "story archive neutral cast seed failed");
            }
        }
        let (scope, normalized_mode) = parse_scope_mode(
            scope_mode.as_deref(),
            resolved.current_season,
            resolved.current_episode,
            position_ms,
        );
        let snapshot = database
            .repository()
            .load_story_archive(&resolved.series_stable_id, scope)
            .map_err(|error| map_db_error("story_archive_get", error))?;
        let mut dto = build_archive_dto(&resolved, position_ms, scope, normalized_mode, snapshot);
        // No look-ahead grace for a character's knowledge.
        let limit = match scope {
            StorySpoilerScope::UpToAnchor {
                season, episode, ..
            } => StorySpoilerScope::UpToAnchor {
                season,
                episode,
                position_ms,
            },
            other => other,
        };
        knowledge::attach(
            &database,
            &resolved,
            &mut dto,
            limit,
            knowledge::Sources::Current(Path::new(&media_path)),
        )?;
        Ok(dto)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story archive get join: {error}"))))?
}

#[tauri::command]
pub async fn story_claim_update(
    state: State<'_, AppState>,
    input: StoryClaimUpdateInput,
) -> Result<StoryClaimDto, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_media_series(&service, &input.media_path)?;
        let mut database = open_story_db()?;
        let updated = database
            .user_update_story_claim(
                &resolved.series_stable_id,
                input.claim_id,
                &UserStoryClaimUpdate {
                    title: input.title,
                    summary: input.summary,
                    status: input.status,
                    predicate: input.predicate,
                },
            )
            .map_err(|error| map_db_error("story_claim_update", error))?;
        Ok(map_claim_dto(updated, None))
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story claim update join: {error}"))))?
}

#[tauri::command]
pub async fn story_claim_delete(
    state: State<'_, AppState>,
    media_path: String,
    claim_id: i64,
) -> Result<bool, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_media_series(&service, &media_path)?;
        let mut database = open_story_db()?;
        database
            .user_delete_story_claim(&resolved.series_stable_id, claim_id)
            .map_err(|error| map_db_error("story_claim_delete", error))
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story claim delete join: {error}"))))?
}

#[tauri::command]
pub async fn story_entity_update(
    state: State<'_, AppState>,
    input: StoryEntityUpdateInput,
) -> Result<StoryEntityDto, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_media_series(&service, &input.media_path)?;
        let mut database = open_story_db()?;
        let updated = database
            .user_update_story_entity(
                &resolved.series_stable_id,
                input.entity_id,
                &UserStoryEntityUpdate {
                    display_name: input.display_name,
                    kind: input.kind,
                    summary: input.summary,
                },
            )
            .map_err(|error| map_db_error("story_entity_update", error))?;
        Ok(map_entity_dto(updated))
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story entity update join: {error}"))))?
}

#[tauri::command]
pub async fn story_entity_delete(
    state: State<'_, AppState>,
    media_path: String,
    entity_id: i64,
) -> Result<bool, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_media_series(&service, &media_path)?;
        let mut database = open_story_db()?;
        database
            .user_delete_story_entity(&resolved.series_stable_id, entity_id)
            .map_err(|error| map_db_error("story_entity_delete", error))
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story entity delete join: {error}"))))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AliasEdit {
    media_path: String,
    series: String,
    entity_id: i64,
    alias: String,
    remove: bool,
}
#[tauri::command]
pub(crate) async fn story_alias_edit(
    app: tauri::AppHandle,
    input: AliasEdit,
) -> Result<(), LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let (epoch, file, position) = watched::active(&state, &input.media_path)?;
        let mut db = open_story_db()?;
        let verified = watched::verified_series(&state, &db, &input.media_path, &file)?;
        let (now, _, anchor) = watched::active(&state, &input.media_path)?;
        if verified.id != input.series || now != epoch || anchor < position {
            return Err(LibraryError::invalid_input("剧集或进度已变化，请刷新档案"));
        }
        let (season, episode) = verified.current;
        db.set_character_alias(
            &input.series,
            input.entity_id,
            &input.alias,
            (season, episode, position),
            input.remove,
        )
        .map_err(|e| map_db_error("edit character alias", e))
    })
    .await
    .map_err(|_| LibraryError::internal(None))?
}

#[tauri::command]
pub async fn story_memory_clear(
    state: State<'_, AppState>,
    media_path: String,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<StoryClearReportDto, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let resolved = resolve_media_series(&service, &media_path)?;
        let mut database = open_story_db()?;
        let episode_target = match (season, episode) {
            (Some(s), Some(e)) => Some((s, e)),
            (None, None) => None,
            _ => {
                return Err(LibraryError::invalid_input(
                    "清理单集剧情记忆时需要同时提供季数和集数",
                ));
            }
        };
        let StoryClearReport {
            claims_deleted,
            entities_deleted,
        } = database
            .clear_story_memory(&resolved.series_stable_id, episode_target)
            .map_err(|error| map_db_error("story_memory_clear", error))?;
        Ok(StoryClearReportDto {
            claims_deleted,
            entities_deleted,
        })
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("story memory clear join: {error}"))))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::{
        model::IndexedMediaFile, GroupResolution, LibraryIndex, MediaGroup, MediaLibraryService,
        MetadataMediaType,
    };

    #[test]
    fn resolve_media_series_matches_mcp_tmdb_stable_id_and_counts_episodes() {
        let dir = std::env::temp_dir().join(format!(
            "dawnsight-story-cmd-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let show_dir = dir.join("Show");
        let meta_dir = dir.join(".dawnsight");
        std::fs::create_dir_all(&show_dir).expect("create show dir");
        std::fs::create_dir_all(&meta_dir).expect("create meta dir");
        let index_path = meta_dir.join("index.json");

        let ep5 = show_dir.join("Show.S01E05.mkv");
        let ep6 = show_dir.join("Show.S01E06.mkv");
        std::fs::write(&ep5, b"fake").expect("write ep5");
        std::fs::write(&ep6, b"fake").expect("write ep6");

        let mut index = LibraryIndex {
            schema_version: 1,
            root: dir.to_string_lossy().into_owned(),
            updated_at_ms: 1_700_000_000_000,
            groups: vec![MediaGroup {
                key: "show".to_string(),
                display_name: "测试剧集".to_string(),
                kind: MediaGroupKind::Series,
                files: vec![
                    "Show/Show.S01E05.mkv".to_string(),
                    "Show/Show.S01E06.mkv".to_string(),
                ],
                manual_title: None,
                resolution: GroupResolution::Matched {
                    tmdb_id: 777,
                    media_type: MetadataMediaType::Tv,
                },
            }],
            files: vec![
                IndexedMediaFile {
                    relative_path: "Show/Show.S01E05.mkv".to_string(),
                    file_name: "Show.S01E05.mkv".to_string(),
                    group_key: "show".to_string(),
                    season: Some(1),
                    episode: Some(5),
                    size_bytes: 4,
                    modified_at_ms: 1_700_000_000_000,
                },
                IndexedMediaFile {
                    relative_path: "Show/Show.S01E06.mkv".to_string(),
                    file_name: "Show.S01E06.mkv".to_string(),
                    group_key: "show".to_string(),
                    season: Some(1),
                    episode: Some(6),
                    size_bytes: 4,
                    modified_at_ms: 1_700_000_000_000,
                },
            ],
        };
        for file in &mut index.files {
            file.modified_at_ms = dir
                .join(&file.relative_path)
                .metadata()
                .unwrap()
                .modified()
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis();
        }
        std::fs::write(
            &index_path,
            serde_json::to_vec_pretty(&index).expect("serialize index"),
        )
        .expect("write index.json");

        let service = MediaLibraryService::new();
        let resolved = resolve_media_series(&service, &ep6.to_string_lossy()).expect("resolve ep6");
        assert_eq!(resolved.series_stable_id, "tmdb:tv:777");
        assert_eq!(resolved.series_title, "测试剧集");
        assert!(resolved.is_series);
        assert_eq!(resolved.current_season, 1);
        assert_eq!(resolved.current_episode, 6);
        assert_eq!(resolved.episodes, vec![(1, 5), (1, 6)]);

        let mut db = Database::open_in_memory().unwrap();
        let rev = |p: &Path| dawnsight_core::media_source::FileRevision::read(p).unwrap();
        let file = rev(&ep6);
        let key = crate::state::watch::media_key;
        db.record_playback([
            (key(&rev(&ep5)).as_str(), false, 300, 500),
            (key(&file).as_str(), false, 700, 800),
        ])
        .unwrap();
        // The fact and the person are visible in E06. Only the proof of
        // what they knew belongs to E05 and must disappear on ambiguity.
        let sub = ep5.with_extension("srt");
        std::fs::write(&sub, "1\n00:00:00,300 --> 00:00:00,500\n原句\n").unwrap();
        db.record_story_memory(
            "tmdb:tv:777",
            &[StoryEntityInput {
                name: "林".into(),
                kind: "character".into(),
                summary: None,
                aliases: vec![],
                first_seen_season: Some(1),
                first_seen_episode: Some(6),
                first_seen_ms: Some(705),
                source: "chat".into(),
            }],
            &[dawnsight_library::StoryClaimInput {
                kind: "fact".into(),
                epistemic: "observed".into(),
                status: "active".into(),
                subject_name: None,
                object_name: None,
                predicate: None,
                title: "信件".into(),
                summary: "信件被寄出".into(),
                revealed_season: 1,
                revealed_episode: 6,
                revealed_ms: 770,
                occurred_season: None,
                occurred_episode: None,
                occurred_ms: None,
                confidence: 1.,
                source_agent: "chat".into(),
                evidence: vec![dawnsight_library::StoryEvidenceInput {
                    season: 1,
                    episode: 6,
                    start_ms: 710,
                    end_ms: Some(750),
                    quote: None,
                    media_type: "video".into(),
                }],
            }],
        )
        .unwrap();
        let initial = watched::archive(&db, &resolved, &file, 780, "strict").unwrap();
        db.add_character_knowledge(
            "tmdb:tv:777",
            dawnsight_library::NewCharacterKnowledge {
                claim_id: initial.claims[0].id,
                entity_id: initial.entities[0].id,
                title: "信件",
                summary: "信件被寄出",
                predicate: None,
                name: "林",
                season: 1,
                episode: 5,
                start_ms: 300,
                end_ms: 500,
                media_key: &key(&rev(&ep5)),
                choice_id: &format!("sidecar:{}", sub.display()),
                quote: "原句",
            },
        )
        .unwrap();
        let witnesses = |series: &ResolvedMediaSeries| {
            watched::archive(&db, series, &file, 780, "strict")
                .unwrap()
                .claims[0]
                .known_by
                .len()
        };
        assert_eq!(witnesses(&resolved), 1);
        let read = |series: &ResolvedMediaSeries| {
            watched::archive(&db, series, &file, 780, "strict")
                .unwrap()
                .coverage
        };
        let coverage = read(&resolved);
        assert_eq!(coverage.watched_ms, Some(100));
        assert_eq!(coverage.episodes_in_scope, 2);
        let mut ambiguous = resolved;
        let idx = &mut ambiguous.index.as_mut().unwrap().1;
        idx.root = dir.join(".").to_string_lossy().into_owned();
        assert_eq!(read(&ambiguous).episodes_in_scope, 2);
        assert_eq!(witnesses(&ambiguous), 1);
        let idx = &mut ambiguous.index.as_mut().unwrap().1;
        idx.files.push(idx.files[0].clone());
        assert_eq!(read(&ambiguous).episodes_in_scope, 1);
        assert_eq!(witnesses(&ambiguous), 0);
        let idx = &mut ambiguous.index.as_mut().unwrap().1;
        idx.files.pop();
        std::fs::write(&ep5, b"replaced").unwrap();
        assert_eq!(read(&ambiguous).episodes_in_scope, 1);
        assert_eq!(witnesses(&ambiguous), 0);
        ambiguous.series_stable_id = "tmdb:tv:999".into();
        assert_eq!(read(&ambiguous).watched_ms, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
