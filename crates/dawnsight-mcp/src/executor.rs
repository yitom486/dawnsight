//! Schedule before assigning a worker. A saturated decoder queue must not
//! consume the workers needed to answer context and subtitle requests.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::thread::{self, JoinHandle};

const WORKERS: usize = 4;
const HEAVY_LIMIT: usize = 2;
// Independent limits let short requests in even when the media queue is full.
const MAX_WAITING_PER_KIND: usize = 64;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum JobKind {
    Read,
    HeavyRead,
    Write,
}

/// Media decoders share the atomic flag. An exclusive writer waiting for an
/// external reply can also register a wakeup without blocking the stdio reader.
#[derive(Clone)]
pub(crate) struct Cancellation {
    pub flag: Arc<AtomicBool>,
    wake: Option<Arc<OnceLock<SyncSender<()>>>>,
}

impl Cancellation {
    pub fn new(kind: JobKind) -> Self {
        Self {
            flag: Arc::default(),
            wake: (kind == JobKind::Write).then(Arc::default),
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    pub fn wake_on_cancel(&self, wake: SyncSender<()>) {
        if let Some(slot) = &self.wake {
            let _ = slot.set(wake);
        }
    }

    fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        if let Some(wake) = self.wake.as_ref().and_then(|slot| slot.get()) {
            let _ = wake.try_send(());
        }
    }
}

struct Job {
    kind: JobKind,
    cancelled: Cancellation,
    run: Box<dyn FnOnce() + Send>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Job>,
    running: usize,
    heavy: usize,
    writing: bool,
    closed: bool,
}

impl Queue {
    fn take_ready(&mut self) -> Option<Job> {
        if self.writing {
            return None;
        }
        // Skip only blocked heavy reads. A write is a barrier in both
        // directions, so a stream of new readers can't starve it.
        let index = self
            .waiting
            .iter()
            .position(|job| job.kind != JobKind::HeavyRead || self.heavy < HEAVY_LIMIT)?;
        if self.waiting[index].kind == JobKind::Write && self.running != 0 {
            return None;
        }
        let job = self.waiting.remove(index)?;
        self.running += 1;
        self.heavy += usize::from(job.kind == JobKind::HeavyRead);
        self.writing = job.kind == JobKind::Write;
        Some(job)
    }

    fn finish(&mut self, kind: JobKind) {
        self.running -= 1;
        self.heavy -= usize::from(kind == JobKind::HeavyRead);
        self.writing = false;
    }
}

#[derive(Default)]
struct Pool {
    queue: Mutex<Queue>,
    ready: Condvar,
}

impl Pool {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn work(&self) {
        let mut queue = self.lock();
        loop {
            if let Some(job) = queue.take_ready() {
                drop(queue);
                let slot = Slot(self, job.kind);
                (job.run)();
                drop(slot);
                queue = self.lock();
            } else if queue.closed && queue.waiting.is_empty() {
                break;
            } else {
                queue = self.ready.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        }
    }
}

// Release the scheduling slot on unwind too. Never run a handler under the queue lock.
struct Slot<'a>(&'a Pool, JobKind);

impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.lock().finish(self.1);
        self.0.ready.notify_all();
    }
}

pub(crate) struct TaskExecutor {
    pool: Arc<Pool>,
    workers: Vec<JoinHandle<()>>,
}

impl TaskExecutor {
    pub(crate) fn new() -> Self {
        let pool = Arc::new(Pool::default());
        let workers = (0..WORKERS)
            .map(|_| {
                let pool = Arc::clone(&pool);
                thread::spawn(move || pool.work())
            })
            .collect();
        Self { pool, workers }
    }

