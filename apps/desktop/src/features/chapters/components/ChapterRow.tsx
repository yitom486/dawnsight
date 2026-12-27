import { useQuery } from "@tanstack/react-query";
import { memo, useEffect, useRef, useState, type Ref } from "react";

import { Button } from "@dawnsight/ui/button";
import { Progress } from "@dawnsight/ui/progress";
import { cn } from "@dawnsight/ui/utils";
import { formatTime } from "@/lib/format";
import type { MediaChapter } from "@dawnsight/contracts";
import { chapterAssetKey, getChapterAsset, type ChapterDraftSnapshot } from "../api";

/** The persisted cover may be later than the current scene. Only consider
 * timestamped assets from this chapter, preferring the cover over evidence. */
export function chapterImageRef(chapter: ChapterDraftSnapshot, positionMs: number) {
  const { detail, startMs, endMs } = chapter;
  if (!detail || chapter.status !== "generated" || !Number.isFinite(positionMs) ||
      !Number.isFinite(startMs) || !Number.isFinite(endMs) || startMs < 0 ||
      positionMs < startMs || endMs <= startMs) return null;

  let evidence: string | null = null;
  for (const { resourceRef, capturedAtMs } of detail.assets) {
    if (!/^chapter-asset:[1-9]\d*$/.test(resourceRef) ||
        !Number.isSafeInteger(capturedAtMs) || capturedAtMs < startMs ||
        capturedAtMs >= endMs || capturedAtMs > positionMs) continue;
    if (resourceRef === detail.coverAssetRef) return resourceRef;
    if (!evidence && detail.evidenceAssetRefs.includes(resourceRef)) evidence = resourceRef;
  }
  return evidence;
}

export function useChapterImage(resourceRef: string | null) {
  return useQuery({
    queryKey: chapterAssetKey(resourceRef),
    queryFn: () => resourceRef ? getChapterAsset(resourceRef) : null,
    enabled: Boolean(resourceRef),
    staleTime: Infinity,
    retry: false,
  });
}

// The bridge returns the entire image. Avoid fetching offscreen rows or
// decoding their images just because the user opened a long chapter list.
const ChapterThumbnail = memo(function ChapterThumbnail({
  resourceRef,
  index,
}: {
  resourceRef: string;
  index: number;
}) {
  const anchor = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!anchor.current || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(([entry]) => setVisible(entry.isIntersecting));
    observer.observe(anchor.current);
    return () => observer.disconnect();
  }, []);
  const { data } = useChapterImage(visible ? resourceRef : null);
  return <ChapterPicture anchor={anchor} index={index} src={data ? `data:${data.mime};base64,${data.data}` : null} />;
});

function ChapterPicture({ index, src, anchor, active }: {
  index: number;
  src?: string | null;
  anchor?: Ref<HTMLSpanElement>;
  active?: boolean;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  return (
    <span ref={anchor} aria-hidden className={cn(
      "relative grid aspect-video w-20 shrink-0 place-items-center overflow-hidden rounded-md bg-muted text-xs font-medium tabular-nums text-muted-foreground @[320px]/chapters:w-24",
      active && "bg-playback-accent/15 text-playback-accent",
    )}>
      {String(index + 1).padStart(2, "0")}
      {src && src !== failed && (
        <img
          alt=""
          className="absolute inset-0 size-full object-cover"
          decoding="async"
          src={src}
          onError={() => setFailed(src)}
        />
      )}
    </span>
  );
}

type ChapterRowProps = {
  chapter: MediaChapter;
  index: number;
  endMs?: number | null;
  active: boolean;
  positionMs: number;
  selected?: boolean;
  statusLabel?: string;
  imageRef?: string | null;
  buttonRef?: Ref<HTMLButtonElement>;
  onPreview?: (index: number | null) => void;
  previewSrc?: string | null;
  disabled?: boolean;
  onClick: (index: number) => void;
};

export const ChapterRow = memo(function ChapterRow({
  chapter, index, endMs, active, positionMs, selected, statusLabel, imageRef,
  buttonRef, onPreview, previewSrc, disabled, onClick,
}: ChapterRowProps) {
  const { startMs } = chapter;
  const hasEnd = endMs != null && Number.isFinite(endMs) && endMs > startMs;
  const progress = active && hasEnd ? 100 * (positionMs - startMs) / (endMs - startMs) : null;

  return (
    <div className="relative">
      <Button
        ref={buttonRef}
        type="button"
        variant="ghost"
        size="sm"
        className={cn(
          "h-auto w-full scroll-mt-12 items-center justify-start gap-2.5 whitespace-normal rounded-lg border border-transparent p-2 text-left text-xs font-normal",
          selected && "border-ai/40 bg-ai/10 hover:bg-ai/15",
          active && "bg-playback-accent/10 hover:bg-playback-accent/15",
        )}
        aria-pressed={selected}
        aria-current={active ? "true" : undefined}
        disabled={disabled}
        onPointerEnter={(event) => {
          if (event.pointerType !== "touch") onPreview?.(index);
        }}
        onPointerLeave={() => onPreview?.(null)}
        onPointerCancel={() => onPreview?.(null)}
        onFocus={() => onPreview?.(index)}
        onBlur={() => onPreview?.(null)}
        onClick={() => onClick(index)}
      >
        {imageRef ? (
          <ChapterThumbnail key={imageRef} resourceRef={imageRef} index={index} />
        ) : onPreview ? (
          <ChapterPicture index={index} src={previewSrc} active={active} />
        ) : (
          <span aria-hidden className={cn(
            "grid size-9 shrink-0 place-items-center rounded-md bg-muted text-xs font-semibold tabular-nums text-muted-foreground",
            active && "bg-playback-accent/15 text-playback-accent",
          )}>{String(index + 1).padStart(2, "0")}</span>
        )}
        <span className="min-w-0 flex-1 space-y-1">
          <span className="block break-words text-sm font-medium">{chapter.title?.trim() || `章节 ${index + 1}`}</span>
          <span className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
            <span className={cn("tabular-nums", active && "text-playback-accent")}>
              {formatTime(startMs)}{hasEnd && ` – ${formatTime(endMs)}`}
            </span>
            {statusLabel && <span>{statusLabel}</span>}
            {active && <span className="sr-only">（当前章节）</span>}
          </span>
        </span>
      </Button>
      {progress !== null && (
        <Progress
          aria-label="当前章节进度"
          value={progress}
          className="pointer-events-none absolute inset-x-2 bottom-0 [&_[data-slot=progress-track]]:h-0.5 [&_[data-slot=progress-indicator]]:bg-playback-accent motion-reduce:[&_[data-slot=progress-indicator]]:transition-none"
        />
      )}
    </div>
  );
});
