//! Host-only visual questions. Scanning is separate from granting replay:
//! a coarse hit is never a source, and the gap between clips is never sent.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use dawnsight_library::WatchCoverage;
use dawnsight_media::frame_capture::{
    sample_for_search, Similarity, VisualSample, VisualSearchError,
};
use std::sync::atomic::AtomicBool;

fn earlier_spans(coverage: &WatchCoverage, anchor: u64, recent_start: u64) -> Vec<(u64, u64)> {
    let lo = anchor.saturating_sub(VisualSample::LOOKBACK_MS);
    // Leave four seconds between observations to avoid overlapping the current action.
    let hi = recent_start.saturating_sub(4000);
    let mut spans = coverage.clone().within(lo, hi).intervals().to_vec();
    spans.retain(|&(a, b)| b - a >= 1000);
    spans.sort_unstable_by_key(|&(a, b)| std::cmp::Reverse((b - a, b)));
    spans.truncate(VisualSample::MAX_SPANS);
    spans.sort_unstable();
    spans
}

fn check(cancel: &AtomicBool) -> Result<(), Reason> {
    if cancel.load(Ordering::Relaxed) {
        Err(Reason::VisualSearchCancelled)
    } else {
        Ok(())
    }
}

struct Observation {
    source: Citation,
    sample: VisualSample,
}

impl ReplayTurn {
    fn observe(
        &mut self,
        span: (u64, u64),
        coverage: &WatchCoverage,
        cancel: &AtomicBool,
        presented: impl FnOnce(u64, u64) -> Option<VisualSample>,
    ) -> Result<Observation, Reason> {
        check(cancel)?;
        let (start, end) = span;
        if !coverage.covers(start, end) {
            return Err(Reason::Unauthorized);
        }
        if let Some((source, sample)) =
            self.sample_video_native_cancellable(start, end, cancel, presented)?
        {
            check(cancel)?;
            return Ok(Observation { source, sample });
        }
        let (source, result) = self
            .capture_video_cancellable(start, end, cancel)
            .map_err(|e| match e {
                Reason::Unavailable => Reason::CaptureFailed,
                other => other,
            })?;
        check(cancel)?;
        let blob = result["content"][1]["resource"]["blob"]
            .as_str()
            .ok_or(Reason::CaptureFailed)?;
        let clip = STANDARD.decode(blob).map_err(|_| Reason::CaptureFailed)?;
        let sample = sample_for_search(&clip, end - start, cancel);
        check(cancel)?;
        Ok(Observation {
            source,
            sample: sample.ok_or(Reason::CaptureFailed)?,
        })
    }
}

impl ReplayOffer {
    pub fn prepare_visual(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        file: &FileRevision,
        coverage: &WatchCoverage,
        allow_clips: bool,
    ) -> Result<(Self, Vec<String>), Reason> {
        Self::visual_question(
            snapshot,
            active,
            file,
            coverage,
            allow_clips,
            false,
            &AtomicBool::new(false),
        )
    }

    pub fn visual_question(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        file: &FileRevision,
        coverage: &WatchCoverage,
        allow_clips: bool,
        recall: bool,
        cancel: &AtomicBool,
    ) -> Result<(Self, Vec<String>), Reason> {
        Self::visual_question_with_history(
            snapshot,
            active,
            file,
            coverage,
            allow_clips,
            recall,
            cancel,
            |_, _| None,
        )
    }

