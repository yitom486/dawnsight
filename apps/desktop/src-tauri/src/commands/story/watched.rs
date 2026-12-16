//! Local archive visibility. Never infer coverage from series order or progress.
mod recall;
pub(crate) use recall::StoryRecall;

use super::{map_db_error, ResolvedMediaSeries, StoryArchiveDto};
use crate::{
    library::LibraryError,
    state::{watch::media_key, AppState},
};
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::{
    Database, LibraryIndex, StoryArchiveSnapshot, StorySpoilerScope, WatchCoverage,
};
use std::{
    collections::{HashMap, HashSet},
    path::{Component, Path},
    sync::Arc,
    time::UNIX_EPOCH,
};

type Episode = (u32, u32);

pub(super) fn active(
    state: &AppState,
    path: &str,
) -> Result<(u64, Arc<FileRevision>, u64), LibraryError> {
    state
        .with_player(|p| {
            let snapshot = p.snapshot();
            Ok(p.local_media().and_then(|(epoch, source)| {
                if source.playback_target() != path {
                    return None;
                }
                let anchor = snapshot
                    .replay
                    .map_or(snapshot.current_time_ms, |r| r.return_ms);
                Some((epoch, p.watch_revision()?, anchor))
            }))
        })
        .map_err(|e| LibraryError::internal(e.details.as_deref()))?
        .ok_or_else(|| LibraryError::invalid_input("请在当前本地视频中查看已看范围"))
}

/// Cross-file evidence requires an explicit series match, unambiguous coordinates,
/// a current index revision and a canonical path inside the same library.
fn bindings(
    db: &Database,
    root: &Path,
    index: &LibraryIndex,
    series: &str,
    current: Episode,
    file: &FileRevision,
) -> Result<HashMap<Episode, FileRevision>, LibraryError> {
    let mut result = HashMap::new();
    let Ok(root) = root.canonicalize() else {
        return Ok(result);
    };
    let indexed_root = Path::new(&index.root);
    if indexed_root.canonicalize().ok().as_ref() != Some(&root)
        || !file.canonical.starts_with(&root)
    {
        return Ok(result);
    }
    let mut seen = HashSet::new();
    let mut ambiguous = HashSet::new();
    let mut paths = HashMap::new();
    let groups: HashSet<_> = index
        .groups
        .iter()
        .filter(|g| {
            matches!(
                g.resolution,
                dawnsight_library::GroupResolution::Matched {
                    tmdb_id,
                    media_type: dawnsight_library::MetadataMediaType::Tv
                } if tmdb_id > 0 && series == format!("tmdb:tv:{tmdb_id}")
            )
        })
        .map(|g| g.key.as_str())
        .collect();
    for entry in &index.files {
        if !groups.contains(entry.group_key.as_str()) {
            continue;
        }
        let (Some(s), Some(e)) = (entry.season, entry.episode) else {
            continue;
        };
        let ep = (s, e);
        if !seen.insert(ep) {
            ambiguous.insert(ep);
            continue;
        }
        let rel = Path::new(&entry.relative_path);
        if !rel
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            continue;
        }
        let path = root.join(rel);
        let Ok(rev) = FileRevision::read(&path) else {
            continue;
        };
        if !rev.canonical.starts_with(&root)
            || rev.len != entry.size_bytes
            || rev
                .modified
                .duration_since(UNIX_EPOCH)
                .ok()
                .map(|d| d.as_millis())
                != Some(entry.modified_at_ms)
        {
            continue;
        }
        // Identity lookup compares index keys lexically. Use the verified index
        // spelling here, keeping canonical paths for containment and revisions.
        let identity = db
            .episode_identity_for_media(index, &indexed_root.join(rel))
            .map_err(|err| map_db_error("watch episode identity", err))?;
        if !identity.is_some_and(|(id, key)| id == series && key == format!("s{s:02}e{e:02}")) {
            continue;
        }
        if let Some(prev) = paths.insert(rev.canonical.clone(), ep) {
            ambiguous.extend([prev, ep]);
        }
        result.insert(ep, rev);
    }
    result.retain(|ep, _| !ambiguous.contains(ep));
    if result.get(&current) != Some(file) {
        result.clear();
    }
    Ok(result)
}

struct Visibility {
    scope: StorySpoilerScope,
    episodes: HashMap<Episode, WatchCoverage>,
}

impl Visibility {
    fn archive(&self, db: &Database, series: &str) -> Result<StoryArchiveSnapshot, LibraryError> {
        // Load ALL evidence before filtering. A hidden second source must
        // disqualify the whole claim, even if the first source is visible.
        let mut snapshot = db
            .repository()
            .load_story_archive(series, StorySpoilerScope::FullSeries)
            .map_err(|e| map_db_error("load watched archive", e))?;
        self.filter(&mut snapshot);
        Ok(snapshot)
    }

