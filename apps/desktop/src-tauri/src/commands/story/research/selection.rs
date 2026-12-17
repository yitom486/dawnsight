//! Choose distinct, time-distributed candidates. These scores measure
//! visual change, not semantic importance or watched coverage.
use super::{AcpError, Result};
use dawnsight_library::SubtitleCueInput;
use dawnsight_media::frame_capture::timeline::{self, Feature};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Window {
    pub start_ms: u64,
    pub end_ms: u64,
    pub line: Option<usize>,
    pub change: bool,
}

pub(super) struct Plan {
    pub primary: Vec<Window>,
    pub optional: Vec<Window>,
}

pub(super) fn select(
    features: &[Feature],
    duration: u64,
    limit: u8,
    cues: &[SubtitleCueInput],
) -> Result<Plan> {
    if !(1..=120).contains(&limit) || !timeline::valid(features, duration) {
        return Err(AcpError::bad_request("请检查图片上限、视频时长和画面索引"));
    }
    let lines = features
        .iter()
        .map(|f| {
            let count = cues.partition_point(|c| c.start_ms <= f.at);
            count
                .checked_sub(1)
                .filter(|&n| f.at < cues[n].end_ms)
                .map(|n| n + 1)
        })
        .collect::<Vec<_>>();
    let cuts = features.iter().filter(|f| f.change >= 16).count();
    let density = if cues.is_empty() { 6000 } else { 12000 };
    let target = usize::from(limit).min(4 + (duration / density) as usize + cuts / 3);
    let mut novelty = vec![u32::MAX; features.len()];
    let mut spacing = vec![duration; features.len()];
    let mut ranked = vec![];
    // One linear update per choice. A repeated slide never consumes a slot
    // just because it recurs later. Keep enough alternatives for close-ups.
    for round in 0..target {
        let best = features
            .iter()
            .enumerate()
            .filter(|(i, _)| novelty[*i] >= 12)
            .max_by_key(|(i, f)| {
                let gap = spacing[*i] * 100 / duration;
                let coverage = match round {
                    0 if target >= 2 => 100 - f.at * 100 / duration,
                    1 => f.at * 100 / duration,
                    _ => (gap * (round as u64 + 1)).min(100),
                };
                let change = u64::from(f.change.min(48));
                let context = if lines[*i].is_some() { 6 } else { 0 };
                let novelty = u64::from(novelty[*i].min(100));
                let weight = if round < 2 { 5 } else { 2 };
                (
                    coverage * weight + change * 2 + novelty + context,
                    gap,
                    std::cmp::Reverse(*i),
                )
            });
        let Some((index, frame)) = best else { break };
        let next = features
            .get(index + 1)
            .map_or(duration, |n| n.at.saturating_sub(1));
        ranked.push(Window {
            start_ms: frame.at.saturating_sub(1),
            end_ms: next.min(frame.at + 500),
            line: lines[index],
            change: frame.change >= 16,
        });
        for (i, f) in features.iter().enumerate() {
            novelty[i] = novelty[i].min(f.distance(frame));
            spacing[i] = spacing[i].min(f.at.abs_diff(frame.at));
        }
    }
    let reserve = ranked.len() / 5;
    let mut optional = ranked.split_off(ranked.len() - reserve);
    ranked.sort_by_key(|w| w.start_ms);
    optional.sort_by_key(|w| w.start_ms);
    Ok(Plan {
        primary: ranked,
        optional,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feature(at: u64, value: u8) -> Feature {
        Feature {
            at,
            change: 0,
            mean: [value; 3],
            edges: 0,
        }
    }
    #[test]
    fn recurring_static_slides_and_short_transition() {
        let mut all = (0..80).map(|i| feature(i * 500, 20)).collect::<Vec<_>>();
        assert_eq!(select(&all, 40000, 120, &[]).unwrap().primary.len(), 1);
        all[3] = feature(1500, 240);
        all[3].change = 180;
        let cues = [SubtitleCueInput {
            cue_index: 99,
            start_ms: 1450,
            end_ms: 1700,
            text: "插图".into(),
        }];
        let plan = select(&all, 40000, 4, &cues).unwrap();
        assert_eq!(plan.primary.len(), 2);
        assert!(plan
            .primary
            .iter()
            .any(|w| w.line == Some(1) && w.start_ms < 1500 && w.end_ms > 1500 && w.change));
        assert!(select(&all, 40000, 0, &[]).is_err());
        assert!(select(&all, 40000, 121, &[]).is_err());
        assert!(select(&all, 39000, 12, &[]).is_err());
    }
    #[test]
    fn consecutive_previews_do_not_overlap() {
        let all = [
            feature(0, 0),
            feature(500, 50),
            feature(1000, 100),
            feature(1500, 150),
        ];
        let result = select(&all, 2000, 4, &[]).unwrap();
        assert_eq!(result.primary.len(), 4);
        assert!(result
            .primary
            .windows(2)
            .all(|pair| pair[0].end_ms <= pair[1].start_ms));
    }
    #[test]
    fn long_timeline_preserves_coverage_and_caps() {
        let all = (0..1800)
            .map(|i| Feature {
                edges: i * 98765432198765,
                ..feature(i * 4000, 90)
            })
            .collect::<Vec<_>>();
        for n in [1, 5, 12, 48, 120] {
            let plan = select(&all, 7200000, n, &[]).unwrap();
            assert_eq!(plan.primary.len() + plan.optional.len(), usize::from(n));
            assert!(plan
                .primary
                .windows(2)
                .all(|w| w[0].end_ms <= w[1].start_ms));
            if n > 1 {
                assert!(plan.primary.first().unwrap().start_ms < 300000);
                assert!(plan.primary.last().unwrap().start_ms > 6900000);
            }
        }
    }
}
