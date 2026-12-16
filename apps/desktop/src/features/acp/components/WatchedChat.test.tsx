import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePlayerStore } from "@/features/player";
import { WatchedChat } from "./WatchedChat";

const { ask, cancel, episodes, tracks } = vi.hoisted(() => ({ ask: vi.fn(), cancel: vi.fn(), episodes: vi.fn(), tracks: vi.fn() }));
vi.mock("../api", () => ({ askWatchedDialogue: ask, cancelWatchedDialogue: cancel, watchedEpisodes: episodes, watchedTracks: tracks }));

const replay = {
  id: "first", totalMs: 1000, omissions: [],
  segments: [{ startMs: 5000, endMs: 6000, quote: "门铃响了。" }],
};

function mount() {
  return render(<WatchedChat mediaPath="/clip.mp4" subtitleChoiceId="sidecar:/clip.srt" onExit={vi.fn()} />);
}

function submit() {
  const input = screen.getByRole("textbox");
  fireEvent.change(input, { target: { value: "发生了什么？" } });
  fireEvent.keyDown(input, { key: "Enter", code: "Enter" });
}

beforeEach(() => {
  usePlayerStore.setState({ currentFile: "/clip.mp4", currentTimeMs: 9000, status: "Paused", revision: 3, isSeeking: false, seekOriginMs: null, replay: null });
  cancel.mockResolvedValue(undefined);
});

afterEach(() => {
  cleanup();
  vi.resetAllMocks();
});

it("sends only a local question, hides quotes on rewind and clears them on mode changes", async () => {
  ask.mockResolvedValue(replay);
  mount();
  submit();
  await screen.findByText("门铃响了。");
  expect(ask.mock.calls[0][0]).toEqual({
    requestId: expect.any(String), text: "发生了什么？", mode: "strict",
    mediaPath: "/clip.mp4", positionMs: 9000, revision: 3, subtitleChoiceId: "sidecar:/clip.srt",
  });
  act(() => usePlayerStore.setState({ currentTimeMs: 4000 }));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  fireEvent.click(screen.getByText("二刷"));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  submit();
  await screen.findByText("门铃响了。");
  expect(ask.mock.calls[1][0].mode).toEqual("rewatch");
  fireEvent.click(screen.getByText("严格"));
  expect(screen.queryByText("门铃响了。")).toBeNull();
});

it("keeps a late strict answer hidden through a forward seek preview until the anchor is reached", async () => {
  let finish!: (preview: typeof replay) => void;
  ask.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  mount();
  submit();
  await waitFor(() => expect(ask).toHaveBeenCalledOnce());
  act(() => usePlayerStore.setState({ currentTimeMs: 4000 }));
  await act(async () => finish(replay));
  expect(screen.getByText(/已隐藏上次回答/)).toBeTruthy();
  act(() => usePlayerStore.setState({ currentTimeMs: 10000, isSeeking: true, seekOriginMs: 4000 }));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  act(() => usePlayerStore.setState({ currentTimeMs: 9000, isSeeking: false, seekOriginMs: null }));
  expect(screen.getByText("门铃响了。")).toBeTruthy();
});

it("cancels the original request on mode change and drops a late completion", async () => {
  let finish!: (preview: typeof replay) => void;
  ask.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  mount();
  fireEvent.click(screen.getByText("二刷"));
  submit();
  await waitFor(() => expect(ask).toHaveBeenCalledOnce());
  fireEvent.click(screen.getByText("严格"));
  expect(cancel).toHaveBeenCalledWith(ask.mock.calls[0][0].requestId);
  await act(async () => finish(replay));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  expect(screen.queryByText("发生了什么？")).toBeNull();
});

it("does not send unknown tracks and never exposes diagnostic text", async () => {
  const view = render(<WatchedChat mediaPath="/clip.mp4" onExit={vi.fn()} />);
  expect((screen.getByRole("textbox") as HTMLTextAreaElement).disabled).toBe(true);
  expect(ask).not.toHaveBeenCalled();
  view.unmount();
  ask.mockRejectedValue({ code: "BadRequest", message: "缺少观看记录", details: "private" });
  mount();
  submit();
  expect((await screen.findByRole("alert")).textContent).toBe("缺少观看记录");
});

it("discards a completion racing the cancel request without claiming remote cancellation", async () => {
  let finish!: (preview: typeof replay) => void;
  ask.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  mount();
  submit();
  fireEvent.click(await screen.findByText("取消提问"));
  await act(async () => finish(replay));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  expect(screen.getByRole("alert").textContent).toContain("已丢弃结果");
  expect(cancel).toHaveBeenCalledWith(ask.mock.calls[0][0].requestId);
});

it("opts into one track per episode, keeps the draft and revokes the preview on removal", async () => {
  episodes.mockResolvedValue([[1, 1]]);
  tracks.mockResolvedValue([{ token: "opaque", label: "字幕 1 · 外挂" }]);
  ask.mockResolvedValue({ ...replay, segments: [{ ...replay.segments[0], episode: [1, 1] }] });
  mount();
  expect(screen.getByText(/在本地检索所选各集的已看台词.*最多 96 句发给 AI/)).toBeTruthy();
  expect(episodes).not.toHaveBeenCalled();
  const input = screen.getByRole("textbox");
  fireEvent.change(input, { target: { value: "谁？" } });
  fireEvent.click(screen.getByText("添加剧集"));
  fireEvent.click(await screen.findByText("第1季 第1集"));
  expect(tracks).toHaveBeenCalledWith("/clip.mp4", "strict", 1, 1);
  fireEvent.click(await screen.findByText("字幕 1 · 外挂"));
  expect(ask).not.toHaveBeenCalled();
  fireEvent.keyDown(input, { key: "Enter", code: "Enter" });
  await screen.findByText("门铃响了。");
  expect(screen.getByText(/第1季 第1集 0:05–0:06/)).toBeTruthy();
  expect(ask.mock.calls[0][0]).toMatchObject({
    text: "谁？", sources: [{ season: 1, episode: 1, token: "opaque" }],
  });
  expect(ask.mock.calls[0][0].sources[0]).not.toHaveProperty("label");
  fireEvent.click(screen.getByLabelText("移除第1季 第1集"));
  expect(cancel).toHaveBeenCalledWith(ask.mock.calls[0][0].requestId);
  expect(screen.queryByText("门铃响了。")).toBeNull();
});

it("drops late track results on mode change and keeps diagnostics private", async () => {
  let finish!: (value: unknown) => void;
  episodes.mockResolvedValue([[2, 4]]);
  tracks.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  mount();
  fireEvent.click(screen.getByText("二刷"));
  fireEvent.click(screen.getByText("添加剧集"));
  fireEvent.click(await screen.findByText("第2季 第4集"));
  fireEvent.click(screen.getByText("严格"));
  await act(async () => finish([{ token: "private", label: "后集字幕" }]));
  expect(screen.queryByText("后集字幕")).toBeNull();
  episodes.mockRejectedValue({ code: "BadRequest", message: "请重新选择", details: "private" });
  fireEvent.click(screen.getByText("添加剧集"));
  expect((await screen.findByRole("alert")).textContent).toBe("请重新选择");
  expect(ask).not.toHaveBeenCalled();
});