    // Never block the stdio reader: it must be able to receive cancellation.
    pub(crate) fn submit(
        &self,
        kind: JobKind,
        cancelled: Cancellation,
        run: impl FnOnce() + Send + 'static,
    ) -> Result<(), &'static str> {
        let mut queue = self.pool.lock();
        if queue.waiting.iter().filter(|j| j.kind == kind).count() >= MAX_WAITING_PER_KIND {
            return Err("当前请求过多，请稍后重试");
        }
        queue.waiting.push_back(Job {
            kind,
            cancelled,
            run: Box::new(run),
        });
        self.pool.ready.notify_one();
        Ok(())
    }

    /// True if removed before dispatch. A running job owns its own cleanup.
    pub(crate) fn cancel(&self, request: &Cancellation) -> bool {
        request.cancel();
        let mut queue = self.pool.lock();
        let Some(index) = queue
            .waiting
            .iter()
            .position(|j| Arc::ptr_eq(&j.cancelled.flag, &request.flag))
        else {
            return false;
        };
        let removed = queue.waiting.remove(index);
        drop(queue);
        self.pool.ready.notify_all();
        removed.is_some()
    }
}

impl Drop for TaskExecutor {
    fn drop(&mut self) {
        self.pool.lock().closed = true;
        self.pool.ready.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn token() -> Cancellation {
        Cancellation::new(JobKind::Write)
    }

    #[test]
    fn short_reads_bypass_saturated_decoders_but_never_a_writer() {
        let executor = TaskExecutor::new();
        let (send, recv) = mpsc::channel();
        let mut gates = Vec::new();
        // Both slots stay occupied until the short read has completed.
        for _ in 0..HEAVY_LIMIT {
            let (release, gate) = mpsc::channel::<()>();
            gates.push(release);
            let started = send.clone();
            executor
                .submit(JobKind::HeavyRead, token(), move || {
                    started.send("started").unwrap();
                    let _ = gate.recv();
                })
                .unwrap();
        }
        let receive = || recv.recv_timeout(Duration::from_secs(3)).unwrap();
        for _ in 0..HEAVY_LIMIT {
            assert_eq!(receive(), "started");
        }
        for (kind, event) in [
            (JobKind::HeavyRead, "queued heavy"),
            (JobKind::Read, "short"),
            (JobKind::Write, "write"),
            (JobKind::Read, "after write"),
        ] {
            let sender = send.clone();
            executor
                .submit(kind, token(), move || sender.send(event).unwrap())
                .unwrap();
        }
        assert_eq!(receive(), "short");
        drop(gates);
        drop(executor); // shutdown drains accepted requests
        assert_eq!(receive(), "queued heavy");
        assert_eq!(receive(), "write");
        assert_eq!(receive(), "after write");
    }

    #[test]
    fn cancellation_wakes_only_the_matching_waiter_and_never_blocks_on_a_full_queue() {
        let executor = TaskExecutor::new();
        let (a, b) = (token(), token());
        let (wake, events) = mpsc::sync_channel(1);
        a.wake_on_cancel(wake);
        executor.cancel(&b);
        assert!(events.try_recv().is_err());
        executor.cancel(&a.clone());
        executor.cancel(&a);
        assert!(events.try_recv().is_ok());
        assert!(a.is_cancelled());
    }

    #[test]
    fn cancellation_reclaims_queue_capacity_and_removes_write_barriers() {
        let executor = TaskExecutor::new();
        let (release, gate) = mpsc::channel::<()>();
        let (send, recv) = mpsc::channel();
        let running = token();
        let started = send.clone();
        executor
            .submit(JobKind::Read, running.clone(), move || {
                started.send("started").unwrap();
                let _ = gate.recv();
            })
            .unwrap();
        let receive = || recv.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(receive(), "started");
        assert!(!executor.cancel(&running));
        assert!(running.is_cancelled());

        let mut queued = Vec::new();
        for _ in 0..MAX_WAITING_PER_KIND {
            let id = token();
            let sender = send.clone();
            executor
                .submit(JobKind::Write, id.clone(), move || {
                    sender.send("cancelled").unwrap()
                })
                .unwrap();
            queued.push(id);
        }
        assert!(executor.submit(JobKind::Write, token(), || {}).is_err());
        executor
            .submit(JobKind::Read, token(), move || send.send("read").unwrap())
            .unwrap();
        for request in queued {
            assert!(executor.cancel(&request));
            assert!(request.is_cancelled());
        }
        assert_eq!(receive(), "read");
        executor.submit(JobKind::Write, token(), || {}).unwrap();
        drop(release);
        drop(executor);
        assert!(recv.try_recv().is_err());
    }
}
