import { act, cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useUiStore } from "@/features/player/uiStore";

import App, {
  isSettingsWorkspace,
  shouldRenderPlayerWorkspace,
  WORKSPACE_RAIL_ITEMS,
} from "./App";

// Isolate composition from Tauri calls and unrelated panels; keep the real
// workspace state and the element identity that owns the native bounds queue.
vi.mock("@/features/player", async () => ({
  useUiStore: (await import("@/features/player/uiStore")).useUiStore,
  usePlayerStore: (await import("@/features/player/store")).usePlayerStore,
  usePlayerEvents: vi.fn(),
  usePlayerHotkeys: vi.fn(),
  useProgressPersistence: vi.fn(),
  useSessionPersistence: vi.fn(),
  useSessionRestore: vi.fn(),
  useWindowFullscreenSync: vi.fn(),
  PlayerBar: () => null,
  PlaylistPanel: () => null,
  VideoSurface: () => <div data-testid="video-surface" />,
}));
vi.mock("@/features/chapters", () => ({ useChapterProgressEvents: vi.fn() }));
vi.mock("@/features/player/components/TrackControlButtons", () => ({
  TrackControlsProvider: ({ children }: { children: ReactNode }) => children,
}));
vi.mock("@/features/library", () => ({ useLibraryPlaybackRootSync: vi.fn() }));
vi.mock("@/features/story", () => ({ useStoryInitialization: vi.fn(), CompanionBar: () => null, StoryArchivePanel: () => null }));
vi.mock("@/features/settings", () => ({ SettingsContent: () => null }));
vi.mock("@/layouts/AppShell", () => ({ FullscreenToggleButton: () => null, AppShell: ({ children }: { children: ReactNode }) => children }));
vi.mock("@/layouts/RightPanelResizeHandle", () => ({ RightPanelResizeHandle: () => null }));
vi.mock("@/features/acp/components/ChatDock", () => ({ ChatDock: () => <div data-testid="chat-dock" /> }));

afterEach(() => {
  cleanup();
  useUiStore.setState(useUiStore.getInitialState());
});

describe("App workspace layout", () => {
  // 用户授权的新职责合同：在线媒体阅读在工作区；打开链接/下载/解析/
  // 登录配置仍在设置。在线资源（设置分类名）不进顶层导航。
  it("mounts online media in the rail while resolver work stays in Settings", () => {
    expect(WORKSPACE_RAIL_ITEMS.map((item) => item.id)).toEqual([
      "playlist",
      "transcript",
      "notes",
      "chapters",
      "timeline",
      "story",
      "library",
      "online",
      "settings",
    ]);
    expect(WORKSPACE_RAIL_ITEMS.map((item) => item.label)).toContain(
      "剧情档案",
    );
    expect(WORKSPACE_RAIL_ITEMS.map((item) => item.label)).toContain(
      "在线媒体",
    );
    expect(WORKSPACE_RAIL_ITEMS.map((item) => item.label)).not.toContain(
      "在线资源",
    );
  });

  it("hides the existing video surface rather than remounting it in Settings", () => {
    useUiStore.setState({ sidebarTab: "playlist" });
    render(<App />);
    const surface = screen.getByTestId("video-surface");
    expect(surface.closest("[aria-hidden]")).toBeNull();

    act(() => useUiStore.getState().setSidebarTab("settings"));
    expect(screen.getByTestId("video-surface")).toBe(surface);
    expect(surface.closest('[aria-hidden="true"]')).not.toBeNull();

    act(() => useUiStore.getState().setSidebarTab("playlist"));
    expect(screen.getByTestId("video-surface")).toBe(surface);
    expect(surface.closest("[aria-hidden]")).toBeNull();
  });

  it("gives fullscreen the entire width without losing the chat session", () => {
    useUiStore.setState({ sidebarTab: "playlist", sidebarOpen: true });
    render(<App />);
    const chat = screen.getByTestId("chat-dock");
    act(() => useUiStore.setState({ fullscreen: true }));
    expect(chat.parentElement).toHaveClass("hidden");
    act(() => useUiStore.setState({ fullscreen: false }));
    expect(screen.getByTestId("chat-dock")).toBe(chat);
    expect(chat.parentElement).toHaveClass("contents");
  });

  it("makes Settings replace the player only outside fullscreen", () => {
    expect(isSettingsWorkspace(false, "settings")).toBe(true);
    expect(shouldRenderPlayerWorkspace(false, "settings")).toBe(false);
    expect(isSettingsWorkspace(true, "settings")).toBe(false);
    expect(shouldRenderPlayerWorkspace(true, "settings")).toBe(true);
    expect(shouldRenderPlayerWorkspace(false, "transcript")).toBe(true);
  });
});
