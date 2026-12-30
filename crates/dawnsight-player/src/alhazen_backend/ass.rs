//! The presenter only samples the audio master clock and exchanges Arcs. Parsing,
//! font discovery, shaping and rasterization run on one lazy, bounded worker.
mod raster;
use super::{AlhazenFrameSource, DisplaySubtitle, FileRevision};
use dawnsight_media::alhazen_probe::AssInput;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

pub(super) fn time(position: Duration, delay: i32) -> Option<Duration> {
    let offset = Duration::from_millis(delay.unsigned_abs().into());
    if delay >= 0 {
        position.checked_sub(offset)
    } else {
        Some(position.saturating_add(offset))
    }
}

pub(super) fn has_drawing(track: &DisplaySubtitle) -> bool {
    let DisplaySubtitle::Styled { raw: Some(raw), .. } = track else {
        return false;
    };
    let drawing = |data: &[u8]| {
        data.windows(3)
            .any(|x| x.starts_with(b"\\p") && matches!(x[2], b'1'..=b'9'))
    };
    match raw {
        // A drawing-only sidecar has no text cues. Check its decoded
        // commands so the UTF-16 padding bytes do not hide the drawing.
        AssInput::Script(bytes) => drawing(alhazen_core::subtitle::decode_text(bytes).as_bytes()),
        AssInput::Matroska(raw) => raw.packets.iter().any(|p| drawing(&p.packet.data)),
    }
}

// New identity on clear, selection, delay, seek and replay suspension. A result
// can only suppress the WebView fallback after successful on-screen presentation.
pub(super) struct Session {
    track: Arc<DisplaySubtitle>,
    media: Option<FileRevision>,
    delay: i32,
    shown: Mutex<Option<Span>>,
}

#[derive(Clone, Copy)]
struct Span {
    start: u64,
    end: u64,
    animation: Option<u64>,
}
impl Span {
    fn contains(self, now: u64) -> bool {
        (self.start..self.end).contains(&now)
            && self.animation.is_none_or(|t| now.abs_diff(t) <= 100)
    }
    fn refresh(self, now: u64) -> bool {
        !self.contains(now) || self.animation.is_some_and(|t| now.abs_diff(t) >= 16)
    }
}

impl AlhazenFrameSource {
    pub(super) fn ass_session(
        &self,
        track: &Arc<DisplaySubtitle>,
        media: Option<&FileRevision>,
        delay: i32,
        at: Option<Duration>,
    ) -> bool {
        let Ok(mut slot) = self.slot.lock() else {
            return false;
        };
        if !slot
            .ass
            .as_ref()
            .is_some_and(|s| Arc::ptr_eq(&s.track, track) && s.delay == delay)
        {
            slot.ass = Some(Arc::new(Session {
                track: track.clone(),
                media: media.cloned(),
                delay,
                shown: Mutex::default(),
            }));
        }
        slot.ass.as_ref().is_some_and(|s| {
            s.shown
                .lock()
                .ok()
                .and_then(|span| *span)
                .zip(at)
                .is_some_and(|(span, t)| span.contains(t.as_millis() as u64))
        })
    }
    fn ass_request(&self, size: (u32, u32)) -> Option<Request> {
        let (session, player) = {
            let guard = self.slot.lock().ok()?;
            (guard.ass.clone()?, guard.player.clone()?)
        };
        let now = time(player.position(), session.delay)?.as_millis() as u64;
        Some(Request { session, now, size })
    }
}

struct Request {
    session: Arc<Session>,
    now: u64,
    size: (u32, u32),
}
struct Output {
    session: Arc<Session>,
    size: (u32, u32),
    span: Span,
    image: Option<Arc<AssBitmap>>,
}
impl Output {
    fn matches(&self, req: &Request) -> bool {
        Arc::ptr_eq(&self.session, &req.session) && self.size == req.size
    }
}

/// Premultiplied RGBA crop in the coordinates of the fitted picture, never IPC.
pub struct AssBitmap {
    pub canvas: (u32, u32),
    pub origin: (u32, u32),
    pub size: (u32, u32),
    pub rgba: Vec<u8>,
}

