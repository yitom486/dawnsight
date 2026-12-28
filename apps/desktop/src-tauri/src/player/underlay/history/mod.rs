//! Optional local playback history. Only the presenter submits GPU work.
//! The chat worker selects from small previews and reads four textures.
//! A miss, busy queue or unsupported surface leaves offline sampling intact.
mod gpu;

use super::VideoRenderer;
use dawnsight_media::{
    alhazen_video::{duration_to_ms_rounded as ms, RgbFrame},
    frame_capture::VisualSample,
};
use dawnsight_player::alhazen_backend::VisualEpoch;
use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Condvar, Mutex,
    },
    time::{Duration, Instant},
};

const PREVIEW_BYTES: usize = 64 * 36 * 3;
// Two frames at 25 fps, also covering 24 and 30 fps without a 120 ms gap.
const PERIOD_MS: u64 = 80;
const WINDOW_MS: u64 = 4250;
const SLOTS: usize = (WINDOW_MS / PERIOD_MS + 1) as usize;
const WAIT: Duration = Duration::from_millis(24);

struct Picture {
    pts: Duration,
    preview: [u8; PREVIEW_BYTES],
    texture: Arc<wgpu::Texture>,
}

struct Read {
    epoch: VisualEpoch,
    pictures: [Arc<wgpu::Texture>; 4],
    reply: mpsc::Sender<wgpu::Buffer>,
}

#[derive(Default)]
struct Window {
    epoch: Option<VisualEpoch>,
    last: Option<Duration>,
    pictures: VecDeque<Arc<Picture>>,
}

impl Window {
    fn matches(&self, epoch: &VisualEpoch) -> bool {
        self.epoch.as_ref().is_some_and(|id| id.matches(epoch))
    }

    fn push(&mut self, epoch: &VisualEpoch, picture: Picture) {
        if !self.matches(epoch) || self.pictures.back().is_some_and(|p| p.pts >= picture.pts) {
            return;
        }
        while self.pictures.front().is_some_and(|p| {
            self.pictures.len() >= SLOTS
                || picture.pts.saturating_sub(p.pts) > Duration::from_millis(WINDOW_MS)
        }) {
            self.pictures.pop_front();
        }
        self.pictures.push_back(Arc::new(picture));
    }
}

#[derive(Default)]
struct Shared {
    window: Mutex<Window>,
    ready: Condvar,
}

#[derive(Clone)]
pub(crate) struct Reader {
    shared: Arc<Shared>,
    queue: mpsc::SyncSender<Read>,
}

fn in_range(pts: Duration, start: u64, end: u64) -> bool {
    pts >= Duration::from_millis(start) && ms(pts) < end
}

fn continuous(pts: impl Iterator<Item = Duration>, start: u64, end: u64) -> bool {
    let mut prev = Duration::from_millis(start);
    let mut count = 0;
    for t in pts {
        if !in_range(t, start, end)
            || (count > 0 && t <= prev)
            || t - prev > Duration::from_millis(if count == 0 { 100 } else { 110 })
        {
            return false;
        }
        prev = t;
        count += 1;
    }
    count >= 4 && Duration::from_millis(end).saturating_sub(prev) <= Duration::from_millis(100)
}

