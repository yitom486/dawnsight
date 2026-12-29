//! On-demand ACP commands. Never runs unless the frontend invokes them.
pub(crate) mod watched;

#[cfg(test)]
mod tests;
mod visual;
mod watch_feed;

use std::str::FromStr;

use tauri::ipc::Channel;
use tauri::{AppHandle, Manager, State};

use crate::acp::adapter;
use crate::acp::workspace::resolve_agent_workspace;
use crate::acp::{
    AcpClientSettings, AcpError, AcpEvent, AcpStatus, AgentProfilesHint, AgentSessionListResult,
    LoadedTurn, PromptImage, PromptKind, SavedSessionHint, VideoPromptContext,
};
use crate::mcp::OnlineMediaSnapshot;
use crate::state::AppState;
use dawnsight_ai::prompts::{
    compose_prompt, ComposedPrompt, EpisodeContext, MediaContext, PromptRepository, PromptSlots,
    SpoilerBoundary, TaskId, ViewingContext,
};
use dawnsight_ai::validate_task_output;
use watch_feed::{
    empty_watch_feed_response, load_watch_feed_projection, resolve_watch_feed_episodes,
    watch_feed_identity_plan,
};

pub use watch_feed::{AcpWatchFeedResponse, AcpWatchFeedSource};

#[tauri::command]
pub async fn acp_status(
    app: AppHandle,
    profiles: AgentProfilesHint,
) -> Result<AcpStatus, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("app state unavailable")));
        };
        Ok(state.acp.status(&profiles))
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp status join: {error}"))))?
}

/// Quota is optional and scoped to the current chat; it never starts an Agent.
#[tauri::command]
pub async fn acp_session_quota(
    app: AppHandle,
    profile_id: String,
    session_id: String,
) -> Result<Option<crate::acp::quota::SessionQuota>, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("app state unavailable")));
        };
        let Some(chat) = state.acp.get(&profile_id) else {
            return Ok(None);
        };
        chat.service.session_quota(&profile_id, &session_id)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp session quota join: {error}"))))?
}

/// Retrieve real Agent config through an isolated connection without application MCP tools.
#[tauri::command]
pub async fn acp_models_discover(
    profiles: AgentProfilesHint,
    profile_id: String,
    model_id: Option<String>,
) -> Result<crate::acp::AcpModelDiscoveryResult, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::acp::discovery::discover_models(&profiles, &profile_id, model_id.as_deref())
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("model discovery join: {error}"))))?
}

/// Read the durable watch-feed projection without touching the live ACP chat.
#[tauri::command]
pub async fn acp_watch_feed(app: AppHandle) -> Result<AcpWatchFeedResponse, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("watch feed app state unavailable")));
        };

        let media_path = state
            .with_player(|player| Ok(player.snapshot().current_file))
            .map_err(|error| {
                AcpError::internal(Some(&format!("watch feed player snapshot: {error}")))
            })?;
        let Some(media_path) = media_path.filter(|path| !path.trim().is_empty()) else {
            return Ok(empty_watch_feed_response());
        };

        let library_context = match state.library.context_for_media(media_path.clone()) {
            Ok(context) => context,
            Err(error) => {
                // Metadata is an identity enhancement, not a playback or chat
                // prerequisite.  Keep the legacy path lookup available when a
                // library index is absent, stale, or unreadable.
                tracing::warn!(code = ?error.code, "watch feed library identity unavailable");
                None
            }
        };
        let identity_plan = watch_feed_identity_plan(&media_path, library_context.as_ref());

        let database = super::chapter::open_database().map_err(|error| {
            tracing::warn!(code = %error.code, details = ?error.details, "watch feed database unavailable");
            AcpError::internal(Some("watch feed database unavailable"))
        })?;
        let repository = database.repository();
        let episodes = resolve_watch_feed_episodes(&repository, &identity_plan)?;
        let items = load_watch_feed_projection(&repository, &episodes)?;

        if items.is_empty() {
            return Ok(empty_watch_feed_response());
        }

        Ok(AcpWatchFeedResponse {
            source: AcpWatchFeedSource::Sqlite,
            items,
        })
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("watch feed query join: {error}"))))?
}

