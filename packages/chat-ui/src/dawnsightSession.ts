import type { AcpMessageAttachment, ChatMessage } from "@yitom/chat-core";
import {
  CHAT_SESSION_NEW_TITLE,
  createChatSessionStore,
  createChatTurnController,
  type ChatConnectionStatus,
  type ChatSessionState,
  type ChatSessionStore,
  type ChatTurnController,
} from "@yitom/chat-session";
import type { VideoAnnotationProposal } from "@dawnsight/contracts";

import { isToolRunning } from "./activityStatus";
import { composeAssistantAnswer } from "./assistantAnswer";
import { hintForAcpFailure } from "./failureHints";
import {
  normalizeToolStatus,
  presentToolMessage,
  safeToolIdentifierForFields,
  sanitizeToolSummary,
  type ChatPresentationMode,
} from "./presentationPolicy";
import { turnIdFromMessageId, turnsToChatMessages } from "./toChatMessages";
import { isToolSucceeded, mergeToolDetail } from "./toolStatus";
import type {
  AcpEvent,
  ChatActivity,
  ChatImageAttachment,
  ChatShortcutTaskId,
  ChatTurn,
  PendingPermission,
  ThinkingLevel,
} from "./types";

const PROPOSE_ANNOTATION_TOOL = "dawnsight_propose_video_annotation";
const EMPTY_MESSAGES: ChatMessage[] = [];
const DEFAULT_PRESENTATION_MODE: ChatPresentationMode =
  import.meta.env?.DEV ? "development" : "release";

export interface DawnsightTurnMeta {
  spend?: ChatTurn["spend"];
  replay?: ChatTurn["replay"];
  turnId: string;
  profileId: string;
  userMessageId: string;
  agentMessageId?: string;
  userText: string;
  images?: ChatImageAttachment[];
  status: "streaming" | "done" | "error";
  thinkingLevel?: ThinkingLevel;
  anchorMs?: number | null;
  shortcutTaskId?: ChatShortcutTaskId;
  evidenceMediaPath?: string;
  evidenceMediaVersion?: string;
  annotationProposal?: VideoAnnotationProposal;
  annotationProposalSaved?: boolean;
  errorHint?: string;
  keepIds?: string[];
  rawThoughts: string[];
  agentDraft: string;
  agentSegments: string[];
  rawActivities: ChatActivity[];
  rawToolTitles: Record<string, string>;
  rawToolStatuses: Record<string, string>;
}

export interface DawnsightSessionSnapshot {
  sessionState: ChatSessionState;
  metaVersion: number;
}

export interface BeginTurnInput {
  text: string;
  images: ChatImageAttachment[];
  anchorMs?: number | null;
  shortcutTaskId?: ChatShortcutTaskId;
  evidenceMediaPath?: string;
  evidenceMediaVersion?: string;
  thinkingLevel: ThinkingLevel;
  idSeq: { n: number };
}

export interface CreateDawnsightChatSessionOptions {
  initialProfileId: string;
  initialTurns?: readonly ChatTurn[];
  presentationMode?: ChatPresentationMode;
}

function isProposeAnnotationTitle(title?: string | null): boolean {
  return Boolean(title?.trim() && title.includes(PROPOSE_ANNOTATION_TOOL));
}

function attachmentsFromImages(
  images: readonly ChatImageAttachment[],
): AcpMessageAttachment[] {
  return images.map((image) => ({
    id: image.id,
    kind: "image",
    name: "发送的图片",
    mimeType: image.mimeType,
    previewUrl: image.dataUrl,
  }));
}

function rawThoughtActivities(meta: DawnsightTurnMeta): ChatActivity[] {
  return meta.rawThoughts.map((text, index) => ({
    id: `raw-thought-${index}`,
    kind: "thought",
    text,
  }));
}

function upsertActivity(
  activities: ChatActivity[],
  item: ChatActivity,
): ChatActivity[] {
  const idx = activities.findIndex(
    (entry) => entry.kind === "tool" && entry.toolCallId === item.toolCallId,
  );
  if (idx >= 0) {
    const next = [...activities];
    const previous = next[idx];
    next[idx] = {
      ...previous,
      ...item,
      title: item.title ?? previous.title,
      status: item.status ?? previous.status,
      text: item.text ?? previous.text,
    };
    return next;
  }
  return [...activities, item];
}

function titleForProfileTurns(turns: readonly ChatTurn[]): string {
  const first = turns
    .find((turn) => turn.userText.trim())
    ?.userText.trim()
    .slice(0, 36);
  return first ? first : CHAT_SESSION_NEW_TITLE;
}

function sealDraftSegment(meta: DawnsightTurnMeta): void {
  const pending = meta.agentDraft.trim();
  if (pending) {
    meta.agentSegments.push(pending);
  }
  meta.agentDraft = "";
}

