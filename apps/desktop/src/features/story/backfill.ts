import { type Spend } from "@dawnsight/chat-ui/spend";
import { Channel, invoke } from "@tauri-apps/api/core";
import type { AgentProfilesHint } from "@/features/acp/types";

export type EarlierEpisode = {
  season: number;
  episode: number;
  problem: string | null;
  tracks: { token: string; label: string; done: boolean; stored: boolean; relationsOnly?: boolean }[];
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
      | { mode: "analysis"; profiles: AgentProfilesHint; modelId: string | null };
    selection: { season: number; episode: number; token: string }[];
  },
  progress: (value: BackfillProgress) => void,
) {
  const onProgress = new Channel<BackfillProgress>();
  onProgress.onmessage = progress;
  return invoke<BackfillProgress>("story_backfill_run", { ...input, onProgress });
}
