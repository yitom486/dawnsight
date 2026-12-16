//! Local, one-shot, watched-only chat. The ordinary chat snapshot, remote
//! history, media descriptions, notes and attachments never enter this path.
mod chapter;
pub(crate) mod series;
use crate::commands::story::watched::StoryRecall;
use crate::state::replay::{WatchedAnswer, WatchedPlan};
use crate::{
    acp::{AcpClientSettings, AcpError, AgentProfilesHint},
    mcp::{
        replay::{ReplayPreview, WatchMode, WatchedOffer, WatchedQuery},
        DawnsightMcpSnapshot, PromptAnchor, SessionPolicy,
    },
    state::{
        watch::{media_key, open_library_database},
        AppState,
    },
};
use serde::Deserialize;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Question {
    request_id: String,
    media_path: String,
    position_ms: u64,
    revision: u64,
    subtitle_choice_id: String,
    mode: WatchMode,
    text: String,
    #[serde(default)]
    sources: Vec<series::Source>,
}

fn stale() -> AcpError {
    AcpError::bad_request("播放位置或视频已变化，请重新提问")
}

#[tauri::command]
pub(crate) fn acp_watched_cancel(state: State<'_, AppState>, request_id: String) {
    state.watched_chat.cancel(&request_id);
    if let Ok(mut slot) = state.replays.watched.lock() {
        if slot
            .as_ref()
            .is_some_and(|answer| answer.request == request_id)
        {
            slot.take();
        }
    }
}

#[tauri::command]
pub(crate) async fn acp_watched_prompt(
    app: AppHandle,
    question: Question,
    profiles: AgentProfilesHint,
    client_settings: AcpClientSettings,
) -> Result<Option<ReplayPreview>, AcpError> {
    run(app, question, Some((profiles, client_settings))).await
}

// Separate IPC: a local search has no profile, model configuration or agent
// fallback. It shares the playback scope, cancellation and revocation path.
#[tauri::command]
pub(crate) async fn search_watched_dialogue(
    app: AppHandle,
    question: Question,
) -> Result<Option<ReplayPreview>, AcpError> {
    run(app, question, None).await
}

