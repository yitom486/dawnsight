import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("./api", () => ({
  checkForUpdate: vi.fn(),
  downloadAndInstallUpdate: vi.fn(),
  restartToApplyUpdate: vi.fn(),
}));

import * as api from "./api";
import { formatBytes, useUpdaterStore } from "./store";
import type { UpdaterEvent } from "./types";

beforeEach(() => {
  useUpdaterStore.getState().resetForTest();
});

afterEach(() => {
  vi.clearAllMocks();
});

describe("formatBytes", () => {
  it("formats bytes across B/KB/MB/GB", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(1536)).toBe("1.5 KB");
    expect(formatBytes(12 * 1024 * 1024)).toBe("12.0 MB");
    expect(formatBytes(1.5 * 1024 * 1024 * 1024)).toBe("1.50 GB");
  });
});

describe("useUpdaterStore", () => {
  it("keeps idle on silent startup check error or up-to-date, and surfaces available update", async () => {
    vi.mocked(api.checkForUpdate).mockRejectedValueOnce(new Error("offline"));
    await useUpdaterStore.getState().check({ silent: true });
    expect(useUpdaterStore.getState().phase).toEqual({ kind: "idle" });

    vi.mocked(api.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: null,
    });
    await useUpdaterStore.getState().check({ silent: true });
    expect(useUpdaterStore.getState().phase).toEqual({ kind: "idle" });

    vi.mocked(api.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: {
        version: "0.4.6",
        notes: "修复若干问题",
        pubDate: "2026-12-08T12:00:00Z",
      },
    });
    await useUpdaterStore.getState().check({ silent: true });
    expect(useUpdaterStore.getState().phase).toEqual({
      kind: "available",
      info: {
        version: "0.4.6",
        notes: "修复若干问题",
        pubDate: "2026-12-08T12:00:00Z",
      },
      dismissed: false,
    });
  });

  it("handles manual check upToDate and error without leaking details", async () => {
    vi.mocked(api.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: null,
    });
    await useUpdaterStore.getState().check({ silent: false });
    const upToDate = useUpdaterStore.getState().phase;
    expect(upToDate.kind).toBe("upToDate");

    vi.mocked(api.checkForUpdate).mockRejectedValueOnce({
      code: "CheckFailed",
      message: "无法检查应用更新，请检查网络后重试",
      details: "reqwest: tcp timeout 127.0.0.1",
    });
    await useUpdaterStore.getState().check({ silent: false });
    const errPhase = useUpdaterStore.getState().phase;
    expect(errPhase).toEqual({
      kind: "error",
      message: "无法检查应用更新，请检查网络后重试",
      previousAvailable: null,
    });
    expect(JSON.stringify(errPhase)).not.toContain("reqwest");
    expect(JSON.stringify(errPhase)).not.toContain("127.0.0.1");
  });

  it("tracks incremental delta download events and readyToRestart state", async () => {
    vi.mocked(api.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: { version: "0.4.6", notes: null, pubDate: null },
    });
    await useUpdaterStore.getState().check({ silent: false });

    const observed: string[] = [];
    vi.mocked(api.downloadAndInstallUpdate).mockImplementationOnce(
      async (_expected, onEvent: (ev: UpdaterEvent) => void) => {
        onEvent({ type: "Planning" });
        observed.push(useUpdaterStore.getState().phase.kind);
        onEvent({
          type: "Downloading",
          payload: {
            mode: "delta",
            downloadedBytes: 5_000_000,
            totalDownloadBytes: 12_000_000,
            reusedBytes: 118_000_000,
            totalArtifactBytes: 130_000_000,
          },
        });
        const dlPhase = useUpdaterStore.getState().phase;
        expect(dlPhase.kind).toBe("downloading");
        if (dlPhase.kind === "downloading") {
          expect(dlPhase.mode).toBe("delta");
          expect(dlPhase.reusedBytes).toBe(118_000_000);
        }
        onEvent({ type: "Verifying" });
        onEvent({ type: "Installing" });
        onEvent({ type: "ReadyToRestart", payload: { version: "0.4.6" } });
        return {
          version: "0.4.6",
          transferMode: "delta",
          downloadedBytes: 12_000_000,
          reusedBytes: 118_000_000,
          totalArtifactBytes: 130_000_000,
          needsRestart: true,
        };
      },
    );

    await useUpdaterStore.getState().installUpdate();
    expect(observed).toEqual(["downloading"]);
    expect(useUpdaterStore.getState().phase).toEqual({
      kind: "readyToRestart",
      version: "0.4.6",
      transferMode: "delta",
      downloadedBytes: 12_000_000,
      reusedBytes: 118_000_000,
      totalArtifactBytes: 130_000_000,
    });
  });

  it("supports full fallback stream, banner dismiss, and restartNow", async () => {
    vi.mocked(api.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: { version: "0.4.6", notes: null, pubDate: null },
    });
    await useUpdaterStore.getState().check({ silent: false });
    useUpdaterStore.getState().dismissBanner();
    const afterDismiss = useUpdaterStore.getState().phase;
    expect(afterDismiss.kind).toBe("available");
    if (afterDismiss.kind === "available") {
      expect(afterDismiss.dismissed).toBe(true);
    }

    vi.mocked(api.downloadAndInstallUpdate).mockImplementationOnce(
      async (_expected, onEvent: (ev: UpdaterEvent) => void) => {
        onEvent({
          type: "Downloading",
          payload: {
            mode: "full",
            downloadedBytes: 100_000_000,
            totalDownloadBytes: 100_000_000,
            reusedBytes: 0,
            totalArtifactBytes: 100_000_000,
          },
        });
        return {
          version: "0.4.6",
          transferMode: "full",
          downloadedBytes: 100_000_000,
          reusedBytes: 0,
          totalArtifactBytes: 100_000_000,
          needsRestart: true,
        };
      },
    );

    await useUpdaterStore.getState().installUpdate();
    expect(useUpdaterStore.getState().phase).toMatchObject({
      kind: "readyToRestart",
      transferMode: "full",
      version: "0.4.6",
    });

    vi.mocked(api.restartToApplyUpdate).mockResolvedValueOnce(undefined);
    await useUpdaterStore.getState().restartNow();
    expect(api.restartToApplyUpdate).toHaveBeenCalledTimes(1);
  });
});
