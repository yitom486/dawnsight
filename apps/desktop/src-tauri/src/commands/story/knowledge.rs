//! A user may attest that a character knew a particular fact by the end
//! of a specific line. No attribution is inferred from the speaker or plot.
pub(crate) mod replay;
use super::{
    map_db_error, open_story_db, resolve_media_series, watched, AppState, Database, LibraryError,
    ResolvedMediaSeries, StoryArchiveDto, StorySpoilerScope,
};
use crate::{state::watch::media_key, Cue, SubtitleService};
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::{NewCharacterKnowledge, WatchCoverage};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, path::Path};
use tauri::{AppHandle, Manager};

type Files = HashMap<(u32, u32), FileRevision>;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KnownBy {
    id: i64,
    entity_id: i64,
    name: String,
    season: u32,
    episode: u32,
    start_ms: u64,
    known_by_ms: u64,
    quote: String,
    #[serde(skip)]
    file: FileRevision,
    #[serde(skip)]
    subtitle: crate::player::service::replay::Subtitle,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Line {
    start_ms: u64,
    end_ms: u64,
    quote: String,
}

fn load_track(file: &FileRevision, choice: &str) -> Result<Vec<Cue>, LibraryError> {
    // The picker uses the opened path, while discovery below uses the canonical
    // video path (including the Windows verbatim prefix). Keep the exact filename.
    let normalized;
    let choice = if let Some(raw) = choice.strip_prefix("sidecar:") {
        let path = Path::new(raw);
        let parent = path
            .parent()
            .ok_or_else(changed)?
            .canonicalize()
            .map_err(|_| changed())?;
        if file.canonical.parent() != Some(parent.as_path()) {
            return Err(changed());
        }
        let sidecar = parent.join(path.file_name().ok_or_else(changed)?);
        normalized = format!("sidecar:{}", sidecar.display());
        normalized.as_str()
    } else if choice.starts_with("embedded:") {
        choice
    } else {
        return Err(LibraryError::invalid_input(
            "请选择本集内嵌或同名外挂文本字幕",
        ));
    };
    // load_choice only accepts a track discovered beside/in this file.
    let track = SubtitleService::load_choice(&file.canonical, choice)
        .map_err(|_| LibraryError::invalid_input("无法核对本集台词，请检查字幕"))?;
    if track.choice_id != choice || FileRevision::read(&file.canonical).as_ref().ok() != Some(file)
    {
        return Err(changed());
    }
    Ok(track.cues)
}

fn changed() -> LibraryError {
    LibraryError::invalid_input("视频或台词已变化，请重新选择")
}

pub(super) enum Sources<'a> {
    Verified(&'a Files),
    Current(&'a Path),
}

/// Only project after filtering the parent fact and actor. No private track
/// identifier, stale counter or hidden character name crosses the IPC boundary.
pub(super) fn attach(
    db: &Database,
    resolved: &ResolvedMediaSeries,
    dto: &mut StoryArchiveDto,
    scope: StorySpoilerScope,
    sources: Sources<'_>,
) -> Result<(), LibraryError> {
    let records = db
        .character_knowledge(&resolved.series_stable_id, scope)
        .map_err(|e| map_db_error("read knowledge", e))?;
    if records.is_empty() {
        return Ok(());
    }
    let owned;
    let files = match sources {
        Sources::Verified(files) => files,
        Sources::Current(path) => {
            let Ok(file) = FileRevision::read(path) else {
                return Ok(());
            };
            owned = watched::verified_files(db, resolved, &file)?;
            &owned
        }
    };
    let actors: HashMap<_, _> = dto
        .entities
        .iter()
        .filter(|e| {
            e.kind == "character"
                && match (e.first_seen_season, e.first_seen_episode, e.first_seen_ms) {
                    (Some(s), Some(ep), Some(at)) => scope.allows_moment(s, ep, at),
                    _ => true,
                }
        })
        .map(|e| (e.id, &e.display_name))
        .collect();
    let mut claims: HashMap<_, _> = dto.claims.iter_mut().map(|c| (c.id, c)).collect();
    let mut tracks = HashMap::new();
    for row in records {
        let Some(claim) = claims.get_mut(&row.claim_id) else {
            continue;
        };
        let Some(&name) = actors.get(&row.entity_id) else {
            continue;
        };
        let Some(file) = files.get(&(row.season, row.episode)) else {
            continue;
        };
        if row.media_key != media_key(file) {
            continue;
        }
        let track = tracks
            .entry((row.media_key, row.choice_id.clone()))
            .or_insert_with(|| {
                let subtitle = replay::track(&row.choice_id)?;
                let cues = load_track(file, &row.choice_id).ok()?;
                (replay::track(&row.choice_id).as_ref() == Some(&subtitle))
                    .then_some((cues, subtitle))
            });
        let Some((cues, subtitle)) = track else {
            continue;
        };
        let start = cues.partition_point(|c| c.start_ms < row.start_ms);
        if !cues[start..]
            .iter()
            .take_while(|c| c.start_ms == row.start_ms)
            .any(|c| c.end_ms == row.end_ms && c.text == row.quote)
        {
            continue;
        }
        claim.known_by.push(KnownBy {
            id: row.id,
            entity_id: row.entity_id,
            name: name.clone(),
            season: row.season,
            episode: row.episode,
            start_ms: row.start_ms,
            known_by_ms: row.end_ms,
            quote: row.quote,
            file: file.clone(),
            subtitle: subtitle.clone(),
        });
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Source {
    media_path: String,
    series_stable_id: String,
    choice_id: String,
    revision: u64,
    position_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Mark {
    source: Source,
    claim_id: i64,
    title: String,
    summary: String,
    predicate: Option<String>,
    entity_id: i64,
    name: String,
    line: Line,
}

fn recent(cues: Vec<Cue>, coverage: &WatchCoverage, position: u64) -> Vec<Line> {
    cues.into_iter()
        .rev()
        .filter(|c| {
            c.end_ms <= position
                && coverage.covers(c.start_ms, c.end_ms)
                && !c.text.trim().is_empty()
                && c.text.chars().count() <= 500
        })
        .take(24)
        .map(|c| Line {
            start_ms: c.start_ms,
            end_ms: c.end_ms,
            quote: c.text,
        })
        .collect()
}

struct Selection {
    db: Database,
    key: String,
    season: u32,
    episode: u32,
    lines: Vec<Line>,
}

fn select(state: &AppState, source: &Source) -> Result<Selection, LibraryError> {
    let active = || {
        state
            .with_player(|p| {
                let s = p.snapshot();
                Ok(p.local_media().and_then(|(epoch, media)| {
                    (s.revision == source.revision
                        && s.replay.is_none()
                        && media.playback_target() == source.media_path)
                        .then_some((
                            epoch,
                            p.watch_revision()?,
                            s.current_time_ms.min(s.duration_ms),
                        ))
                }))
            })
            .map_err(|_| changed())?
            .ok_or_else(changed)
    };
    let (epoch, file, actual) = active()?;
    let resolved = resolve_media_series(&state.library, &source.media_path)?;
    let current = (resolved.current_season, resolved.current_episode);
    state.flush_watched()?;
    let db = open_story_db()?;
    if resolved.series_stable_id != source.series_stable_id
        || watched::verified_files(&db, &resolved, &file)?.get(&current) != Some(&file)
    {
        return Err(LibraryError::invalid_input("当前文件的剧集身份无法核实"));
    }
    let key = media_key(&file);
    let coverage = db
        .watched(&key)
        .map_err(|e| map_db_error("read knowledge coverage", e))?;
    let limit = actual.min(source.position_ms);
    let lines = recent(load_track(&file, &source.choice_id)?, &coverage, limit);
    let (now, revision, position) = active()?;
    if now != epoch
        || revision != file
        || position < limit
        || FileRevision::read(Path::new(&source.media_path))
            .as_ref()
            .ok()
            != Some(&file)
    {
        return Err(changed());
    }
    Ok(Selection {
        db,
        key,
        season: current.0,
        episode: current.1,
        lines,
    })
}

#[tauri::command]
pub(crate) async fn story_knowledge_cues(
    app: AppHandle,
    source: Source,
) -> Result<Vec<Line>, LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        Ok(select(&app.state::<AppState>(), &source)?.lines)
    })
    .await
    .map_err(|_| LibraryError::internal(Some("knowledge cues worker")))?
}

#[tauri::command]
pub(crate) async fn story_knowledge_record(
    app: AppHandle,
    input: Mark,
) -> Result<(), LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let selection = select(&app.state::<AppState>(), &input.source)?;
        if !selection.lines.contains(&input.line) {
            return Err(changed());
        }
        let k = NewCharacterKnowledge {
            claim_id: input.claim_id,
            entity_id: input.entity_id,
            title: &input.title,
            summary: &input.summary,
            predicate: input.predicate.as_deref(),
            name: &input.name,
            season: selection.season,
            episode: selection.episode,
            start_ms: input.line.start_ms,
            end_ms: input.line.end_ms,
            quote: &input.line.quote,
            choice_id: &input.source.choice_id,
            media_key: &selection.key,
        };
        selection
            .db
            .add_character_knowledge(&input.source.series_stable_id, k)
            .map_err(|e| map_db_error("record knowledge", e))
    })
    .await
    .map_err(|_| LibraryError::internal(Some("knowledge write worker")))?
}

