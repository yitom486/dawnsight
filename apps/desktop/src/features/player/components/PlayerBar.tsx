import { useEffect, useLayoutEffect, useRef, useState } from "react";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { useCompanion } from "@/features/story/companion";
import { FullscreenTopChrome } from "@/layouts/FullscreenTopChrome";
import { cn } from "@dawnsight/ui/utils";

import { usePlaybackChromeReveal } from "../hooks/usePlaybackChromeReveal";
import { usePlayerStore } from "../store";
import { ensureSurfaceBounds } from "../surfaceBridge";
import { useUiStore } from "../uiStore";
import { ReplayControls } from "./ReplayControls";
import { SeekBar } from "./SeekBar";
import { TrackControlButtons } from "./TrackControlButtons";
import { TransportControls } from "./TransportControls";
import { RateSelect } from "./RateSelect";

/** Overlay controls only when the backend exposes an actual GPU underlay. */
export function PlayerBar() {
  const fullscreen = useUiStore((s) => s.fullscreen);
  const underlay = Boolean(usePlayerStore((s) => s.underlay));
  const welcomeMessage = usePlayerStore((s) =>
    s.status === "Idle" && !s.currentFile && !s.error && !s.replay ? s.statusMessage : null,
  );
  const sidebarOpen = useUiStore((s) => s.sidebarOpen || s.sidebarTab === "settings");
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const companion = useCompanion((s) => Boolean(s.session));
  const canFloat = usePlayerStore((s) =>
    Boolean(s.currentFile) && !s.error && !s.replay &&
    (s.status === "Playing" || s.status === "Paused" || s.status === "Ready" || s.status === "Ended"),
  );
  const floating = !fullscreen && underlay && canFloat && !sidebarOpen && !chatOpen && !companion;
  const playing = usePlayerStore((s) => s.status === "Playing");
  const interacting = usePlayerStore((s) => s.busy || s.isSeeking || Boolean(s.resumeToast));
  const [menuPinned, setMenuPinned] = useState(false);
  const overlay = floating || (fullscreen && underlay && !companion);

  const barRef = useRef<HTMLDivElement>(null);
  const { visible, interactions } = usePlaybackChromeReveal(fullscreen || floating, {
    overlayBar: overlay ? barRef : undefined,
    fullscreen,
    held: !playing || interacting || menuPinned || (fullscreen && companion),
  });

  // Switching layouts can unmount an open menu before its close callback.
  useEffect(() => {
    setMenuPinned(false);
  }, [fullscreen, floating]);

  useLayoutEffect(() => {
    const bar = barRef.current;
    const area = bar?.parentElement;
    if (!overlay || !visible || !bar || !area) return;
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
  }, [overlay, fullscreen, visible]);

  // In fullscreen child-window mode the bar changes the native video bounds.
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

  if (fullscreen) {
    return (
      <>
        <FullscreenTopChrome overlay={overlay} visible={visible} {...interactions} />
        <div
          role="group"
          aria-label="播放控制"
          ref={barRef}
          data-player-bar="fullscreen"
          data-visible={visible}
          data-cinema-idle={overlay && !visible || undefined}
          className={cn(
            "@container/player z-30 text-player-control-foreground motion-safe:duration-200",
            overlay
              ? "absolute inset-x-0 bottom-0 bg-linear-to-t from-player-surface/95 via-player-surface/65 to-transparent motion-safe:transition-[opacity,translate]"
              : "relative shrink-0 bg-player-chrome",
            overlay && !visible && "pointer-events-none translate-y-2 opacity-0",
            // Retain a thin, interactive edge outside the native child window.
            !overlay && !visible && "max-h-1 overflow-hidden opacity-0",
          )}
          {...interactions}
        >
          <div className={cn(
            "flex min-w-0 flex-col gap-1.5 px-3 pb-3 @[640px]/player:gap-2.5 @[640px]/player:px-6 @[1024px]/player:px-9",
            overlay ? "pt-7 @[640px]/player:pb-5" : "pt-2",
          )}>
            <ReplayControls />
            <SeekBar />
            <TransportControls>
              {underlay && (
                <div className="hidden @[520px]/player:flex">
                  <RateSelect compact onOpenChange={setMenuPinned} />
                </div>
              )}
              <TrackControlButtons variant="bar" cinema={!underlay} onMenuOpenChange={setMenuPinned} />
            </TransportControls>
          </div>
        </div>
      </>
    );
  }

  // The welcome surface owns the open actions. A stopped file, an error or
  // an active replay still needs its controls and live status.
  if (welcomeMessage !== null) {
    if (!welcomeMessage || welcomeMessage === usePlayerStore.getInitialState().statusMessage) {
      return null;
    }
    // Startup and session restoration can fail before a file ever opens.
    return (
      <p role="status" className="shrink-0 bg-player-chrome px-4 py-2 text-center text-xs text-player-control-foreground">
        {welcomeMessage}
      </p>
    );
  }

  return (
    <div
      role="group"
      aria-label="播放控制"
      ref={barRef}
      data-player-bar={floating ? "floating" : "fixed"}
      data-visible={visible}
      {...interactions}
      className={cn(
        "@container/player z-30 text-player-control-foreground",
        floating
          ? "absolute inset-x-0 bottom-0 mx-auto max-w-5xl px-2 pb-2 motion-safe:transition-[opacity,translate] motion-safe:duration-200 sm:px-4 sm:pb-4"
          : "relative shrink-0 border-t border-player-control bg-player-chrome",
        !visible && "pointer-events-none translate-y-2 opacity-0",
      )}
    >
      <div className={cn(
        "flex flex-col gap-1 px-2.5 pt-1.5 pb-2 @[520px]/player:px-4 @[780px]/player:px-6",
        floating && "rounded-2xl border border-player-control-foreground/15 bg-player-chrome/85 shadow-xl backdrop-blur-xl",
      )}>
        <ReplayControls />
        <SeekBar />
        <TransportControls windowed onMenuOpenChange={setMenuPinned} />
      </div>
    </div>
  );
}
