import { create } from "zustand";
import { persist } from "zustand/middleware";

/**
 * App-level chat chrome — parallel to sidebar / playback, not nested inside them.
 * Once mounted, the ACP panel stays alive until app exit (hide ≠ unmount).
 */
type ChatUiStore = {
  showActivityWhileDone: boolean;
  setShowActivityWhileDone: (value: boolean) => void;
  /** AcpPanel has been opened at least once this session. */
  chatMounted: boolean;
  /** Floating dock visibility (toggle only; does not unmount). */
  chatOpen: boolean;
  /** Agent is streaming a reply; player hotkeys except Space are suppressed. */
  acpResponding: boolean;
  /** In-memory only. A background job must not suppress playback hotkeys. */
  backgroundActivity: "等待确认" | "回答失败" | "新回复" | "正在回答" | null;
  setAcpResponding: (value: boolean) => void;
  /** Right panel width in px, shared by the chat dock and the sidebar panels. */
  dockWidth: number;
  setDockWidth: (value: number) => void;
  /** Inherit the windowed width until the first fullscreen adjustment. */
  fullscreenDockWidth: number | null;
  setFullscreenDockWidth: (value: number, maxWidth: number) => void;
  openChat: () => void;
  closeChat: () => void;
  toggleChat: () => void;
};

/** Default right panel width; also the double-click reset target. */
export const DEFAULT_DOCK_WIDTH = 380;
/** Drag clamp: narrower hides content, wider starves the video surface. */
export const MIN_DOCK_WIDTH = 280;
export const MAX_DOCK_WIDTH = 600;

export function clampDockWidth(value: number, limit = MAX_DOCK_WIDTH): number {
  if (!Number.isFinite(value)) return DEFAULT_DOCK_WIDTH;
  return Math.min(limit, Math.max(MIN_DOCK_WIDTH, Math.round(value)));
}

export const useChatUiStore = create<ChatUiStore>()(
  persist(
    (set, get) => ({
      showActivityWhileDone: false,
      setShowActivityWhileDone: (showActivityWhileDone) =>
        set({ showActivityWhileDone }),
      chatMounted: false,
      chatOpen: false,
      acpResponding: false,
      backgroundActivity: null,
      setAcpResponding: (acpResponding) => set({ acpResponding }),
      dockWidth: DEFAULT_DOCK_WIDTH,
      setDockWidth: (value) => set({ dockWidth: clampDockWidth(value) }),
      fullscreenDockWidth: null,
      setFullscreenDockWidth: (value, maxWidth) =>
        set({ fullscreenDockWidth: clampDockWidth(value, maxWidth) }),
      openChat: () => set({ chatMounted: true, chatOpen: true }),
      closeChat: () => set({ chatOpen: false }),
      toggleChat: () => {
        const { chatOpen } = get();
        if (!chatOpen) {
          set({ chatMounted: true, chatOpen: true });
          return;
        }
        set({ chatOpen: false });
      },
    }),
    {
      name: "dawnsight-chat-ui",
      partialize: (state) => ({
        showActivityWhileDone: state.showActivityWhileDone,
        dockWidth: state.dockWidth,
        fullscreenDockWidth: state.fullscreenDockWidth,
      }),
    },
  ),
);
