//! Explicit authorization for whole earlier episodes. This job neither
//! consumes nor grants watch coverage, and never exposes paths to the model.
pub(super) mod analysis;
pub(crate) mod automatic;
pub(crate) mod companion;
pub(crate) mod inspect;
mod job;
pub(crate) mod shelf;

use super::{
    open_story_db,
    watched::{self, VerifiedSeries},
};
use crate::{
    acp::{AcpError, AgentProfilesHint},
    state::{watch::media_key, AppState},
    ytdl::provider,
    SubtitleService,
};
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::{AnalysisTrack, Database, SubtitleCueInput, SubtitleImport};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{collections::BTreeSet, path::Path};
use tauri::{ipc::Channel, AppHandle, Manager, State};

type Episode = (u32, u32);
type Result<T> = std::result::Result<T, AcpError>;
fn stale() -> AcpError {
    AcpError::bad_request("剧集或字幕已变化，请重新选择补录范围")
}
fn storage() -> AcpError {
    AcpError::bad_request("无法读写本地剧情档案，请稍后重试")
}

struct Scope {
    epoch: u64,
    series: VerifiedSeries,
}
impl Scope {
    fn open(state: &AppState, path: &str, db: &Database) -> Result<Self> {
        let (epoch, file, _) = watched::active(state, path).map_err(|_| stale())?;
        let series = watched::verified_series(state, db, path, &file)
            .map_err(|_| AcpError::bad_request("请先在媒体库中匹配当前电视剧并刷新剧集列表"))?;
        Ok(Self { epoch, series })
    }
    fn key(&self, ep: Episode, version: &str) -> String {
        format!(
            "{:x}",
            Sha256::digest(format!(
                "{}:{}:{:?}:{ep:?}:{version}",
                self.epoch, self.series.id, self.series.current
            ))
        )
    }
    fn file(&self, ep: Episode) -> Result<&FileRevision> {
        if !earlier(ep, self.series.current) {
            return Err(stale());
        }
        self.series.files.get(&ep).ok_or_else(stale)
    }
}

fn earlier(ep: Episode, current: Episode) -> bool {
    ep.0 > 0 && ep.1 > 0 && ep < current
}

#[derive(Serialize)]
pub(crate) struct Row {
    season: u32,
    episode: u32,
    tracks: Vec<Track>,
    problem: Option<&'static str>,
}
#[derive(Serialize)]
struct Track {
    token: String,
    label: String,
    language: Option<String>,
    suspect: bool,
    pending: bool,
    #[serde(rename = "durationMs")]
    duration_ms: Option<u64>,
    packets: Option<u32>,
    done: bool,
    #[serde(rename = "relationsOnly")]
    relations_only: bool,
    stored: bool,
    #[serde(skip)]
    id: String,
    #[serde(skip)]
    version: String,
}

pub(super) fn version(file: &FileRevision, id: &str) -> Option<String> {
    if FileRevision::read(&file.canonical).ok().as_ref() != Some(file) {
        return None;
    }
    let revision = if let Some(path) = id.strip_prefix("sidecar:") {
        let rev = FileRevision::read(Path::new(path)).ok()?;
        if rev.canonical.parent() != file.canonical.parent() {
            return None;
        }
        media_key(&rev)
    } else if id.starts_with("cache:") {
        let (path, _) = provider::cached_choice_file(file.canonical.to_str()?, id).ok()?;
        media_key(&FileRevision::read(&path).ok()?)
    } else if id.starts_with("embedded:") {
        String::new()
    } else {
        return None;
    };
    Some(format!(
        "{:x}",
        Sha256::digest(format!("{}:{id}:{revision}", media_key(file)))
    ))
}

