import { Channel, invoke } from "@tauri-apps/api/core";
import type { ChatShortcutTaskId } from "@dawnsight/chat-ui";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";

import type {
  AcpClientSettings,
  AcpEvent,
  AcpModelDiscoveryResult,
  AcpSessionModelOptions,
  AcpStatus,
  AgentSessionListResult,
  AgentProfilesHint,
  SavedSessionHint,
  ReplayPreview,
  VideoPromptContext,
} from "./types";

export function getAcpStatus(profiles: AgentProfilesHint): Promise<AcpStatus> {
  return invoke<AcpStatus>("acp_status", { profiles }).then((status) => {
    // The engine runtime registry is the lineup source of truth: adopt it
    // into the store (user customs preserved) so dropdowns, settings and
    // launch specs never drift from what the backend actually runs.
    try {
      useAcpProfilesStore.getState().syncEngineProfiles(status.profiles ?? []);
    } catch {
      // Store sync must never break status reads.
    }
    return status;
  });
}

export async function acpConnect(
  onEvent?: (event: AcpEvent) => void,
  options?: {
    cwd?: string;
    profileId?: string;
    savedSession?: SavedSessionHint | null;
    clientSettings?: AcpClientSettings;
    profiles: AgentProfilesHint;
  },
): Promise<void> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  await invoke("acp_connect", {
    cwd: options?.cwd ?? null,
    profileId: options?.profileId ?? null,
    savedSession: options?.savedSession ?? null,
    clientSettings: options?.clientSettings ?? null,
    profiles: options?.profiles,
    onEvent: channel,
  });
}

export function listAcpAgentSessions(
  profileId: string,
  cwd?: string | null,
): Promise<AgentSessionListResult> {
  return invoke<AgentSessionListResult>("acp_list_agent_sessions", {
    profileId,
    cwd: cwd ?? null,
  });
}

export type LoadedTranscriptEvent = {
  role: "user" | "agent" | "tool";
  text: string;
};

/** Pasted image wire input: raw base64 (no `data:` prefix). */
export type PromptImageInput = {
  mimeType: string;
  data: string;
};

/** Stable task identifiers owned by the versioned Rust prompt repository. */
export type AcpTaskId = ChatShortcutTaskId;

export function acpLoadSession(options: {
  profileId: string;
  sessionId: string;
  cwd?: string | null;
}): Promise<LoadedTranscriptEvent[]> {
  return invoke<LoadedTranscriptEvent[]>("acp_load_session", {
    profileId: options.profileId,
    sessionId: options.sessionId,
    cwd: options.cwd ?? null,
  });
}

export function acpDeleteSession(options: {
  profileId: string;
  sessionId: string;
}): Promise<void> {
  return invoke("acp_delete_session", {
    profileId: options.profileId,
    sessionId: options.sessionId,
  });
}

export function respondAcpPermission(
  requestId: string,
  optionId: string | null,
  profileId: string,
): Promise<void> {
  return invoke("acp_respond_permission", {
    requestId,
    optionId,
    profileId,
  });
}

export async function acpSyncMcpCapabilities(options: {
  profileId: string;
  cwd?: string;
  clientSettings?: AcpClientSettings;
}): Promise<void> {
  await invoke("acp_sync_mcp_capabilities", {
    profileId: options.profileId,
    cwd: options?.cwd ?? null,
    clientSettings: options?.clientSettings ?? null,
  });
}

