import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePlayerStore } from "@/features/player";
import { WatchedChat } from "./WatchedChat";

const { ask, cancel, episodes, tracks, search } = vi.hoisted(() => ({ ask: vi.fn(), cancel: vi.fn(), episodes: vi.fn(), tracks: vi.fn(), search: vi.fn() }));
vi.mock("../api", () => ({ askWatchedDialogue: ask, searchWatchedDialogue: search, cancelWatchedDialogue: cancel, watchedEpisodes: episodes, watchedTracks: tracks }));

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
  expect(screen.getByText(/在本地检索所选各集的已看台词.*首批最多发给 AI 96 句。AI 可按需补查本次范围内的其他已看台词/)).toBeTruthy();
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

it("keeps literal searches off the agent path and revokes results before switching to AI", async () => {
  search.mockResolvedValue(replay);
  mount();
  fireEvent.change(screen.getByRole("textbox"), { target: { value: "未发出的提问" } });
  fireEvent.click(screen.getByText("本地搜索"));
  const input = screen.getByLabelText("搜索已看台词");
  fireEvent.change(input, { target: { value: "小林 | 林医生" } });
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  await screen.findByText("门铃响了。");
  expect(search.mock.calls[0]).toEqual([{
    requestId: expect.any(String), text: "小林 | 林医生", mode: "strict",
    mediaPath: "/clip.mp4", positionMs: 9000, revision: 3, subtitleChoiceId: "sidecar:/clip.srt",
  }]);
  expect(ask).not.toHaveBeenCalled();
  act(() => usePlayerStore.setState({ currentTimeMs: 4000 }));
  expect(screen.queryByText("门铃响了。")).toBeNull();
  fireEvent.click(screen.getByText("AI 问答"));
  expect(cancel).toHaveBeenCalledWith(search.mock.calls[0][0].requestId);
  expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("未发出的提问");
  expect(screen.queryByText(/林医生/)).toBeNull();
  act(() => usePlayerStore.setState({ currentTimeMs: 12000 }));
  ask.mockResolvedValue(null);
  fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter", code: "Enter" });
  await screen.findByText("已查的台词中没有找到相关原句。");
  expect(ask.mock.calls[0][0]).toMatchObject({ text: "未发出的提问", positionMs: 9000 });
});

it("keeps local mode across spoiler changes and never retries an empty or failed search with AI", async () => {
  search.mockResolvedValueOnce(null).mockRejectedValueOnce({ message: "字幕不可用", details: "private" });
  mount();
  fireEvent.click(screen.getByText("本地搜索"));
  fireEvent.click(screen.getByText("二刷"));
  const input = screen.getByLabelText("搜索已看台词");
  fireEvent.change(input, { target: { value: "不存在" } });
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  await screen.findByText("已看范围内没有匹配的原句。");
  expect(search.mock.calls[0][0].mode).toBe("rewatch");
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  expect((await screen.findByRole("alert")).textContent).toBe("字幕不可用");
  expect(ask).not.toHaveBeenCalled();
});

const pageResult = (number: number, id: string) => ({
  ...replay, id, page: { number, pages: 2, total: 8, anchorMs: 8800 },
  segments: [{ ...replay.segments[0], quote: "原句 " + number }],
});

async function firstPage() {
  search.mockResolvedValueOnce(pageResult(1, "page-a"));
  mount();
  fireEvent.click(screen.getByText("本地搜索"));
  fireEvent.change(screen.getByLabelText("搜索已看台词"), { target: { value: "原句" } });
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  await screen.findByText("原句 1");
}

it("pages from the latest local grant and keeps the host anchor while playback moves", async () => {
  await firstPage();
  expect(screen.getByText("第 1 / 2 页 · 共 8 段")).toBeTruthy();
  expect((screen.getByText("上一页") as HTMLButtonElement).disabled).toBe(true);
  act(() => usePlayerStore.setState({ currentTimeMs: 13000, revision: 4 }));
  search.mockResolvedValueOnce(pageResult(2, "page-b"));
  fireEvent.click(screen.getByText("下一页"));
  await screen.findByText("原句 2");
  expect(search.mock.calls[1][0]).toMatchObject({
    text: "原句", positionMs: 8800, revision: 4, page: { from: "page-a", direction: "next" },
  });
  expect(search.mock.calls[1][0].requestId).not.toBe(search.mock.calls[0][0].requestId);
  expect((screen.getByText("下一页") as HTMLButtonElement).disabled).toBe(true);
  expect(screen.queryByText("原句 1")).toBeNull();
  expect(cancel).not.toHaveBeenCalled();
  search.mockResolvedValueOnce(pageResult(1, "page-c"));
  fireEvent.click(screen.getByText("上一页"));
  await screen.findByText("原句 1");
  expect(search.mock.calls[2][0].page).toEqual({ from: "page-b", direction: "previous" });
  fireEvent.change(screen.getByLabelText("搜索已看台词"), { target: { value: "换个词" } });
  expect(cancel).toHaveBeenCalledWith(search.mock.calls[2][0].requestId);
  expect(screen.queryByText("原句 1")).toBeNull();
  expect(screen.queryByText("下一页")).toBeNull();
  expect(ask).not.toHaveBeenCalled();
});

