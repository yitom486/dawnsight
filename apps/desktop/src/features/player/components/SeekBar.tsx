import { memo, type PointerEvent, useMemo, useRef, useState } from "react";
import { ListTree } from "lucide-react";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { Button } from "@dawnsight/ui/button";
import { cn } from "@dawnsight/ui/utils";
import { usePairedWorkspace } from "@/layouts/useRightPanelSize";
import { useUiStore } from "../uiStore";
import { useTimelineMarkers } from "./TimelineMarkers";
import { timelineIndex, type TimelineItem } from "./timeline";

import { useMediaInfoQuery } from "@/features/media";
import { formatTime } from "@/lib/format";

import { usePlayerStore } from "../store";
import { SeekPicturePreview, SeekPreviewTooltip } from "./SeekPreviewTooltip";
import { projectChapterMarkers } from "./chapterMarkers";
import { PlayerSlider } from "./PlayerSlider";
import {
  getSeekPreviewPercent,
  getSeekPreviewTimeMs,
  getSeekPreviewTooltipPercent,
} from "./seekPreview";

function TimelineToggle() {
  const paired = usePairedWorkspace();
  const chat = useChatUiStore((s) => s.chatOpen);
  const opened = useUiStore((s) => s.sidebarOpen && s.sidebarTab === "timeline");
  const visible = opened && (!chat || paired);
  return (
    <Button type="button" size="icon" variant="ghost"
      aria-label={visible ? "收起时间轴" : "打开时间轴"} aria-pressed={visible}
      title="时间轴 · 按章节、笔记或台词定位"
      className="hidden size-8 shrink-0 text-player-control-foreground/80 hover:bg-player-control-hover hover:text-player-control-foreground aria-pressed:text-playback-accent @[740px]/player:inline-flex"
      onClick={() => {
        if (visible) return useUiStore.getState().setSidebarOpen(false);
        if (!paired) useChatUiStore.getState().closeChat();
        useUiStore.getState().setSidebarTab("timeline");
      }}>
      <ListTree />
    </Button>
  );
}

type Tick = { at: number; kind: TimelineItem["kind"]; title: string | null; percent: number };

// Keep dense transcript matches cheap to render. The results list and
// pointer lookup use every match, even when neighbouring ticks share a pixel.
const SeekTicks = memo(function SeekTicks({ ticks }: { ticks: Tick[] }) {
  let previous = -1;
  return (
    <div className="pointer-events-none absolute inset-x-0 top-1/2 z-10 h-3 -translate-y-1/2" aria-hidden>
      {ticks.map((tick) => {
        const bucket = Math.round(tick.percent * 3);
        if (previous === bucket) return null;
        previous = bucket;
        return (
          <span key={bucket} data-timeline-marker={tick.kind}
            className={cn(
              "absolute top-1/2 h-2.5 w-0.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-player-control-foreground/70",
              tick.kind === "note" && "size-1.5 bg-ai ring-1 ring-player-surface",
              tick.kind === "ai" && "bg-ai",
              tick.kind === "cue" && "size-1 bg-playback-accent",
            )}
            style={{ left: `${tick.percent}%` }}
          />
        );
      })}
    </div>
  );
});