export async function acpPrompt(
  text: string,
  onEvent?: (event: AcpEvent) => void,
  options?: {
    cwd?: string;
    profileId?: string;
    context?: VideoPromptContext;
    images?: PromptImageInput[];
    recording?: { data: string; sessionId: string; modelId: string | null };
    savedSession?: SavedSessionHint | null;
    clientSettings?: AcpClientSettings;
    visualRevision?: number;
    visualRecall?: boolean;
    taskId?: AcpTaskId;
    profiles: AgentProfilesHint;
  },
): Promise<string> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  return invoke<string>("acp_prompt", {
    text,
    cwd: options?.cwd ?? null,
    profileId: options?.profileId ?? null,
    context: options?.context ?? null,
    images: options?.images ?? null,
    ...(options?.recording ? { recording: options.recording } : {}),
    savedSession: options?.savedSession ?? null,
    clientSettings: options?.clientSettings ?? null,
    ...(options?.visualRecall ? { visualRecall: true } : {}),
    ...(options?.visualRevision !== undefined ? { visualRevision: options.visualRevision } : {}),
    taskId: options?.taskId ?? null,
    profiles: options?.profiles,
    onEvent: channel,
  });
}

export function acpSteer(turnToken: string, text: string, profileId: string): Promise<void> {
  return invoke("acp_steer", { turnToken, text, profileId });
}

export function acpCancel(profileId: string): Promise<void> {
  return invoke("acp_cancel", { profileId });
}

export function acpClose(profileId: string): Promise<void> {
  return invoke("acp_close", { profileId });
}

export async function acpNewChat(
  onEvent?: (event: AcpEvent) => void,
  options?: {
    cwd?: string;
    profileId?: string;
    clientSettings?: AcpClientSettings;
    profiles: AgentProfilesHint;
  },
): Promise<void> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  await invoke("acp_new_chat", {
    cwd: options?.cwd ?? null,
    profileId: options?.profileId ?? null,
    clientSettings: options?.clientSettings ?? null,
    profiles: options?.profiles,
    onEvent: channel,
  });
}

export async function acpSwitchSession(
  onEvent?: (event: AcpEvent) => void,
  options?: {
    cwd?: string;
    profileId?: string;
    savedSession?: SavedSessionHint | null;
    clientSettings?: AcpClientSettings;
    profiles: AgentProfilesHint;
  },
): Promise<void> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  await invoke("acp_switch_session", {
    cwd: options?.cwd ?? null,
    profileId: options?.profileId ?? null,
    savedSession: options?.savedSession ?? null,
    clientSettings: options?.clientSettings ?? null,
    profiles: options?.profiles,
    onEvent: channel,
  });
}

export async function acpSetSessionModel(
  options: {
    profileId: string;
    modelId?: string | null;
    reasoningEffort?: string | null;
  },
  onEvent?: (event: AcpEvent) => void,
): Promise<AcpSessionModelOptions> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  return invoke<AcpSessionModelOptions>("acp_set_session_model", {
    profileId: options.profileId,
    modelId: options.modelId ?? null,
    reasoningEffort: options.reasoningEffort ?? null,
    onEvent: channel,
  });
}

/**
 * 通用 session/set_config_option（参数化 Agent 的 mode/model/effort/
 * context/fast 等）。value 必须是 agent 已下发的 advertised 原值，
 * 拼未 listed 值会被拒收；调用方先过 listed 门槛。
 */
export async function acpSetSessionConfig(
  options: {
    profileId: string;
    configId: string;
    value: string;
  },
  onEvent?: (event: AcpEvent) => void,
): Promise<AcpSessionModelOptions> {
  const channel = new Channel<AcpEvent>();
  if (onEvent) {
    channel.onmessage = onEvent;
  }
  return invoke<AcpSessionModelOptions>("acp_set_session_config", {
    profileId: options.profileId,
    configId: options.configId,
    value: options.value,
    onEvent: channel,
  });
}

export type AcpWatchFeedSource = "sqlite" | "empty";

export type AcpWatchFeedChapter = {
  id: number;
  startMs: number;
  endMs: number;
  spoilerLevel: string;
  title: string | null;
  mainline: string | null;
  status: string;
};

export type AcpWatchFeedRevision = {
  id: number;
  revisionNumber: number;
  revisionType: string;
  content: string;
  source: string;
  promptVersion: string;
  validationReport: string | null;
  status: string;
};

