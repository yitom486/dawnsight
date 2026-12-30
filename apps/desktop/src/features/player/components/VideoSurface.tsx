/** Native video surface host.
 *
 * - Legacy child-window (mpv / X11): opaque placeholder whose rect maps to child HWND/XID.
 * - Underlay GPU mode (Alhazen on Wayland / macOS / Windows DComp): transparent punch-through
 *   exposing hardware-decoded GPU video directly beneath React overlays (subtitles, glass HUD,
 *   click/double-click interaction, modals, and AI overlays).
 */

import { useEffect, useRef } from "react";
import { Pause } from "lucide-react";

import { setNativeAss } from "../api";
import { renderAss } from "./AssOverlay";
import { PlayerWelcome } from "./PlayerWelcome";
import { cn } from "@dawnsight/ui/utils";
import { formatPlayerError } from "@/lib/format";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { useUiStore } from "../uiStore";
import { useVideoSurface } from "../hooks/useVideoSurface";

export function VideoSurface({ onOpenOnline }: { onOpenOnline: () => void }) {
  const { surfaceRef, showEmpty, underlayActive } = useVideoSurface();
  const openFile = usePlayerStore((s) => s.openFile);
  const togglePlayPause = usePlayerStore((s) => s.togglePlayPause);
  const busy = usePlayerStore((s) => s.busy);
  const status = usePlayerStore((s) => s.status);
  const rate = usePlayerStore((s) => s.rate);
  const error = usePlayerStore((s) => s.error);
  const activeSubtitles = usePlayerStore((s) => s.activeSubtitles);
  const subtitleVisible = useTrackStore((s) => s.subtitleVisible);
  const nativeAss = usePlayerStore((s) => s.nativeAss);
  const activeAss = usePlayerStore((s) => s.activeAss);
  const caption = useTrackStore((s) => s.captionStyle);
  const fullscreen = useUiStore((s) => s.fullscreen);
  const toggleFullscreen = useUiStore((s) => s.toggleFullscreen);
  const clickTimerRef = useRef<number | null>(null);

  const useNative = underlayActive && !showEmpty && subtitleVisible && caption.useAss !== false;
  useEffect(() => {
    setNativeAss(useNative);
    return () => setNativeAss(false);
  }, [useNative]);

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
      onClick={handleVideoClick}
      className={cn(
        "relative min-h-0 flex-1 select-none",
        underlayActive && !showEmpty
          ? "cursor-pointer bg-transparent group-has-[[data-cinema-idle]]/cinema:cursor-none"
          : "bg-player-surface",
      )}
      aria-label="Native video surface"
    >
      {showEmpty ? (
        <PlayerWelcome
          busy={busy}
          error={status === "Error" ? errorText || "打开失败，请重新选择视频。" : null}
          onOpenFile={() => void openFile()}
          onOpenOnline={onOpenOnline}
        />
      ) : underlayActive ? (
        <>
          {status === "Paused" && !fullscreen && (
            <div className="pointer-events-none absolute left-4 top-4 z-20 flex items-center gap-2 rounded-full border border-player-control-foreground/15 bg-player-surface/60 px-3 py-1 text-xs font-medium text-player-control-foreground shadow-lg backdrop-blur-md">
              <Pause className="size-3.5 fill-current text-playback-accent" aria-hidden />
              <span>已暂停</span>
              {rate !== 1 && (
                <span className="rounded bg-player-control-foreground/15 px-1.5 py-0.5 text-[11px] tabular-nums">
                  {rate}x
                </span>
              )}
            </div>
          )}

          {subtitleVisible && !(useNative && nativeAss) && activeSubtitles.length > 0 ? (
            <div className="pointer-events-none absolute inset-0 z-20 [container-type:size]">
              {renderAss(activeAss, activeSubtitles, caption) ?? (
                <div
                  data-slot="subtitle-overlay"
                  className={cn(
                    "absolute inset-x-[5%] flex flex-col items-center gap-[0.1em] text-center font-semibold leading-[1.32] text-player-control-foreground",
                    "motion-safe:transition-[bottom] motion-safe:duration-150",
                    caption.size === "small" && "text-[clamp(16px,min(2cqw,3.7cqh),48px)]",
                    caption.size === "normal" && "text-[clamp(18px,min(2.5cqw,4.6cqh),64px)]",
                    caption.size === "large" && "text-[clamp(20px,min(3.1cqw,5.7cqh),80px)]",
                    caption.position === "low" && "[--caption-margin:3cqh]",
                    caption.position === "normal" && "[--caption-margin:7cqh]",
                    caption.position === "high" && "[--caption-margin:16cqh]",
                    "bottom-[max(var(--caption-margin),calc(var(--player-bar-clearance,0px)+var(--preview-clearance,0px)))]",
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
              )}
            </div>
          ) : null}
        </>
      ) : null}
    </div>
  );
}