it("drops a stale page on failure and starts the next search without a continuation", async () => {
  await firstPage();
  search.mockRejectedValueOnce({ message: "搜索结果已失效，请重新搜索", details: "private" });
  fireEvent.click(screen.getByText("下一页"));
  expect((await screen.findByRole("alert")).textContent).toBe("搜索结果已失效，请重新搜索");
  expect(screen.queryByText("原句 1")).toBeNull();
  expect(screen.queryByText("上一页")).toBeNull();
  expect(cancel).toHaveBeenCalledWith(search.mock.calls[0][0].requestId);
  search.mockResolvedValueOnce(null);
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  await screen.findByText("已看范围内没有匹配的原句。");
  expect(search.mock.calls[2][0]).not.toHaveProperty("page");
  expect(ask).not.toHaveBeenCalled();
});

it("revokes a pending page and ignores late results when the watch mode changes", async () => {
  await firstPage();
  let finish!: (value: unknown) => void;
  search.mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
  fireEvent.click(screen.getByText("下一页"));
  await screen.findByText("取消搜索");
  fireEvent.click(screen.getByText("二刷"));
  expect(cancel).toHaveBeenCalledWith(search.mock.calls[1][0].requestId);
  await act(async () => finish(pageResult(2, "late")));
  expect(screen.queryByText("原句 2")).toBeNull();
  expect(screen.queryByText("上一页")).toBeNull();
  expect(ask).not.toHaveBeenCalled();
});

it("keeps the interpretation and its sources under the same watch and search scope", async () => {
  const text = "听见门铃不足以判断来人是谁。";
  const answer = { ...replay, interpretation: [{ text, sources: [1] }] };
  ask.mockResolvedValue(answer);
  mount();
  submit();
  await screen.findByText(text);
  expect(screen.getByRole("button", { name: "回看原句 1，门铃响了。" })).toBeTruthy();
  act(() => usePlayerStore.setState({ currentTimeMs: 4000 }));
  expect(screen.queryByText(text)).toBeNull();
  expect(screen.queryByText("原句 1")).toBeNull();
  act(() => usePlayerStore.setState({ currentTimeMs: 9000 }));
  expect(screen.getByText(text)).toBeTruthy();
  fireEvent.click(screen.getByText("本地搜索"));
  expect(screen.queryByText(text)).toBeNull();
  search.mockResolvedValue(answer);
  fireEvent.change(screen.getByLabelText("搜索已看台词"), { target: { value: "门铃" } });
  fireEvent.click(screen.getByRole("button", { name: "搜索" }));
  await screen.findByText("门铃响了。");
  expect(screen.queryByText(text)).toBeNull();
  expect(screen.queryByText("原句 1")).toBeNull();
  expect(ask).toHaveBeenCalledOnce();
});

it("grants frames for one AI question only and never for local search", async () => {
  ask.mockResolvedValue(replay);
  search.mockResolvedValue(null);
  mount();
  const toggle = () => screen.getByRole("button", { name: "本次允许 AI 查画面" });
  fireEvent.click(toggle());
  submit();
  await screen.findByText("门铃响了。");
  expect(ask.mock.calls[0][0].allowFrames).toBe(true);
  expect(toggle()).toHaveAttribute("aria-pressed", "false");
  submit();
  await waitFor(() => expect(ask).toHaveBeenCalledTimes(2));
  expect(ask.mock.calls[1][0]).not.toHaveProperty("allowFrames");
  await screen.findByText("门铃响了。");
  fireEvent.click(toggle());
  fireEvent.click(screen.getByText("本地搜索"));
  expect(screen.queryByText(/允许 AI 查画面/)).toBeNull();
  fireEvent.change(screen.getByLabelText("搜索已看台词"), { target: { value: "门铃" } });
  fireEvent.click(screen.getByText("搜索"));
  await waitFor(() => expect(search).toHaveBeenCalledOnce());
  expect(search.mock.calls[0][0]).not.toHaveProperty("allowFrames");
});

it("retries the same question at its original focus with a fresh request and revision", async () => {
  ask.mockRejectedValueOnce(new Error("暂时失败")).mockResolvedValueOnce(replay);
  mount();
  submit();
  await screen.findByText(/暂时失败/);
  act(() => usePlayerStore.setState({ currentTimeMs: 14000, revision: 4 }));
  fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
  await screen.findByText("门铃响了。");
  expect(ask.mock.calls[1][0]).toMatchObject({ positionMs: 9000, revision: 4 });
  expect(ask.mock.calls[1][0].requestId).not.toBe(ask.mock.calls[0][0].requestId);
});