impl Reader {
    pub(crate) fn sample(
        &self,
        epoch: &VisualEpoch,
        start: u64,
        end: u64,
        cancel: &AtomicBool,
    ) -> Option<VisualSample> {
        let cancelled = || cancel.load(Ordering::Relaxed);
        let length = end.checked_sub(start)?;
        if !(1000..=4000).contains(&length) || cancelled() {
            return None;
        }
        let pictures = {
            let window = self.shared.window.lock().ok()?;
            if !window.matches(epoch) {
                return None;
            }
            // Only wait for a preview already submitted before this question.
            let pending = window.last.filter(|t| in_range(*t, start, end));
            let (window, wait) = self
                .shared
                .ready
                .wait_timeout_while(window, WAIT, |w| {
                    w.matches(epoch)
                        && !cancelled()
                        && pending
                            .is_some_and(|last| w.pictures.back().is_none_or(|p| p.pts < last))
                })
                .ok()?;
            if wait.timed_out() || !window.matches(epoch) || cancelled() {
                return None;
            }
            window
                .pictures
                .iter()
                .filter(|p| in_range(p.pts, start, end))
                .cloned()
                .collect::<Vec<_>>()
        };
        if !continuous(pictures.iter().map(|p| p.pts), start, end) {
            return None;
        }
        let mut previews = Vec::with_capacity(pictures.len() * PREVIEW_BYTES);
        for picture in &pictures {
            previews.extend_from_slice(&picture.preview);
        }
        let sample = VisualSample::from_presented(&previews, length, cancelled, |indices| {
            let chosen = indices.map(|i| pictures[i].as_ref());
            let (reply, rx) = mpsc::channel();
            self.queue
                .try_send(Read {
                    epoch: epoch.clone(),
                    pictures: chosen.map(|p| p.texture.clone()),
                    reply,
                })
                .ok()?;
            let deadline = Instant::now() + Duration::from_millis(120);
            while !cancelled() && Instant::now() < deadline {
                match rx.recv_timeout(Duration::from_millis(5)) {
                    Ok(buffer) => return gpu::unpack(buffer, chosen, start),
                    Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
            None
        })?;
        self.shared
            .window
            .lock()
            .ok()?
            .matches(epoch)
            .then_some(sample)
    }
}

pub(super) struct Recorder {
    shared: Arc<Shared>,
    rx: mpsc::Receiver<Read>,
    gpu: Option<gpu::Pool>,
    format: wgpu::TextureFormat,
    disabled: bool,
}

pub(super) fn connect(
    format: wgpu::TextureFormat,
    device: wgpu::DeviceType,
    enabled: bool,
) -> Option<(Reader, Recorder)> {
    if !enabled
        || !matches!(
            device,
            wgpu::DeviceType::DiscreteGpu | wgpu::DeviceType::IntegratedGpu
        )
        || !matches!(
            format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Rgba8Unorm
        )
    {
        return None;
    }
    let shared = Arc::new(Shared::default());
    let (queue, rx) = mpsc::sync_channel(1);
    Some((
        Reader {
            shared: shared.clone(),
            queue,
        },
        Recorder {
            shared,
            rx,
            gpu: None,
            format,
            disabled: false,
        },
    ))
}

impl Recorder {
    fn clear(&mut self, epoch: Option<VisualEpoch>) {
        if let Ok(mut w) = self.shared.window.lock() {
            *w = Window {
                epoch,
                ..Default::default()
            };
        }
        self.shared.ready.notify_all();
        self.gpu = None;
    }

    fn disable(&mut self) {
        self.disabled = true;
        self.clear(None);
        tracing::debug!("visual history unavailable, using offline capture");
    }

    pub(super) fn tick(&mut self, v: &VideoRenderer, epoch: Option<&VisualEpoch>) {
        if self.disabled {
            return;
        }
        let changed = self.shared.window.lock().is_ok_and(|w| match epoch {
            Some(e) => !w.matches(e),
            None => w.epoch.is_some(),
        });
        if changed {
            self.clear(epoch.cloned());
        }
        if let Ok(job) = self.rx.try_recv() {
            if epoch.is_some_and(|e| e.matches(&job.epoch)) && !gpu::read(v, job) {
                self.disable();
                return;
            }
        }
        if self.gpu.is_some() && v.device.poll(wgpu::PollType::Poll).is_err() {
            self.disable();
        }
    }

    pub(super) fn presented(&mut self, v: &VideoRenderer, epoch: &VisualEpoch) {
        if self.disabled {
            return;
        }
        let Some(active) = &v.current else {
            return;
        };
        let pts = active.frame.pts();
        let Ok(w) = self.shared.window.try_lock() else {
            return;
        };
        if !w.matches(epoch)
            || w.last
                .is_some_and(|t| ms(pts) < ms(t).saturating_add(PERIOD_MS))
        {
            return;
        }
        drop(w);
        let Some(size) = gpu::dimensions(active.frame.size()) else {
            return;
        };
        if self.gpu.as_ref().is_some_and(|g| g.size != size) {
            self.disable();
            return;
        }
        if self.gpu.is_none() {
            self.gpu = gpu::Pool::create(v, size, self.format);
        }
        if !self
            .gpu
            .as_mut()
            .is_some_and(|g| g.record(v, epoch, pts, &self.shared))
        {
            self.disable();
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.clear(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_and_unsupported_surfaces_never_allocate_history() {
        use wgpu::{DeviceType::*, TextureFormat::*};
        for device in [Cpu, VirtualGpu, Other] {
            assert!(connect(Bgra8Unorm, device, true).is_none());
        }
        assert!(connect(Rgba8Unorm, DiscreteGpu, false).is_none());
        assert!(connect(Bgra8UnormSrgb, IntegratedGpu, true).is_none());
        assert!(connect(Rgba8Unorm, IntegratedGpu, true).is_some());
        assert_eq!(gpu::dimensions((3840, 2160)), Some((852, 480)));
        assert_eq!(gpu::dimensions((64, 36)), Some((64, 36)));
        assert!(gpu::dimensions((32, 32)).is_none());
    }

    #[test]
    fn common_frame_rates_cover_four_seconds_with_room_for_recent_playback() {
        for rate in [24, 25, 30, 50, 60] {
            let mut times = Vec::new();
            for i in 0..rate * 5 {
                let pts = Duration::from_secs_f64(f64::from(i) / f64::from(rate));
                if times
                    .last()
                    .is_none_or(|&last| ms(pts) >= ms(last) + PERIOD_MS)
                {
                    times.push(pts);
                }
            }
            let recent = times
                .iter()
                .rev()
                .take(SLOTS)
                .rev()
                .copied()
                .filter(|&pts| in_range(pts, 800, 4800));
            assert!(continuous(recent, 800, 4800), "{rate} fps");
        }
    }

    #[test]
    fn gaps_duplicates_and_rounded_end_are_misses() {
        let pts = || (10..20).map(|t| Duration::from_millis(t * 100));
        assert!(continuous(pts(), 1000, 2000));
        assert!(!continuous(pts().skip(2), 1000, 2000));
        assert!(!continuous(pts().take(9), 1000, 2000));
        assert!(!continuous(
            pts().filter(|t| t.as_millis() != 1500),
            1000,
            2000
        ));
        assert!(!continuous(
            pts().chain([Duration::from_millis(1900)]),
            1000,
            2000
        ));
        assert!(!continuous(
            pts().chain([Duration::from_micros(1_999_500)]),
            1000,
            2000
        ));
    }
}
