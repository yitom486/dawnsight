import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useFramePreview } from "@/features/player/hooks/useFramePreview";
import { usePlayerStore } from "@/features/player/store";
import { ChapterList } from "./ChapterList";

vi.mock("@/features/player/hooks/useFramePreview", () => ({
  useFramePreview: vi.fn((ms: number | null) => ms == null ? null : `frame-${ms}`),
}));

const chapters = [
  { id: 1, startMs: 0, endMs: 2_000, title: "序幕" },
  { id: 2, startMs: 3_050, endMs: 9_000, title: "入山" },
  { id: 3, startMs: 8_000, title: "登顶" },
];
const seek = vi.fn();
const preview = vi.mocked(useFramePreview);
const requests = () => preview.mock.calls.filter(([ms]) => ms !== null);
const list = (positionMs: number, local = true) =>
  <ChapterList chapters={chapters} local={local} positionMs={positionMs} seek={seek} />;

beforeEach(() => {
  usePlayerStore.setState({ durationMs: 12_000, isSeeking: false, busy: false });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("chapter navigation", () => {
  it("only previews a hovered local chapter within its own interval and the original playback head", () => {
    const { rerender } = render(list(4_000));
    const first = screen.getByRole("button", { name: /序幕/ });
    const second = screen.getByRole("button", { name: /入山/ });
    const last = screen.getByRole("button", { name: /登顶/ });
    expect(requests()).toEqual([]);
    fireEvent.pointerOver(last);
    expect(requests()).toEqual([]);
    fireEvent.pointerOver(first);
    expect(requests()).toEqual([[0, 1_999]]);
    expect(first.querySelector("img")).toHaveAttribute("src", "frame-0");
    fireEvent.pointerOver(second);
    expect(first.querySelector("img")).toBeNull();
    expect(second.querySelector("img")).toHaveAttribute("src", "frame-3050");
    expect(preview).toHaveBeenLastCalledWith(3_050, 4_000);
    rerender(list(10_000));
    expect(preview).toHaveBeenLastCalledWith(3_050, 7_999);
    rerender(list(1_000));
    expect(second.querySelector("img")).toBeNull();
    rerender(list(4_000));
    fireEvent.pointerOut(second);
    expect(second.querySelector("img")).toBeNull();
    expect(seek).not.toHaveBeenCalled();
  });

  it("keeps chapter labels usable when a preview fails and never uses a drag position", () => {
    const { rerender } = render(list(4_000));
    const second = screen.getByRole("button", { name: /入山/ });
    act(() => usePlayerStore.setState({ isSeeking: true, currentTimeMs: 10_000 }));
    expect(second).toBeDisabled();
    fireEvent.pointerOver(second);
    expect(requests()).toEqual([]);
    expect(screen.getByRole("button", { name: "下一章" })).toBeDisabled();
    act(() => usePlayerStore.setState({ isSeeking: false, durationMs: 0 }));
    act(() => second.focus());
    expect(requests()).toEqual([]);
    act(() => usePlayerStore.setState({ durationMs: 12_000 }));
    const image = second.querySelector("img");
    expect(image).toHaveAttribute("src", "frame-3050");
    if (image) fireEvent.error(image);
    expect(second.querySelector("img")).toBeNull();
    expect(second).toHaveTextContent("02");
    act(() => second.blur());
    rerender(list(4_000, false));
    preview.mockClear();
    fireEvent.pointerOver(second);
    act(() => second.focus());
    expect(requests()).toEqual([]);
    fireEvent.click(second);
    expect(seek).toHaveBeenCalledExactlyOnceWith(3_050);
  });

  it("locates the active row without seeking and respects gaps and both navigation limits", () => {
    const { rerender } = render(list(4_000));
    const previous = screen.getByRole("button", { name: "上一章" });
    const locate = screen.getByRole("button", { name: "定位当前章节" });
    const next = screen.getByRole("button", { name: "下一章" });
    const second = screen.getByRole("button", { name: /入山/ });
    fireEvent.click(locate);
    expect(second).toHaveFocus();
    expect(second.querySelector("img")).toHaveAttribute("src", "frame-3050");
    expect(seek).not.toHaveBeenCalled();
    fireEvent.click(next);
    expect(seek).toHaveBeenCalledExactlyOnceWith(8_000);
    rerender(list(2_500));
    expect(locate).toBeDisabled();
    fireEvent.click(previous);
    fireEvent.click(next);
    expect(seek.mock.calls).toEqual([[8_000], [0], [3_050]]);
    rerender(list(0));
    expect(previous).toBeDisabled();
    rerender(list(10_000));
    expect(next).toBeDisabled();
  });
});
