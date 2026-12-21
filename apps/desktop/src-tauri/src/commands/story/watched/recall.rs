//! Host-only ranking signals from user-attested lines. Never open a track
//! from an archive row. Only the selected live transcript can supply a cue.
use super::super::knowledge::replay::track;
use super::*;
use crate::{
    mcp::replay::{DialogueHints, WatchMode},
    player::service::replay::Subtitle,
};
use dawnsight_library::{normalize_story_key, CharacterKnowledge};

type Tracks = HashMap<Episode, (String, String)>;

#[derive(PartialEq, Eq)]
struct Witness {
    row: CharacterKnowledge,
    actor: String,
    title: String,
    unique_title: bool,
    status: String,
    epistemic: String,
    source: String,
}

pub(crate) struct StoryRecall {
    series: String,
    current: Episode,
    scope: StorySpoilerScope,
    tracks: Tracks,
    single_subtitle: Option<Subtitle>,
    witnesses: HashMap<i64, Witness>,
}

fn mentions(question: &str, label: &str) -> bool {
    let label = normalize_story_key(label);
    if label.chars().count() < 2 {
        return false;
    }
    // Avoid matching "Ann" inside "Joanne". Chinese need not use spaces.
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    question.match_indices(&label).any(|(i, _)| {
        !(label.starts_with(word) && question[..i].ends_with(word)
            || label.ends_with(word) && question[i + label.len()..].starts_with(word))
    })
}

impl StoryRecall {
    pub(crate) fn single(
        state: &AppState,
        db: &Database,
        path: &str,
        file: &FileRevision,
        choice: &str,
        scope: (WatchMode, u64),
        question: &str,
    ) -> Result<Option<Self>, LibraryError> {
        let resolved = super::super::resolve_media_series(&state.library, path)?;
        let current = (resolved.current_season, resolved.current_episode);
        let tracks = HashMap::from([(current, (media_key(file), choice.to_owned()))]);
        let Some(mut recall) = Self::load(
            db,
            &resolved.series_stable_id,
            current,
            tracks,
            scope,
            question,
        )?
        else {
            return Ok(None);
        };
        if verified_files(db, &resolved, file)?.get(&current) != Some(file) {
            return Ok(None);
        }
        // A witness may have contributed context even when the agent picked
        // a different line. Pin this selected track through replay as well.
        recall.single_subtitle = Some(
            track(choice)
                .ok_or_else(|| LibraryError::invalid_input("所选字幕已变化，请重新提问"))?,
        );
        Ok(Some(recall))
    }

    pub(crate) fn load(
        db: &Database,
        series: &str,
        current: Episode,
        tracks: Tracks,
        (mode, anchor): (WatchMode, u64),
        question: &str,
    ) -> Result<Option<Self>, LibraryError> {
        let scope = match mode {
            WatchMode::Rewatch => StorySpoilerScope::FullSeries,
            WatchMode::Strict => StorySpoilerScope::UpToAnchor {
                season: current.0,
                episode: current.1,
                position_ms: anchor,
            },
        };
        let mut recall = Self {
            series: series.to_owned(),
            current,
            scope,
            tracks,
            single_subtitle: None,
            witnesses: HashMap::new(),
        };
        let question = normalize_story_key(question);
        recall.witnesses = recall
            .visible(db, Some(&question))?
            .into_iter()
            .filter(|(_, w)| {
                mentions(&question, &w.actor) || (w.unique_title && mentions(&question, &w.title))
            })
            .collect();
        Ok((!recall.witnesses.is_empty()).then_some(recall))
    }