#[tauri::command]
pub(crate) async fn story_knowledge_remove(
    app: AppHandle,
    media_path: String,
    series_stable_id: String,
    id: i64,
) -> Result<(), LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        watched::active(&state, &media_path)?;
        let resolved = resolve_media_series(&state.library, &media_path)?;
        if resolved.series_stable_id != series_stable_id
            || !open_story_db()?
                .remove_character_knowledge(&series_stable_id, id)
                .map_err(|e| map_db_error("remove knowledge", e))?
        {
            return Err(LibraryError::invalid_input("标记已变化，请刷新剧情档案"));
        }
        Ok(())
    })
    .await
    .map_err(|_| LibraryError::internal(Some("knowledge remove worker")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::{StoryClaimInput, StoryEntityInput, StoryEvidenceInput};

    #[test]
    fn projection_requires_visible_parents_and_live_file_and_quote() {
        let dir = tempfile::tempdir().unwrap();
        let movie = dir.path().join("film.mkv");
        let sub = dir.path().join("film.srt");
        let choice = format!("sidecar:{}", sub.display());
        std::fs::write(&movie, b"first").unwrap();
        let lines="1\n00:00:01,000 --> 00:00:02,000\n我知道了\n\n2\n00:00:03,000 --> 00:00:04,000\n跳过的台词\n";
        std::fs::write(&sub, lines).unwrap();
        let file = FileRevision::read(&movie).unwrap();
        let alias = dir.path().join(".").join("film.srt");
        assert_eq!(
            load_track(&file, &format!("sidecar:{}", alias.display()))
                .unwrap()
                .len(),
            2
        );
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        let foreign = other.join("film.srt");
        std::fs::write(&foreign, lines).unwrap();
        assert!(load_track(&file, &format!("sidecar:{}", foreign.display())).is_err());
        let key = media_key(&file);
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([(&*key, false, 0, 2000), (&*key, true, 2000, 4000)])
            .unwrap();
        let candidates = recent(
            load_track(&file, &choice).unwrap(),
            &db.watched(&key).unwrap(),
            4000,
        );
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].quote, "我知道了");
        let series = "local:file:test";
        let resolved = ResolvedMediaSeries {
            series_stable_id: series.into(),
            series_title: "test".into(),
            index: None,
            is_series: false,
            current_season: 1,
            current_episode: 1,
            episodes: vec![(1, 1)],
            metadata: None,
        };
        db.record_story_memory(
            series,
            &[StoryEntityInput {
                name: "甲".into(),
                kind: "character".into(),
                summary: None,
                aliases: vec![],
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(100),
                source: "chat".into(),
            }],
            &[StoryClaimInput {
                kind: "event".into(),
                epistemic: "observed".into(),
                status: "active".into(),
                subject_name: None,
                object_name: None,
                predicate: None,
                title: "线索".into(),
                summary: "找到线索".into(),
                revealed_season: 1,
                revealed_episode: 1,
                revealed_ms: 800,
                occurred_season: None,
                occurred_episode: None,
                occurred_ms: None,
                confidence: 1.,
                source_agent: "chat".into(),
                evidence: vec![StoryEvidenceInput {
                    season: 1,
                    episode: 1,
                    start_ms: 600,
                    end_ms: Some(800),
                    quote: None,
                    media_type: "video".into(),
                }],
            }],
        )
        .unwrap();
        let initial = watched::archive(&db, &resolved, &file, 2000, "strict").unwrap();
        let claim_id = initial.claims[0].id;
        let entity_id = initial.entities[0].id;
        db.add_character_knowledge(
            series,
            NewCharacterKnowledge {
                claim_id,
                entity_id,
                title: "线索",
                summary: "找到线索",
                predicate: None,
                name: "甲",
                season: 1,
                episode: 1,
                start_ms: 1000,
                end_ms: 2000,
                media_key: &key,
                choice_id: &choice,
                quote: "我知道了",
            },
        )
        .unwrap();
        let count = |anchor, mode| {
            watched::archive(&db, &resolved, &file, anchor, mode)
                .unwrap()
                .claims[0]
                .known_by
                .len()
        };
        assert_eq!(count(1999, "strict"), 0);
        assert_eq!(count(2000, "strict"), 1);
        assert_eq!(count(900, "rewatch"), 1);
        // The same mark may rank only the exact selected track. A title
        // can match, but neither the summary nor a partial actor name can.
        use crate::mcp::replay::{HintRef, WatchMode};
        let recall = |media: &str, track: &str, at, question: &str| {
            watched::StoryRecall::load(
                &db,
                series,
                (1, 1),
                HashMap::from([((1, 1), (media.to_owned(), track.to_owned()))]),
                (WatchMode::Strict, at),
                question,
            )
            .unwrap()
        };
        assert!(recall(&key, &choice, 1999, "线索").is_none());
        assert!(recall("other", &choice, 2000, "线索").is_none());
        assert!(recall(&key, "embedded:1", 2000, "线索").is_none());
        assert!(recall(&key, &choice, 2000, "甲找到什么").is_none());
        let proof = recall(&key, &choice, 2000, "线索是什么").unwrap();
        let hints = |ep| watched::StoryRecall::hints(Some(&proof), Some(ep));
        assert!(hints((1, 2)).cues.is_empty());
        let HintRef::Witness(id) = hints((1, 1)).cues[&(1000, 2000, "我知道了")] else {
            panic!("expected witness hint");
        };
        proof.verify(&db).unwrap();
        let mut hidden = initial;
        hidden.entities.clear();
        attach(
            &db,
            &resolved,
            &mut hidden,
            StorySpoilerScope::FullSeries,
            Sources::Current(&movie),
        )
        .unwrap();
        assert!(hidden.claims[0].known_by.is_empty());
        std::fs::write(&sub, lines.replace("我知道了", "别的台词")).unwrap();
        assert_eq!(count(2000, "strict"), 0);
        std::fs::write(&sub, lines).unwrap();
        assert_eq!(count(2000, "strict"), 1);
        std::fs::write(&movie, b"second version").unwrap();
        assert_eq!(count(2000, "strict"), 0);
        assert!(db.remove_character_knowledge(series, id).unwrap());
        assert!(proof.verify(&db).is_err());
    }
}
