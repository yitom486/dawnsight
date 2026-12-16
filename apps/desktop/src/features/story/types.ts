export type StoryScopeMode = "up_to_anchor" | "strict" | "rewatch" | "current_episode" | "full_series";

export type StoryEntityKind =
  | "character"
  | "org"
  | "place"
  | "item"
  | "concept";

export type StoryClaimKind =
  | "event"
  | "relation"
  | "fact"
  | "foreshadow"
  | "reveal";

export type StoryClaimStatus =
  | "active"
  | "confirmed"
  | "disputed"
  | "resolved"
  | "superseded";

export type StoryEpistemic = "observed" | "inferred";

export type StoryCoverage = {
  totalEpisodes: number;
  watchedMs?: number | null;
  episodesInScope: number;
  indexedSubtitleEpisodes: number;
  analyzedChapterEpisodes: number;
};

export type StoryStats = {
  entityCount: number;
  eventCount: number;
  relationCount: number;
  foreshadowOpenCount: number;
  foreshadowResolvedCount: number;
  inferredCount: number;
};

export type StoryEntity = {
  id: number;
  kind: StoryEntityKind | (string & {});
  displayName: string;
  aliases: string[];
  summary: string | null;
  firstSeenSeason: number | null;
  firstSeenEpisode: number | null;
  firstSeenMs: number | null;
  source: string;
  userLocked: boolean;
};

export type StoryEvidence = {
  season: number;
  episode: number;
  startMs: number;
  endMs: number | null;
  quote: string | null;
  mediaType: string;
};

export type KnowledgeLine = { startMs: number; endMs: number; quote: string };

export type KnowledgeSource = {
  mediaPath: string;
  seriesStableId: string;
  choiceId: string;
  revision: number;
  positionMs: number;
};

export type KnownBy = {
  id: number;
  entityId: number;
  name: string;
  season: number;
  episode: number;
  startMs: number;
  knownByMs: number;
  quote: string;
};

export type StoryClaim = {
  knownBy?: KnownBy[];
  id: number;
  kind: StoryClaimKind | (string & {});
  epistemic: StoryEpistemic | (string & {});
  status: StoryClaimStatus | (string & {});
  subjectName: string | null;
  objectName: string | null;
  predicate: string | null;
  title: string;
  summary: string;
  occurred?: { season: number; episode: number; positionMs: number };
  revealedSeason: number;
  revealedEpisode: number;
  revealedMs: number;
  confidence: number;
  sourceAgent: string;
  userLocked: boolean;
  evidence: StoryEvidence[];
};

export type StoryArchive = {
  seriesStableId: string;
  seriesTitle: string;
  isSeries: boolean;
  currentSeason: number;
  currentEpisode: number;
  positionMs: number;
  scopeMode: StoryScopeMode;
  coverage: StoryCoverage;
  stats: StoryStats;
  entities: StoryEntity[];
  claims: StoryClaim[];
};

export type StoryClearReport = {
  claimsDeleted: number;
  entitiesDeleted: number;
};

export type StoryClaimUpdateInput = {
  mediaPath: string;
  claimId: number;
  title: string;
  summary: string;
  status: StoryClaimStatus;
  predicate?: string | null;
};

export type StoryEntityUpdateInput = {
  mediaPath: string;
  entityId: number;
  displayName: string;
  kind: StoryEntityKind;
  summary?: string | null;
};