#[tauri::command]
pub async fn acp_respond_elicitation(
    state: State<'_, AppState>,
    profile_id: String,
    request_id: String,
    response: serde_json::Value,
) -> Result<(), AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        chat.service.respond_elicitation(&request_id, response)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("ACP answer join: {error}"))))?
}

#[tauri::command]
pub async fn acp_steer(
    state: State<'_, AppState>,
    profile_id: String,
    turn_token: String,
    text: String,
) -> Result<(), AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || chat.service.steer_active_turn(&turn_token, &text))
        .await
        .map_err(|error| AcpError::internal(Some(&format!("ACP steer join: {error}"))))?
}

#[tauri::command]
pub async fn acp_respond_permission(
    app: AppHandle,
    profile_id: String,
    request_id: String,
    option_id: Option<String>,
) -> Result<(), AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("app state unavailable")));
        };
        state
            .acp
            .require(&profile_id)?
            .service
            .respond_permission(&request_id, option_id)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp respond permission join: {error}"))))?
}

#[tauri::command]
pub async fn acp_connect(
    state: State<'_, AppState>,
    cwd: Option<String>,
    profile_id: Option<String>,
    saved_session: Option<SavedSessionHint>,
    client_settings: Option<AcpClientSettings>,
    profiles: AgentProfilesHint,
    on_event: Channel<AcpEvent>,
) -> Result<(), AcpError> {
    let chats = state.acp.clone();
    let settings = client_settings.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let chat = chats.open(&profiles, profile_id.as_deref())?;
        let _dispatch = chat.begin()?;
        let acp = &chat.service;
        acp.connect(
            cwd,
            profile_id,
            saved_session,
            settings,
            profiles,
            |event| {
                if let Err(error) = on_event.send(event) {
                    tracing::warn!(%error, "failed to send ACP connect event");
                }
            },
        )
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp connect join: {error}"))))?
}

#[tauri::command]
pub async fn acp_list_agent_sessions(
    state: State<'_, AppState>,
    profile_id: String,
    cwd: Option<String>,
) -> Result<AgentSessionListResult, AcpError> {
    let acp = state.acp.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(chat) = acp.get(&profile_id) else {
            return Ok(AgentSessionListResult::default());
        };
        chat.service
            .list_agent_sessions(Some(&profile_id), cwd.as_deref())
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp list sessions join: {error}"))))?
}

#[tauri::command]
pub async fn acp_load_session(
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
    cwd: Option<String>,
) -> Result<Vec<LoadedTurn>, AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _dispatch = chat.begin()?;
        chat.service
            .load_session_transcript(Some(profile_id), session_id, cwd)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp load session join: {error}"))))?
}

#[tauri::command]
pub async fn acp_delete_session(
    state: State<'_, AppState>,
    profile_id: String,
    session_id: String,
) -> Result<(), AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _dispatch = chat.begin()?;
        chat.service.delete_session(Some(profile_id), session_id)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp delete session join: {error}"))))?
}

#[tauri::command]
pub async fn acp_sync_mcp_capabilities(
    state: State<'_, AppState>,
    profile_id: String,
    cwd: Option<String>,
    client_settings: Option<AcpClientSettings>,
) -> Result<(), AcpError> {
    let Some(chat) = state.acp.get(&profile_id) else {
        return Ok(());
    };
    let settings = client_settings.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        // A running turn owns a frozen snapshot, including its permissions.
        let _dispatch = chat.begin()?;
        let workspace = resolve_agent_workspace(cwd.as_deref())?;
        adapter::sync_mcp_capabilities(
            &chat.service.context_dir(&workspace),
            settings.vision_capable,
        )
    })
    .await
    .map_err(|error| {
        AcpError::internal(Some(&format!("acp sync mcp capabilities join: {error}")))
    })??;
    Ok(())
}

