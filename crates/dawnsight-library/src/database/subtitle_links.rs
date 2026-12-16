//! Only the names and cited titles necessary for an explicit shelf query.
//! Never import summaries, cast stubs or undated alias relationships.
use super::*;

#[derive(Default, Debug, PartialEq, Eq, serde::Serialize)]
pub struct SubtitleLinks {
    pub names: Vec<SubtitleName>,
    pub titles: Vec<SubtitleTitle>,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct SubtitleName {
    pub owner: i64,
    pub name: String,
    pub first: (u32, u32),
    pub revealed: (u32, u32),
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct SubtitleTitle {
    pub id: i64,
    pub title: String,
    pub confirmed: bool,
    pub revealed: (u32, u32),
    pub lines: Vec<SubtitleCitation>,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct SubtitleCitation {
    pub episode: (u32, u32),
    pub start_ms: u64,
    pub end_ms: u64,
    pub quote: String,
}

impl Repository<'_> {
    pub fn earlier_subtitle_links(
        &self,
        series: &str,
        current: (u32, u32),
    ) -> DatabaseResult<SubtitleLinks> {
        let mut names=self.connection.prepare(
            "WITH people AS (
                SELECT id,display_name,first_seen_season AS s,first_seen_episode AS e
                FROM story_entities WHERE series_stable_id=?1 AND kind='character'
                AND first_seen_season>0 AND first_seen_episode>0 AND (first_seen_season,first_seen_episode)<(?2,?3)
            )
            SELECT id,display_name,s,e,s,e FROM people
            UNION ALL
            SELECT p.id,a.alias,p.s,p.e,a.revealed_season,a.revealed_episode
            FROM people p JOIN story_entity_aliases a ON a.entity_id=p.id
            WHERE a.series_stable_id=?1 AND a.revealed_season>0 AND a.revealed_episode>0
              AND (a.revealed_season,a.revealed_episode)<(?2,?3)
            ORDER BY 1,2,5,6"
        ).map_err(|e|map_read_error("prepare earlier names",e))?;
        let names = names
            .query_map(params![series, current.0, current.1], |r| {
                Ok(SubtitleName {
                    owner: r.get(0)?,
                    name: r.get(1)?,
                    first: (r.get(2)?, r.get(3)?),
                    revealed: (r.get(4)?, r.get(5)?),
                })
            })
            .and_then(|rows| rows.collect::<rusqlite::Result<Vec<_>>>())
            .map_err(|e| map_read_error("earlier names", e))?;

        // A hidden or incomplete second reference invalidates the whole title.
        // A row-level filter here would expose claims with partial evidence.
        let mut stmt = self
            .connection
            .prepare(
                "SELECT c.id,c.title,c.status='confirmed' AND c.source_agent='user',
                    c.revealed_season,c.revealed_episode,
                    v.season_number,v.episode_number,v.start_ms,v.end_ms,v.quote
             FROM story_claims c JOIN story_evidence v ON v.claim_id=c.id
             WHERE c.series_stable_id=?1 AND c.status IN ('active','confirmed','resolved')
               AND c.revealed_season>0 AND c.revealed_episode>0
               AND (c.revealed_season,c.revealed_episode)<(?2,?3)
               AND NOT EXISTS (
                    SELECT 1 FROM story_evidence x WHERE x.claim_id=c.id AND (
                       x.media_type!='subtitle' OR x.season_number=0 OR x.episode_number=0
                       OR x.end_ms IS NULL OR x.end_ms<=x.start_ms OR COALESCE(TRIM(x.quote),'')=''
                       OR (x.season_number,x.episode_number,x.end_ms)>
                          (c.revealed_season,c.revealed_episode,c.revealed_ms)))
             ORDER BY c.id,v.id",
            )
            .map_err(|e| map_read_error("prepare earlier citations", e))?;
        let rows = stmt
            .query_map(params![series, current.0, current.1], |r| {
                Ok((
                    SubtitleTitle {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        confirmed: r.get(2)?,
                        revealed: (r.get(3)?, r.get(4)?),
                        lines: vec![],
                    },
                    SubtitleCitation {
                        episode: (r.get(5)?, r.get(6)?),
                        start_ms: r.get(7)?,
                        end_ms: r.get(8)?,
                        quote: r.get(9)?,
                    },
                ))
            })
            .map_err(|e| map_read_error("read earlier citations", e))?;
        let mut titles = Vec::<SubtitleTitle>::new();
        for row in rows {
            let (mut title, line) =
                row.map_err(|e| map_read_error("parse earlier citations", e))?;
            if let Some(last) = titles.last_mut().filter(|t| t.id == title.id) {
                last.lines.push(line);
            } else {
                title.lines.push(line);
                titles.push(title);
            }
        }
        Ok(SubtitleLinks { names, titles })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subtitle_links_hide_undated_late_disputed_and_partially_unsafe_sources() {
        let db = Database::open_in_memory().unwrap();
        db.connection.execute_batch("
            INSERT INTO story_entities (series_stable_id,kind,canonical_key,display_name,first_seen_season,first_seen_episode,source,created_at_ms,updated_at_ms)
              VALUES ('s','character','周禾','周禾',1,1,'chapter',1,1);
            INSERT INTO story_entity_aliases(series_stable_id,entity_id,alias,alias_key,revealed_season,revealed_episode,source,created_at_ms)
              VALUES ('s',1,'阿禾','阿禾',1,2,'chapter',1),('s',1,'队长','队长',1,3,'chapter',1),('s',1,'旧名','旧名',NULL,NULL,'chapter',1);
            INSERT INTO story_claims(series_stable_id,kind,epistemic,status,title,summary,dedupe_key,revealed_season,revealed_episode,revealed_ms,source_agent,created_at_ms,updated_at_ms)
              VALUES ('s','event','inferred','active','寄信','证词','key',1,2,2000,'subtitle-import',1,1);
            INSERT INTO story_evidence(claim_id,season_number,episode_number,start_ms,end_ms,quote,created_at_ms)
              VALUES (1,1,1,100,200,'谁的信',1),(1,1,2,800,2000,'我寄的',1);
        ").unwrap();
        let read = |episode| {
            db.repository()
                .earlier_subtitle_links("s", (1, episode))
                .unwrap()
        };
        assert_eq!(read(2).names.len(), 1);
        assert!(read(2).titles.is_empty());
        assert_eq!(read(3).names.len(), 2);
        assert_eq!(read(3).titles[0].lines.len(), 2);
        assert_eq!(
            db.repository()
                .earlier_subtitle_links("other", (1, 4))
                .unwrap(),
            SubtitleLinks::default()
        );
        db.connection
            .execute(
                "UPDATE story_evidence SET end_ms=2001 WHERE episode_number=2",
                [],
            )
            .unwrap();
        assert!(read(3).titles.is_empty());
        db.connection.execute_batch("UPDATE story_evidence SET end_ms=2000 WHERE episode_number=2; UPDATE story_claims SET status='disputed';").unwrap();
        assert!(read(3).titles.is_empty());
        db.connection
            .execute(
                "UPDATE story_claims SET status='confirmed',source_agent='user',title='寄包裹'",
                [],
            )
            .unwrap();
        let item = &read(3).titles[0];
        assert!(item.confirmed);
        assert_eq!(item.title, "寄包裹");
    }
}
