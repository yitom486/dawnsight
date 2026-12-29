import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { usePlayerStore } from "@/features/player";

import { useTypingPlaybackAnchor } from "./typingPlaybackAnchor";

describe("seedAnchorPositionMs", () => {
  it("seeds the anchor and survives the next draft change (P6-M3 shortcut)", () => {
    usePlayerStore.setState({ currentTimeMs: 600_000 });
    const { result } = renderHook(() => useTypingPlaybackAnchor());
    act(() => {
      result.current.seedAnchorPositionMs(192_000);
    });
    act(() => {
      result.current.handleDraftChange("解释这一段");
    });
    const anchor = result.current.peekFocus()?.positionMs;
    expect(anchor).toBe(192_000);
  });
});

it("pins an explicit selection across idle edits and clears it with the draft", () => {
  const { result } = renderHook(() => useTypingPlaybackAnchor());
  act(() => {
    result.current.seedAnchorPositionMs(192000, 196000);
    result.current.handleDraftChange("为什么？", Date.now() + 60000);
  });
  expect(result.current.focus).toMatchObject({ positionMs: 192000, selectedEndMs: 196000 });
  act(() => result.current.handleDraftChange(""));
  expect(result.current.focus).toBeUndefined();
});

it("ignores seek previews and refuses to re-anchor across a file replacement", () => {
  usePlayerStore.setState({ currentFile: "a", mediaVersion: "1", isSeeking: true, seekOriginMs: 7000, currentTimeMs: 90000 });
  const { result } = renderHook(() => useTypingPlaybackAnchor());
  act(() => result.current.handleDraftChange("a", 100));
  usePlayerStore.setState({ isSeeking: false, mediaVersion: "2", currentTimeMs: 3000 });
  act(() => result.current.handleDraftChange("ab", 30000));
  expect(result.current.focus).toMatchObject({ mediaVersion: "1", positionMs: 7000 });
});
