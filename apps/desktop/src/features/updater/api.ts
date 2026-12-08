import { Channel, invoke } from "@tauri-apps/api/core";

import type {
  UpdateCheckResult,
  UpdateInstallOutcome,
  UpdaterEvent,
} from "./types";

export function checkForUpdate(): Promise<UpdateCheckResult> {
  return invoke<UpdateCheckResult>("updater_check");
}

export function downloadAndInstallUpdate(
  expectedVersion: string | null,
  onEvent: (event: UpdaterEvent) => void,
): Promise<UpdateInstallOutcome> {
  const channel = new Channel<UpdaterEvent>();
  channel.onmessage = onEvent;
  return invoke<UpdateInstallOutcome>("updater_download_and_install", {
    expectedVersion,
    onEvent: channel,
  });
}

export function restartToApplyUpdate(): Promise<void> {
  return invoke<void>("updater_restart");
}