#[derive(Default)]
struct Mailbox {
    pending: Option<Request>,
    latest: Option<Arc<Output>>,
    active: bool,
}
impl Mailbox {
    fn wants(&self, req: &Request) -> bool {
        self.active
            && self.pending.as_ref().is_none_or(|next| {
                Arc::ptr_eq(&next.session, &req.session) && next.size == req.size
            })
    }
}
struct Worker {
    state: Arc<Mutex<Mailbox>>,
    wake: mpsc::SyncSender<()>,
}
impl Worker {
    fn spawn() -> Option<Self> {
        let (wake, rx) = mpsc::sync_channel(1);
        let state = Arc::new(Mutex::new(Mailbox::default()));
        let shared = state.clone();
        std::thread::Builder::new()
            .name("dawnsight-ass".into())
            .spawn(move || {
                let mut engine = None;
                while rx.recv().is_ok() {
                    let request = {
                        let Ok(mut s) = shared.lock() else { break };
                        s.pending.take()
                    };
                    let Some(req) = request else {
                        if shared.lock().is_ok_and(|s| !s.active) {
                            engine = None;
                        }
                        continue;
                    };
                    // Clock ticks of the same request may share an in-progress
                    // load. A different session or canvas supersedes it.
                    // Once observed, cancellation stays in effect even if the
                    // canvas returns to the old size before rendering unwinds.
                    let stopped = std::cell::Cell::new(false);
                    let cancelled = || {
                        if !stopped.get() && !shared.lock().is_ok_and(|s| s.wants(&req)) {
                            stopped.set(true);
                        }
                        stopped.get()
                    };
                    let value = catch_unwind(AssertUnwindSafe(|| {
                        raster::render(&mut engine, &req, &cancelled)
                    }));
                    if stopped.get() {
                        engine = None;
                        continue;
                    }
                    let (span, image) = match value {
                        Ok(Some(result)) => result,
                        _ => {
                            // Quarantine this selection until the next explicit discontinuity.
                            engine = None;
                            (
                                Span {
                                    start: 0,
                                    end: u64::MAX,
                                    animation: None,
                                },
                                None,
                            )
                        }
                    };
                    let Ok(mut s) = shared.lock() else { break };
                    if s.wants(&req) {
                        // The presenter may have polled again while shaping.
                        // Don't render a queued duplicate (or retry a failed script).
                        if s.pending.as_ref().is_some_and(|p| !span.refresh(p.now)) {
                            s.pending = None;
                        }
                        s.latest = Some(Arc::new(Output {
                            session: req.session,
                            size: req.size,
                            span,
                            image,
                        }));
                    }
                }
            })
            .ok()?;
        Some(Self { state, wake })
    }

    fn sample(&self, req: Request) -> Option<Arc<Output>> {
        let mut state = self.state.lock().ok()?;
        state.active = true;
        let output = state.latest.as_ref().filter(|f| f.matches(&req)).cloned();
        let now = req.now;
        if output.as_ref().is_none_or(|f| f.span.refresh(now)) {
            state.pending = Some(req);
            let _ = self.wake.try_send(());
        }
        output.filter(|f| f.span.contains(now))
    }
    fn clear(&self) {
        if let Ok(mut state) = self.state.lock() {
            if state.active {
                *state = Mailbox::default();
                let _ = self.wake.try_send(());
            }
        }
    }
}

/// Owned exclusively by the desktop presenter. Dropping the sender stops the
/// worker without joining a potentially blocking filesystem call on the UI thread.
#[derive(Default)]
pub struct AssRenderer {
    worker: Option<Worker>,
    current: Option<Arc<Output>>,
    failed: bool,
}
impl AssRenderer {
    pub fn sample(
        &mut self,
        source: &AlhazenFrameSource,
        video: Option<(u32, u32)>,
    ) -> Option<Arc<AssBitmap>> {
        let Some(req) = video.and_then(|size| source.ass_request(size)) else {
            if let Some(w) = &self.worker {
                w.clear();
            }
            self.replace(None);
            return None;
        };
        if self.worker.is_none() && !self.failed {
            self.worker = Worker::spawn();
            self.failed = self.worker.is_none();
        }
        let next = self
            .worker
            .as_ref()
            .and_then(|w| w.sample(req))
            .filter(|f| f.image.is_some());
        self.replace(next);
        self.current.as_ref()?.image.clone()
    }
    fn replace(&mut self, next: Option<Arc<Output>>) {
        if let Some(old) = self.current.as_ref() {
            if next
                .as_ref()
                .is_none_or(|f| !Arc::ptr_eq(&old.session, &f.session))
            {
                if let Ok(mut shown) = old.session.shown.lock() {
                    *shown = None;
                }
            }
        }
        self.current = next;
    }
    pub fn presented(&self, success: bool) {
        if let Some(output) = &self.current {
            if let Ok(mut shown) = output.session.shown.lock() {
                *shown = success.then_some(output.span);
            }
        }
    }
}
impl Drop for AssRenderer {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.clear();
        }
        self.replace(None);
    }
}

#[cfg(test)]
mod tests;
