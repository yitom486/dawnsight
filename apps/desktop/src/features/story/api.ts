import { invoke } from "@tauri-apps/api/core";

import type {
  StoryArchive,
  StoryClaim,
  StoryClaimUpdateInput,
  StoryClearReport,
  StoryEntity,
  StoryEntityUpdateInput,
  StoryScopeMode,
} from "./types";

export function getStoryArchive(input: {
  mediaPath: string;
  positionMs: number;
  scopeMode: StoryScopeMode;
}): Promise<StoryArchive> {
  return invoke<StoryArchive>("story_archive_get", {
    mediaPath: input.mediaPath,
    positionMs: Math.max(0, Math.floor(input.positionMs)),
    scopeMode: input.scopeMode,
  });
}

export function updateStoryClaim(
  input: StoryClaimUpdateInput,
): Promise<StoryClaim> {
  return invoke<StoryClaim>("story_claim_update", {
    input: {
      mediaPath: input.mediaPath,
      claimId: input.claimId,
      title: input.title,
      summary: input.summary,
      status: input.status,
      predicate: input.predicate ?? null,
    },
  });
}

export function deleteStoryClaim(input: {
  mediaPath: string;
  claimId: number;
}): Promise<boolean> {
  return invoke<boolean>("story_claim_delete", input);
}

export function updateStoryEntity(
  input: StoryEntityUpdateInput,
): Promise<StoryEntity> {
  return invoke<StoryEntity>("story_entity_update", {
    input: {
      mediaPath: input.mediaPath,
      entityId: input.entityId,
      displayName: input.displayName,
      kind: input.kind,
      summary: input.summary ?? null,
    },
  });
}

export function deleteStoryEntity(input: {
  mediaPath: string;
  entityId: number;
}): Promise<boolean> {
  return invoke<boolean>("story_entity_delete", input);
}

export function clearStoryMemory(input: {
  mediaPath: string;
  season?: number | null;
  episode?: number | null;
}): Promise<StoryClearReport> {
  return invoke<StoryClearReport>("story_memory_clear", {
    mediaPath: input.mediaPath,
    season: input.season ?? null,
    episode: input.episode ?? null,
  });
}
