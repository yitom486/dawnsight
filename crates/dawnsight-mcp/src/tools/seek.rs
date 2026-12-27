use std::fs::{self, File};
use std::path::Path;
use std::sync::mpsc::{sync_channel, Receiver};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{check_cancelled, now_ms, text_result};
use crate::control::{self, SeekRequest, REQUEST_FILE, RESULT_FILE, TIMEOUT};
use crate::executor::Cancellation;
use crate::snapshot::{resolve_snapshot_path, DawnsightMcpSnapshot};

const RECHECK: Duration = Duration::from_millis(200);

pub(super) fn seek_playback(
    snapshot: &DawnsightMcpSnapshot,
    args: &Value,
    cancel: &Cancellation,
) -> Result<Value, String> {
    let anchor = snapshot
        .anchor
        .as_ref()
        .filter(|a| !a.media_path.trim().is_empty())
        .ok_or("当前没有打开的视频，无法跳转")?;
    let position_ms = args
        .get("positionMs")
        .and_then(Value::as_u64)
        .ok_or("跳转请求缺少 positionMs")?;
    let dir = resolve_snapshot_path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .ok_or("无法定位会话目录")?;
    check_cancelled(&cancel.flag)?;
    fs::create_dir_all(&dir).map_err(write_failure)?;
    // The scheduler serializes writes within a child. Multiple children can
    // share a workspace, so guard the single request slot across processes too.
    let slot = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("mcp-control.lock"))
        .map_err(write_failure)?;
    slot.try_lock()
        .map_err(|_| "播放器正在处理其他跳转请求，请稍后重试")?;

    let control_path = dir.join(REQUEST_FILE);
    let result_path = dir.join(RESULT_FILE);
    let (wake, events) = sync_channel(1);
    cancel.wake_on_cancel(wake.clone());
    let _watch = control::watch_file(&result_path, wake.clone());
    let mut token = [0; 16];
    getrandom::fill(&mut token).map_err(|_| "无法创建跳转请求")?;
    let request = SeekRequest {
        kind: "seek".into(),
        nonce: format!("{:032x}", u128::from_le_bytes(token)),
        position_ms,
        reason: args
            .get("reason")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .chars()
            .take(200)
            .collect(),
        requested_at_ms: now_ms(),
        anchor_sent_at_ms: anchor.sent_at_ms,
        turn: snapshot.session.as_ref().map(|session| session.turn),
    };
    check_cancelled(&cancel.flag)?;
    let deadline = Instant::now() + TIMEOUT;
    control::publish(&control_path, &request).map_err(write_failure)?;
    let result = confirm(&result_path, &request, cancel, &events, deadline);
    // Withdraw even on cancellation/timeout. Never remove another writer's request.
    if control::read::<SeekRequest>(&control_path).is_some_and(|r| r.nonce == request.nonce) {
        if let Err(error) = fs::remove_file(&control_path) {
            tracing::warn!(%error, "failed to withdraw MCP control request");
        }
    }
    result
}

fn write_failure(error: std::io::Error) -> String {
    tracing::warn!(%error, "failed to publish MCP control request");
    "写入跳转请求失败".into()
}

fn confirm(
    path: &Path,
    request: &SeekRequest,
    cancel: &Cancellation,
    events: &Receiver<()>,
    deadline: Instant,
) -> Result<Value, String> {
    loop {
        check_cancelled(&cancel.flag)?;
        if Instant::now() >= deadline {
            return Err("播放器未确认跳转请求，请稍后重试".into());
        }
        if let Some(reply) = control::read::<Value>(path).filter(|r| r["nonce"] == request.nonce) {
            check_cancelled(&cancel.flag)?;
            // Never forward arbitrary message text from a workspace file.
            let landed = reply["landedPositionMs"]
                .as_u64()
                .filter(|_| reply["status"] == "ok")
                .ok_or("播放器未能完成跳转")?;
            return text_result(&json!({
                "requestedPositionMs": request.position_ms,
                "landedPositionMs": landed,
            }));
        }
        // Both receipt publication and cancellation wake this wait. A timeout
        // only recovers missed notifications or an unavailable watcher.
        let _ =
            events.recv_timeout(RECHECK.min(deadline.saturating_duration_since(Instant::now())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::executor::JobKind;

    #[test]
    fn missed_receipt_event_recovers_and_expired_request_cannot_succeed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(RESULT_FILE);
        let request = SeekRequest {
            kind: "seek".into(),
            nonce: "new".into(),
            position_ms: 1300,
            reason: String::new(),
            requested_at_ms: now_ms(),
            anchor_sent_at_ms: 1,
            turn: Some(2),
        };
        let cancel = Cancellation::new(JobKind::Write);
        // No filesystem watcher and no signal on the channel.
        let (_wake, events) = sync_channel(1);
        control::publish(
            &path,
            &json!({"nonce":"old","status":"ok","landedPositionMs":500}),
        )
        .unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(10));
                control::publish(
                    &path,
                    &json!({"nonce":"new","status":"ok","landedPositionMs":1300}),
                )
                .unwrap();
            });
            let reply = confirm(
                &path,
                &request,
                &cancel,
                &events,
                Instant::now() + Duration::from_secs(3),
            )
            .unwrap();
            let payload: Value =
                serde_json::from_str(reply["content"][0]["text"].as_str().unwrap()).unwrap();
            assert_eq!(payload["landedPositionMs"], 1300);
        });
        assert_eq!(
            confirm(&path, &request, &cancel, &events, Instant::now()).unwrap_err(),
            "播放器未确认跳转请求，请稍后重试"
        );
    }
}
