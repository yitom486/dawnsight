import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";

import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";
import { PlayerBar } from "./PlayerBar";

vi.mock("@/layouts/AppShell", () => ({ FullscreenToggleButton: () => null }));
vi.mock("@/features/media", () => ({ useMediaInfoQuery: () => ({ data: null }) }));
vi.mock("./TrackControlButtons", () => ({ TrackControlButtons: () => null }));

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  usePlayerStore.setState(usePlayerStore.getInitialState(), true);
  useUiStore.setState(useUiStore.getInitialState(), true);
  useChatUiStore.setState(useChatUiStore.getInitialState(), true);
});

describe("windowed player controls", () => {
  function playUnderlay() {
    vi.useFakeTimers();
    usePlayerStore.setState({
      currentFile: "/media/episode.mkv",
      status: "Playing",
      underlay: true,
      durationMs: 100_000,
    });
    const { container } = render(<PlayerBar onOpenOnline={vi.fn()} />);
    return {
      area: container,
      bar: screen.getByRole("group", { name: "播放控制" }),
      idle: () => act(() => { vi.advanceTimersByTime(3100); }),
    };
  }

  it("fades the floating bar after idle, releases subtitle space and reveals only on player movement", () => {
    const { area, bar, idle } = playUnderlay();
    const clearance = () => area.style.getPropertyValue("--player-bar-clearance");
    expect(bar).toHaveAttribute("data-player-bar", "floating");
    expect(bar).toHaveAttribute("data-visible", "true");
    expect(clearance()).not.toBe("");
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    expect(clearance()).toBe("");
    fireEvent.mouseMove(document.body);
    expect(bar).toHaveAttribute("data-visible", "false");
    fireEvent.mouseMove(area);
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.mouseEnter(bar);
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.mouseLeave(bar);
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    act(() => usePlayerStore.setState({ status: "Paused" }));
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    expect(clearance()).not.toBe("");
  });

  it("keeps keyboard and drag interactions visible until blur or global pointer release", () => {
    const { bar, idle } = playUnderlay();
    const pause = screen.getByRole("button", { name: "暂停" });
    idle();
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.focus(pause);
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.blur(pause);
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    fireEvent.pointerDown(bar, { pointerId: 12, button: 0 });
    fireEvent.pointerUp(window, { pointerId: 14 });
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.pointerCancel(window, { pointerId: 12 });
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    act(() => usePlayerStore.setState({ isSeeking: true }));
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    act(() => usePlayerStore.setState({ isSeeking: false }));
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
  });

  it("keeps the popup anchor visible when moving from the bar to the speed menu", () => {
    const { bar, idle } = playUnderlay();
    const speed = screen.getByRole("combobox", { name: "调整播放倍速" });
    fireEvent.mouseEnter(bar);
    fireEvent.click(speed);
    expect(speed).toHaveAttribute("aria-expanded", "true");
    fireEvent.mouseLeave(bar);
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    expect(screen.getByPlaceholderText("搜索倍速")).toBeInTheDocument();
  });

  it("keeps the bar on the picture with chat, reading and paired panels open", () => {
    vi.stubGlobal("innerWidth", 1440);
    const { area, bar, idle } = playUnderlay();
    const chat = document.createElement("textarea");
    document.body.append(chat);
    try {
      for (const [sidebarOpen, chatOpen] of [[false, true], [true, false], [true, true]]) {
        act(() => {
          useUiStore.setState({ sidebarOpen, sidebarTab: "notes", paired: sidebarOpen && chatOpen });
          useChatUiStore.setState({ chatOpen });
        });
        expect(bar).toHaveAttribute("data-player-bar", "floating");
        idle();
        fireEvent.keyDown(chat, { key: "a" });
        fireEvent.mouseMove(chat);
        expect(bar).toHaveAttribute("data-visible", "false");
        fireEvent.mouseMove(area);
        expect(bar).toHaveAttribute("data-visible", "true");
      }
    } finally {
      chat.remove();
    }
  });

  it("offers episode controls only for an active playlist with multiple entries", () => {
    playUnderlay();
    expect(screen.queryByRole("button", { name: "上一个" })).toBeNull();
    expect(screen.queryByRole("button", { name: "下一个" })).toBeNull();
    act(() => usePlayerStore.setState({ playlist: ["a.mkv", "b.mkv"], playlistIndex: 0 }));
    expect(screen.getByRole("button", { name: "上一个" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "下一个" })).toBeEnabled();
    act(() => usePlayerStore.setState({ playlistIndex: 1 }));
    expect(screen.getByRole("button", { name: "上一个" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "下一个" })).toBeDisabled();
  });

  it("keeps source and stop actions reachable while the overlay menu is open", () => {
    const stop = vi.fn();
    usePlayerStore.setState({ stop });
    const { bar, idle } = playUnderlay();
    fireEvent.click(screen.getByRole("button", { name: "更多播放操作" }));
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    expect(screen.getByRole("menuitem", { name: "打开文件" })).toBeEnabled();
    expect(screen.getByRole("menuitem", { name: "打开在线视频" })).toBeEnabled();
    fireEvent.click(screen.getByRole("menuitem", { name: "停止" }));
    expect(stop).toHaveBeenCalledOnce();
  });

  it("reserves space for child windows, replay and errors", () => {
    const { area, bar, idle } = playUnderlay();
    const fixed = () => {
      idle();
      expect(bar).toHaveAttribute("data-player-bar", "fixed");
      expect(bar).toHaveAttribute("data-visible", "true");
      expect(area.style.getPropertyValue("--player-bar-clearance")).toBe("");
    };
    act(() => usePlayerStore.setState({ underlay: false }));
    expect(screen.getByRole("button", { name: "打开文件" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "打开在线视频" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "停止" })).toBeEnabled();
    expect(screen.queryByRole("button", { name: "更多播放操作" })).toBeNull();
    fixed();
    act(() => usePlayerStore.setState({
      underlay: true,
      replay: { id: 10, count: 2, index: 0, returnMs: 2000, archiveAnchor: false, returning: false, restoreFailed: false },
    }));
    fixed();
    expect(screen.getByRole("button", { name: /结束并返回/ })).toBeInTheDocument();
    act(() => usePlayerStore.setState({ replay: null, status: "Error" }));
    fixed();
  });

  it("keeps chat open when switching to and closing tracks in paired mode", () => {
    vi.stubGlobal("innerWidth", 1440);
    useUiStore.setState({ sidebarTab: "notes", sidebarOpen: true, paired: true });
    useChatUiStore.setState({ chatOpen: true });
    playUnderlay();
    fireEvent.click(screen.getByRole("button", { name: "打开音轨和字幕设置" }));
    expect(useChatUiStore.getState().chatOpen).toBe(true);
    expect(useUiStore.getState().paired).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "收起音轨和字幕设置" }));
    expect(useChatUiStore.getState().chatOpen).toBe(true);
    expect(useUiStore.getState().sidebarOpen).toBe(false);
  });

  it("gives the welcome surface all available height, without hiding stopped files or errors", () => {
    render(<PlayerBar onOpenOnline={vi.fn()} />);
    expect(screen.queryByRole("group", { name: "播放控制" })).toBeNull();
    act(() => usePlayerStore.getState().setStatusMessage("上次播放位置恢复失败"));
    expect(screen.getByRole("status")).toHaveTextContent("上次播放位置恢复失败");
    expect(screen.queryByRole("group", { name: "播放控制" })).toBeNull();
    act(() => usePlayerStore.setState({
      currentFile: "/media/episode.mkv",
      status: "Idle",
      statusMessage: "已停止",
    }));
    expect(screen.getByRole("status")).toHaveTextContent("已停止");
    expect(screen.getByRole("button", { name: "播放" })).toBeDisabled();
    act(() => usePlayerStore.setState({
      status: "Error",
      currentFile: null,
      statusMessage: "",
      error: { code: "LoadError", message: "无法打开该媒体文件", details: "/private/path" },
    }));
    expect(screen.getByRole("alert")).toHaveTextContent("无法打开该媒体文件");
    expect(screen.queryByText(/private/)).toBeNull();
  });

  it("retains transport shortcuts and opens track tools without changing playback", () => {
    const toggle = vi.fn().mockResolvedValue(undefined);
    usePlayerStore.setState({
      currentFile: "/media/episode.mkv",
      status: "Paused",
      statusMessage: "episode.mkv",
      togglePlayPause: toggle,
      underlay: true,
    });
    useChatUiStore.setState({ chatOpen: true });
    useUiStore.setState({ sidebarTab: "playlist" });
    render(<PlayerBar onOpenOnline={vi.fn()} />);
    const play = screen.getByRole("button", { name: "播放" });
    expect(screen.getByRole("status")).toHaveTextContent(/^已暂停$/);
    expect(play).toHaveAttribute("aria-keyshortcuts", "Space");
    expect(screen.getByRole("combobox", { name: "调整播放倍速" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "打开音轨和字幕设置" }));
    expect(useChatUiStore.getState().chatOpen).toBe(false);
    expect(useUiStore.getState().sidebarTab).toBe("transcript");
    expect(useUiStore.getState().sidebarOpen).toBe(true);
    expect(screen.queryByRole("combobox", { name: "调整播放倍速" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "收起音轨和字幕设置" }));
    expect(useUiStore.getState().sidebarOpen).toBe(false);
    expect(screen.getByRole("combobox", { name: "调整播放倍速" })).toBeInTheDocument();
    expect(toggle).not.toHaveBeenCalled();
    fireEvent.click(play);
    expect(toggle).toHaveBeenCalledTimes(1);
    expect(usePlayerStore.getState().status).toBe("Paused");
    act(() => usePlayerStore.setState({ underlay: false }));
    expect(screen.queryByRole("combobox", { name: "调整播放倍速" })).toBeNull();
  });
});