#[tauri::command]
// Tauri maps IPC payload fields to command arguments directly.
#[allow(clippy::too_many_arguments)]
pub async fn acp_prompt(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
    cwd: Option<String>,
    profile_id: Option<String>,
    context: Option<VideoPromptContext>,
    images: Option<Vec<PromptImage>>,
    recording: Option<crate::acp::audio::ChatRecording>,
    saved_session: Option<SavedSessionHint>,
    client_settings: Option<AcpClientSettings>,
    profiles: AgentProfilesHint,
    on_event: Channel<AcpEvent>,
    visual_revision: Option<u64>,
    visual_recall: Option<bool>,
    task_id: Option<String>,
) -> Result<String, AcpError> {
    let chats = state.acp.clone();
    let library = state.library.clone();
    let ytdl = state.ytdl.clone();
    let settings = client_settings.unwrap_or_default();
    let recall = visual_recall.unwrap_or(false);
    if recording.is_some()
        && (visual_revision.is_some()
            || recall
            || task_id.is_some()
            || images.as_ref().is_some_and(|v| !v.is_empty()))
    {
        return Err(AcpError::bad_request("请在普通对话中单独发送录音"));
    }
    if visual_revision.is_some() || recall {
        if visual_revision.is_none()
            || task_id.is_some()
            || images.as_ref().is_some_and(|v| !v.is_empty())
            || !context
                .as_ref()
                .and_then(|c| c.media_path.as_deref())
                .is_some_and(|path| std::path::Path::new(path).is_absolute())
        {
            return Err(AcpError::visual_unavailable(
                "请在本地视频普通对话中单独发送画面",
            ));
        }
        visual::authorize(&settings)?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let chat = chats.open(&profiles, profile_id.as_deref())?;
        let _dispatch = chat.begin()?;
        let acp = &chat.service;
        let session_cwd = resolve_agent_workspace(cwd.as_deref())?;
        let (mut snapshot, media_changed) = adapter::build_prompt_snapshot(
            &chat.snapshots,
            &library,
            context.as_ref(),
            settings.vision_capable,
        )?;
        if let Some(page_url) = context
            .as_ref()
            .and_then(|value| value.media_path.as_deref())
            .filter(|value| value.starts_with("http://") || value.starts_with("https://"))
        {
            match ytdl.cached_resolve(page_url) {
                Ok(Some(resolved)) => {
                    let choices = crate::ytdl::subtitle::list_choices(&resolved);
                    let selected = context
                        .as_ref()
                        .and_then(|value| value.subtitle_choice_id.as_deref())
                        .filter(|id| choices.iter().any(|choice| choice.id == *id))
                        .map(str::to_string)
                        .or_else(|| choices.first().map(|choice| choice.id.clone()));
                    let transcript = selected.as_deref().and_then(|choice_id| {
                        match ytdl.load_subtitle_choice(page_url, choice_id) {
                            Ok(transcript) => Some(transcript),
                            Err(error) => {
                                tracing::warn!(
                                    code = ?error.code,
                                    "online transcript unavailable for ACP snapshot"
                                );
                                None
                            }
                        }
                    });
                    if let Some(anchor) = snapshot.anchor.as_mut() {
                        anchor.subtitle_choice_id = selected;
                        if anchor
                            .media_title
                            .as_ref()
                            .is_none_or(|s| s.trim().is_empty())
                        {
                            anchor.media_title = resolved.title.clone();
                        }
                        if anchor.duration_ms.is_none() {
                            anchor.duration_ms = resolved.duration_ms;
                        }
                    }
                    snapshot.online = Some(OnlineMediaSnapshot {
                        media_id: resolved.media_id,
                        title: resolved.title,
                        duration_ms: resolved.duration_ms,
                        webpage_url: resolved.webpage_url,
                        extractor: resolved.extractor,
                        chapters: resolved.chapters,
                        subtitles: choices,
                        transcript,
                    });
                }
                Ok(None) => tracing::warn!("online resolve cache unavailable for ACP snapshot"),
                Err(error) => {
                    tracing::warn!(code = ?error.code, "online resolve cache failed")
                }
            }
        }
        if let (Some(anchor), Some(ctx)) = (snapshot.anchor.as_mut(), context.as_ref()) {
            freeze_evidence(
                &app.state::<AppState>(),
                anchor,
                ctx,
                settings.spoiler_preset,
            )?;
            if anchor.partial_episode() {
                if let Some(episode) = snapshot.current_episode.as_mut() {
                    episode.overview = None;
                }
            }
        }
        if let Some(anchor) = snapshot.anchor.as_ref() {
            tracing::info!(
                position_ms = anchor.position_ms,
                media_changed,
                turn = snapshot.session.as_ref().map(|session| session.turn),
                "ACP 提问锚点已写入 snapshot"
            );
        }
        let path = adapter::write_prompt_snapshot(&acp.context_dir(&session_cwd), &snapshot)?;
        let _control = crate::acp::mcp_control::watch_prompt(&app, acp.clone(), &path, &snapshot);
        let context = enrich_prompt_context(context, &snapshot, media_changed);
        let images = images.unwrap_or_default();
        if let Some(task_id) = task_id.as_deref() {
            let composed = compose_task_composed(task_id, text.as_str(), context.as_ref())?;
            let shortcut_task = composed.task_id();
            if task_needs_validation(shortcut_task) {
                // Validated shortcuts reuse the live ACP session: every sender
                // call forwards all ACP events to the frontend. Intermediate
                // Finished events use overwrite semantics downstream, so the
                // final Finished wins without filtering here.
                let initial = composed.initial_prompt().to_string();
                let mut sender = |retry_text: &str| {
                    acp.prompt(
                        retry_text.to_string(),
                        cwd.clone(),
                        profile_id.clone(),
                        images.clone(),
                        saved_session.clone(),
                        settings.clone(),
                        profiles.clone(),
                        PromptKind::Shortcut,
                        |event| {
                            if let Err(error) = on_event.send(event) {
                                tracing::warn!(%error, "failed to send ACP event");
                            }
                        },
                    )
                };
                run_shortcut_with_validation(shortcut_task, composed, initial, &mut sender)
            } else {
                let prompt_text = composed.initial_prompt().to_string();
                acp.prompt(
                    prompt_text,
                    cwd,
                    profile_id,
                    images,
                    saved_session,
                    settings,
                    profiles,
                    PromptKind::Shortcut,
                    |event| {
                        if let Err(error) = on_event.send(event) {
                            tracing::warn!(%error, "failed to send ACP event");
                        }
                    },
                )
            }
        } else {
            let host = app.state::<AppState>();
            let offer = std::cell::Cell::new(None);
            // Keep the visual question free of local paths, track IDs and
            // episode synopses. The agent can still use normal chat tools.
            let mut prompt_text = if visual_revision.is_some() {
                format!("【当前媒体】本集画面\n{text}")
            } else {
                let prompt = fold_context_text(&context, text);
                if prompt.trim().is_empty() && images.is_empty() {
                    return Err(AcpError::bad_request("消息不能为空"));
                }
                crate::acp::model::validate_prompt_images(&images)?;
                prompt
            };
            // This turn may be more restrictive than earlier conversation history.
            // Send the actual deadline even when no context tool is needed.
            if let Some(anchor) = snapshot.anchor.as_ref() {
                let at = prompt_text.find('\n').unwrap_or(prompt_text.len());
                prompt_text.insert_str(at, &chat_read_boundary(anchor));
            }
            let chat_profile =
                crate::acp::AcpService::resolve_profile(&profiles, profile_id.as_deref())?
                    .id
                    .clone();
            acp.prompt_prepared(
                cwd,
                profile_id,
                saved_session,
                settings,
                profiles,
                PromptKind::FreeChat,
                recording,
                |settings, cancel| {
                    let (prepared, images) = if let Some(revision) = visual_revision {
                        let (epoch, prepared, frames) =
                            visual::prepare(&host, &snapshot, revision, settings, recall, cancel)?;
                        (Some((epoch, prepared)), frames)
                    } else {
                        let local_media =
                            || host.with_player(|p| Ok(p.local_media())).ok().flatten();
                        let dialogue = local_media().and_then(|(epoch, media)| {
                            crate::mcp::replay::ReplayOffer::prepare_for_chat(
                                &chat.snapshots,
                                &snapshot,
                                &media,
                                epoch,
                                &chat_profile,
                                &session_cwd,
                                || {
                                    !cancel.load(std::sync::atomic::Ordering::Acquire)
                                        && local_media().is_some_and(|(now, active)| {
                                            now == epoch && active == media
                                        })
                                },
                            )
                            .ok()
                            .map(|offer| (epoch, offer))
                        });
                        (dialogue, images)
                    };
                    if let Some((_, source)) = &prepared {
                        let at = prompt_text.find('\n').unwrap_or(prompt_text.len());
                        prompt_text.insert_str(at, &source.hint);
                    }
                    offer.set(prepared);
                    Ok((prompt_text, images))
                },
                |mut event| {
                    if let AcpEvent::Finished {
                        text,
                        stop_reason,
                        replay,
                    } = &mut event
                    {
                        if matches!(stop_reason.as_deref(), None | Some("end_turn")) {
                            *replay = offer.take().and_then(|(epoch, offer)| {
                                let (current, media) =
                                    host.with_player(|p| Ok(p.local_media())).ok()??;
                                if epoch != current {
                                    return None;
                                }
                                let (preview, plan) = offer.bind(&media, text)?;
                                if let Some(plan) = plan {
                                    host.replays.insert(epoch, plan)?;
                                }
                                Some(preview)
                            });
                        }
                    }
                    if let Err(error) = on_event.send(event) {
                        tracing::warn!(%error, "failed to send ACP event");
                    }
                },
            )
        }
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp prompt join: {error}"))))?
}

/// Compose a versioned shortcut task prompt without changing the ordinary chat
/// path. The task prompt is sent through the existing ACP session; no new
/// session, history entry or MCP evidence is created here.
/// String wrapper behind [`compose_task_composed`], kept for tests.
#[cfg(test)]
fn compose_task_prompt(
    task_id: &str,
    user_text: &str,
    context: Option<&VideoPromptContext>,
) -> Result<String, AcpError> {
    compose_task_composed(task_id, user_text, context)
        .map(|prompt| prompt.initial_prompt().to_string())
}

/// Reusable [`ComposedPrompt`] behind [`compose_task_prompt`].
///
/// Validation and error messages are identical to the original string helper;
/// the composed form additionally carries the validation-retry state used by
/// [`run_shortcut_with_validation`].
fn compose_task_composed(
    task_id: &str,
    user_text: &str,
    context: Option<&VideoPromptContext>,
) -> Result<ComposedPrompt, AcpError> {
    let task_id = TaskId::from_str(task_id.trim())
        .map_err(|_| AcpError::bad_request("快捷 AI 操作不受支持"))?;
    let context = context
        .filter(|value| !value.is_empty())
        .ok_or_else(|| AcpError::bad_request("请先打开视频后再使用快捷 AI 操作"))?;
    let media_path = context
        .media_path
        .as_deref()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| AcpError::bad_request("当前没有可分析的视频"))?;
    let position_ms = context.position_ms.unwrap_or_default();
    let slots = PromptSlots::default()
        .with_media(MediaContext {
            media_id: media_path.to_string(),
            title: context.media_title.clone(),
            duration_ms: context.duration_ms,
        })
        .with_episode(EpisodeContext {
            series_id: None,
            series_title: None,
            season: context.season,
            episode: context.episode,
            title: context.episode_title.clone(),
        })
        .with_viewing(ViewingContext {
            position_ms,
            spoiler_boundary: SpoilerBoundary::CurrentPosition,
        });
    let slots = if task_id
        .definition()
        .dynamic_slots
        .contains(&"user_instruction")
        && !user_text.trim().is_empty()
    {
        slots.with_user_instruction(user_text.trim())
    } else {
        slots
    };
    compose_prompt(task_id, &slots).map_err(|error| {
        AcpError::internal(Some(&format!("task prompt composition failed: {error}")))
    })
}

