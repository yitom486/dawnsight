import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player";
import { useUiStore } from "@/features/player/uiStore";

import App from "./App";

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(async () => "0.0.0-test"),
}));

vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: vi.fn(() => ({
    minimize: vi.fn(async () => undefined),
    toggleMaximize: vi.fn(async () => undefined),
    close: vi.fn(async () => undefined),
    isMaximized: vi.fn(async () => false),
    isFullscreen: vi.fn(async () => false),
    onResized: vi.fn(async () => () => undefined),
  })),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === "player_get_state") {
      return {
        status: "Idle",
        currentTimeMs: 0,
        durationMs: 0,
        volume: 100,
        rate: 1,
        currentFile: null,
        error: null,
      };
    }
    return null;
  }),
  Channel: vi.fn().mockImplementation(() => ({ onmessage: null })),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(async () => undefined),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async () => null),
}));

vi.mock("@/lib/system", () => ({
  getStartupNotice: vi.fn(async () => null),
  revealLogDir: vi.fn(async () => undefined),
}));

import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

function cachedResolveCalls() {
  return vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "ytdl_cached_resolve");
}

function acpCalls() {
  return vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => String(cmd).startsWith("acp_"));
}

function resetStores() {
  usePlayerStore.setState({
    underlay: false,
    currentFile: null,
    sourceKind: "local",
    status: "Idle",
    statusMessage: "",
    error: null,
    busy: false,
  });
  useUiStore.setState({ sidebarTab: "transcript", sidebarOpen: false, paired: false, fullscreen: false });
  localStorage.clear();
}

// NOTE: the tree mounts exactly once for the whole file. Unmount it in
// afterAll so Base UI floating timers do not fire after the test environment
// is torn down; the production cleanup already guards import.meta.hot with
// optional chaining. Store resets in beforeEach keep the tests independent.
beforeAll(() => {
  resetStores();
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(
    <QueryClientProvider client={client}>
      <App />
    </QueryClientProvider>,
  );
});

afterAll(() => {
  cleanup();
});

beforeEach(() => {
  resetStores();
});

