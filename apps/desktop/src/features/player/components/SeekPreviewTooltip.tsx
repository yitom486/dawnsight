import { useEffect, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { cn } from "@dawnsight/ui/utils";
import { formatTime } from "@/lib/format";
import { useFramePreview, usePreviewNeighbors } from "../hooks/useFramePreview";
import { neighboringTimes } from "./seekPreview";

type Position = {
  time: number;
  percent: number;
  title: string | null;
  above: boolean;
};

type Picture = { time: number; src: string };

type PreviewProps = Position & {
  track: RefObject<HTMLDivElement | null>;
  target: number;
  last: number;
  max: number;
  duration: number;
  showLater: boolean;
  dragging: boolean;
};

function Neighbor({ picture }: { picture: Picture }) {
  return (
    <span className="relative block w-32 shrink-0 overflow-hidden bg-player-surface">
      <img src={picture.src} alt="" decoding="async"
        className="size-full object-cover opacity-80" onError={(e) => { e.currentTarget.hidden = true; }} />
      <span className="absolute inset-x-0 bottom-0 bg-linear-to-t from-player-surface/85 to-transparent px-2 pt-4 pb-1 text-center text-xs tabular-nums text-player-control-foreground">
        {formatTime(picture.time)}
      </span>
    </span>
  );
}

/** Anchor the selected image, not the midpoint of the strip. At a file edge
 * or the spoiler boundary all available neighbours can be on the same side. */
export function SeekPreviewTooltip({
  time, percent, title, above, src, sample, neighbors = [], onError,
}: Position & {
  src?: string | null;
  sample?: number | null;
  neighbors?: Picture[];
  onError?: () => void;
}) {
  const before = neighbors.filter((p) => p.time < time);
  const after = neighbors.filter((p) => p.time >= time);
  const strip = neighbors.length > 0;
  const left = strip
    ? `clamp(0px, calc(${percent}% - ${97 + before.length * 128}px), max(0px, 100% - ${194 + neighbors.length * 128}px))`
    : title || src ? `clamp(min(6.25rem, 50%), ${percent}%, max(50%, 100% - 6.25rem))` : `${percent}%`;

  return (
    <span
      className={cn(
        "pointer-events-none absolute z-20 flex w-max max-w-full flex-col overflow-hidden rounded-lg border border-border/70 bg-popover text-xs text-popover-foreground shadow-lg",
        !strip && "-translate-x-1/2",
        above ? "bottom-full mb-2" : "top-full mt-2",
      )}
      data-seek-preview-placement={above ? "above" : "below"}
      role="tooltip"
      style={{ left }}
    >
      {src && (
        <span aria-hidden className="flex h-[var(--preview-image-height)] overflow-hidden bg-player-surface">
          {before.map((picture) => <Neighbor key={picture.time} picture={picture} />)}
          <span className={cn("relative w-48 min-w-0", strip && "z-10 border-2 border-playback-accent")}>
            <img data-seek-frame="" alt="" decoding="async" src={src} onError={onError}
              className="size-full object-contain" />
            {sample != null && Math.abs(time - sample) >= 1000 && (
              <span className="absolute bottom-1 left-1 rounded bg-player-surface/80 px-1 text-xs tabular-nums text-player-control-foreground">
                {formatTime(sample)}
              </span>
            )}
          </span>
          {after.map((picture) => <Neighbor key={picture.time} picture={picture} />)}
        </span>
      )}
      <span className="flex min-w-0 items-center justify-center gap-2 px-2.5 py-1.5">
        <span className={cn("font-medium tabular-nums", strip && "text-playback-accent")}>{formatTime(time)}</span>
        {title && <span className={cn("truncate text-muted-foreground", strip ? "max-w-72" : "max-w-32")}>{title}</span>}
      </span>
    </span>
  );
}

export function SeekPicturePreview({
  track, target, last, max, duration, showLater, dragging, ...position
}: PreviewProps) {
  // A continuous drag never settles. Only sample its latest value while the
  // time label follows every slider change. Stop requesting side frames in motion.
  const latest = useRef(target);
  const [sample, setSample] = useState<number | null>(null);
  useEffect(() => { latest.current = target; }, [target]);
  const pending = dragging && target !== sample;
  useEffect(() => {
    if (!pending) return;
    const timer = window.setTimeout(() => setSample(latest.current), sample === null ? 75 : 160);
    return () => window.clearTimeout(timer);
  }, [pending, sample]);
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const bar = track.current;
    if (!bar) return;
    const measure = () => setWidth(bar.getBoundingClientRect().width);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(bar);
    return () => observer.disconnect();
  }, [track]);

  const frame = useFramePreview(dragging ? sample : target, last, showLater);
  const [broken, setBroken] = useState<string | null>(null);
  const src = broken === frame ? null : frame;
  const times = src && !pending ? neighboringTimes(target, width, duration, max) : [];
  const neighbors = usePreviewNeighbors(times, showLater);
  return (
    <SeekPreviewTooltip {...position} sample={sample} src={src} neighbors={neighbors}
      onError={() => setBroken(src)} />
  );
}
