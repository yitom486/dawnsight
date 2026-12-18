//! Track-local receipts. Partial analysis must never mark a complete
//! subtitle asset as imported, nor replace the user's active search index.
use super::*;
use std::collections::HashSet;

pub struct AnalysisTrack<'a> {
    pub series: &'a str,
    pub season: u32,
    pub episode: u32,
    pub version: &'a str,
    pub hash: &'a str,
}

// Length-prefix opaque ids so punctuation and series prefixes never widen a delete.
fn prefix(series: &str, ep: Option<(u32, u32)>, version: Option<&str>) -> String {
    let mut key = format!("story:v3:{}:{series}:", series.len());
    if let Some((s, e)) = ep {
        key.push_str(&format!("{s}:{e}:"));
        if let Some(v) = version {
            key.push_str(&format!("{}:{v}:", v.len()));
        }
    }
    key
}

impl AnalysisTrack<'_> {
    fn part_key(&self, run: &str, block: usize) -> String {
        format!(
            "{}{}:{}:{}:{run}:{block}",
            prefix(
                self.series,
                Some((self.season, self.episode)),
                Some(self.version)
            ),
            self.hash.len(),
            self.hash,
            run.len()
        )
    }
}

impl Repository<'_> {
    pub fn backfill_pending(
        &self,
        series: &str,
        ep: (u32, u32),
        version: &str,
    ) -> DatabaseResult<bool> {
        self.connection.query_row("SELECT EXISTS(SELECT 1 FROM agent_tasks WHERE task_type='story-backfill-part' AND instr(task_key,?1)=1)",
          [prefix(series,Some(ep),Some(version))],|r|r.get(0)).map_err(|e|map_read_error("find backfill draft",e))
    }
    pub fn backfill_part(
        &self,
        t: &AnalysisTrack<'_>,
        run: &str,
        block: usize,
    ) -> DatabaseResult<Option<String>> {
        self.connection.query_row("SELECT output_json FROM agent_tasks WHERE task_type='story-backfill-part' AND task_key=?1 AND status='verified'",
           [t.part_key(run,block)],|r|r.get(0)).optional().map_err(|e|map_read_error("read backfill draft",e))
    }
    pub fn put_backfill_part(
        &self,
        t: &AnalysisTrack<'_>,
        run: &str,
        block: usize,
        output: &str,
    ) -> DatabaseResult<()> {
        if block == 0 || output.is_empty() || output.len() > 512 * 1024 {
            return Err(DatabaseError::invalid_input("补录草稿无效"));
        }
        self.connection.execute("INSERT INTO agent_tasks(task_key,task_type,status,prompt_version,output_json,created_at_ms,updated_at_ms)
           VALUES(?1,'story-backfill-part','verified','story-backfill.v3',?2,?3,?3)
           ON CONFLICT(task_key) DO UPDATE SET output_json=excluded.output_json,updated_at_ms=excluded.updated_at_ms WHERE task_type='story-backfill-part'",
           params![t.part_key(run,block),output,now_ms()]).map_err(|e|map_write_error("save backfill draft",e))?;
        Ok(())
    }
    pub fn discard_backfill(
        &self,
        series: &str,
        ep: Option<(u32, u32)>,
        version: Option<&str>,
    ) -> DatabaseResult<()> {
        self.connection.execute("DELETE FROM agent_tasks WHERE task_type='story-backfill-part' AND instr(task_key,?1)=1",
           [prefix(series,ep,version)]).map_err(|e|map_write_error("clear backfill drafts",e))?;
        Ok(())
    }

    pub fn analyzed_lines(&self, t: &AnalysisTrack<'_>) -> DatabaseResult<HashSet<usize>> {
        let mut stmt = self.connection.prepare(
            "SELECT ordinal FROM story_analysis_lines WHERE series_stable_id=?1 AND season_number=?2
             AND episode_number=?3 AND version_key=?4 AND content_hash=?5"
        ).map_err(|e| map_read_error("prepare analysis receipts",e))?;
        let rows = stmt
            .query_map(
                params![t.series, t.season, t.episode, t.version, t.hash],
                |r| r.get(0),
            )
            .map_err(|e| map_read_error("read analysis receipts", e))?;
        rows.collect::<rusqlite::Result<_>>()
            .map_err(|e| map_read_error("parse analysis receipts", e))
    }

    pub(super) fn mark_analysis(
        &self,
        t: &AnalysisTrack<'_>,
        lines: &[usize],
    ) -> DatabaseResult<()> {
        if lines.contains(&0) {
            self.discard_backfill(t.series, Some((t.season, t.episode)), Some(t.version))?;
        }
        let mut stmt = self
            .connection
            .prepare(
                "INSERT INTO story_analysis_lines
            (series_stable_id,season_number,episode_number,version_key,content_hash,ordinal)
            VALUES(?1,?2,?3,?4,?5,?6)",
            )
            .map_err(|e| map_write_error("prepare analysis receipt", e))?;
        for n in lines {
            stmt.execute(params![t.series, t.season, t.episode, t.version, t.hash, n])
                .map_err(|e| map_write_error("record analysis receipt", e))?;
        }
        Ok(())
    }
}

