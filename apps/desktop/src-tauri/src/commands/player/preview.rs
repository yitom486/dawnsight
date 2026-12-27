//! Transient thumbnails for a local player gesture. Never accept a path from the WebView.
mod cache;

pub(crate) use cache::PreviewCache;

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};
use dawnsight_core::media_source::FileRevision;
use dawnsight_media::alhazen_video::{seek_preview_jpeg, SeekPreview};
use serde::Serialize;
use tauri::AppHandle;

use super::{on_worker, AppState, PlayerError};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FramePreview {
    pts_ms: u64,
    data: String,
}

impl From<&SeekPreview> for FramePreview {
    fn from(frame: &SeekPreview) -> Self {
        Self {
            pts_ms: frame.pts_ms,
            data: STANDARD.encode(&frame.jpeg),
        }
    }
}

#[derive(Clone, Copy)]
struct Request {
    revision: u64,
    target_ms: u64,
    max_ms: u64,
    allow_future: bool,
}

#[derive(Clone, PartialEq)]
struct Source {
    epoch: u64,
    file: Arc<FileRevision>,
    path: String,
}

impl Source {
    fn unchanged(&self) -> bool {
        FileRevision::read(Path::new(&self.path)).is_ok_and(|file| file == *self.file)
    }
}

impl Request {
    // Only copy player state while holding the lock. Even stat() can stall on
    // removable media. A drag does not advance the native playback clock.
    fn source(&self, state: &AppState) -> Result<Option<(Source, u64)>, PlayerError> {
        state.with_player(|player| {
            let snapshot = player.snapshot();
            if snapshot.revision != self.revision || snapshot.replay.is_some() {
                return Ok(None);
            }
            let Some((epoch, media)) = player.local_media() else {
                return Ok(None);
            };
            let Some(file) = player.watch_revision() else {
                return Ok(None);
            };
            let Some(last) = snapshot.duration_ms.checked_sub(1) else {
                return Ok(None);
            };
            let limit = if self.allow_future {
                last
            } else {
                last.min(snapshot.current_time_ms)
            }
            .min(self.max_ms);
            Ok((self.target_ms <= limit).then(|| {
                (
                    Source {
                        epoch,
                        file,
                        path: media.playback_target().to_owned(),
                    },
                    limit,
                )
            }))
        })
    }

    fn capture(
        self,
        state: &AppState,
        cancelled: impl Fn() -> bool,
    ) -> Result<Option<Arc<SeekPreview>>, PlayerError> {
        let Some((source, limit)) = self.source(state)? else {
            return Ok(None);
        };
        if cancelled() || !source.unchanged() {
            return Ok(None);
        }
        // A hit saves the decode only. Permission, file identity and playback
        // revision are always checked on both sides of the lookup.
        let cached = state.frame_previews.get(&source, self.target_ms, limit);
        let miss = cached.is_none();
        let frame = if let Some(frame) = cached {
            frame
        } else {
            match seek_preview_jpeg(
                &source.file.canonical,
                self.target_ms,
                limit,
                Duration::from_millis(1200),
                &cancelled,
            ) {
                Ok(Some(frame)) => Arc::new(frame),
                Ok(None) => return Ok(None),
                Err(error) => {
                    tracing::debug!(?error, "frame preview unavailable");
                    return Ok(None);
                }
            }
        };
        if cancelled()
            || !source.unchanged()
            || !self.source(state)?.is_some_and(|(current, max)| {
                current == source
                    && max >= limit
                    && (self.target_ms..=limit).contains(&frame.pts_ms)
            })
        {
            return Ok(None);
        }
        if miss {
            state
                .frame_previews
                .insert(&source, self.target_ms, limit, Arc::clone(&frame));
        }
        Ok(Some(frame))
    }
}

/// The seek bar and chapter browser share a single offline decoder slot.
/// Superseded requests stop at a packet boundary or before entering the worker.
#[tauri::command]
pub async fn player_preview_frame(
    app: AppHandle,
    revision: u64,
    target_ms: u64,
    max_ms: u64,
    allow_future: bool,
) -> Result<Option<FramePreview>, PlayerError> {
    static LATEST: AtomicU64 = AtomicU64::new(0);
    static DECODER: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let ticket = LATEST.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let cancelled = move || LATEST.load(Ordering::Relaxed) != ticket;
    let permit = DECODER.lock().await;
    if cancelled() {
        return Ok(None);
    }
    let request = Request {
        revision,
        target_ms,
        max_ms,
        allow_future,
    };
    on_worker(app, move |state| {
        let _permit = permit;
        Ok(request
            .capture(state, cancelled)?
            .as_deref()
            .map(FramePreview::from))
    })
    .await
}

