/** Player domain types mirrored from Rust (camelCase JSON). */

import type { PlayerErrorDto } from "./errors";

export type MediaSourceKind = "local" | "remote";

export type ReplayStatus = {
  id: number;
  index: number;
  count: number;
  returnMs: number;
  restoreFailed: boolean;
  returning: boolean;
  archiveAnchor: boolean;
  episodeLabel?: string | null;
  episodePositionMs?: number | null;
  episodeDurationMs?: number | null;
};

export type PlayerSnapshot = {
  mediaVersion?: string | null;
  replay?: ReplayStatus | null;
  revision: number;
  status: string;
  currentTimeMs: number;
  durationMs: number;
  volume: number;
  rate: number;
  currentFile: string | null;
  /** Stable id for notes / history (`path` or `youtube:…` / `bilibili:…`). */
  mediaId?: string | null;
  sourceKind?: MediaSourceKind | null;
  /** Active online format id when remote; local stays null. */
  playbackFormatId?: string | null;
  /** yt-dlp duration for UI only — not demux-ready. */
  durationHintMs?: number | null;
  /** True when native GPU video renders beneath transparent WebView (React owns overlays). */
  underlay?: boolean | null;
  subtitleDelayMs: number;
  error: PlayerErrorDto | null;
};

// Script units, back-to-front lines and unsigned 0xRRGGBBAA colors. No HTML or CSS.
export type AssRun = {
  text: string;
  font?: string | null;
  size?: number | null;
  color: number;
  outlineColor: number;
  shadowColor: number;
  outline: number;
  shadow: number;
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strikeout: boolean;
};

export type AssPoint = {
  x: number;
  y: number;
};

export type AssLine = {
  runs: AssRun[];
  layer: number;
  alignment: number;
  left: number;
  right: number;
  vertical: number;
  position?: AssPoint | null;
  opacity: number;
};

export type AssFrame = {
  width: number;
  height: number;
  videoAspect: number;
  lines: AssLine[];
};

export type PlayerEvent =
  | { type: "ReplayChanged"; payload: { snapshot: PlayerSnapshot; message?: string | null } }
  | { type: "StateChanged"; payload: { status: string } }
  | { type: "PositionChanged"; payload: { positionMs: number } }
  | { type: "DurationChanged"; payload: { durationMs: number } }
  | { type: "FileLoaded"; payload: { path: string; durationMs: number } }
  | { type: "Ended" }
  | { type: "Error"; payload: { error: PlayerErrorDto } }
  | { type: "SubtitlesChanged"; payload: { lines: string[]; ass?: AssFrame; native?: boolean } }
  | { type: "SurfaceClick" }
  | { type: "SurfaceDoubleClick" };

export const IDLE_SNAPSHOT: PlayerSnapshot = {
  revision: 0,
  status: "Idle",
  currentTimeMs: 0,
  durationMs: 0,
  volume: 100,
  rate: 1,
  currentFile: null,
  mediaId: null,
  sourceKind: null,
  playbackFormatId: null,
  durationHintMs: null,
  underlay: false,
  subtitleDelayMs: 0,
  error: null,
};