fn choices_for(app: &AppHandle, file: &FileRevision) -> Result<Vec<(String, String)>> {
    let mut choices = SubtitleService::list_choices_with(
        &file.canonical,
        app.path().resource_dir().ok().as_ref(),
    )
    .map_err(|_| stale())?;
    choices.extend(provider::list_cached_choices(
        file.canonical.to_str().ok_or_else(stale)?,
    ));
    Ok(choices
        .into_iter()
        .filter(|c| c.supported)
        .map(|c| (c.id, c.label))
        .collect())
}

fn tracks(app: &AppHandle, scope: &Scope, ep: Episode, db: &Database) -> Result<Vec<Track>> {
    let file = scope.file(ep)?;
    let mut result = Vec::new();
    let (mut choices, info) =
        SubtitleService::choices_and_info(&file.canonical, app.path().resource_dir().ok().as_ref())
            .map_err(|_| stale())?;
    choices.extend(provider::list_cached_choices(
        file.canonical.to_str().ok_or_else(stale)?,
    ));
    let duration_ms = info.as_ref().and_then(|m| m.duration_ms);
    for choice in choices.into_iter().filter(|c| c.supported) {
        let stream = choice
            .stream_index
            .and_then(|index| info.as_ref()?.streams.iter().find(|s| s.index == index));
        let id = choice.id;
        let mut label = choice.label;
        if let Some(stream) = stream {
            label.push_str(&format!(" · #{}", stream.index));
            if let Some(title) = &stream.subtitle_title {
                label.push_str(&format!(
                    " · {}",
                    title.chars().take(60).collect::<String>()
                ));
            }
            if stream.subtitle_forced {
                label.push_str(" · 强制字幕");
            }
        }
        let packets = stream.and_then(|s| s.subtitle_packets);
        let suspect = stream.is_some_and(|s| s.subtitle_forced)
            || label.to_ascii_lowercase().contains("forced")
            || label.contains("强制字幕")
            || packets.is_some_and(|n| inspect::sparse(n as usize, None, duration_ms));
        let Some(version) = version(file, &id) else {
            continue;
        };
        let status = db
            .repository()
            .subtitle_status(&scope.series.id, ep.0, ep.1, &version)
            .map_err(|_| storage())?;
        let analyzed = status == Some(true);
        let done = if analyzed {
            let hash = db
                .repository()
                .saved_subtitle_hash(&scope.series.id, ep.0, ep.1, &version)
                .map_err(|_| storage())?
                .ok_or_else(stale)?;
            db.repository()
                .analyzed_lines(&AnalysisTrack {
                    series: &scope.series.id,
                    season: ep.0,
                    episode: ep.1,
                    version: &version,
                    hash: &hash,
                })
                .map_err(|_| storage())?
                .contains(&0)
        } else {
            false
        };
        result.push(Track {
            pending: !done
                && db
                    .repository()
                    .backfill_pending(&scope.series.id, ep, &version)
                    .map_err(|_| storage())?,
            language: choice.language,
            suspect,
            duration_ms,
            packets,
            token: scope.key(ep, &version),
            version,
            done,
            relations_only: analyzed && !done,
            stored: status.is_some(),
            label,
            id,
        });
    }
    Ok(result)
}

