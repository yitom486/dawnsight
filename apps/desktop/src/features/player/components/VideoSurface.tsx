/** Native video surface host.
 *
 * - Legacy child-window (mpv / X11): opaque placeholder whose rect maps to child HWND/XID.
 * - Underlay GPU mode (Alhazen on Wayland / macOS / Windows DComp): transparent punch-through
 *   exposing hardware-decoded GPU video directly beneath React overlays (subtitles, glass HUD,
 *   click/double-click interaction, modals, and AI overlays).
 */

import { useRef, useState } from "react";
import { FolderOpen, Pause, Play } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import { cn } from "@dawnsight/ui/utils";
import { formatPlayerError } from "@/lib/format";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { useUiStore } from "../uiStore";
import { useVideoSurface } from "../hooks/useVideoSurface";

export function VideoSurface() {
  const { surfaceRef, showEmpty, underlayActive } = useVideoSurface();
  const openFile = usePlayerStore((s) => s.openFile);
  const togglePlayPause = usePlayerStore((s) => s.togglePlayPause);
  const busy = usePlayerStore((s) => s.busy);
  const status = usePlayerStore((s) => s.status);
  const rate = usePlayerStore((s) => s.rate);
  const error = usePlayerStore((s) => s.error);
  const activeSubtitles = usePlayerStore((s) => s.activeSubtitles);
  const caption = useTrackStore((s) => s.captionStyle);
  const toggleFullscreen = useUiStore((s) => s.toggleFullscreen);
  const [hovered, setHovered] = useState(false);
  const clickTimerRef = useRef<number | null>(null);

  const errorText = formatPlayerError(error);

  const handleVideoClick = () => {
    if (!underlayActive || showEmpty) return;
    if (clickTimerRef.current !== null) {
      window.clearTimeout(clickTimerRef.current);
      clickTimerRef.current = null;
      void toggleFullscreen();
      return;
    }
    clickTimerRef.current = window.setTimeout(() => {
      clickTimerRef.current = null;
      void togglePlayPause();
    }, 220);
  };

  return (
    <div
      ref={surfaceRef}
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onClick={handleVideoClick}
      className={cn(
        "relative min-h-0 flex-1 select-none",
        underlayActive ? "bg-transparent cursor-pointer" : "bg-player-surface",
      )}
      aria-label="Native video surface"
    >
      {showEmpty ? (
        <Button
          type="button"
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={(e) => {
            e.stopPropagation();
            void openFile();
          }}
          className="absolute inset-0 h-auto w-full flex-col justify-center gap-4 rounded-none p-0 text-muted-foreground font-normal transition-colors hover:bg-player-control-hover/40 hover:text-foreground disabled:opacity-60"
        >
          <FolderOpen className="size-24 stroke-[1.25]" aria-hidden />
          <div className="px-6 text-center">
            <p className="text-base font-medium text-foreground">
              {status === "Error" ? "打开失败，点击重新选择" : "打开视频"}
            </p>
            <p className="mt-1 max-w-sm text-sm text-muted-foreground">
              {status === "Error"
                ? errorText
                : "点击选择本地文件，同目录视频会加入播放列表"}
            </p>
          </div>
        </Button>
      ) : underlayActive ? (
        <>
          {/* Hover glass status pill floating directly above live GPU video */}
          <div
            className={cn(
              "pointer-events-none absolute left-4 top-4 z-20 flex items-center gap-2 rounded-full border border-white/15 bg-black/50 px-3 py-1 text-xs font-medium text-white/95 shadow-lg backdrop-blur-md transition-opacity duration-200",
              hovered || status === "Paused" ? "opacity-100" : "opacity-0",
            )}
          >
            {status === "Playing" ? (
              <Play className="size-3.5 fill-current text-sky-400" aria-hidden />
            ) : (
              <Pause className="size-3.5 fill-current text-amber-300" aria-hidden />
            )}
            <span>{status === "Playing" ? "Alhazen GPU" : "已暂停"}</span>
            {rate !== 1 ? (
              <span className="rounded bg-white/15 px-1.5 py-0.5 text-[11px] tabular-nums">
                {rate}x
              </span>
            ) : null}
          </div>

          {activeSubtitles.length > 0 ? (
            <div className="pointer-events-none absolute inset-0 z-20 [container-type:size]">
              <div
                data-slot="subtitle-overlay"
                className={cn(
                  "absolute inset-x-[5%] flex flex-col items-center gap-[0.1em] text-center font-semibold leading-[1.32] text-white",
                  "motion-safe:transition-[bottom] motion-safe:duration-150",
                  caption.size === "small" && "text-[clamp(16px,min(2cqw,3.7cqh),48px)]",
                  caption.size === "normal" && "text-[clamp(18px,min(2.5cqw,4.6cqh),64px)]",
                  caption.size === "large" && "text-[clamp(20px,min(3.1cqw,5.7cqh),80px)]",
                  caption.position === "low" && "[--caption-margin:3cqh]",
                  caption.position === "normal" && "[--caption-margin:7cqh]",
                  caption.position === "high" && "[--caption-margin:16cqh]",
                  "bottom-[max(var(--caption-margin),var(--player-bar-clearance,0px))]",
                )}
              >
                {activeSubtitles.map((line, i) => (
                  <p
                    key={i}
                    onClick={(e) => e.stopPropagation()}
                    className={cn(
                      "pointer-events-auto max-w-full select-text whitespace-pre-line break-words text-balance",
                      "[paint-order:stroke_fill] [-webkit-text-stroke:0.095em_var(--player-surface)]",
                      "[text-shadow:0_0.06em_0.13em_var(--player-surface)]",
                      caption.background && "rounded-md bg-player-surface/65 px-[0.45em] py-[0.08em]",
                    )}
                  >
                    {line}
                  </p>
                ))}
              </div>
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
