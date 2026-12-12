//! Limits and sampling shared by the MCP schema and the still-image handler.
pub const DEFAULT_FRAMES: usize = 15;
pub const MAX_FRAMES: usize = 30;
pub const MAX_BYTES: usize = 6 * 1024 * 1024;
pub const MIN_FPS: f64 = 0.2;
pub const MAX_FPS: f64 = 12.0;
pub const MIN_WIDTH: u32 = 64;
pub const MAX_WIDTH: u32 = 3840;

/// Sample on both sides of the center without rounding the anchor to a whole second.
pub fn grid(center: u64, start: u64, end: u64, fps: f64) -> Vec<u64> {
    let mut times = vec![center];
    for step in 1..=(super::CAPTURE_MAX_SEC * MAX_FPS as u32) {
        let delta = (f64::from(step) * 1000.0 / fps).round() as u64;
        if delta > center.saturating_sub(start).max(end.saturating_sub(center)) {
            break;
        }
        if let Some(left) = center.checked_sub(delta).filter(|t| *t >= start) {
            times.push(left);
        }
        if let Some(right) = center.checked_add(delta).filter(|t| *t <= end) {
            times.push(right);
        }
    }
    times.sort_unstable();
    times
}

/// Reserve the anchor, then spread scene cuts and coverage across the remaining budget.
pub fn select(center: u64, grid: &[u64], cuts: &[u64], limit: usize) -> Vec<u64> {
    let mut selected = vec![center];
    for group in [cuts, grid] {
        let slots = limit.saturating_sub(selected.len());
        if slots == 0 {
            break;
        }
        let mut candidates: Vec<_> = group
            .iter()
            .copied()
            .filter(|t| selected.iter().all(|s| t.abs_diff(*s) >= 40))
            .collect();
        candidates.sort_unstable();
        candidates.dedup_by(|a, b| a.abs_diff(*b) < 40);
        if candidates.len() <= slots {
            selected.extend(candidates);
        } else if slots == 1 {
            if let Some(t) = candidates.into_iter().max_by_key(|t| t.abs_diff(center)) {
                selected.push(t);
            }
        } else {
            for i in 0..slots {
                selected.push(candidates[i * (candidates.len() - 1) / (slots - 1)]);
            }
        }
    }
    selected.sort_unstable();
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sampling_is_bounded_and_respects_the_anchor() {
        let grid = grid(7321, 321, 14321, 12.0);
        assert_eq!(grid.len(), 169);
        assert_eq!(select(7321, &grid, &[], 1), [7321]);
        let times = select(7321, &grid, &[520, 7511], 15);
        assert_eq!(times.len(), 15);
        for t in [321, 520, 7321, 7511, 14321] {
            assert!(times.contains(&t));
        }
        assert!(times.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
