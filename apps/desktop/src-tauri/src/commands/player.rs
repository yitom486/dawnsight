//! Player Tauri commands. React talks to PlayerService only.
//!
//! Sync commands run on the UI/main thread in Tauri 2 — anything that may
//! block (mpv loadfile, etc.) must use async + spawn_blocking.

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State, WebviewWindow};

use crate::player::error::PlayerError;
use crate::player::model::{PlayerEvent, PlayerSnapshot, PlayerState};
use crate::player::service::replay::ReplayAction;
use crate::player::source::{MediaSource, MediaSourceKind};
use crate::state::AppState;
use crate::ytdl::error::YtdlError;
use crate::ytdl::PlaybackFormatsResponse;

async fn on_worker<R, F>(app: AppHandle, work: F) -> Result<R, PlayerError>
where
    R: Send + 'static,
    F: FnOnce(&AppState) -> Result<R, PlayerError> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(PlayerError::internal(Some("app state unavailable")));
        };
        work(state.inner())
    })
    .await
    .map_err(|error| PlayerError::internal(Some(&format!("player task join: {error}"))))?
}

fn ytdl_to_player(error: YtdlError) -> PlayerError {
    PlayerError::new(
        crate::player::PlayerErrorCode::LoadError,
        error.message,
        error.details,
    )
}

fn emit_open_error(state: &AppState, error: PlayerError) -> PlayerError {
    state.emit(PlayerEvent::Error {
        error: error.clone(),
    });
    state.emit(PlayerEvent::StateChanged {
        status: PlayerState::Error,
    });
    error
}

#[tauri::command]
pub fn player_subscribe(
    app: AppHandle,
    state: State<'_, AppState>,
    on_event: Channel<PlayerEvent>,
) -> Result<(), PlayerError> {
    state.set_event_channel(on_event)?;
    state.ensure_event_ticker(app);
    Ok(())
}

#[tauri::command]
pub async fn player_get_state(app: AppHandle) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, |state| {
        state.with_player(|player| Ok(player.snapshot()))
    })
    .await
}

#[tauri::command]
pub async fn player_open(app: AppHandle, path: String) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| open_media(state, path)).await
}

fn open_media(state: &AppState, path: String) -> Result<PlayerSnapshot, PlayerError> {
    let source = match MediaSource::parse(&path) {
        Ok(source) => source,
        Err(error) => return Err(emit_open_error(state, error.into())),
    };

    match source.kind() {
        MediaSourceKind::Local => match state.with_player(|player| player.open(path)) {
            Ok((snapshot, events)) => {
                state.emit_all(events);
                Ok(snapshot)
            }
            Err(error) => Err(emit_open_error(state, error)),
        },
        MediaSourceKind::Remote => open_remote(state, source, None),
    }
}

fn open_remote(
    state: &AppState,
    source: MediaSource,
    format_id: Option<String>,
) -> Result<PlayerSnapshot, PlayerError> {
    let page_url = source.playback_target().to_string();
    let target = state
        .ytdl()
        .play_target(&page_url, format_id.as_deref())
        .map_err(|error| emit_open_error(state, ytdl_to_player(error)))?;

    let network = remote_ytdl_network_opts(&target)?;
    // Play the **page** URL via mpv's yt-dlp hook (cookies/PO). Bare googlevideo CDN 403s.
    let open_result = state.with_player(|player| {
        player.open_source_with_network(
            source,
            Some(target.page_url.clone()),
            Some(target.format_id),
            None,
            None,
            false,
            target.duration_ms,
            network,
        )
    });

    match open_result {
        Ok((snapshot, events)) => {
            state.emit_all(events);
            Ok(snapshot)
        }
        Err(error) => Err(emit_open_error(state, error)),
    }
}

