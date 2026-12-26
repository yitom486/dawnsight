//! Encoded stills for one local chat turn. No decoder, device or file handles survive a call.
use super::{
    vision_capable, DawnsightMcpSnapshot, StillError, StillOptions, MAX_BYTES, MAX_FRAMES,
};
use crate::snapshot::{read_snapshot_bundle, resolve_snapshot_path, PromptAnchor, SessionPolicy};
use dawnsight_core::media_source::FileRevision;
use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

type Image = Arc<[u8]>;

#[derive(PartialEq)]
pub(crate) struct Scope {
    anchor: PromptAnchor,
    session: Option<SessionPolicy>,
    updated: u128,
    context: FileRevision,
    media: FileRevision,
}

impl Scope {
    pub(crate) fn read(snapshot: &DawnsightMcpSnapshot) -> Option<Self> {
        let anchor = snapshot.anchor.as_ref()?;
        Some(Self {
            context: FileRevision::read(&resolve_snapshot_path()?).ok()?,
            media: FileRevision::read(Path::new(&anchor.media_path)).ok()?,
            anchor: anchor.clone(),
            session: snapshot.session.clone(),
            updated: snapshot.updated_at_ms,
        })
    }

    pub(crate) fn is_current(&self, snapshot: &DawnsightMcpSnapshot) -> bool {
        read_snapshot_bundle(&self.context.canonical)
            .is_ok_and(|(now, task)| task.is_none() && now == *snapshot)
            && Self::read(snapshot).as_ref() == Some(self)
    }

    fn matches(&self, snapshot: &DawnsightMcpSnapshot) -> bool {
        vision_capable(snapshot)
            && snapshot.online.is_none()
            && snapshot.anchor.as_ref() == Some(&self.anchor)
            && snapshot.session == self.session
            && snapshot.updated_at_ms == self.updated
    }
}

struct Entry {
    at: u64,
    options: StillOptions,
    image: Image,
}

struct Cache {
    scope: Arc<Scope>,
    entries: VecDeque<Entry>,
    scene: Option<(super::Scene, Vec<u64>)>,
}

#[derive(Default)]
pub(crate) struct FrameHistory(Mutex<Option<Cache>>);

pub(super) struct Window<'a> {
    history: &'a FrameHistory,
    pub(super) pending_scene: Option<(super::Scene, Vec<u64>)>,
    scope: Arc<Scope>,
}

impl FrameHistory {
    fn lock(&self) -> MutexGuard<'_, Option<Cache>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn observe(&self, snapshot: Option<&DawnsightMcpSnapshot>) {
        let mut state = self.lock();
        if state
            .as_ref()
            .is_some_and(|cache| !snapshot.is_some_and(|s| cache.scope.matches(s)))
        {
            *state = None;
        }
    }

    pub(super) fn start(&self, snapshot: &DawnsightMcpSnapshot) -> Result<Window<'_>, StillError> {
        let Some(scope) = Scope::read(snapshot) else {
            self.observe(None);
            return Err(StillError::Capture);
        };
        let mut state = self.lock();
        if state.as_ref().is_some_and(|cache| *cache.scope != scope) {
            *state = None;
        }
        let cache = state.get_or_insert_with(|| Cache {
            scope: Arc::new(scope),
            entries: VecDeque::new(),
            scene: None,
        });
        Ok(Window {
            history: self,
            pending_scene: None,
            scope: cache.scope.clone(),
        })
    }
}

impl Window<'_> {
    // Retain just the last selected points (at most MAX_FRAMES), never the full scan.
    pub(super) fn selection(&self, request: super::Scene) -> Option<Vec<u64>> {
        let state = self.history.lock();
        let cache = state
            .as_ref()
            .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))?;
        let (scene, times) = cache.scene.as_ref()?;
        (*scene == request).then(|| times.clone())
    }

    fn lookup(
        &self,
        times: &[u64],
        options: StillOptions,
    ) -> Result<Vec<Option<Image>>, StillError> {
        let state = self.history.lock();
        let cache = state
            .as_ref()
            .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))
            .ok_or(StillError::Capture)?;
        Ok(times
            .iter()
            .map(|at| {
                cache
                    .entries
                    .iter()
                    .find(|e| e.at == *at && e.options == options)
                    .map(|e| e.image.clone())
            })
            .collect())
    }

    pub(super) fn finish(
        self,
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
            .as_mut()
            .filter(|c| Arc::ptr_eq(&c.scope, &self.scope))
            .ok_or(StillError::Capture)?;
        if !current {
            *state = None;
            return Err(StillError::Capture);
        }
        if cancel.load(Ordering::Acquire) {
            return Err(StillError::Capture);
        }
        if self.pending_scene.is_some() {
            cache.scene = self.pending_scene;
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
    window: Option<&Window<'_>>,
    times: &[u64],
    options: StillOptions,
    decode: impl FnOnce(&[u64], usize) -> Result<Vec<Vec<u8>>, StillError>,
) -> Result<Vec<Image>, StillError> {
    let hits = match window {
        Some(window) => window.lookup(times, options)?,
        None => vec![None; times.len()],
    };
    let mut remaining = MAX_BYTES;
    let mut missing = Vec::new();
    for (&at, hit) in times.iter().zip(&hits) {
        match hit {
            Some(image) => {
                remaining = remaining
                    .checked_sub(image.len())
                    .ok_or(StillError::Budget)?
            }
            None => missing.push(at),
        }
    }
    // Never hold the cache lock across I/O, decoding or encoding.
    let mut fresh = if missing.is_empty() {
        Vec::new()
    } else {
        decode(&missing, remaining)?
    }
    .into_iter();
    hits.into_iter()
        .map(|hit| {
            hit.or_else(|| fresh.next().map(Image::from))
                .ok_or(StillError::Capture)
        })
        .collect()
}
