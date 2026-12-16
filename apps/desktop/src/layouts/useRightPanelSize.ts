import { useSyncExternalStore } from "react";

import {
  MAX_DOCK_WIDTH,
  MIN_DOCK_WIDTH,
  useChatUiStore,
} from "@dawnsight/chat-ui/chatUiStore";

// Leave room for the video, its compact controls and the separator.
const PLAYER_RESERVE = 530;

function subscribeResize(notify: () => void) {
  window.addEventListener("resize", notify);
  return () => window.removeEventListener("resize", notify);
}

function fullscreenLimit() {
  return Math.max(MIN_DOCK_WIDTH, window.innerWidth - PLAYER_RESERVE);
}

function windowedLimit() {
  return MAX_DOCK_WIDTH;
}

export function useRightPanelSize(fullscreen: boolean) {
  const maxWidth = useSyncExternalStore(
    subscribeResize,
    fullscreen ? fullscreenLimit : windowedLimit,
  );
  // Clamp the rendered width only. Moving to a smaller screen must not erase
  // the user's preference on a larger one.
  const preferred = useChatUiStore((s) =>
    fullscreen ? s.fullscreenDockWidth ?? s.dockWidth : s.dockWidth,
  );
  const setDockWidth = useChatUiStore((s) => s.setDockWidth);
  const setFullscreenDockWidth = useChatUiStore((s) => s.setFullscreenDockWidth);
  return {
    width: Math.min(preferred, maxWidth),
    maxWidth,
    onWidthChange: fullscreen
      ? (width: number) => setFullscreenDockWidth(width, maxWidth)
      : setDockWidth,
  };
}
