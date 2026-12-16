import { invoke } from "@tauri-apps/api/core";

export type SavedTrack = {
  token: string;
  label: string;
  season: number;
  episode: number;
  analyzed: boolean;
  lines: number;
  matches: number | null;
};

export type SubtitleMatch = {
  source: string;
  ordinal: number;
  span: number;
  startMs: number;
  endMs: number;
  quote: string;
  before: string[];
  after: string[];
  playable: boolean;
  aliases: string[];
  titles: { title: string; confirmed: boolean; matched: boolean }[];
};

export type SubtitlePage = {
  sources: SavedTrack[];
  unavailable: number;
  total: number;
  previous: number;
  hits: SubtitleMatch[];
  snapshot: string;
};

export type SubtitleQuery = {
  text: string;
  related: boolean;
  source: string | null;
  snapshot: string | null;
  offset: number;
};

export const searchSaved = (mediaPath: string, query: SubtitleQuery) =>
  invoke<SubtitlePage>("story_subtitle_search", { input: { mediaPath, ...query } });

export const replaySaved = (mediaPath: string, revision: number, hit: SubtitleMatch) =>
  invoke<void>("story_subtitle_replay", {
    input: { mediaPath, revision, source: hit.source, ordinal: hit.ordinal, span: hit.span },
  });
