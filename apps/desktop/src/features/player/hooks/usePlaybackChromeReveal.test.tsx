import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlaybackChromeReveal } from "./usePlaybackChromeReveal";

beforeEach(() => {
  Object.defineProperty(window, "innerHeight", {
    configurable: true,
    value: 800,
  });
});

afterEach(() => {
  vi.useRealTimers();
});

describe("usePlaybackChromeReveal", () => {
  it("stays visible when cinema mode is off", () => {
    const { result } = renderHook(() => usePlaybackChromeReveal(false));
    expect(result.current.visible).toBe(true);
  });

  it("reveals when the cursor nears the bottom in fullscreen mode", () => {
    vi.useFakeTimers();
    const { result } = renderHook(() => usePlaybackChromeReveal(true));
    expect(result.current.visible).toBe(false);

    act(() => {
      window.dispatchEvent(
        new MouseEvent("mousemove", { clientY: 799, clientX: 100 }),
      );
    });
    expect(result.current.visible).toBe(true);

    // Three seconds of idle time hides the bar.
    act(() => {
      vi.advanceTimersByTime(3000);
    });
    expect(result.current.visible).toBe(false);
  });

  it("leaves fullscreen chat typing alone and restarts the timer after closing a menu", () => {
    vi.useFakeTimers();
    const { result, rerender } = renderHook(
      (held) => usePlaybackChromeReveal(true, { held }),
      { initialProps: false },
    );
    const input = document.createElement("textarea");
    document.body.append(input);
    act(() => { input.dispatchEvent(new KeyboardEvent("keydown", { key: "a", bubbles: true })); });
    input.remove();
    expect(result.current.visible).toBe(false);
    rerender(true);
    act(() => { vi.advanceTimersByTime(5000); });
    expect(result.current.visible).toBe(true);
    rerender(false);
    expect(result.current.visible).toBe(true);
    act(() => { vi.advanceTimersByTime(3000); });
    expect(result.current.visible).toBe(false);
  });
});