async fn run(
    app: AppHandle,
    mut q: Question,
    agent: Option<(AgentProfilesHint, AcpClientSettings)>,
) -> Result<Option<ReplayPreview>, AcpError> {
    if q.text.trim().is_empty()
        || q.text.chars().count() > 2000
        || q.request_id.is_empty()
        || q.request_id.len() > 128
    {
        return Err(AcpError::bad_request(if agent.is_some() {
            "请输入不超过 2000 字的问题"
        } else {
            "请输入有效的搜索词"
        }));
    }
    if !q.subtitle_choice_id.starts_with("sidecar:")
        && !q.subtitle_choice_id.starts_with("embedded:")
    {
        return Err(AcpError::bad_request("请先选择本集的本地文本字幕"));
    }
    if q.sources.len() > 3 {
        return Err(AcpError::bad_request("最多同时添加三集"));
    }
    let mut chapter = None;
    let query = if agent.is_some() {
        let (requested, body) = chapter::split(&q.text)?;
        chapter = requested;
        q.text = body.to_owned();
        WatchedQuery::ask(&q.text)
    } else {
        WatchedQuery::local(&q.text).map_err(|_| {
            AcpError::bad_request("请用 | 分隔 1 至 8 个非空搜索词，每个最多 120 字")
        })?
    };
    // Register before dispatching blocking work so an immediate cancel
    // finds the request even when the worker queue is saturated.
    let lease = app
        .state::<AppState>()
        .watched_chat
        .begin(q.request_id.clone())?;
    app.state::<AppState>()
        .replays
        .watched
        .lock()
        .map_err(|_| stale())?
        .take();
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        lease.check()?;
        let active = || {
            state
                .with_player(|p| {
                    let s = p.snapshot();
                    Ok(p.local_media().and_then(|(epoch, media)| {
                        (media.playback_target() == q.media_path
                            && q.revision == s.revision
                            && s.replay.is_none())
                        .then_some((epoch, media, p.watch_revision()?, s))
                    }))
                })
                .map_err(|_| stale())?
                .ok_or_else(stale)
        };
        let (epoch, media, file, s) = active()?;
        let position_ms = s.current_time_ms.min(q.position_ms);
        state
            .flush_watched()
            .map_err(|_| AcpError::bad_request("无法保存观看记录，请稍后重试"))?;
        let mut snapshot = DawnsightMcpSnapshot::empty();
        snapshot.anchor = Some(PromptAnchor {
            media_path: q.media_path.clone(),
            media_title: None,
            library_root: None,
            group_key: None,
            season: None,
            episode: None,
            position_ms,
            duration_ms: Some(s.duration_ms),
            sent_at_ms: snapshot.updated_at_ms,
            subtitle_choice_id: Some(q.subtitle_choice_id.clone()),
            transcript_window_radius_sec: None,
            max_spoiler_scope: None,
        });
        snapshot.session = Some(SessionPolicy {
            turn: 1,
            media_path: Some(q.media_path.clone()),
            library_warmed_turn: 0,
            library_warm_every: 0,
        });
        let check = || {
            lease.check()?;
            let (current, _, revision, now) = active()?;
            if current != epoch
                || revision != file
                || (q.mode == WatchMode::Strict && now.current_time_ms < position_ms)
            {
                return Err(stale());
            }
            Ok(())
        };
        check()?;
        let rejected = || {
            AcpError::bad_request(if query.is_local() {
                "搜索结果已失效，请重新搜索"
            } else {
                "回答未通过台词核验，请重新提问"
            })
        };
        let story;
        let answer = if q.sources.is_empty() {
            let unreadable = || AcpError::bad_request("无法读取观看记录，请稍后重试");
            let db = open_library_database().map_err(|_| unreadable())?;
            let coverage = db.watched(&media_key(&file)).map_err(|_| unreadable())?;
            let coverage = chapter::restrict(
                coverage,
                chapter,
                &file,
                app.path().resource_dir().ok().as_ref(),
            )?;
            let recall = if query.is_local() {
                None
            } else {
                StoryRecall::single(
                    &state,
                    &db,
                    &q.media_path,
                    &file,
                    &q.subtitle_choice_id,
                    (q.mode, position_ms),
                    &q.text,
                )
                .map_err(|_| rejected())?
            };
            let offer = WatchedOffer::prepare(
                &snapshot,
                &media,
                &file,
                q.mode,
                coverage,
                &query,
                &StoryRecall::hints(recall.as_ref(), None),
            )
            .map_err(|_| AcpError::bad_request("无法核验本集字幕，请检查视频和所选字幕"))?;
            if !offer.has_visible_dialogue() {
                return Err(AcpError::bad_request("当前范围内还没有完整看过的台词"));
            }
            story = recall.and_then(|r| r.used(offer.hint_ids()));
            let verify = || {
                if let Some(r) = &story {
                    r.verify_single(&state, &db, &q.media_path, &file)
                        .map_err(|_| rejected())?;
                }
                check()
            };
            verify()?;
            let selected = if let Some((profiles, settings)) = &agent {
                let output = lease.ask(profiles, settings, offer.prompt())?;
                verify()?;
                offer.select(&media, &output)
            } else {
                offer.local_results(&media)
            };
            selected
                .map_err(|_| rejected())?
                .map(|(preview, plan)| (preview, WatchedPlan::Single(Arc::new(plan))))
        } else {
            let (scope, offer, recall) =
                series::prepare(&app, &q, &snapshot, epoch, &lease, &query, chapter)?;
            story = recall;
            series::verify(&state, &scope, &q.media_path, story.as_ref())?;
            check()?;
            let selected = if let Some((profiles, settings)) = &agent {
                let output = lease.ask(profiles, settings, offer.prompt())?;
                check()?;
                offer.select(&output)
            } else {
                offer.local_results()
            }
            .map_err(|_| rejected())?;
            series::verify(&state, &scope, &q.media_path, story.as_ref())?;
            selected.map(|(preview, plan)| (preview, WatchedPlan::Series(scope, plan)))
        };
        check()?;
        let Some((preview, plan)) = answer else {
            return Ok(None);
        };
        let mut slot = state.replays.watched.lock().map_err(|_| stale())?;
        lease.check()?;
        *slot = Some(Arc::new(WatchedAnswer {
            request: q.request_id,
            id: preview.id.clone(),
            epoch,
            plan,
            story,
        }));
        Ok(Some(preview))
    })
    .await
    .map_err(|_| AcpError::internal(Some("watched chat worker failed")))?
}
