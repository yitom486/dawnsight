//! One owner thread per active sequence. In particular, Media Foundation
//! must create, drive and destroy the decoder on the same thread.

use super::{capture_stills_with_cursor, VideoSession};
use crate::frame_capture::stills::{StillError, StillOptions};
use crate::frame_capture::CAPTURE_TIMEOUT;
use crate::MediaError;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::Arc;
use std::time::{Duration, Instant};

const IDLE: Duration = Duration::from_secs(2);
pub(super) const NEARBY_MS: u64 = 3000;
const MAX_PIXELS: u64 = 1920 * 1088;

#[cfg(test)]
thread_local! {
    static OPEN_COUNT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

// No RGB picture, render options, byte budget or cancellation flag is reused.
pub(super) struct Cursor {
    pub session: VideoSession,
    pub position: Option<u64>,
    #[cfg(target_os = "linux")]
    pub threshold: Arc<std::sync::atomic::AtomicU64>,
    #[cfg(target_os = "linux")]
    pub last_seek: Option<Duration>,
}

impl Cursor {
    pub fn open(media: &Path) -> Result<Self, MediaError> {
        #[cfg(test)]
        OPEN_COUNT.with(|n| n.set(n.get() + 1));
        #[cfg(target_os = "linux")]
        let threshold = Arc::new(std::sync::atomic::AtomicU64::new(0));
        #[cfg(target_os = "linux")]
        let session = {
            let read = threshold.clone();
            VideoSession::open_with_output(
                media,
                Some(move |pts| super::duration_to_ms_rounded(pts) < read.load(Ordering::Relaxed)),
            )?
        };
        #[cfg(not(target_os = "linux"))]
        let session = VideoSession::open_file(media)?;
        Ok(Self {
            session,
            position: None,
            #[cfg(target_os = "linux")]
            threshold,
            #[cfg(target_os = "linux")]
            last_seek: None,
        })
    }

    pub fn can_advance(&self, target: u64) -> bool {
        self.position
            .is_some_and(|pts| target > pts && target - pts <= NEARBY_MS)
    }

    pub fn fits(width: u32, height: u32) -> bool {
        (1..=MAX_PIXELS).contains(&(u64::from(width) * u64::from(height)))
    }
}

type Frames = Result<Vec<Vec<u8>>, StillError>;

struct Request {
    times: Vec<u64>,
    options: StillOptions,
    budget: usize,
    cancel: Arc<AtomicBool>,
    started: Instant,
    reply: mpsc::Sender<Frames>,
}

/// A short-lived sequence for a single, host-verified file revision. The
/// caller must discard it on revision or authorization changes. No thread
/// or file is opened until capture. Dropping the sender wakes an idle owner.
pub struct StillSequence {
    media: PathBuf,
    owner: Option<SyncSender<Request>>,
}

impl StillSequence {
    pub fn new(media: &Path) -> Self {
        Self {
            media: media.to_owned(),
            owner: None,
        }
    }

    pub fn capture(
        &mut self,
        times: &[u64],
        options: &StillOptions,
        budget: usize,
        cancel: &Arc<AtomicBool>,
    ) -> Frames {
        if cancel.load(Ordering::Acquire) {
            self.owner = None;
            return Err(StillError::Capture);
        }
        if times.is_empty() {
            return Ok(Vec::new());
        }
        let (reply, result) = mpsc::channel();
        let mut request = Request {
            times: times.to_vec(),
            options: *options,
            budget,
            cancel: Arc::clone(cancel),
            started: Instant::now(),
            reply,
        };
        // A rendezvous either hands off the whole request or returns it if
        // the owner expired. There is no queue behind a busy decoder.
        if let Some(owner) = &self.owner {
            match owner.send(request) {
                Ok(()) => return result.recv().unwrap_or(Err(StillError::Capture)),
                Err(err) => request = err.0,
            }
        }
        let (tx, rx) = mpsc::sync_channel(0);
        let media = self.media.clone();
        let spawned = std::thread::Builder::new()
            .name("still-sequence".into())
            .spawn(move || serve(&media, rx, IDLE));
        if spawned.is_err() {
            self.owner = None;
            return request.run(&self.media, &mut None);
        }
        tx.send(request).map_err(|_| StillError::Capture)?;
        self.owner = Some(tx);
        result.recv().unwrap_or(Err(StillError::Capture))
    }
}

impl Request {
    fn run(&self, media: &Path, cursor: &mut Option<Cursor>) -> Frames {
        capture_stills_with_cursor(
            media,
            &self.times,
            &self.options,
            self.budget,
            CAPTURE_TIMEOUT.saturating_sub(self.started.elapsed()),
            || self.cancel.load(Ordering::Acquire),
            cursor,
        )
        .ok_or(StillError::Capture)?
    }
}

fn serve(media: &Path, requests: mpsc::Receiver<Request>, idle: Duration) {
    let mut cursor = None;
    // The idle clock starts after the first reply, never during thread startup.
    let mut next = requests.recv().ok();
    while let Some(request) = next {
        let frames = request.run(media, &mut cursor);
        let keep = frames.is_ok() && cursor.is_some();
        if request.reply.send(frames).is_err() || !keep {
            break;
        }
        drop(request);
        next = requests.recv_timeout(idle).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame_capture::stills::{capture, Encoding};

    const JPEG: StillOptions = StillOptions {
        encoding: Encoding::Jpeg,
        width: None,
        crop: None,
        jpeg_q: 5,
        webp_quality: 80,
    };

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../dawnsight-player/tests/fixtures")
            .join(name)
    }

    #[test]
    fn only_strict_forward_motion_reuses_a_live_decoder() {
        let media = fixture("dual-audio.mkv");
        let mut idle = None;
        let count = || OPEN_COUNT.with(|n| n.get());
        let start = count();
        // Use the small VP9 sample so the first frame is immediately
        // available, regardless of platform hardware decoder buffering.
        for (ms, opens) in [(101, 1), (300, 1), (301, 1), (302, 2), (0, 3), (5000, 4)] {
            let images = capture_stills_with_cursor(
                &media,
                &[ms],
                &JPEG,
                usize::MAX,
                CAPTURE_TIMEOUT,
                || false,
                &mut idle,
            )
            .unwrap()
            .unwrap();
            assert_eq!(images.len(), 1);
            assert_eq!(count() - start, opens);
            let cursor = idle.as_ref().unwrap();
            assert!(cursor.session.bgra_scratch.is_empty());
            assert!(cursor.position.unwrap() >= ms);
        }
        assert!(Cursor::fits(1920, 1080));
        assert!(!Cursor::fits(0, 1080));
        assert!(!Cursor::fits(3840, 2160));
    }

    #[test]
    fn fresh_budget_rendering_deadline_and_cancellation_on_every_call() {
        let media = fixture("seek.webm");
        let png = StillOptions {
            encoding: Encoding::Png,
            crop: Some([0.5, 0., 0.5, 1.]),
            ..JPEG
        };
        let expected = capture(&media, &[300], &png, usize::MAX).unwrap();
        let mut idle = None;
        let run = |cursor: &mut Option<Cursor>,
                   at,
                   opts: &StillOptions,
                   budget,
                   timeout,
                   cancel: fn() -> bool| {
            capture_stills_with_cursor(&media, &[at], opts, budget, timeout, cancel, cursor)
                .unwrap()
        };
        let prime = |cursor: &mut Option<Cursor>| {
            run(cursor, 100, &JPEG, usize::MAX, CAPTURE_TIMEOUT, || false).unwrap();
            assert!(cursor.is_some());
        };
        prime(&mut idle);
        let next = run(
            &mut idle,
            300,
            &png,
            expected[0].len(),
            CAPTURE_TIMEOUT,
            || false,
        )
        .unwrap();
        assert!(next == expected);
        assert!(matches!(
            run(&mut idle, 500, &JPEG, 0, CAPTURE_TIMEOUT, || false),
            Err(StillError::Budget)
        ));
        assert!(idle.is_none());
        prime(&mut idle);
        assert!(run(&mut idle, 500, &JPEG, usize::MAX, Duration::ZERO, || false).is_err());
        assert!(idle.is_none());
        prime(&mut idle);
        let cancelled = std::cell::Cell::new(0);
        let frames = capture_stills_with_cursor(
            &media,
            &[900],
            &JPEG,
            usize::MAX,
            CAPTURE_TIMEOUT,
            || {
                cancelled.set(cancelled.get() + 1);
                cancelled.get() >= 3
            },
            &mut idle,
        );
        assert!(frames.unwrap().is_err());
        assert!(idle.is_none());
    }

    #[test]
    fn consumed_final_picture_is_recovered_without_sharing_rendered_bytes() {
        let media = fixture("seek.webm");
        let mut seq = StillSequence::new(&media);
        let cancel = Arc::new(AtomicBool::new(false));
        seq.capture(&[1900], &JPEG, usize::MAX, &cancel).unwrap();
        let png = StillOptions {
            encoding: Encoding::Png,
            ..JPEG
        };
        let last = seq.capture(&[1999], &png, usize::MAX, &cancel).unwrap();
        assert!(last == capture(&media, &[1999], &png, usize::MAX).unwrap());
    }

    #[test]
    fn forward_batches_share_one_open_and_rewind_opens_again() {
        let media = fixture("dual-audio.mkv");
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = mpsc::sync_channel(0);
        let path = media.clone();
        let worker = std::thread::spawn(move || {
            serve(&path, rx, Duration::from_secs(10));
            OPEN_COUNT.with(|n| n.get())
        });
        let mut seq = StillSequence {
            media: media.clone(),
            owner: Some(tx),
        };
        for times in [[0, 100], [301, 501], [0, 200]] {
            let batch = seq.capture(&times, &JPEG, usize::MAX, &cancel).unwrap();
            assert!(batch == capture(&media, &times, &JPEG, usize::MAX).unwrap());
        }
        drop(seq);
        assert_eq!(worker.join().unwrap(), 2);
    }

    #[test]
    fn idle_owner_exits_without_another_request_and_next_capture_reopens() {
        let media = fixture("seek.webm");
        let cancel = Arc::new(AtomicBool::new(false));
        let mut seq = StillSequence::new(&media);
        assert!(seq
            .capture(&[], &JPEG, usize::MAX, &cancel)
            .unwrap()
            .is_empty());
        assert!(seq.owner.is_none());
        let (tx, rx) = mpsc::sync_channel(0);
        seq.owner = Some(tx);
        let path = media.clone();
        let (done, closed) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            serve(&path, rx, Duration::from_millis(10));
            done.send(()).unwrap();
        });
        seq.capture(&[0], &JPEG, usize::MAX, &cancel).unwrap();
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        worker.join().unwrap();
        let batch = seq
            .capture(&[100, 200], &JPEG, usize::MAX, &cancel)
            .unwrap();
        assert!(batch == capture(&media, &[100, 200], &JPEG, usize::MAX).unwrap());
        assert!(seq.owner.is_some());
        let frames = seq.capture(&[300], &JPEG, usize::MAX, &cancel).unwrap();
        assert!(frames == capture(&media, &[300], &JPEG, usize::MAX).unwrap());
        cancel.store(true, Ordering::Release);
        assert!(seq.capture(&[400], &JPEG, usize::MAX, &cancel).is_err());
        assert!(seq.owner.is_none());
    }
}
