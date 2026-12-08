export type UpdateTransferMode = "delta" | "full";

export type UpdateAvailableInfo = {
  version: string;
  notes: string | null;
  pubDate: string | null;
};

export type UpdateCheckResult = {
  currentVersion: string;
  available: UpdateAvailableInfo | null;
};

export type UpdateInstallOutcome = {
  version: string;
  transferMode: UpdateTransferMode;
  downloadedBytes: number;
  reusedBytes: number;
  totalArtifactBytes: number;
  needsRestart: boolean;
};

export type UpdaterEvent =
  | { type: "Planning" }
  | {
      type: "Downloading";
      payload: {
        mode: UpdateTransferMode;
        downloadedBytes: number;
        totalDownloadBytes: number | null;
        reusedBytes: number;
        totalArtifactBytes: number | null;
      };
    }
  | { type: "Verifying" }
  | { type: "Installing" }
  | { type: "ReadyToRestart"; payload: { version: string } };

export type UpdaterDownloadStage =
  | "planning"
  | "downloading"
  | "verifying"
  | "installing";

export type UpdaterPhase =
  | { kind: "idle" }
  | { kind: "checking" }
  | { kind: "upToDate"; currentVersion: string; checkedAtMs: number }
  | { kind: "available"; info: UpdateAvailableInfo; dismissed: boolean }
  | {
      kind: "downloading";
      version: string;
      stage: UpdaterDownloadStage;
      mode: UpdateTransferMode | null;
      downloadedBytes: number;
      totalDownloadBytes: number | null;
      reusedBytes: number;
      totalArtifactBytes: number | null;
    }
  | {
      kind: "readyToRestart";
      version: string;
      transferMode: UpdateTransferMode;
      downloadedBytes: number;
      reusedBytes: number;
      totalArtifactBytes: number;
    }
  | { kind: "error"; message: string; previousAvailable: UpdateAvailableInfo | null };