function lastTurnSegment(meta: DawnsightTurnMeta, fallbackText: string): string {
  const draft = meta.agentDraft.trim();
  if (draft) return draft;
  for (let i = meta.agentSegments.length - 1; i >= 0; i -= 1) {
    const segment = meta.agentSegments[i]?.trim();
    if (segment) return segment;
  }
  return fallbackText.trim();
}

export interface DawnsightChatSession {
  readonly store: ChatSessionStore;
  readonly turnController: ChatTurnController;
  readonly presentationMode: ChatPresentationMode;
  subscribe(listener: () => void): () => void;
  getSnapshot(): DawnsightSessionSnapshot;
  ensureProfile(profileId: string, activate?: boolean): string;
  getMessages(profileId: string): ChatMessage[];
  getTurnCount(profileId: string): number;
  firstUserText(profileId: string): string | null;
  countDawnsightToolCalls(profileId: string): number;
  clearProfileThread(profileId: string): void;
  appendNotice(profileId: string, content: string): void;
  clearNotices(profileId: string): void;
  getPendingPermission(): PendingPermission | null;
  getPermissionQueue(profileId: string): readonly PendingPermission[];
  requestPermission(
    event: Extract<AcpEvent, { type: "permissionRequest" }> | PendingPermission,
    profileId: string,
  ): void;
  clearPermission(requestId?: string): void;
  setConnectionStatus(status: ChatConnectionStatus): void;
  beginTurn(profileId: string, input: BeginTurnInput): string;
  ingestAcpEvent(
    turnId: string,
    event: AcpEvent,
    thinkingLevel: ThinkingLevel,
  ): { fetchProposal: boolean };
  cancelActiveTurn(profileId: string): void;
  attachAnnotationProposal(
    turnId: string,
    proposal: VideoAnnotationProposal,
  ): void;
  clearAnnotationProposal(turnId: string): void;
  markAnnotationSaved(turnId: string, proposalId?: string): void;
  latestTurnNeedingProposalFetch(profileId: string): string | null;
  getTurnForMessage(messageId: string): ChatTurn | undefined;
  getTurnById(turnId: string): ChatTurn | undefined;
  hydrateTurns(
    profileId: string,
    turns: readonly ChatTurn[],
    opts?: { clearNotices?: boolean },
  ): void;
  exportTurns(profileId: string): ChatTurn[];
}

/**
 * Adapter unifying `@yitom/chat-session` (`ChatSessionStore` +
 * `ChatTurnController`) with DawnSight's multi-profile desktop host and
 * video-domain metadata (anchors, annotation proposals, chapter recaps,
 * SQLite snapshot hydration).
 */