fn remote_ytdl_network_opts(
    target: &crate::ytdl::YtdlPlayTarget,
) -> Result<crate::player::mpv::NetworkPlaybackOpts, PlayerError> {
    let cli = crate::ytdl::paths::require_cli().map_err(|error| {
        PlayerError::new(
            crate::player::PlayerErrorCode::LoadError,
            "在线解析组件未就绪",
            error.details.or(Some(error.message)),
        )
    })?;
    let ytdl_format = if target.audio_url.is_some() {
        format!("{}+bestaudio/best", target.format_id)
    } else {
        target.format_id.clone()
    };
    Ok(crate::player::mpv::NetworkPlaybackOpts {
        referrer: Some(target.page_url.clone()),
        cookies_file: crate::ytdl::cookies::cookies_file_for_player()
            .map(|p| p.to_string_lossy().into_owned()),
        ytdl_cli: Some(cli.to_string_lossy().into_owned()),
        ytdl_format: Some(ytdl_format),
        js_runtime: crate::ytdl::runtime::primary_js_runtime_name().map(str::to_string),
    })
}

#[tauri::command]
pub async fn player_list_playback_formats(
    app: AppHandle,
) -> Result<PlaybackFormatsResponse, PlayerError> {
    on_worker(app, |state| {
        state.ytdl().list_formats().map_err(ytdl_to_player)
    })
    .await
}

#[tauri::command]
pub async fn player_set_playback_format(
    app: AppHandle,
    format_id: String,
) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| set_playback_format(state, format_id)).await
}

fn set_playback_format(state: &AppState, format_id: String) -> Result<PlayerSnapshot, PlayerError> {
    let format_id = format_id.trim().to_string();
    if format_id.is_empty() {
        return Err(PlayerError::playback(Some("empty format id")));
    }

    let snap = state.with_player(|player| Ok(player.snapshot()))?;
    if snap.source_kind != Some(MediaSourceKind::Remote) {
        return Err(PlayerError::playback(Some(
            "format switch requires remote source",
        )));
    }
    if snap.playback_format_id.as_deref() == Some(format_id.as_str()) {
        return Ok(snap);
    }

    let page_url = snap
        .current_file
        .clone()
        .ok_or_else(|| PlayerError::playback(Some("missing remote page url")))?;

    let position_ms = snap.current_time_ms;
    let rate = snap.rate;
    let was_paused = snap.status == PlayerState::Paused;

    let target = state
        .ytdl()
        .play_target_cached(&page_url, &format_id)
        .map_err(|error| {
            PlayerError::new(
                crate::player::PlayerErrorCode::PlaybackError,
                "切换清晰度失败，请重试",
                error.details.or(Some(error.message)),
            )
        })?;

    let source = MediaSource::parse(&target.page_url)?;
    let network = remote_ytdl_network_opts(&target)?;
    let open_result = state.with_player(|player| {
        player.open_source_with_network(
            source,
            Some(target.page_url.clone()),
            Some(target.format_id),
            None,
            Some(position_ms).filter(|ms| *ms > 0),
            was_paused,
            target.duration_ms,
            network,
        )
    });

    let (mut snapshot, events) = match open_result {
        Ok(ok) => ok,
        Err(error) => {
            return Err(PlayerError::new(
                crate::player::PlayerErrorCode::PlaybackError,
                "切换清晰度失败，请重试",
                error.details.or(Some(error.message)),
            ));
        }
    };
    state.emit_all(events);

    // open_source restores snapshot.rate; re-assert in case backend dropped it.
    if let Ok(snap) = state.with_player(|player| player.set_rate(rate)) {
        snapshot = snap;
    }

    Ok(snapshot)
}

#[tauri::command]
pub async fn player_play(app: AppHandle) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, |state| {
        let (snapshot, events) = state.with_player(|player| player.play())?;
        state.emit_all(events);
        Ok(snapshot)
    })
    .await
}

#[tauri::command]
pub async fn player_pause(app: AppHandle) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, |state| {
        let (snapshot, events) = state.with_player(|player| player.pause())?;
        state.emit_all(events);
        Ok(snapshot)
    })
    .await
}

