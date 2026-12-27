//! A seek belongs to one active chat prompt and one loaded media instance.
//! No workspace registry or polling thread survives the prompt.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use dawnsight_mcp::control::{self, SeekRequest, REQUEST_FILE, RESULT_FILE, TIMEOUT};
use dawnsight_mcp::DawnsightMcpSnapshot;
use serde_json::json;
use tauri::Manager;

use crate::state::AppState;

pub(crate) struct PromptWatcher {
    stop: Arc<AtomicBool>,
    wake: SyncSender<()>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for PromptWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                tracing::warn!("MCP control worker stopped unexpectedly");
            }
        }
    }
}

pub(crate) fn watch_prompt(
    app: &tauri::AppHandle,
    owner: Arc<super::AcpService>,
    snapshot_path: &Path,
    snapshot: &DawnsightMcpSnapshot,
) -> Option<PromptWatcher> {
    let anchor = snapshot.anchor.as_ref()?;
    let path = anchor.media_path.clone();
    let app = app.clone();
    let epoch = app
        .try_state::<AppState>()?
        .with_player(|p| Ok(p.control_epoch(&path)))
        .ok()
        .flatten();
    let inbox = Inbox {
        dir: snapshot_path.parent()?.to_owned(),
        sent_at_ms: anchor.sent_at_ms,
        turn: snapshot.session.as_ref()?.turn,
        seen: HashMap::new(),
    };
    inbox.listen(move |request, stop| {
        let state = app.try_state::<AppState>()?;
        execute(&state, &path, epoch?, request, || {
            !stop.load(Ordering::Acquire) && owner.prompt_active()
        })
    })
}

fn execute(
    state: &AppState,
    path: &str,
    epoch: u64,
    request: &SeekRequest,
    active: impl FnOnce() -> bool,
) -> Option<u64> {
    // Revalidate under the same player lock that executes the seek. Even
    // reopening the same path or entering replay invalidates the request.
    let seek = state.with_player(|player| {
        if !active() || player.control_epoch(path) != Some(epoch) || !fresh(request, now_ms()) {
            return Ok(None);
        }
        let target = clamp_position(request.position_ms, player.get_duration());
        player.seek(target).map(Some)
    });
    match seek {
        Ok(Some((snapshot, events))) => {
            state.emit_all(events);
            Some(clamp_position(
                snapshot.current_time_ms,
                snapshot.duration_ms,
            ))
        }
        Ok(None) => None,
        Err(error) => {
            tracing::warn!(%error, "MCP seek request failed");
            None
        }
    }
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

fn fresh(request: &SeekRequest, now: u128) -> bool {
    now.checked_sub(request.requested_at_ms.into())
        .is_some_and(|age| age < TIMEOUT.as_millis())
}

fn clamp_position(position_ms: u64, duration_ms: u64) -> u64 {
    if duration_ms > 0 {
        position_ms.min(duration_ms)
    } else {
        position_ms
    }
}

struct Inbox {
    dir: PathBuf,
    sent_at_ms: u128,
    turn: u32,
    // Retain nonces for the full time their requests are eligible to execute.
    seen: HashMap<String, u64>,
}

impl Inbox {
    fn listen(
        mut self,
        mut seek: impl FnMut(&SeekRequest, &AtomicBool) -> Option<u64> + Send + 'static,
    ) -> Option<PromptWatcher> {
        let (wake, events) = sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let notify = wake.clone();
        let worker = std::thread::Builder::new()
            .name("mcp-control".into())
            .spawn(move || {
                let watcher = control::watch_file(&self.dir.join(REQUEST_FILE), notify);
                let recheck = if watcher.is_some() {
                    Duration::from_secs(1)
                } else {
                    Duration::from_millis(400)
                };
                // Also process a request published before watch registration.
                while !stopped.load(Ordering::Acquire) {
                    self.process(now_ms(), |request| seek(request, &stopped));
                    let _ = events.recv_timeout(recheck);
                }
            })
            .map_err(|error| tracing::warn!(%error, "failed to start MCP control worker"))
            .ok()?;
        Some(PromptWatcher {
            stop,
            wake,
            worker: Some(worker),
        })
    }

    fn process(&mut self, now: u128, seek: impl FnOnce(&SeekRequest) -> Option<u64>) {
        let Some(request) = control::read::<SeekRequest>(&self.dir.join(REQUEST_FILE)) else {
            return;
        };
        if request.kind != "seek"
            || request.nonce.is_empty()
            || request.nonce.len() > 128
            || request.anchor_sent_at_ms != self.sent_at_ms
            || request.turn != Some(self.turn)
            || !fresh(&request, now)
        {
            return;
        }
        self.seen
            .retain(|_, at| now.saturating_sub((*at).into()) < TIMEOUT.as_millis());
        if self.seen.contains_key(&request.nonce) {
            return;
        }
        self.seen
            .insert(request.nonce.clone(), request.requested_at_ms);
        let result = match seek(&request) {
            Some(landed) => {
                json!({"nonce": request.nonce, "status": "ok", "landedPositionMs": landed})
            }
            None => {
                json!({"nonce": request.nonce, "status": "error", "message": "播放器未能完成跳转"})
            }
        };
        if let Err(error) = control::publish(&self.dir.join(RESULT_FILE), &result) {
            tracing::warn!(%error, "failed to publish MCP seek result");
        }
    }
}

#[cfg(test)]
mod tests;