export function createDawnsightChatSession(
  opts: CreateDawnsightChatSessionOptions,
): DawnsightChatSession {
  const presentationMode = opts.presentationMode ?? DEFAULT_PRESENTATION_MODE;
  const store = createChatSessionStore({
    initialRuntimeId: opts.initialProfileId,
    enrichToolMessage: (message) =>
      presentToolMessage(message, presentationMode),
  });
  const turnController = createChatTurnController();
  // Montree's store holds one pending request. Keep the rest in memory only
  // and never let a late reply dismiss another request.
  let permissionOwner = opts.initialProfileId;
  let permissions: PendingPermission[] = [];

  function showHead() {
    const head = permissions[0];
    if (!head) {
      store.clearPermission();
      return;
    }
    store.requestPermission({
      requestId: head.requestId,
      toolCallId: head.toolCallId ?? undefined,
      summary: head.title ?? head.toolCallId ?? "工具调用",
      options: head.options.map(({ optionId, name, kind }) => ({
        optionId, name, kind: kind ?? "",
      })),
    }, ensureProfile(permissionOwner, false));
  }

  function clearPermission(requestId?: string) {
    if (requestId === undefined) {
      permissions = [];
      store.clearPermission();
      return;
    }
    const index = permissions.findIndex(p => p.requestId === requestId);
    if (index < 0) return;
    permissions = permissions.filter(p => p.requestId !== requestId);
    if (index === 0) showHead();
    else notifyMetaChange();
  }

  const metaByTurnId = new Map<string, DawnsightTurnMeta>();
  const turnIdByMessageId = new Map<string, string>();
  const turnOrderByProfile = new Map<string, string[]>();
  const listeners = new Set<() => void>();

  let metaVersion = 0;
  let snapshot: DawnsightSessionSnapshot = {
    sessionState: store.getState(),
    metaVersion,
  };

  function updateSnapshot(bumpMeta: boolean): boolean {
    const nextState = store.getState();
    const nextMeta = bumpMeta ? metaVersion + 1 : metaVersion;
    if (nextState === snapshot.sessionState && nextMeta === snapshot.metaVersion) {
      return false;
    }
    metaVersion = nextMeta;
    snapshot = {
      sessionState: nextState,
      metaVersion,
    };
    return true;
  }

  function notifyMetaChange() {
    if (updateSnapshot(true)) {
      for (const listener of [...listeners]) listener();
    }
  }

  store.subscribe(() => {
    if (updateSnapshot(false)) {
      for (const listener of [...listeners]) listener();
    }
  });

  function threadForProfile(profileId: string) {
    return store
      .getState()
      .threads.find(
        (t) => t.hostThreadId === profileId || t.id === profileId,
      );
  }

  function clearProfileMeta(profileId: string) {
    const turnIds = turnOrderByProfile.get(profileId) ?? [];
    for (const turnId of turnIds) {
      metaByTurnId.delete(turnId);
    }
    turnOrderByProfile.delete(profileId);
    for (const [msgId, turnId] of turnIdByMessageId.entries()) {
      if (turnIds.includes(turnId)) {
        turnIdByMessageId.delete(msgId);
      }
    }
  }

  function bindMessageIdsForTurn(meta: DawnsightTurnMeta) {
    const messages = threadForProfile(meta.profileId)?.feed.messages ?? [];
    const userIdx = messages.findIndex((m) => m.id === meta.userMessageId);
    if (userIdx < 0) return;
    const order = turnOrderByProfile.get(meta.profileId) ?? [];
    const nextTurnId = order[order.indexOf(meta.turnId) + 1];
    const nextUserMsgId = nextTurnId
      ? metaByTurnId.get(nextTurnId)?.userMessageId
      : undefined;
    const endIdx = nextUserMsgId
      ? messages.findIndex((m) => m.id === nextUserMsgId)
      : messages.length;
    const sliceEnd = endIdx >= 0 ? endIdx : messages.length;
    let lastAgentId: string | undefined;
    for (let i = userIdx; i < sliceEnd; i += 1) {
      const msg = messages[i];
      if (!msg) continue;
      if (msg.role === "system") continue;
      turnIdByMessageId.set(msg.id, meta.turnId);
      if (msg.role === "agent") {
        lastAgentId = msg.id;
      }
    }
    if (lastAgentId) {
      meta.agentMessageId = lastAgentId;
    }
  }

  function turnMessageBounds(meta: DawnsightTurnMeta, messages: readonly ChatMessage[]): {
    start: number;
    end: number;
  } {
    const userIdx = messages.findIndex((m) => m.id === meta.userMessageId);
    if (userIdx < 0) return { start: -1, end: -1 };
    const order = turnOrderByProfile.get(meta.profileId) ?? [];
    const nextTurnId = order[order.indexOf(meta.turnId) + 1];
    const nextUserMsgId = nextTurnId
      ? metaByTurnId.get(nextTurnId)?.userMessageId
      : undefined;
    const endIdx = nextUserMsgId
      ? messages.findIndex((m) => m.id === nextUserMsgId)
      : messages.length;
    return { start: userIdx, end: endIdx >= 0 ? endIdx : messages.length };
  }

  function buildTurnView(meta: DawnsightTurnMeta): ChatTurn {
    const messages = threadForProfile(meta.profileId)?.feed.messages ?? [];
    const { start, end } = turnMessageBounds(meta, messages);
    const slice =
      start >= 0 ? messages.slice(start, end) : EMPTY_MESSAGES;
    let answer = "";
    for (let i = slice.length - 1; i >= 0; i -= 1) {
      const msg = slice[i];
      if (msg?.role === "agent") {
        answer = msg.text;
        break;
      }
    }
    if (meta.status === "streaming" && !answer && meta.agentDraft) {
      answer = composeAssistantAnswer(
        meta.agentDraft,
        rawThoughtActivities(meta),
      );
    }
    const activities = meta.rawActivities;
    const hasActivities = activities.length > 0;
    return {
      id: meta.turnId,
      ...(meta.spend ? { spend: meta.spend } : {}),
      ...(meta.replay ? { replay: meta.replay } : {}),
      userText: meta.userText,
      answer,
      status: meta.status,
      activities,
      showActivities:
        meta.status === "streaming"
          ? true
          : meta.thinkingLevel === "verbose" && hasActivities,
      ...(meta.images?.length ? { images: meta.images } : {}),
      ...(meta.anchorMs !== undefined ? { anchorMs: meta.anchorMs } : {}),
      ...(meta.shortcutTaskId ? { shortcutTaskId: meta.shortcutTaskId } : {}),
      ...(meta.evidenceMediaVersion ? { evidenceMediaVersion: meta.evidenceMediaVersion } : {}),
      ...(meta.evidenceMediaPath
        ? { evidenceMediaPath: meta.evidenceMediaPath }
        : {}),
      ...(meta.errorHint ? { errorHint: meta.errorHint } : {}),
      ...(meta.annotationProposal
        ? { annotationProposal: meta.annotationProposal }
        : {}),
      ...(meta.annotationProposalSaved
        ? { annotationProposalSaved: meta.annotationProposalSaved }
        : {}),
    };
  }

  function ensureProfile(profileId: string, activate = false): string {
    if (activate && permissionOwner !== profileId) {
      clearPermission();
      permissionOwner = profileId;
    }
    return store.ensureHostThread(profileId, profileId, activate);
  }

  function getMessages(profileId: string): ChatMessage[] {
    return threadForProfile(profileId)?.feed.messages ?? EMPTY_MESSAGES;
  }

  function hydrateTurns(
    profileId: string,
    turns: readonly ChatTurn[],
    optsArg?: { clearNotices?: boolean },
  ) {
    const threadId = ensureProfile(profileId, false);
    const existingMessages = getMessages(profileId);
    const preservedNotices =
      optsArg?.clearNotices === false
        ? existingMessages.filter((m) => m.role === "system")
        : [];
    const projected = turnsToChatMessages(turns, { presentationMode });
    const nextMessages = [...preservedNotices, ...projected];

    clearProfileMeta(profileId);
    const order: string[] = [];
    for (const turn of turns) {
      order.push(turn.id);
      const rawToolTitles: Record<string, string> = {};
      const rawToolStatuses: Record<string, string> = {};
      const rawThoughts: string[] = [];
      for (const activity of turn.activities ?? []) {
        if (activity.kind === "tool" && activity.toolCallId) {
          if (activity.title) rawToolTitles[activity.toolCallId] = activity.title;
          if (activity.status) {
            rawToolStatuses[activity.toolCallId] = activity.status;
          }
        } else if (activity.kind === "thought" && activity.text) {
          rawThoughts.push(activity.text);
        }
      }
      const userMsgId = `${turn.id}:user`;
      const agentMsgId = `${turn.id}:agent`;
      const meta: DawnsightTurnMeta = {
        turnId: turn.id,
        spend: turn.spend,
        profileId,
        userMessageId: userMsgId,
        agentMessageId: agentMsgId,
        userText: turn.userText,
        images: turn.images,
        status: turn.status,
        thinkingLevel: turn.showActivities ? "verbose" : "minimal",
        anchorMs: turn.anchorMs ?? null,
        shortcutTaskId: turn.shortcutTaskId,
        evidenceMediaVersion: turn.evidenceMediaVersion,
        evidenceMediaPath: turn.evidenceMediaPath,
        annotationProposal: turn.annotationProposal,
        annotationProposalSaved: turn.annotationProposalSaved,
        errorHint: turn.errorHint,
        rawThoughts,
        agentDraft: turn.agentDraft ?? "",
        agentSegments: turn.agentSegments ? [...turn.agentSegments] : [],
        rawActivities: turn.activities ? [...turn.activities] : [],
        rawToolTitles,
        rawToolStatuses,
      };
      metaByTurnId.set(turn.id, meta);
      turnIdByMessageId.set(userMsgId, turn.id);
      turnIdByMessageId.set(agentMsgId, turn.id);
      for (const activity of turn.activities ?? []) {
        turnIdByMessageId.set(`${turn.id}:activity:${activity.id}`, turn.id);
      }
    }
    turnOrderByProfile.set(profileId, order);

    store.syncHostThread({
      id: threadId,
      hostThreadId: profileId,
      runtimeId: profileId,
      title: titleForProfileTurns(turns),
      feed: {
        messages: nextMessages,
        turnSettled: !turns.some((turn) => turn.status === "streaming"),
      },
    });
    metaVersion += 1;
    updateSnapshot(false);
    for (const listener of [...listeners]) listener();
  }

  // Initialize starting profile thread cleanly.
  ensureProfile(opts.initialProfileId, true);
  if (opts.initialTurns && opts.initialTurns.length > 0) {
    hydrateTurns(opts.initialProfileId, opts.initialTurns);
  }

  return {
    store,
    turnController,
    presentationMode,
    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    getSnapshot() {
      return snapshot;
    },
    ensureProfile,
    getMessages,
    getTurnCount(profileId) {
      return (turnOrderByProfile.get(profileId) ?? []).length;
    },
    firstUserText(profileId) {
      for (const msg of getMessages(profileId)) {
        if (msg.role !== "user") continue;
        const trimmed = msg.text.trim();
        if (trimmed) return trimmed.slice(0, 64);
      }
      return null;
    },
    countDawnsightToolCalls(profileId) {
      const ids = new Set<string>();
      const order = turnOrderByProfile.get(profileId) ?? [];
      for (const turnId of order) {
        const meta = metaByTurnId.get(turnId);
        if (!meta) continue;
        for (const [toolCallId, title] of Object.entries(meta.rawToolTitles)) {
          if (/dawnsight/i.test(title)) {
            ids.add(toolCallId);
          }
        }
      }
      for (const msg of getMessages(profileId)) {
        if (
          msg.role === "tool" &&
          typeof msg.toolCallId === "string" &&
          /dawnsight/i.test(msg.toolName ?? msg.toolTitle ?? "")
        ) {
          ids.add(msg.toolCallId);
        }
      }
      return ids.size;
    },
    clearProfileThread(profileId) {
      if (permissionOwner === profileId) clearPermission();
      const threadId = ensureProfile(profileId, false);
      clearProfileMeta(profileId);
      store.syncHostThread({
        id: threadId,
        hostThreadId: profileId,
        runtimeId: profileId,
        title: CHAT_SESSION_NEW_TITLE,
        feed: { messages: [], turnSettled: false },
      });
      notifyMetaChange();
    },
    appendNotice(profileId, content) {
      const threadId = ensureProfile(profileId, false);
      store.appendSystem(content, threadId);
    },
    clearNotices(profileId) {
      const threadId = ensureProfile(profileId, false);
      store.transformThreadMessages(
        (messages) => messages.filter((msg) => msg.role !== "system"),
        threadId,
      );
    },
    getPendingPermission() {
      return permissions[0] ?? null;
    },
    getPermissionQueue(profileId) {
      return profileId === permissionOwner ? permissions : [];
    },
    requestPermission(event, profileId) {
      if (profileId !== permissionOwner || permissions.some(p => p.requestId === event.requestId)) return;
      permissions = [...permissions, event];
      if (permissions.length === 1) showHead();
      else notifyMetaChange();
    },
    clearPermission,
    setConnectionStatus(status) {
      if (status === "error" || status === "disconnected") clearPermission();
      store.setConnectionStatus(status);
    },
    beginTurn(profileId, input) {
      const threadId = ensureProfile(profileId, true);
      const before = getMessages(profileId);
      const keepIds = before.map((m) => m.id);
      const attachments =
        input.images.length > 0
          ? attachmentsFromImages(input.images)
          : undefined;

      if (input.text.trim().length > 0 || (attachments?.length ?? 0) > 0) {
        store.appendUser(input.text, {
          ...(attachments ? { attachments } : {}),
          threadId,
        });
      }
      const afterUser = getMessages(profileId);
      const addedUserMsg =
        afterUser.length > before.length
          ? afterUser[afterUser.length - 1]
          : undefined;
      store.beginReply(threadId);
      const afterReply = getMessages(profileId);
      const addedAgentMsg =
        afterReply.length > afterUser.length
          ? afterReply[afterReply.length - 1]
          : undefined;

      input.idSeq.n += 1;
      const turnId = `turn-${input.idSeq.n}-${Date.now()}`;
      const userMessageId = addedUserMsg?.id ?? `${turnId}:user`;
      const agentMessageId = addedAgentMsg?.id;
      const meta: DawnsightTurnMeta = {
        turnId,
        profileId,
        userMessageId,
        agentMessageId,
        userText: input.text,
        images: input.images.length > 0 ? [...input.images] : undefined,
        status: "streaming",
        thinkingLevel: input.thinkingLevel,
        anchorMs: input.anchorMs ?? null,
        shortcutTaskId: input.shortcutTaskId,
        evidenceMediaVersion: input.evidenceMediaVersion,
        evidenceMediaPath: input.evidenceMediaPath,
        keepIds,
        rawThoughts: [],
        agentDraft: "",
        agentSegments: [],
        rawActivities: [],
        rawToolTitles: {},
        rawToolStatuses: {},
      };
      metaByTurnId.set(turnId, meta);
      const order = turnOrderByProfile.get(profileId) ?? [];
      order.push(turnId);
      turnOrderByProfile.set(profileId, order);
      if (addedUserMsg) turnIdByMessageId.set(addedUserMsg.id, turnId);
      if (addedAgentMsg) turnIdByMessageId.set(addedAgentMsg.id, turnId);
      notifyMetaChange();
      return turnId;
    },
    ingestAcpEvent(turnId, event, thinkingLevel) {
      const meta = metaByTurnId.get(turnId);
      if (!meta) return { fetchProposal: false };
      meta.thinkingLevel = thinkingLevel;
      const threadId = ensureProfile(meta.profileId, false);
      let fetchProposal = false;

      switch (event.type) {
        case "turnSpend":
          if (meta.status === "streaming") {
            meta.spend = event.spend;
            notifyMetaChange();
          }
          return { fetchProposal: false };
        case "agentRevision": {
          if (meta.status !== "streaming") return { fetchProposal: false };
          // Preserve tool and plan rows when a retry replaces the assistant draft.
          meta.agentDraft = event.text;
          meta.agentSegments = [];
          const text = composeAssistantAnswer(event.text, rawThoughtActivities(meta));
          store.transformThreadMessages((all) => {
            const { start, end } = turnMessageBounds(meta, all);
            if (start < 0) return all;
            const slice = all.slice(start, end);
            const agent = slice.find(m => m.role === "agent");
            const revised: ChatMessage = {
              id: agent?.id ?? meta.agentMessageId ?? meta.turnId + ":agent",
              role: "agent", text, streaming: true,
              createdAt: agent?.createdAt ?? Date.now(), updatedAt: Date.now(),
            };
            return [...all.slice(0, start), ...slice.filter(m => m.role !== "agent"),
              revised, ...all.slice(end)];
          }, threadId);
          bindMessageIdsForTurn(meta);
          return { fetchProposal: false };
        }
        case "agentMessage": {
          meta.agentDraft = `${meta.agentDraft}${event.text}`;
          const hasActiveTool = Object.values(meta.rawToolStatuses).some((st) =>
            isToolRunning(st),
          );
          if (hasActiveTool) {
            return { fetchProposal: false };
          }
          const cleaned = composeAssistantAnswer(
            meta.agentDraft,
            rawThoughtActivities(meta),
          );
          const messages = getMessages(meta.profileId);
          const { start, end } = turnMessageBounds(meta, messages);
          const slice = start >= 0 ? messages.slice(start, end) : [];
          const tailMsg = slice[slice.length - 1];
          const tailIsStreamingAgent =
            tailMsg?.role === "agent" && Boolean(tailMsg.streaming);
          const prevText = tailIsStreamingAgent ? tailMsg.text : "";

          if (
            tailIsStreamingAgent &&
            cleaned.startsWith(prevText) &&
            cleaned.length > prevText.length
          ) {
            store.ingestTextChunk(cleaned.slice(prevText.length), threadId);
          } else if (cleaned !== prevText) {
            if (tailIsStreamingAgent && tailMsg) {
              store.transformThreadMessages(
                (all) =>
                  all.map((m) =>
                    m.id === tailMsg.id
                      ? { ...m, text: cleaned, updatedAt: Date.now() }
                      : m,
                  ),
                threadId,
              );
            } else {
              store.ingestTextChunk(cleaned, threadId);
            }
          }
          bindMessageIdsForTurn(meta);
          return { fetchProposal: false };
        }
        case "agentThought": {
          meta.rawThoughts.push(event.text);
          if (thinkingLevel !== "verbose") {
            return { fetchProposal: false };
          }
          const lastThought =
            meta.rawActivities[meta.rawActivities.length - 1];
          if (lastThought?.kind === "thought") {
            meta.rawActivities = [
              ...meta.rawActivities.slice(0, -1),
              {
                ...lastThought,
                text: `${lastThought.text ?? ""}${event.text}`,
              },
            ];
          } else {
            meta.rawActivities = [
              ...meta.rawActivities,
              {
                id: `thought-${meta.rawActivities.length}`,
                kind: "thought",
                text: event.text,
              },
            ];
          }
          const messages = getMessages(meta.profileId);
          const { start, end } = turnMessageBounds(meta, messages);
          const slice = start >= 0 ? messages.slice(start, end) : [];
          const hasStreamingThought = slice.some(
            (m) => m.role === "thought" && Boolean(m.streaming),
          );
          if (!hasStreamingThought) {
            sealDraftSegment(meta);
            const safeThought =
              presentationMode === "development"
                ? "正在整理回答思路"
                : "正在梳理剧情内容";
            store.ingestThoughtChunk(safeThought, threadId);
          }
          bindMessageIdsForTurn(meta);
          return { fetchProposal: false };
        }
        case "toolCall": {
          sealDraftSegment(meta);
          const rawTitle = event.title ?? event.toolCallId;
          const rawStatus = event.status ?? "pending";
          const safeSummary = sanitizeToolSummary(event.detail);
          meta.rawToolTitles[event.toolCallId] = rawTitle;
          meta.rawToolStatuses[event.toolCallId] = rawStatus;
          meta.rawActivities = upsertActivity(meta.rawActivities, {
            id: `tool-${event.toolCallId}`,
            kind: "tool",
            toolCallId: event.toolCallId,
            title: rawTitle,
            status: rawStatus,
            text: mergeToolDetail(undefined, event.detail ?? undefined, false),
          });
          const safeName = safeToolIdentifierForFields(
            rawTitle,
            event.toolCallId,
          );
          store.ingestToolCall(
            {
              toolCallId: event.toolCallId,
              name: safeName ?? undefined,
              title: rawTitle,
              kind: event.kind ?? undefined,
              status: normalizeToolStatus(rawStatus),
              ...(safeSummary ? { contentText: safeSummary } : {}),
            },
            threadId,
          );
          bindMessageIdsForTurn(meta);
          return { fetchProposal: false };
        }
        case "toolCallUpdate": {
          if (event.title) {
            meta.rawToolTitles[event.toolCallId] = event.title;
          }
          if (event.status) {
            meta.rawToolStatuses[event.toolCallId] = event.status;
          }
          const prevText = meta.rawActivities.find(
            (a) => a.kind === "tool" && a.toolCallId === event.toolCallId,
          )?.text;
          meta.rawActivities = upsertActivity(meta.rawActivities, {
            id: `tool-${event.toolCallId}`,
            kind: "tool",
            toolCallId: event.toolCallId,
            title: event.title ?? undefined,
            status: event.status ?? undefined,
            text: mergeToolDetail(
              prevText,
              event.detail ?? undefined,
              event.appendDetail ?? false,
            ),
          });
          const rawTitle =
            meta.rawToolTitles[event.toolCallId] ?? event.toolCallId;
          const safeName = safeToolIdentifierForFields(
            rawTitle,
            event.toolCallId,
          );
          const safeSummary = event.appendDetail
            ? undefined
            : sanitizeToolSummary(event.detail);
          store.ingestToolCall(
            {
              toolCallId: event.toolCallId,
              name: safeName ?? undefined,
              title: event.title ?? undefined,
              status: event.status
                ? normalizeToolStatus(event.status)
                : undefined,
              ...(safeSummary ? { contentText: safeSummary } : {}),
            },
            threadId,
          );
          if (
            isToolSucceeded(event.status ?? undefined) &&
            isProposeAnnotationTitle(rawTitle)
          ) {
            fetchProposal = true;
          }
          bindMessageIdsForTurn(meta);
          return { fetchProposal };
        }
        case "plan": {
          if (thinkingLevel !== "verbose") {
            return { fetchProposal: false };
          }
          sealDraftSegment(meta);
          meta.rawActivities = [
            ...meta.rawActivities.filter((a) => a.kind !== "plan"),
            { id: `plan-${meta.turnId}`, kind: "plan", text: event.text },
          ];
          const safePlan =
            presentationMode === "development"
              ? "正在规划处理步骤"
              : "正在规划分析步骤";
          store.ingestPlan(
            [{ content: safePlan, status: "in_progress" }],
            true,
            threadId,
          );
          bindMessageIdsForTurn(meta);
          return { fetchProposal: false };
        }
        case "finished": {
          meta.replay = event.replay;
          const beforeFinish = getMessages(meta.profileId);
          const bounds = turnMessageBounds(meta, beforeFinish);
          const turnSlice =
            bounds.start >= 0
              ? beforeFinish.slice(bounds.start, bounds.end)
              : [];
          const tailAgent = [...turnSlice]
            .reverse()
            .find((m) => m.role === "agent")?.text ?? "";
          const rawFinal =
            event.text.trim() || lastTurnSegment(meta, tailAgent);
          const finalText = composeAssistantAnswer(
            rawFinal,
            rawThoughtActivities(meta),
          );

          store.finishTurn(threadId);
          store.transformThreadMessages((all) => {
            const { start, end } = turnMessageBounds(meta, all);
            if (start < 0) return all;
            const prefix = all.slice(0, start);
            const slice = all.slice(start, end);
            const suffix = all.slice(end);
            const nonAgent = slice.filter((m) => m.role !== "agent");
            const existingAgent = slice.find((m) => m.role === "agent");
            const shouldKeepAgent =
              finalText.length > 0 ||
              Boolean(meta.annotationProposal) ||
              Boolean(meta.annotationProposalSaved);
            if (!shouldKeepAgent) {
              return [...prefix, ...nonAgent, ...suffix];
            }
            const nextAgent: ChatMessage = {
              id: existingAgent?.id ?? `${meta.turnId}:agent`,
              role: "agent",
              text: finalText,
              createdAt: existingAgent?.createdAt ?? Date.now(),
              updatedAt: Date.now(),
              streaming: false,
            };
            return [...prefix, ...nonAgent, nextAgent, ...suffix];
          }, threadId);

          meta.status = "done";
          meta.agentDraft = "";
          meta.agentSegments = [];
          bindMessageIdsForTurn(meta);
          if (!meta.annotationProposal && !meta.annotationProposalSaved) {
            for (const [callId, title] of Object.entries(meta.rawToolTitles)) {
              if (
                isProposeAnnotationTitle(title) &&
                isToolSucceeded(meta.rawToolStatuses[callId])
              ) {
                fetchProposal = true;
                break;
              }
            }
          }
          notifyMetaChange();
          return { fetchProposal };
        }
        case "failed": {
          store.cancelTools(threadId);
          store.rollbackFailedTurn(meta.keepIds ?? [], threadId);
          const keepSet = new Set(meta.keepIds ?? []);
          const agentId = `${meta.turnId}:agent`;
          store.transformThreadMessages((all) => {
            const { start, end } = turnMessageBounds(meta, all);
            if (start < 0) return all;
            const prefix = all.slice(0, start);
            const slice = all
              .slice(start, end)
              .filter((m) => m.id === meta.userMessageId || keepSet.has(m.id));
            const suffix = all.slice(end);
            const errorAgent: ChatMessage = {
              id: agentId,
              role: "agent",
              text: event.message,
              createdAt: Date.now(),
              updatedAt: Date.now(),
              streaming: false,
            };
            return [...prefix, ...slice, errorAgent, ...suffix];
          }, threadId);
          meta.status = "error";
          meta.errorHint = hintForAcpFailure(event.code);
          meta.agentDraft = "";
          meta.agentSegments = [];
          meta.rawActivities = [];
          meta.agentMessageId = agentId;
          turnIdByMessageId.set(agentId, meta.turnId);
          store.finishTurn(threadId);
          notifyMetaChange();
          return { fetchProposal: false };
        }
        default:
          return { fetchProposal: false };
      }
    },
    cancelActiveTurn(profileId) {
      const threadId = ensureProfile(profileId, false);
      store.cancelTools(threadId);
    },
    attachAnnotationProposal(turnId, proposal) {
      const meta = metaByTurnId.get(turnId);
      if (!meta) return;
      meta.annotationProposal = proposal;
      const threadId = ensureProfile(meta.profileId, false);
      const messages = getMessages(meta.profileId);
      const { start, end } = turnMessageBounds(meta, messages);
      if (start >= 0 && !messages.slice(start, end).some((m) => m.role === "agent")) {
        store.transformThreadMessages((all) => {
          const b = turnMessageBounds(meta, all);
          if (b.start < 0) return all;
          const prefix = all.slice(0, b.end);
          const suffix = all.slice(b.end);
          const agentMsg: ChatMessage = {
            id: meta.agentMessageId ?? `${meta.turnId}:agent`,
            role: "agent",
            text: "",
            createdAt: Date.now(),
            streaming: false,
          };
          meta.agentMessageId = agentMsg.id;
          turnIdByMessageId.set(agentMsg.id, meta.turnId);
          return [...prefix, agentMsg, ...suffix];
        }, threadId);
      }
      notifyMetaChange();
    },
    clearAnnotationProposal(turnId) {
      const meta = metaByTurnId.get(turnId);
      if (!meta || !meta.annotationProposal) return;
      meta.annotationProposal = undefined;
      notifyMetaChange();
    },
    markAnnotationSaved(turnId, proposalId) {
      const meta = metaByTurnId.get(turnId);
      if (!meta) return;
      if (
        proposalId &&
        meta.annotationProposal &&
        meta.annotationProposal.proposalId !== proposalId
      ) {
        return;
      }
      meta.annotationProposal = undefined;
      meta.annotationProposalSaved = true;
      notifyMetaChange();
    },
    latestTurnNeedingProposalFetch(profileId) {
      const order = turnOrderByProfile.get(profileId) ?? [];
      const lastTurnId = order[order.length - 1];
      if (!lastTurnId) return null;
      const meta = metaByTurnId.get(lastTurnId);
      if (!meta) return null;
      if (
        meta.status !== "done" ||
        meta.annotationProposal ||
        meta.annotationProposalSaved
      ) {
        return null;
      }
      for (const [callId, title] of Object.entries(meta.rawToolTitles)) {
        if (
          isProposeAnnotationTitle(title) &&
          isToolSucceeded(meta.rawToolStatuses[callId])
        ) {
          return meta.turnId;
        }
      }
      return null;
    },
    getTurnForMessage(messageId) {
      const mapped =
        turnIdByMessageId.get(messageId) ?? turnIdFromMessageId(messageId);
      if (!mapped) return undefined;
      const meta = metaByTurnId.get(mapped);
      return meta ? buildTurnView(meta) : undefined;
    },
    getTurnById(turnId) {
      const meta = metaByTurnId.get(turnId);
      return meta ? buildTurnView(meta) : undefined;
    },
    hydrateTurns,
    exportTurns(profileId) {
      const order = turnOrderByProfile.get(profileId) ?? [];
      const result: ChatTurn[] = [];
      for (const turnId of order) {
        const meta = metaByTurnId.get(turnId);
        if (meta) {
          const turn = buildTurnView(meta);
          delete turn.replay;
          result.push(turn);
        }
      }
      return result;
    },
  };
}
