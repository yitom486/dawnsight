//! The client chooses coordinates and an opaque subtitle revision. Paths are
//! resolved only from the library containing the active, matched episode.
use super::*;
use crate::{
    commands::story::{
        knowledge::replay::track,
        watched::{verified_series, VerifiedSeries},
    },
    mcp::replay::SeriesOffer,
    media::MediaInspector,
    player::{
        service::replay::{EpisodeAnchor, EpisodeClip, Subtitle},
        PlayerError, PlayerErrorCode,
    },
    state::replay::{Episode, SeriesScope},
    SubtitleService,
};
use dawnsight_core::{media_source::FileRevision, MediaSource};
use dawnsight_library::Database;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::PathBuf;

#[derive(Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Source {
    season: u32,
    episode: u32,
    token: String,
}

#[derive(Serialize)]
pub(crate) struct Choice {
    token: String,
    label: String,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    subtitle: Subtitle,
}

fn invalid() -> AcpError {
    AcpError::bad_request("无法核验所选剧集、字幕或已看范围，请重新选择")
}

struct Catalog {
    db: Database,
    series: VerifiedSeries,
    epoch: u64,
    mode: WatchMode,
    resources: Option<PathBuf>,
}

impl Catalog {
    fn open(app: &AppHandle, path: &str, mode: WatchMode) -> Result<Self, AcpError> {
        let state = app.state::<AppState>();
        let (epoch, file) = state
            .with_player(|p| {
                Ok(p.local_media().and_then(|(epoch, media)| {
                    (media.playback_target() == path && !p.replaying())
                        .then_some((epoch, p.watch_revision()?))
                }))
            })
            .map_err(|_| stale())?
            .ok_or_else(stale)?;
        let db = open_library_database().map_err(|_| invalid())?;
        let series = verified_series(&state, &db, path, &file)
            .map_err(|_| AcpError::bad_request("请先在媒体库中匹配当前剧集"))?;
        Ok(Self {
            db,
            series,
            epoch,
            mode,
            resources: app.path().resource_dir().ok(),
        })
    }

    fn allowed(&self, ep: Episode, file: &FileRevision) -> Result<bool, AcpError> {
        Ok((ep < self.series.current
            || (ep > self.series.current && self.mode == WatchMode::Rewatch))
            && !self
                .db
                .watched(&media_key(file))
                .map_err(|_| invalid())?
                .intervals()
                .is_empty())
    }

    fn choices(&self, ep: Episode) -> Result<Vec<Choice>, AcpError> {
        let file = self.series.files.get(&ep).ok_or_else(invalid)?;
        if !self.allowed(ep, file)? {
            return Err(invalid());
        }
        let origin = self
            .series
            .files
            .get(&self.series.current)
            .ok_or_else(invalid)?;
        let prefix = format!(
            "watched.v1:{}:{:?}:{}:{:?}:{}:{ep:?}:{}",
            self.epoch,
            self.mode,
            self.series.id,
            self.series.current,
            media_key(origin),
            media_key(file)
        );
        Ok(
            SubtitleService::list_choices_with(&file.canonical, self.resources.as_ref())
                .map_err(|_| invalid())?
                .into_iter()
                .filter(|c| c.supported)
                .enumerate()
                .filter_map(|(i, c)| {
                    let subtitle = track(&c.id)?;
                    let (kind, revision) = match &subtitle {
                        Subtitle::Embedded(_) => ("内嵌", String::new()),
                        Subtitle::Sidecar(rev)
                            if rev.canonical.parent() == file.canonical.parent() =>
                        {
                            ("外挂", media_key(rev))
                        }
                        _ => return None,
                    };
                    let token = format!(
                        "{:x}",
                        Sha256::digest(format!("{prefix}:{revision}:{}", c.id))
                    );
                    let label = format!(
                        "字幕 {} · {kind} · {} · {}",
                        i + 1,
                        c.language.as_deref().unwrap_or("未知语言"),
                        c.codec_name.as_deref().unwrap_or("文本")
                    );
                    Some(Choice {
                        token,
                        label,
                        id: c.id,
                        subtitle,
                    })
                })
                .collect(),
        )
    }
}