/// Whether a shortcut task owns a JSON validator.
///
/// Mirrors the `None` arm of [`validate_task_output`]: tasks without a JSON
/// contract skip validation and pass the reply through on the original path.
fn task_needs_validation(task_id: TaskId) -> bool {
    matches!(
        task_id,
        TaskId::ChapterRecap
            | TaskId::ChapterOutlook
            | TaskId::PlotSummary
            | TaskId::QuestionCandidates
    )
}

/// Shortcut validation-retry loop for tasks with a JSON validator.
///
/// Sends `initial_prompt` first, then validates each reply with
/// [`validate_task_output`]. An empty report returns the reply; otherwise the
/// report is appended as an incremental correction message and only
/// `delta.message` is sent next. When the retry budget is exhausted the last
/// reply is returned for graceful frontend degradation. Sender errors
/// (cancel/transport failures) propagate immediately without retry.
fn run_shortcut_with_validation(
    task_id: TaskId,
    mut composed: ComposedPrompt,
    initial_prompt: String,
    sender: &mut dyn FnMut(&str) -> Result<String, AcpError>,
) -> Result<String, AcpError> {
    let mut current = initial_prompt;
    loop {
        let reply = sender(current.as_str())?;
        let report = match validate_task_output(task_id, reply.as_str()) {
            Some(report) => report,
            None => return Ok(reply),
        };
        if report.is_empty() {
            return Ok(reply);
        }
        match composed.append_validation_report(report) {
            Ok(delta) => {
                current = delta.message.clone();
            }
            Err(_) => return Ok(reply),
        }
    }
}

