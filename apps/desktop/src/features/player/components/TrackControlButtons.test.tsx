import { createRef } from "react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import {
  Tooltip,
  TooltipProvider,
  TooltipTrigger,
} from "@dawnsight/ui/tooltip";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player/store";
import { usePlayerHotkeys } from "../hooks/usePlayerHotkeys";
import { useTrackStore } from "@/features/player/trackStore";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: vi.fn().mockImplementation(() => ({ onmessage: null })),
}));

import { invoke } from "@tauri-apps/api/core";

import { RateSelect } from "./RateSelect";
import { TrackControlButtons, TrackControlsProvider } from "./TrackControlButtons";

function PlayerHotkeys() {
  usePlayerHotkeys();
  return null;
}

type Menu = "sidebar" | "bar" | "hidden";

function renderMenus(initial: Menu = "sidebar") {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const tree = (menu: Menu) => (
    <QueryClientProvider client={client}>
      <TooltipProvider>
        <PlayerHotkeys />
        <TrackControlsProvider>
          {menu !== "hidden" ? <TrackControlButtons variant={menu} /> : null}
        </TrackControlsProvider>
      </TooltipProvider>
    </QueryClientProvider>
  );
  const { rerender } = render(tree(initial));
  return (next: Menu) => rerender(tree(next));
}

beforeEach(() => {
  vi.mocked(invoke).mockImplementation((cmd: string) => {
    if (cmd === "subtitle_list_choices")
      return Promise.resolve([
        {
          id: "cache:subdl:en",
          source: "Sidecar",
          label: "下载 · subdl · en",
          supported: true,
          streamIndex: null,
          externalPath: null,
          codecName: "srt",
          language: "en",
        },
      ]);
    if (cmd === "media_inspect")
      return Promise.resolve({
        path: "C:\\v\\a.mp4",
        streams: [],
        chapters: [],
      });
    return Promise.resolve(null);
  });
  useTrackStore.setState({
    subtitleChoiceId: "cache:subdl:en",
    subtitleVisible: true,
    audioStreamIndex: null,
    directoryPrefs: {},
    captionStyle: { size: "normal", position: "normal", background: false },
  });
  usePlayerStore.setState({
    currentFile: "C:\\v\\a.mp4",
    status: "Paused",
    underlay: false,
    subtitleDelayMs: 0,
    currentTimeMs: 0,
    rate: 0.5,
  });
  localStorage.clear();
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("TrackControlButtons subtitle menu", () => {
  it("syncs tracks without an open menu and keeps them when panels change", async () => {
    const user = userEvent.setup();
    const mockInvoke = vi.mocked(invoke);
    const base = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, payload) => {
      if (cmd === "media_inspect") {
        return { streams: [
          { kind: "Audio", index: 2, language: "en" },
          { kind: "Audio", index: 4, language: "zh" },
        ] };
      }
      return base(cmd, payload);
    });
    const trackCalls = () => mockInvoke.mock.calls.filter(
      ([cmd]) => cmd === "player_set_subtitle" || cmd === "player_set_audio",
    );
    const switchMenu = renderMenus("hidden");
    await waitFor(() => {
      expect(trackCalls()).toContainEqual(["player_set_audio", { streamIndex: 2 }]);
      expect(trackCalls()).toContainEqual([
        "player_set_subtitle",
        expect.objectContaining({ choiceId: "cache:subdl:en" }),
      ]);
    });
    switchMenu("sidebar");
    expect(screen.getByText("subdl · en")).toBeInTheDocument();
    await user.click(screen.getByRole("combobox", { name: "选择音轨" }));
    await user.click(await screen.findByRole("option", { name: /zh/ }));
    const selected = trackCalls();
    expect(selected.filter(([cmd]) => cmd === "player_set_audio")).toEqual([
      ["player_set_audio", { streamIndex: 2 }],
      ["player_set_audio", { streamIndex: 4 }],
    ]);
    switchMenu("hidden");
    switchMenu("bar");
    expect(screen.getByText("subdl · en")).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "选择音轨" })).toHaveTextContent("zh");
    expect(trackCalls()).toEqual(selected);
  });

  it("filters a 34-track popup and keeps the selected Chinese variant", async () => {
    const user = userEvent.setup();
    const choices = Array.from({ length: 34 }, (_, i) => ({
      id: `embedded:${i + 2}`,
      streamIndex: i + 2,
      source: "Embedded",
      label: `内嵌 · ${["简体中文", "繁体中文"][i] ?? "Track " + i} · subrip`,
      language: i < 2 ? "chi" : "en",
      codecName: "subrip",
      supported: true,
    }));
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "subtitle_list_choices") return choices;
      if (cmd === "media_inspect") return { streams: [], chapters: [] };
      return null;
    });
    usePlayerStore.setState({ underlay: true, currentFile: "/shows/movie.mkv" });
    renderMenus("bar");
    expect(await screen.findByText("简体中文")).toBeInTheDocument();
    expect(screen.queryByText(/繁体/)).not.toBeInTheDocument();
    const trigger = screen.getByRole("combobox", { name: "选择字幕" });
    await user.click(trigger);
    const input = await screen.findByPlaceholderText("搜索字幕");
    expect(screen.getAllByRole("option")).toHaveLength(34);
    const seek = vi.spyOn(usePlayerStore.getState(), "seek");
    await user.type(input, "繁体{ArrowLeft}{ArrowRight}");
    expect(seek).not.toHaveBeenCalled();
    seek.mockRestore();
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(1));
    await user.click(screen.getByRole("option", { name: /繁体/ }));
    await waitFor(() => expect(trigger).toHaveTextContent("繁体中文"));
    expect(useTrackStore.getState().subtitleChoiceId).toBe("embedded:3");
    expect(trigger).toHaveAttribute("aria-expanded", "false");
  });

  it("updates subtitle appearance without closing the settings menu", async () => {
    const user = userEvent.setup();
    const mockInvoke = vi.mocked(invoke);
    const base = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, payload) => {
      if (cmd === "player_set_subtitle_delay" && payload && "delayMs" in payload) {
        return payload.delayMs;
      }
      return base(cmd, payload);
    });
    usePlayerStore.setState({ underlay: true });
    renderMenus("bar");
    await user.click(await screen.findByRole("button", { name: "字幕设置" }));
    await user.click(await screen.findByText("大"));
    await user.click(screen.getByText("靠上"));
    await user.click(screen.getByText("半透明底色"));
    expect(useTrackStore.getState().captionStyle).toEqual({
      size: "large",
      position: "high",
      background: true,
    });
    await user.click(screen.getByText("使用 ASS 原始样式"));
    expect(useTrackStore.getState().captionStyle.useAss).toBe(false);
    await user.click(screen.getByText("提前 0.1 秒"));
    await waitFor(() => expect(usePlayerStore.getState().subtitleDelayMs).toBe(-100));
    await user.click(screen.getByText("重置字幕时间"));
    await waitFor(() => expect(usePlayerStore.getState().subtitleDelayMs).toBe(0));
  });

  it("opens the menu and toggles surface visibility", async () => {
    const user = userEvent.setup();
    renderMenus();
    // 按钮文案会剥掉"下载 · "前缀（菜单项里才是全名）。
    const trigger = await screen.findByText("subdl · en", undefined, {
      timeout: 8000,
    });
    await user.click(trigger);
    const toggle = await screen.findByRole("switch", { name: "显示字幕" });
    expect(toggle).toBeInTheDocument();
    expect(screen.getByRole("dialog")).toHaveClass("z-[100]");
    const track = screen.getByRole("option", {
      name: "下载 · subdl · en",
    });
    expect(track).toHaveAttribute("aria-selected", "true");
    await user.click(toggle);
    await waitFor(() => {
      expect(useTrackStore.getState().subtitleVisible).toBe(false);
    });
    // 选中轨不受影响。
    expect(useTrackStore.getState().subtitleChoiceId).toBe("cache:subdl:en");
  });
});

