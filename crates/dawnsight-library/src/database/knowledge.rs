//! A user-selected witness is independent of the claim's reveal and evidence.
//! Keep old attestations after corrections, but never attach them to a new fact.
use super::{
    map_read_error, map_write_error, require_text, Database, DatabaseError, DatabaseResult,
    StorySpoilerScope,
};
use rusqlite::params;

pub struct NewCharacterKnowledge<'a> {
    pub claim_id: i64,
    pub entity_id: i64,
    pub title: &'a str,
    pub summary: &'a str,
    pub predicate: Option<&'a str>,
    pub name: &'a str,
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub media_key: &'a str,
    pub choice_id: &'a str,
    pub quote: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CharacterKnowledge {
    pub id: i64,
    pub claim_id: i64,
    pub entity_id: i64,
    pub season: u32,
    pub episode: u32,
    pub start_ms: u64,
    pub end_ms: u64,
    pub media_key: String,
    pub choice_id: String,
    pub quote: String,
}

// Stable even if an unrelated property (e.g. confidence) is updated.
const FACT: &str = "json_array(c.kind,c.title,c.summary,c.predicate,c.subject_entity_id,c.object_entity_id,
    c.revealed_season,c.revealed_episode,c.revealed_ms,c.occurred_season,c.occurred_episode,c.occurred_ms)";
const VALID: &str = "c.series_stable_id=?1 AND e.series_stable_id=c.series_stable_id AND e.kind='character'
    AND c.status IN ('active','confirmed','resolved') AND (c.epistemic='observed' OR (c.status='confirmed' AND c.source_agent='user'))";

