export type SeekTrackRect = {
  left: number;
  width: number;
};

/** Convert a pointer position on the seek track into a clamped media time. */
export function getSeekPreviewTimeMs(
  clientX: number,
  track: SeekTrackRect,
  durationMs: number,
): number | null {
  if (
    !Number.isFinite(clientX) ||
    !Number.isFinite(track.left) ||
    !Number.isFinite(track.width) ||
    track.width <= 0 ||
    !Number.isFinite(durationMs) ||
    durationMs <= 0
  ) {
    return null;
  }

  const progress = Math.min(1, Math.max(0, (clientX - track.left) / track.width));
  return Math.round(progress * durationMs);
}

export function getSeekPreviewPercent(
  previewTimeMs: number,
  durationMs: number,
): number | null {
  if (
    !Number.isFinite(previewTimeMs) ||
    !Number.isFinite(durationMs) ||
    durationMs <= 0
  ) {
    return null;
  }

  return Math.min(100, Math.max(0, (previewTimeMs / durationMs) * 100));
}

/** Keep the hover bubble inside the seek track at both media edges. */
export function getSeekPreviewTooltipPercent(
  percent: number,
  edgePaddingPercent = 8,
): number | null {
  if (!Number.isFinite(percent) || !Number.isFinite(edgePaddingPercent)) {
    return null;
  }

  const padding = Math.min(49, Math.max(0, edgePaddingPercent));
  return Math.min(100 - padding, Math.max(padding, percent));
}

// Widths reserve a full 192px centre frame, 128px per neighbour and a border.
// Request near frames first. Leave the full decode window inside the permitted
// range, so a ticking playhead does not cause a fresh query every 200ms.
export function neighboringTimes(center: number, width: number, duration: number, max: number) {
  if (width < 450 || !Number.isFinite(width) || !Number.isSafeInteger(center) ||
      !Number.isSafeInteger(max) || center < 0 || center > max || !(duration > center)) return [];
  const step = duration < 60_000 ? 1_000 : duration < 600_000 ? 2_000 :
    duration < 3_600_000 ? 5_000 : 10_000;
  const offsets = width >= 706 ? [-1, 1, -2, 2] : [-1, 1];
  return offsets.map((offset) => center + offset * step)
    .filter((time) => time >= 0 && time + 250 <= max && time + 250 < duration);
}
