import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

import { IDLE_SNAPSHOT, type PlayerSnapshot } from "@dawnsight/contracts";
import { usePlayerStore } from "../store";
import { QualitySelect } from "./QualitySelect";

const { listPlaybackFormats, setPlaybackFormat } = vi.hoisted(() => ({
  listPlaybackFormats: vi.fn(),
  setPlaybackFormat: vi.fn(),
}));
vi.mock("../api", () => ({
  listPlaybackFormats,
  setPlaybackFormat,
  setSeekPreview: vi.fn().mockResolvedValue(undefined),
  seekPlayer: vi.fn(async (currentTimeMs: number) => ({ ...switched, currentTimeMs, revision: 12 })),
}));
vi.mock("../surfaceBridge", () => ({ ensureSurfaceBounds: vi.fn() }));

const store = usePlayerStore.getState;
const original: PlayerSnapshot = {
  ...IDLE_SNAPSHOT,
  sourceKind: "remote",
  currentFile: "https://video.example/watch?sig=PRIVATE_A",
  mediaId: "same-id",
  status: "Paused",
  currentTimeMs: 3200,
  revision: 10,
  playbackFormatId: "hd",
};
const switched = { ...original, revision: 11, playbackFormatId: "sd" };
const list = (label: string) => ({
  formats: [{ formatId: "hd", label }, { formatId: "sd", label: "360p" }],
  currentFormatId: "sd",
});

function deferred() {
  let resolve!: (snapshot: PlayerSnapshot) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<PlayerSnapshot>((ok, fail) => { resolve = ok; reject = fail; });
  return { promise, resolve, reject };
}

function renderPicker() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  render(<QueryClientProvider client={client}><QualitySelect /></QueryClientProvider>);
  return client;
}

beforeEach(() => {
  usePlayerStore.setState(usePlayerStore.getInitialState());
  store().applySnapshot(original);
  listPlaybackFormats.mockReset().mockResolvedValue(list("720p"));
  setPlaybackFormat.mockReset();
});

afterEach(cleanup);

it("isolates new pages and reloads with the same media and format IDs without caching URLs", async () => {
  const client = renderPicker();
  expect(await screen.findByText("720p")).toBeInTheDocument();
  const page = "https://video.example/watch?sig=PRIVATE_B";
  listPlaybackFormats.mockResolvedValue(list("1080p"));
  act(() => store().applySnapshot({ ...original, currentFile: page, revision: 11 }));
  expect(screen.queryByText("720p")).not.toBeInTheDocument();
  expect(await screen.findByText("1080p")).toBeInTheDocument();

  listPlaybackFormats.mockResolvedValue(list("2160p"));
  act(() => store().applyEvent({ type: "FileLoaded", payload: { path: page, durationMs: 6000 } }));
  expect(await screen.findByText("2160p")).toBeInTheDocument();
  expect(listPlaybackFormats).toHaveBeenCalledTimes(3);
  const keys = client.getQueryCache().getAll().map((query) => query.queryKey);
  expect(JSON.stringify(keys)).not.toMatch(/PRIVATE_|video\.example/);
});

it.each([null, "hls"])("does not infer current quality from a recommendation for %s", async (id) => {
  store().applySnapshot({ ...original, playbackFormatId: id });
  renderPicker();
  const picker = await screen.findByRole("combobox", { name: "选择清晰度" });
  expect(picker).toHaveTextContent("清晰度");
  expect(picker).not.toHaveTextContent(/360p|720p/);
});

it("keeps the confirmed quality on failure, then accepts a successful retry", async () => {
  renderPicker();
  const picker = await screen.findByRole("combobox", { name: "选择清晰度" });
  const request = deferred();
  setPlaybackFormat.mockReturnValueOnce(request.promise);
  let pending!: Promise<void>;
  act(() => { pending = store().setPlaybackFormat("sd"); });
  expect(picker).toBeDisabled();
  expect(picker).toHaveTextContent("720p");
  await act(async () => {
    request.reject({ code: "PlaybackError", message: "切换清晰度失败，请重试", details: "PRIVATE_ERROR" });
    await pending;
  });
  expect(picker).toBeEnabled();
  expect(picker).toHaveTextContent("720p");
  expect(store()).toMatchObject({ ...original, statusMessage: "切换清晰度失败，请重试" });

  setPlaybackFormat.mockResolvedValueOnce(switched);
  await act(async () => store().setPlaybackFormat("sd"));
  expect(picker).toHaveTextContent("360p");
  expect(store()).toMatchObject({ ...switched, statusMessage: "已切换清晰度" });
});

it.each(["success", "error"])("ignores late %s after reload and does not unlock a new request", async (result) => {
  const previous = deferred();
  setPlaybackFormat.mockReturnValueOnce(previous.promise);
  const old = store().setPlaybackFormat("sd");
  store().applyEvent({ type: "FileLoaded", payload: { path: original.currentFile!, durationMs: 6000 } });
  store().setStatusMessage("重新打开");
  const next = deferred();
  setPlaybackFormat.mockReturnValueOnce(next.promise);
  const latest = store().setPlaybackFormat("sd");
  if (result === "success") previous.resolve(switched);
  else previous.reject(new Error("前一批请求失败"));
  await old;
  expect(store().switchingQuality).toBe(true);
  expect(store().statusMessage).toBe("重新打开");
  expect(store().playbackFormatId).toBe("hd");
  next.resolve({ ...switched, revision: 13 });
  await latest;
  expect(store().switchingQuality).toBe(false);
  expect(store().revision).toBe(13);
});

it("keeps a pending seek preview when the quality switch finishes", async () => {
  const request = deferred();
  setPlaybackFormat.mockReturnValueOnce(request.promise);
  const pending = store().setPlaybackFormat("sd");
  store().setSeeking(true);
  store().setPreviewTime(60000);
  request.resolve(switched);
  await pending;
  expect(store()).toMatchObject({
    revision: switched.revision,
    playbackFormatId: "sd",
    isSeeking: true,
    seekOriginMs: original.currentTimeMs,
    currentTimeMs: 60000,
  });
  await store().seek(60500);
  expect(store()).toMatchObject({ isSeeking: false, seekOriginMs: null, currentTimeMs: 60500 });
});

it("does not announce a stale switch after a newer playback action", async () => {
  setPlaybackFormat.mockResolvedValueOnce(switched);
  const pending = store().setPlaybackFormat("sd");
  store().applySnapshot({ ...original, revision: 12, status: "Playing" });
  store().setStatusMessage("继续播放");
  await pending;
  expect(store()).toMatchObject({ playbackFormatId: "hd", revision: 12, statusMessage: "继续播放" });
});

it("honors a playback error event even if its revision did not change", async () => {
  setPlaybackFormat.mockResolvedValueOnce(switched);
  const pending = store().setPlaybackFormat("sd");
  const error = { code: "PlaybackError", message: "在线播放中断" };
  store().applyEvent({ type: "Error", payload: { error } });
  await pending;
  expect(store()).toMatchObject({
    playbackFormatId: "hd", status: "Error", error, statusMessage: error.message,
  });
});

it("ignores reselecting the confirmed format and a reply that did not advance playback", async () => {
  await store().setPlaybackFormat("hd");
  expect(setPlaybackFormat).not.toHaveBeenCalled();
  setPlaybackFormat.mockResolvedValueOnce({ ...switched, revision: original.revision });
  await store().setPlaybackFormat("sd");
  expect(store().playbackFormatId).toBe("hd");
  expect(store().statusMessage).not.toBe("已切换清晰度");
});
