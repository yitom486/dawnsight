import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { IDLE_SNAPSHOT } from "@dawnsight/contracts";
import { useProgressStore, useSessionStore } from "@dawnsight/player-ui";
import { usePlayerStore } from "./store";
import { ReplayControls } from "./components/ReplayControls";
import { useProgressPersistence } from "./hooks/useProgressPersistence";
import { flushPlaybackPersistence, useSessionPersistence } from "./hooks/useSessionPersistence";

const { controlReplay } = vi.hoisted(() => ({ controlReplay: vi.fn().mockResolvedValue(undefined) }));
vi.mock("./api", () => ({ controlReplay }));
vi.mock("./surfaceBridge", () => ({ ensureSurfaceBounds: vi.fn() }));

const replay = { id: 7, index: 1, count: 2, returnMs: 97000, archiveAnchor: false, restoreFailed: false, returning: false };
const snapshot = { ...IDLE_SNAPSHOT, replay, revision: 10, currentTimeMs: 2000, currentFile: "/a.mp4", status: "Playing", durationMs: 120000 };

afterEach(() => {
  cleanup();
  usePlayerStore.setState({ ...IDLE_SNAPSHOT, replay: null, isSeeking: false });
  vi.restoreAllMocks();
  controlReplay.mockClear();
});

it("protects both stores on pause and close, rejecting late media and queue updates", () => {
  const progress = vi.spyOn(useProgressStore.getState(), "saveProgress").mockImplementation(() => {});
  const session = vi.spyOn(useSessionStore.getState(), "saveSession").mockImplementation(() => {});
  usePlayerStore.setState(snapshot);
  renderHook(() => { useSessionPersistence(); useProgressPersistence(); });
  const { applyEvent, applySnapshot } = usePlayerStore.getState();
  act(() => {
    applyEvent({ type: "ReplayChanged", payload: { snapshot: { ...snapshot, revision: 11, status: "Paused", currentTimeMs: 2300 } } });
    applyEvent({ type: "ReplayChanged", payload: { snapshot: { ...snapshot, revision: 20, currentFile: "/old.mp4" } } });
    applyEvent({ type: "PositionChanged", payload: { positionMs: 4500 } });
    applyEvent({ type: "Ended" });
    applySnapshot(snapshot);
  });
  expect(usePlayerStore.getState()).toMatchObject({ status: "Paused", revision: 11, currentTimeMs: 2300 });
  flushPlaybackPersistence();
  expect(progress.mock.calls.length).toBeGreaterThan(1);
  expect(session.mock.calls.length).toBeGreaterThan(1);
  for (const [path, pos] of progress.mock.calls) expect([path, pos]).toEqual(["/a.mp4", 97000]);
  for (const [saved] of session.mock.calls) expect(saved.positionMs).toBe(97000);
  act(() => {
    applySnapshot({ ...snapshot, currentTimeMs: 97000, replay: null, revision: 12 });
    applyEvent({ type: "ReplayChanged", payload: { snapshot } });
  });
  expect(usePlayerStore.getState().replay).toBeNull();
});

it("routes retry and takeover by queue ID and hands off on first drag", () => {
  controlReplay.mockResolvedValue(undefined);
  usePlayerStore.setState({ ...snapshot, replay: { ...replay, restoreFailed: true } });
  render(<ReplayControls />);
  fireEvent.click(screen.getByText(/重试返回/));
  fireEvent.click(screen.getByText("回到提问点"));
  fireEvent.click(screen.getByText("从这里继续"));
  usePlayerStore.getState().setSeeking(true);
  usePlayerStore.getState().setSeeking(true);
  expect(controlReplay.mock.calls).toEqual([[7, "return"], [7, "question"], [7, "continue"], [7, "takeOver"]]);
});
