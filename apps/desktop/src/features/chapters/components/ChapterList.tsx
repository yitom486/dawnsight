import { ChevronLeft, ChevronRight, LocateFixed } from "lucide-react";
import { useCallback, useMemo, useRef, useState } from "react";

import type { MediaChapter } from "@dawnsight/contracts";
import { Button } from "@dawnsight/ui/button";
import { useFramePreview } from "@/features/player/hooks/useFramePreview";
import { usePlayerStore } from "@/features/player/store";
import { ChapterRow } from "./ChapterRow";

/** Chapter lists can have gaps, missing ends, or overlapping export metadata.
 * Keep each preview inside both the declared chapter and the next boundary. */
function chapterRanges(chapters: MediaChapter[], durationMs: number) {
  const limit = durationMs > 0 ? durationMs : Infinity;
  const sorted = chapters
    .filter(({ startMs }) => Number.isSafeInteger(startMs) && startMs >= 0 && startMs < limit)
    .sort((a, b) => a.startMs - b.startMs);
  return sorted.map((chapter, index) => {
    const end = Math.min(chapter.endMs ?? Infinity, sorted[index + 1]?.startMs ?? Infinity, limit);
    return { ...chapter, endMs: Number.isFinite(end) ? end : null };
  });
}

export function ChapterList({ chapters, local, positionMs, seek }: {
  chapters: MediaChapter[];
  local: boolean;
  positionMs: number;
  seek: (ms: number) => unknown;
}) {
  const durationMs = usePlayerStore((s) => s.durationMs);
  const busy = usePlayerStore((s) => s.isSeeking || s.busy);
  const ranges = useMemo(() => chapterRanges(chapters, durationMs), [chapters, durationMs]);
  const current = useRef<HTMLButtonElement>(null);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  const target = previewIndex == null ? null : ranges[previewIndex];
  const canNavigate = !busy && Number.isFinite(positionMs) && positionMs >= 0;
  const maxMs = Math.min(positionMs, (target?.endMs ?? 0) - 1);
  const canPreview = local && canNavigate && durationMs > 0 && target &&
    Number.isSafeInteger(maxMs) && maxMs >= target.startMs;
  const frame = useFramePreview(canPreview ? target.startMs : null, maxMs);

  const next = ranges.findIndex((c) => c.startMs > positionMs);
  const before = (next < 0 ? ranges.length : next) - 1;
  const end = ranges[before]?.endMs;
  const active = end == null || positionMs < end ? before : -1;
  const previous = active === -1 ? before : active - 1;
  const jump = useCallback((index: number) => {
    if (canNavigate && ranges[index]) {
      setPreviewIndex(null);
      void seek(ranges[index].startMs);
    }
  }, [canNavigate, ranges, seek]);

  return (
    <div className="relative shrink-0">
      <div className="sticky top-0 z-10 flex items-center gap-1 border-b border-border/70 bg-card px-3 py-1.5 text-xs text-muted-foreground">
        <span className="tabular-nums">
          {active >= 0 ? <><span className="font-medium text-playback-accent">{active + 1}</span> / </> : "共 "}
          {ranges.length} 章
        </span>
        <Button type="button" size="icon" variant="ghost" className="size-7" disabled={active < 0}
          aria-label="定位当前章节" title="定位当前章节"
          onClick={() => {
            current.current?.scrollIntoView({ block: "center" });
            current.current?.focus({ preventScroll: true });
          }}>
          <LocateFixed aria-hidden />
        </Button>
        <div className="ml-auto flex gap-0.5">
          <Button type="button" size="sm" variant="ghost" className="h-7 gap-0.5 px-1.5 text-xs"
            disabled={!canNavigate || previous < 0} onClick={() => jump(previous)}>
            <ChevronLeft aria-hidden />上一章
          </Button>
          <Button type="button" size="sm" variant="ghost" className="h-7 gap-0.5 px-1.5 text-xs"
            disabled={!canNavigate || next < 0} onClick={() => jump(next)}>
            下一章<ChevronRight aria-hidden />
          </Button>
        </div>
      </div>
      <div className="@container/chapters space-y-1 p-2">
        {ranges.map((chapter, index) => (
          <ChapterRow
            key={`${chapter.id}-${chapter.startMs}`}
            buttonRef={index === active ? current : undefined}
            chapter={chapter}
            index={index}
            endMs={chapter.endMs}
            positionMs={index === active ? positionMs : -1}
            active={index === active}
            disabled={!canNavigate}
            onPreview={local ? setPreviewIndex : undefined}
            previewSrc={canPreview && index === previewIndex ? frame : null}
            onClick={jump}
          />
        ))}
      </div>
    </div>
  );
}
