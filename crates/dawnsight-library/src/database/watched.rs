//! Per-revision half-open intervals. Replays never grant normal viewing credit.
use super::{
    map_read_error, map_write_error, require_text, Database, DatabaseError, DatabaseResult,
};
use rusqlite::params;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WatchCoverage(Vec<(u64, u64)>);

impl WatchCoverage {
    pub fn covers(&self, start: u64, end: u64) -> bool {
        let i = self.0.partition_point(|&(left, _)| left <= start);
        start < end && i > 0 && self.0[i - 1].1 >= end
    }

    pub fn contains(&self, at: u64) -> bool {
        self.covers(at, at.saturating_add(1))
    }

    /// Narrow existing viewing proof to a half-open window. Never bridge
    /// gaps, grant credit for a partial cue or change the persisted history.
    pub fn within(mut self, start: u64, end: u64) -> Self {
        self.0.retain_mut(|(a, b)| {
            *a = (*a).max(start);
            *b = (*b).min(end);
            *a < *b
        });
        self
    }

    pub fn intervals(&self) -> &[(u64, u64)] {
        &self.0
    }
}

impl Database {
    /// Merge only overlapping or exactly adjacent observations. The read,
    /// replacement and the whole batch are atomic, including after retries.
    pub fn record_playback<'a>(
        &mut self,
        spans: impl IntoIterator<Item = (&'a str, bool, u64, u64)>,
    ) -> DatabaseResult<()> {
        self.transaction(|repo| {
            let conn = repo.connection;
            for (key, replay, start, end) in spans {
                require_text(key, "观看记录缺少媒体标识")?;
                if start >= end || end > i64::MAX as u64 {
                    return Err(DatabaseError::invalid_input("观看区间无效"));
                }
                let bounds: (u64, u64) = conn.query_row(
                    "SELECT MIN(?3, COALESCE(MIN(start_ms), ?3)), MAX(?4, COALESCE(MAX(end_ms), ?4))
                     FROM watched_ranges WHERE media_key=?1 AND replay=?2 AND start_ms<=?4 AND end_ms>=?3",
                    params![key, replay, start, end], |r| Ok((r.get(0)?, r.get(1)?))
                ).map_err(|e| map_read_error("read watch bounds", e))?;
                conn.execute(
                    "DELETE FROM watched_ranges WHERE media_key=?1 AND replay=?2 AND start_ms<=?4 AND end_ms>=?3",
                    params![key, replay, start, end]
                ).map_err(|e| map_write_error("merge watched ranges", e))?;
                conn.execute(
                    "INSERT INTO watched_ranges (media_key,replay,start_ms,end_ms) VALUES (?1,?2,?3,?4)",
                    params![key, replay, bounds.0, bounds.1]
                ).map_err(|e| map_write_error("record watched range", e))?;
            }
            Ok(())
        })
    }

    pub fn watched(&self, key: &str) -> DatabaseResult<WatchCoverage> {
        require_text(key, "观看记录缺少媒体标识")?;
        let mut stmt = self.connection.prepare_cached(
            "SELECT start_ms,end_ms FROM watched_ranges WHERE media_key=?1 AND replay=0 ORDER BY start_ms"
        ).map_err(|e| map_read_error("prepare watch coverage", e))?;
        let rows = stmt
            .query_map([key], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| map_read_error("query watch coverage", e))?;
        rows.collect::<Result<_, _>>()
            .map(WatchCoverage)
            .map_err(|e| map_read_error("read watch coverage", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrowing_a_window_preserves_holes_and_rejects_crossing_cues() {
        let ranges = WatchCoverage(vec![(0, 20), (21, 50), (60, 90)]).within(10, 40);
        assert_eq!(ranges.intervals(), [(10, 20), (21, 40)]);
        assert!(!ranges.covers(9, 20));
        assert!(!ranges.covers(10, 21));
        assert!(!ranges.covers(21, 41));
        assert!(ranges.covers(21, 40));
        assert!(ranges.within(30, 29).intervals().is_empty());
    }

    #[test]
    fn merge_adjacent_reverse_rewatch_excludes_replay_and_preserves_one_ms_hole() {
        let mut db = Database::open_in_memory().unwrap();
        db.record_playback([
            ("a", false, 50, 70),
            ("a", false, 20, 30),
            ("a", false, 30, 51),
            ("a", false, 71, 80),
            ("a", true, 0, 100),
            ("b", false, 0, 100),
        ])
        .unwrap();
        db.record_playback([("a", false, 25, 45)]).unwrap();
        let coverage = db.watched("a").unwrap();
        assert_eq!(coverage.intervals(), [(20, 70), (71, 80)]);
        assert!(coverage.covers(20, 70));
        assert!(!coverage.covers(20, 71));
        assert!(!coverage.contains(70));
        assert!(!coverage.covers(30, 30));
        assert!(!coverage.covers(0, 20));
        assert!(db.watched("b").unwrap().contains(70));
        assert!(db.watched("other").unwrap().intervals().is_empty());
        assert!(db
            .record_playback([("a", false, 0, 100), ("a", false, 90, 90)])
            .is_err());
        assert_eq!(db.watched("a").unwrap(), coverage);
    }

    #[test]
    fn migrate_v8_preserves_episode_resume_and_creates_no_watch_credit() {
        let mut db = Database::open_in_memory().unwrap();
        db.connection.execute_batch("DROP TABLE story_character_knowledge; DROP TABLE watched_ranges;
            DELETE FROM schema_migrations WHERE version>=9;
            INSERT INTO series(id,stable_id,title,source,created_at_ms,updated_at_ms)
            VALUES (1,'series','title','local',1,1);
            INSERT INTO episodes(series_id,stable_id,title,source,watch_position_ms,created_at_ms,updated_at_ms)
            VALUES (1,'episode','ep','local',9000,1,1);").unwrap();
        db.migrate().unwrap();
        db.migrate().unwrap();
        assert_eq!(
            db.schema_version().unwrap(),
            super::super::CURRENT_SCHEMA_VERSION
        );
        assert!(db.watched("episode").unwrap().intervals().is_empty());
        assert_eq!(
            db.repository()
                .get_episode_by_identity("series", "episode")
                .unwrap()
                .unwrap()
                .watch_position_ms,
            9000
        );
    }
}
