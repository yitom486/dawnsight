import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ReplayAnswer } from "./ReplayAnswer";

const { startReplay } = vi.hoisted(() => ({ startReplay: vi.fn() }));
vi.mock("@/features/player", () => ({ startReplay, usePlayerStore: () => false }));
afterEach(() => {
  cleanup();
  startReplay.mockReset();
});

const replay = {
  id: "plan", totalMs: 3500, omissions: ["已保留相同的片段"],
  segments: [
    { startMs: 5000, endMs: 6500, quote: "签收单在这里。" },
    { startMs: 1000, endMs: 3000, quote: "我没到场。" },
  ],
};

it("does not autoplay and passes only a plan ID and optional ordinal", async () => {
  render(<ReplayAnswer replay={replay} />);
  expect(startReplay).not.toHaveBeenCalled();
  expect(screen.getByText(/已省略 1 段/)).toBeTruthy();
  fireEvent.click(screen.getByText(/看原片 · 2 段 · 3.5 秒/));
  expect(startReplay).toHaveBeenCalledWith("plan", undefined);
  await waitFor(() => expect(screen.getByText("我没到场。").closest("button")?.disabled).toBe(false));
  startReplay.mockRejectedValueOnce({ code: "InvalidState", message: "原片引用已失效", details: "private" });
  fireEvent.click(screen.getByText("我没到场。"));
  expect(startReplay).toHaveBeenCalledWith("plan", 1);
  expect((await screen.findByRole("alert")).textContent).toBe("原片引用已失效");
});

it("omits playback controls when every reference expired", () => {
  render(<ReplayAnswer replay={{ ...replay, segments: [], totalMs: 0 }} />);
  expect(screen.queryByRole("button")).toBeNull();
  expect(startReplay).not.toHaveBeenCalled();
});

it("renders interpretations as inert prose and binds each source to the host queue", async () => {
  const prose = '<a href="file:///tmp/clip">[02:00]</a> [跳转](https://example.org)';
  render(<ReplayAnswer replay={{ ...replay, omissions: [] }} interpretation={[
    { text: prose, sources: [1, 2] },
    { text: "也可能另有原因。", sources: [2] },
  ]} />);
  const reading = screen.getByRole("region", { name: "AI 解读" });
  expect(reading.textContent).toContain(prose);
  expect(reading.querySelector("a, img, iframe")).toBeNull();
  expect(screen.getByText(/2 · 本集字幕/)).toBeTruthy();
  expect(startReplay).not.toHaveBeenCalled();
  const sources = screen.getAllByRole("button", { name: "回看原句 2，我没到场。" });
  expect(sources).toHaveLength(2);
  fireEvent.click(sources[1]);
  await waitFor(() => expect(sources[0].hasAttribute("disabled")).toBe(false));
  expect(startReplay).toHaveBeenCalledExactlyOnceWith("plan", 1);
});

it("labels sampled frames independently of subtitles and waits for a click", async () => {
  render(<ReplayAnswer replay={{ id: "visual", totalMs: 4000, omissions: [], segments: [
    { startMs: 1000, endMs: 5000, visual: true, quote: "本次发送的 4 张画面" },
  ] }} />);
  expect(screen.queryByText(/本集字幕/)).toBeNull();
  expect(startReplay).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText(/本集画面/));
  expect(startReplay).toHaveBeenCalledWith("visual", 0);
  await waitFor(() => expect(screen.getByText(/本集画面/).closest("button")).toBeEnabled());
});
