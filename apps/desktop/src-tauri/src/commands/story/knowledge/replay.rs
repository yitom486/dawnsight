//! The archive is the preview. Only immutable mark IDs are returned on click.
//! Rebuild visibility and original subtitle proofs before starting any clip.
use super::*;
use crate::{
    media::MediaInspector,
    player::service::replay::{EpisodeAnchor, EpisodeClip, Subtitle},
};
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    media_path: String,
    series_stable_id: String,
    claim_id: i64,
    revision: u64,
    position_ms: u64,
    scope_mode: String,
    marks: Vec<i64>,
}

fn invalid() -> LibraryError {
    LibraryError::invalid_input("回看来源或观看范围已变化，请刷新剧情档案")
}

pub(crate) fn track(choice: &str) -> Option<Subtitle> {
    if let Some(index) = choice.strip_prefix("embedded:") {
        return Some(Subtitle::Embedded(index.parse::<u32>().ok()?.into()));
    }
    let path = Path::new(choice.strip_prefix("sidecar:")?);
    Some(Subtitle::Sidecar(FileRevision::read(path).ok()?))
}

fn select(
    archive: &StoryArchiveDto,
    claim_id: i64,
    ids: &[i64],
) -> Result<Vec<EpisodeClip>, LibraryError> {
    if !matches!(archive.scope_mode.as_str(), "strict" | "rewatch") || !(1..=6).contains(&ids.len())
    {
        return Err(invalid());
    }
    let mut marks = archive
        .claims
        .iter()
        .find(|c| c.id == claim_id)
        .ok_or_else(invalid)?
        .known_by
        .iter();
    let mut seen = HashSet::new();
    let mut clips = Vec::new();
    for id in ids {
        // The one-way cursor also rejects duplicate IDs and reordered selections.
        let mark = marks.find(|m| m.id == *id).ok_or_else(invalid)?;
        if !seen.insert((mark.season, mark.episode, mark.start_ms, mark.known_by_ms)) {
            return Err(invalid());
        }
        clips.push(EpisodeClip {
            file: mark.file.clone(),
            season: mark.season,
            episode: mark.episode,
            start_ms: mark.start_ms,
            end_ms: mark.known_by_ms,
            subtitle: mark.subtitle.clone(),
        });
    }
    Ok(clips)
}

#[tauri::command]
pub(crate) async fn story_knowledge_replay(
    app: AppHandle,
    input: Request,
) -> Result<(), LibraryError> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        if !matches!(input.scope_mode.as_str(), "strict" | "rewatch")
            || !(1..=6).contains(&input.marks.len())
        {
            return Err(invalid());
        }
        let (epoch, file, actual) = watched::active(&state, &input.media_path)?;
        let ticket = state
            .with_player(|p| p.replay_ticket(epoch).map(|t| t.0))
            .map_err(|_| invalid())?;
        if input.position_ms > actual
            || FileRevision::read(Path::new(&input.media_path))
                .as_ref()
                .ok()
                != Some(&file)
        {
            return Err(invalid());
        }
        let resolved = resolve_media_series(&state.library, &input.media_path)?;
        if resolved.series_stable_id != input.series_stable_id {
            return Err(invalid());
        }
        let db = open_story_db()?;
        let archive =
            watched::archive(&db, &resolved, &file, input.position_ms, &input.scope_mode)?;
        let clips = select(&archive, input.claim_id, &input.marks)?;
        let resources = app.path().resource_dir().ok();
        for clip in &clips {
            let duration = MediaInspector::inspect_with(&clip.file.canonical, resources.as_ref())
                .map_err(|_| invalid())?
                .duration_ms
                .ok_or_else(invalid)?;
            if clip.start_ms >= clip.end_ms || clip.end_ms > duration {
                return Err(invalid());
            }
        }
        state
            .with_player(|p| {
                let snapshot = p.snapshot();
                if snapshot.revision != input.revision
                    || snapshot.current_time_ms < input.position_ms
                {
                    return Ok(false);
                }
                let event = p.start_episode_replay(
                    ticket,
                    EpisodeAnchor::Archive(input.position_ms),
                    clips,
                )?;
                state.emit(event);
                Ok(true)
            })
            .map_err(|_| invalid())?
            .then_some(())
            .ok_or_else(invalid)
    })
    .await
    .map_err(|_| LibraryError::internal(Some("knowledge replay worker")))?
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selection_requires_a_current_watched_claim_and_unique_ordered_marks() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("secret.mp4");
        std::fs::write(&path, b"fixture").unwrap();
        let file = FileRevision::read(&path).unwrap();
        let mark = |id, episode| KnownBy {
            id,
            entity_id: id,
            name: "甲".into(),
            season: 1,
            episode,
            start_ms: 50,
            known_by_ms: 90,
            quote: "原句".into(),
            file: file.clone(),
            subtitle: Subtitle::Embedded(2),
        };
        let mut archive = super::super::super::build_archive_dto(
            &ResolvedMediaSeries {
                series_stable_id: "tmdb:tv:1".into(),
                series_title: "test".into(),
                is_series: true,
                current_season: 1,
                current_episode: 2,
                episodes: vec![(1, 1), (1, 2)],
                metadata: None,
                index: None,
            },
            180,
            StorySpoilerScope::FullSeries,
            "rewatch",
            dawnsight_library::StoryArchiveSnapshot {
                entities: vec![],
                claims: vec![dawnsight_library::StoryClaimRecord {
                    id: 12,
                    kind: "fact".into(),
                    epistemic: "observed".into(),
                    status: "active".into(),
                    title: "test".into(),
                    summary: "test".into(),
                    subject_name: None,
                    object_name: None,
                    predicate: None,
                    revealed_season: 1,
                    revealed_episode: 1,
                    revealed_ms: 30,
                    occurred_season: None,
                    occurred_episode: None,
                    occurred_ms: None,
                    confidence: 1.,
                    source_agent: "chat".into(),
                    evidence: vec![],
                }],
                indexed_subtitle_episodes: 0,
                analyzed_chapter_episodes: 0,
            },
        );
        archive.claims[0].known_by = vec![mark(7, 1), mark(8, 1), mark(9, 2)];
        assert!(!serde_json::to_string(&archive)
            .unwrap()
            .contains("secret.mp4"));
        assert_eq!(select(&archive, 12, &[7, 9]).unwrap().len(), 2);
        assert_eq!(select(&archive, 12, &[9]).unwrap()[0].episode, 2);
        for ids in [&[][..], &[7, 7], &[7, 8], &[9, 7], &[7, 10]] {
            assert!(select(&archive, 12, ids).is_err());
        }
        assert!(select(&archive, 13, &[7]).is_err());
        archive.scope_mode = "full_series".into();
        assert!(select(&archive, 12, &[7]).is_err());
    }
}
