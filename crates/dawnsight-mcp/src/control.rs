//! File bridge between the MCP child and desktop. Watch the directory because
//! publication replaces the file, then read the latest state after each wake.

use std::fs;
use std::io;
use std::path::Path;
use std::sync::mpsc::SyncSender;
use std::time::Duration;

use notify::event::{AccessKind, AccessMode};
use notify::{Event, EventKind, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

pub const REQUEST_FILE: &str = "mcp-control.json";
pub const RESULT_FILE: &str = "mcp-control-result.json";
pub const TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SeekRequest {
    pub kind: String,
    pub nonce: String,
    pub position_ms: u64,
    pub requested_at_ms: u64,
    pub anchor_sent_at_ms: u128,
    pub turn: Option<u32>,
    #[serde(default)]
    pub reason: String,
}

pub fn publish(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(staged.as_file_mut(), value)?;
    staged.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// A bounded queue coalesces bursts. Handles close-after-write for older
/// writers but ignores reads, including our own confirmation checks.
pub fn watch_file(path: &Path, wake: SyncSender<()>) -> Option<impl Watcher> {
    let name = path.file_name()?.to_owned();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if let Ok(event) = event {
            if !event.need_rescan() {
                match event.kind {
                    EventKind::Access(AccessKind::Close(AccessMode::Write)) => {}
                    EventKind::Access(_) => return,
                    _ => {}
                }
                if !event.paths.iter().any(|p| p.file_name() == Some(&name)) {
                    return;
                }
            }
        }
        let _ = wake.try_send(());
    })
    .map_err(|error| tracing::debug!(%error, "MCP file notifications unavailable"))
    .ok()?;
    watcher
        .watch(path.parent()?, RecursiveMode::NonRecursive)
        .map_err(|error| tracing::debug!(%error, "MCP directory watch unavailable"))
        .ok()?;
    Some(watcher)
}

/// Use a bounded read even when an unrelated file replaces a mailbox.
pub fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    use std::io::Read;
    const LIMIT: u64 = 64 * 1024;
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > LIMIT {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > LIMIT as usize {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}