export type AcpWatchFeedQuestionCandidate = {
  id: number;
  question: string;
  source: string;
  spoilerLevel: string;
  batchKey: string | null;
  isUserDefined: boolean;
  selectedAtMs: number | null;
};

export type AcpWatchFeedItem = {
  id: number;
  episodeId: number | null;
  chapterId: number | null;
  revisionId: number | null;
  taskId: number | null;
  itemType: string;
  source: string;
  content: string;
  spoilerLevel: string;
  contentVersion: string;
  publishedAtMs: number | null;
  chapter: AcpWatchFeedChapter | null;
  revision: AcpWatchFeedRevision | null;
  questionCandidate: AcpWatchFeedQuestionCandidate | null;
  screenshotRefs: string[];
  coverRef: string | null;
};

export type AcpWatchFeedResponse = {
  source: AcpWatchFeedSource;
  items: AcpWatchFeedItem[];
};

export const acpWatchFeedQueryKey = ["acp-watch-feed"] as const;

/** Read the durable watch-feed projection without writing chat turns. */
export function getAcpWatchFeed(): Promise<AcpWatchFeedResponse> {
  return invoke<AcpWatchFeedResponse>("acp_watch_feed");
}

export type AcpTaskContract = {
  taskId: string;
  outputContractVersion: string;
  promptVersion: string;
};

/**
 * Single source of truth for shortcut output contracts.
 * Versions are owned by the Rust prompt repository; the frontend must not
 * hardcode a second copy. Callers cache the result and feed it into
 * `setTaskContractVersions` so `adaptShortcutOutput` validates against the
 * live backend instead of a stale literal.
 */
export function getAcpTaskContracts(): Promise<AcpTaskContract[]> {
  return invoke<AcpTaskContract[]>("acp_task_contracts");
}

export function discoverAcpModels(
  profiles: AgentProfilesHint,
  profileId: string,
  modelId?: string | null,
): Promise<AcpModelDiscoveryResult> {
  return invoke<AcpModelDiscoveryResult>("acp_models_discover", { profileId, profiles, modelId: modelId?.trim() || null });
}

export type WatchedRequest = {
  requestId: string;
  mediaPath: string;
  subtitleChoiceId: string;
  revision: number;
  positionMs: number;
  text: string;
  mode: WatchedMode;
  sources?: WatchedSource[];
  allowFrames?: true;
};

export type SearchPage = {
  number: number;
  pages: number;
  total: number;
  anchorMs: number;
};

export type SearchStep = { from: string; direction: "previous" | "next" };

export function searchWatchedDialogue(question: WatchedRequest & { page?: SearchStep }) {
  return invoke<(ReplayPreview & { page: SearchPage }) | null>("search_watched_dialogue", { question });
}

/** Sources are one-based ordinals assigned after the host verifies the entire answer. */
export type WatchedPreview = ReplayPreview & {
  spend?: import("@dawnsight/chat-ui/spend").Spend;
  interpretation?: { text: string; sources: number[] }[];
};

export function askWatchedDialogue(
  question: WatchedRequest,
  profiles: AgentProfilesHint,
  clientSettings: AcpClientSettings,
) {
  return invoke<WatchedPreview | null>("acp_watched_prompt", { question, profiles, clientSettings });
}

export function cancelWatchedDialogue(requestId: string) {
  return invoke<void>("acp_watched_cancel", { requestId });
}

export type WatchedMode = "strict" | "rewatch";
export type WatchedSource = { season: number; episode: number; token: string };
export type WatchedTrack = { token: string; label: string };

export function watchedEpisodes(mediaPath: string, mode: WatchedMode) {
  return invoke<[number, number][]>("acp_watched_episodes", { mediaPath, mode });
}

export function watchedTracks(mediaPath: string, mode: WatchedMode, season: number, episode: number) {
  return invoke<WatchedTrack[]>("acp_watched_tracks", { mediaPath, mode, season, episode });
}
