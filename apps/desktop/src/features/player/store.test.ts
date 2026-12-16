import { beforeEach, describe, expect, it, vi } from "vitest";

import { IDLE_SNAPSHOT } from "@dawnsight/contracts";
import { useSessionStore } from "@dawnsight/player-ui";

const playerApi = vi.hoisted(() => ({
  openPlayer: vi.fn(),
  pausePlayer: vi.fn(),
  seekPlayer: vi.fn(),
  setSeekPreview: vi.fn().mockResolvedValue(undefined),
  getPlayerState: vi.fn(),
  listSiblingVideos: vi.fn(),
}));

const { listSiblingVideos } = playerApi;
vi.mock("./api", () => playerApi);
vi.mock("./surfaceBridge", () => ({ ensureSurfaceBounds: vi.fn() }));

import { persistedPosition, usePlayerStore } from "./store";

beforeEach(() => {
  listSiblingVideos.mockReset();
  usePlayerStore.setState({ playlist: [], playlistIndex: -1 });
});

describe("syncPlaylistForPath", () => {
  it("falls back to the single path when the sibling listing is not an array", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    listSiblingVideos.mockResolvedValue(null);

    await usePlayerStore.getState().syncPlaylistForPath("D:\\movie\\a.mkv");

    expect(usePlayerStore.getState().playlist).toEqual(["D:\\movie\\a.mkv"]);
    expect(usePlayerStore.getState().playlistIndex).toBe(0);
    expect(errorSpy).not.toHaveBeenCalled();
    errorSpy.mockRestore();
  });

  it("selects the opened file inside the sibling listing", async () => {
    listSiblingVideos.mockResolvedValue(["D:/movie/a.mkv", "D:/movie/b.mkv"]);

    await usePlayerStore.getState().syncPlaylistForPath("D:\\movie\\B.mkv");

    expect(usePlayerStore.getState().playlist).toEqual([
      "D:/movie/a.mkv",
      "D:/movie/b.mkv",
    ]);
    expect(usePlayerStore.getState().playlistIndex).toBe(1);
  });
});

describe("paused cold restore", () => {
  const path = "/test/film.mp4";
  const paused = { ...IDLE_SNAPSHOT, currentFile: path, status: "Paused" };
  const duration = { type: "DurationChanged", payload: { durationMs: 40_000 } } as const;
  const store = usePlayerStore.getState;

  beforeEach(async () => {
    usePlayerStore.setState(usePlayerStore.getInitialState());
    useSessionStore.getState().saveSession({ path, positionMs: 16_000 });
    playerApi.openPlayer.mockImplementation(async () => {
      store().applyEvent({ type: "FileLoaded", payload: { path, durationMs: 0 } });
      return { ...paused, status: "Playing" };
    });
    playerApi.pausePlayer.mockResolvedValue(paused);
    playerApi.seekPlayer.mockReset().mockImplementation(async (currentTimeMs) => ({
      ...paused, currentTimeMs, durationMs: 40_000,
    }));
    expect(await store().openPath(path, { restorePaused: true })).toBe(true);
  });

  it("retains the original position until duration arrives, then seeks once", async () => {
    expect(persistedPosition(store())).toBe(16_000);
    expect(useSessionStore.getState().lastPositionMs).toBe(16_000);
    expect(playerApi.seekPlayer).not.toHaveBeenCalled();
    store().applyEvent(duration);
    store().applyEvent(duration);
    await vi.waitFor(() => expect(store().coldRestore).toBeNull());
    expect(playerApi.seekPlayer).toHaveBeenCalledExactlyOnceWith(16_000);
    expect(store()).toMatchObject({ currentTimeMs: 16_000, status: "Paused" });
  });

  it("honors a manual seek before the duration arrives", async () => {
    await store().seek(22_000);
    store().applyEvent(duration);
    expect(playerApi.seekPlayer).toHaveBeenCalledExactlyOnceWith(22_000);
    expect(persistedPosition(store())).toBe(22_000);
  });

  it("discards a cancelled preview before persistence can see it", async () => {
    await store().seek(18_000);
    playerApi.getPlayerState.mockResolvedValue({ ...paused, currentTimeMs: 18_000 });
    store().setSeeking(true);
    store().setPreviewTime(31_000);
    store().setSeeking(false);
    expect(persistedPosition(store())).toBe(18_000);
    expect(playerApi.setSeekPreview).toHaveBeenLastCalledWith(store().revision, false);
    await Promise.resolve();
    expect(store().currentTimeMs).toBe(18_000);
  });

  it("does not overwrite a drag with an in-flight restore response", async () => {
    store().applyEvent(duration);
    store().setSeeking(true);
    store().setPreviewTime(30_000);
    await Promise.resolve();
    expect(store().currentTimeMs).toBe(30_000);
    expect(persistedPosition(store())).toBe(16_000);
    expect(playerApi.setSeekPreview).toHaveBeenCalledWith(store().revision, true);
    await store().seek(30_000);
    expect(persistedPosition(store())).toBe(30_000);
  });
});
