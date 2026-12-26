import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { FullscreenToggleButton } from "@/layouts/AppShell";
import { cn } from "@dawnsight/ui/utils";

import { usePlaybackChromeReveal } from "../hooks/usePlaybackChromeReveal";
import { usePlayerStore } from "../store";
import { ensureSurfaceBounds } from "../surfaceBridge";
import { useUiStore } from "../uiStore";
import { ReplayControls } from "./ReplayControls";
import { SeekBar } from "./SeekBar";
import { StatusLine } from "./StatusLine";
import { TrackControlButtons } from "./TrackControlButtons";
import { TransportControls } from "./TransportControls";
import { VolumeControl } from "./VolumeControl";

/** Demo (osc-leave-bar): nominal HTML bar reserve height, tunable (px). */
export const OSC_DEMO_BAR_HEIGHT_PX = 56;

/**
 * HTML chrome under the video placeholder.
 * Fullscreen uses popups over the GPU underlay and inline pickers for child windows.
 */
export function PlayerBar() {
  const fullscreen = useUiStore((s) => s.fullscreen);
  const underlay = Boolean(usePlayerStore((s) => s.underlay));
  const { visible, pin, unpin, scheduleHide } = usePlaybackChromeReveal(fullscreen);
  const [menuPinned, setMenuPinned] = useState(false);
  const [volumeHover, setVolumeHover] = useState(false);

  const barRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const bar = barRef.current;
    const area = bar?.parentElement;
    if (!fullscreen || !underlay || !visible || !bar || !area) return;
    const measure = () => {
      area.style.setProperty("--player-bar-clearance", `${bar.offsetHeight + 12}px`);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(bar);
    return () => {
      observer.disconnect();
      area.style.removeProperty("--player-bar-clearance");
    };
  }, [fullscreen, underlay, visible]);

  // Demo (osc-leave-bar): fullscreen only (child HWND mode) — bar show narrows
  // the video face. In Underlay mode, the bar floats cleanly over full-bleed video!
  useEffect(() => {
    if (!fullscreen || underlay) return;
    let cancelled = false;
    const refresh = () => {
      if (!cancelled) void ensureSurfaceBounds();
    };
    const raf = requestAnimationFrame(() => refresh());
    const timers = [80, 250, 450].map((ms) => window.setTimeout(refresh, ms));
    return () => {
      cancelled = true;
      cancelAnimationFrame(raf);
      for (const id of timers) window.clearTimeout(id);
    };
  }, [fullscreen, underlay, visible]);

  const handleMenuOpenChange = (open: boolean) => {
    setMenuPinned(open);
    if (open || volumeHover) pin();
    else unpin();
  };

  if (fullscreen) {
    return (
      <div
        ref={barRef}
        className={cn(
          "@container z-30 transition-all duration-300 ease-out",
          underlay
            ? cn(
                "absolute inset-x-0 bottom-0",
                visible
                  ? "translate-y-0 opacity-100"
                  : "pointer-events-none translate-y-2 opacity-0",
              )
            : cn(
                "relative shrink-0",
                visible
                  ? "max-h-48 overflow-visible opacity-100"
                  : "max-h-0 overflow-hidden opacity-0 pointer-events-none",
              ),
        )}
        onMouseEnter={pin}
        onMouseLeave={() => {
          if (!menuPinned && !volumeHover) unpin();
          else scheduleHide();
        }}
      >
        <div
          className={cn(
            underlay
              ? "border-t border-white/10 bg-gradient-to-t from-black/85 via-black/60 to-black/20 px-4 pb-3 pt-5 text-white backdrop-blur-xl"
              : "border-t border-player-control/50 bg-gradient-to-t from-player-surface/95 via-player-surface/75 to-player-surface/20 px-3 pb-3 pt-6 text-player-control-foreground",
            !underlay && (menuPinned || volumeHover) && "pt-8",
          )}
        >
          <ReplayControls />
          <div className="flex items-center gap-2 @max-[760px]:flex-wrap @max-[760px]:justify-between">
            <TransportControls />
            <div className="min-w-0 flex-1 @max-[760px]:order-first @max-[760px]:flex-[1_0_100%]">
              <SeekBar />
            </div>
            <TrackControlButtons
              variant="bar"
              cinema={!underlay}
              onMenuOpenChange={handleMenuOpenChange}
            />
            <VolumeControl
              variant="hover-vertical"
              onHoverChange={(hovering) => {
                setVolumeHover(hovering);
                if (hovering) pin();
                else if (!menuPinned) unpin();
              }}
            />
            <FullscreenToggleButton />
          </div>
        </div>
      </div>
    );
  }

  return (
    <div className="relative z-20 shrink-0 border-t border-border/70 bg-player-chrome px-[var(--space-ui-4)] pb-[var(--space-ui-3)] pt-[var(--space-ui-2)]">
      <div className="flex flex-col gap-2">
        <ReplayControls />
        <SeekBar />
        <div className="flex items-center justify-between gap-3">
          <TransportControls />
          <StatusLine />
          <VolumeControl className="w-32" />
        </div>
        <p className="text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] text-muted-foreground">
          空格 播放/暂停 · 单击画面 播停 · 双击全屏 · ←→ 5 秒 · ↑↓ 音量 · M 静音 · F / Esc 全屏
        </p>
      </div>
    </div>
  );
}
