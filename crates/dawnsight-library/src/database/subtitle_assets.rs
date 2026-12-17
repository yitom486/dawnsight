//! Durable subtitle versions and the analysis receipt commit with the claims
//! and the active FTS projection. Never mark an incomplete episode as done.
use super::*;

pub struct SubtitleImport<'a> {
    pub series: &'a str,
    pub season: u32,
    pub episode: u32,
    pub version: &'a str,
    pub choice: &'a str,
    pub hash: &'a str,
    pub cues: &'a [SubtitleCueInput],
    /// None explicitly stores the transcript only, without an analysis receipt.
    pub model: Option<&'a str>,
    pub claims: &'a [StoryClaimInput],
}

#[derive(Debug)]
pub struct SavedSubtitle {
    pub season: u32,
    pub episode: u32,
    pub version: String,
    pub choice: String,
    pub hash: String,
    pub analyzed: bool,
    pub lines: usize,
}

impl Repository<'_> {
    pub fn subtitle_status(
        &self,
        series: &str,
        season: u32,
        episode: u32,
        version: &str,
    ) -> DatabaseResult<Option<bool>> {
        self.connection
            .query_row(
                "SELECT analyzed_ms IS NOT NULL FROM subtitle_assets WHERE series_stable_id=?1
             AND season_number=?2 AND episode_number=?3 AND version_key=?4",
                params![series, season, episode, version],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| map_read_error("read subtitle analysis receipt", e))
    }

    pub fn saved_subtitle_hash(
        &self,
        series: &str,
        season: u32,
        episode: u32,
        version: &str,
    ) -> DatabaseResult<Option<String>> {
        self.connection
            .query_row(
                "SELECT content_hash FROM subtitle_assets WHERE series_stable_id=?1
             AND season_number=?2 AND episode_number=?3 AND version_key=?4",
                params![series, season, episode, version],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| map_read_error("read saved subtitle hash", e))
    }

    // The active FTS source may change on library refresh or player track switch.
    // Keep the user's explicit versions and apply the episode ceiling in SQL.
    pub fn earlier_subtitles(
        &self,
        series: &str,
        current: (u32, u32),
    ) -> DatabaseResult<Vec<SavedSubtitle>> {
        let mut stmt = self.connection.prepare(
            "SELECT season_number,episode_number,version_key,choice_id,content_hash,analyzed_ms IS NOT NULL,json_array_length(cues_json)
             FROM subtitle_assets WHERE series_stable_id=?1 AND season_number>0 AND episode_number>0
             AND (season_number,episode_number)<(?2,?3) ORDER BY season_number,episode_number,version_key"
        ).map_err(|e| map_read_error("prepare saved subtitles",e))?;
        let result = stmt
            .query_map(params![series, current.0, current.1], |row| {
                Ok(SavedSubtitle {
                    season: row.get(0)?,
                    episode: row.get(1)?,
                    version: row.get(2)?,
                    choice: row.get(3)?,
                    hash: row.get(4)?,
                    analyzed: row.get(5)?,
                    lines: row.get(6)?,
                })
            })
            .map_err(|e| map_read_error("read saved subtitles", e))?;
        result
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| map_read_error("parse saved subtitles", e))
    }

    pub fn saved_cues(
        &self,
        series: &str,
        asset: &SavedSubtitle,
    ) -> DatabaseResult<Vec<SubtitleCueInput>> {
        let json: String = self
            .connection
            .query_row(
                "SELECT cues_json FROM subtitle_assets WHERE series_stable_id=?1
             AND season_number=?2 AND episode_number=?3 AND version_key=?4 AND content_hash=?5",
                params![
                    series,
                    asset.season,
                    asset.episode,
                    asset.version,
                    asset.hash
                ],
                |row| row.get(0),
            )
            .map_err(|e| map_read_error("read saved cues", e))?;
        serde_json::from_str(&json)
            .map_err(|_| DatabaseError::invalid_input("已存字幕损坏，请检查原字幕"))
    }
}

