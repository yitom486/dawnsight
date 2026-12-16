//! Host-only ranking signals from user-attested lines. Never open a track
//! from an archive row. Only the selected live transcript can supply a cue.
use super::super::knowledge::replay::track;
use super::*;
use crate::{
    mcp::replay::{DialogueHints, WatchMode},
    player::service::replay::Subtitle,
};
use dawnsight_library::CharacterKnowledge;

type Tracks = HashMap<Episode, (String, String)>;

#[derive(PartialEq, Eq)]
struct Witness {
    row: CharacterKnowledge,
    actor: String,
    title: String,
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
    let label = label.trim().to_lowercase();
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
        let question = question.to_lowercase();
        recall.witnesses = recall
            .visible(db)?
            .into_iter()
            .filter(|(_, w)| mentions(&question, &w.actor) || mentions(&question, &w.title))
            .collect();
        Ok((!recall.witnesses.is_empty()).then_some(recall))
    }

    fn visible(&self, db: &Database) -> Result<HashMap<i64, Witness>, LibraryError> {
        let mut rows = db
            .character_knowledge(&self.series, self.scope)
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
        let snapshot = Visibility {
            scope: self.scope,
            episodes,
        }
        .archive(db, &self.series)?;
        let mut names = HashSet::new();
        let mut ambiguous = HashSet::new();
        let mut actors = HashMap::new();
        for actor in snapshot
            .entities
            .into_iter()
            .filter(|e| e.kind == "character")
        {
            let name = actor.display_name.trim().to_lowercase();
            if !names.insert(name.clone()) {
                ambiguous.insert(name);
            }
            actors.insert(actor.id, actor.display_name);
        }
        let claims: HashMap<_, _> = snapshot
            .claims
            .into_iter()
            .map(|c| (c.id, c.title))
            .collect();
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let actor = actors.get(&row.entity_id)?;
                if ambiguous.contains(&actor.trim().to_lowercase()) {
                    return None;
                }
                let title = claims.get(&row.claim_id)?;
                Some((
                    row.id,
                    Witness {
                        row,
                        actor: actor.clone(),
                        title: title.clone(),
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
        let visible = self.visible(db)?;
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
}