impl Database {
    /// Atomically store a verified watched batch, or supplement the relations
    /// of a legacy full import without rewriting any of its existing assets.
    pub fn record_analysis(
        &mut self,
        t: &AnalysisTrack<'_>,
        lines: &[usize],
        claims: &[StoryClaimInput],
    ) -> DatabaseResult<Option<StoryMemoryWriteSummary>> {
        let invalid = || DatabaseError::invalid_input("无法核验剧情分析范围");
        if lines.is_empty()
            || t.series.is_empty()
            || t.version.is_empty()
            || t.hash.is_empty()
            || claims.iter().any(|c| {
                (c.revealed_season, c.revealed_episode) != (t.season, t.episode)
                    || c.evidence.is_empty()
                    || c.evidence.iter().any(|e| {
                        (e.season, e.episode) != (t.season, t.episode)
                            || e.media_type != "subtitle"
                            || e.end_ms.is_none_or(|end| end > c.revealed_ms)
                    })
            })
        {
            return Err(invalid());
        }
        self.transaction(|repo| {
            let done = repo.analyzed_lines(t)?;
            if done.contains(&0) || lines.iter().any(|n| done.contains(n)) {
                return Ok(None);
            }
            if lines.contains(&0) {
                if lines != [0] || claims.iter().any(|c| c.kind != "relation") {
                    return Err(invalid());
                }
                let json:String=repo.connection.query_row(
                    "SELECT cues_json FROM subtitle_assets WHERE series_stable_id=?1 AND season_number=?2 AND episode_number=?3
                     AND version_key=?4 AND content_hash=?5 AND analyzed_ms IS NOT NULL",
                    params![t.series,t.season,t.episode,t.version,t.hash], |r|r.get(0)
                ).optional().map_err(|e|map_read_error("verify legacy analysis",e))?.ok_or_else(invalid)?;
                let cues:Vec<SubtitleCueInput>=serde_json::from_str(&json).map_err(|_|invalid())?;
                if cues.is_empty() || claims.iter().flat_map(|c| &c.evidence).any(|e|
                    !cues.iter().any(|q|q.start_ms==e.start_ms && Some(q.end_ms)==e.end_ms &&
                        Some(q.text.as_str())==e.quote.as_deref())) {
                    return Err(invalid());
                }
            }
            let summary = if claims.is_empty() {
                StoryMemoryWriteSummary::default()
            } else {
                repo.record_story_memory(t.series, &[], claims)?
            };
            repo.mark_analysis(t, lines)?;
            Ok(Some(summary))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drafts_survive_reopen_are_scoped_and_clear_with_memory() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("story.db");
        let t = AnalysisTrack {
            series: "s:%",
            season: 1,
            episode: 2,
            version: "v",
            hash: "h",
        };
        let other = AnalysisTrack { episode: 20, ..t };
        {
            let db = Database::open(&file).unwrap();
            for x in [&t, &other] {
                db.repository()
                    .put_backfill_part(x, "model", 1, "{}")
                    .unwrap();
            }
        }
        let mut db = Database::open(&file).unwrap();
        assert_eq!(
            db.repository()
                .backfill_part(&t, "model", 1)
                .unwrap()
                .as_deref(),
            Some("{}")
        );
        assert!(db.repository().analyzed_lines(&t).unwrap().is_empty());
        assert!(db
            .repository()
            .backfill_part(&t, "other", 1)
            .unwrap()
            .is_none());
        assert!(db
            .repository()
            .backfill_part(
                &AnalysisTrack {
                    hash: "changed",
                    ..t
                },
                "model",
                1
            )
            .unwrap()
            .is_none());
        db.clear_story_memory(t.series, Some((1, 2))).unwrap();
        assert!(!db
            .repository()
            .backfill_pending(t.series, (1, 2), "v")
            .unwrap());
        assert!(db
            .repository()
            .backfill_pending(t.series, (1, 20), "v")
            .unwrap());
        db.clear_story_memory(t.series, None).unwrap();
        assert!(!db
            .repository()
            .backfill_pending(t.series, (1, 20), "v")
            .unwrap());
    }

    #[test]
    fn legacy_track_can_add_relations_once_without_replacing_originals() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection.execute_batch("DROP TABLE story_analysis_lines;
            DELETE FROM schema_migrations WHERE version=12;
            INSERT INTO subtitle_assets VALUES('s',1,1,'v','sidecar','h',
            json_array(json_object('cue_index',0,'start_ms',1000,'end_ms',2000,'text','阿月和小阳是同学')),'original',123);
            INSERT INTO story_claims(series_stable_id,kind,epistemic,status,title,summary,dedupe_key,revealed_season,revealed_episode,revealed_ms,source_agent,created_at_ms,updated_at_ms)
                VALUES('s','event','observed','confirmed','旧标题','人工校对','preserve',1,1,1500,'user',1,1);").unwrap();
        db.migrate().unwrap();
        let t = AnalysisTrack {
            series: "s",
            season: 1,
            episode: 1,
            version: "v",
            hash: "h",
        };
        let mut relation = StoryClaimInput {
            kind: "relation".into(),
            epistemic: "inferred".into(),
            status: "active".into(),
            subject_name: Some("阿月".into()),
            object_name: Some("小阳".into()),
            predicate: Some("同学".into()),
            title: "同学".into(),
            summary: "阿月和小阳是同学".into(),
            revealed_season: 1,
            revealed_episode: 1,
            revealed_ms: 2000,
            occurred_season: None,
            occurred_episode: None,
            occurred_ms: None,
            confidence: 0.5,
            source_agent: "subtitle-import".into(),
            evidence: vec![StoryEvidenceInput {
                season: 1,
                episode: 1,
                start_ms: 1000,
                end_ms: Some(2000),
                quote: Some("阿月和小阳是同学".into()),
                media_type: "subtitle".into(),
            }],
        };
        let supplement = |db: &mut Database, c: &StoryClaimInput| {
            db.record_analysis(&t, &[0], std::slice::from_ref(c))
        };
        assert!(db
            .record_analysis(&AnalysisTrack { hash: "wrong", ..t }, &[0], &[])
            .is_err());
        relation.evidence[0].start_ms = 900;
        assert!(supplement(&mut db, &relation).is_err());
        relation.evidence[0].start_ms = 1000;
        relation.kind = "event".into();
        assert!(supplement(&mut db, &relation).is_err());
        relation.kind = "relation".into();
        assert_eq!(
            supplement(&mut db, &relation)
                .unwrap()
                .unwrap()
                .claims_upserted,
            1
        );
        assert!(supplement(&mut db, &relation).unwrap().is_none());
        let snapshot = db
            .repository()
            .load_story_archive("s", StorySpoilerScope::FullSeries)
            .unwrap();
        assert_eq!(snapshot.claims.len(), 2);
        assert!(snapshot
            .claims
            .iter()
            .any(|c| c.summary == "人工校对" && c.is_user_confirmed()));
        let original: bool = db
            .connection
            .query_row(
                "SELECT model='original' AND analyzed_ms=123 FROM subtitle_assets",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(original);
        db.clear_story_memory("s", Some((1, 1))).unwrap();
        assert!(db.repository().analyzed_lines(&t).unwrap().is_empty());
    }

    #[test]
    fn partial_analysis_survives_migration_without_claiming_full_import() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection
            .execute_batch(
                "DROP TABLE story_analysis_lines; DELETE FROM schema_migrations WHERE version=12;",
            )
            .unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        let t = AnalysisTrack {
            series: "a",
            season: 1,
            episode: 1,
            version: "v",
            hash: "h",
        };
        assert!(db.record_analysis(&t, &[0], &[]).is_err());
        assert!(db.record_analysis(&t, &[2, 2], &[]).is_err());
        assert!(db.repository().analyzed_lines(&t).unwrap().is_empty());
        assert!(db.record_analysis(&t, &[2, 4], &[]).unwrap().is_some());
        assert!(db.record_analysis(&t, &[2, 4], &[]).unwrap().is_none());
        assert!(db
            .repository()
            .analyzed_lines(&AnalysisTrack { hash: "other", ..t })
            .unwrap()
            .is_empty());
        assert_eq!(
            db.repository().subtitle_status("a", 1, 1, "v").unwrap(),
            None
        );
        db.clear_story_memory("a", Some((1, 1))).unwrap();
        assert!(db.repository().analyzed_lines(&t).unwrap().is_empty());
    }
}