impl Database {
    pub fn import_subtitle_memory(
        &mut self,
        input: SubtitleImport<'_>,
    ) -> DatabaseResult<Option<StoryMemoryWriteSummary>> {
        let SubtitleImport {
            series,
            season,
            episode,
            version,
            choice,
            hash,
            cues,
            model,
            claims,
        } = input;
        if cues.is_empty()
            || (model.is_some() && claims.is_empty())
            || (model.is_none() && !claims.is_empty())
            || model.is_some_and(|name| name.trim().is_empty())
            || series.trim().is_empty()
            || hash.is_empty()
            || choice.is_empty()
            || cues
                .iter()
                .any(|c| c.text.trim().is_empty() || c.end_ms <= c.start_ms)
            || cues
                .windows(2)
                .any(|pair| pair[0].start_ms > pair[1].start_ms)
            || version.is_empty()
            || claims.iter().any(|c| {
                (c.revealed_season, c.revealed_episode) != (season, episode)
                    || c.evidence.is_empty()
                    || c.evidence.iter().any(|ev| {
                        (ev.season, ev.episode) != (season, episode)
                            || ev.media_type != "subtitle"
                            || !cues.iter().any(|cue| {
                                cue.start_ms == ev.start_ms
                                    && Some(cue.end_ms) == ev.end_ms
                                    && Some(cue.text.as_str()) == ev.quote.as_deref()
                            })
                    })
            })
        {
            return Err(DatabaseError::invalid_input("无法核验本集字幕和剧情证据"));
        }
        let json = serde_json::to_string(cues)
            .map_err(|_| DatabaseError::invalid_input("无法保存本集字幕"))?;
        self.transaction(|repo| {
            let existing = repo.subtitle_status(series, season, episode, version)?;
            if existing.is_some_and(|analyzed| analyzed || model.is_none()) {
                return Ok(None);
            }
            let changed = repo.connection.execute(
                "INSERT INTO subtitle_assets(series_stable_id,season_number,episode_number,version_key,
                 choice_id,content_hash,cues_json,model,analyzed_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
                 ON CONFLICT(series_stable_id,season_number,episode_number,version_key)
                 DO UPDATE SET model=excluded.model,analyzed_ms=excluded.analyzed_ms
                 WHERE choice_id=excluded.choice_id AND content_hash=excluded.content_hash AND cues_json=excluded.cues_json",
                params![series, season, episode, version, choice, hash, json, model.unwrap_or(""), model.map(|_| now_ms())],
            ).map_err(|e| map_write_error("save subtitle version", e))?;
            if changed != 1 {
                return Err(DatabaseError::invalid_input("字幕内容已变化，请重新选择字幕"));
            }
            repo.replace_episode_subtitle_index(series, season, episode, choice, hash, cues)?;
            if model.is_some() {
                let summary = repo.record_story_memory(series, &[], claims)?;
                repo.mark_analysis(&AnalysisTrack {series, season, episode, version, hash}, &[0])?;
                Ok(Some(summary))
            } else {
                Ok(Some(StoryMemoryWriteSummary::default()))
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_is_atomic_versioned_and_does_not_grant_watch_credit() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection
            .execute_batch(
                "DROP TABLE subtitle_assets; DROP TABLE story_analysis_lines; DELETE FROM schema_migrations WHERE version>=11;",
            )
            .unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        let mut claim = StoryClaimInput {
            kind: "invalid".into(),
            epistemic: "inferred".into(),
            status: "active".into(),
            subject_name: None,
            object_name: None,
            predicate: None,
            title: "车票".into(),
            summary: "出现车票".into(),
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
                quote: Some("车票".into()),
                media_type: "subtitle".into(),
            }],
        };
        let cues = [SubtitleCueInput {
            cue_index: 0,
            start_ms: 1000,
            end_ms: 2000,
            text: "车票".into(),
        }];
        let save = |db: &mut Database, c: &StoryClaimInput, v: &str| {
            db.import_subtitle_memory(SubtitleImport {
                series: "s",
                season: 1,
                episode: 1,
                version: v,
                choice: v,
                hash: v,
                cues: &cues,
                model: Some("small"),
                claims: std::slice::from_ref(c),
            })
        };
        assert!(save(&mut db, &claim, "a").is_err());
        assert_eq!(
            db.repository().subtitle_status("s", 1, 1, "a").unwrap(),
            None
        );
        assert!(db
            .repository()
            .get_subtitle_index_source("s", 1, 1)
            .unwrap()
            .is_none());
        let local = |db: &mut Database| {
            db.import_subtitle_memory(SubtitleImport {
                series: "s",
                season: 1,
                episode: 1,
                version: "a",
                choice: "a",
                hash: "a",
                cues: &cues,
                model: None,
                claims: &[],
            })
        };
        assert_eq!(local(&mut db).unwrap().unwrap().claims_upserted, 0);
        assert!(local(&mut db).unwrap().is_none());
        assert!(save(&mut db, &claim, "a").is_err());
        let repo = db.repository();
        assert!(repo.earlier_subtitles("s", (1, 1)).unwrap().is_empty());
        assert!(repo.earlier_subtitles("other", (2, 1)).unwrap().is_empty());
        let versions = repo.earlier_subtitles("s", (1, 2)).unwrap();
        assert!(!versions[0].analyzed);
        assert_eq!(versions[0].lines, 1);
        assert_eq!(
            repo.saved_subtitle_hash("s", 1, 1, "a").unwrap().as_deref(),
            Some("a")
        );
        assert_eq!(repo.saved_cues("s", &versions[0]).unwrap(), cues);
        assert!(repo.saved_cues("other", &versions[0]).is_err());
        claim.kind = "event".into();
        assert_eq!(
            save(&mut db, &claim, "a").unwrap().unwrap().claims_upserted,
            1
        );
        assert!(save(&mut db, &claim, "a").unwrap().is_none());
        assert!(local(&mut db).unwrap().is_none());
        save(&mut db, &claim, "b").unwrap();
        assert_eq!(
            db.repository()
                .earlier_subtitles("s", (2, 1))
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            db.repository().subtitle_status("s", 1, 1, "a").unwrap(),
            Some(true)
        );
        assert_eq!(
            db.repository().subtitle_status("s", 1, 1, "b").unwrap(),
            Some(true)
        );
        assert!(db.watched("s").unwrap().intervals().is_empty());
        claim.evidence[0].episode = 7;
        assert!(save(&mut db, &claim, "c").is_err());
        db.clear_story_memory("s", Some((1, 1))).unwrap();
        assert_eq!(
            db.repository().subtitle_status("s", 1, 1, "a").unwrap(),
            Some(false)
        );
        assert_eq!(
            db.connection
                .query_row("SELECT COUNT(*) FROM subtitle_assets", [], |r| r
                    .get::<_, usize>(0))
                .unwrap(),
            2
        );
    }
}
