//! User-authorized current-file tasks. No implicit access to chat, notes,
//! previous episodes or watch history. The player owns file identity.
mod cache;
mod discussion;
mod history;
pub(crate) use discussion::*;
pub(crate) use history::*;
mod export;
mod reference;
mod selection;
pub(crate) use reference::*;
mod report;
mod visual;
use super::{
    backfill::{cues_hash, read_cues, version},
    open_story_db, resolve_media_series, watched,
};
use crate::{
    acp::{AcpError, AgentProfilesHint},
    state::{watch::media_key, AppState},
    ytdl::provider::{self, SubtitleCandidate, SubtitleProvider, SubtitleQuery},
    SubtitleService,
};
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::{Database, SubtitleImport};
pub(crate) use export::*;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tauri::{ipc::Channel, AppHandle, Manager, State};

type Result<T> = std::result::Result<T, AcpError>;
fn stale() -> AcpError {
    AcpError::bad_request("视频或字幕已变化，请重新选择")
}
fn storage() -> AcpError {
    AcpError::bad_request("无法保存字幕，请检查本地媒体库后重试")
}

#[derive(PartialEq)]
struct Current {
    epoch: u64,
    file: Arc<FileRevision>,
}
impl Current {
    fn open(state: &AppState, path: &str) -> Result<Self> {
        let (epoch, file, _) = watched::active(state, path).map_err(|_| stale())?;
        if FileRevision::read(&file.canonical).ok().as_ref() != Some(&*file) {
            return Err(stale());
        }
        Ok(Self { epoch, file })
    }
    fn check(&self, state: &AppState, path: &str) -> Result<()> {
        if &Self::open(state, path)? != self {
            return Err(stale());
        }
        Ok(())
    }
    fn binding(&self, state: &AppState, path: &str, db: &Database) -> Result<Binding> {
        let resolved = resolve_media_series(&state.library, path).map_err(|_| stale())?;
        let ep = (resolved.current_season, resolved.current_episode);
        let series = resolved.series_stable_id.clone();
        if series.starts_with("tmdb:") {
            if watched::verified_files(db, &resolved, &self.file)
                .map_err(|_| stale())?
                .get(&ep)
                != Some(&*self.file)
            {
                return Err(AcpError::bad_request(
                    "请核对当前视频在媒体库中的匹配和集数",
                ));
            }
            return Ok(Binding { series, ep });
        }
        // Never conflate unverified files in the same library group.
        Ok(Binding {
            series: format!("local:file:{}", media_key(&self.file)),
            ep: (1, 1),
        })
    }
}

#[derive(PartialEq)]
struct Binding {
    series: String,
    ep: (u32, u32),
}
impl Binding {
    fn query(&self) -> Option<SubtitleQuery> {
        let tv = self.series.starts_with("tmdb:tv:");
        if !tv && !self.series.starts_with("tmdb:movie:") {
            return None;
        }
        let id = self.series.rsplit(':').next()?.parse::<u64>().ok()?;
        if id == 0 || (tv && (self.ep.0 == 0 || self.ep.1 == 0)) {
            return None;
        }
        Some(SubtitleQuery {
            tmdb_id: Some(id),
            title: None,
            season: tv.then_some(self.ep.0),
            episode: tv.then_some(self.ep.1),
        })
    }
}

fn unique<'a>(
    items: &'a [SubtitleCandidate],
    lang: &str,
    query: &SubtitleQuery,
) -> Option<&'a SubtitleCandidate> {
    let mut matches = items
        .iter()
        .filter(|c| provider::normalize_lang(&c.language) == provider::normalize_lang(lang));
    let item = matches.next()?;
    (matches.next().is_none()
        && !item.cached
        && item.provider == "subdl"
        && item.season == query.season
        && item.episode == query.episode
        && query.tmdb_id.is_some())
    .then_some(item)
}

