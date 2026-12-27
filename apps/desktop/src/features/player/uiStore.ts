/** UI chrome (fullscreen cinema mode). Separate from Rust playback authority. */

import { create } from "zustand";
import { getCurrentWindow } from "@tauri-apps/api/window";

import * as api from "./api";
import { ensureSurfaceBounds } from "./surfaceBridge";

export type SidebarTab =
  | "playlist"
  | "transcript"
  | "notes"
  | "chapters"
  | "timeline"
  | "story"
  | "library"
  | "online"
  | "settings";

type UiState = {
  fullscreen: boolean;
  sidebarTab: SidebarTab;
  sidebarOpen: boolean;
  paired: boolean;
  setSidebarOpen: (open: boolean, paired?: boolean) => void;
  aboutOpen: boolean;
  setAboutOpen: (open: boolean) => void;
  setSidebarTab: (tab: SidebarTab) => void;
  syncFullscreen: () => Promise<void>;
  setFullscreen: (value: boolean) => Promise<void>;
  toggleFullscreen: () => Promise<void>;
};

export const useUiStore = create<UiState>((set, get) => {
  let fullscreenSyncVersion = 0;

  const refreshSurfaceBounds = () => {
    if (typeof window === "undefined") return;
    // OS fullscreen + React reflow (hide header/sidebar) settle after paint.
    requestAnimationFrame(() => {
      requestAnimationFrame(() => {
        void ensureSurfaceBounds();
      });
    });
    for (const ms of [80, 200, 450]) {
      window.setTimeout(() => {
        void ensureSurfaceBounds();
      }, ms);
    }
  };

  return {
    fullscreen: false,
    sidebarTab: "transcript",
    sidebarOpen: false,
    paired: false,
    aboutOpen: false,

    setAboutOpen: (aboutOpen) => {
      set({ aboutOpen });
      refreshSurfaceBounds();
    },

    setSidebarOpen: (sidebarOpen, paired = false) => {
      set((state) => ({
        sidebarOpen,
        paired: sidebarOpen && paired,
        sidebarTab: state.sidebarTab === "settings" ? "transcript" : state.sidebarTab,
      }));
    },

    setSidebarTab: (sidebarTab) => {
      set((state) => ({
        sidebarTab,
        sidebarOpen: sidebarTab !== "settings",
        paired: state.paired && sidebarTab !== "settings",
      }));
      requestAnimationFrame(() => {
        void ensureSurfaceBounds();
      });
    },

    // The native window is authoritative. This fixes HMR / external window
    // changes where a fresh React store would otherwise start at `false`.
    syncFullscreen: async () => {
      const version = ++fullscreenSyncVersion;
      try {
        const fullscreen = await getCurrentWindow().isFullscreen();
        if (version !== fullscreenSyncVersion) return;
        set({ fullscreen });
        try {
          await api.setSurfaceMode(fullscreen);
        } catch (error) {
          console.error("surface mode sync failed", error);
        }
        refreshSurfaceBounds();
      } catch (error) {
        console.error("fullscreen state sync failed", error);
      }
    },

    setFullscreen: async (value) => {
      try {
        await getCurrentWindow().setFullscreen(value);
        await get().syncFullscreen();
      } catch (error) {
        console.error("setFullscreen failed", error);
      }
    },

    toggleFullscreen: async () => {
      await get().setFullscreen(!get().fullscreen);
    },
  };
});
