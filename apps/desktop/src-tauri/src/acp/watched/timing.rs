//! No paths, text, provider identifiers, user-supplied request ids or refs.
use super::*;
use std::sync::atomic::AtomicU64;

#[derive(Default)]
pub(super) struct Timing {
    pub(super) reused: AtomicBool,
    pub(super) story: AtomicU64,
    pub(super) offer: AtomicU64,
    pub(super) spawn: AtomicU64,
    pub(super) connect: AtomicU64,
    pub(super) open: AtomicU64,
    pub(super) config: AtomicU64,
    pub(super) prompt: AtomicU64,
    pub(super) first_text: AtomicU64,
    pub(super) cleanup: AtomicU64,
    pub(super) tools: AtomicU64,
    pub(super) prompt_start: Mutex<Option<Instant>>,
}

pub(super) fn micros(start: Instant) -> u64 {
    start.elapsed().as_micros() as u64
}

impl Timing {
    pub(super) fn request(&self, method: &str, elapsed: u64) {
        let field = match method {
            "client/connect" => &self.connect,
            "session/open" => &self.open,
            "session/set_config" => &self.config,
            "session/prompt" => &self.prompt,
            _ => return,
        };
        field.fetch_add(elapsed, Ordering::Relaxed);
    }

    pub(super) fn text(&self) {
        if let Some(start) = self.prompt_start.lock().ok().and_then(|mut x| x.take()) {
            self.first_text.store(micros(start), Ordering::Relaxed);
        }
    }

    pub(super) fn report(&self) -> Value {
        let read = |v: &AtomicU64| v.load(Ordering::Relaxed);
        json!({
            "reused": self.reused.load(Ordering::Relaxed),
            "spawn_us": read(&self.spawn),
            "connect_us": read(&self.connect),
            "open_us": read(&self.open),
            "config_us": read(&self.config),
            "prompt_us": read(&self.prompt),
            "first_text_us": read(&self.first_text),
            "cleanup_us": read(&self.cleanup),
            "tools": read(&self.tools)
        })
    }
}
