//! Immutable user-saved research reports. Kept out of both the playback
//! database (including its schema migrations) and the disposable scan cache.
use super::{DatabaseError, DatabaseErrorCode, DatabaseResult};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct ReportArchive(Connection);

#[derive(serde::Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ReportVersion {
    pub id: i64,
    pub saved_ms: i64,
    pub title: String,
}

fn failure(e: rusqlite::Error) -> DatabaseError {
    DatabaseError::sqlite(
        DatabaseErrorCode::QueryFailed,
        "无法读写本机报告",
        "report archive",
        e,
    )
}

impl ReportArchive {
    pub fn open(path: &Path) -> DatabaseResult<Self> {
        let db = Connection::open(path).map_err(failure)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS reports_v1(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            media TEXT NOT NULL CHECK(length(media)=64),
            saved_ms INTEGER NOT NULL,
            title TEXT NOT NULL,
            document BLOB NOT NULL CHECK(length(document) BETWEEN 1 AND 50331648)
        );
        CREATE INDEX IF NOT EXISTS reports_by_media ON reports_v1(media,id DESC);",
        )
        .map_err(failure)?;
        Ok(Self(db))
    }
    pub fn save(
        &self,
        media: &str,
        title: &str,
        saved_ms: i64,
        bytes: &[u8],
    ) -> DatabaseResult<i64> {
        self.0
            .execute(
                "INSERT INTO reports_v1(media,title,saved_ms,document) VALUES(?1,?2,?3,?4)",
                params![media, title, saved_ms, bytes],
            )
            .map_err(failure)?;
        Ok(self.0.last_insert_rowid())
    }
    pub fn versions(&self, media: &str) -> DatabaseResult<Vec<ReportVersion>> {
        let mut query = self
            .0
            .prepare("SELECT id,saved_ms,title FROM reports_v1 WHERE media=?1 ORDER BY id DESC")
            .map_err(failure)?;
        let rows = query
            .query_map([media], |r| {
                Ok(ReportVersion {
                    id: r.get(0)?,
                    saved_ms: r.get(1)?,
                    title: r.get(2)?,
                })
            })
            .map_err(failure)?;
        rows.collect::<rusqlite::Result<_>>().map_err(failure)
    }
    pub fn load(&self, media: &str, id: i64) -> DatabaseResult<Option<Vec<u8>>> {
        self.0
            .query_row(
                "SELECT document FROM reports_v1 WHERE media=?1 AND id=?2",
                params![media, id],
                |r| r.get(0),
            )
            .optional()
            .map_err(failure)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saved_versions_survive_reopen_and_are_scoped_to_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("reports.sqlite3");
        let key = "a".repeat(64);
        let db = ReportArchive::open(&path).unwrap();
        let first = db.save(&key, "标题", 10, b"original").unwrap();
        let second = db.save(&key, "标题", 10, b"extended").unwrap();
        assert!(db.save(&key, "empty", 20, &[]).is_err());
        drop(db);
        let db = ReportArchive::open(&path).unwrap();
        let versions = db.versions(&key).unwrap();
        assert_eq!(
            versions.iter().map(|v| v.id).collect::<Vec<_>>(),
            [second, first]
        );
        assert_eq!(db.load(&key, first).unwrap().unwrap(), b"original");
        assert_eq!(db.load(&key, second).unwrap().unwrap(), b"extended");
        assert!(db.load(&"b".repeat(64), first).unwrap().is_none());
        assert!(db.versions(&"b".repeat(64)).unwrap().is_empty());
    }
}
