import { create } from "zustand";

import { errorMessage } from "@/lib/format";

import * as api from "./api";
import type {
  UpdateAvailableInfo,
  UpdaterEvent,
  UpdaterPhase,
} from "./types";

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(kb >= 100 ? 0 : 1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(mb >= 100 ? 0 : 1)} MB`;
  const gb = mb / 1024;
  return `${gb.toFixed(2)} GB`;
}

type UpdaterStore = {
  phase: UpdaterPhase;
  check: (options?: { silent?: boolean }) => Promise<void>;
  installUpdate: () => Promise<void>;
  restartNow: () => Promise<void>;
  dismissBanner: () => void;
  resetForTest: () => void;
};

function availableFromPhase(phase: UpdaterPhase): UpdateAvailableInfo | null {
  switch (phase.kind) {
    case "available":
      return phase.info;
    case "error":
      return phase.previousAvailable;
    default:
      return null;
  }
}

export const useUpdaterStore = create<UpdaterStore>((set, get) => {
  let checkInFlight = false;
  let installInFlight = false;

  const applyEvent = (version: string, event: UpdaterEvent) => {
    switch (event.type) {
      case "Planning":
        set({
          phase: {
            kind: "downloading",
            version,
            stage: "planning",
            mode: null,
            downloadedBytes: 0,
            totalDownloadBytes: null,
            reusedBytes: 0,
            totalArtifactBytes: null,
          },
        });
        break;
      case "Downloading":
        set({
          phase: {
            kind: "downloading",
            version,
            stage: "downloading",
            mode: event.payload.mode,
            downloadedBytes: event.payload.downloadedBytes,
            totalDownloadBytes: event.payload.totalDownloadBytes,
            reusedBytes: event.payload.reusedBytes,
            totalArtifactBytes: event.payload.totalArtifactBytes,
          },
        });
        break;
      case "Verifying": {
        const cur = get().phase;
        if (cur.kind === "downloading") {
          set({ phase: { ...cur, stage: "verifying" } });
        }
        break;
      }
      case "Installing": {
        const cur = get().phase;
        if (cur.kind === "downloading") {
          set({ phase: { ...cur, stage: "installing" } });
        }
        break;
      }
      case "ReadyToRestart": {
        const cur = get().phase;
        if (cur.kind === "downloading") {
          set({
            phase: {
              kind: "readyToRestart",
              version: event.payload.version,
              transferMode: cur.mode ?? "full",
              downloadedBytes: cur.downloadedBytes,
              reusedBytes: cur.reusedBytes,
              totalArtifactBytes: cur.totalArtifactBytes ?? cur.downloadedBytes,
            },
          });
        } else {
          set({
            phase: {
              kind: "readyToRestart",
              version: event.payload.version,
              transferMode: "full",
              downloadedBytes: 0,
              reusedBytes: 0,
              totalArtifactBytes: 0,
            },
          });
        }
        break;
      }
    }
  };

  return {
    phase: { kind: "idle" },

    check: async (options) => {
      const silent = options?.silent ?? false;
      const cur = get().phase;
      if (
        checkInFlight ||
        installInFlight ||
        cur.kind === "downloading" ||
        cur.kind === "readyToRestart"
      ) {
        return;
      }

      checkInFlight = true;
      const previous = availableFromPhase(cur);
      if (!silent) {
        set({ phase: { kind: "checking" } });
      }

      try {
        const result = await api.checkForUpdate();
        if (result.available) {
          set({
            phase: {
              kind: "available",
              info: result.available,
              dismissed: false,
            },
          });
        } else if (!silent) {
          set({
            phase: {
              kind: "upToDate",
              currentVersion: result.currentVersion,
              checkedAtMs: Date.now(),
            },
          });
        }
      } catch (error) {
        if (!silent) {
          set({
            phase: {
              kind: "error",
              message: errorMessage(error),
              previousAvailable: previous,
            },
          });
        }
      } finally {
        checkInFlight = false;
      }
    },

    installUpdate: async () => {
      const cur = get().phase;
      const available = availableFromPhase(cur);
      if (!available || installInFlight || checkInFlight) {
        return;
      }

      installInFlight = true;
      set({
        phase: {
          kind: "downloading",
          version: available.version,
          stage: "planning",
          mode: null,
          downloadedBytes: 0,
          totalDownloadBytes: null,
          reusedBytes: 0,
          totalArtifactBytes: null,
        },
      });

      try {
        const outcome = await api.downloadAndInstallUpdate(
          available.version,
          (event) => applyEvent(available.version, event),
        );
        if (outcome.needsRestart) {
          set({
            phase: {
              kind: "readyToRestart",
              version: outcome.version,
              transferMode: outcome.transferMode,
              downloadedBytes: outcome.downloadedBytes,
              reusedBytes: outcome.reusedBytes,
              totalArtifactBytes: outcome.totalArtifactBytes,
            },
          });
        }
      } catch (error) {
        set({
          phase: {
            kind: "error",
            message: errorMessage(error),
            previousAvailable: available,
          },
        });
      } finally {
        installInFlight = false;
      }
    },

    restartNow: async () => {
      try {
        await api.restartToApplyUpdate();
      } catch (error) {
        set({
          phase: {
            kind: "error",
            message: errorMessage(error),
            previousAvailable: null,
          },
        });
      }
    },

    dismissBanner: () => {
      const cur = get().phase;
      if (cur.kind === "available" && !cur.dismissed) {
        set({ phase: { ...cur, dismissed: true } });
      }
    },

    resetForTest: () => {
      checkInFlight = false;
      installInFlight = false;
      set({ phase: { kind: "idle" } });
    },
  };
});