#[tauri::command]
pub async fn player_stop(app: AppHandle) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, |state| {
        let (snapshot, events) = state.with_player(|player| player.stop())?;
        state.emit_all(events);
        Ok(snapshot)
    })
    .await
}

#[tauri::command]
pub async fn player_set_seek_preview(
    app: AppHandle,
    revision: u64,
    active: bool,
) -> Result<(), PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| {
            player.set_seek_preview(revision, active);
            Ok(())
        })
    })
    .await
}

#[tauri::command]
pub async fn player_seek(app: AppHandle, position_ms: u64) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| {
            let replaying = player.replaying();
            match player.seek(position_ms) {
                Ok((snapshot, events)) => {
                    state.emit_all(events);
                    Ok(snapshot)
                }
                Err(error) => {
                    if replaying && !player.replaying() {
                        state.emit(PlayerEvent::ReplayChanged {
                            snapshot: Box::new(player.snapshot()),
                            message: Some(error.message.clone()),
                        });
                    }
                    Err(error)
                }
            }
        })
    })
    .await
}

#[tauri::command]
pub async fn player_set_volume(app: AppHandle, volume: f64) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| player.set_volume(volume))
    })
    .await
}

#[tauri::command]
pub async fn player_set_rate(app: AppHandle, rate: f64) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| player.set_rate(rate))
    })
    .await
}

#[tauri::command]
pub async fn player_set_subtitle(
    app: AppHandle,
    source: String,
    stream_index: Option<u32>,
    external_path: Option<String>,
    media_path: Option<String>,
    choice_id: Option<String>,
) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| {
        if let ("Embedded", Some(index)) = (source.as_str(), stream_index) {
            let load = state.with_player(|player| player.prepare_embedded_subtitle(index))?;
            let prepared = load()?;
            return state.with_player(|player| player.apply_embedded_subtitle(prepared));
        }
        // Downloaded `cache:<provider>:<lang>` tracks live in the backend
        // process cache (no file beside the media). Resolve to the real file
        // here so mpv can `sub-add` it; the cache path never crosses IPC —
        // the UI only passes the opaque choice id + media path.
        if source == "Sidecar" {
            if let (Some(media), Some(choice)) = (media_path.as_deref(), choice_id.as_deref()) {
                if crate::ytdl::provider::parse_cache_choice(choice).is_some() {
                    let (file, _) = crate::ytdl::provider::cached_choice_file(media, choice)
                        .map_err(|_| PlayerError::playback(Some("cached subtitle unavailable")))?;
                    let path = file.to_string_lossy().into_owned();
                    return state
                        .with_player(|player| player.set_subtitle(&source, None, Some(&path)));
                }
            }
        }
        state.with_player(|player| {
            player.set_subtitle(&source, stream_index, external_path.as_deref())
        })
    })
    .await
}

#[tauri::command]
pub async fn player_set_subtitle_delay(
    app: AppHandle,
    revision: u64,
    delay_ms: i32,
) -> Result<i32, PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| player.set_subtitle_delay(revision, delay_ms))
    })
    .await
}

#[tauri::command]
pub async fn player_set_audio(
    app: AppHandle,
    stream_index: u32,
) -> Result<PlayerSnapshot, PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| player.set_audio_track(stream_index))
    })
    .await
}

/// HWND layout must stay on the UI thread (Win32 parenting).
#[tauri::command]
pub fn player_set_surface_bounds(
    state: State<'_, AppState>,
    window: WebviewWindow,
    x: f64,
    y: f64,
    width: f64,
    height: f64,
) -> Result<(), PlayerError> {
    let scale = window.scale_factor().map_err(|error| {
        PlayerError::new(
            crate::player::PlayerErrorCode::InternalError,
            "无法读取窗口缩放比例",
            Some(error.to_string()),
        )
    })?;

    state.with_surface(|surface| surface.set_bounds(x, y, width, height, scale))?;
    // Windowed subtitles must clear the HTML bar after every resize/reflow.
    // Best-effort: a margin failure never fails the bounds update itself.
    if let Err(error) = state.with_player(|player| player.refresh_subtitle_margin()) {
        tracing::warn!(%error, "refresh sub-margin-y after bounds failed");
    }
    Ok(())
}