export function SeekBar() {
  const trackRef = useRef<HTMLDivElement>(null);
  const [pointer, setPointer] = useState<{ at: number; session: number; revision: number } | null>(null);
  const status = usePlayerStore((s) => s.status);
  const path = usePlayerStore((s) => s.currentFile);
  const session = usePlayerStore((s) => s.formatSession);
  const revision = usePlayerStore((s) => s.revision);
  const dragging = usePlayerStore((s) => s.isSeeking);
  const replaying = usePlayerStore((s) => Boolean(s.replay));
  const fullscreen = useUiStore((s) => s.fullscreen);
  const above = usePlayerStore((s) => Boolean(s.underlay));
  const position = usePlayerStore((s) => s.isSeeking ? s.seekOriginMs ?? -1 : s.currentTimeMs);
  const projection = useTimelineMarkers(path);
  const results = projection?.items;
  const showLater = projection?.showLater ?? false;
  const episodeReady = usePlayerStore((s) => !s.replay?.episodeLabel || s.replay.episodePositionMs != null);
  const currentTimeMs = usePlayerStore((s) => s.isSeeking ? s.currentTimeMs : s.replay?.episodePositionMs ?? s.currentTimeMs);
  const durationMs = usePlayerStore((s) => s.replay?.episodeDurationMs ?? s.durationMs);
  const durationHintMs = usePlayerStore((s) => s.durationHintMs);
  const setSeeking = usePlayerStore((s) => s.setSeeking);
  const setPreviewTime = usePlayerStore((s) => s.setPreviewTime);
  const seek = usePlayerStore((s) => s.seek);
  const mediaInfo = useMediaInfoQuery();

  // Prefer the playback clock, then the online hint, then local metadata.
  const probeDuration = mediaInfo.data?.durationMs ?? 0;
  const effectiveDuration =
    durationMs > 0
      ? durationMs
      : (durationHintMs ?? 0) > 0
        ? (durationHintMs as number)
        : probeDuration > 0
          ? probeDuration
          : 0;

  const canSeek =
    status !== "Idle" &&
    status !== "Loading" &&
    status !== "Error";
  const ready = canSeek && episodeReady && effectiveDuration > 0;
  const value = Math.min(currentTimeMs, effectiveDuration || 0);
  // Pointer capture may take the cursor outside the track during a drag.
  // Use exactly the slider's pending value, including touch gestures.
  const previewTimeMs = dragging ? value :
    pointer?.session === session && pointer.revision === revision ? pointer.at : null;
  const ticks = useMemo<Tick[]>(() => {
    if (replaying || !ready) return [];
    if (results) return results.map(({ at, title, kind }) => ({
      at, kind, title, percent: (at / effectiveDuration) * 100,
    }));
    return projectChapterMarkers(mediaInfo.data?.chapters, effectiveDuration).map((marker) => ({
      at: marker.positionMs, title: marker.title, kind: "chapter", percent: marker.percent,
    }));
  }, [replaying, ready, results, mediaInfo.data?.chapters, effectiveDuration]);
  const times = useMemo(() => ticks.map((tick) => tick.at), [ticks]);
  const tickIndex = previewTimeMs == null ? -1 : timelineIndex(times, previewTimeMs);
  const hover = ticks[tickIndex];
  const title = above && hover && (results || hover.at <= position) &&
    (hover.kind === "chapter" || hover.kind === "ai" || (previewTimeMs ?? 0) - hover.at <= 5000)
    ? hover.title : null;
  const max = Math.min(effectiveDuration - 1, showLater ? Infinity : position);
  // Group small movements, but never take a picture from the preceding chapter.
  const target = previewTimeMs !== null && previewTimeMs <= max && above && !replaying && path
    ? Math.max(hover?.at ?? 0, Math.floor(previewTimeMs / 250) * 250)
    : null;
  const last = Math.min(max, (ticks[tickIndex + 1]?.at ?? effectiveDuration) - 1);
  const previewPercent =
    previewTimeMs === null
      ? null
      : getSeekPreviewPercent(previewTimeMs, effectiveDuration);
  const previewTooltipPercent =
    previewPercent === null
      ? null
      : getSeekPreviewTooltipPercent(previewPercent);

  const handlePointerMove = (event: PointerEvent<HTMLDivElement>) => {
    if (!ready || event.pointerType === "touch") {
      setPointer(null);
      return;
    }

    const track = event.currentTarget.getBoundingClientRect();
    const at = getSeekPreviewTimeMs(event.clientX, track, effectiveDuration);
    setPointer(at === null ? null : { at, session, revision });
  };

  return (
    <div className="flex min-w-0 flex-1 items-center gap-1.5 @[540px]/player:gap-2">
      <span
        title="← / → 后退或快进 5 秒"
        className="min-w-9 shrink-0 text-center text-xs font-medium tabular-nums text-player-control-foreground"
      >
        {!above && ready && previewTimeMs !== null ? (
          <span role="tooltip" className="text-playback-accent">{formatTime(previewTimeMs)}</span>
        ) : formatTime(currentTimeMs)}
      </span>
      <div
        className="relative min-w-0 flex-1"
        ref={trackRef}
        data-slot="seek-track"
        onPointerCancel={() => { setPointer(null); setSeeking(false); }}
        onPointerMove={handlePointerMove}
        onPointerLeave={() => setPointer(null)}
      >
        {ready && above && previewPercent !== null && !dragging && (
          <span
            aria-hidden
            data-preview-position=""
            className="pointer-events-none absolute bottom-1/2 z-10 h-[18px] w-px -translate-x-1/2 bg-player-control-foreground/70 after:absolute after:bottom-0 after:left-1/2 after:size-1.5 after:-translate-x-1/2 after:translate-y-1/2 after:rounded-full after:bg-player-control-foreground"
            style={{ left: `${previewPercent}%` }}
          />
        )}
        {above && ready && previewTooltipPercent !== null && previewTimeMs !== null ? (
          target !== null ? (
            <SeekPicturePreview key={`${session}:${revision}:${dragging}:${showLater}:${hover?.at}`}
              track={trackRef} target={target} last={last} max={max} duration={effectiveDuration}
              showLater={showLater} dragging={dragging} title={title}
              time={previewTimeMs} percent={previewTooltipPercent} />
          ) : (
            <SeekPreviewTooltip title={title} time={previewTimeMs} percent={previewTooltipPercent} />
          )
        ) : null}
        <SeekTicks ticks={ticks} />
        <PlayerSlider
          className="w-full min-w-0"
          min={0}
          max={Math.max(effectiveDuration, 1)}
          step={100}
          value={value}
          disabled={!ready}
          onValueChange={(next) => {
            setSeeking(true);
            setPreviewTime(Array.isArray(next) ? (next[0] ?? 0) : next);
          }}
          onValueCommitted={(next) => {
            setPointer(null);
            void seek(Array.isArray(next) ? (next[0] ?? 0) : next);
          }}
          aria-label="进度"
          aria-valuetext={`${formatTime(value)} / ${formatTime(effectiveDuration)}`}
        />
      </div>
      <span className="hidden min-w-9 shrink-0 text-center text-xs @[500px]/player:inline tabular-nums text-player-control-foreground/70">
        {formatTime(effectiveDuration)}
      </span>
      {path && ready && !fullscreen && !replaying && <TimelineToggle />}
    </div>
  );
}
