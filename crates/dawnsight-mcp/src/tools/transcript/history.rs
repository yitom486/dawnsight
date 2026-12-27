//! Share parsing within a turn. Only verified local subtitle data may be
//! carried forward, never an earlier turn's permission or tool result.
use super::{DawnsightMcpSnapshot, Track, TrackSource};
use crate::tools::{ChatScope, ChatTurn};
use std::cell::OnceCell;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

const EXPIRED: &str = "当前字幕已变更，请重试";

struct Entry {
    scope: ChatScope,
    source: TrackSource,
    parsed: OnceLock<Result<Arc<Track>, String>>,
}

impl Entry {
    /// A later question may have a different playhead, radius or cutoff.
    /// Legacy snapshots without a host turn can only reuse the same scope.
    fn can_follow(&self, snapshot: &DawnsightMcpSnapshot) -> bool {
        let (Some(anchor), Some(session), Some(previous)) = (
            &snapshot.anchor,
            &snapshot.session,
            &self.scope.turn.session,
        ) else {
            return false;
        };
        let old = &self.scope.turn.anchor;
        snapshot.online.is_none()
            && session.turn > previous.turn
            && session.media_path.as_ref() == Some(&anchor.media_path)
            && previous.media_path == session.media_path
            && anchor.media_path == old.media_path
            && anchor.subtitle_choice_id == old.subtitle_choice_id
            && anchor.season == old.season
            && anchor.episode == old.episode
            && anchor.group_key == old.group_key
    }
}

#[derive(Default)]
struct State {
    issued: u64,
    observed: u64,
    turn: Option<ChatTurn>,
    active: Option<Arc<Entry>>,
    // The same entry as active after successful delivery. Taken only once by
    // the first reader of a new turn, before doing any I/O outside the lock.
    verified: Option<Arc<Entry>>,
}

impl State {
    fn clear_tracks(&mut self) {
        self.active = None;
        self.verified = None;
    }

    fn matches(&self, snapshot: &DawnsightMcpSnapshot) -> bool {
        self.turn
            .as_ref()
            .is_some_and(|turn| turn.matches_context(snapshot))
    }
}

#[derive(Default)]
pub(crate) struct TranscriptHistory(Mutex<State>);

pub(crate) struct TranscriptRequest<'a> {
    history: &'a TranscriptHistory,
    used: OnceCell<Arc<Entry>>,
}

impl TranscriptHistory {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// A worker may be suspended between reading a snapshot and applying it.
    /// A delayed observation must never evict a newer turn's verified track.
    pub(crate) fn observer(
        &self,
    ) -> impl FnOnce(Option<&DawnsightMcpSnapshot>) -> Option<u64> + '_ {
        let order = {
            let mut state = self.lock();
            state.issued += 1;
            state.issued
        };
        move |snapshot| {
            let mut state = self.lock();
            if order < state.observed {
                return None;
            }
            state.observed = order;
            if snapshot.is_some_and(|s| state.matches(s)) {
                return Some(order);
            }
            state.turn = snapshot.and_then(ChatTurn::local);
            state.active = None;
            state
                .verified
                .take_if(|entry| !snapshot.is_some_and(|s| entry.can_follow(s)));
            Some(order)
        }
    }

    fn invalidate(&self, snapshot: &DawnsightMcpSnapshot) {
        let mut state = self.lock();
        if state.matches(snapshot) {
            state.clear_tracks();
        }
    }

    pub(crate) fn request(&self) -> TranscriptRequest<'_> {
        TranscriptRequest {
            history: self,
            used: OnceCell::new(),
        }
    }
}

impl TranscriptRequest<'_> {
    pub(crate) fn track(
        &self,
        snapshot: &DawnsightMcpSnapshot,
        choice_id: &str,
    ) -> Option<Result<&Track, String>> {
        let anchor = snapshot.anchor.as_ref()?;
        if snapshot.online.is_some()
            || anchor.subtitle_choice_id.as_deref() != Some(choice_id)
            || !(choice_id.starts_with("embedded:") || choice_id.starts_with("sidecar:"))
        {
            return None;
        }
        let Some(scope) = ChatScope::read(snapshot) else {
            self.history.invalidate(snapshot);
            return Some(Err(EXPIRED.into()));
        };
        let Some(source) = TrackSource::read(anchor, &scope.media) else {
            self.history.invalidate(snapshot);
            return None;
        };
        let entry = if let Some(used) = self.used.get() {
            if used.scope != scope || used.source != source {
                return Some(Err(EXPIRED.into()));
            }
            used
        } else {
            let mut state = self.history.lock();
            if state.turn.as_ref() != Some(&scope.turn) {
                return Some(Err(EXPIRED.into()));
            }
            self.used.get_or_init(|| {
                if let Some(entry) = &state.active {
                    if entry.scope == scope && entry.source == source {
                        return entry.clone();
                    }
                }
                let entry = Arc::new(Entry {
                    scope,
                    source,
                    parsed: OnceLock::new(),
                });
                state.active = Some(entry.clone());
                entry
            })
        };
        let parsed = entry.parsed.get_or_init(|| {
            let previous = {
                let mut state = self.history.lock();
                if !state
                    .active
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(entry, active))
                {
                    return Err(EXPIRED.into());
                }
                state.verified.take()
            };
            let track = previous
                .filter(|old| old.can_follow(snapshot) && old.source == entry.source)
                .and_then(|old| old.parsed.get()?.as_ref().ok().cloned());
            entry.source.load(track)
        });
        Some(parsed.as_deref().map_err(Clone::clone))
    }

    #[cfg(test)]
    pub(crate) fn verify(self, snapshot: &DawnsightMcpSnapshot) -> Result<(), String> {
        self.finish(snapshot, || false)
    }

    /// The live snapshot must be the one this request was authorized against,
    /// even if the current turn reuses the very same underlying track.
    pub(crate) fn finish(
        self,
        snapshot: &DawnsightMcpSnapshot,
        cancelled: impl FnOnce() -> bool,
    ) -> Result<(), String> {
        let Some(entry) = self.used.into_inner() else {
            return Ok(());
        };
        let current = entry.scope.is_current(snapshot) && entry.source.track_current();
        let parsed = entry.parsed.get().and_then(|v| v.as_ref().ok());
        let cacheable = parsed.is_some_and(|track| track.cacheable);
        let mut state = self.history.lock();
        let cancelled = cancelled();
        let retained = state
            .active
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&entry, active));
        if retained {
            if !current || !cacheable {
                state.clear_tracks();
            } else if !cancelled && parsed.is_some_and(|track| entry.source.reusable(track)) {
                state.verified = Some(entry);
            }
        }
        if cancelled {
            return Err("请求已取消".into());
        }
        if !current || (cacheable && !retained) {
            return Err(EXPIRED.into());
        }
        Ok(())
    }
}
