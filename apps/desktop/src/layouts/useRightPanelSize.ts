import { useState, useSyncExternalStore } from "react";

import {
  clampDockWidth,
  DEFAULT_DOCK_WIDTH,
  MAX_DOCK_WIDTH,
  MIN_DOCK_WIDTH,
  useChatUiStore,
} from "@dawnsight/chat-ui/chatUiStore";
import { useUiStore } from "@/features/player/uiStore";

const FULLSCREEN_RESERVE = 530;
const RAIL_WIDTH = 64;
const DIVIDER_WIDTH = 6;
const PLAYER_MIN_WIDTH = 360;
const WINDOWED_RESERVE = RAIL_WIDTH + PLAYER_MIN_WIDTH + DIVIDER_WIDTH;
export const PAIRED_MIN_WIDTH = PLAYER_MIN_WIDTH + 2 * (MIN_DOCK_WIDTH + DIVIDER_WIDTH);

function subscribeResize(notify: () => void) {
  window.addEventListener("resize", notify);
  return () => window.removeEventListener("resize", notify);
}

function viewportWidth() {
  return window.innerWidth;
}

export function usePairAvailable() {
  return useSyncExternalStore(subscribeResize, () => viewportWidth() >= PAIRED_MIN_WIDTH);
}

export function usePairedWorkspace() {
  const requested = useUiStore((s) => s.paired && s.sidebarOpen && !s.fullscreen);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const available = usePairAvailable();
  return requested && chatOpen && available;
}

// Never overwrite preferred sizes on a window resize. Both columns contribute
// equally to a width shortage until one reaches its minimum.
function fitPair(budget: number, reading: number, chat: number) {
  const shortage = Math.max(0, reading + chat - budget);
  const left = clampDockWidth(reading - shortage / 2, budget - MIN_DOCK_WIDTH);
  return { reading: left, chat: Math.min(chat, budget - left) };
}

export function useRightPanelSize(fullscreen: boolean, paired = false) {
  const viewport = useSyncExternalStore(subscribeResize, viewportWidth);
  const horizontalRail = viewport < (paired
    ? PAIRED_MIN_WIDTH + RAIL_WIDTH
    : WINDOWED_RESERVE + MIN_DOCK_WIDTH);
  const preferred = useChatUiStore((s) =>
    fullscreen ? s.fullscreenDockWidth ?? s.dockWidth : s.dockWidth,
  );
  const setDockWidth = useChatUiStore((s) => s.setDockWidth);
  const setFullscreenDockWidth = useChatUiStore((s) => s.setFullscreenDockWidth);
  // These two preferences are local to the layout. Narrowing a column when
  // working side by side must not shrink a later single reading or chat panel.
  const [pair, setPair] = useState({ reading: DEFAULT_DOCK_WIDTH, chat: DEFAULT_DOCK_WIDTH });
  if (paired) {
    const budget = viewport - PLAYER_MIN_WIDTH - 2 * DIVIDER_WIDTH - (horizontalRail ? 0 : RAIL_WIDTH);
    const { reading, chat } = fitPair(budget, pair.reading, pair.chat);
    const maxReading = Math.min(MAX_DOCK_WIDTH, budget - chat);
    const maxChat = Math.min(MAX_DOCK_WIDTH, budget - MIN_DOCK_WIDTH);
    return {
      horizontalRail,
      width: reading,
      maxWidth: maxReading,
      onWidthChange: (width: number) => setPair({ reading: clampDockWidth(width, maxReading), chat }),
      chat: {
        width: chat,
        maxWidth: maxChat,
        onWidthChange: (width: number) => {
          const next = clampDockWidth(width, maxChat);
          setPair({ reading: Math.min(reading, budget - next), chat: next });
        },
      },
    };
  }

  const maxWidth = fullscreen
    ? Math.max(MIN_DOCK_WIDTH, viewport - FULLSCREEN_RESERVE)
    : Math.min(MAX_DOCK_WIDTH, Math.max(MIN_DOCK_WIDTH, viewport - WINDOWED_RESERVE));
  return {
    horizontalRail,
    width: Math.min(preferred, maxWidth),
    maxWidth,
    onWidthChange: fullscreen
      ? (width: number) => setFullscreenDockWidth(width, maxWidth)
      : (width: number) => setDockWidth(Math.min(width, maxWidth)),
    chat: null,
  };
}