    fn point(&self, s: u32, e: u32, at: u64) -> bool {
        self.scope.allows_moment(s, e, at)
            && self.episodes.get(&(s, e)).is_some_and(|v| v.contains(at))
    }

    fn filter(&self, snapshot: &mut StoryArchiveSnapshot) {
        // Entity summaries and aliases can contain later facts and have no
        // independent range binding in the archive DTO.
        snapshot.entities.retain_mut(|item| {
            item.aliases.clear();
            item.summary = None;
            matches!(
                (item.first_seen_season, item.first_seen_episode, item.first_seen_ms),
                (Some(s), Some(e), Some(at)) if self.point(s, e, at)
            )
        });
        let names: HashSet<_> = snapshot
            .entities
            .iter()
            .map(|e| e.display_name.as_str())
            .collect();
        snapshot.claims.retain_mut(|claim| {
            // A later reveal may legitimately describe an earlier scene the
            // viewer skipped. Its location is independently protected.
            if !matches!(
                (claim.occurred_season, claim.occurred_episode, claim.occurred_ms),
                (Some(s), Some(e), Some(at)) if self.point(s, e, at)
            ) {
                claim.occurred_season = None;
                claim.occurred_episode = None;
                claim.occurred_ms = None;
            }
            self.point(
                claim.revealed_season,
                claim.revealed_episode,
                claim.revealed_ms,
            ) && [claim.subject_name.as_deref(), claim.object_name.as_deref()]
                .into_iter()
                .flatten()
                .all(|n| names.contains(n))
                && !claim.evidence.is_empty()
                && claim.evidence.iter().all(|item| {
                    let Some(end) = item.end_ms else { return false };
                    self.scope.allows_moment(item.season, item.episode, end)
                        && self
                            .episodes
                            .get(&(item.season, item.episode))
                            .is_some_and(|v| v.covers(item.start_ms, end))
                })
        });
        // Whole-series counters describe unfiltered source material.
        snapshot.indexed_subtitle_episodes = 0;
        snapshot.analyzed_chapter_episodes = 0;
    }
}

pub(super) fn verified_files(
    db: &Database,
    resolved: &ResolvedMediaSeries,
    file: &FileRevision,
) -> Result<HashMap<Episode, FileRevision>, LibraryError> {
    let current = (resolved.current_season, resolved.current_episode);
    let result = match &resolved.index {
        Some((root, index)) if resolved.is_series => {
            bindings(db, root, index, &resolved.series_stable_id, current, file)?
        }
        _ if resolved.series_stable_id.starts_with("local:file:")
            || resolved.series_stable_id.starts_with("tmdb:movie:") =>
        {
            HashMap::from([(current, file.clone())])
        }
        _ => HashMap::new(),
    };
    Ok(result)
}

pub(super) fn archive(
    db: &Database,
    resolved: &ResolvedMediaSeries,
    file: &FileRevision,
    anchor: u64,
    mode: &str,
) -> Result<StoryArchiveDto, LibraryError> {
    let current = (resolved.current_season, resolved.current_episode);
    let scope = if mode == "rewatch" {
        StorySpoilerScope::FullSeries
    } else {
        StorySpoilerScope::UpToAnchor {
            season: current.0,
            episode: current.1,
            position_ms: anchor,
        }
    };
    let mut episodes = HashMap::new();
    let revisions = verified_files(db, resolved, file)?;
    let identified = revisions.contains_key(&current);
    for (&ep, rev) in &revisions {
        if !scope.includes_episode(ep.0, ep.1) {
            continue;
        }
        let coverage = db
            .watched(&media_key(rev))
            .map_err(|e| map_db_error("watch coverage", e))?;
        if !coverage.intervals().is_empty() {
            episodes.insert(ep, coverage);
        }
    }
    let current_ranges = episodes
        .get(&current)
        .map(|c| c.intervals())
        .unwrap_or_default();
    let watched_ms = current_ranges.iter().map(|&(a, b)| b - a).sum();
    let count = episodes.len();
    let snapshot = Visibility { scope, episodes }.archive(db, &resolved.series_stable_id)?;
    let mut dto = super::build_archive_dto(resolved, anchor, scope, mode, snapshot);
    super::knowledge::attach(
        db,
        resolved,
        &mut dto,
        scope,
        super::knowledge::Sources::Verified(&revisions),
    )?;
    dto.coverage.episodes_in_scope = count;
    dto.coverage.watched_ms = identified.then_some(watched_ms);
    Ok(dto)
}

