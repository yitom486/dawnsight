import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { usePlayerStore } from "../store";
import { SeekBar } from "./SeekBar";
import { TimelineMarkersProvider, usePublishMarkers } from "./TimelineMarkers";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: vi.fn() }));
vi.mock("@/features/media", () => ({
  useMediaInfoQuery: () => ({ data: { chapters: [
    { id: 1, startMs: 0, title: "片头" }, { id: 2, startMs: 1080, title: "第二章" },
  ] } }),
}));

const path = "/sample/episode.mkv";
const client = new QueryClient();
const seek = vi.fn();
const image = () => document.querySelector("[data-seek-frame]");
const step = async (ms: number) => act(async () => { await vi.advanceTimersByTimeAsync(ms); });
const update = (patch: Partial<ReturnType<typeof usePlayerStore.getState>>) =>
  act(() => usePlayerStore.setState(patch));

const items: [] = [];
function Future() {
  usePublishMarkers(path, items, true);
  return null;
}

function view(future = false) {
  return (
    <QueryClientProvider client={client}>
      <TimelineMarkersProvider>
        <SeekBar />
        {future && <Future />}
      </TimelineMarkersProvider>
    </QueryClientProvider>
  );
}

function mount(future = false) {
  const { rerender, container } = render(view(future));
  const track = container.querySelector<HTMLElement>('[data-slot="seek-track"]')!;
  vi.spyOn(track, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 1000, 20));
  return {
    track, rerender,
    hover: (clientX: number) => fireEvent.pointerMove(track, { clientX, pointerType: "mouse" }),
  };
}

beforeEach(() => {
  vi.useFakeTimers();
  usePlayerStore.setState({
    currentFile: path, revision: 7, status: "Paused", sourceKind: "local",
    underlay: true, currentTimeMs: 6000, durationMs: 10000, seek,
  });
  vi.mocked(invoke).mockImplementation(async (_, args) => ({
    ptsMs: (args as {targetMs: number}).targetMs, data: "jpeg",
  }));
});

afterEach(() => {
  cleanup();
  client.clear();
  vi.useRealTimers();
  vi.resetAllMocks();
  usePlayerStore.setState(usePlayerStore.getInitialState(), true);
});

