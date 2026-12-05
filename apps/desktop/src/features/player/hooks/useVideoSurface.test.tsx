import { act, cleanup, render, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import * as api from "../api";
import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";
import { useVideoSurface } from "./useVideoSurface";

const { onResized } = vi.hoisted(() => ({ onResized: vi.fn() }));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({ onResized }),
}));
vi.mock("../api", async (importOriginal) => ({
  ...await importOriginal<typeof api>(),
  setSurfaceBounds: vi.fn(),
}));

function Surface() {
  const { surfaceRef } = useVideoSurface();
  return <div ref={surfaceRef} />;
}

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => { resolve = settle; });
  return { promise, resolve };
}

afterEach(() => {
  cleanup();
  usePlayerStore.setState(usePlayerStore.getInitialState());
  useUiStore.setState(useUiStore.getInitialState());
  vi.resetAllMocks();
  vi.restoreAllMocks();
});

describe("native video surface lifecycle", () => {
  it("queues the hide behind an in-flight show when entering Settings", async () => {
    onResized.mockResolvedValue(vi.fn());
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(
      new DOMRect(7, 13, 620, 410),
    );
    usePlayerStore.setState({
      runtimeSynced: true,
      currentFile: "movie.mp4",
      status: "Playing",
    });
    const show = deferred<void>();
    const write = vi.mocked(api.setSurfaceBounds);
    write.mockResolvedValue(undefined).mockImplementationOnce(() => show.promise);
    render(<Surface />);
    expect(write).toHaveBeenCalledExactlyOnceWith({ x: 7, y: 13, width: 620, height: 410 });

    act(() => useUiStore.getState().setSidebarTab("settings"));
    expect(write).toHaveBeenCalledTimes(1);

    await act(async () => show.resolve(undefined));
    await waitFor(() => {
      expect(write).toHaveBeenLastCalledWith({ x: 0, y: 0, width: 0, height: 0 });
    });
  });

  it("detaches a resize subscription that resolves after unmount", async () => {
    const registration = deferred<() => void>();
    const detach = vi.fn();
    onResized.mockReturnValue(registration.promise);
    const { unmount } = render(<Surface />);
    expect(onResized).toHaveBeenCalledTimes(1);

    unmount();
    await act(async () => registration.resolve(detach));
    expect(detach).toHaveBeenCalledTimes(1);
  });
});
