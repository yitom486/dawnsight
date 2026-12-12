//! Tauri boundary for the local index. These command names double as the
//! application-side tool surface that a future ACP/MCP adapter may expose.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::UNIX_EPOCH;

use tauri::ipc::Channel;
use tauri::State;

use crate::library::{
    credentials, AgentModelDiscoveryConfig, AgentModelDiscoveryResult, CredentialKind,
    CredentialSaveInput, CredentialStatus, CredentialValidationConfig, CredentialValidationItem,
    CredentialValidationResult, LibraryError, LibraryIndex, LibraryScanEvent, LibraryStatus,
    LibraryWatchConfig, MediaMetadataContext, MetadataMediaType, MetadataWriteResult,
    ModelDiscoveryConfig, ModelDiscoveryResult, PendingMediaGroup, ResolverPreview,
    ResolverRunConfig, TmdbCandidate, TmdbConfig, TmdbFieldSelection, TmdbGroupStatus,
    WikiEnrichmentCandidate, WikiEnrichmentPreview, WikiGroupStatus, WikiMatchMethod,
    WikiWriteResult,
};
use crate::state::AppState;

/// Command-boundary logging: a command error otherwise reaches only the UI
/// as a fixed business message, leaving the log file without the cause
/// (e.g. a manual-title save failing while periodic scans succeed).
/// Details stay in the log; they never enter the user-facing message.
fn log_command_error(context: &str, error: &LibraryError) {
    tracing::warn!(context, code = ?error.code, details = ?error.details, "library command failed");
}