    fn visible(
        &self,
        db: &Database,
        question: Option<&str>,
    ) -> Result<HashMap<i64, Witness>, LibraryError> {
        let mut rows = db
            .character_knowledge_matching(&self.series, self.scope, |id, actor, title| {
                match question {
                    Some(q) => mentions(q, actor) || mentions(q, title),
                    None => self.witnesses.contains_key(&id),
                }
            })
            .map_err(|e| map_db_error("read watched witnesses", e))?;
        rows.retain(|row| {
            self.tracks
                .get(&(row.season, row.episode))
                .is_some_and(|(key, choice)| *key == row.media_key && *choice == row.choice_id)
        });
        if rows.is_empty() {
            return Ok(HashMap::new());
        }
        let mut episodes = HashMap::new();
        for (&ep, (key, _)) in &self.tracks {
            episodes.insert(
                ep,
                db.watched(key)
                    .map_err(|e| map_db_error("read witness coverage", e))?,
            );
        }
        let ids = rows.iter().map(|row| row.claim_id).collect();
        let mut snapshot = db
            .repository()
            .load_witness_archive(&self.series, &ids)
            .map_err(|e| map_db_error("load witness evidence", e))?;
        // Filter the complete evidence of every candidate and title collision.
        // Never assume that a matching name makes a claim visible.
        Visibility {
            scope: self.scope,
            episodes,
        }
        .filter(&mut snapshot);
        let mut names = HashSet::new();
        let mut ambiguous = HashSet::new();
        let mut actors = HashMap::new();
        for actor in snapshot
            .entities
            .into_iter()
            .filter(|e| e.kind == "character")
        {
            let name = normalize_story_key(&actor.display_name);
            if !names.insert(name.clone()) {
                ambiguous.insert(name);
            }
            actors.insert(actor.id, actor.display_name);
        }
        // A generic title shared by visible versions is insufficient on its
        // own. Only an explicit character mention can disambiguate a witness.
        let mut titles = HashMap::new();
        let mut claims = HashMap::new();
        for claim in snapshot.claims {
            *titles
                .entry(normalize_story_key(&claim.title))
                .or_insert(0usize) += 1;
            if claim.supports_replay() {
                claims.insert(claim.id, claim);
            }
        }
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let actor = actors.get(&row.entity_id)?;
                if ambiguous.contains(&normalize_story_key(actor)) {
                    return None;
                }
                let claim = claims.get(&row.claim_id)?;
                Some((
                    row.id,
                    Witness {
                        row,
                        actor: actor.clone(),
                        title: claim.title.clone(),
                        unique_title: titles.get(&normalize_story_key(&claim.title)) == Some(&1),
                        source: claim.source_agent.clone(),
                        status: claim.status.clone(),
                        epistemic: claim.epistemic.clone(),
                    },
                ))
            })
            .collect())
    }

    pub(crate) fn hints(recall: Option<&Self>, episode: Option<Episode>) -> DialogueHints<'_> {
        let mut hints = DialogueHints::new();
        if let Some(recall) = recall {
            for w in recall.witnesses.values() {
                let row = &w.row;
                if (row.season, row.episode) == episode.unwrap_or(recall.current) {
                    hints
                        .entry((row.start_ms, row.end_ms, row.quote.as_str()))
                        .and_modify(|id| *id = (*id).min(row.id))
                        .or_insert(row.id);
                }
            }
        }
        hints
    }

    pub(crate) fn used(mut self, ids: impl Iterator<Item = i64>) -> Option<Self> {
        let used: HashSet<_> = ids.collect();
        self.witnesses.retain(|id, _| used.contains(id));
        (!self.witnesses.is_empty()).then_some(self)
    }

    pub(crate) fn verify(&self, db: &Database) -> Result<(), LibraryError> {
        let visible = self.visible(db, None)?;
        if self
            .witnesses
            .iter()
            .all(|(id, witness)| visible.get(id) == Some(witness))
        {
            Ok(())
        } else {
            Err(LibraryError::invalid_input("剧情标记已变化，请重新提问"))
        }
    }

    // Multi-episode offers already revalidate all bindings via series::verify.
    pub(crate) fn verify_single(
        &self,
        state: &AppState,
        db: &Database,
        path: &str,
        file: &FileRevision,
    ) -> Result<(), LibraryError> {
        let resolved = super::super::resolve_media_series(&state.library, path)?;
        let live = self
            .tracks
            .get(&self.current)
            .and_then(|(_, choice)| track(choice));
        if live.is_none()
            || live != self.single_subtitle
            || resolved.series_stable_id != self.series
            || (resolved.current_season, resolved.current_episode) != self.current
            || verified_files(db, &resolved, file)?.get(&self.current) != Some(file)
        {
            return Err(LibraryError::invalid_input("剧情来源已变化，请重新提问"));
        }
        self.verify(db)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_must_be_specific_and_explicit() {
        assert!(mentions("小林知道了吗", "小林"));
        assert!(mentions("问问ann吧", "Ann"));
        assert!(!mentions("joanne", "Ann"));
        assert!(!mentions("他知道了吗", "他"));
        assert!(!mentions("是谁", "  "));
    }

    #[test]
    fn visible_titles_and_source_changes_revalidate_witnesses() {
        use dawnsight_library::{
            NewCharacterKnowledge, StoryClaimInput, StoryEvidenceInput, UserStoryClaimUpdate,
        };
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([("key", false, 0, 10000)]).unwrap();
        let fact = |at, summary: &str| StoryClaimInput {
            kind: "fact".into(),
            epistemic: "observed".into(),
            status: "active".into(),
            subject_name: Some("小林".into()),
            object_name: None,
            predicate: None,
            title: "车票".into(),
            summary: summary.into(),
            revealed_season: 1,
            revealed_episode: 1,
            revealed_ms: at,
            occurred_season: None,
            occurred_episode: None,
            occurred_ms: None,
            confidence: 1.,
            source_agent: "chat".into(),
            evidence: vec![StoryEvidenceInput {
                season: 1,
                episode: 1,
                start_ms: at - 500,
                end_ms: Some(at),
                media_type: "video".into(),
                quote: None,
            }],
        };
        db.record_story_memory("s", &[], &[fact(2000, "发现车票"), fact(5000, "查清来历")])
            .unwrap();
        let archive = db
            .repository()
            .load_story_archive(
                "s",
                StorySpoilerScope::UpToAnchor {
                    season: 1,
                    episode: 1,
                    position_ms: 3000,
                },
            )
            .unwrap();
        let claim_id = archive.claims[0].id;
        db.add_character_knowledge(
            "s",
            NewCharacterKnowledge {
                claim_id,
                entity_id: archive.entities[0].id,
                name: "小林",
                title: "车票",
                summary: "发现车票",
                predicate: None,
                season: 1,
                episode: 1,
                start_ms: 2000,
                end_ms: 2600,
                media_key: "key",
                choice_id: "track",
                quote: "找到了",
            },
        )
        .unwrap();
        let recall = |db: &Database, at, q: &str| {
            StoryRecall::load(
                db,
                "s",
                (1, 1),
                HashMap::from([((1, 1), ("key".into(), "track".into()))]),
                (WatchMode::Strict, at),
                q,
            )
            .unwrap()
        };
        let proof = recall(&db, 3000, "车票在哪").unwrap();
        proof.verify(&db).unwrap();
        assert!(recall(&db, 6000, "车票在哪").is_none());
        assert!(recall(&db, 6000, "小林知道吗").is_some());
        let update = |db: &mut Database, status: &str| {
            db.user_update_story_claim(
                "s",
                claim_id,
                &UserStoryClaimUpdate {
                    title: "车票".into(),
                    summary: "发现车票".into(),
                    predicate: None,
                    status: status.into(),
                },
            )
            .unwrap()
        };
        update(&mut db, "active");
        assert!(proof.verify(&db).is_err());
        let new_proof = recall(&db, 3000, "车票在哪").unwrap();
        update(&mut db, "disputed");
        assert!(new_proof.verify(&db).is_err());
        assert!(recall(&db, 3000, "小林知道吗").is_none());
        update(&mut db, "confirmed");
        assert!(recall(&db, 3000, "小林知道吗").is_some());
    }
}