describe("local seek thumbnails", () => {
  it("prioritizes the centre and reads near neighbours before the edges, without moving the player", async () => {
    const { hover, track } = mount();
    hover(350);
    await step(170);
    expect(track.querySelectorAll("img")).toHaveLength(1);
    expect(invoke).toHaveBeenCalledTimes(1);
    await step(260);
    const targets = vi.mocked(invoke).mock.calls.map(([, args]) => (args as {targetMs: number}).targetMs);
    expect(targets).toEqual([3500, 2500, 4500, 1500, 5500]);
    const pictures = track.querySelectorAll("img");
    expect(pictures).toHaveLength(5);
    expect(pictures[2]).toHaveAttribute("data-seek-frame");
    expect(screen.getByRole("tooltip")).toHaveTextContent(/0:01.*0:02.*0:04.*0:05/);
    expect(seek).not.toHaveBeenCalled();
  });

  it("aborts the remaining strip when the cursor leaves during an in-flight side frame", async () => {
    let finish!: (data: unknown) => void;
    vi.mocked(invoke).mockResolvedValueOnce({ ptsMs: 3500, data: "centre" })
      .mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const { hover, track } = mount();
    hover(350);
    await step(160);
    await step(300);
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(image()).toHaveAttribute("src", "data:image/jpeg;base64,centre");
    fireEvent.pointerLeave(track);
    finish({ ptsMs: 2500, data: "late" });
    await step(500);
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(screen.queryByRole("tooltip")).toBeNull();
  });

  it("keeps the exact pointer marker near the edge and cancels neighbour work on a new file", async () => {
    const { hover, track } = mount();
    hover(10);
    await step(160);
    expect(track.querySelector<HTMLElement>("[data-preview-position]")?.style.left).toBe("1%");
    expect(invoke).toHaveBeenCalledTimes(1);
    update({ currentFile: "/sample/other.mkv", formatSession: 2, revision: 8 });
    await step(350);
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(track.querySelector("[data-preview-position]")).toBeNull();
    expect(track.querySelector("img")).toBeNull();
  });

  it("omits failed neighbours and limits the whole strip to the drag origin", async () => {
    vi.mocked(invoke).mockResolvedValueOnce({ ptsMs: 5500, data: "centre" })
      .mockRejectedValueOnce(new Error("private"));
    const { track } = mount();
    update({ isSeeking: true, currentTimeMs: 5500, seekOriginMs: 6000 });
    await step(100);
    await step(5);
    await step(300);
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(vi.mocked(invoke).mock.lastCall?.[1]).toMatchObject({ targetMs: 3500, maxMs: 3750 });
    expect(track.querySelectorAll("img")).toHaveLength(2);
    expect(document.body.textContent).not.toContain("private");
    update({ currentTimeMs: 6500 });
    expect(track.querySelectorAll("img")).toHaveLength(0);
  });

  it("coalesces hover, clamps on each side of a chapter and only sends timing data", async () => {
    const { hover, track } = mount();
    hover(30);
    await step(100);
    hover(105);
    await step(100);
    expect(invoke).not.toHaveBeenCalled();
    await step(60);
    expect(invoke).toHaveBeenCalledExactlyOnceWith("player_preview_frame", {
      revision: 7, targetMs: 1000, maxMs: 1079, allowFuture: false,
    });
    expect(image()).toHaveAttribute("src", "data:image/jpeg;base64,jpeg");
    hover(110);
    expect(image()).toBeNull();
    await step(180);
    expect(invoke).toHaveBeenLastCalledWith("player_preview_frame", {
      revision: 7, targetMs: 1080, maxMs: 1330, allowFuture: false,
    });
    fireEvent.pointerLeave(track);
    expect(screen.queryByRole("tooltip")).toBeNull();
    expect(seek).not.toHaveBeenCalled();
  });

  it("samples the latest value during a continuous drag, with the original head as the limit", async () => {
    mount();
    update({ isSeeking: true, seekOriginMs: 6000 });
    for (let i = 0; i < 10; i++) {
      update({ currentTimeMs: 2000 + i * 250 });
      await step(30);
    }
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ targetMs: 2500 });
    await step(210);
    expect(vi.mocked(invoke).mock.lastCall?.[1]).toMatchObject({ targetMs: 4250 });
    await step(1); // Flush the query notification after React commits the sampled target.
    expect(image()).not.toBeNull();
    update({ currentTimeMs: 6001 });
    expect(image()).toBeNull();
    await step(200);
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(seek).not.toHaveBeenCalled();
  });

  it("revokes future frames as soon as the timeline closes", async () => {
    const { hover, rerender } = mount(true);
    hover(800);
    await step(170);
    expect(image()).not.toBeNull();
    expect(vi.mocked(invoke).mock.calls[0][1]).toMatchObject({ allowFuture: true });
    rerender(view());
    expect(image()).toBeNull();
    expect(screen.getByRole("tooltip")).toHaveTextContent("0:08");
    await step(200);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it("drops late results on reopening the same path and ignores superseded positions", async () => {
    let finish!: (data: unknown) => void;
    vi.mocked(invoke).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    const { hover } = mount();
    hover(200);
    await step(180);
    hover(300);
    await step(180);
    finish({ ptsMs: 2000, data: "old" });
    await step(20);
    expect(image()).toHaveAttribute("src", "data:image/jpeg;base64,jpeg");
    update({ formatSession: 4, revision: 8 });
    expect(screen.queryByRole("tooltip")).toBeNull();
    await step(200);
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("keeps the time label when a capture fails or falls outside the requested interval", async () => {
    vi.mocked(invoke).mockRejectedValueOnce({ details: "/private" })
      .mockResolvedValueOnce({ ptsMs: 8000, data: "future" });
    const { hover } = mount();
    for (const x of [120, 230]) {
      hover(x);
      await step(170);
      expect(screen.getByRole("tooltip")).toHaveTextContent("第二章");
      expect(document.body.textContent).not.toContain("/private");
      expect(image()).toBeNull();
    }
    expect(invoke).toHaveBeenCalledTimes(2);
  });

  it("never captures for native child windows, remote sources, or replay", async () => {
    update({ underlay: false });
    const { hover } = mount();
    hover(200);
    await step(200);
    update({ underlay: true, sourceKind: "remote" });
    await step(200);
    update({ sourceKind: "local", replay: {
      id: 1, index: 0, count: 1, returning: false, returnMs: 6000, archiveAnchor: false, restoreFailed: false,
    } });
    await step(200);
    expect(invoke).not.toHaveBeenCalled();
  });
});