#[tauri::command]
pub async fn library_watch_start(
    state: State<'_, AppState>,
    config: LibraryWatchConfig,
    on_event: Channel<LibraryScanEvent>,
) -> Result<LibraryStatus, LibraryError> {
    let service = state.library.clone();
    let roots_for_indexer: Vec<PathBuf> = config.roots.iter().map(PathBuf::from).collect();
    tauri::async_runtime::spawn_blocking(move || {
        service.start_with_progress(config, move |event| {
            let finished = matches!(event, LibraryScanEvent::Finished { .. });
            if let Err(error) = on_event.send(event) {
                tracing::warn!(%error, "failed to send media library scan event");
            }
            if finished {
                spawn_background_subtitle_index(roots_for_indexer.clone());
            }
        })
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library start join: {error}"))))?
}

#[tauri::command]
pub async fn library_watch_stop(state: State<'_, AppState>) -> Result<LibraryStatus, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.stop())
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library stop join: {error}"))))?
}

#[tauri::command]
pub fn library_status(state: State<'_, AppState>) -> Result<LibraryStatus, LibraryError> {
    state.library.status()
}

#[tauri::command]
pub async fn library_scan_now(
    state: State<'_, AppState>,
) -> Result<Vec<LibraryIndex>, LibraryError> {
    let service = state.library.clone();
    let result = tauri::async_runtime::spawn_blocking(move || service.scan_now())
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library scan join: {error}"))))?;
    match result {
        Ok(indices) => {
            let roots: Vec<PathBuf> = indices.iter().map(|idx| PathBuf::from(&idx.root)).collect();
            spawn_background_subtitle_index(roots);
            Ok(indices)
        }
        Err(error) => {
            log_command_error("library_scan_now", &error);
            Err(error)
        }
    }
}

static SUBTITLE_INDEXER_BUSY: AtomicBool = AtomicBool::new(false);

struct IndexerBusyGuard;
impl Drop for IndexerBusyGuard {
    fn drop(&mut self) {
        SUBTITLE_INDEXER_BUSY.store(false, Ordering::Release);
    }
}

/// Low-priority background sidecar subtitle indexer triggered after a library
/// scan completes. Single-flight, non-blocking, and zero-subprocess (sidecar
/// `.srt`/`.ass`/`.vtt` files only) so importing large libraries never stalls
/// startup or playback while keeping the FTS5 index warm for instant queries.
fn spawn_background_subtitle_index(roots: Vec<PathBuf>) {
    if roots.is_empty() {
        return;
    }
    if SUBTITLE_INDEXER_BUSY
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let Some(data_dir) = crate::commands::system::data_dir() else {
        SUBTITLE_INDEXER_BUSY.store(false, Ordering::Release);
        return;
    };
    let db_path = data_dir.join("dawnsight").join("dawnsight.sqlite3");
    let spawned = std::thread::Builder::new()
        .name("dawnsight-subtitle-indexer".to_string())
        .spawn(move || {
            let _guard = IndexerBusyGuard;
            index_sidecars_for_roots(&db_path, &roots);
        });
    if let Err(error) = spawned {
        SUBTITLE_INDEXER_BUSY.store(false, Ordering::Release);
        tracing::warn!(%error, "failed to spawn background subtitle indexer thread");
    }
}

fn index_sidecars_for_roots(db_path: &Path, roots: &[PathBuf]) {
    if let Some(parent) = db_path.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            tracing::warn!(%error, "background subtitle indexer failed to prepare db dir");
            return;
        }
    }
    let mut database = match dawnsight_library::Database::open(db_path) {
        Ok(db) => db,
        Err(error) => {
            tracing::warn!(details = ?error.details, "background subtitle indexer failed to open db");
            return;
        }
    };

    let mut loaded_indices = Vec::new();
    let mut valid_episodes_by_series: std::collections::HashMap<String, Vec<(u32, u32)>> =
        std::collections::HashMap::new();
    for root in roots {
        let Ok(Some(index)) = dawnsight_library::load_library_index(root) else {
            continue;
        };
        for group in &index.groups {
            if group.kind != dawnsight_library::MediaGroupKind::Series {
                continue;
            }
            let files: Vec<_> = index
                .files
                .iter()
                .filter(|file| file.group_key == group.key && file.episode.is_some())
                .collect();
            let Some(first_file) = files.first() else {
                continue;
            };
            let first_media = root.join(&first_file.relative_path);
            let series_stable_id = dawnsight_library::resolve_series_stable_id(
                Some(&index),
                Some(&group.key),
                None,
                &first_media,
            );
            let entry = valid_episodes_by_series
                .entry(series_stable_id)
                .or_default();
            for file in &files {
                entry.push((file.season.unwrap_or(1), file.episode.unwrap_or(0)));
            }
        }
        loaded_indices.push((root.clone(), index));
    }

    // Aggregate valid episodes across ALL library roots first before pruning
    // so a show split across multiple drives (e.g. D:/Season1 and E:/Season2)
    // never prunes the other root's indexed episodes.
    let mut stale_pruned = 0usize;
    for (series_stable_id, valid_episodes) in &valid_episodes_by_series {
        if let Ok(pruned) = database.prune_stale_subtitle_sources(series_stable_id, valid_episodes)
        {
            stale_pruned += pruned;
        }
    }

    let mut episodes_indexed = 0usize;
    for (root, index) in loaded_indices {
        for group in &index.groups {
            if group.kind != dawnsight_library::MediaGroupKind::Series {
                continue;
            }
            let files: Vec<_> = index
                .files
                .iter()
                .filter(|file| file.group_key == group.key && file.episode.is_some())
                .collect();
            let Some(first_file) = files.first() else {
                continue;
            };
            let first_media = root.join(&first_file.relative_path);
            let series_stable_id = dawnsight_library::resolve_series_stable_id(
                Some(&index),
                Some(&group.key),
                None,
                &first_media,
            );

            for file in files {
                let season = file.season.unwrap_or(1);
                let episode = file.episode.unwrap_or(0);
                let media_path = root.join(&file.relative_path);
                let sidecars = dawnsight_subtitle::SubtitleService::discover_sidecars(&media_path);
                let Some(sidecar_path) = pick_preferred_sidecar(&sidecars) else {
                    continue;
                };
                let choice_id = format!("sidecar:{}", sidecar_path.to_string_lossy());
                let Some(fingerprint) = sidecar_fingerprint(sidecar_path, &choice_id) else {
                    continue;
                };
                if let Ok(Some(existing)) = database.repository().get_subtitle_index_source(
                    &series_stable_id,
                    season,
                    episode,
                ) {
                    if existing.subtitle_choice_id == choice_id
                        && existing.content_hash == fingerprint
                    {
                        continue;
                    }
                }
                let Ok((content, _)) =
                    dawnsight_subtitle::extract::read_external_subtitle(sidecar_path)
                else {
                    continue;
                };
                let Ok(cues) = dawnsight_subtitle::parse::parse_subtitle_text(&content) else {
                    continue;
                };
                let cue_inputs: Vec<dawnsight_library::SubtitleCueInput> = cues
                    .into_iter()
                    .map(|cue| dawnsight_library::SubtitleCueInput {
                        cue_index: cue.index,
                        start_ms: cue.start_ms,
                        end_ms: cue.end_ms,
                        text: cue.text,
                    })
                    .collect();
                if let Ok(true) = database.sync_episode_subtitle_index(
                    &series_stable_id,
                    season,
                    episode,
                    &choice_id,
                    &fingerprint,
                    &cue_inputs,
                ) {
                    episodes_indexed += 1;
                }
            }
        }
    }
    if episodes_indexed > 0 || stale_pruned > 0 {
        tracing::info!(
            episodes_indexed,
            stale_pruned,
            "background subtitle fts5 indexing pass completed"
        );
    }
}

