//! Persist observed playback off the ticker and outside the player mutex.
use super::AppState;
use crate::library::LibraryError;
use dawnsight_core::media_source::FileRevision;
use dawnsight_library::Database;
use sha2::{Digest, Sha256};
use std::time::UNIX_EPOCH;

/// Domain-separated key. The history table stores no paths or subtitle text.
pub(crate) fn media_key(file: &FileRevision) -> String {
    let mut hash = Sha256::new();
    hash.update(b"dawnsight/watch/v1\0");
    hash.update(file.len.to_le_bytes());
    let modified = file
        .modified
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_nanos() as i128)
        .unwrap_or_else(|e| -(e.duration().as_nanos() as i128));
    hash.update(modified.to_le_bytes());
    #[cfg(unix)]
    {
        hash.update(file.file_id.0.to_le_bytes());
        hash.update(file.file_id.1.to_le_bytes());
    }
    hash.update(file.canonical.as_os_str().as_encoded_bytes());
    format!("{:x}", hash.finalize())
}

pub(crate) fn open_library_database() -> Result<Database, LibraryError> {
    let base = crate::commands::system::data_dir()
        .ok_or_else(|| LibraryError::storage_failed(Some("data_dir unavailable")))?;
    let dir = base.join("dawnsight");
    std::fs::create_dir_all(&dir)
        .map_err(|e| LibraryError::storage_failed(Some(&e.to_string())))?;
    Database::open(dir.join("dawnsight.sqlite3"))
        .map_err(|e| LibraryError::storage_failed(e.details.as_deref()))
}

impl AppState {
    /// Serialize periodic writes, on-demand archive reads and the shutdown
    /// flush. On write failure retain the batch for an idempotent retry.
    pub(crate) fn flush_watched(&self) -> Result<(), LibraryError> {
        let mut pending = self
            .watch_batch
            .lock()
            .map_err(|_| LibraryError::internal(Some("watch batch lock poisoned")))?;
        let spans = self
            .with_player(|p| Ok(p.take_played_spans()))
            .map_err(|e| LibraryError::internal(e.details.as_deref()))?;
        pending.extend(spans);
        if pending.is_empty() {
            return Ok(());
        }
        // Under prolonged storage failure, prefer losing coverage to guessing
        // that intervening gaps were watched or growing memory without bound.
        if pending.len() > 4096 {
            tracing::error!("playback history backlog exceeded capacity");
            pending.truncate(4096);
        }
        let mut db = open_library_database()?;
        let keys: Vec<_> = pending.iter().map(|s| media_key(&s.media)).collect();
        db.record_playback(
            pending
                .iter()
                .zip(&keys)
                .map(|(s, key)| (key.as_str(), s.replay, s.start_ms, s.end_ms)),
        )
        .map_err(|e| LibraryError::storage_failed(e.details.as_deref()))?;
        pending.clear();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_title_and_replacement_are_distinct() {
        let dir = std::env::temp_dir().join(format!("dawnsight-watch-key-{}", std::process::id()));
        let a = dir.join("a/show.mp4");
        let b = dir.join("b/show.mp4");
        for path in [&a, &b] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"video").unwrap();
        }
        let key = |path: &std::path::Path| media_key(&FileRevision::read(path).unwrap());
        let original = key(&a);
        assert_ne!(original, key(&b));
        std::fs::write(&a, b"replacement").unwrap();
        assert_ne!(original, key(&a));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