fn validate_download(bytes: &[u8], duration: u64) -> Result<()> {
    let bad = || AcpError::bad_request("字幕格式或时间与当前视频不符，请手动核对");
    let text = std::str::from_utf8(bytes).map_err(|_| bad())?;
    let cues = dawnsight_subtitle::parse::parse_subtitle_text(text).map_err(|_| bad())?;
    if duration == 0
        || cues.is_empty()
        || cues.iter().any(|c| {
            c.text.trim().is_empty()
                || c.start_ms >= c.end_ms
                || c.end_ms > duration.saturating_add(1500)
        })
    {
        return Err(bad());
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "mode", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Source {
    Selected {
        choice: String,
    },
    Online {
        language: String,
        fallback: SubtitleQuery,
    },
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum ImportResult {
    Candidates {
        items: Vec<SubtitleCandidate>,
    },
    Saved {
        choice: String,
        lines: usize,
        added: bool,
    },
}

#[tauri::command]
pub(crate) async fn research_import(
    app: AppHandle,
    media_path: String,
    source: Source,
) -> Result<ImportResult> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let scope = Current::open(&state, &media_path)?;
        let mut db = open_story_db().map_err(|_| storage())?;
        let binding = scope.binding(&state, &media_path, &db)?;
        let file = &scope.file;
        let check = || -> Result<()> {
            scope.check(&state, &media_path)?;
            if scope.binding(&state, &media_path, &db)? != binding {
                return Err(stale());
            }
            Ok(())
        };
        let id = match source {
            Source::Selected { choice } => choice,
            Source::Online { language, fallback } => {
                let path = file.canonical.to_str().ok_or_else(stale)?;
                let available = || -> Result<()> {
                    let choices = SubtitleService::list_choices_with(
                        &file.canonical,
                        app.path().resource_dir().ok().as_ref(),
                    )
                    .map_err(|_| stale())?;
                    if choices.iter().any(|x| x.supported)
                        || !provider::list_cached_choices(path).is_empty()
                    {
                        return Err(AcpError::bad_request(
                            "已找到本地文本字幕，请选择现有轨道或手动搜索",
                        ));
                    }
                    Ok(())
                };
                available()?;
                let verified = binding.query();
                let query = verified.clone().unwrap_or(SubtitleQuery {
                    tmdb_id: None,
                    ..fallback
                });
                let items = state
                    .provider()
                    .search(path, &query, std::slice::from_ref(&language))
                    .map_err(|e| AcpError::bad_request(e.message))?;
                check()?;
                let Some(item) = verified.as_ref().and_then(|q| unique(&items, &language, q))
                else {
                    return Ok(ImportResult::Candidates { items });
                };
                let bytes = provider::SubdlProvider
                    .download(&item.download_url)
                    .map_err(|_| AcpError::bad_request("下载字幕失败，请稍后重试"))?;
                let duration = state
                    .with_player(|p| Ok(p.snapshot().duration_ms))
                    .map_err(|_| stale())?;
                validate_download(&bytes, duration)?;
                available()?;
                check()?;
                provider::store_if_empty(path, item, &bytes)
                    .map_err(|_| storage())?
                    .choice_id
            }
        };
        persist(&mut db, file, &binding, id, |db| {
            scope.check(&state, &media_path)?;
            if scope.binding(&state, &media_path, db)? != binding {
                return Err(stale());
            }
            Ok(())
        })
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

fn persist(
    db: &mut Database,
    file: &FileRevision,
    binding: &Binding,
    id: String,
    check: impl FnOnce(&Database) -> Result<()>,
) -> Result<ImportResult> {
    let key = version(file, &id).ok_or_else(stale)?;
    let cues = read_cues(file, &id)?;
    let hash = cues_hash(&cues)?;
    check(db)?;
    if version(file, &id).as_ref() != Some(&key) {
        return Err(stale());
    }
    if db
        .repository()
        .saved_subtitle_hash(&binding.series, binding.ep.0, binding.ep.1, &key)
        .map_err(|_| storage())?
        .is_some_and(|saved| saved != hash)
    {
        return Err(stale());
    }
    let added = db
        .import_subtitle_memory(SubtitleImport {
            series: &binding.series,
            season: binding.ep.0,
            episode: binding.ep.1,
            version: &key,
            choice: &id,
            hash: &hash,
            cues: &cues,
            model: None,
            claims: &[],
        })
        .map_err(|_| storage())?
        .is_some();
    Ok(ImportResult::Saved {
        choice: id,
        lines: cues.len(),
        added,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Task {
    request_id: String,
    media_path: String,
    choice: String,
    profiles: AgentProfilesHint,
    model_id: Option<String>,
    expand: bool,
    focus: String,
    #[serde(default)]
    frames: u8,
    #[serde(default)]
    cache: bool,
    #[serde(default)]
    resume: bool,
    call_limit: Option<usize>,
    #[serde(default)]
    settings: crate::acp::AcpClientSettings,
}
#[tauri::command]
pub(crate) fn research_clear_parts(app: AppHandle, state: State<'_, AppState>) -> Result<usize> {
    let _lease = state.video_report.begin("clear-parts".into())?;
    cache::clear_parts(&app)
}
#[tauri::command]
pub(crate) fn research_cancel(state: State<'_, AppState>, request_id: String) {
    state.video_report.cancel(&request_id);
}
fn spend(remaining: &mut Option<usize>) -> Result<()> {
    if let Some(n) = remaining {
        *n = n.checked_sub(1).ok_or_else(|| {
            AcpError::bad_request(
                "已达本次调用上限，报告尚未完成。已开启进度保存时，可勾选复用后继续",
            )
        })?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn research_report(
    app: AppHandle,
    task: Task,
    on_progress: Channel<report::Progress>,
) -> Result<report::Report> {
    if task.focus.chars().count() > 500
        || task.request_id.is_empty()
        || task.request_id.len() > 128
        || task
            .model_id
            .as_ref()
            .is_some_and(|s| s.trim().is_empty() || s.len() > 512)
    {
        return Err(AcpError::bad_request("请检查模型和分析要求"));
    }
    if task.call_limit.is_some_and(|n| !(1..=500).contains(&n)) {
        return Err(AcpError::bad_request("请输入 1 至 500 的模型调用次数上限"));
    }
    if task.resume && task.model_id.is_none() {
        return Err(AcpError::bad_request("请先指定模型，再保存分析进度"));
    }
    if task.frames > 0 {
        visual::authorize(task.frames, &task.settings)?;
    } else if task.choice.is_empty() || task.cache {
        return Err(AcpError::bad_request("请选择字幕轨或授权本次画面分析"));
    }
    let lease = app
        .state::<AppState>()
        .video_report
        .begin(task.request_id.clone())?;
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let scope = Current::open(&state, &task.media_path)?;
        let track_key = || {
            if task.choice.is_empty() {
                Ok(String::new())
            } else {
                version(&scope.file, &task.choice).ok_or_else(stale)
            }
        };
        let key = track_key()?;
        let duration = || {
            state
                .with_player(|p| {
                    let snapshot = p.snapshot();
                    Ok(snapshot.replay.is_none().then_some(snapshot.duration_ms))
                })
                .map_err(|_| stale())?
                .ok_or_else(|| AcpError::bad_request("请先退出回看，再分析全片画面"))
        };
        let length = if task.frames > 0 { duration()? } else { 0 };
        let check = || {
            lease.check()?;
            if task.frames > 0 && duration()? != length {
                return Err(stale());
            }
            scope.check(&state, &task.media_path)?;
            if track_key()? != key {
                return Err(stale());
            }
            Ok(())
        };
        let cues = if task.choice.is_empty() {
            vec![]
        } else {
            read_cues(&scope.file, &task.choice)?
        };
        let mut reused = false;
        let hash = cues_hash(&cues)?;
        let media = media_key(&scope.file);
        let mut parts = task
            .resume
            .then(|| cache::Parts::open(&app, &task, &media, &key, &hash))
            .transpose()?;
        let mut remaining = task.call_limit;
        let mut visual_requests = 0;
        let mut images_sent = 0;
        let visual = if task.frames == 0 {
            vec![]
        } else {
            check()?;
            on_progress
                .send(report::Progress {
                    stage: "scan",
                    current: 1,
                    total: 1,
                })
                .map_err(|_| AcpError::cancelled())?;
            let mut cache = cache::Cache::open(&app, task.cache)?;
            let index = cache::digest(("timeline.v1", media_key(&scope.file), length))?;
            let features: Vec<dawnsight_media::frame_capture::timeline::Feature> =
                match cache.read(&index)? {
                    Some(data) => data,
                    None => {
                        let scanned = dawnsight_media::frame_capture::timeline::scan(
                            &scope.file.canonical,
                            length,
                            || lease.check().is_err(),
                        );
                        check()?;
                        let data = scanned.ok_or_else(|| {
                            AcpError::visual_unavailable("未能完成画面扫描，请检查视频或稍后重试")
                        })?;
                        cache.write(&index, &data)?;
                        data
                    }
                };
            let plan = selection::select(&features, length, task.frames, &cues)?;
            let analysis = if task.cache {
                cache::analysis_key(&task, &index, &key, &hash)?
            } else {
                None
            };
            let cached: Option<Vec<visual::Sample>> = analysis
                .as_deref()
                .map(|id| cache.read(id))
                .transpose()?
                .flatten();
            if let Some(samples) = cached {
                check()?;
                if !visual::matches_plan(&samples, &plan) {
                    return Err(AcpError::bad_request(
                        "画面缓存与当前视频不符，请关闭缓存重试",
                    ));
                }
                reused = true;
                samples
            } else {
                let samples = visual::analyze(
                    &plan,
                    &task.focus,
                    parts.as_mut(),
                    |at, end| {
                        check()?;
                        let bytes = dawnsight_media::frame_capture::stills::watched_frame(
                            &scope.file.canonical,
                            at,
                            end,
                            || lease.check().is_err(),
                        );
                        check()?;
                        bytes.ok_or_else(|| {
                            AcpError::visual_unavailable(
                                "无法取得全部画面样本，请检查视频或改用仅字幕分析",
                            )
                        })
                    },
                    |progress, prompt, images| {
                        check()?;
                        on_progress
                            .send(progress)
                            .map_err(|_| AcpError::cancelled())?;
                        spend(&mut remaining)?;
                        visual_requests += 1;
                        images_sent += images.len();
                        lease.analyze_report(
                            &task.profiles,
                            task.model_id.as_deref(),
                            prompt,
                            images,
                        )
                    },
                )?;
                check()?;
                if let Some(id) = analysis {
                    cache.write(&id, &samples)?
                }
                samples
            }
        };
        let mut output = report::generate(
            &cues,
            task.expand,
            &task.focus,
            visual,
            parts.as_mut(),
            |progress, prompt| {
                check()?;
                on_progress
                    .send(progress)
                    .map_err(|_| AcpError::cancelled())?;
                spend(&mut remaining)?;
                lease.analyze_subtitles(&task.profiles, task.model_id.as_deref(), prompt)
            },
        )?;
        check()?;
        if let Some(usage) = &mut output.usage {
            usage.resumed_images = output.visual.len().saturating_sub(images_sent);
            usage.images = images_sent;
            usage.requests += visual_requests;
            usage.spend = lease.spend();
        }
        output.reused = reused;
        output.image_limit = task.frames;
        output.keyframes_only = task.frames > 0 && length > 600_000;
        output.model_id = task.model_id;
        let document = history::Document {
            media,
            track: key,
            cues: hash,
            report: output,
        };
        app.state::<Workspace>().publish(document, None)
    })
    .await
    .map_err(|_| AcpError::internal(None))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn budget_stops_before_exceeding_limit() {
        let mut limit = Some(1);
        assert!(spend(&mut limit).is_ok());
        assert!(spend(&mut limit).is_err());
        assert_eq!(limit, Some(0));
        assert!(spend(&mut None).is_ok());
    }
    #[test]
    fn only_unique_matching_unoccupied_track_is_automatic() {
        let binding = Binding {
            series: "tmdb:tv:77".into(),
            ep: (2, 4),
        };
        let query = binding.query().unwrap();
        let mut items = vec![SubtitleCandidate {
            provider: "subdl".into(),
            language: "ZH-Hans".into(),
            release_name: "Test".into(),
            size_bytes: 42,
            format: "srt".into(),
            season: Some(2),
            episode: Some(4),
            download_url: "".into(),
            cached: false,
        }];
        assert!(unique(&items, "zh", &query).is_some());
        assert!(unique(&items, "en", &query).is_none());
        items.push(items[0].clone());
        assert!(unique(&items, "zh", &query).is_none());
        items.pop();
        items[0].cached = true;
        assert!(unique(&items, "zh", &query).is_none());
        items[0].cached = false;
        items[0].season = Some(3);
        assert!(unique(&items, "zh", &query).is_none());
        assert!(Binding {
            series: "local:file:77".into(),
            ep: (2, 4)
        }
        .query()
        .is_none());
        assert!(Binding {
            series: "tmdb:movie:77".into(),
            ep: (1, 1)
        }
        .query()
        .unwrap()
        .episode
        .is_none());
    }
    #[test]
    fn provider_to_sqlite_keeps_original_track_and_rejects_stale_import() {
        // Only the child has a writable, disposable application data root.
        const FLAG: &str = "DAWNSIGHT_RESEARCH_CHILD";
        let Some(dir) = std::env::var_os(FLAG) else {
            let home = tempfile::tempdir().unwrap();
            let result=std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact","commands::story::research::tests::provider_to_sqlite_keeps_original_track_and_rejects_stale_import"])
                .env(FLAG,home.path()).env("HOME",home.path()).env("APPDATA",home.path()).env("XDG_DATA_HOME",home.path()).output().unwrap();
            assert!(result.status.success(), "{result:?}");
            assert!(home.path().join("verified").is_file());
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let file = dir.join("演示.mp4");
        std::fs::write(&file, b"video").unwrap();
        let file = FileRevision::read(&file).unwrap();
        let path = file.canonical.to_str().unwrap();
        let binding = Binding {
            series: "tmdb:tv:99".into(),
            ep: (1, 2),
        };
        let query = binding.query().unwrap();
        let response = serde_json::json!({"results":[{"tmdb_id":99,"type":"tv"}],"subtitles":[{"unpack_files":[{
            "language":"ZH","season":1,"episode":2,"name":"sample.srt","url":"/subtitle/test/2"
        }]}]});
        let items = provider::parse_subdl_candidates(&response, &query);
        let item = unique(&items, "zh", &query).unwrap();
        let text = "1\n00:00:01,000 --> 00:00:02,000\n原文\n".as_bytes();
        validate_download(text, 3000).unwrap();
        let id = provider::store_if_empty(path, item, text)
            .unwrap()
            .choice_id;
        assert!(provider::store_if_empty(path, item, b"replacement").is_err());
        let mut db = Database::open_in_memory().unwrap();
        assert!(persist(&mut db, &file, &binding, id.clone(), |_| Err(stale())).is_err());
        let list = |db: &Database| {
            db.repository()
                .earlier_subtitles(&binding.series, (1, 3))
                .unwrap()
        };
        assert!(list(&db).is_empty());
        for expected in [true, false] {
            assert!(
                matches!(persist(&mut db,&file,&binding,id.clone(),|_|Ok(())).unwrap(),
                ImportResult::Saved{added,lines:1,..} if added==expected)
            );
        }
        let records = list(&db);
        assert_eq!(records.len(), 1);
        assert!(!records[0].analyzed);
        let saved = db
            .repository()
            .saved_cues(&binding.series, &records[0])
            .unwrap();
        assert_eq!(saved[0].text, "原文");
        std::fs::write(dir.join("verified"), b"ok").unwrap();
    }
    #[test]
    fn downloads_require_parseable_timed_text_before_cache_write() {
        let bytes = b"1\n00:00:01,000 --> 00:00:08,000\nHello\n";
        assert!(validate_download(bytes, 8000).is_ok());
        assert!(validate_download(bytes, 3000).is_err());
        assert!(validate_download(bytes, 0).is_err());
        assert!(validate_download(b"<!doctype html>", 8000).is_err());
        assert!(validate_download(b"", 8000).is_err());
    }
}