describe("shared primitive ref forwarding", () => {
  // Lock the Base UI render-chain contract: shared wrappers must forward refs,
  // or floating-layer positioning can fail silently.
  it("Button exposes the DOM node", () => {
    const ref = createRef<HTMLButtonElement>();
    render(<Button ref={ref}>x</Button>);
    expect(ref.current).toBeInstanceOf(HTMLButtonElement);
  });

  it("nested render trigger chains deliver the anchor to every layer", () => {
    let menuEl: Element | null = null;
    let tipEl: Element | null = null;
    render(
      <TooltipProvider>
        <DropdownMenu>
          <Tooltip>
            <TooltipTrigger
              ref={(node: HTMLElement | null) => {
                tipEl = node;
              }}
              render={
                <DropdownMenuTrigger
                  ref={(node: HTMLElement | null) => {
                    menuEl = node;
                  }}
                  render={<Button>x</Button>}
                />
              }
            />
          </Tooltip>
        </DropdownMenu>
      </TooltipProvider>,
    );
    expect(menuEl).toBeInstanceOf(HTMLButtonElement);
    expect(tipEl).toBe(menuEl);
  });
});

describe("RateSelect menu", () => {
  it("opens the playback speed menu", async () => {
    const user = userEvent.setup();
    render(<RateSelect />);

    await user.click(screen.getByRole("combobox", { name: "选择播放速度" }));

    expect(await screen.findByPlaceholderText("搜索倍速")).toBeInTheDocument();
    const oneRate = screen.getByRole("option", { name: "1x" });
    expect(oneRate).toBeInTheDocument();
    expect(oneRate).toHaveAttribute("aria-selected", "false");
  });
});

