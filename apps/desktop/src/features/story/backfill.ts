import { type Spend } from "@dawnsight/chat-ui/spend";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { AgentProfilesHint } from "@/features/acp/types";

export type EarlierEpisode = {
  season: number;
  episode: number;
  problem: string | null;
  tracks: Track[];
};

export type Track = {
  token: string;
  label: string;
  done: boolean;
  stored: boolean;
  relationsOnly?: boolean;
  language: string | null;
  suspect: boolean;
  pending: boolean;
  packets: number | null;
};

export type Sample = {
  hash: string;
  count: number;
  firstMs: number;
  lastMs: number;
  sparse: boolean;
  examples: [number, string][];
};

type Selection = {
  season: number;
  episode: number;
  token: string;
  sampleHash?: string;
  restart?: boolean;
};

export type Draft = {
  digest: string;
  items: { title: string; summary: string; names: string[]; quotes: [number, string][] }[];
};

export function recommendTrack(tracks: Track[], preferred?: string) {
  const codes: Record<string, string> = { kor: "ko", chi: "zh", zho: "zh", eng: "en", jpn: "ja" };
  return tracks.filter((t) => {
    if (!preferred) return true;
    const code = t.language?.toLowerCase().split(/[-_.]/)[0] ?? "";
    return !t.suspect && (codes[code] ?? code) === preferred;
  }).sort((a,b) => Number(Boolean(a.suspect)) - Number(Boolean(b.suspect))
    || Number(Boolean(b.pending)) - Number(Boolean(a.pending))
    || (b.packets ?? 0) - (a.packets ?? 0))[0];
}

export const inspectBackfill = (mediaPath: string, selection: Selection) =>
  invoke<Sample>("story_backfill_inspect", { mediaPath, selection });

export const languages = {
  zh: "简体中文", "zh-hant": "繁體中文", ko: "한국어", en: "English", ja: "日本語", source: "跟随字幕",

};

export type BackfillProgress = {
  spend?: Spend;
  season: number;
  episode: number;
  block: number;
  blocks: number;
  lines: number;
  saved: number;
  skipped: number;
  memories: number;
  protected: number;
  attempt: number;
  verified: number;
  accepted: number;
  reused: number;
  issue?: string;
  review?: Draft;
};

export const previewBackfill = (mediaPath: string) =>
  invoke<EarlierEpisode[]>("story_backfill_preview", { mediaPath });

export const cancelBackfill = (requestId: string) =>
  invoke<void>("story_backfill_cancel", { requestId });

export function runBackfill(
  input: {
    requestId: string;
    mediaPath: string;
    target:
      | { mode: "local" }
      | { mode: "analysis"; profiles: AgentProfilesHint; modelId: string | null;
          language: string; review: boolean; approval?: { digest: string; keep: number[] } };
    selection: Selection[];
  },
  progress: (value: BackfillProgress) => void,
) {
  const onProgress = new Channel<BackfillProgress>();
  onProgress.onmessage = progress;
  return invoke<BackfillProgress>("story_backfill_run", { ...input, onProgress });
}
