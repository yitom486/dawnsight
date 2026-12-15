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
