import { describe, expect, it } from "vitest";

import {
  getSeekPreviewPercent,
  getSeekPreviewTimeMs,
  getSeekPreviewTooltipPercent,
  neighboringTimes,
} from "./seekPreview";

describe("seek preview helpers", () => {
  it("sizes the strip to the actual track, with conservative intervals for long films", () => {
    expect(neighboringTimes(40_000, 449, 100_000, 90_000)).toEqual([]);
    expect(neighboringTimes(40_000, 450, 100_000, 90_000)).toEqual([38_000, 42_000]);
    expect(neighboringTimes(40_000, 705, 700_000, 90_000)).toEqual([35_000, 45_000]);
    expect(neighboringTimes(40_000, 706, 7_200_000, 90_000)).toEqual([30_000, 50_000, 20_000, 60_000]);
  });

  it("never fills a side with future, negative, or end-of-file samples", () => {
    expect(neighboringTimes(0, 780, 10_000, 1250)).toEqual([1000]);
    expect(neighboringTimes(0, 780, 10_000, 1249)).toEqual([]);
    expect(neighboringTimes(9000, 780, 10_000, 9999)).toEqual([8000, 7000]);
    expect(neighboringTimes(5000, 780, 10_000, 4999)).toEqual([]);
  });

  it("maps pointer positions to clamped media time", () => {
    const track = { left: 100, width: 400 };

    expect(getSeekPreviewTimeMs(100, track, 120_000)).toBe(0);
    expect(getSeekPreviewTimeMs(300, track, 120_000)).toBe(60_000);
    expect(getSeekPreviewTimeMs(700, track, 120_000)).toBe(120_000);
    expect(getSeekPreviewTimeMs(20, track, 120_000)).toBe(0);
  });

  it("returns no preview when the track or duration is unavailable", () => {
    expect(getSeekPreviewTimeMs(200, { left: 0, width: 0 }, 120_000)).toBeNull();
    expect(getSeekPreviewTimeMs(200, { left: 0, width: 400 }, 0)).toBeNull();
    expect(getSeekPreviewPercent(60_000, 120_000)).toBe(50);
    expect(getSeekPreviewPercent(180_000, 120_000)).toBe(100);
    expect(getSeekPreviewPercent(60_000, 0)).toBeNull();
  });

  it("keeps the preview bubble inside the seek track edges", () => {
    expect(getSeekPreviewTooltipPercent(0)).toBe(8);
    expect(getSeekPreviewTooltipPercent(50)).toBe(50);
    expect(getSeekPreviewTooltipPercent(100)).toBe(92);
    expect(getSeekPreviewTooltipPercent(0, 60)).toBe(49);
    expect(getSeekPreviewTooltipPercent(Number.NaN)).toBeNull();
  });
});
