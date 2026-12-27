import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import {
  DEFAULT_DOCK_WIDTH,
  MAX_DOCK_WIDTH,
  MIN_DOCK_WIDTH,
  useChatUiStore,
} from "@dawnsight/chat-ui/chatUiStore";

import { RightPanelResizeHandle } from "./RightPanelResizeHandle";
import { useRightPanelSize } from "./useRightPanelSize";

function PanelHandle({ fullscreen = false }: { fullscreen?: boolean }) {
  const size = useRightPanelSize(fullscreen);
  return <RightPanelResizeHandle {...size} />;
}

beforeEach(() => {
  vi.stubGlobal("innerWidth", 1280);
  useChatUiStore.setState({ dockWidth: DEFAULT_DOCK_WIDTH, fullscreenDockWidth: null });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("RightPanelResizeHandle", () => {
  it("clamps a wide reading panel on small windows without overwriting its width", () => {
    useChatUiStore.setState({ dockWidth: 560 });
    render(<PanelHandle />);
    const handle = screen.getByRole("separator");
    vi.stubGlobal("innerWidth", 800);
    fireEvent(window, new Event("resize"));
    expect(Number(handle.getAttribute("aria-valuenow"))).toBeLessThanOrEqual(800 - 64 - 6 - 360);
    expect(useChatUiStore.getState().dockWidth).toBe(560);
    vi.stubGlobal("innerWidth", 1280);
    fireEvent(window, new Event("resize"));
    expect(handle).toHaveAttribute("aria-valuenow", "560");
  });

  it("exposes the current width as a vertical separator", () => {
    render(<PanelHandle />);

    const handle = screen.getByRole("separator", { name: "调整右侧面板宽度" });
    expect(handle).toHaveAttribute("aria-orientation", "vertical");
    expect(handle).toHaveAttribute("aria-valuemin", String(MIN_DOCK_WIDTH));
    expect(handle).toHaveAttribute("aria-valuemax", String(MAX_DOCK_WIDTH));
    expect(handle).toHaveAttribute("aria-valuenow", String(DEFAULT_DOCK_WIDTH));
  });

  it("widens the panel when dragged left and narrows when dragged right", async () => {
    render(<PanelHandle />);
    const handle = screen.getByRole("separator", { name: "调整右侧面板宽度" });

    fireEvent.pointerDown(handle, { button: 0, clientX: 500, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: 400 });
    fireEvent.pointerUp(handle, { clientX: 400 });

    await waitFor(() => {
      expect(useChatUiStore.getState().dockWidth).toBe(480);
    });

    fireEvent.pointerDown(handle, { button: 0, clientX: 400, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: 460 });
    fireEvent.pointerUp(handle, { clientX: 460 });

    await waitFor(() => {
      expect(useChatUiStore.getState().dockWidth).toBe(420);
    });
  });

  it("clamps drags to the min/max bounds", async () => {
    render(<PanelHandle />);
    const handle = screen.getByRole("separator", { name: "调整右侧面板宽度" });

    fireEvent.pointerDown(handle, { button: 0, clientX: 500, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: -1000 });
    fireEvent.pointerUp(handle, { clientX: -1000 });

    await waitFor(() => {
      expect(useChatUiStore.getState().dockWidth).toBe(MAX_DOCK_WIDTH);
    });

    fireEvent.pointerDown(handle, { button: 0, clientX: 500, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: 5000 });
    fireEvent.pointerUp(handle, { clientX: 5000 });

    await waitFor(() => {
      expect(useChatUiStore.getState().dockWidth).toBe(MIN_DOCK_WIDTH);
    });
  });

  it("uses fullscreen space beyond 600px and restores the preference after a smaller display", () => {
    vi.stubGlobal("innerWidth", 1600);
    render(<PanelHandle fullscreen />);
    const handle = screen.getByRole("separator");
    fireEvent.keyDown(handle, { key: "End" });
    const wide = Number(handle.getAttribute("aria-valuenow"));
    expect(wide).toBeGreaterThan(MAX_DOCK_WIDTH);
    expect(wide).toBeLessThanOrEqual(1600 - 500);
    expect(useChatUiStore.getState().dockWidth).toBe(DEFAULT_DOCK_WIDTH);
    vi.stubGlobal("innerWidth", 960);
    fireEvent(window, new Event("resize"));
    expect(Number(handle.getAttribute("aria-valuenow"))).toBeLessThanOrEqual(960 - 500);
    vi.stubGlobal("innerWidth", 1600);
    fireEvent(window, new Event("resize"));
    expect(handle).toHaveAttribute("aria-valuenow", String(wide));
    fireEvent.doubleClick(handle);
    expect(handle).toHaveAttribute("aria-valuenow", String(DEFAULT_DOCK_WIDTH));
  });

  it("resets to default on double click and supports arrow keys", () => {
    useChatUiStore.setState({ dockWidth: 500 });
    render(<PanelHandle />);
    const handle = screen.getByRole("separator", { name: "调整右侧面板宽度" });

    fireEvent.doubleClick(handle);
    expect(useChatUiStore.getState().dockWidth).toBe(DEFAULT_DOCK_WIDTH);

    fireEvent.keyDown(handle, { key: "ArrowLeft" });
    expect(useChatUiStore.getState().dockWidth).toBe(DEFAULT_DOCK_WIDTH + 12);
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(useChatUiStore.getState().dockWidth).toBe(DEFAULT_DOCK_WIDTH);
  });
});