fn pick_preferred_sidecar(sidecars: &[PathBuf]) -> Option<&PathBuf> {
    const PREFERRED_TOKENS: &[&str] = &[".zh.", ".chs.", ".cht.", ".sc.", ".tc.", ".chi.", ".zho."];
    sidecars
        .iter()
        .find(|path| {
            let lower = path.to_string_lossy().to_ascii_lowercase();
            PREFERRED_TOKENS.iter().any(|token| lower.contains(token))
        })
        .or_else(|| sidecars.first())
}

fn sidecar_fingerprint(path: &Path, choice_id: &str) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    let modified_ms = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    Some(format!("v1:{choice_id}:{}:{modified_ms}", metadata.len()))
}

#[tauri::command]
pub async fn library_pending_groups(
    state: State<'_, AppState>,
) -> Result<Vec<PendingMediaGroup>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.pending_groups())
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library pending join: {error}"))))?
}

#[tauri::command]
pub async fn library_set_manual_title(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    title: String,
) -> Result<PendingMediaGroup, LibraryError> {
    let service = state.library.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        service.set_manual_title(root, group_key, title)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library title join: {error}"))))?;
    result.inspect_err(|error| {
        log_command_error("library_set_manual_title", error);
    })
}

/// Parse one media filename with the library naming rules (no index or IO).
/// Lets the subtitle workshop prefill title/season/episode from the same
/// logic the scanner uses, instead of a second hand-rolled parser.
#[tauri::command]
pub fn library_parse_filename(file_name: String) -> crate::library::ParsedName {
    crate::library::parse_filename(&file_name)
}

#[tauri::command]
pub async fn library_resolve_preview(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    config: ResolverRunConfig,
) -> Result<ResolverPreview, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let agent = crate::library::adapter::resolver_invoker_for_provider(&config.provider)?;
        service.resolve_preview(root, group_key, config, &agent)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library resolver join: {error}"))))?
}

/// Manual TMDb search: the user typed the title, so no model/Agent runs.
/// The typed title is saved first (same as saving it offline).
#[tauri::command]
pub async fn library_search_tmdb(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    title: String,
    year: Option<u16>,
    privacy_acknowledged: bool,
    tmdb: TmdbConfig,
) -> Result<Vec<TmdbCandidate>, LibraryError> {
    let service = state.library.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        service.search_tmdb_direct(root, group_key, title, year, privacy_acknowledged, tmdb)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library search join: {error}"))))?;
    result.inspect_err(|error| {
        log_command_error("library_search_tmdb", error);
    })
}

#[tauri::command]
pub async fn library_apply_tmdb_match(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    tmdb_id: u64,
    media_type: MetadataMediaType,
    tmdb: TmdbConfig,
    fields: Option<TmdbFieldSelection>,
) -> Result<MetadataWriteResult, LibraryError> {
    let service = state.library.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        service.apply_tmdb_match(
            root,
            group_key,
            tmdb_id,
            media_type,
            tmdb,
            fields.unwrap_or_default(),
        )
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library metadata join: {error}"))))?;
    result.inspect_err(|error| {
        log_command_error("library_apply_tmdb_match", error);
    })
}

#[tauri::command]
pub async fn library_context_for_media(
    state: State<'_, AppState>,
    media_path: String,
) -> Result<Option<MediaMetadataContext>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.context_for_media(media_path))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library context join: {error}"))))?
}

#[tauri::command]
pub async fn library_resolve_episode_file(
    state: State<'_, AppState>,
    media_path: String,
    season: u32,
    episode: u32,
) -> Result<String, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.resolve_episode_file(&media_path, season, episode)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("library resolve join: {error}"))))?
}

#[tauri::command]
pub async fn library_list_groups(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<crate::library::MediaGroup>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.list_groups(root))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library groups join: {error}"))))?
}