fn chat_read_boundary(anchor: &dawnsight_mcp::PromptAnchor) -> String {
    match anchor.max_spoiler_scope.as_deref() {
        Some("full_series") => "｜本轮可查全剧".into(),
        Some("up_to_episode") => "｜本轮可查至本集结束".into(),
        _ => format!(
            "｜本轮可查至本集 {}，勿引用范围外的历史剧情",
            format_timestamp_ms(anchor.preview_through_ms())
        ),
    }
}

/// Fold the enriched video context into plain prompt text.
///
/// The sidecar engine takes text + image blocks (no structured context
/// envelope), so the media anchor travels as a compact header. Information
/// content matches the previous wire envelope; only the framing changed.
fn fold_context_text(context: &Option<VideoPromptContext>, text: String) -> String {
    let Some(context) = context.as_ref().filter(|value| !value.is_empty()) else {
        return text;
    };
    let mut header = String::from("【当前媒体】");
    let display_title = context
        .media_title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if let Some(title) = display_title {
        header.push_str(title);
    } else if let Some(path) = context
        .media_path
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        header.push_str(path);
    }
    if let Some(ep_title) = context
        .episode_title
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty() && display_title != Some(*value))
    {
        header.push_str(&format!("｜本集：{ep_title}"));
    }
    if let Some(position_ms) = context.position_ms {
        header.push_str(&format!("｜位置{}", format_timestamp_ms(position_ms)));
    }
    if let Some(duration_ms) = context.duration_ms {
        header.push_str(&format!(" / 时长{}", format_timestamp_ms(duration_ms)));
    }
    if let Some(choice) = context
        .subtitle_choice_id
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        header.push_str(&format!("｜字幕{choice}"));
    }
    if let Some(overview) = context
        .episode_overview
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        let compact = overview
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        if !compact.is_empty() {
            header.push_str(&format!("\n【本集简介】{compact}"));
        }
    }
    if text.trim().is_empty() {
        return header;
    }
    format!("{header}\n{text}")
}

