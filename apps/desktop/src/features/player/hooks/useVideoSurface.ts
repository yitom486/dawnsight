/** Keep native mpv HWND aligned with the HTML placeholder rect ONLY.
 * Player bar / sidebar are pure HTML and must never be covered by HWND.
 */

import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";

import * as api from "../api";
import { setSurfaceReporter } from "../surfaceBridge";
import { createLatestBoundsQueue } from "@dawnsight/player-ui";
import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";

export type NativeSurfaceMode = "preserve" | "show" | "hide";

/** CSS cannot order against child HWND; Underlay mode lets dialogs float over video. */
export function nativeSurfaceMode(
  runtimeSynced: boolean,
  status: string,
  currentFile: string | null,
  settingsWorkspace = false,
  aboutOpen = false,
  underlay = false,
): NativeSurfaceMode {
  if (settingsWorkspace) return "hide";
  if (aboutOpen && !underlay) return "hide";
  if (!runtimeSynced) return "preserve";
  if (!currentFile) return "hide";
  return (
    status === "Loading" ||
    status === "Ready" ||
    status === "Playing" ||
    status === "Paused" ||
    status === "Ended"
  )
    ? "show"
    : "hide";
}

/** Fullscreen / sidebar / dock reflow can commit after the OS resize — retry briefly. */
function scheduleBoundsRefresh(report: () => Promise<void>): () => void {
  void report();

  let raf1 = 0;
  let raf2 = 0;
  raf1 = requestAnimationFrame(() => {
    void report();
    raf2 = requestAnimationFrame(() => {
      void report();
    });
  });

  const timers = [100, 300, 600].map((ms) =>
    window.setTimeout(() => {
      void report();
    }, ms),
  );

  return () => {
    cancelAnimationFrame(raf1);
    cancelAnimationFrame(raf2);
    for (const id of timers) {
      window.clearTimeout(id);
    }
  };
}

export function useVideoSurface() {
  const surfaceRef = useRef<HTMLDivElement>(null);
  const queueBoundsRef = useRef<ReturnType<typeof createLatestBoundsQueue> | null>(null);
  const runtimeSynced = usePlayerStore((s) => s.runtimeSynced);
  const status = usePlayerStore((s) => s.status);
  const currentFile = usePlayerStore((s) => s.currentFile);
  const underlay = Boolean(usePlayerStore((s) => s.underlay));
  const fullscreen = useUiStore((s) => s.fullscreen);
  const sidebarTab = useUiStore((s) => s.sidebarTab);
  const sidebarOpen = useUiStore((s) => s.sidebarOpen);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const aboutOpen = useUiStore((s) => s.aboutOpen);
  const settingsWorkspace = !fullscreen && sidebarTab === "settings";
  const mode = nativeSurfaceMode(
    runtimeSynced,
    status,
    currentFile,
    settingsWorkspace,
    aboutOpen,
    underlay,
  );

  if (!queueBoundsRef.current) {
    queueBoundsRef.current = createLatestBoundsQueue(
      api.setSurfaceBounds,
      (error) => console.error("set surface bounds failed", error),
    );
  }

  const reportBounds = useCallback(async () => {
    const el = surfaceRef.current;
    if (!el) return;

    const state = usePlayerStore.getState();
    const uiState = useUiStore.getState();
    const nextMode = nativeSurfaceMode(
      state.runtimeSynced,
      state.status,
      state.currentFile,
      !uiState.fullscreen && uiState.sidebarTab === "settings",
      uiState.aboutOpen,
      Boolean(state.underlay),
    );

    // During mount/HMR, the native player can still be showing valid pixels.
    // A stale WebView Idle state must not collapse that HWND to 0x0.
    if (nextMode === "preserve") return;

    if (nextMode === "hide") {
      await queueBoundsRef.current?.({ x: 0, y: 0, width: 0, height: 0 });
      return;
    }

    const rect = el.getBoundingClientRect();
    const width = Math.round(rect.width);
    const height = Math.round(rect.height);
    if (width < 2 || height < 2) {
      await queueBoundsRef.current?.({ x: 0, y: 0, width: 0, height: 0 });
      return;
    }

    await queueBoundsRef.current?.({
      x: Math.round(rect.left),
      y: Math.round(rect.top),
      width,
      height,
    });
  }, []);

  useEffect(() => {
    setSurfaceReporter(reportBounds);
    return () => setSurfaceReporter(null);
  }, [reportBounds]);

  useLayoutEffect(() => {
    return scheduleBoundsRefresh(reportBounds);
  }, [reportBounds, fullscreen, sidebarTab, sidebarOpen, chatOpen, aboutOpen]);

  useEffect(() => {
    void reportBounds();
  }, [reportBounds, mode, status, currentFile, sidebarTab, aboutOpen]);

  useEffect(() => {
    void reportBounds();
    const el = surfaceRef.current;
    if (!el) return;

    const observer = new ResizeObserver(() => {
      void reportBounds();
    });
    observer.observe(el);
    window.addEventListener("resize", reportBounds);

    let disposed = false;
    let cancelResizeRefresh: (() => void) | undefined;
    let unlistenResize: (() => void) | undefined;
    void getCurrentWindow()
      .onResized(() => {
        if (disposed) return;
        cancelResizeRefresh?.();
        cancelResizeRefresh = scheduleBoundsRefresh(reportBounds);
      })
      .then((unlisten) => {
        if (disposed) unlisten();
        else unlistenResize = unlisten;
      })
      .catch((error) => {
        if (!disposed) console.error("window onResized subscribe failed", error);
      });

    return () => {
      disposed = true;
      cancelResizeRefresh?.();
      observer.disconnect();
      window.removeEventListener("resize", reportBounds);
      unlistenResize?.();
    };
  }, [reportBounds]);

  const underlayActive = underlay && mode === "show";

  useEffect(() => {
    if (typeof document === "undefined") return;
    if (underlayActive) {
      document.documentElement.setAttribute("data-underlay", "true");
    } else {
      document.documentElement.removeAttribute("data-underlay");
    }
    return () => {
      document.documentElement.removeAttribute("data-underlay");
    };
  }, [underlayActive]);

  return {
    surfaceRef,
    reportBounds,
    showNative: mode === "show",
    showEmpty: mode === "hide",
    underlayActive,
  };
}
