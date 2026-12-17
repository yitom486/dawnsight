import { invoke } from "@tauri-apps/api/core";

import type {
  KnowledgeLine,
  KnowledgeSource,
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

export function getKnowledgeLines(source: KnowledgeSource) {
  return invoke<KnowledgeLine[]>("story_knowledge_cues", { source });
}

export function recordKnowledge(
  source: KnowledgeSource, claim: StoryClaim, actor: StoryEntity, line: KnowledgeLine,
) {
  return invoke<void>("story_knowledge_record", {
    input: {
      source, claimId: claim.id, title: claim.title, summary: claim.summary,
      predicate: claim.predicate, entityId: actor.id, name: actor.displayName, line,
    },
  });
}

export function removeKnowledge(mediaPath: string, seriesStableId: string, id: number) {
  return invoke<void>("story_knowledge_remove", { mediaPath, seriesStableId, id });
}

export function replayKnowledge(input: {
  mediaPath: string;
  seriesStableId: string;
  claimId: number;
  positionMs: number;
  revision: number;
  scopeMode: "strict" | "rewatch";
  marks: number[];
}) {
  return invoke<void>("story_knowledge_replay", { input });
}

export function editCharacterAlias(input: {
  mediaPath: string;
  series: string;
  entityId: number;
  alias: string;
  remove: boolean;
}) {
  return invoke<void>("story_alias_edit", { input });
}
