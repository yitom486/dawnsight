//! Host-only ranking signals from user-attested witnesses, verified observed
//! claim evidence, and dated character aliases. Never open a track from an
//! archive row or inject archive prose into a prompt. Only the selected live
//! transcript can supply a cue.
use super::super::knowledge::replay::track;
use super::*;
use crate::{
    mcp::replay::{AliasHint, DialogueHints, HintRef, WatchMode},
    player::service::replay::Subtitle,
};
use dawnsight_library::{normalize_story_key, CharacterKnowledge};

type Tracks = HashMap<Episode, (String, String)>;
const MAX_ALIAS_HINTS: usize = 6;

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

#[derive(PartialEq, Eq)]
struct ClaimWitness {
    id: i64,
    title: String,
    status: String,
    epistemic: String,
    source: String,
    lines: Vec<(Episode, u64, u64, String)>,
}

#[derive(PartialEq, Eq)]
struct AliasBinding {
    alias_id: i64,
    entity_id: i64,
    trigger: String,
    counterpart: String,
    first_seen: (u32, u32, u64),
    revealed: (u32, u32, u64),
}

#[derive(Default)]
struct VisibleRecall {
    witnesses: HashMap<i64, Witness>,
    claims: HashMap<i64, ClaimWitness>,
    aliases: HashMap<i64, AliasBinding>,
}