describe("fullscreen player controls", () => {
  function enterFullscreen(underlay = true) {
    vi.useFakeTimers();
    useUiStore.setState({ fullscreen: true });
    usePlayerStore.setState({
      status: "Playing", currentFile: "/private/library/episode.mkv",
      underlay, durationMs: 100_000, playlistIndex: 0, playlist: ["episode.mkv", "next.mkv"],
    });
    const { container } = render(<PlayerBar onOpenOnline={vi.fn()} />);
    return {
      area: container,
      top: screen.getByRole("group", { name: "全屏顶部控制区" }),
      bar: screen.getByRole("group", { name: "播放控制" }),
      idle: () => act(() => { vi.advanceTimersByTime(3100); }),
    };
  }

  it("fades both bars together, restores on movement over the picture, and shows the paused state", () => {
    const { area, top, bar, idle } = enterFullscreen();
    expect(top).toHaveTextContent("episode.mkv");
    expect(top).not.toHaveTextContent("/private");
    expect(top).toHaveTextContent("1 / 2");
    expect(top).toHaveTextContent("Esc 退出全屏");
    expect(bar).toHaveAttribute("data-player-bar", "fullscreen");
    const visible = (value: boolean) => {
      expect(top).toHaveAttribute("data-visible", String(value));
      expect(bar).toHaveAttribute("data-visible", String(value));
      expect(bar.hasAttribute("data-cinema-idle")).toBe(!value);
      expect(Boolean(area.style.getPropertyValue("--player-bar-clearance"))).toBe(value);
    };
    visible(true);
    idle();
    visible(false);
    fireEvent.mouseMove(document.body, { clientY: 740 });
    visible(false);
    fireEvent.mouseMove(area, { clientY: 200 });
    visible(true);
    idle();
    visible(false);
    fireEvent.keyDown(window, { key: "ArrowUp" });
    visible(true);
    act(() => usePlayerStore.setState({ status: "Paused", rate: 1.5 }));
    idle();
    visible(true);
    expect(top).toHaveTextContent("已暂停");
    expect(top).toHaveTextContent("1.5×");
    act(() => usePlayerStore.setState({ status: "Playing" }));
    idle();
    visible(false);
  });

  it("holds on header focus and speed menus without exposing a signed source URL", () => {
    const { top, bar, idle } = enterFullscreen();
    act(() => usePlayerStore.setState({ currentFile: "https://example.test/play?secret=abc" }));
    expect(top).toHaveTextContent("example.test");
    expect(top).not.toHaveTextContent("secret");
    const chat = screen.getByRole("button", { name: "打开 AI 对话" });
    fireEvent.focus(chat);
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    act(() => useChatUiStore.setState({ chatOpen: true }));
    expect(top).not.toHaveTextContent("Esc 退出全屏");
    fireEvent.blur(chat);
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    fireEvent.keyDown(window, { key: "ArrowUp" });
    const speed = screen.getByRole("combobox", { name: "调整播放倍速" });
    fireEvent.click(speed);
    expect(speed).toHaveAttribute("aria-expanded", "true");
    fireEvent.mouseLeave(bar);
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    expect(top).toHaveAttribute("data-visible", "true");
  });

  it("reserves layout space and keeps the child-window exit reachable during playback", () => {
    const { area, top, bar, idle } = enterFullscreen(false);
    idle();
    expect(top).toHaveAttribute("data-visible", "true");
    expect(top.className).toContain("order-first");
    expect(bar).toHaveAttribute("data-visible", "false");
    expect(bar).not.toHaveAttribute("data-cinema-idle");
    expect(bar.className).not.toContain("absolute");
    expect(area.style.getPropertyValue("--player-bar-clearance")).toBe("");
    expect(screen.queryByRole("combobox", { name: "调整播放倍速" })).toBeNull();
    fireEvent.mouseEnter(top);
    expect(bar).toHaveAttribute("data-visible", "true");
    idle();
    expect(bar).toHaveAttribute("data-visible", "true");
    fireEvent.mouseLeave(top);
    idle();
    expect(bar).toHaveAttribute("data-visible", "false");
    fireEvent.mouseMove(window, { clientY: window.innerHeight - 1 });
    expect(bar).toHaveAttribute("data-visible", "true");
  });

  it("drops stale fullscreen hover state on exit without carrying it into cinema", () => {
    const { top, idle } = enterFullscreen();
    const chat = screen.getByRole("button", { name: "打开 AI 对话" });
    fireEvent.mouseEnter(chat);
    idle();
    expect(top).toHaveAttribute("data-visible", "true");
    act(() => useUiStore.setState({ fullscreen: false }));
    idle();
    const bar = screen.getByRole("group", { name: "播放控制" });
    expect(bar).toHaveAttribute("data-player-bar", "floating");
    expect(bar).toHaveAttribute("data-visible", "false");
  });
});