#[tauri::command]
pub async fn player_set_surface_mode(app: AppHandle, fullscreen: bool) -> Result<(), PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| player.set_surface_mode(fullscreen))
    })
    .await
}

#[tauri::command]
pub async fn player_start_replay(
    app: AppHandle,
    id: String,
    index: Option<usize>,
) -> Result<(), PlayerError> {
    on_worker(app, move |state| {
        if id.starts_with("series-") {
            return super::acp::watched::series::start(state, &id, index);
        }
        let (epoch, plan) = state.replays.get(&id).ok_or_else(|| {
            PlayerError::new(
                crate::player::PlayerErrorCode::InvalidState,
                "原片引用已失效，请重新提问",
                None,
            )
        })?;
        let (ticket, media) = state.with_player(|player| player.replay_ticket(epoch))?;
        // Never hold the player mutex while inspecting subtitles/files on disk.
        let ranges = plan.recheck(&media, index).map_err(|reason| {
            PlayerError::new(
                crate::player::PlayerErrorCode::InvalidState,
                reason.message(),
                None,
            )
        })?;
        let mut rewatch = None;
        let watch_scope = plan.watch_scope();
        let watched_file = watch_scope
            .map(|(_, file)| file)
            .or_else(|| plan.visual_file());
        if let Some(file) = watched_file {
            let denied = || {
                PlayerError::new(
                    crate::player::PlayerErrorCode::InvalidState,
                    "无法核实已看范围，请重新提问",
                    None,
                )
            };
            let db = crate::state::watch::open_library_database().map_err(|_| denied())?;
            if watch_scope.is_some() {
                let answer = state
                    .replays
                    .watched
                    .lock()
                    .map_err(|_| denied())?
                    .clone()
                    .filter(|a| a.id == id)
                    .ok_or_else(denied)?;
                if answer.search.as_ref().is_some_and(|c| !c.current_track()) {
                    return Err(denied());
                }
                if let Some(story) = &answer.story {
                    story
                        .verify_single(state, &db, media.playback_target(), file)
                        .map_err(|_| denied())?;
                }
            }
            let coverage = db
                .watched(&crate::state::watch::media_key(file))
                .map_err(|_| denied())?;
            if !ranges.iter().all(|&(a, b)| coverage.covers(a, b)) {
                return Err(denied());
            }
            if matches!(
                watch_scope,
                Some((crate::mcp::replay::WatchMode::Rewatch, _))
            ) {
                rewatch = Some(coverage);
            }
        }
        state.with_player(|player| {
            if watched_file.is_some() && state.replays.get(&id).is_none() {
                return Err(PlayerError::new(
                    crate::player::PlayerErrorCode::InvalidState,
                    "原片引用已失效，请重新提问",
                    None,
                ));
            }
            state.emit(if let Some(coverage) = rewatch {
                player.start_verified_rewatch(
                    ticket,
                    plan.anchor_ms(),
                    ranges,
                    coverage.intervals(),
                )?
            } else {
                player.start_replay(ticket, plan.anchor_ms(), ranges)?
            });
            Ok(())
        })
    })
    .await
}

#[tauri::command]
pub async fn player_control_replay(
    app: AppHandle,
    id: u64,
    action: ReplayAction,
) -> Result<(), PlayerError> {
    on_worker(app, move |state| {
        state.with_player(|player| {
            // The WebView hands off on pointer-down. Until release mpv
            // still plays the old segment. Keep this transition atomic.
            let dragging = matches!(action, ReplayAction::TakeOver);
            let event = player.control_replay(id, action)?;
            if dragging {
                player.set_seek_preview(player.snapshot().revision, true);
            }
            state.emit(event);
            Ok(())
        })
    })
    .await
}