/// Series reading shelf (P6); `None` when the media is not indexed.
#[tauri::command]
pub async fn library_series_for_media(
    state: State<'_, AppState>,
    media_path: String,
) -> Result<Option<crate::library::SeriesReading>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.series_for_media(media_path))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("library series join: {error}"))))?
}

#[tauri::command]
pub async fn library_wikipedia_preview(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    tmdb: TmdbConfig,
) -> Result<WikiEnrichmentPreview, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.preview_wikipedia_enrichment(root, group_key, tmdb)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("wikipedia preview join: {error}"))))?
}

#[tauri::command]
pub async fn library_wikipedia_apply(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    candidate: WikiEnrichmentCandidate,
    match_method: WikiMatchMethod,
    candidates_considered: u32,
) -> Result<WikiWriteResult, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.apply_wikipedia_page(
            root,
            group_key,
            candidate,
            match_method,
            candidates_considered,
        )
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("wikipedia apply join: {error}"))))?
}

#[tauri::command]
pub async fn library_wikipedia_refresh(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
) -> Result<WikiWriteResult, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.refresh_wikipedia_page(root, group_key))
        .await
        .map_err(|error| {
            LibraryError::internal(Some(&format!("wikipedia refresh join: {error}")))
        })?
}

#[tauri::command]
pub async fn library_wikipedia_statuses(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<WikiGroupStatus>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.wikipedia_statuses(root))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("wikipedia status join: {error}"))))?
}

#[tauri::command]
pub async fn library_tmdb_refresh(
    state: State<'_, AppState>,
    root: String,
    group_key: String,
    tmdb: TmdbConfig,
) -> Result<MetadataWriteResult, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || {
        service.refresh_tmdb_metadata(root, group_key, tmdb)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("tmdb refresh join: {error}"))))?
}

#[tauri::command]
pub async fn library_tmdb_statuses(
    state: State<'_, AppState>,
    root: String,
) -> Result<Vec<TmdbGroupStatus>, LibraryError> {
    let service = state.library.clone();
    tauri::async_runtime::spawn_blocking(move || service.tmdb_statuses(root))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("tmdb status join: {error}"))))?
}

#[tauri::command]
pub async fn library_credential_status() -> Result<CredentialStatus, LibraryError> {
    tauri::async_runtime::spawn_blocking(credentials::status)
        .await
        .map_err(|error| {
            LibraryError::internal(Some(&format!("credential status join: {error}")))
        })?
}

#[tauri::command]
pub async fn library_credentials_save(
    input: CredentialSaveInput,
) -> Result<CredentialStatus, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || credentials::save(input))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("credential save join: {error}"))))?
}

#[tauri::command]
pub async fn library_credential_delete(
    kind: CredentialKind,
) -> Result<CredentialStatus, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || credentials::delete(kind))
        .await
        .map_err(|error| {
            LibraryError::internal(Some(&format!("credential delete join: {error}")))
        })?
}

#[tauri::command]
pub async fn library_credentials_validate(
    config: CredentialValidationConfig,
) -> Result<CredentialValidationResult, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let agent = crate::library::adapter::validation_invoker(&config.provider);
        crate::library::validate_credentials(config, &agent)
    })
    .await
    .map_err(|error| LibraryError::internal(Some(&format!("credential validation join: {error}"))))
}

#[tauri::command]
pub async fn library_tmdb_credentials_validate(
    config: TmdbConfig,
) -> Result<CredentialValidationItem, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || crate::library::validate_tmdb_credentials(config))
        .await
        .map_err(|error| {
            LibraryError::internal(Some(&format!("TMDb credential validation join: {error}")))
        })
}

/// Connect only after an explicit user action and retrieve the model IDs an
/// OpenAI-compatible endpoint publishes.
#[tauri::command]
pub async fn library_models_discover(
    config: ModelDiscoveryConfig,
) -> Result<ModelDiscoveryResult, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || crate::library::discover_models(config))
        .await
        .map_err(|error| LibraryError::internal(Some(&format!("model discovery join: {error}"))))
}

/// Explicitly connect to the selected ACP profile and obtain its available
/// session model options. The connection is short-lived and immediately closed.
#[tauri::command]
pub async fn library_agent_models_discover(
    config: AgentModelDiscoveryConfig,
) -> Result<AgentModelDiscoveryResult, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::library::adapter::discover_agent_models(config.profile_id, &config.profiles)
    })
    .await
    .map_err(|error| {
        LibraryError::internal(Some(&format!("agent model discovery join: {error}")))
    })?
}
