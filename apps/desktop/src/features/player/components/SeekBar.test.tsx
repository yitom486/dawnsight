import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "../store";
import { SeekBar } from "./SeekBar";

vi.mock("@/features/media", () => ({
  useMediaInfoQuery: () => ({ data: null }),
}));

afterEach(() => {
  cleanup();
  usePlayerStore.setState({
    currentFile: null,
    replay: null,
    currentTimeMs: 0,
    durationMs: 0,
    durationHintMs: null,
    status: "Idle",
  });
});

describe("SeekBar", () => {
  it("previews the time inline without crossing native child window bounds", () => {
    usePlayerStore.setState({
      currentTimeMs: 10_000,
      durationMs: 60_000,
      status: "Ready",
    });

    render(<SeekBar />);
    const slider = screen.getByRole("slider");
    const track = slider.closest('[data-slot="seek-track"]');
    expect(track).not.toBeNull();
    vi.spyOn(track as HTMLElement, "getBoundingClientRect").mockReturnValue({
      left: 0,
      width: 600,
      top: 0,
      right: 600,
      bottom: 8,
      height: 8,
      x: 0,
      y: 0,
      toJSON: () => ({}),
    });

    fireEvent.pointerMove(track as HTMLElement, {
      clientX: 300,
      pointerType: "mouse",
    });

    const preview = screen.getByRole("tooltip");
    expect(preview).toHaveTextContent("0:30");
    expect(track?.previousElementSibling).toContainElement(preview);
    expect(slider).toHaveAttribute("aria-valuetext", "0:10 / 1:00");
    fireEvent.pointerLeave(track as HTMLElement);
    expect(track?.previousElementSibling).toHaveTextContent("0:10");
  });
});

it("shows the temporary episode clock without changing the origin context", () => {
  usePlayerStore.setState({
    status: "Playing", currentTimeMs: 62000, durationMs: 180000,
    replay: { id: 1, index: 0, count: 1, returnMs: 62000, returning: false, archiveAnchor: false, restoreFailed: false,
      episodeLabel: "第1季 第2集", episodePositionMs: 14000, episodeDurationMs: 90000 },
  });
  render(<SeekBar />);
  expect(screen.getByText("0:14")).toBeInTheDocument();
  expect(screen.getByText("1:30")).toBeInTheDocument();
  expect(usePlayerStore.getState().currentTimeMs).toBe(62000);
});
