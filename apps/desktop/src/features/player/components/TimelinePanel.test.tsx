import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { TimelineMarkersProvider } from "./TimelineMarkers";
import { TimelinePanel } from "./TimelinePanel";
import { SeekBar } from "./SeekBar";

const path = "/video/valley.mkv";
const seek = vi.fn(async () => {});
const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
const cues = Array.from({ length: 80 }, (_, index) => ({
  index, startMs: index * 1000, endMs: index * 1000 + 900, text: `雨声 ${index}`,
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));

function mount() {
  return render(
    <QueryClientProvider client={client}>
      <TimelineMarkersProvider>
        <SeekBar />
        <TimelinePanel />
      </TimelineMarkersProvider>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  usePlayerStore.setState({ currentFile: path, sourceKind: "local", status: "Paused", seek,
    currentTimeMs: 30_000, durationMs: 80_000, underlay: true });
  useTrackStore.setState({ subtitleChoiceId: "zh" });
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "media_inspect") return { chapters: [
      { id: 1, startMs: 0, title: "序章" }, { id: 2, startMs: 40_000, title: "日出" },
    ] };
    if (cmd === "library_context_for_media") return null;
    if (cmd === "chapter_segmentation_status") return { status: "succeeded", draftChapters: [
      { stableId: "a", status: "generated", startMs: 4000, endMs: 8000, title: "雨夜" },
      { stableId: "b", status: "generated", startMs: 8000, endMs: 51000, title: "山顶" },
      { stableId: "c", status: "validation_failed", startMs: 100, endMs: 300, title: "无效" },
    ] };
    if (cmd === "notes_list") return [
      { id: "1", mediaPath: path, positionMs: 12000, body: "雨停了", quotes: [] },
      { id: "2", mediaPath: path, positionMs: 5000, body: "提前引用", quotes: [{ startMs: 31000, endMs: 32000, text: "后文" }] },
      { id: "3", mediaPath: path, positionMs: 81000, body: "越界", quotes: [] },
    ];
    if (cmd === "subtitle_list_choices") return [{ id: "zh", supported: true }];
    if (cmd === "subtitle_load_choice") return { choiceId: "zh", cues };
    if (cmd === "ytdl_cached_resolve") return { chapters: [{ id: 1, startMs: 100, title: "在线片头" }] };
    throw new Error(`Unexpected request ${cmd}: ${JSON.stringify(args)}`);
  });
});

afterEach(() => {
  cleanup();
  client.clear();
  usePlayerStore.setState(usePlayerStore.getInitialState(), true);
  useTrackStore.setState(useTrackStore.getInitialState(), true);
  vi.clearAllMocks();
});

describe("timeline", () => {
  it("filters the seek track and waits for an explicit click, without starting AI or transcription", async () => {
    const { container } = mount();
    const list = within(screen.getByRole("list", { name: "时间轴结果" }));
    await list.findByText("雨夜");
    expect(list.getByText("序章")).toBeVisible();
    expect(list.getByText("雨停了")).toBeVisible();
    expect(list.queryByText(/越界|提前引用|日出|无效|山顶/)).toBeNull();
    expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd)).not.toContain("subtitle_load_choice");
    fireEvent.click(screen.getByRole("button", { name: "笔记" }));
    expect(container.querySelectorAll("[data-timeline-marker]")).toHaveLength(1);
    expect(container.querySelector("[data-timeline-marker]")).toHaveAttribute("data-timeline-marker", "note");
    fireEvent.click(screen.getByRole("button", { name: "全部" }));
    fireEvent.change(screen.getByRole("searchbox"), { target: { value: "雨声 29" } });
    await screen.findByText("雨声 29");
    expect(screen.queryByText("雨停了")).toBeNull();
    expect(seek).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("雨声 29"));
    expect(seek).toHaveBeenCalledExactlyOnceWith(29000);
    expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd).join(" ")).not.toMatch(/acp_|asr_|segmentation_start/);
  });

  it("does not reveal later records on drag, or preserve a wider scope across media or replay", async () => {
    const { container } = mount();
    await screen.findByText("雨停了");
    act(() => usePlayerStore.setState({ isSeeking: true, seekOriginMs: 30000, currentTimeMs: 75000 }));
    expect(screen.queryByText("日出")).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: "显示后续" }));
    const list = within(screen.getByRole("list", { name: "时间轴结果" }));
    expect(list.getByText("日出")).toBeVisible();
    expect(screen.getByRole("tooltip")).toHaveTextContent("日出");
    expect(screen.getByText("后文")).toBeVisible();
    act(() => usePlayerStore.setState({ currentFile: "/video/other.mkv", isSeeking: false, currentTimeMs: 1000 }));
    expect(screen.getByRole("switch")).toHaveAttribute("aria-checked", "false");
    await screen.findByText("序章");
    expect(screen.queryByText(/雨停了|后文|日出/)).toBeNull();
    act(() => usePlayerStore.setState({ replay: {
      id: 1, index: 0, count: 1, returning: false, returnMs: 1000, archiveAnchor: false, restoreFailed: false,
    } }));
    expect(screen.getByText(/返回正片后/)).toBeVisible();
    expect(container.querySelector("[data-timeline-marker]")).toBeNull();
    expect(seek).not.toHaveBeenCalled();
  });

  it("pages dense subtitle results and keeps the position during navigation", async () => {
    mount();
    fireEvent.click(screen.getByRole("button", { name: "台词" }));
    await screen.findByText("雨声 29");
    expect(screen.queryByText("雨声 30")).toBeNull();
    fireEvent.click(screen.getByRole("switch"));
    expect(screen.getAllByRole("listitem")).toHaveLength(60);
    fireEvent.click(screen.getByRole("button", { name: "下一页" }));
    expect(screen.getByText("雨声 79")).toBeVisible();
    expect(screen.queryByText("雨声 29")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "定位到当前条目" }));
    await waitFor(() => expect(screen.getByText("雨声 29")).toBeVisible());
    expect(seek).not.toHaveBeenCalled();
  });

  it("only reads cached online chapters", async () => {
    usePlayerStore.setState({ currentFile: "https://example.invalid/movie", sourceKind: "remote" });
    mount();
    await screen.findByText("在线片头");
    expect(vi.mocked(invoke).mock.calls.map(([cmd]) => cmd)).not.toContain("ytdl_resolve");
    expect(seek).not.toHaveBeenCalled();
  });

  it("labels underlay hover positions and clears filtered ticks when closing", async () => {
    const { container, rerender } = mount();
    await screen.findByText("雨停了");
    const track = container.querySelector<HTMLElement>('[data-slot="seek-track"]')!;
    vi.spyOn(track, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 800, 20));
    fireEvent.pointerMove(track, { pointerType: "mouse", clientX: 125 });
    expect(screen.getByRole("tooltip")).toHaveAttribute("data-seek-preview-placement", "above");
    expect(screen.getByRole("tooltip")).toHaveTextContent("雨停了");
    rerender(
      <QueryClientProvider client={client}>
        <TimelineMarkersProvider><SeekBar /></TimelineMarkersProvider>
      </QueryClientProvider>,
    );
    await waitFor(() => expect(container.querySelector('[data-timeline-marker="note"]')).toBeNull());
    fireEvent.pointerMove(track, { pointerType: "mouse", clientX: 500 });
    expect(screen.getByRole("tooltip")).toHaveTextContent("0:50");
    expect(screen.getByRole("tooltip")).not.toHaveTextContent("日出");
  });
});
