//! One-shot retrieval over host-approved intervals. The coarse samples are
//! never evidence. The caller must capture and verify the winning clip again.
use super::{links::Reference, VisualSample, CAPTURE_TIMEOUT};
use std::{
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Similarity {
    View,
    Detail { earlier: [u8; 2], recent: [u8; 2] },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualSearchError {
    Cancelled,
    Timeout,
    Decode,
    InvalidRange,
}

impl VisualSample {
    pub const LOOKBACK_MS: u64 = 120_000;
    pub const MAX_SPANS: usize = 6;

    /// The last exported frame is the query. At most one low-resolution
    /// frame per second in each approved interval.
    pub fn earlier_windows(
        &self,
        path: &Path,
        spans: &[(u64, u64)],
        cancel: &AtomicBool,
    ) -> Result<Vec<(u64, u64)>, VisualSearchError> {
        use VisualSearchError::*;
        let started = Instant::now();
        let cancelled = || cancel.load(Ordering::Relaxed);
        let check = || {
            if cancelled() {
                Err(Cancelled)
            } else if started.elapsed() >= CAPTURE_TIMEOUT {
                Err(Timeout)
            } else {
                Ok(())
            }
        };
        check()?;
        if spans.is_empty()
            || spans.len() > Self::MAX_SPANS
            || spans.iter().any(|&(a, b)| b.saturating_sub(a) < 1000)
            || spans.windows(2).any(|pair| pair[0].1 > pair[1].0)
            || spans[spans.len() - 1].1 - spans[0].0 > Self::LOOKBACK_MS
        {
            return Err(InvalidRange);
        }
        let query = Reference::new(&self.previews[3]);
        earlier_windows_native(&query, path, spans, started, cancelled)
    }

    /// Only a match between two frames selected for real JPEG export can
    /// justify showing the earlier interval to the user or the Agent.
    pub fn confirm_earlier(&self, earlier: &Self) -> Option<(usize, Similarity)> {
        let query = Reference::new(&self.previews[3]);
        earlier
            .previews
            .iter()
            .enumerate()
            .filter_map(|(index, frame)| {
                query.score(frame).map(|(score, kind)| (score, index, kind))
            })
            .max_by_key(|&(score, _, _)| score)
            .map(|(_, index, kind)| (index, kind))
    }
}

fn earlier_windows_native(
    query: &Reference,
    path: &Path,
    spans: &[(u64, u64)],
    started: Instant,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<(u64, u64)>, VisualSearchError> {
    use crate::alhazen_video::{sample_span_1fps_previews, SpanSampleError};
    use VisualSearchError::*;
    let deadline = started + CAPTURE_TIMEOUT;
    let mut candidates = Vec::new();
    for &(start, end) in spans {
        let samples = match sample_span_1fps_previews(path, start, end, deadline, &cancelled) {
            Ok(s) => s,
            Err(SpanSampleError::Cancelled) => return Err(Cancelled),
            Err(SpanSampleError::Timeout) => return Err(Timeout),
            Err(SpanSampleError::Decode) => return Err(Decode),
        };
        for (bucket, sample) in samples {
            if cancelled() {
                return Err(Cancelled);
            }
            if Instant::now() >= deadline {
                return Err(Timeout);
            }
            if let Some((score, _)) = query.score(&sample) {
                let at = start + bucket as u64 * 1000;
                let a = at
                    .saturating_sub(1500)
                    .min(end.saturating_sub(4000))
                    .max(start);
                candidates.push((score, a, a.saturating_add(4000).min(end)));
            }
        }
    }
    if cancelled() {
        return Err(Cancelled);
    }
    if Instant::now() >= deadline {
        return Err(Timeout);
    }
    candidates.sort_unstable_by(|a, b| b.cmp(a));
    let mut windows = Vec::new();
    for (_, a, b) in candidates {
        if windows.iter().all(|&(x, y)| b <= x || a >= y) {
            windows.push((a, b));
            if windows.len() == 2 {
                break;
            }
        }
    }
    Ok(windows)
}