pub(crate) struct StoryRecall {
    series: String,
    current: Episode,
    scope: StorySpoilerScope,
    tracks: Tracks,
    single_subtitle: Option<Subtitle>,
    witnesses: HashMap<i64, Witness>,
    claims: HashMap<i64, ClaimWitness>,
    aliases: HashMap<i64, AliasBinding>,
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
    fn is_empty(&self) -> bool {
        self.witnesses.is_empty() && self.claims.is_empty() && self.aliases.is_empty()
    }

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
        // A story hint may have contributed context even when the agent picked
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
            claims: HashMap::new(),
            aliases: HashMap::new(),
        };
        let question = normalize_story_key(question);
        let visible = recall.visible(db, Some(&question))?;
        recall.witnesses = visible
            .witnesses
            .into_iter()
            .filter(|(_, w)| {
                mentions(&question, &w.actor) || (w.unique_title && mentions(&question, &w.title))
            })
            .collect();
        recall.claims = visible.claims;
        recall.aliases = visible.aliases;
        Ok((!recall.is_empty()).then_some(recall))
    }

    fn visible(
        &self,
        db: &Database,
        question: Option<&str>,
    ) -> Result<VisibleRecall, LibraryError> {
        let mut episodes = HashMap::new();
        for (&ep, (key, _)) in &self.tracks {
            episodes.insert(
                ep,
                db.watched(key)
                    .map_err(|e| map_db_error("read witness coverage", e))?,
            );
        }
        let visibility = Visibility {
            scope: self.scope,
            episodes,
        };
        let aliases = self.visible_aliases(db, &visibility, question)?;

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
        let witness_claim_ids: HashSet<i64> = rows.iter().map(|row| row.claim_id).collect();
        let mut snapshot =
            if question.is_none() && witness_claim_ids.is_empty() && self.claims.is_empty() {
                StoryArchiveSnapshot {
                    entities: Vec::new(),
                    claims: Vec::new(),
                    indexed_subtitle_episodes: 0,
                    analyzed_chapter_episodes: 0,
                }
            } else {
                db.repository()
                    .load_matching_claim_archive(&self.series, |id, title| match question {
                        Some(q) => witness_claim_ids.contains(&id) || mentions(q, title),
                        None => witness_claim_ids.contains(&id) || self.claims.contains_key(&id),
                    })
                    .map_err(|e| map_db_error("load witness evidence", e))?
            };
        // Filter the complete evidence of every candidate and title collision.
        // Never assume that a matching name makes a claim visible.
        visibility.filter(&mut snapshot);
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
        let mut claims_by_id = HashMap::new();
        for claim in snapshot.claims {
            *titles
                .entry(normalize_story_key(&claim.title))
                .or_insert(0usize) += 1;
            if claim.supports_replay() {
                claims_by_id.insert(claim.id, claim);
            }
        }
        let witnesses = rows
            .into_iter()
            .filter_map(|row| {
                let actor = actors.get(&row.entity_id)?;
                if ambiguous.contains(&normalize_story_key(actor)) {
                    return None;
                }
                let claim = claims_by_id.get(&row.claim_id)?;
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
            .collect();
        let claims = claims_by_id
            .into_values()
            .filter_map(|claim| {
                let unique = titles.get(&normalize_story_key(&claim.title)) == Some(&1);
                if !unique {
                    return None;
                }
                let matched = match question {
                    Some(q) => mentions(q, &claim.title),
                    None => self.claims.contains_key(&claim.id),
                };
                if !matched {
                    return None;
                }
                let mut lines: Vec<(Episode, u64, u64, String)> = claim
                    .evidence
                    .into_iter()
                    .filter_map(|ev| {
                        let ep = (ev.season, ev.episode);
                        if !self.tracks.contains_key(&ep) {
                            return None;
                        }
                        let end = ev.end_ms?;
                        let quote = ev.quote?.trim().to_owned();
                        (!quote.is_empty()).then_some((ep, ev.start_ms, end, quote))
                    })
                    .collect();
                lines.sort();
                lines.dedup();
                if lines.is_empty() {
                    return None;
                }
                Some((
                    claim.id,
                    ClaimWitness {
                        id: claim.id,
                        title: claim.title,
                        status: claim.status,
                        epistemic: claim.epistemic,
                        source: claim.source_agent,
                        lines,
                    },
                ))
            })
            .collect();
        Ok(VisibleRecall {
            witnesses,
            claims,
            aliases,
        })
    }

    fn visible_aliases(
        &self,
        db: &Database,
        visibility: &Visibility,
        question: Option<&str>,
    ) -> Result<HashMap<i64, AliasBinding>, LibraryError> {
        if question.is_none() && self.aliases.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = db
            .repository()
            .load_watched_character_aliases(&self.series)
            .map_err(|e| map_db_error("read watched aliases", e))?;
        if rows.is_empty() {
            return Ok(HashMap::new());
        }
        let mut owners: HashMap<String, HashSet<i64>> = HashMap::new();
        let mut visible_aliases = Vec::new();
        for row in rows {
            if !visibility.point(
                row.first_seen_season,
                row.first_seen_episode,
                row.first_seen_ms,
            ) {
                continue;
            }
            let display_key = normalize_story_key(&row.display_name);
            if display_key.chars().count() >= 2 {
                owners
                    .entry(display_key.clone())
                    .or_default()
                    .insert(row.entity_id);
            }
            let (Some(alias_id), Some(alias), Some(rs), Some(re), Some(rms)) = (
                row.alias_id,
                row.alias,
                row.revealed_season,
                row.revealed_episode,
                row.revealed_ms,
            ) else {
                continue;
            };
            if !visibility.point(rs, re, rms) {
                continue;
            }
            let alias_key = normalize_story_key(&alias);
            if alias_key.chars().count() >= 2 {
                owners
                    .entry(alias_key.clone())
                    .or_default()
                    .insert(row.entity_id);
            }
            if display_key.chars().count() >= 2
                && alias_key.chars().count() >= 2
                && display_key != alias_key
            {
                visible_aliases.push((
                    alias_id,
                    row.entity_id,
                    row.display_name,
                    display_key,
                    alias,
                    alias_key,
                    (
                        row.first_seen_season,
                        row.first_seen_episode,
                        row.first_seen_ms,
                    ),
                    (rs, re, rms),
                ));
            }
        }
        let ambiguous: HashSet<String> = owners
            .into_iter()
            .filter_map(|(key, ids)| (ids.len() > 1).then_some(key))
            .collect();
        let mut out = HashMap::new();
        for (
            alias_id,
            entity_id,
            display_name,
            display_key,
            alias,
            alias_key,
            first_seen,
            revealed,
        ) in visible_aliases
        {
            let binding = match question {
                Some(q) => {
                    let has_alias = mentions(q, &alias);
                    let has_name = mentions(q, &display_name);
                    if has_alias && !has_name && !ambiguous.contains(&alias_key) {
                        Some(AliasBinding {
                            alias_id,
                            entity_id,
                            trigger: alias_key,
                            counterpart: display_name,
                            first_seen,
                            revealed,
                        })
                    } else if has_name && !has_alias && !ambiguous.contains(&display_key) {
                        Some(AliasBinding {
                            alias_id,
                            entity_id,
                            trigger: display_key,
                            counterpart: alias,
                            first_seen,
                            revealed,
                        })
                    } else {
                        None
                    }
                }
                None => self.aliases.get(&alias_id).and_then(|old| {
                    if ambiguous.contains(&old.trigger) {
                        return None;
                    }
                    let counterpart = if old.trigger == alias_key {
                        display_name
                    } else if old.trigger == display_key {
                        alias
                    } else {
                        return None;
                    };
                    Some(AliasBinding {
                        alias_id,
                        entity_id,
                        trigger: old.trigger.clone(),
                        counterpart,
                        first_seen,
                        revealed,
                    })
                }),
            };
            if let Some(binding) = binding {
                out.insert(alias_id, binding);
                if question.is_some() && out.len() >= MAX_ALIAS_HINTS {
                    break;
                }
            }
        }
        Ok(out)
    }

    pub(crate) fn hints(recall: Option<&Self>, episode: Option<Episode>) -> DialogueHints<'_> {
        let mut hints = DialogueHints::default();
        if let Some(recall) = recall {
            let target = episode.unwrap_or(recall.current);
            for w in recall.witnesses.values() {
                let row = &w.row;
                if (row.season, row.episode) == target {
                    hints
                        .cues
                        .entry((row.start_ms, row.end_ms, row.quote.as_str()))
                        .and_modify(|existing| {
                            if let HintRef::Witness(id) = existing {
                                *id = (*id).min(row.id);
                            }
                        })
                        .or_insert(HintRef::Witness(row.id));
                }
            }
            let mut claim_ids: Vec<i64> = recall.claims.keys().copied().collect();
            claim_ids.sort_unstable();
            for id in claim_ids {
                if let Some(claim) = recall.claims.get(&id) {
                    for (ep, start_ms, end_ms, quote) in &claim.lines {
                        if *ep == target {
                            hints
                                .cues
                                .entry((*start_ms, *end_ms, quote.as_str()))
                                .or_insert(HintRef::Claim(claim.id));
                        }
                    }
                }
            }
            let mut alias_ids: Vec<i64> = recall.aliases.keys().copied().collect();
            alias_ids.sort_unstable();
            for id in alias_ids {
                if let Some(binding) = recall.aliases.get(&id) {
                    hints.aliases.push(AliasHint {
                        id: binding.alias_id,
                        term: binding.counterpart.as_str(),
                    });
                }
            }
        }
        hints
    }

    pub(crate) fn used(mut self, ids: impl Iterator<Item = HintRef>) -> Option<Self> {
        let mut witnesses = HashSet::new();
        let mut claims = HashSet::new();
        let mut aliases = HashSet::new();
        for id in ids {
            match id {
                HintRef::Witness(id) => {
                    witnesses.insert(id);
                }
                HintRef::Claim(id) => {
                    claims.insert(id);
                }
                HintRef::Alias(id) => {
                    aliases.insert(id);
                }
            }
        }
        self.witnesses.retain(|id, _| witnesses.contains(id));
        self.claims.retain(|id, _| claims.contains(id));
        self.aliases.retain(|id, _| aliases.contains(id));
        (!self.is_empty()).then_some(self)
    }

    pub(crate) fn verify(&self, db: &Database) -> Result<(), LibraryError> {
        let visible = self.visible(db, None)?;
        let witnesses_ok = self
            .witnesses
            .iter()
            .all(|(id, witness)| visible.witnesses.get(id) == Some(witness));
        let claims_ok = self
            .claims
            .iter()
            .all(|(id, claim)| visible.claims.get(id) == Some(claim));
        let aliases_ok = self
            .aliases
            .iter()
            .all(|(id, alias)| visible.aliases.get(id) == Some(alias));
        if witnesses_ok && claims_ok && aliases_ok {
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

    #[test]
    fn watched_aliases_enforce_watch_coverage_disambiguation_and_revocation() {
        use dawnsight_library::{StoryAliasInput, StoryEntityInput};
        let mut db = Database::open_in_memory().unwrap();
        // Ep1 watched 0..10s, skipped 10..20s (replay-only 12..14s), watched 20..30s.
        db.record_playback([
            ("ep1", false, 0, 10_000),
            ("ep1", true, 12_000, 14_000),
            ("ep1", false, 20_000, 30_000),
        ])
        .unwrap();
        db.record_story_memory(
            "s",
            &[StoryEntityInput {
                kind: "character".into(),
                name: "周禾".into(),
                aliases: vec![
                    StoryAliasInput {
                        alias: "阿禾".into(),
                        revealed_season: Some(1),
                        revealed_episode: Some(1),
                        revealed_ms: Some(8_800),
                    },
                    // Revealed in replay-only gap -> must stay hidden.
                    StoryAliasInput {
                        alias: "雾号".into(),
                        revealed_season: Some(1),
                        revealed_episode: Some(1),
                        revealed_ms: Some(13_000),
                    },
                    // Undated alias -> must never expand in watched mode.
                    StoryAliasInput {
                        alias: "旧称".into(),
                        revealed_season: None,
                        revealed_episode: None,
                        revealed_ms: None,
                    },
                    // Future reveal after strict anchor 9s -> visible only in rewatch.
                    StoryAliasInput {
                        alias: "青屿客".into(),
                        revealed_season: Some(1),
                        revealed_episode: Some(1),
                        revealed_ms: Some(25_000),
                    },
                ],
                summary: None,
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(5_000),
                source: "chat".into(),
            }],
            &[],
        )
        .unwrap();
        let tracks = HashMap::from([((1, 1), ("ep1".into(), "track".into()))]);
        let load = |db: &Database, mode, at, q: &str| {
            StoryRecall::load(db, "s", (1, 1), tracks.clone(), (mode, at), q).unwrap()
        };

        // Visible alias expands 阿禾 -> 周禾.
        let recall = load(&db, WatchMode::Strict, 9_500, "阿禾把包裹寄到哪了").unwrap();
        let hints = StoryRecall::hints(Some(&recall), Some((1, 1)));
        assert_eq!(hints.aliases.len(), 1);
        assert_eq!(hints.aliases[0].term, "周禾");
        recall.verify(&db).unwrap();

        // Replay-only gap, undated, and future strict aliases stay hidden.
        assert!(load(&db, WatchMode::Strict, 28_000, "雾号是谁").is_none());
        assert!(load(&db, WatchMode::Strict, 28_000, "旧称是谁").is_none());
        assert!(load(&db, WatchMode::Strict, 9_500, "青屿客是谁").is_none());
        // Post-anchor watched alias works in rewatch mode.
        let rewatch = load(&db, WatchMode::Rewatch, 9_500, "青屿客是谁").unwrap();
        assert_eq!(
            StoryRecall::hints(Some(&rewatch), Some((1, 1))).aliases[0].term,
            "周禾"
        );

        // Adding a second visible character sharing alias "阿禾" makes it ambiguous
        // and immediately invalidates the prior recall proof.
        db.record_story_memory(
            "s",
            &[StoryEntityInput {
                kind: "character".into(),
                name: "林禾".into(),
                aliases: vec![StoryAliasInput {
                    alias: "阿禾".into(),
                    revealed_season: Some(1),
                    revealed_episode: Some(1),
                    revealed_ms: Some(6_000),
                }],
                summary: None,
                first_seen_season: Some(1),
                first_seen_episode: Some(1),
                first_seen_ms: Some(6_000),
                source: "chat".into(),
            }],
            &[],
        )
        .unwrap();
        assert!(recall.verify(&db).is_err());
        assert!(load(&db, WatchMode::Strict, 9_500, "阿禾把包裹寄到哪了").is_none());
    }

    #[test]
    fn observed_claim_titles_require_complete_watched_evidence_and_revalidate() {
        use dawnsight_library::{StoryClaimInput, StoryEvidenceInput, UserStoryClaimUpdate};
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([("ep1", false, 0, 10_000), ("ep1", false, 20_000, 30_000)])
            .unwrap();
        let make_claim =
            |title: &str, epistemic: &str, revealed_ms: u64, evidence: Vec<StoryEvidenceInput>| {
                StoryClaimInput {
                    kind: "fact".into(),
                    epistemic: epistemic.into(),
                    status: "active".into(),
                    subject_name: None,
                    object_name: None,
                    predicate: None,
                    title: title.into(),
                    summary: "不应透传的摘要".into(),
                    revealed_season: 1,
                    revealed_episode: 1,
                    revealed_ms,
                    occurred_season: None,
                    occurred_episode: None,
                    occurred_ms: None,
                    confidence: 0.9,
                    source_agent: "chat".into(),
                    evidence,
                }
            };
        db.record_story_memory(
            "s",
            &[],
            &[
                // Valid observed claim with complete watched evidence.
                make_claim(
                    "蓝色车票",
                    "observed",
                    4_000,
                    vec![StoryEvidenceInput {
                        season: 1,
                        episode: 1,
                        start_ms: 3_000,
                        end_ms: Some(3_800),
                        media_type: "subtitle".into(),
                        quote: Some("放在抽屉里。".into()),
                    }],
                ),
                // Unconfirmed AI inferred claim -> must be ignored.
                make_claim(
                    "秘密计划",
                    "inferred",
                    4_000,
                    vec![StoryEvidenceInput {
                        season: 1,
                        episode: 1,
                        start_ms: 2_000,
                        end_ms: Some(2_800),
                        media_type: "subtitle".into(),
                        quote: Some("明天见面。".into()),
                    }],
                ),
                // Second evidence row falls in skipped gap 10..20s even though
                // revealed_ms (21s) is watched -> entire claim must be rejected.
                make_claim(
                    "半隐藏线索",
                    "observed",
                    21_000,
                    vec![
                        StoryEvidenceInput {
                            season: 1,
                            episode: 1,
                            start_ms: 1_000,
                            end_ms: Some(1_800),
                            media_type: "subtitle".into(),
                            quote: Some("第一句。".into()),
                        },
                        StoryEvidenceInput {
                            season: 1,
                            episode: 1,
                            start_ms: 12_000,
                            end_ms: Some(12_800),
                            media_type: "subtitle".into(),
                            quote: Some("跳过句。".into()),
                        },
                    ],
                ),
            ],
        )
        .unwrap();
        let tracks = HashMap::from([((1, 1), ("ep1".into(), "track".into()))]);
        let load = |db: &Database, q: &str| {
            StoryRecall::load(
                db,
                "s",
                (1, 1),
                tracks.clone(),
                (WatchMode::Strict, 25_000),
                q,
            )
            .unwrap()
        };

        let recall = load(&db, "蓝色车票放在哪里").unwrap();
        let hints = StoryRecall::hints(Some(&recall), Some((1, 1)));
        assert_eq!(hints.cues.len(), 1);
        assert!(matches!(
            hints.cues.get(&(3_000, 3_800, "放在抽屉里。")),
            Some(HintRef::Claim(_))
        ));
        recall.verify(&db).unwrap();

        assert!(load(&db, "秘密计划是什么").is_none());
        assert!(load(&db, "半隐藏线索在哪").is_none());

        // Marking the claim disputed immediately invalidates the cached recall.
        let claim_id = match hints.cues.values().next().copied().unwrap() {
            HintRef::Claim(id) => id,
            other => panic!("expected claim hint, got {other:?}"),
        };
        db.user_update_story_claim(
            "s",
            claim_id,
            &UserStoryClaimUpdate {
                title: "蓝色车票".into(),
                summary: "不应透传的摘要".into(),
                predicate: None,
                status: "disputed".into(),
            },
        )
        .unwrap();
        assert!(recall.verify(&db).is_err());
        assert!(load(&db, "蓝色车票放在哪里").is_none());
    }
}
