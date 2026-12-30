/** Thin Tauri command wrappers. UI must not call invoke with raw strings elsewhere. */

import { Channel, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";

import type { PlayerEvent, PlayerSnapshot } from "@dawnsight/contracts";

const VIDEO_FILTERS = [
  {
    name: "Video",
    extensions: ["mp4", "mkv", "webm", "avi", "mov", "m4v"],
  },
];

export async function pickVideoFile(
  defaultDirectory?: string | null,
): Promise<string | null> {
  const selected = await open({
    multiple: false,
    filters: VIDEO_FILTERS,
    defaultPath: defaultDirectory?.trim() || undefined,
  });
  if (!selected || Array.isArray(selected)) {
    return null;
  }
  return selected;
}

export function subscribePlayerEvents(
  onEvent: Channel<PlayerEvent>,
): Promise<void> {
  return invoke("player_subscribe", { onEvent });
}

export function getPlayerState(): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_get_state");
}

export function openPlayer(path: string): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_open", { path });
}

export type PlaybackFormatOption = {
  formatId: string;
  label: string;
  height?: number | null;
};

export type PlaybackFormatsResponse = {
  formats: PlaybackFormatOption[];
  currentFormatId: string | null;
};

export function listPlaybackFormats(): Promise<PlaybackFormatsResponse> {
  return invoke<PlaybackFormatsResponse>("player_list_playback_formats");
}

export function setPlaybackFormat(
  formatId: string,
): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_set_playback_format", { formatId });
}

export function playPlayer(): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_play");
}

export function pausePlayer(): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_pause");
}

export function stopPlayer(): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_stop");
}

export function setSeekPreview(revision: number, active: boolean): Promise<void> {
  return invoke("player_set_seek_preview", { revision, active });
}

export function previewFrame(revision: number, targetMs: number, maxMs: number, allowFuture: boolean) {
  return invoke<{ ptsMs: number; data: string } | null>("player_preview_frame", {
    revision, targetMs, maxMs, allowFuture,
  });
}

export function seekPlayer(positionMs: number): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_seek", { positionMs });
}

export function setPlayerVolume(volume: number): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_set_volume", { volume });
}

export function setPlayerRate(rate: number): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_set_rate", { rate });
}

export function setPlayerSubtitle(args: {
  source: "Embedded" | "Sidecar" | "None";
  streamIndex?: number | null;
  externalPath?: string | null;
  choiceId?: string | null;
  mediaPath?: string | null;
}): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_set_subtitle", {
    source: args.source,
    streamIndex: args.streamIndex ?? null,
    externalPath: args.externalPath ?? null,
    mediaPath: args.mediaPath ?? null,
    choiceId: args.choiceId ?? null,
  });
}

// Preferences can change rapidly. Serialize writes so a slow response cannot
// re-enable an overlay after the viewer hid it. Failure keeps the HTML fallback.
let assUpdate = Promise.resolve();
export function setNativeAss(enabled: boolean) {
  assUpdate = assUpdate.then(() => invoke<void>("player_set_native_ass", { enabled }))
    .catch(() => undefined);
}

export function setPlayerSubtitleDelay(revision: number, delayMs: number): Promise<number> {
  return invoke<number>("player_set_subtitle_delay", { revision, delayMs });
}

export function setPlayerAudio(streamIndex: number): Promise<PlayerSnapshot> {
  return invoke<PlayerSnapshot>("player_set_audio", { streamIndex });
}

export function setSurfaceBounds(bounds: {
  x: number;
  y: number;
  width: number;
  height: number;
}): Promise<void> {
  return invoke("player_set_surface_bounds", bounds);
}

export function setSurfaceMode(fullscreen: boolean): Promise<void> {
  return invoke("player_set_surface_mode", { fullscreen });
}

/** Sorted video paths in the same directory as `path`. */
export function listSiblingVideos(path: string): Promise<string[]> {
  return invoke<string[]>("media_list_siblings", { path });
}

export const startReplay = (id: string, index?: number) =>
  invoke<void>("player_start_replay", { id, index: index ?? null });

export const controlReplay = (
  id: number,
  action: "return" | "question" | "continue" | "takeOver",
) => invoke<void>("player_control_replay", { id, action });