#[tauri::command]
pub(crate) async fn acp_watched_episodes(
    app: AppHandle,
    media_path: String,
    mode: WatchMode,
) -> Result<Vec<Episode>, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        let catalog = Catalog::open(&app, &media_path, mode)?;
        let mut episodes = Vec::new();
        for (&ep, file) in &catalog.series.files {
            if catalog.allowed(ep, file)? {
                episodes.push(ep);
            }
        }
        episodes.sort_unstable();
        Ok(episodes)
    })
    .await
    .map_err(|_| invalid())?
}

#[tauri::command]
pub(crate) async fn acp_watched_tracks(
    app: AppHandle,
    media_path: String,
    mode: WatchMode,
    season: u32,
    episode: u32,
) -> Result<Vec<Choice>, AcpError> {
    tauri::async_runtime::spawn_blocking(move || {
        Catalog::open(&app, &media_path, mode)?.choices((season, episode))
    })
    .await
    .map_err(|_| invalid())?
}

pub(super) fn prepare(
    app: &AppHandle,
    q: &Question,
    snapshot: &DawnsightMcpSnapshot,
    epoch: u64,
    lease: &crate::acp::watched::Lease,
    retrieval: &mut Retrieval,
) -> Result<(SeriesScope, SeriesOffer, Option<StoryRecall>), AcpError> {
    let catalog = Catalog::open(app, &q.media_path, q.mode)?;
    if catalog.epoch != epoch {
        return Err(stale());
    }
    let current = catalog.series.current;
    let anchor = snapshot.anchor.as_ref().ok_or_else(invalid)?.position_ms;
    let mut scope = SeriesScope {
        current,
        anchor,
        mode: q.mode,
        series: catalog.series.id.clone(),
        sources: Default::default(),
    };
    let mut selected = Vec::new();
    let mut tracks = std::collections::HashMap::new();
    for (ep, token) in std::iter::once((current, None)).chain(
        q.sources
            .iter()
            .map(|src| ((src.season, src.episode), Some(&src.token))),
    ) {
        lease.check()?;
        if scope.sources.contains_key(&ep) {
            return Err(invalid());
        }
        let file = catalog.series.files.get(&ep).ok_or_else(invalid)?;
        let mut snapshot = snapshot.clone();
        let a = snapshot.anchor.as_mut().ok_or_else(invalid)?;
        let subtitle = if let Some(token) = token {
            let choice = catalog
                .choices(ep)?
                .into_iter()
                .find(|c| &c.token == token)
                .ok_or_else(invalid)?;
            let duration =
                MediaInspector::inspect_with(&file.canonical, catalog.resources.as_ref())
                    .map_err(|_| invalid())?
                    .duration_ms
                    .ok_or_else(invalid)?;
            let path = file.canonical.to_str().ok_or_else(invalid)?.to_owned();
            snapshot.session.as_mut().ok_or_else(invalid)?.media_path = Some(path.clone());
            a.media_path = path;
            a.evidence = crate::mcp::EvidenceScope::new(Some(file.version()), 0, None);
            a.duration_ms = Some(duration);
            a.position_ms = if ep < current { duration } else { 0 };
            a.subtitle_choice_id = Some(choice.id);
            choice.subtitle
        } else {
            track(&q.subtitle_choice_id).ok_or_else(invalid)?
        };
        a.season = Some(ep.0);
        a.episode = Some(ep.1);
        tracks.insert(
            ep,
            (
                media_key(file),
                a.subtitle_choice_id.clone().ok_or_else(invalid)?,
            ),
        );
        scope.sources.insert(ep, (file.clone(), subtitle));
        selected.push((ep, snapshot));
    }
    // Resolve all opaque tokens before considering any archive dependencies.
    let story_start = std::time::Instant::now();
    let recall = if retrieval.query.is_local() {
        None
    } else {
        StoryRecall::load(
            &catalog.db,
            &scope.series,
            current,
            tracks,
            (q.mode, anchor),
            &q.text,
        )
        .map_err(|_| invalid())?
    };
    lease.record_story(story_start);
    let mut offers = Vec::new();
    for (ep, snapshot) in selected {
        lease.check()?;
        let (file, _) = scope.sources.get(&ep).ok_or_else(invalid)?;
        let media = MediaSource::Local {
            path: snapshot
                .anchor
                .as_ref()
                .ok_or_else(invalid)?
                .media_path
                .clone(),
        };
        let coverage = catalog
            .db
            .watched(&media_key(file))
            .map_err(|_| invalid())?;
        let coverage = retrieval.coverage(coverage, file, catalog.resources.as_ref())?;
        let offer_start = std::time::Instant::now();
        let offer = WatchedOffer::prepare(
            &snapshot,
            &media,
            file,
            q.mode,
            coverage,
            &retrieval.query,
            &StoryRecall::hints(recall.as_ref(), Some(ep)),
        )
        .map_err(|_| invalid())?;
        lease.record_offer(offer_start);
        if ep != current && !offer.has_visible_dialogue() {
            return Err(AcpError::bad_request(
                "所选剧集中没有完整看过的台词，请调整范围",
            ));
        }
        offers.push((ep, offer));
    }
    let offer = SeriesOffer::new(current, offers).map_err(|_| invalid())?;
    let story = recall.and_then(|r| r.used(offer.hint_ids()));
    Ok((scope, offer, story))
}