fn format_timestamp_ms(ms: u64) -> String {
    let total_sec = ms / 1000;
    let hours = total_sec / 3600;
    let minutes = (total_sec % 3600) / 60;
    let seconds = total_sec % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

// The renderer supplies the subject, never an evidence ceiling. A selection
// can only extend clip access after checking the active file and watch ledger.
fn freeze_evidence(
    state: &AppState,
    anchor: &mut crate::mcp::PromptAnchor,
    ctx: &VideoPromptContext,
    preset: dawnsight_mcp::ChatSpoilerPreset,
) -> Result<(), AcpError> {
    use crate::state::watch::{media_key, open_library_database};
    anchor.evidence = crate::mcp::EvidenceScope::new(
        ctx.media_version.clone(),
        ctx.subtitle_delay_ms,
        ctx.audio_stream_index,
    );
    anchor.apply_chat_spoiler_preset(preset);
    let stale = || AcpError::bad_request("原视频已变化，请重新确认提问位置");
    if !anchor.media_matches() {
        return Err(stale());
    }
    if ctx.media_version.is_none() && ctx.selected_end_ms.is_none() {
        return Ok(());
    }
    let active = || {
        state
            .with_player(|p| {
                Ok(p.local_media().and_then(|(_, media)| {
                    let file = p.watch_revision()?;
                    (media.playback_target() == anchor.media_path
                        && ctx
                            .media_version
                            .as_ref()
                            .is_none_or(|v| *v == file.version()))
                    .then_some(file)
                }))
            })
            .map_err(|_| stale())
    };
    let file = active()?;
    if ctx.media_version.is_some() && file.is_none() {
        return Err(stale());
    }
    if let (Some(end), Some(file)) = (ctx.selected_end_ms, file) {
        state
            .flush_watched()
            .map_err(|_| AcpError::bad_request("无法保存观看记录，请重试"))?;
        let coverage = open_library_database()
            .map_err(|_| stale())?
            .watched(&media_key(&file))
            .map_err(|_| stale())?;
        if active()?.as_ref() != Some(&file) || !anchor.media_matches() {
            return Err(stale());
        }
        anchor.verify_selection(end, &coverage);
    }
    Ok(())
}

/// Include the episode plot only on a media switch and within scope.
fn enrich_prompt_context(
    context: Option<VideoPromptContext>,
    snapshot: &dawnsight_mcp::DawnsightMcpSnapshot,
    media_changed: bool,
) -> Option<VideoPromptContext> {
    let mut ctx = context.unwrap_or_default();
    ctx.episode_title = None;
    ctx.episode_overview = None;

    if let Some(anchor) = snapshot.anchor.as_ref() {
        if ctx.media_path.as_ref().is_none_or(|s| s.trim().is_empty()) {
            ctx.media_path = Some(anchor.media_path.clone());
        }
        if ctx.media_title.as_ref().is_none_or(|s| s.trim().is_empty()) {
            ctx.media_title = anchor.media_title.clone();
        }
        if ctx.position_ms.is_none() {
            ctx.position_ms = Some(anchor.position_ms);
        }
        if ctx.duration_ms.is_none() {
            ctx.duration_ms = anchor.duration_ms;
        }
        if ctx
            .subtitle_choice_id
            .as_ref()
            .is_none_or(|s| s.trim().is_empty())
        {
            ctx.subtitle_choice_id = anchor.subtitle_choice_id.clone();
        }
        if ctx.season.is_none() {
            ctx.season = anchor.season;
        }
        if ctx.episode.is_none() {
            ctx.episode = anchor.episode;
        }
    }
    if let Some(episode) = snapshot.current_episode.as_ref() {
        if ctx.season.is_none() {
            ctx.season = episode.season;
        }
        if ctx.episode.is_none() {
            ctx.episode = episode.episode;
        }
        // Conditional: pack episode plot into the prompt only on media switch.
        if media_changed {
            ctx.episode_title = episode.title.clone();
            ctx.episode_overview = episode.overview.clone();
        }
    }
    if ctx.is_empty() {
        None
    } else {
        Some(ctx)
    }
}

#[tauri::command]
pub fn acp_task_contracts() -> Vec<AcpTaskContract> {
    let repository = PromptRepository::new();
    TaskId::ALL
        .iter()
        .map(|task_id| {
            let definition = repository.definition(*task_id);
            AcpTaskContract {
                task_id: definition.task_id.as_str().to_string(),
                output_contract_version: definition.output_contract_version.to_string(),
                prompt_version: definition.version.to_string(),
            }
        })
        .collect()
}

/// Versioned task contracts owned by the Rust prompt repository.
///
/// Only identifiers and versions cross the IPC boundary here. Prompt role,
/// objectives and rules stay in Rust and are never exposed to the frontend.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AcpTaskContract {
    pub task_id: String,
    pub output_contract_version: String,
    pub prompt_version: String,
}

