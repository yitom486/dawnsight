//! Encoded stills and at most one short-lived decode sequence per local chat turn.
use super::{
    vision_capable, DawnsightMcpSnapshot, StillError, StillOptions, MAX_BYTES, MAX_FRAMES,
};
use crate::tools::{ChatScope, ChatTurn};
use dawnsight_media::frame_capture::stills::StillSequence;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

type Image = Arc<[u8]>;

struct Entry {
    at: u64,
    options: StillOptions,
    image: Image,
}

struct Batch {
    missing: Vec<u64>,
    options: StillOptions,
    ready: Condvar,
}

struct Cache {
    scope: Arc<ChatScope>,
    entries: VecDeque<Entry>,
    scene: Option<(super::Scene, Vec<u64>)>,
    pending: Vec<Arc<Batch>>,
    sequence: Option<StillSequence>,
}

#[derive(Default)]
struct State {
    observed: u64,
    turn: Option<ChatTurn>,
    cache: Option<Cache>,
}

#[derive(Default)]
pub(crate) struct FrameHistory(Mutex<State>);

pub(super) struct Window<'a> {
    history: &'a FrameHistory,
    pub(super) pending_scene: Option<(super::Scene, Vec<u64>)>,
    scope: Arc<ChatScope>,
    batch: Option<Arc<Batch>>,
    sequence: Option<StillSequence>,
}

impl FrameHistory {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn observe(&self, order: u64, snapshot: Option<&DawnsightMcpSnapshot>) {
        let mut state = self.lock();
        // A worker can pause between updating the subtitle and frame caches.
        if order < state.observed {
            return;
        }
        state.observed = order;
        let snapshot = snapshot.filter(|s| vision_capable(s));
        if state
            .turn
            .as_ref()
            .is_some_and(|turn| snapshot.is_some_and(|s| turn.matches_context(s)))
        {
            return;
        }
        state.turn = snapshot.and_then(ChatTurn::local);
        state.cache = None;
    }

    pub(super) fn start(&self, snapshot: &DawnsightMcpSnapshot) -> Result<Window<'_>, StillError> {
        let Some(scope) = ChatScope::read(snapshot) else {
            let mut state = self.lock();
            if state
                .turn
                .as_ref()
                .is_some_and(|turn| turn.matches_context(snapshot))
            {
                state.cache = None;
            }
            return Err(StillError::Capture);
        };
        self.open(scope)
    }

    fn open(&self, scope: ChatScope) -> Result<Window<'_>, StillError> {
        let mut state = self.lock();
        // Reject a delayed request before it can evict a newer turn's work.
        if state.turn.as_ref() != Some(&scope.turn) {
            return Err(StillError::Capture);
        }
        if state
            .cache
            .as_ref()
            .is_some_and(|cache| *cache.scope != scope)
        {
            state.cache = None;
        }
        let cache = state.cache.get_or_insert_with(|| Cache {
            scope: Arc::new(scope),
            entries: VecDeque::new(),
            scene: None,
            pending: Vec::new(),
            sequence: None,
        });
        Ok(Window {
            history: self,
            pending_scene: None,
            scope: cache.scope.clone(),
            batch: None,
            sequence: None,
        })
    }
}

// Hold the reservation until finish publishes a fully validated batch. Errors
// and cancellation also wake waiters, who can retry under their own request.
impl Drop for Window<'_> {
    fn drop(&mut self) {
        if let Some(batch) = &self.batch {
            if let Some(cache) = self.history.lock().cache.as_mut() {
                cache.pending.retain(|b| !Arc::ptr_eq(b, batch));
            }
            batch.ready.notify_all();
        }
    }
}