    /// Only the desktop can supply presented frames. The provider receives
    /// the authorized interval after all normal chat and source checks.
    #[allow(clippy::too_many_arguments)]
    pub fn visual_question_with_history(
        snapshot: &DawnsightMcpSnapshot,
        active: &MediaSource,
        file: &FileRevision,
        coverage: &WatchCoverage,
        allow_clips: bool,
        recall: bool,
        cancel: &AtomicBool,
        presented: impl FnOnce(u64, u64) -> Option<VisualSample>,
    ) -> Result<(Self, Vec<String>), Reason> {
        if !allow_clips
            || !snapshot
                .capabilities
                .as_ref()
                .is_some_and(|c| c.vision_capable)
        {
            return Err(Reason::Unauthorized);
        }
        check(cancel)?;
        let mut turn = ReplayTurn::freeze(snapshot, active, ToolPolicy::visual_chat(allow_clips))?;
        if &turn.revision != file {
            return Err(Reason::MediaChanged);
        }
        let span = recent_interval(coverage, turn.clip_limit())?;
        let spans = if recall {
            let windows = earlier_spans(coverage, turn.anchor_ms, span.0);
            if windows.is_empty() {
                return Err(Reason::NoEarlierViewing);
            }
            windows
        } else {
            vec![]
        };
        let recent = turn.observe(span, coverage, cancel, |start, end| {
            if recall {
                None
            } else {
                presented(start, end)
            }
        })?;
        turn.check_media(active)?;
        if !recall {
            let frames = recent.sample.frames;
            let hint = visual_hint(span.0, span.1, &frames);
            return Ok((
                Self {
                    turn,
                    hint,
                    visual: vec![recent.source],
                },
                frames
                    .into_iter()
                    .map(|f| STANDARD.encode(f.jpeg))
                    .collect(),
            ));
        }
        // No paths from model output. Only the frozen local chat source,
        // and a separate decode for each continuous coverage interval.
        turn.authorize(TOOL_CAPTURE_VIDEO_CLIP)?;
        let windows = recent
            .sample
            .earlier_windows(Path::new(active.playback_target()), &spans, cancel)
            .map_err(|err| match err {
                VisualSearchError::Timeout => Reason::VisualSearchTimeout,
                VisualSearchError::Cancelled => Reason::VisualSearchCancelled,
                VisualSearchError::Decode => Reason::CaptureFailed,
                VisualSearchError::InvalidRange => Reason::InvalidRange,
            })?;
        turn.check_media(active)?;
        for window in windows {
            let earlier = turn.observe(window, coverage, cancel, |_, _| None)?;
            turn.check_media(active)?;
            if let Some((matched, kind)) = recent.sample.confirm_earlier(&earlier.sample) {
                check(cancel)?;
                return Ok(comparison(turn, earlier, recent, matched, kind));
            }
            turn.entries.remove(&earlier.source.source_ref);
        }
        Err(Reason::NoVisualMatch)
    }

    pub fn visual_covered(&self, coverage: &WatchCoverage) -> bool {
        !self.visual.is_empty()
            && self
                .visual
                .iter()
                .all(|c| coverage.covers(c.start_ms, c.end_ms))
    }
}

fn comparison(
    turn: ReplayTurn,
    earlier: Observation,
    recent: Observation,
    matched: usize,
    kind: Similarity,
) -> (ReplayOffer, Vec<String>) {
    let old = earlier.sample.frames;
    let now = recent.sample.frames;
    let (a, b) = if matched < 2 {
        (matched, 3)
    } else {
        (0, matched)
    };
    let (start, end) = (earlier.source.start_ms, earlier.source.end_ms);
    let (current, until) = (recent.source.start_ms, recent.source.end_ms);
    let times = [
        start + old[a].offset_ms,
        start + old[b].offset_ms,
        current + now[0].offset_ms,
        current + now[3].offset_ms,
    ];
    let number = if a == matched { 1 } else { 2 };
    let basis = match kind {
        Similarity::View => format!("第{number}张和第4张的整体画面相似"),
        Similarity::Detail{earlier:[x,y],recent:[u,v]} =>
            format!("第{number}张（{x}%,{y}%）与第4张（{u}%,{v}%）的局部纹理相似，坐标从左上角按宽高百分比计"),
    };
    let hint = format!("｜本集已看画面对照。第1、2张来自较早片段 {start}–{end} 毫秒，第3、4张来自刚才片段 {current}–{until} 毫秒。四张图的取样位置约为 {} 毫秒。{basis}。两段时间不连续，间隔内容未知。相似处可能来自背景或重复图案，请区分观察与推测，不单凭相似认定身份、动作延续或因果。若无法读取图片请明确说明。",times.map(|t|t.to_string()).join("、"));
    let images = [&old[a], &old[b], &now[0], &now[3]].map(|frame| STANDARD.encode(&frame.jpeg));
    (
        ReplayOffer {
            turn,
            hint,
            visual: vec![earlier.source, recent.source],
        },
        Vec::from(images),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_windows_clip_to_anchor_keep_gaps_and_bound_work() {
        let mut db = dawnsight_library::Database::open_in_memory().unwrap();
        db.record_playback([
            ("a", false, 0, 11000),
            ("a", false, 119000, 150000),
            ("a", true, 11000, 119000),
        ])
        .unwrap();
        let coverage = db.watched("a").unwrap();
        assert_eq!(
            earlier_spans(&coverage, 130000, 126000),
            [(10000, 11000), (119000, 122000)]
        );
        assert!(earlier_spans(&coverage, 3000, 0).is_empty());
        db.record_playback((1..=8).map(|n| ("b", false, n * 5000, n * 5000 + 1500)))
            .unwrap();
        let spans = earlier_spans(&db.watched("b").unwrap(), 60000, 56000);
        assert_eq!(spans.len(), 6);
        assert_eq!(spans[0], (15000, 16500));
        assert_eq!(spans[5], (40000, 41500));
    }
}