pub(crate) struct VerifiedSeries {
    pub id: String,
    pub current: Episode,
    pub files: HashMap<Episode, FileRevision>,
}

pub(crate) fn verified_series(
    state: &AppState,
    db: &Database,
    path: &str,
    file: &FileRevision,
) -> Result<VerifiedSeries, LibraryError> {
    let resolved = super::resolve_media_series(&state.library, path)?;
    let current = (resolved.current_season, resolved.current_episode);
    let files = verified_files(db, &resolved, file)?;
    if !resolved.is_series
        || !resolved.series_stable_id.starts_with("tmdb:tv:")
        || files.get(&current) != Some(file)
    {
        return Err(LibraryError::invalid_input("请先在媒体库中匹配当前剧集"));
    }
    Ok(VerifiedSeries {
        id: resolved.series_stable_id,
        current,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::{StoryClaimRecord, StoryEntityRecord, StoryEvidenceRecord};

    fn claim(at: u64, end: u64) -> StoryClaimRecord {
        StoryClaimRecord {
            id: 1,
            kind: "event".into(),
            epistemic: "observed".into(),
            status: "active".into(),
            subject_name: None,
            object_name: None,
            predicate: None,
            title: "test".into(),
            summary: "test".into(),
            revealed_season: 1,
            revealed_episode: 2,
            revealed_ms: at,
            occurred_season: Some(1),
            occurred_episode: Some(1),
            occurred_ms: Some(200),
            confidence: 1.0,
            source_agent: "chat".into(),
            evidence: vec![StoryEvidenceRecord {
                season: 1,
                episode: 1,
                start_ms: 200,
                end_ms: Some(end),
                quote: Some("evidence".into()),
                media_type: "subtitle".into(),
            }],
        }
    }

    #[test]
    fn skipped_reveals_partial_evidence_and_hidden_sources_fail_closed() {
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([
            ("a", false, 100, 300),
            ("a", false, 400, 900),
            ("b", false, 9500, 10000),
            ("b", true, 100, 9500),
            ("c", false, 100, 900),
        ])
        .unwrap();
        let mut visibility = Visibility {
            scope: StorySpoilerScope::UpToAnchor {
                season: 1,
                episode: 2,
                position_ms: 9700,
            },
            episodes: HashMap::from([
                ((1, 1), db.watched("a").unwrap()),
                ((1, 2), db.watched("b").unwrap()),
                ((1, 3), db.watched("c").unwrap()),
            ]),
        };
        let mut missing = claim(9600, 300);
        missing.evidence[0].end_ms = None;
        let mut extra = claim(9600, 300);
        extra.evidence.push(StoryEvidenceRecord {
            episode: 3,
            ..extra.evidence[0].clone()
        });
        let mut none = claim(9600, 300);
        none.evidence.clear();
        let mut snapshot = StoryArchiveSnapshot {
            entities: vec![StoryEntityRecord {
                id: 1,
                kind: "character".into(),
                display_name: "known".into(),
                aliases: vec!["future".into()],
                summary: Some("unscoped".into()),
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(100),
                source: "chat".into(),
            }],
            claims: vec![
                claim(9600, 300),
                claim(1000, 300),
                claim(9600, 500),
                claim(9800, 300),
                missing,
                extra,
                none,
            ],
            indexed_subtitle_episodes: 3,
            analyzed_chapter_episodes: 3,
        };
        let mut rewatch = snapshot.clone();
        let mut hidden_occurrence = snapshot.clone();
        hidden_occurrence.claims[0].occurred_ms = Some(350);
        visibility.filter(&mut hidden_occurrence);
        assert_eq!(hidden_occurrence.claims.len(), 1);
        let projected =
            super::super::map_claim_dto(hidden_occurrence.claims.remove(0), Some(visibility.scope));
        assert!(projected.occurred.is_none());
        assert_eq!(projected.revealed_ms, 9600);
        let projected = super::super::map_claim_dto(claim(9600, 300), Some(visibility.scope));
        assert_eq!(projected.occurred.unwrap().position_ms, 200);
        assert!(super::super::map_claim_dto(claim(9600, 300), None)
            .occurred
            .is_none());
        visibility.filter(&mut snapshot);
        assert_eq!(snapshot.claims, [claim(9600, 300)]);
        assert!(snapshot.entities[0].aliases.is_empty());
        assert!(snapshot.entities[0].summary.is_none());
        visibility.scope = StorySpoilerScope::FullSeries;
        visibility.filter(&mut rewatch);
        assert_eq!(rewatch.claims.len(), 3);
        assert_eq!(rewatch.claims[1].revealed_ms, 9800);
        assert_eq!(rewatch.claims[2].evidence.len(), 2);
    }
}