pub(super) fn verify(
    state: &AppState,
    scope: &SeriesScope,
    path: &str,
    story: Option<&StoryRecall>,
) -> Result<Database, AcpError> {
    let db = open_library_database().map_err(|_| invalid())?;
    let (file, _) = scope.sources.get(&scope.current).ok_or_else(invalid)?;
    let series = verified_series(state, &db, path, file).map_err(|_| invalid())?;
    if series.id != scope.series || series.current != scope.current {
        return Err(invalid());
    }
    for (ep, (file, subtitle)) in &scope.sources {
        if series.files.get(ep) != Some(file) {
            return Err(invalid());
        }
        if let Subtitle::Sidecar(rev) = subtitle {
            if FileRevision::read(&rev.canonical).ok().as_ref() != Some(rev) {
                return Err(invalid());
            }
        }
    }
    if let Some(recall) = story {
        recall.verify(&db).map_err(|_| invalid())?;
    }
    Ok(db)
}

pub(crate) fn start(state: &AppState, id: &str, index: Option<usize>) -> Result<(), PlayerError> {
    let denied = || {
        PlayerError::new(
            PlayerErrorCode::InvalidState,
            "跨集引用或已看范围已失效，请重新提问",
            None,
        )
    };
    let answer = state
        .replays
        .watched
        .lock()
        .map_err(|_| denied())?
        .clone()
        .filter(|a| a.id == id)
        .ok_or_else(denied)?;
    let WatchedPlan::Series(scope, plan) = &answer.plan else {
        return Err(denied());
    };
    let (ticket, media) = state.with_player(|p| p.replay_ticket(answer.epoch))?;
    let ranges = plan.recheck(index).map_err(|_| denied())?;
    let db = verify(state, scope, media.playback_target(), answer.story.as_ref())
        .map_err(|_| denied())?;
    let mut clips = Vec::new();
    for (ep, start_ms, end_ms) in ranges {
        let (file, subtitle) = scope.sources.get(&ep).ok_or_else(denied)?;
        if !db
            .watched(&media_key(file))
            .map_err(|_| denied())?
            .covers(start_ms, end_ms)
        {
            return Err(denied());
        }
        clips.push(EpisodeClip {
            file: file.clone(),
            season: ep.0,
            episode: ep.1,
            start_ms,
            end_ms,
            subtitle: subtitle.clone(),
        });
    }
    state.with_player(|p| {
        let live = state.replays.watched.lock().map_err(|_| denied())?;
        if !live.as_ref().is_some_and(|a| Arc::ptr_eq(a, &answer))
            || (scope.mode == WatchMode::Strict && p.snapshot().current_time_ms < scope.anchor)
        {
            return Err(denied());
        }
        state.emit(p.start_episode_replay(ticket, EpisodeAnchor::Question(scope.anchor), clips)?);
        Ok(())
    })
}