impl Database {
    /// Cross-check the displayed text, actor, series and complete normal
    /// playback in the same statement as the insert. Never overwrite a mark.
    pub fn add_character_knowledge(
        &self,
        series: &str,
        k: NewCharacterKnowledge<'_>,
    ) -> DatabaseResult<()> {
        require_text(k.quote, "请选择有效的台词")?;
        require_text(k.choice_id, "请选择本集文本字幕")?;
        if k.start_ms >= k.end_ms || k.end_ms > i64::MAX as u64 {
            return Err(DatabaseError::invalid_input("台词时间无效"));
        }
        let sql = format!(
            "INSERT INTO story_character_knowledge
            (claim_id,entity_id,fact,season,episode,start_ms,end_ms,media_key,choice_id,quote)
            SELECT c.id,e.id,{FACT},?8,?9,?10,?11,?12,?13,?14
            FROM story_claims c JOIN story_entities e ON e.id=?3
            WHERE {VALID} AND c.id=?2 AND c.title=?4 AND c.summary=?5 AND c.predicate IS ?6
              AND e.display_name=?7 AND EXISTS (
                SELECT 1 FROM watched_ranges WHERE media_key=?12 AND replay=0 AND start_ms<=?10 AND end_ms>=?11
              ) ON CONFLICT DO NOTHING");
        let n = self
            .connection
            .execute(
                &sql,
                params![
                    series,
                    k.claim_id,
                    k.entity_id,
                    k.title,
                    k.summary,
                    k.predicate,
                    k.name,
                    k.season,
                    k.episode,
                    k.start_ms,
                    k.end_ms,
                    k.media_key,
                    k.choice_id,
                    k.quote
                ],
            )
            .map_err(|e| map_write_error("record character knowledge", e))?;
        if n == 0 {
            return Err(DatabaseError::invalid_input(
                "标记已存在或剧情依据已变化，请刷新档案",
            ));
        }
        Ok(())
    }

    /// The desktop additionally checks visible parent records, media identity,
    /// and the live subtitle cue before projecting any fields to IPC.
    pub fn character_knowledge(
        &self,
        series: &str,
        scope: StorySpoilerScope,
    ) -> DatabaseResult<Vec<CharacterKnowledge>> {
        self.character_knowledge_matching(series, scope, |_, _, _| true)
    }

    /// Only collect witnesses relevant to this question. Labels are hints,
    /// not authorization: the caller must still verify each source and track.
    pub fn character_knowledge_matching(
        &self,
        series: &str,
        scope: StorySpoilerScope,
        include: impl Fn(i64, &str, &str) -> bool,
    ) -> DatabaseResult<Vec<CharacterKnowledge>> {
        let sql = format!(
            "SELECT k.id,k.claim_id,k.entity_id,k.season,k.episode,k.start_ms,k.end_ms,
            k.media_key,k.choice_id,k.quote,c.revealed_season,c.revealed_episode,c.revealed_ms,e.display_name,c.title
            FROM story_character_knowledge k JOIN story_claims c ON c.id=k.claim_id
            JOIN story_entities e ON e.id=k.entity_id
            WHERE {VALID} AND k.fact={FACT} AND EXISTS (
               SELECT 1 FROM watched_ranges WHERE media_key=k.media_key AND replay=0
                 AND start_ms<=k.start_ms AND end_ms>=k.end_ms
            ) ORDER BY k.season,k.episode,k.end_ms,k.id"
        );
        let mut stmt = self
            .connection
            .prepare(&sql)
            .map_err(|e| map_read_error("prepare character knowledge", e))?;
        let rows = stmt
            .query_map([series], |r| {
                let id = r.get(0)?;
                if !include(id, &r.get::<_, String>(13)?, &r.get::<_, String>(14)?) {
                    return Ok(None);
                }
                let k = CharacterKnowledge {
                    id,
                    claim_id: r.get(1)?,
                    entity_id: r.get(2)?,
                    season: r.get(3)?,
                    episode: r.get(4)?,
                    start_ms: r.get(5)?,
                    end_ms: r.get(6)?,
                    media_key: r.get(7)?,
                    choice_id: r.get(8)?,
                    quote: r.get(9)?,
                };
                Ok((scope.allows_moment(k.season, k.episode, k.end_ms)
                    && scope.allows_moment(r.get(10)?, r.get(11)?, r.get(12)?))
                .then_some(k))
            })
            .map_err(|e| map_read_error("query character knowledge", e))?;
        rows.filter_map(Result::transpose)
            .collect::<rusqlite::Result<_>>()
            .map_err(|e| map_read_error("read character knowledge", e))
    }

    pub fn remove_character_knowledge(&self, series: &str, id: i64) -> DatabaseResult<bool> {
        self.connection
            .execute(
                "DELETE FROM story_character_knowledge WHERE id=?2 AND claim_id IN
            (SELECT id FROM story_claims WHERE series_stable_id=?1)",
                params![series, id],
            )
            .map(|n| n == 1)
            .map_err(|e| map_write_error("remove character knowledge", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use StorySpoilerScope::*;
    fn seeded() -> Database {
        let mut db = Database::open_in_memory().unwrap();
        db.connection.execute_batch("
        DROP TABLE story_character_knowledge;
        DELETE FROM schema_migrations WHERE version>=10;
        INSERT INTO story_entities(id,series_stable_id,kind,canonical_key,display_name,source,created_at_ms,updated_at_ms)
        VALUES(1,'s','character','one','甲','user',1,1),(2,'s','character','two','乙','user',1,1),
              (3,'other','character','one','甲','user',1,1),(4,'s','place','three','家','user',1,1);
        INSERT INTO story_claims(id,series_stable_id,kind,epistemic,status,title,summary,dedupe_key,
            revealed_season,revealed_episode,revealed_ms,source_agent,created_at_ms,updated_at_ms)
        VALUES (1,'s','event','observed','active','事','实','k',1,1,100,'chat',1,1);").unwrap();
        db.record_playback([
            ("key", false, 0, 300),
            ("key", true, 300, 400),
            ("key", false, 400, 800),
        ])
        .unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        assert_eq!(db.schema_version().unwrap(), crate::CURRENT_SCHEMA_VERSION);
        assert!(db.character_knowledge("s", FullSeries).unwrap().is_empty());
        db
    }

    fn mark(id: i64, at: u64) -> NewCharacterKnowledge<'static> {
        NewCharacterKnowledge {
            claim_id: 1,
            entity_id: id,
            title: "事",
            summary: "实",
            predicate: None,
            name: match id {
                2 => "乙",
                4 => "家",
                _ => "甲",
            },
            season: 1,
            episode: 1,
            start_ms: at - 50,
            end_ms: at,
            media_key: "key",
            choice_id: "embedded:1",
            quote: "我知道了",
        }
    }

    #[test]
    fn independent_moments_require_both_reveal_and_complete_normal_playback() {
        let db = seeded();
        let visible = |ms| {
            db.character_knowledge(
                "s",
                UpToAnchor {
                    season: 1,
                    episode: 1,
                    position_ms: ms,
                },
            )
            .unwrap()
            .into_iter()
            .map(|k| (k.entity_id, k.end_ms))
            .collect::<Vec<_>>()
        };
        db.add_character_knowledge("s", mark(2, 500)).unwrap();
        db.add_character_knowledge("s", mark(1, 80)).unwrap();
        assert!(visible(99).is_empty());
        assert_eq!(visible(100), [(1, 80)]);
        assert_eq!(visible(499), [(1, 80)]);
        assert_eq!(visible(500), [(1, 80), (2, 500)]);
        for bad in [
            mark(1, 80),
            mark(3, 200),
            mark(4, 200),
            mark(1, 350),
            mark(1, 420),
        ] {
            assert!(db.add_character_knowledge("s", bad).is_err());
        }
        assert!(db
            .character_knowledge("other", FullSeries)
            .unwrap()
            .is_empty());
        assert!(!db.remove_character_knowledge("other", 1).unwrap());
        assert!(db.remove_character_knowledge("s", 1).unwrap());
        assert_eq!(visible(500), [(1, 80)]);
    }

    #[test]
    fn corrections_do_not_transfer_knowledge_and_deletion_cascades() {
        let mut db = seeded();
        db.add_character_knowledge("s", mark(1, 240)).unwrap();
        db.connection
            .execute("UPDATE story_claims SET summary='纠正'", [])
            .unwrap();
        assert!(db.character_knowledge("s", FullSeries).unwrap().is_empty());
        assert!(db.add_character_knowledge("s", mark(1, 500)).is_err());
        db.connection
            .execute(
                "UPDATE story_claims SET summary='实',epistemic='inferred'",
                [],
            )
            .unwrap();
        assert!(db.add_character_knowledge("s", mark(2, 500)).is_err());
        db.connection
            .execute("UPDATE story_claims SET status='confirmed'", [])
            .unwrap();
        // Older agents could persist self-confirmed guesses.
        assert!(db.add_character_knowledge("s", mark(2, 500)).is_err());
        db.connection
            .execute("UPDATE story_claims SET source_agent='user'", [])
            .unwrap();
        db.add_character_knowledge(
            "s",
            NewCharacterKnowledge {
                episode: 2,
                ..mark(2, 500)
            },
        )
        .unwrap();
        db.clear_story_memory("s", Some((1, 2))).unwrap();
        assert_eq!(db.character_knowledge("s", FullSeries).unwrap().len(), 1);
        db.user_delete_story_entity("s", 1).unwrap();
        assert!(db.character_knowledge("s", FullSeries).unwrap().is_empty());
    }
}