#[tauri::command]
pub async fn acp_cancel(app: AppHandle, profile_id: String) -> Result<(), AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("app state unavailable")));
        };
        if let Some(chat) = state.acp.get(&profile_id) {
            chat.service.request_cancel();
        }
        Ok(())
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp cancel join: {error}"))))?
}

#[tauri::command]
pub async fn acp_set_session_model(
    state: State<'_, AppState>,
    profile_id: String,
    model_id: Option<String>,
    reasoning_effort: Option<String>,
    on_event: Channel<AcpEvent>,
) -> Result<crate::acp::AcpSessionModelOptions, AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _dispatch = chat.begin()?;
        chat.service
            .set_session_model(model_id, reasoning_effort, |event| {
                if let Err(error) = on_event.send(event) {
                    tracing::warn!(%error, "failed to send ACP set session model event");
                }
            })
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp set session model join: {error}"))))?
}

/// Generic `session/set_config_option` for parameterized agents (cursor
/// mode/model/effort/context/fast …). The value must be agent-advertised;
/// anything else is rejected by the agent with `Invalid params`.
#[tauri::command]
pub async fn acp_set_session_config(
    state: State<'_, AppState>,
    profile_id: String,
    config_id: String,
    value: String,
    on_event: Channel<AcpEvent>,
) -> Result<crate::acp::AcpSessionModelOptions, AcpError> {
    let chat = state.acp.require(&profile_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _dispatch = chat.begin()?;
        chat.service.set_session_config(config_id, value, |event| {
            if let Err(error) = on_event.send(event) {
                tracing::warn!(%error, "failed to send ACP set session config event");
            }
        })
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp set session config join: {error}"))))?
}

#[tauri::command]
pub async fn acp_new_chat(
    state: State<'_, AppState>,
    cwd: Option<String>,
    profile_id: Option<String>,
    client_settings: Option<AcpClientSettings>,
    profiles: AgentProfilesHint,
    on_event: Channel<AcpEvent>,
) -> Result<(), AcpError> {
    let chats = state.acp.clone();
    let settings = client_settings.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let chat = chats.open(&profiles, profile_id.as_deref())?;
        let _dispatch = chat.begin()?;
        let acp = &chat.service;
        adapter::reset_prompt_snapshot_state(&chat.snapshots);
        acp.new_chat(cwd, profile_id, settings, profiles, |event| {
            if let Err(error) = on_event.send(event) {
                tracing::warn!(%error, "failed to send ACP new chat event");
            }
        })
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp new chat join: {error}"))))?
}

/// Switch the visible conversation on the live agent process when possible
/// (close + resume/new without respawning). Falls back to a full connect
/// honoring the hint when no live process exists.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn acp_switch_session(
    state: State<'_, AppState>,
    cwd: Option<String>,
    profile_id: Option<String>,
    saved_session: Option<SavedSessionHint>,
    client_settings: Option<AcpClientSettings>,
    profiles: AgentProfilesHint,
    on_event: Channel<AcpEvent>,
) -> Result<(), AcpError> {
    let chats = state.acp.clone();
    let settings = client_settings.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        let chat = chats.open(&profiles, profile_id.as_deref())?;
        let _dispatch = chat.begin()?;
        let acp = &chat.service;
        adapter::reset_prompt_snapshot_state(&chat.snapshots);
        acp.switch_session(
            cwd,
            profile_id,
            saved_session,
            settings,
            profiles,
            |event| {
                if let Err(error) = on_event.send(event) {
                    tracing::warn!(%error, "failed to send ACP switch session event");
                }
            },
        )
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp switch session join: {error}"))))?
}

#[tauri::command]
pub async fn acp_close(app: AppHandle, profile_id: String) -> Result<(), AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(state) = app.try_state::<AppState>() else {
            return Err(AcpError::internal(Some("app state unavailable")));
        };
        state.acp.close(&profile_id)
    })
    .await
    .map_err(|error| AcpError::internal(Some(&format!("acp close join: {error}"))))?
}