describe("App online media mount", () => {
  it("keeps the cinema layout when the local file chooser is cancelled", async () => {
    const user = userEvent.setup();
    const surface = screen.getByLabelText("Native video surface");
    await user.click(within(surface).getByRole("button", { name: "打开视频" }));
    expect(open).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("separator")).toBeNull();
    expect(screen.getByLabelText("Native video surface")).toBe(surface);
    expect(acpCalls()).toHaveLength(0);
  });

  it("keeps the chosen workspace when opening a local video", async () => {
    const user = userEvent.setup();
    const openPath = vi.spyOn(usePlayerStore.getState(), "openPath").mockResolvedValue(true);
    try {
      for (const mode of ["观影", "阅读"]) {
        await user.click(screen.getByRole("button", { name: mode }));
        vi.mocked(open).mockResolvedValueOnce("/sample.mkv");
        await user.click(screen.getByRole("button", { name: "打开视频" }));
        expect(openPath).toHaveBeenCalledWith("/sample.mkv", { rebuildPlaylist: true });
        expect(useUiStore.getState().sidebarOpen).toBe(mode === "阅读");
        expect(useUiStore.getState().sidebarTab).toBe("transcript");
        openPath.mockClear();
      }
    } finally {
      openPath.mockRestore();
    }
  });

  it("opens the online workspace from the rail without queries or agents", async () => {
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "在线媒体" }));
    expect(
      await screen.findByText("尚未打开在线媒体。"),
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "在线媒体" }),
    ).toHaveAttribute("aria-current", "page");
    // No media: the mount itself must not fire cached-resolve queries or
    // spawn any agent session.
    expect(cachedResolveCalls()).toHaveLength(0);
    expect(acpCalls()).toHaveLength(0);
  });

  it("routes to the existing online settings category and back", async () => {
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "在线媒体" }));
    await screen.findByText("尚未打开在线媒体。");
    await user.click(
      screen.getByRole("button", { name: "打开在线资源设置" }),
    );

    // Settings replaces the player workspace; online is the single mount.
    // The native surface stays mounted inside a hidden host (deterministic
    // 0x0 HWND rect) while the reading panel is gone.
    await waitFor(() => {
      expect(
        screen.getByPlaceholderText("https://www.youtube.com/watch?v=…"),
      ).toBeInTheDocument();
    });
    const surface = screen.getByLabelText("Native video surface");
    expect(surface.closest("div.hidden")).not.toBeNull();
    expect(cachedResolveCalls()).toHaveLength(0);
    expect(acpCalls()).toHaveLength(0);

    await user.click(screen.getByRole("button", { name: "在线媒体" }));
    expect(
      await screen.findByText("尚未打开在线媒体。"),
    ).toBeInTheDocument();
  });

  it.each([false, true])("opens the URL form directly from playback controls (underlay %s)", async (underlay) => {
    const user = userEvent.setup();
    const surface = screen.getByLabelText("Native video surface");
    act(() => usePlayerStore.setState({ currentFile: "/sample.mkv", status: "Paused", underlay }));
    if (underlay) await user.click(screen.getByRole("button", { name: "更多播放操作" }));
    await user.click(await screen.findByRole(underlay ? "menuitem" : "button", { name: "打开在线视频" }));
    const input = await screen.findByLabelText("在线视频 URL");
    expect(input).toBeVisible();
    expect(input).toHaveFocus();
    expect(screen.queryByRole("button", { name: "打开在线资源设置" })).toBeNull();
    expect(screen.getByLabelText("Native video surface")).toBe(surface);
    expect(surface.closest("div.hidden")).not.toBeNull();
    expect(acpCalls()).toHaveLength(0);
  });

  it("waits for the fullscreen exit before opening online settings", async () => {
    const setFullscreen = useUiStore.getState().setFullscreen;
    const exit = vi.fn(async () => {});
    try {
      act(() => {
        useUiStore.setState({ fullscreen: true, setFullscreen: exit });
        usePlayerStore.setState({ currentFile: "/sample.mkv", status: "Paused" });
      });
      const user = userEvent.setup();
      const button = screen.getByRole("button", { name: "打开在线视频" });
      await user.click(button);
      expect(exit).toHaveBeenCalledWith(false);
      expect(useUiStore.getState().sidebarTab).toBe("transcript");
      exit.mockImplementation(async () => { useUiStore.setState({ fullscreen: false }); });
      await user.click(button);
      expect(await screen.findByLabelText("在线视频 URL")).toBeVisible();
      expect(useUiStore.getState().sidebarTab).toBe("settings");
    } finally {
      act(() => useUiStore.setState({ setFullscreen, fullscreen: false }));
    }
  });

  it("keeps the same surface and chat session across cinema, reading and AI layouts", async () => {
    const user = userEvent.setup();
    const surface = screen.getByLabelText("Native video surface");
    const layout = within(screen.getByRole("group", { name: "窗口布局" }));
    expect(layout.getByRole("button", { name: "观影" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.queryByRole("separator")).toBeNull();
    await user.click(layout.getByRole("button", { name: "阅读" }));
    expect(screen.getByRole("region", { name: "文稿" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "收起工作区" }));
    expect(screen.queryByRole("region", { name: "文稿" })).toBeNull();
    await user.click(screen.getByRole("button", { name: "选集列表" }));
    await user.click(layout.getByRole("button", { name: "打开 AI 对话" }));
    const dock = screen.getByRole("complementary", { name: "AI 对话" });
    expect(dock).not.toHaveAttribute("inert");
    expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
    await user.click(layout.getByRole("button", { name: "阅读" }));
    expect(dock).toHaveAttribute("inert");
    expect(dock).toHaveAttribute("aria-hidden", "true");
    expect(screen.getByRole("region", { name: "选集列表" })).toBeVisible();
    await user.click(screen.getByRole("button", { name: "选集列表" }));
    expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
    await user.click(layout.getByRole("button", { name: "打开 AI 对话" }));
    expect(screen.getByRole("complementary", { name: "AI 对话" })).toBe(dock);
    await user.click(layout.getByRole("button", { name: "观影" }));
    expect(dock).toHaveAttribute("inert");
    expect(screen.getByLabelText("Native video surface")).toBe(surface);
  });

  it("opens the existing URL entry directly from the welcome screen and returns to cinema", async () => {
    const user = userEvent.setup();
    const surface = screen.getByLabelText("Native video surface");
    await user.click(within(surface).getByRole("button", { name: "打开链接" }));
    expect(await screen.findByPlaceholderText("https://www.youtube.com/watch?v=…")).toBeInTheDocument();
    expect(surface.closest('[aria-hidden="true"]')).not.toBeNull();
    await user.click(screen.getByRole("button", { name: "观影" }));
    expect(screen.getByLabelText("Native video surface")).toBe(surface);
    expect(surface.closest('[aria-hidden="true"]')).toBeNull();
    expect(cachedResolveCalls()).toHaveLength(0);
  });

  it("can pair any reading tool with AI and restore its separate widths after a narrow window or fullscreen", async () => {
    const user = userEvent.setup();
    const surface = screen.getByLabelText("Native video surface");
    const pair = screen.getByRole("button", { name: "并排" });
    const resize = (width: number) => {
      vi.stubGlobal("innerWidth", width);
      fireEvent(window, new Event("resize"));
    };
    try {
      resize(1440);
      await user.click(pair);
      const dock = screen.getByRole("complementary", { name: "AI 对话" });
      expect(pair).toHaveAttribute("aria-pressed", "true");
      expect(screen.getByRole("region", { name: "文稿" })).toBeVisible();
      const reader = screen.getByRole("separator", { name: "调整阅读面板宽度" });
      const chat = screen.getByRole("separator", { name: "调整 AI 对话宽度" });
      fireEvent.keyDown(reader, { key: "ArrowRight", code: "ArrowRight" });
      fireEvent.keyDown(chat, { key: "ArrowLeft", code: "ArrowLeft" });
      expect(reader).toHaveAttribute("aria-valuenow", "368");
      expect(dock.style.width).toBe("392px");

      await user.click(screen.getByRole("button", { name: "选集列表" }));
      expect(screen.getByRole("region", { name: "选集列表" })).toBeVisible();
      expect(screen.getByRole("complementary", { name: "AI 对话" })).toBe(dock);
      resize(960);
      expect(reader).toHaveAttribute("aria-valuenow", "282");
      expect(dock.style.width).toBe("306px");
      resize(932);
      expect(reader).toHaveAttribute("aria-valuenow", "280");
      expect(dock.style.width).toBe("280px");
      resize(931);
      expect(pair).toBeDisabled();
      expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
      expect(dock.style.width).toBe("380px");

      resize(1440);
      expect(screen.getByRole("region", { name: "选集列表" })).toBeVisible();
      expect(dock.style.width).toBe("392px");
      act(() => useUiStore.setState({ fullscreen: true }));
      expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
      expect(screen.getByRole("complementary", { name: "AI 对话" })).toBe(dock);
      act(() => useUiStore.setState({ fullscreen: false }));
      expect(screen.getByRole("separator", { name: "调整阅读面板宽度" })).toHaveAttribute("aria-valuenow", "368");
      await user.keyboard("{Escape}");
      expect(dock).toHaveAttribute("inert");
      expect(screen.getByRole("region", { name: "选集列表" })).toBeVisible();
      await user.click(screen.getByRole("button", { name: "打开 AI 对话" }));
      expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
      expect(dock.style.width).toBe("380px");
      await user.click(screen.getByRole("button", { name: "并排" }));
      await user.click(screen.getByRole("button", { name: "仅显示 AI 对话" }));
      expect(screen.queryByRole("region", { name: "选集列表" })).toBeNull();
      expect(screen.getByRole("complementary", { name: "AI 对话" })).toBe(dock);
      await user.click(screen.getByRole("button", { name: "观影" }));
      expect(screen.getByLabelText("Native video surface")).toBe(surface);
    } finally {
      vi.unstubAllGlobals();
      fireEvent(window, new Event("resize"));
    }
  });

  it("keeps chat and sidebar mutually exclusive on the new tab", async () => {
    const user = userEvent.setup();
    const { useChatUiStore } = await import(
      "@dawnsight/chat-ui/chatUiStore"
    );
    useChatUiStore.setState({ chatOpen: false });

    const rail = screen.getByRole("navigation", { name: "工作区导航" });
    const titleBar = screen.getByRole("banner", { name: "应用标题栏" });
    await user.click(within(titleBar).getByRole("button", { name: "打开 AI 对话" }));
    expect(useChatUiStore.getState().chatOpen).toBe(true);

    await user.click(within(rail).getByRole("button", { name: "在线媒体" }));
    expect(useChatUiStore.getState().chatOpen).toBe(false);
    expect(
      await screen.findByText("尚未打开在线媒体。"),
    ).toBeInTheDocument();
  });

  it("gives keyboard-focused fullscreen buttons Space without stealing playback shortcuts after mouse clicks", async () => {
    const user = userEvent.setup();
    const player = usePlayerStore.getState();
    const ui = useUiStore.getState();
    const pause = vi.fn(async () => {});
    const toggleFullscreen = vi.fn(async () => {});
    const setFullscreen = vi.fn(async () => {});
    try {
      act(() => {
        usePlayerStore.setState({ status: "Playing", underlay: true, pause });
        useUiStore.setState({ fullscreen: true, toggleFullscreen, setFullscreen });
      });
      const exit = screen.getByRole("button", { name: "退出全屏" });
      act(() => exit.focus());
      await user.keyboard(" ");
      expect(toggleFullscreen).toHaveBeenCalledTimes(1);
      expect(pause).not.toHaveBeenCalled();
      await user.keyboard("f{Escape}");
      expect(toggleFullscreen).toHaveBeenCalledTimes(2);
      expect(setFullscreen).toHaveBeenCalledExactlyOnceWith(false);
      await user.click(exit);
      await user.keyboard("  ");
      expect(toggleFullscreen).toHaveBeenCalledTimes(3);
      expect(pause).toHaveBeenCalledTimes(2);
    } finally {
      act(() => {
        usePlayerStore.setState({ status: player.status, underlay: player.underlay, pause: player.pause });
        useUiStore.setState({ fullscreen: false, toggleFullscreen: ui.toggleFullscreen, setFullscreen: ui.setFullscreen });
      });
    }
  });

  it("opens and resizes fullscreen AI without seeking, replacing the session or changing windowed width", async () => {
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "阅读" }));
    const surface = screen.getByLabelText("Native video surface");
    const width = screen.getByRole("separator", { name: "调整右侧面板宽度" }).getAttribute("aria-valuenow");
    act(() => useUiStore.setState({ fullscreen: true }));
    expect(screen.queryByRole("separator", { name: "调整右侧面板宽度" })).toBeNull();
    const chrome = screen.getByLabelText("全屏顶部控制区");
    const toggle = within(chrome).getByRole("button", { name: "打开 AI 对话" });
    await user.click(toggle);
    const dock = screen.getByRole("complementary", { name: "AI 对话" });
    const handle = screen.getByRole("separator", { name: "调整右侧面板宽度" });
    fireEvent.pointerDown(handle, { button: 0, clientX: 700, pointerId: 1 });
    fireEvent.pointerUp(handle, { clientX: 620, pointerId: 1 });
    const wider = Number(width) + 80;
    expect(dock.style.width).toBe(`${wider}px`);
    const seek = vi.spyOn(usePlayerStore.getState(), "seek");
    act(() => usePlayerStore.setState({ status: "Paused" }));
    fireEvent.keyDown(handle, { key: "ArrowRight", code: "ArrowRight" });
    expect(dock.style.width).toBe(`${wider - 12}px`);
    expect(seek).not.toHaveBeenCalled();
    seek.mockRestore();
    act(() => useUiStore.setState({ fullscreen: false }));
    expect(dock.style.width).toBe(`${width}px`);
    act(() => useUiStore.setState({ fullscreen: true }));
    expect(screen.getByRole("complementary", { name: "AI 对话" })).toBe(dock);
    expect(dock.style.width).toBe(`${wider - 12}px`);
    expect(screen.getByLabelText("Native video surface")).toBe(surface);
    const exit = vi.spyOn(useUiStore.getState(), "setFullscreen").mockResolvedValue(undefined);
    await user.keyboard("{Escape}");
    expect(dock).toHaveAttribute("inert");
    expect(exit).not.toHaveBeenCalled();
    expect(screen.queryByRole("separator", { name: "调整右侧面板宽度" })).toBeNull();
    await user.keyboard("{Escape}");
    expect(exit).toHaveBeenCalledWith(false);
    exit.mockRestore();
  });
});