impl Window<'_> {
    // Retain just the last selected points (at most MAX_FRAMES), never the full scan.
    pub(super) fn selection(&self, request: super::Scene) -> Option<Vec<u64>> {
        let state = self.history.lock();
        let cache = state
            .cache
            .as_ref()
            .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))?;
        let (scene, times) = cache.scene.as_ref()?;
        (*scene == request).then(|| times.clone())
    }

    fn lookup(
        &mut self,
        times: &[u64],
        options: StillOptions,
        cancel: &AtomicBool,
    ) -> Result<Vec<Option<Image>>, StillError> {
        // One window owns at most one batch. Never wait on its own points.
        if self.batch.is_some() {
            return Err(StillError::Capture);
        }
        let mut state = self.history.lock();
        let cache = loop {
            if cancel.load(Ordering::Acquire) {
                return Err(StillError::Capture);
            }
            let cache = state
                .cache
                .as_mut()
                .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))
                .ok_or(StillError::Capture)?;
            // Claim all missing points together so overlapping batches cannot
            // wait on each other. Recheck the cache and scope after each wake.
            let Some(batch) = cache
                .pending
                .iter()
                .find(|b| b.options == options && b.missing.iter().any(|t| times.contains(t)))
                .cloned()
            else {
                break cache;
            };
            // Cancellation is an atomic flag and does not notify this condition.
            state = batch
                .ready
                .wait_timeout(state, Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        };
        let mut missing = Vec::new();
        let hits = times
            .iter()
            .map(|&at| {
                let hit = cache
                    .entries
                    .iter()
                    .find(|e| e.at == at && e.options == options)
                    .map(|e| e.image.clone());
                if hit.is_none() {
                    missing.push(at);
                }
                hit
            })
            .collect();
        if missing.is_empty() {
            return Ok(hits);
        }
        let batch = Arc::new(Batch {
            missing,
            options,
            ready: Condvar::new(),
        });
        // Don't make readers wait for an uncacheable result. Disjoint batches
        // also decode inline while another worker owns the only sequence.
        if self.scope.media_change.is_some() {
            self.sequence = cache.sequence.take().or_else(|| {
                cache
                    .pending
                    .is_empty()
                    .then(|| StillSequence::new(&self.scope.media.canonical))
            });
            cache.pending.push(batch.clone());
        }
        self.batch = Some(batch);
        Ok(hits)
    }

    pub(super) fn finish(
        mut self,
        snapshot: &DawnsightMcpSnapshot,
        times: &[u64],
        options: StillOptions,
        frames: Vec<Image>,
        cancel: &AtomicBool,
    ) -> Result<(), StillError> {
        // Recheck even on full hits. A different worker can revoke this turn
        // while decoding or building the base64 response.
        let current = self.scope.is_current(snapshot);
        let mut state = self.history.lock();
        let cache = state
            .cache
            .as_mut()
            .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))
            .ok_or(StillError::Capture)?;
        if !current {
            state.cache = None;
            return Err(StillError::Capture);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(StillError::Capture);
        }
        // Without a change stamp an in-place edit can look like a full hit.
        // Deliver the validated result, but don't retain images or scene cuts.
        if self.scope.media_change.is_none() {
            return Ok(());
        }
        // Commit the cursor together with the frames, never on a failed,
        // cancelled or revoked request. Dropping the sender wakes its owner.
        if self.sequence.is_some() {
            cache.sequence = self.sequence.take();
        }
        if self.pending_scene.is_some() {
            cache.scene = self.pending_scene.take();
        }
        // Move every returned entry to the back only after the complete batch succeeds.
        let entries = &mut cache.entries;
        entries.retain(|e| e.options != options || !times.contains(&e.at));
        entries.extend(
            times
                .iter()
                .zip(frames)
                .map(|(&at, image)| Entry { at, options, image }),
        );
        let mut bytes: usize = entries.iter().map(|e| e.image.len()).sum();
        while entries.len() > MAX_FRAMES || bytes > MAX_BYTES {
            bytes -= entries.pop_front().ok_or(StillError::Capture)?.image.len();
        }
        Ok(())
    }
}

pub(super) fn load(
    window: Option<&mut Window<'_>>,
    times: &[u64],
    options: StillOptions,
    cancel: &AtomicBool,
    decode: impl FnOnce(&[u64], usize, Option<&mut StillSequence>) -> Result<Vec<Vec<u8>>, StillError>,
) -> Result<Vec<Image>, StillError> {
    let (hits, missing, sequence) = match window {
        Some(window) => {
            let hits = window.lookup(times, options, cancel)?;
            let missing = window
                .batch
                .as_ref()
                .map_or(&[][..], |batch| batch.missing.as_slice());
            (hits, missing, window.sequence.as_mut())
        }
        None => (vec![None; times.len()], times, None),
    };
    let remaining = hits.iter().flatten().try_fold(MAX_BYTES, |bytes, image| {
        bytes.checked_sub(image.len()).ok_or(StillError::Budget)
    })?;
    // Never hold the cache lock across I/O, decoding or encoding.
    let mut fresh = if missing.is_empty() {
        Vec::new()
    } else {
        decode(missing, remaining, sequence)?
    }
    .into_iter();
    hits.into_iter()
        .map(|hit| {
            hit.or_else(|| fresh.next().map(Image::from))
                .ok_or(StillError::Capture)
        })
        .collect()
}

#[cfg(test)]
mod tests;
