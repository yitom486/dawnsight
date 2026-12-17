//! Opt-in derived data, outside the durable library. No paths, credentials,
//! subtitle bodies or JPEGs are required for lookup.
use super::{DatabaseError, DatabaseErrorCode, DatabaseResult};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;

pub struct ReportCache(Connection);

fn failed(error: rusqlite::Error) -> DatabaseError {
    DatabaseError::sqlite(
        DatabaseErrorCode::QueryFailed,
        "无法读写本机画面缓存",
        "report cache",
        error,
    )
}
impl ReportCache {
    pub fn open(path: &Path) -> DatabaseResult<Self> {
        let db = Connection::open(path).map_err(failed)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS report_cache(
            digest TEXT NOT NULL UNIQUE CHECK(length(digest)=64),
            payload BLOB NOT NULL CHECK(length(payload) BETWEEN 1 AND 524288)
        );",
        )
        .map_err(failed)?;
        Ok(Self(db))
    }
    pub fn get(&self, digest: &str) -> DatabaseResult<Option<Vec<u8>>> {
        self.0
            .query_row(
                "SELECT payload FROM report_cache WHERE digest=?1 AND length(payload)<=524288",
                [digest],
                |r| r.get(0),
            )
            .optional()
            .map_err(failed)
    }
    pub fn put(&mut self, digest: &str, payload: &[u8]) -> DatabaseResult<()> {
        self.store(digest, payload, 32)
    }
    pub fn put_part(&mut self, digest: &str, payload: &[u8]) -> DatabaseResult<()> {
        self.store(digest, payload, 256)
    }
    pub fn clear(&mut self) -> DatabaseResult<usize> {
        self.0
            .execute("DELETE FROM report_cache", [])
            .map_err(failed)
    }
    fn store(&mut self, digest: &str, payload: &[u8], limit: usize) -> DatabaseResult<()> {
        let tx = self.0.transaction().map_err(failed)?;
        tx.execute(
            "INSERT OR REPLACE INTO report_cache(digest,payload) VALUES (?1,?2)",
            params![digest, payload],
        )
        .map_err(failed)?;
        tx.execute("DELETE FROM report_cache WHERE rowid IN (SELECT rowid FROM report_cache ORDER BY rowid DESC LIMIT -1 OFFSET ?1)",[limit]).map_err(failed)?;
        tx.commit().map_err(failed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_cache_rejects_oversize_replacements() {
        let mut db = ReportCache::open(Path::new(":memory:")).unwrap();
        for n in 0..33 {
            db.put(&format!("{n:064x}"), &[n]).unwrap();
        }
        assert!(db.get(&"0".repeat(64)).unwrap().is_none());
        let key = format!("{:064x}", 32);
        assert!(db.put(&key, &vec![1; 524289]).is_err());
        assert_eq!(db.get(&key).unwrap(), Some(vec![32]));
        for n in 0..257 {
            db.put_part(&format!("{n:064x}"), &[1]).unwrap();
        }
        assert_eq!(db.clear().unwrap(), 256);
        assert!(db.get(&key).unwrap().is_none());
    }
}