#[tauri::command]
pub(crate) async fn story_backfill_preview(app: AppHandle, media_path: String) -> Result<Vec<Row>> {
    tauri::async_runtime::spawn_blocking(move || {
        let db = open_story_db().map_err(|_| storage())?;
        let state = app.state::<AppState>();
        let scope = Scope::open(&state, &media_path, &db)?;
        let current = scope.series.current;
        let mut episodes: BTreeSet<_> = scope
            .series
            .files
            .keys()
            .copied()
            .filter(|&ep| earlier(ep, current))
            .collect();
        // Include gaps so missing or ambiguous episodes cannot look completed.
        if current.0 > 0 && current.1 <= 1000 {
            episodes.extend((1..current.1).map(|n| (current.0, n)));
        }
        let mut rows = Vec::new();
        for ep in episodes {
            let (tracks, problem) = if !scope.series.files.contains_key(&ep) {
                (vec![], Some("未找到唯一匹配的视频"))
            } else {
                let tracks = tracks(&app, &scope, ep, &db)?;
                let problem = tracks.is_empty().then_some("没有可用文本字幕");
                (tracks, problem)
            };
            rows.push(Row {
                season: ep.0,
                episode: ep.1,
                tracks,
                problem,
            });
        }
        Ok(rows)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Selection {
    season: u32,
    episode: u32,
    token: String,
    #[serde(rename = "sampleHash")]
    sample_hash: Option<String>,
    #[serde(default)]
    restart: bool,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    #[serde(skip_serializing_if = "Option::is_none")]
    spend: Option<crate::acp::Spend>,
    season: u32,
    episode: u32,
    block: usize,
    blocks: usize,
    lines: usize,
    saved: usize,
    skipped: usize,
    memories: usize,
    protected: usize,
    attempt: usize,
    accepted: usize,
    verified: usize,
    reused: usize,
    issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    review: Option<job::Review>,
}

#[tauri::command]
pub(crate) fn story_backfill_cancel(state: State<'_, AppState>, request_id: String) {
    state.story_import.cancel(&request_id);
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum ImportMode {
    Local,
    Analysis(job::Options),
}

#[tauri::command]
pub(crate) async fn story_backfill_run(
    app: AppHandle,
    request_id: String,
    media_path: String,
    mut selection: Vec<Selection>,
    target: ImportMode,
    on_progress: Channel<Progress>,
) -> Result<Progress> {
    if request_id.is_empty()
        || request_id.len() > 128
        || selection.is_empty()
        || matches!(&target, ImportMode::Analysis(opts) if opts.model_id.as_ref().is_some_and(|s|s.trim().is_empty() || s.len()>512) || (!opts.review && opts.approval.is_some()))
    {
        return Err(AcpError::bad_request("请选择补录剧集和模型"));
    }
    selection.sort_by_key(|s| (s.season, s.episode));
    if selection
        .windows(2)
        .any(|w| (w[0].season, w[0].episode) == (w[1].season, w[1].episode))
    {
        return Err(stale());
    }
    let lease = app.state::<AppState>().story_import.begin(request_id)?;
    tauri::async_runtime::spawn_blocking(move || {
        let mut db = open_story_db().map_err(|_| storage())?;
        let state = app.state::<AppState>();
        let scope = Scope::open(&state, &media_path, &db)?;
        let mut selected = vec![];
        for s in selection {
            lease.check()?;
            let ep = (s.season, s.episode);
            let track = tracks(&app, &scope, ep, &db)?
                .into_iter()
                .find(|t| t.token == s.token)
                .ok_or_else(stale)?;
            selected.push((ep, track, s));
        }
        let mut progress = Progress {
            spend: None,
            season: 0,
            episode: 0,
            block: 0,
            blocks: 0,
            lines: 0,
            saved: 0,
            skipped: 0,
            memories: 0,
            protected: 0,
            attempt: 0,
            accepted: 0,
            verified: 0,
            reused: 0,
            issue: None,
            review: None,
        };
        for (position, (ep, track, selection)) in selected.into_iter().enumerate() {
            let file = scope.file(ep)?;
            let verify = |db: &Database| -> Result<()> {
                lease.check()?;
                let live = Scope::open(&state, &media_path, db)?;
                if live.file(ep)? != file
                    || live.key(ep, &track.version) != track.token
                    || version(file, &track.id).as_deref() != Some(&track.version)
                {
                    return Err(stale());
                }
                Ok(())
            };
            verify(&db)?;
            progress.season = ep.0;
            progress.episode = ep.1;
            progress.block = 0;
            progress.blocks = 0;
            progress.lines = 0;
            progress.accepted = 0;
            progress.verified = 0;
            progress.reused = 0;
            let send = |p: &Progress| {
                on_progress
                    .send(p.clone())
                    .map_err(|_| AcpError::cancelled())
            };
            send(&progress)?;
            if track.done || (track.stored && matches!(target, ImportMode::Local)) {
                progress.skipped += 1;
                send(&progress)?;
                continue;
            }
            let cues = read_cues(file, &track.id)?;
            let hash = cues_hash(&cues)?;
            if track.stored {
                // A local-only version must still be the exact text authorized
                // for analysis even when size and mtime have been preserved.
                let saved = db
                    .repository()
                    .saved_subtitle_hash(&scope.series.id, ep.0, ep.1, &track.version)
                    .map_err(|_| storage())?;
                if saved.as_ref() != Some(&hash) {
                    return Err(stale());
                }
            }
            progress.lines = cues.len();
            let mut claims = Vec::new();
            let model = if let ImportMode::Analysis(options) = &target {
                let job = job::Job {
                    lease: &lease,
                    db: &db,
                    check: &verify,
                    send: &send,
                    asset: AnalysisTrack {
                        series: &scope.series.id,
                        season: ep.0,
                        episode: ep.1,
                        version: &track.version,
                        hash: &hash,
                    },
                    track: &track,
                };
                claims = job.run(
                    options,
                    &selection,
                    &cues,
                    &mut progress,
                    options.approval.as_ref().filter(|_| position == 0),
                )?;
                if progress.review.is_some() {
                    verify(&db)?;
                    return Ok(progress);
                }
                Some(options.model_id.as_deref().unwrap_or("agent-default"))
            } else {
                None
            };
            verify(&db)?;
            lease.check()?;
            let saved = if track.relations_only {
                db.record_analysis(
                    &AnalysisTrack {
                        series: &scope.series.id,
                        season: ep.0,
                        episode: ep.1,
                        version: &track.version,
                        hash: &hash,
                    },
                    &[0],
                    &claims,
                )
            } else {
                db.import_subtitle_memory(SubtitleImport {
                    series: &scope.series.id,
                    season: ep.0,
                    episode: ep.1,
                    version: &track.version,
                    choice: &track.id,
                    hash: &hash,
                    cues: &cues,
                    model,
                    claims: &claims,
                })
            }
            .map_err(|_| storage())?;
            if let Some(result) = saved {
                progress.saved += 1;
                progress.memories += result.claims_upserted;
                progress.protected += result.claims_protected;
            } else {
                progress.skipped += 1;
            }
            send(&progress)?;
        }
        Ok(progress)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

pub(super) fn cues_hash(cues: &[SubtitleCueInput]) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(cues).map_err(|_| storage())?)
    ))
}

pub(super) fn read_cues(file: &FileRevision, id: &str) -> Result<Vec<SubtitleCueInput>> {
    let error = || AcpError::bad_request("无法完整读取这条字幕，请换轨后重试");
    let transcript = if id.starts_with("cache:") {
        provider::load_cached_choice(file.canonical.to_str().ok_or_else(error)?, id)
    } else {
        SubtitleService::load_choice(&file.canonical, id)
    }
    .map_err(|_| error())?;
    if transcript.choice_id != id || transcript.cues.is_empty() {
        return Err(error());
    }
    let mut cues = vec![];
    for c in transcript.cues {
        if c.start_ms >= c.end_ms || c.text.trim().is_empty() {
            return Err(error());
        }
        cues.push(SubtitleCueInput {
            cue_index: c.index,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            text: c.text,
        });
    }
    cues.sort_by_key(|c| (c.start_ms, c.end_ms));
    Ok(cues)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn backfill_seventh_episode_excludes_itself_and_future() {
        assert_eq!(
            (0..=9)
                .filter(|&i| earlier((1, i), (1, 7)))
                .collect::<Vec<_>>(),
            [1, 2, 3, 4, 5, 6]
        );
        assert!(!earlier((2, 1), (1, 7)));
        assert!(earlier((1, 12), (2, 2)));
    }
}