#[cfg(test)]
mod long_fixture;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::player::PlayerState;

    fn paused_at(state: &AppState, video: &str, position: u64, duration: u64) -> u64 {
        let (frames, revision) = state
            .with_player(|p| {
                let frames = p.attach_headless_alhazen_backend()?;
                p.open(video.to_owned())?;
                p.pause()?;
                p.seek(position)?;
                Ok((frames, p.snapshot().revision))
            })
            .unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let _ = frames.current_frame();
            let snapshot = state
                .with_player(|p| {
                    p.poll_tick();
                    Ok(p.snapshot())
                })
                .unwrap();
            if snapshot.duration_ms >= duration && snapshot.current_time_ms == position {
                return revision;
            }
            assert!(std::time::Instant::now() < deadline, "{snapshot:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn local_preview_respects_position_and_does_not_change_playback() {
        let state = AppState::new();
        let video = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../crates/dawnsight-player/tests/fixtures/seek.webm"
        );
        let revision = paused_at(&state, video, 1000, 2000);
        let request = Request {
            revision,
            target_ms: 401,
            max_ms: 700,
            allow_future: false,
        };
        let preview = request.capture(&state, || false).unwrap().unwrap();
        assert_eq!(preview.pts_ms, 500);
        assert!(FramePreview::from(&*preview).data.starts_with("/9j/"));
        let repeated = request.capture(&state, || false).unwrap().unwrap();
        assert!(Arc::ptr_eq(&preview, &repeated));
        assert!(request.capture(&state, || true).unwrap().is_none());
        let future = Request {
            target_ms: 1300,
            max_ms: 1500,
            ..request
        };
        assert!(future.capture(&state, || false).unwrap().is_none());
        let explicit = Request {
            allow_future: true,
            ..future
        };
        assert_eq!(
            explicit.capture(&state, || false).unwrap().unwrap().pts_ms,
            1300
        );
        assert!(future.capture(&state, || false).unwrap().is_none());
        let denied = Request {
            max_ms: 499,
            ..request
        };
        assert!(denied.capture(&state, || false).unwrap().is_none());
        state
            .with_player(|p| {
                assert_eq!(p.get_state(), PlayerState::Paused);
                assert_eq!(p.get_position(), 1000);
                assert_eq!(p.snapshot().revision, revision);
                assert!(p.take_played_spans().is_empty());
                p.seek(300)?;
                Ok(())
            })
            .unwrap();
        assert!(explicit.capture(&state, || false).unwrap().is_none());
        let revision = state
            .with_player(|p| {
                p.seek(1100)?;
                Ok(p.snapshot().revision)
            })
            .unwrap();
        assert!(request.capture(&state, || false).unwrap().is_none());
        let after_seek = Request {
            revision,
            ..request
        }
        .capture(&state, || false)
        .unwrap()
        .unwrap();
        assert!(Arc::ptr_eq(&preview, &after_seek));
    }

    #[test]
    fn reuses_a_strip_near_the_end_of_two_hours() {
        let dir = tempfile::tempdir().unwrap();
        let video = dir.path().join("long.webm");
        long_fixture::write(&video);
        let state = AppState::new();
        let position = 7_199_000;
        let revision = paused_at(&state, video.to_str().unwrap(), position, 7_200_000);
        let read = |target_ms| {
            let request = Request {
                revision,
                target_ms,
                max_ms: target_ms + 250,
                allow_future: false,
            };
            let frame = request.capture(&state, || false).unwrap().unwrap();
            assert_eq!(frame.pts_ms, target_ms);
            frame
        };
        let strip = [7_170_500, 7_160_500, 7_180_500, 7_150_500, 7_190_500];
        let first = strip.map(read);
        for (time, frame) in strip.into_iter().zip(first).rev() {
            assert!(Arc::ptr_eq(&frame, &read(time)));
        }
        assert_eq!(
            state.with_player(|p| Ok(p.get_position())).unwrap(),
            position
        );
    }

    #[test]
    fn changed_file_does_not_match_player_identity() {
        let path = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        std::fs::write(&path, b"first").unwrap();
        let source = Source {
            epoch: 1,
            file: Arc::new(FileRevision::read(&path).unwrap()),
            path: path.to_string_lossy().into_owned(),
        };
        assert!(source.unchanged());
        std::fs::write(&path, b"second").unwrap();
        assert!(!source.unchanged());
    }
}
