//! One-shot retrieval over host-approved intervals. The coarse samples are
//! never evidence. The caller must capture and verify the winning clip again.
use super::{command, links::Reference, resolve_ffmpeg, VisualSample, CAPTURE_TIMEOUT, RGB_BYTES};
use std::{
    fs,
    path::Path,
    process::Stdio,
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
    /// frame per second, one FFmpeg invocation per continuous watched span.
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
        if let Some(native_result) = earlier_windows_native(&query, path, spans, started, cancelled)
        {
            return native_result;
        }
        let ffmpeg = resolve_ffmpeg().map_err(|_| Decode)?;
        let dir = tempfile::tempdir().map_err(|_| Decode)?;
        let mut candidates = Vec::new();
        for (index, &(start, end)) in spans.iter().enumerate() {
            check()?;
            let length = end - start;
            let output = dir.path().join(format!("{index}.rgb"));
            let count = length.div_ceil(1000);
            let mut child = command(&ffmpeg)
                .args([
                    "-nostdin",
                    "-loglevel",
                    "error",
                    "-protocol_whitelist",
                    "file",
                    "-ss",
                    &format!("{start}ms"),
                    "-t",
                    &format!("{length}ms"),
                    "-i",
                ])
                .arg(path)
                .args([
                    "-map",
                    "0:V:0",
                    "-an",
                    "-sn",
                    "-dn",
                    "-vf",
                    "fps=1,scale=64:36:flags=area,format=rgb24",
                    "-frames:v",
                    &count.to_string(),
                    "-threads:v",
                    "1",
                    "-f",
                    "rawvideo",
                ])
                .arg(&output)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| Decode)?;
            let success = super::super::wait_for_capture(
                &mut child,
                CAPTURE_TIMEOUT.saturating_sub(started.elapsed()),
                cancelled,
            );
            check()?;
            if !success {
                return Err(Decode);
            }
            let data = fs::read(&output).map_err(|_| Decode)?;
            let (samples, remain) = data.as_chunks::<RGB_BYTES>();
            if samples.is_empty() || samples.len() as u64 > count || !remain.is_empty() {
                return Err(Decode);
            }
            for (i, sample) in samples.iter().enumerate() {
                check()?;
                if let Some((score, _)) = query.score(sample) {
                    // Centre a bounded recapture around the sampled second,
                    // shifting within this span only. Never include a gap.
                    let at = start + i as u64 * 1000;
                    let a = at
                        .saturating_sub(1500)
                        .min(end.saturating_sub(4000))
                        .max(start);
                    candidates.push((score, a, a.saturating_add(4000).min(end)));
                }
            }
        }
        check()?;
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        // Allow a second independent recapture if the strongest coarse
        // match doesn't survive encoding and four-frame selection.
        let mut windows = vec![];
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
) -> Option<Result<Vec<(u64, u64)>, VisualSearchError>> {
    use crate::alhazen_video::{sample_span_1fps_previews, SpanSampleError};
    use VisualSearchError::*;
    let deadline = started + CAPTURE_TIMEOUT;
    let mut candidates = Vec::new();
    for &(start, end) in spans {
        let samples = match sample_span_1fps_previews(path, start, end, deadline, &cancelled) {
            Ok(s) => s,
            Err(SpanSampleError::Cancelled) => return Some(Err(Cancelled)),
            Err(SpanSampleError::Timeout) => return Some(Err(Timeout)),
            Err(SpanSampleError::Decode) => return None,
        };
        for (bucket, sample) in samples {
            if cancelled() {
                return Some(Err(Cancelled));
            }
            if Instant::now() >= deadline {
                return Some(Err(Timeout));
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
        return Some(Err(Cancelled));
    }
    if Instant::now() >= deadline {
        return Some(Err(Timeout));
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
    Some(Ok(windows))
}
