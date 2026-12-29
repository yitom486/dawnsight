import { lazy, Suspense, useSyncExternalStore } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ReactNode,
  type SetStateAction,
} from "react";

import {
  createNote,
  loadLatestAnnotationProposal,
  dismissAnnotationProposal,
} from "@/features/notes/api";
import {
  attachProposalBinding,
  canAttachProposalToTurn,
  createProposalBindings,
  seedProposalBindingsFromTurns,
  type ProposalBindings,
} from "@/features/notes/annotationTurnState";
import { usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import { notesKey, storyArchiveRootKey } from "@dawnsight/query-keys";

import "../chat-motion.css";
import { createTextStreamBuffer } from "../textStreamBuffer";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { useAskAboutStore } from "@dawnsight/chat-ui/askAboutStore";
import {
  clientSettingsFromStore,
  useAcpSettingsStore,
} from "@dawnsight/chat-ui/acpSettingsStore";
import { useAcpSessionStore } from "@dawnsight/chat-ui/acpSessionStore";
import { createDawnsightChatSession } from "@dawnsight/chat-ui/dawnsightSession";
import type { SystemNotice } from "@dawnsight/chat-ui/chatTurns";
import {
  acpCancel,
  acpPrompt,
  acpSteer,
  getAcpStatus,
} from "../api";
import type { AcpTaskId, PromptImageInput } from "../api";
import {
  PASTED_IMAGE_LIMIT,
  pastedImageId,
  pickAcceptableFiles,
  readPastedFile,
  toPromptImageInput,
} from "../pastedImages";
import {
  acpQueryKeys,
  useSyncTaskContracts,
} from "../queries";
import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import type { AssistantAction } from "@dawnsight/chat-ui/assistantBlocks";
import { buildAnchoredVideoPromptContext } from "../context";
import { workspaceCwdFromMedia } from "@dawnsight/player-ui/cwd";
import {
  clearPersistedSessionHintFor,
  flushChatRestore,
  isRestorable,
  readChatRestore,
  scheduleClearChatRestore,
  schedulePersistChatRestore,
} from "../chatRestore";
import { useChatStoreHydrate } from "../useChatStoreHydrate";
import {
  acceptsProgressEvent,
  claimProgressOwner,
  sealProgressOwner,
} from "../progressOwner";
import { profilesSignature } from "@dawnsight/chat-ui/profilesSignature";
import {
  bargeInPrompt,
  createQueuedPrompt,
  dequeuePrompt,
  enqueuePrompt,
  removeQueuedPrompt,
  type QueuedPrompt,
} from "@dawnsight/chat-ui/promptQueue";
import type {
  AcpEvent,
  ChatImageAttachment,
  ChatTurn,
  PendingPermission,
  ThinkingLevel,
} from "../types";
import { useVideoPromptContext } from "../useVideoPromptContext";
import { Button } from "@dawnsight/ui/button";
import { useTrackStore } from "@/features/player/trackStore";
import { sameSource, type QuestionFocus } from "../questionFocus";
import { captureFocus } from "@/features/player/questionFocus";
import { useTypingPlaybackAnchor } from "../typingPlaybackAnchor";
import { AgentSettingsPanel } from "./AgentSettingsPanel";
import { ChatHistorySheet } from "@dawnsight/chat-ui/components/ChatHistorySheet";
import { ChatShell } from "@dawnsight/chat-ui/components/ChatShell";
import { ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";
import { ChatToolbar, type ProfileActivity } from "./ChatToolbar";
import { AcpQuotaBadge } from "./AcpQuotaBadge";
import { CompanionHeaderPanel } from "./CompanionHeaderPanel";
import {
  COMPANION_TASK_LABELS,
  type CompanionTaskId,
} from "./CompanionQuickActions";
import { PermissionPrompt } from "./PermissionPrompt";
import { AcpQuestionCard, type AcpQuestion } from "./AcpQuestionCard";
import { AnnotationProposalCard } from "@/features/notes/components/AnnotationProposalCard";
import {
  ChatThread,
  type ChatBusinessSlots,
  type ChatMessageListHandle,
  type ChatScrollSnapshot,
} from "@dawnsight/chat-ui/components/chat/ChatThread";
import { VoiceComposer } from "./VoiceComposer";
import type { AssistantComposerHandle } from "@dawnsight/chat-ui/components/chat/Composer";
import { ContextView } from "@dawnsight/chat-ui/components/chat/ToolViews";
import { ChatEmptyState } from "@yitom/chat-ui";
import { ChatMarkdownLazy } from "./ChatMarkdownLazy";
import { WatchedChat } from "./WatchedChat";
import { ReplayAnswer } from "./ReplayAnswer";
import { SaveAnswerNote } from "./SaveAnswerNote";
import { localEvidenceSource, parseChapterEvidence } from "../chapterEvidence";
import { ComposerModelControls } from "./ComposerModelControls";
import { normalizeChatAnswer } from "../shortcutOutput";
import { useAcpConnection } from "./useAcpConnection";
import { useHistoryConversation } from "./useHistoryConversation";

const ChapterEvidenceCard = lazy(() => import("./ChapterEvidenceCard"));

function matchesTurn(turn: ChatTurn) {
  const live = usePlayerStore.getState();
  return Boolean(turn.evidenceMediaPath && turn.evidenceMediaPath === live.currentFile &&
    turn.evidenceMediaVersion === (live.mediaVersion ?? undefined));
}

type AssistantActionHandlerDeps = {
  mediaPath: string | null;
  currentTimeMs: number;
  busy: boolean;
  seek: (positionMs: number) => Promise<void>;
  askAbout: (anchorMs: number, prompt: string) => void;
  saveNote: (input: {
    mediaPath: string;
    positionMs: number;
    body: string;
  }) => Promise<void>;
  notify: (message: string) => void;
};

export async function handleAssistantAction(
  action: AssistantAction,
  deps: AssistantActionHandlerDeps,
): Promise<void> {
  try {
    if (deps.busy) {
      deps.notify("当前回合进行中，请稍后重试");
      return;
    }
    if (!deps.mediaPath) {
      deps.notify("请先打开视频");
      return;
    }

    switch (action.type) {
      case "seek":
        await deps.seek(action.anchor.startMs);
        return;
      case "ask":
        // 提问不一定有时间戳（如观众问题）：缺省取当前播放位置，和存批注同策略。
        deps.askAbout(
          typeof action.anchor?.startMs === "number"
            ? action.anchor.startMs
            : deps.currentTimeMs,
          action.prompt,
        );
        return;
      case "save-note":
        await deps.saveNote({
          mediaPath: deps.mediaPath,
          positionMs:
            typeof action.anchor.startMs === "number"
              ? action.anchor.startMs
              : deps.currentTimeMs,
          body: action.content,
        });
        deps.notify("已保存为笔记");
        return;
    }
  } catch (cause) {
    deps.notify(errorMessage(cause));
  }
}

function isStoryWriteToolTitle(title: string | null | undefined): boolean {
  if (!title) return false;
  const lower = title.toLowerCase();
  return (
    lower.includes("record_story_memory") ||
    lower.includes("story_memory") ||
    lower.includes("execute_code") ||
    lower.includes("run_code") ||
    title.includes("写入剧情记忆") ||
    title.includes("记录剧情记忆")
  );
}

/** Kept mounted in ChatDock after first open; hide ≠ unmount. */
export function AcpPanel({ visible = true }: { visible?: boolean }) {
  // 任务契约唯一源头是后端提示词仓库：挂载即同步版本表，
  // 快捷任务解析不再依赖前端硬编码（离线/失败时保留 fallback）。
  useSyncTaskContracts();

  // 卸载/切后台/关页面前把 trailing 写完：flush 是异步（先内存后 DB），
  // 这里一律 void 调用，不阻塞卸载路径；DB 失败回队，下次启动迁移重试。
  useEffect(() => {
    const flush = () => {
      void flushChatRestore();
    };
    window.addEventListener("pagehide", flush);
    window.addEventListener("beforeunload", flush);
    return () => {
      window.removeEventListener("pagehide", flush);
      window.removeEventListener("beforeunload", flush);
      void flushChatRestore();
    };
  }, []);

  const selected = useAcpProfilesStore((s) => s.activeProfileId);
  const [opened, setOpened] = useState([selected]);
  const [activity, setActivity] = useState<Record<string, ProfileActivity>>({});
  const report = useCallback((id: string, next: ProfileActivity) => {
    setActivity((old) => old[id] === next ? old : { ...old, [id]: next });
  }, []);
  // The dock can be collapsed while a background turn needs attention.
  useEffect(() => {
    const states = Object.entries(activity)
      .filter(([id]) => !visible || id !== selected)
      .map(([, state]) => state);
    const priority = ["等待确认", "回答失败", "新回复", "正在回答"] as const;
    const backgroundActivity = priority.find((state) => states.includes(state)) ?? null;
    useChatUiStore.setState({ backgroundActivity });
  }, [activity, selected, visible]);
  useEffect(() => () => { useChatUiStore.setState({ backgroundActivity: null }); }, []);

  if (!opened.includes(selected)) setOpened([...opened, selected]);
  // Leave each visited controller mounted. Only the foreground thread renders
  // its message list, dialogs and composer. No unopened profile is started.
  return opened.map((id) => (
    <ProfileChat
      key={id}
      activeProfileId={id}
      foreground={id === selected}
      visible={visible && id === selected}
      activity={activity}
      report={report}
    />
  ));
}

function ProfileChat({ activeProfileId, foreground, visible, activity, report }: {
  activeProfileId: string;
  foreground: boolean;
  visible: boolean;
  activity: Record<string, ProfileActivity>;
  report: (profileId: string, state: ProfileActivity) => void;
}) {
  const queryClient = useQueryClient();
  const currentFile = usePlayerStore((s) => s.currentFile);
  const visualEnabled = useAcpSettingsStore((s) => s.visionCapable === true && s.allowVideoClips !== false);
  const canSample = usePlayerStore((s) =>
    !s.isSeeking && !s.replay && (s.status === "Playing" || s.status === "Paused") && s.durationMs > 0,
  );
  const [unread, setUnread] = useState<"新回复" | "回答失败" | null>(null);
  const selectedModel = useAcpSettingsStore((s) => s.modelId);
  const profilesSig = useAcpProfilesStore((s) => profilesSignature(s.profiles));
  // 会话 hint 按 agent 分键：当前 profile 只读自家键。切到 claude/cursor
  // 时 codex 的 hint 原样躺在 "codex" 键里，切回即 resume，谁也不删谁的。
  const savedSession = useAcpSessionStore(
    (s) => s.savedSessions[activeProfileId] ?? null,
  );
  const hasSavedSession = savedSession !== null;
  const clearSavedSessionFor = useAcpSessionStore(
    (s) => s.clearSavedSessionFor,
  );
  const setAcpResponding = useChatUiStore((s) => s.setAcpResponding);

  const statusQuery = useQuery({
    queryKey: acpQueryKeys.status(activeProfileId, profilesSig),
    queryFn: () => {
      const state = useAcpProfilesStore.getState();
      return getAcpStatus(
        profilesHintFromStore(activeProfileId, state.profiles),
      );
    },
    enabled: foreground,
    staleTime: 15_000,
  });

  const idSeq = useState(() => ({ n: 0 }))[0];
  const listKey = useId();
  // 唯一的滚动跟随机制：@yitom/chat-ui ChatMessageList viewport（ChatThread 内）。
  // 底部时新内容自动跟随，上滚即停留；无第二套滚动驱动。历史装载等
  // scope 替换由各入口显式 scrollTo 定位（历史读头、发送滚底）。
  const viewportRef = useRef<HTMLDivElement | null>(null);
  const listRef = useRef<ChatMessageListHandle | null>(null);
  const [viewportEpoch, setViewportEpoch] = useState(0);
  const scrollViewportToBottom = useCallback(() => {
    listRef.current?.scrollToBottom();
  }, []);
  // Remount on an explicit scope replacement so pending scroll frames cancel cleanly.
  const stopChatFollow = useCallback(() => {
    setViewportEpoch((value) => value + 1);
  }, []);
  const composerRef = useRef<AssistantComposerHandle | null>(null);
  // 秒开恢复（第 1 层）：首渲染直接把内存镜像里的 turns 装入 `@yitom/chat-session`，
  // 零网络、无 effect 闪帧（冷启动时镜像为空则先空白，随后 hydrate 从 SQLite 回填
  // reseeding，绝不闪别的世界的旧内容）。只认当前 profile 自家键的快照；对账信息进 restoreRef，
  // 由 sessionSaved 与 resume 尝试做一次新旧会话对账（第 2 层）。
  const [{ session, initialRestore }] = useState(() => {
    const mountProfileId = activeProfileId;
    const restored = readChatRestore(mountProfileId);
    return {
      initialRestore: restored,
      session: createDawnsightChatSession({
        initialProfileId: mountProfileId,
        initialTurns: restored?.turns,
      }),
    };
  });
  const sessionSnapshot = useSyncExternalStore(
    session.subscribe,
    session.getSnapshot,
    session.getSnapshot,
  );
  const activeProfileIdRef = useRef(activeProfileId);
  activeProfileIdRef.current = activeProfileId;
  const activeTurnIdRef = useRef<string | null>(null);
  const storyWriteToolIdsRef = useRef<Set<string>>(new Set());
  const invalidateStoryArchive = useCallback(() => {
    const currentMedia = usePlayerStore.getState().currentFile;
    if (currentMedia) {
      void queryClient.invalidateQueries({
        queryKey: storyArchiveRootKey(currentMedia),
      });
    }
  }, [queryClient]);
  const activeMessages = session.getMessages(activeProfileId);
  const permissionQueue = session.getPermissionQueue(activeProfileId);
  const pendingPermission = permissionQueue[0];

  const [draft, setDraft] = useState(initialRestore?.draft ?? "");
  // 粘贴图片附件：随下一条发送（或排队），发送/建新/切换即清空，不落盘。
  const [attachments, setAttachments] = useState<ChatImageAttachment[]>([]);
  const [watched, setWatched] = useState(false);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);
  const [steeringToken, setSteeringToken] = useState<string | null>(null);
  const [steeringInFlight, setSteeringInFlight] = useState(false);
  const steeringOwner = useRef<string | null>(null);
  const steeringSending = useRef(false);
  const clearSteering = () => {
    steeringOwner.current = null;
    setSteeringToken(null);
  };
  const drainLockRef = useRef(false);
  type PendingTurn = QueuedPrompt & { scope: ReturnType<typeof captureScope> };
  const [promptQueue, setPromptQueue] = useState<PendingTurn[]>([]);
  const promptQueueRef = useRef<PendingTurn[]>([]);
  const [questions, setQuestions] = useState<AcpQuestion[]>([]);
  const dismissQuestion = useCallback((requestId: string) => {
    setQuestions((current) => current.filter((question) => question.requestId !== requestId));
  }, []);
  const onInteraction = useCallback((event: AcpEvent) => {
    if (event.type === "elicitationRequest") {
      setQuestions((current) => current.some((question) => question.requestId === event.requestId)
        ? current
        : [...current, event]);
    } else if (event.type === "elicitationCancelled") {
      dismissQuestion(event.requestId);
    }
  }, [dismissQuestion]);

  const handledProposalIdsRef = useRef<Set<string>>(new Set());
  const proposalTurnByIdRef = useRef<Map<string, string>>(new Map());
  const proposalBindingsRef = useRef<ProposalBindings>(createProposalBindings());

  // 只碰 refs：身份稳定，供批注回调与历史 hook 复用。
  const syncProposalBindings = useCallback(() => {
    proposalBindingsRef.current = {
      handledProposalIds: handledProposalIdsRef.current,
      proposalTurnById: proposalTurnByIdRef.current,
    };
  }, []);
  const seedHandledProposals = useCallback((nextTurns: ChatTurn[]) => {
    const bindings = seedProposalBindingsFromTurns(nextTurns);
    handledProposalIdsRef.current = bindings.handledProposalIds;
    proposalTurnByIdRef.current = bindings.proposalTurnById;
    proposalBindingsRef.current = bindings;
  }, []);
  const [quickNoteOpen, setQuickNoteOpen] = useState(false);
  const turnsRef = useMemo(
    () => ({
      get current(): ChatTurn[] {
        return session.exportTurns(activeProfileIdRef.current);
      },
    }),
    [session],
  );
  const setTurns = useCallback(
    (updater: SetStateAction<ChatTurn[]>) => {
      const profile = activeProfileIdRef.current;
      const next =
        typeof updater === "function"
          ? updater(session.exportTurns(profile))
          : updater;
      session.hydrateTurns(profile, next, { clearNotices: false });
    },
    [session],
  );
  const setNotices = useCallback(
    (updater: SetStateAction<SystemNotice[]>) => {
      const next = typeof updater === "function" ? updater([]) : updater;
      if (next.length === 0) {
        session.clearNotices(activeProfileIdRef.current);
      }
    },
    [session],
  );
  const setPendingPermission = useCallback(
    (value: PendingPermission | null) => {
      if (value === null) {
        session.clearPermission();
      } else {
        session.requestPermission(value, activeProfileIdRef.current);
      }
    },
    [session],
  );
  const draftRef = useRef(draft);
  draftRef.current = draft;

  const available = statusQuery.data?.available ?? false;
  const live = statusQuery.data;
  const sessionActive = Boolean(live?.sessionActive &&
    (live.liveProfileId ?? live.activeProfileId) === activeProfileId &&
    (!live.liveSessionId || !savedSession || live.liveSessionId === savedSession.sessionId));
  const sessionCwd = workspaceCwdFromMedia(currentFile);


  const videoContext = useVideoPromptContext(foreground);
  const {
    handleDraftChange,
    clearTypingAnchor,
    seedAnchorPositionMs,
    focus, restoreFocus, peekFocus,
  } = useTypingPlaybackAnchor(initialRestore?.draftFocus);
  const mediaVersion = usePlayerStore((s) => s.mediaVersion ?? null);
  const delay = usePlayerStore((s) => s.subtitleDelayMs);
  const audioStream = useTrackStore((s) => s.audioStreamIndex);
  const voiceFocus = useRef<QuestionFocus | undefined>(undefined);
  const unbound = Boolean(draft.trim() && !focus);
  const stale = unbound || Boolean(focus && !sameSource(focus, captureFocus()));
  // Check again inside each command. A store change can precede React's render.
  function submissionFocus(recorded?: QuestionFocus) {
    const live = captureFocus();
    const subject = peekFocus() ?? recorded ?? live;
    if (unbound || !sameSource(subject, live) || live.mediaPath !== currentFile) {
      pushSystem("视频或轨道已变化，请确认提问位置");
      return;
    }
    return subject;
  }
  const setDraftEmpty = () => {
    clearTypingAnchor();
    setDraft("");
    setAttachments([]);
  };

  const pushSystem = useCallback(
    (content: string) => {
      session.appendNotice(activeProfileIdRef.current, content);
    },
    [session],
  );

  const syncPromptQueue = (next: PendingTurn[]) => {
    promptQueueRef.current = next;
    setPromptQueue(next);
  };

  // B3 水合：effect 里异步回填（SQLite 主层），首渲染不阻塞。
  // 回调只在面板仍空白时 reseeding（水合回来的是用户还没动过的旧世界），
  // 用户已输入/已有 turns 一律不覆盖；同时补对账基线（冷启动同步路径
  // 建不出基线，新会话落定时靠它清掉旧 turns 防僵尸恢复）；切换 epoch 由 hook 内 seq 守卫。
  const hydrated = useChatStoreHydrate({
    queryClient,
    profileId: activeProfileId,
    sessionId: savedSession?.sessionId ?? null,
    onSnapshotHydrated: (snapshot) => {
      if (
        session.getTurnCount(activeProfileIdRef.current) > 0 ||
        draftRef.current.trim().length > 0
      ) {
        return;
      }
      connection.seedRestoreBaseline(snapshot);
      seedHandledProposals(snapshot.turns);
      session.hydrateTurns(activeProfileIdRef.current, snapshot.turns, {
        clearNotices: false,
      });
      restoreFocus(snapshot.draftFocus);
      setDraft(snapshot.draft);
    },
  });

  // 连接域：connect/close、会话落定对账、新建/切换会话 mutation。
  const connection = useAcpConnection({
    activeProfileId,
    foreground,
    queryClient,
    sessionCwd,
    profilesSig,
    available,
    sessionActive,
    liveSessionId: live?.liveSessionId,
    liveCwd: live?.liveCwd,
    statusLoading: statusQuery.isLoading || !hydrated,
    promptBusy: busy,
    turnsRef,
    idSeq,
    pushSystem,
    setTurns,
    setNotices,
    clearDraft: setDraftEmpty,
    clearPromptQueue: () => syncPromptQueue([]),
    clearProposals: () => {
      handledProposalIdsRef.current.clear();
      proposalTurnByIdRef.current.clear();
      proposalBindingsRef.current = createProposalBindings();
    },
    setPendingPermission,
    onInteraction,
    seedHandledProposals,
    initialRestore,
    stopScroll: stopChatFollow,
  });

  useEffect(() => {
    if (connection.connectionState === "error") {
      session.setConnectionStatus("error");
    } else if (connection.connectionState === "unavailable") {
      session.setConnectionStatus("disconnected");
    } else if (connection.connectionState === "connecting") {
      session.setConnectionStatus("connecting");
    } else if (connection.connectionState === "connected") {
      session.setConnectionStatus("connected");
    }
  }, [connection.connectionState, session]);

  const composerBusy =
    busy || connection.newChatPending || connection.switchingSession;

  // 历史会话域：列表、打开/删除/清理、historyRows。
  const history = useHistoryConversation({
    queryClient,
    sessionCwd,
    activeProfileId,
    sessionActive,
    connected: foreground && connection.connectionState === "connected",
    composerBusy,
    promptBusy: busy,
    newChatPending: connection.newChatPending,
    switchingSession: connection.switchingSession,
    switchSessionAsync: (options) =>
      connection.switchSessionMutation.mutateAsync(options),
    resumeExpectedSessionIdRef: connection.resumeExpectedSessionIdRef,
    resumeNoticePendingRef: connection.resumeNoticePendingRef,
    transcriptLoadSeqRef: connection.transcriptLoadSeqRef,
    idSeq,
    turnListRef: viewportRef,
    pushSystem,
    setTurns,
    setNotices,
    clearDraft: setDraftEmpty,
    clearPromptQueue: () => syncPromptQueue([]),
    setPendingPermission,
    seedHandledProposals,
    setProgress: connection.setProgress,
    setLastSessionResolution: connection.setLastSessionResolution,
    setSessionBanner: connection.setSessionBanner,
    titleOverrides: connection.titleOverrides,
    setTitleOverrides: connection.setTitleOverrides,
    stopScroll: stopChatFollow,
  });

  // 跟随意图同步：挂载首帧按进入时的 stickToEnd 定位一次（恢复跟到底的
  // 回到底部，读历史的不动）；之后只有用户主动上滚（hook 的 isAtBottom
  // 变 false）才关掉 app 的跟随。发送/快捷任务等新消息入口显式置 true
  // 并 scrollToBottom（见 send/selectCompanionTask）。
  const mountFollowRef = useRef<boolean | null>(null);
  if (mountFollowRef.current === null) {
    mountFollowRef.current = history.stickToEnd;
  }
  useEffect(() => {
    if (mountFollowRef.current !== false) {
      const follow = mountFollowRef.current;
      mountFollowRef.current = false;
      if (follow) scrollViewportToBottom();
      return;
    }
    // Viewport's onAtBottomChange now persists the actual reading intent;
    // explicit send/shortcut actions request bottom after the DOM update.
  }, [scrollViewportToBottom]);

  // B3：dawnsight-acp-session（acpSessionStore persist）保留作纯离线备，
  // 以 SQLite 为准，挂载时只清已下线的旧历史键，绝不动会话 hint 备层。
  useEffect(() => {
    try {
      window.localStorage.removeItem("dawnsight-acp-chat-history");
    } catch {
      // 私有模式等极端环境：清不掉也不影响，内存态本来就是空的。
    }
  }, []);

  // turns + 草稿节流落盘（trailing 1.5s）：打字停一下就写内存镜像 + SQLite，
  // 无可存内容（新建对话清空后）则清自家键的快照，避免僵尸恢复。卸载时 flush。
  // 落盘按 profile 分键分槽：快切 profile 时旧世界的 trailing 写照样落回
  // 旧 DB 行，不会被顶掉也不会串键。sessionId 显式传入，与 DB 复合主键对齐。
  const persistTurns = useMemo(
    () => session.exportTurns(activeProfileId),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [session, activeProfileId, sessionSnapshot],
  );

  useEffect(() => {
    if (!hydrated) return;
    const input = {
      profileId: activeProfileId,
      sessionId: savedSession?.sessionId ?? "",
      cwd: sessionCwd ?? null,
      draft,
      draftFocus: focus,
      turns: persistTurns,
    };
    if (isRestorable(input)) {
      schedulePersistChatRestore(input);
    } else {
      scheduleClearChatRestore(activeProfileId, savedSession?.sessionId ?? "");
    }
  }, [hydrated, persistTurns, draft, focus, activeProfileId, sessionCwd, savedSession?.sessionId]);
  const handlePasteImages = (files: File[]) => {
    const { accepted, rejected } = pickAcceptableFiles(files, attachments.length);
    for (const reason of rejected) pushSystem(reason);
    if (accepted.length === 0) return;
    void (async () => {
      const next: ChatImageAttachment[] = [];
      for (const file of accepted) {
        try {
          const dataUrl = await readPastedFile(file);
          if (!dataUrl.startsWith("data:image/")) continue;
          next.push({
            id: pastedImageId(),
            mimeType: file.type.toLowerCase(),
            dataUrl,
          });
        } catch {
          pushSystem(`图片读取失败：${file.name || "未命名文件"}`);
        }
      }
      if (next.length > 0) {
        setAttachments((prev) =>
          [...prev, ...next].slice(0, PASTED_IMAGE_LIMIT),
        );
      }
    })();
  };

  const onDraftChange = (next: string) => {
    if (!unbound || !next.trim()) handleDraftChange(next);
    setDraft(next);
  };

  // A click can precede opening this panel or switching profiles.
  const askAboutRequest = useAskAboutStore((s) => foreground ? s.request : null);
  useEffect(() => {
    if (!askAboutRequest) return;
    if (askAboutRequest.selection) restoreFocus({ ...askAboutRequest.selection, positionMs: askAboutRequest.anchorMs });
    else seedAnchorPositionMs(askAboutRequest.anchorMs);
    handleDraftChange(askAboutRequest.text);
    setDraft(askAboutRequest.text);
    useAskAboutStore.getState().consume();
    useChatUiStore.getState().openChat();
    window.setTimeout(() => composerRef.current?.focusInput(), 0);
    window.setTimeout(() => composerRef.current?.focusInput(), 120);
  }, [askAboutRequest, seedAnchorPositionMs, handleDraftChange, restoreFocus]);

  const activeProfile = statusQuery.data?.profiles.find(
    (profile) => profile.id === activeProfileId,
  );
  const agentLabel = activeProfile?.name ?? "Agent";

  const chatTitle = useMemo(
    () => session.firstUserText(activeProfileId),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [session, activeProfileId, sessionSnapshot],
  );

  // 本框内实际发起过的 Dawnsight 工具调用（按 toolCallId 去重）。
  // 从 ChatSessionStore 派生：换框/新建/载入会自动清零，无需手动维护。
  const dawnsightToolCalls = useMemo(
    () => session.countDawnsightToolCalls(activeProfileId),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [session, activeProfileId, sessionSnapshot],
  );

  useEffect(() => {
    if (!visible) return;
    setAcpResponding(composerBusy);
    return () => setAcpResponding(false);
  }, [visible, composerBusy, setAcpResponding]);

  const attention = Boolean(pendingPermission || questions.length);
  useEffect(() => {
    if (visible && unread) setUnread(null);
    report(activeProfileId,
      attention ? "等待确认" : busy ? "正在回答" : unread && !visible ? unread :
      connection.connectionState === "connected" ? "已连接" :
      connection.connectionState === "connecting" ? "正在连接" : "未连接",
    );
  }, [visible, activeProfileId, attention, busy, unread, connection.connectionState, report]);

  const handleSwitchProfile = (id: string) => {
    if (id !== activeProfileId) useAcpProfilesStore.getState().switchActiveProfileId(id);
  };

  const tryLoadAnnotationProposal = useCallback(async (turnId: string) => {
    if (!sessionCwd) return;
    try {
      const proposal = await loadLatestAnnotationProposal(sessionCwd);
      if (!proposal) return;
      syncProposalBindings();
      if (
        !canAttachProposalToTurn(
          proposal.proposalId,
          turnId,
          proposalBindingsRef.current,
        )
      ) {
        return;
      }
      attachProposalBinding(
        proposal.proposalId,
        turnId,
        proposalBindingsRef.current,
      );
      handledProposalIdsRef.current =
        proposalBindingsRef.current.handledProposalIds;
      proposalTurnByIdRef.current =
        proposalBindingsRef.current.proposalTurnById;
      session.attachAnnotationProposal(turnId, proposal);
    } catch (error) {
      pushSystem(errorMessage(error));
    }
  }, [sessionCwd, session, syncProposalBindings, pushSystem]);

  const clearTurnAnnotation = useCallback((turnId: string) => {
    session.clearAnnotationProposal(turnId);
  }, [session]);

  // 列表回调身份稳定：旧 turn 不在每次 token 更新时跟随重渲染
  //（见 chatStreamingRerender 回归）。
  const handleDismissAnnotation = useCallback(
    (turnId: string) => {
      if (sessionCwd) {
        void dismissAnnotationProposal(sessionCwd).catch((error) => {
          pushSystem(errorMessage(error));
        });
      }
      clearTurnAnnotation(turnId);
    },
    [sessionCwd, pushSystem, clearTurnAnnotation],
  );

  const handleSaveAnnotation = useCallback(
    (turnId: string, proposalId?: string) => {
      session.markAnnotationSaved(turnId, proposalId);
      if (proposalId) {
        syncProposalBindings();
        attachProposalBinding(
          proposalId,
          turnId,
          proposalBindingsRef.current,
        );
        handledProposalIdsRef.current =
          proposalBindingsRef.current.handledProposalIds;
        proposalTurnByIdRef.current =
          proposalBindingsRef.current.proposalTurnById;
      }
      pushSystem("批注已写入笔记库");
    },
    [session, syncProposalBindings, pushSystem],
  );

  useEffect(() => {
    if (!sessionCwd) return;
    const pendingTurnId = session.latestTurnNeedingProposalFetch(activeProfileId);
    if (!pendingTurnId) return;
    void tryLoadAnnotationProposal(pendingTurnId);
  }, [sessionCwd, activeProfileId, session, sessionSnapshot, tryLoadAnnotationProposal]);

  const handleEvent = (
    event: AcpEvent,
    turnId: string,
    level: ThinkingLevel,
  ) => {
    switch (event.type) {
      case "steeringReady":
        if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) {
          steeringOwner.current = event.turnToken;
          setSteeringToken(event.turnToken);
        }
        break;
      case "started":
        // 进度行只有归属者能写：迟到/串台的 started 不许覆盖新一轮的文案。
        if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) {
          connection.setProgress("会话已开始");
        }
        break;
      case "progress":
        if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) {
          connection.setProgress(event.message);
        }
        break;
      case "providerNotice":
        if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) {
          const message = event.kind === "quota" ? "Agent 提示额度受限，请查看用量" : "Agent 正在重试请求…";
          connection.setProgress(message);
          if (event.kind === "quota") pushSystem(message);
        }
        break;
      case "elicitationRequest":
      case "elicitationCancelled":
        if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) onInteraction(event);
        break;
      case "permissionRequest":
        if (activeTurnIdRef.current === turnId) {
          session.requestPermission(event, activeProfileIdRef.current);
        }
        break;
      case "permissionResolved":
        // Automatic decisions don't identify or supersede a queued user request.
        // auto 决议是系统代批，没有用户动作，静默即可；
        // 只有用户真正批准/拒绝时才值得一条系统提示。
        if (event.decision === "auto" || event.decision === "cancelled") break;
        if (level !== "hidden") {
          pushSystem(`权限：${event.decision}`);
        }
        break;
      case "sessionSaved":
        connection.handleSessionSaved(event);
        break;
      case "finished":
      case "failed":
      case "agentRevision":
      case "turnSpend":
      case "agentMessage":
      case "agentThought":
      case "toolCall":
      case "toolCallUpdate":
      case "plan": {
        const { fetchProposal } = session.ingestAcpEvent(turnId, event, level);
        if (fetchProposal) {
          void tryLoadAnnotationProposal(turnId);
        }
        if (event.type === "toolCall" && isStoryWriteToolTitle(event.title)) {
          if (event.status === "completed") {
            invalidateStoryArchive();
          } else {
            storyWriteToolIdsRef.current.add(event.toolCallId);
          }
        } else if (
          event.type === "toolCallUpdate" &&
          storyWriteToolIdsRef.current.has(event.toolCallId) &&
          (event.status === "completed" ||
            event.status === "failed" ||
            event.status === "cancelled")
        ) {
          storyWriteToolIdsRef.current.delete(event.toolCallId);
          if (event.status === "completed") {
            invalidateStoryArchive();
          }
        }
        if (event.type === "finished" || event.type === "failed") {
          if (activeTurnIdRef.current === turnId)
            setUnread(event.type === "finished" ? "新回复" : "回答失败");
          // 气泡更新上面已做；清行 + seal 只有归属者能做，且只做一次。
          // 迟到的 finished 不许清掉新一轮的行，finished 之后的迟到
          // progress 会被 seal 挡掉（“回答结束还在发送”的根因）。
          if (acceptsProgressEvent(connection.progressOwnerRef.current, turnId)) {
            clearSteering();
            connection.progressOwnerRef.current = sealProgressOwner(
              connection.progressOwnerRef.current,
              turnId,
            );
            connection.setProgress(null);
          }
          storyWriteToolIdsRef.current.clear();
          void queryClient.invalidateQueries({ queryKey: ["acp-status", activeProfileId] });
          invalidateStoryArchive();
        }
        break;
      }
    }
  };

  type ActiveTurnTarget = {
    profileId: string;
    turnId: string;
    text: string;
    taskId?: AcpTaskId;
    frozenContext: ReturnType<typeof buildAnchoredVideoPromptContext>;
    promptImages: PromptImageInput[];
    savedSessionHint: ReturnType<
      ReturnType<typeof useAcpSessionStore.getState>["savedSessionFor"]
    >;
    clientSettings: ReturnType<typeof clientSettingsFromStore>;
    profilesHint: ReturnType<typeof profilesHintFromStore>;
    thinkingLevel: ThinkingLevel;
    streamBuffer: ReturnType<typeof createTextStreamBuffer>;
  };

  const settleTurn = () => {
    activeTurnIdRef.current = null;
    busyRef.current = false;
    clearSteering();
    drainLockRef.current = false;
    setBusy(false);
    session.clearPermission();
    setQuestions([]);
    connection.setProgress(null);
    connection.progressOwnerRef.current = null;
    storyWriteToolIdsRef.current.clear();
    void queryClient.invalidateQueries({ queryKey: ["acp-status", activeProfileId] });
    invalidateStoryArchive();
    window.setTimeout(() => composerRef.current?.focusInput(), 0);
    window.setTimeout(() => composerRef.current?.focusInput(), 120);
  };

  // A queue item can run after another profile becomes visible. Keep its
  // model, permissions, subtitle track and playback anchor from submission.
  function captureScope(subject: QuestionFocus) {
    const settings = useAcpSettingsStore.getState();
    return {
      media: subject.mediaPath,
      version: subject.mediaVersion,
      clientSettings: clientSettingsFromStore(settings),
      profilesHint: profilesHintFromStore(activeProfileId, useAcpProfilesStore.getState().profiles),
      thinkingLevel: settings.thinkingLevel,
      frozenContext: buildAnchoredVideoPromptContext({
        base: videoContext,
        focus: subject,
        durationMs: usePlayerStore.getState().durationMs,
      }),
    };
  }

  function queuedTurn(text: string, subject: QuestionFocus, images: ChatImageAttachment[]): PendingTurn {
    return {
      ...createQueuedPrompt(text, subject.positionMs, undefined, images),
      scope: captureScope(subject),
    };
  }

  const launchTurn = ({
    text,
    images,
    scope,
    recording,
    taskId,
    visualRevision,
    visualRecall,
  }: {
    text: string;
    images: ChatImageAttachment[];
    scope: ReturnType<typeof captureScope>;
    recording?: { data: string; sessionId: string; modelId: string | null };
    taskId?: AcpTaskId;
    visualRevision?: number;
    visualRecall?: boolean;
  }) => {
    let preparedTurnId: string | null = null;
    void session.turnController
      .send<ActiveTurnTarget, unknown>({
        prepare: () => {
          busyRef.current = true;
          setBusy(true);
          clearSteering();
          setQuestions([]);
          connection.setProgress(null);
          session.clearPermission();

          const { frozenContext, thinkingLevel: level } = scope;
          const evidenceMediaPath = localEvidenceSource(frozenContext?.mediaPath);
          const profileId = activeProfileId;
          const turnId = session.beginTurn(profileId, {
            text: recording ? (text ? "语音消息 · " + text : "语音消息") : text,
            images,
            anchorMs: frozenContext?.positionMs ?? undefined,
            shortcutTaskId: taskId,
            evidenceMediaPath,
            evidenceMediaVersion: frozenContext?.mediaVersion,
            thinkingLevel: level,
            idSeq,
          });
          preparedTurnId = turnId;
          activeTurnIdRef.current = turnId;
          // 本轮拥有进度行：此后的 started/progress/finished 才配写行清行。
          connection.progressOwnerRef.current = claimProgressOwner(turnId);

          const streamBuffer = createTextStreamBuffer((event) =>
            handleEvent(event, turnId, level),
          );
          const promptImages: PromptImageInput[] = images.flatMap((image) => {
            const input = toPromptImageInput(image);
            return input ? [input] : [];
          });

          return {
            profileId,
            turnId,
            text: recording && !text ? "请听录音并回复。" : text,
            taskId,
            frozenContext,
            promptImages,
            savedSessionHint: useAcpSessionStore
              .getState()
              .savedSessionFor(profileId),
            clientSettings: scope.clientSettings,
            profilesHint: scope.profilesHint,
            thinkingLevel: level,
            streamBuffer,
          };
        },
        isCurrent: (target) =>
          activeProfileIdRef.current === target.profileId &&
          activeTurnIdRef.current === target.turnId,
        execute: async (target) => {
          try {
            return await acpPrompt(target.text, target.streamBuffer.push, {
              profileId: target.profileId,
              cwd: sessionCwd,
              context: target.frozenContext,
              images: target.promptImages,
              recording,
              visualRevision,
              visualRecall,
              savedSession: target.savedSessionHint,
              clientSettings: target.clientSettings,
              taskId: target.taskId,
              profiles: target.profilesHint,
            });
          } finally {
            target.streamBuffer.close();
          }
        },
        onResult: () => {
          settleTurn();
        },
        onError: (target, error) => {
          if (target) {
            setUnread("回答失败");
            target.streamBuffer.close();
            const message = errorMessage(error);
            const code =
              typeof error === "object" && error && "code" in error
                ? String((error as { code: string }).code)
                : "Error";
            session.ingestAcpEvent(
              target.turnId,
              { type: "failed", code, message },
              target.thinkingLevel,
            );
          }
          settleTurn();
        },
        onBusy: () => {
          drainLockRef.current = false;
        },
      })
      .then((ran) => {
        if (
          !ran &&
          preparedTurnId !== null &&
          activeTurnIdRef.current === preparedTurnId
        ) {
          settleTurn();
        }
      });
  };

  const selectCompanionTask = (taskId: CompanionTaskId) => {
    if (
      !currentFile ||
      !available ||
      connection.connectionState !== "connected" ||
      composerBusy ||
      busyRef.current
    ) {
      return;
    }

    const subject = captureFocus("manual");
    history.setStickToEnd(true);
    scrollViewportToBottom();
    launchTurn({
      text: COMPANION_TASK_LABELS[taskId],
      taskId,
      scope: captureScope(subject),
      images: [],
    });
  };

  const onAssistantAction = useCallback(
    (action: AssistantAction, source?: ChatTurn) => {
      const live = usePlayerStore.getState();
      if (source && !matchesTurn(source)) {
        pushSystem("请先打开提问时的原视频");
        return;
      }
      void handleAssistantAction(action, {
        mediaPath: live.currentFile,
        currentTimeMs: source?.anchorMs ?? captureFocus().positionMs,
        busy: composerBusy,
        seek: (positionMs) => usePlayerStore.getState().seek(positionMs),
        askAbout: (anchorMs, prompt) =>
          useAskAboutStore.getState().askAbout(anchorMs, prompt, captureFocus("selection")),
        saveNote: async ({ mediaPath, positionMs, body }) => {
          await createNote({
            mediaPath,
            positionMs,
            body,
            includeQuotes: false,
          });
          await queryClient.invalidateQueries({
            queryKey: notesKey(mediaPath),
          });
        },
        notify: pushSystem,
      });
    },
    [composerBusy, queryClient, pushSystem],
  );

  const launchNextQueuedPrompt = () => {
    if (
      drainLockRef.current ||
      busyRef.current ||
      connection.newChatPending
    ) {
      return;
    }
    if (!available || connection.connectionState !== "connected") return;
    const { next, rest } = dequeuePrompt(promptQueueRef.current);
    if (!next || next.scope.media !== currentFile || next.scope.version !== mediaVersion) return;
    drainLockRef.current = true;
    busyRef.current = true;
    syncPromptQueue(rest);
    launchTurn({
      text: next.text,
      scope: next.scope,
      images: next.images ?? [],
    });
  };

  useEffect(() => {
    if (busy || composerBusy || attention) return;
    if (!available || connection.connectionState !== "connected") return;
    if (promptQueue.length === 0) return;
    launchNextQueuedPrompt();
  }, [
    currentFile,
    mediaVersion,
    available,
    busy,
    composerBusy,
    attention,
    connection.connectionState,
    promptQueue,
  ]);

  const sendWithText = (text: string, images: ChatImageAttachment[]) => {
    if (
      (!text && images.length === 0) ||
      !available ||
      connection.connectionState !== "connected"
    ) {
      return;
    }
    const subject = submissionFocus();
    if (!subject) return;
    clearTypingAnchor();
    history.setStickToEnd(true);
    scrollViewportToBottom();
    if (busy || busyRef.current || pendingPermission) {
      syncPromptQueue(
        enqueuePrompt(
          promptQueueRef.current,
          queuedTurn(text, subject, images),
        ),
      );
      setDraft("");
      setAttachments([]);
      return;
    }
    setDraft("");
    setAttachments([]);
    launchTurn({ text, scope: captureScope(subject), images });
  };

  const visualReady = !stale && visualEnabled && canSample && available &&
    connection.connectionState === "connected" && !composerBusy &&
    !attachments.length && !promptQueue.length && !pendingPermission;
  const sendVisual = (recall = false) => {
    const player = usePlayerStore.getState();
    if (!visualReady || busyRef.current || promptQueueRef.current.length || player.isSeeking || player.replay ||
        player.currentFile !== videoContext?.mediaPath || !localEvidenceSource(player.currentFile)) {
      return;
    }
    const subject = submissionFocus();
    if (!subject) return;
    const text = draft.trim() || (recall
      ? "较早和刚才的画面有哪些相似和不同？哪些细节可以核对？"
      : "刚才画面里发生了什么？请结合动作和细节，区分看到的变化与推测。");
    clearTypingAnchor();
    history.setStickToEnd(true);
    scrollViewportToBottom();
    setDraft("");
    launchTurn({
      text, images: [], scope: captureScope(subject), visualRevision: player.revision,
      visualRecall: recall,
    });
  };

  const send = () => {
    sendWithText(draft.trim(), attachments);
  };

  const steer = async () => {
    const original = draft;
    const text = original.trim();
    const token = steeringOwner.current;
    if (!token || !busyRef.current || !text || attachments.length || pendingPermission
        || questions.length || steeringSending.current || connection.connectionState !== "connected") return;
    steeringSending.current = true;
    setSteeringInFlight(true);
    try {
      await acpSteer(token, text, activeProfileId);
      if (steeringOwner.current === token) {
        if (draftRef.current === original) clearTypingAnchor();
        setDraft((latest) => latest === original ? "" : latest);
        pushSystem("已发送纠偏，当前回合继续运行");
      }
    } catch (error) {
      if (steeringOwner.current === token) pushSystem(errorMessage(error));
    } finally {
      steeringSending.current = false;
      setSteeringInFlight(false);
    }
  };

  const bargeIn = () => {
    const text = draft.trim();
    const images = attachments;
    if (
      (!text && images.length === 0) ||
      !available ||
      connection.connectionState !== "connected"
    ) {
      return;
    }
    if (!(busy || busyRef.current)) {
      send();
      return;
    }
    const subject = submissionFocus();
    if (!subject) return;
    clearTypingAnchor();
    syncPromptQueue(
      bargeInPrompt(
        promptQueueRef.current,
        queuedTurn(text, subject, images),
      ),
    );
    setDraft("");
    setAttachments([]);
    session.cancelActiveTurn(activeProfileId);
    void session.turnController.cancel({
      prepare: () => ({
        profileId: activeProfileIdRef.current,
        turnId: activeTurnIdRef.current,
      }),
      isCurrent: (target) =>
        activeProfileIdRef.current === target.profileId &&
        activeTurnIdRef.current === target.turnId,
      execute: () => acpCancel(activeProfileId),
      onResult: () => {},
      onError: () => {},
    });
  };

  const cancelCurrentTurn = () => {
    const queued = promptQueueRef.current.length;
    // 取消要经过后端（等在跑的工具返回＋最多 8 秒优雅期），先给即时反馈，
    // 否则这段时间 UI 没有任何变化，看起来像"取消没传达过去"。
    connection.setProgress("正在取消…");
    session.cancelActiveTurn(activeProfileId);
    void session.turnController.cancel({
      prepare: () => ({
        profileId: activeProfileIdRef.current,
        turnId: activeTurnIdRef.current,
      }),
      isCurrent: (target) =>
        activeProfileIdRef.current === target.profileId &&
        activeTurnIdRef.current === target.turnId,
      execute: () => acpCancel(activeProfileId),
      onResult: () => {},
      onError: () => {},
    });
    if (queued > 0) {
      pushSystem(`已取消当前回合，将继续发送排队中的 ${queued} 条`);
    }
  };

  // F2:新建对话必转后端新 session。以前空白框 + 活会话时直接 return，
  // 用户以为开了新的，下一问续的还是旧线程的隐藏上下文。
  const startNewChat = () => {
    if (busy || connection.newChatPending) return;
    history.setStickToEnd(false);
    stopChatFollow();
    if (!available) {
      session.clearProfileThread(activeProfileId);
      connection.setSessionBanner(null);
      setDraftEmpty();
      connection.setProgress(null);
      connection.progressOwnerRef.current = null;
      session.clearPermission();
      syncPromptQueue([]);
      // 后端不可用只清当前 agent 自家键，别家的续聊不受影响。
      // 内存清完后 void 删 DB hint（失败留队重试，内存保留）。
      clearSavedSessionFor(activeProfileId);
      clearPersistedSessionHintFor(activeProfileId);
      return;
    }
    syncPromptQueue([]);
    // mutate 级 onSuccess 与 mutation 级 onSuccess 都会触发（先后来后），
    // 这里只补原来 onSuccess 里的关历史面板逻辑，连接态逻辑仍在 hook 内。
    connection.newChatMutation.mutate(undefined, {
      onSuccess: (_data, options) => {
        if (!options?.preserveTurns) {
          history.handleHistoryOpenChange(false);
        }
      },
    });
  };

  // 成功信息移到对话详情，恢复异常仍直接显示。
  const resolution = connection.lastSessionResolution?.outcome;
  const resumeFailed = resolution && resolution !== "resumed" && resolution !== "fresh";
  const connected = connection.connectionState === "connected";
  const sessionInfo = connected
    ? [
        sessionCwd && `工作目录：${sessionCwd}`,
        dawnsightToolCalls > 0 && `Dawnsight 工具已调用 ${dawnsightToolCalls} 次`,
      ].filter(Boolean).join(" · ")
    : null;
  const sessionBanner = resumeFailed
    ? null
    : connection.sessionBanner ?? (connected && resolution === "resumed" ? "已恢复上次对话记忆" : null);

  const statusLine = statusQuery.isLoading || connection.connectionState === "connecting"
    ? null
    : promptQueue.length > 0
      ? busy
        ? `回合进行中…（已排队 ${promptQueue.length} 条）`
        : promptQueue[0]?.scope.media !== currentFile || promptQueue[0]?.scope.version !== mediaVersion
          ? "排队已暂停，请回到原视频或移除排队消息"
          : `排队 ${promptQueue.length} 条，即将发送…`
      : connected
        ? null
        : hasSavedSession
          ? "已记住该对话的 AI 记忆，下次连接将自动尝试恢复"
          : (statusQuery.data?.message ?? null);

  // `@yitom/chat-ui` `ChatMessageList` 业务槽：身份稳定的回调 + 纯渲染分支。slots 在输入/
  // 流式期间保持同一引用，避免旧 turn 跟随每次 token 更新重渲染
  //（见 chatStreamingRerender 回归）。
  const setStickToEnd = history.setStickToEnd;
  const handleScrollSnapshot = useCallback(
    (_threadId: string, snapshot: ChatScrollSnapshot) => {
      setStickToEnd((prev) => (prev === snapshot.pinned ? prev : snapshot.pinned));
    },
    [setStickToEnd],
  );
  const initialScroll = useMemo<ChatScrollSnapshot | undefined>(
    () =>
      history.stickToEnd
        ? undefined
        : { scrollTop: 0, pinned: false, windowStart: 0, windowCount: 300 },
    [history.stickToEnd],
  );

  const slots = useMemo<ChatBusinessSlots>(
    () => ({
      resolveMessageTurn: (messageId: string) =>
        session.getTurnForMessage(messageId),
      resolveTurn: (turnId: string) => session.getTurnById(turnId),
      renderMarkdown: (markdown: string, opts?: { streaming?: boolean }) => (
        <ChatMarkdownLazy content={markdown} streaming={opts?.streaming} />
      ),
      normalizeAnswer: normalizeChatAnswer,
      renderStructuredAnswer: (turn: ChatTurn, answer: string) => {
        const evidence = parseChapterEvidence(answer);
        return evidence ? (
          <Suspense fallback={<p className="text-xs text-muted-foreground">正在加载章节证据…</p>}>
            <ChapterEvidenceCard id={turn.id} evidence={evidence} source={turn.evidenceMediaPath} version={turn.evidenceMediaVersion} />
          </Suspense>
        ) : null;
      },
      onTurnAction: (action: AssistantAction, source?: ChatTurn) => {
        if (source) onAssistantAction(action, source);
        else pushSystem("无法确认原视频");
      },
      renderAnnotationProposal: (turn: ChatTurn) =>
        turn.annotationProposal && sessionCwd ? (
          <AnnotationProposalCard
            className="mt-2"
            proposal={turn.annotationProposal}
            workspace={sessionCwd}
            onDismiss={() => handleDismissAnnotation(turn.id)}
            onSaved={() =>
              handleSaveAnnotation(turn.id, turn.annotationProposal?.proposalId)
            }
          />
        ) : null,
      renderAnchorChip: (anchorMs: number, turn: ChatTurn) => (
        <ContextView
          anchorMs={anchorMs}
          label={formatTime(anchorMs)}
          onSeek={(ms) => {
            if (matchesTurn(turn)) void usePlayerStore.getState().seek(ms);
            else pushSystem("请先打开提问时的原视频");
          }}
        />
      ),
      renderMessageFooterExtra: (turn: ChatTurn) => (
        <>
          {turn.replay && <ReplayAnswer replay={turn.replay} />}
          <SaveAnswerNote turn={turn} />
        </>
      ),
    }),
    [
      session,
      onAssistantAction,
      pushSystem,
      sessionCwd,
      handleDismissAnnotation,
      handleSaveAnnotation,
    ],
  );

  if (!foreground) return null;

  // The first status arrives before session/open returns its model list.
  // Do not launch a second discovery process while that list is on the way.
  // Standalone settings and chapter discovery remain independent.
  const waitingForSessionOptions = available && !live?.sessionActive &&
    connection.connectionState !== "error" && connection.connectionState !== "unavailable";
  const liveModel = live?.sessionModelOptions?.currentModelId ?? null;
  const nativeAudio = Boolean(sessionActive && live?.audioPrompts && live.liveSessionId
    && (!selectedModel || selectedModel === liveModel) && !attention);
  const sendAudio = (data: string) => {
    if (!visible || !nativeAudio || !live?.liveSessionId || composerBusy || busyRef.current ||
        attachments.length || promptQueueRef.current.length || connection.connectionState !== "connected" ||
        useAcpProfilesStore.getState().activeProfileId !== activeProfileId) return;
    const subject = submissionFocus(voiceFocus.current);
    if (!subject) return;
    clearTypingAnchor();
    history.setStickToEnd(true);
    scrollViewportToBottom();
    setDraft("");
    launchTurn({
      text: draft.trim(),
      scope: captureScope(subject),
      images: [],
      recording: { data, sessionId: live.liveSessionId, modelId: liveModel },
    });
  };

  const welcomeTitle = currentFile ? "想问哪一段？" : "开始对话";
  const welcomeNode = (
    <>
      <ChatEmptyState
        className="my-auto max-workspace:hidden @max-[340px]/chat-dock:hidden"
        title={welcomeTitle}
        description={currentFile ? "可以从文稿选一句提问，也可以直接输入问题。" : "打开视频后，还可以结合字幕提问。"}
      />
      <p className="my-auto text-center text-sm text-muted-foreground workspace:@[340px]/chat-dock:hidden">
        {welcomeTitle}
      </p>
    </>
  );

  const bannerNode = resumeFailed && connection.sessionBanner ? (
    <p className="px-3 pb-1 pt-3 text-center text-[11px] text-muted-foreground">
      {connection.sessionBanner}
    </p>
  ) : null;

  const composerNode = (
    <div className="flex min-w-0 flex-col gap-2">
      {questions.map((question) => (
        <AcpQuestionCard profileId={activeProfileId} key={question.requestId} question={question} onDone={dismissQuestion} />
      ))}
      {pendingPermission ? (
        <PermissionPrompt
          profileId={activeProfileId}
          queue={permissionQueue}
          onDone={session.clearPermission}
        />
      ) : null}
      {/* 连接中只由输入框占位符说明，避免与表头状态点重复。 */}
      {connection.progress && connection.connectionState !== "connecting" ? (
        <p className="px-1 text-[11px] text-muted-foreground">
          {connection.progress}
        </p>
      ) : null}
      {(draft.trim() || focus) && (currentFile || stale) ? (
        <div className="flex items-center gap-2 px-2 text-xs text-muted-foreground">
          <span className="min-w-0 truncate" title={focus?.mediaPath ?? undefined}>
            {unbound ? "旧草稿没有记录来源" : stale ? "原视频或轨道已变化" : "提问位置"}
            {focus && ` · ${formatTime(focus.positionMs)}`}
          </span>
          <Button type="button" variant="ghost" size="sm" className="h-7 shrink-0 text-xs"
            onClick={() => restoreFocus(captureFocus("manual"))}>
            {stale ? "改问当前内容" : "使用当前进度"}
          </Button>
        </div>
      ) : null}
      <VoiceComposer
        sendDisabled={stale}
        onRecordingStart={() => { voiceFocus.current = captureFocus("voice"); }}
        onDictation={(text) => {
          if (!unbound) restoreFocus(peekFocus() ?? voiceFocus.current);
          setDraft(text);
        }}
        active={visible}
        visual={visualEnabled && localEvidenceSource(videoContext?.mediaPath)
          ? { ready: visualReady, onSend: sendVisual }
          : undefined}
        scopeKey={JSON.stringify([activeProfileId, live?.liveSessionId, savedSession?.sessionId, currentFile, mediaVersion, delay, audioStream, videoContext?.subtitleChoiceId, selectedModel, liveModel, viewportEpoch])}
        nativeAudio={nativeAudio}
        onSendAudio={sendAudio}
        ref={composerRef}
        value={draft}
        disabled={!available || connection.connectionState !== "connected"}
        busy={composerBusy}
        placeholder={
          !available
            ? "请在「更多」中配置 Agent"
            : connection.newChatPending || connection.connectionState === "connecting"
              ? "正在连接 Agent…"
              : connection.connectionState === "error"
                ? "连接失败，请点击上方「重连」"
                : connection.connectionState === "idle"
                  ? "未连接，点上方「重连」"
                  : "输入问题，Shift+Enter 换行"
        }
        onChange={onDraftChange}
        queue={promptQueue}
        onSend={send}
        onBargeIn={bargeIn}
        onSteer={!stale && busy && steeringToken && !pendingPermission && !questions.length ? () => void steer() : undefined}
        steeringPending={steeringInFlight}
        onCancel={cancelCurrentTurn}
        onRemoveQueued={(id) => {
          syncPromptQueue(removeQueuedPrompt(promptQueueRef.current, id));
        }}
        onClearQueue={() => syncPromptQueue([])}
        attachments={attachments}
        onPasteImages={handlePasteImages}
        onRemoveAttachment={(id) =>
          setAttachments((prev) => prev.filter((item) => item.id !== id))
        }
        controls={
          <ComposerModelControls
            status={statusQuery.data}
            busy={composerBusy || waitingForSessionOptions}
            sessionConnected={connection.connectionState === "connected"}
          />
        }
      />
    </div>
  );

  if (watched) {
    return (
      <WatchedChat
        key={JSON.stringify([currentFile, activeProfileId, videoContext?.subtitleChoiceId])}
        mediaPath={currentFile}
        subtitleChoiceId={videoContext?.subtitleChoiceId}
        onExit={() => setWatched(false)}
      />
    );
  }

  const renderChatHeader =
    (companionTrigger: ReactNode) => (
      <div className="sticky top-0 z-20 shrink-0 bg-card">
        <ChatColumn className="shrink-0 bg-card">
          <ChatToolbar
            agentLabel={agentLabel}
            chatTitle={chatTitle}
            sessionInfo={sessionInfo}
            sessionBanner={sessionBanner}
            companionTrigger={companionTrigger}
            renderSettings={(onClose) => (
              <AgentSettingsPanel
                status={statusQuery.data}
                busy={composerBusy || waitingForSessionOptions}
                sessionConnected={connected}
                sessionCwd={sessionCwd}
                onClose={onClose}
              />
            )}
            connectionState={connection.connectionState}
            profiles={statusQuery.data?.profiles}
            activeProfileId={activeProfileId}
            activity={activity}
            onSwitchProfile={handleSwitchProfile}
            statusLine={statusLine}
            statusError={
              statusQuery.isError ? errorMessage(statusQuery.error) : null
            }
            loading={statusQuery.isLoading}
            busy={composerBusy}
            quotaBadge={
              connected &&
              savedSession?.profileId === activeProfileId ? (
                <AcpQuotaBadge
                  profileId={activeProfileId}
                  sessionId={savedSession.sessionId}
                  busy={composerBusy}
                />
              ) : null
            }
            historyCount={history.historyRows.length}
            onNewChat={startNewChat}
            onWatchedChat={currentFile && !/^https?:\/\//i.test(currentFile)
              ? () => setWatched(true) : undefined}
            onOpenHistory={() => {
              setQuickNoteOpen(false);
              history.handleHistoryOpenChange(!history.historyOpen);
            }}
            quickNoteDisabled={!currentFile}
            quickNoteOpen={quickNoteOpen}
            onQuickNoteOpenChange={(open) => {
              if (open) history.handleHistoryOpenChange(false);
              setQuickNoteOpen(open);
            }}
            onQuickNoteSaved={() => pushSystem("批注已保存")}
            onReconnect={connection.handleReconnect}
          />
          <ChatHistorySheet
            open={history.historyOpen}
            rows={history.historyRows}
            activeSessionId={savedSession?.sessionId ?? null}
            switchBlocked={history.historySwitchBlocked}
            loading={history.sessionListLoading}
            onRefresh={() =>
              void queryClient.invalidateQueries({
                queryKey: acpQueryKeys.sessionList(
                  activeProfileId,
                  sessionCwd ?? null,
                ),
              })
            }
            onClose={() => history.handleHistoryOpenChange(false)}
            onSelect={(sessionId) => void history.loadConversation(sessionId)}
            onDelete={(sessionId) => void history.deleteHistoryConversation(sessionId)}
            onPurgeEmpty={() => void history.purgeEmptyConversations()}
          />
        </ChatColumn>
      </div>
    );

  return (
    <ChatShell data-chat-shell={listKey}>
      <CompanionHeaderPanel
        renderHeader={renderChatHeader}
        onSelectTask={selectCompanionTask}
        onAssistantAction={onAssistantAction}
        quickActionsDisabled={!currentFile || !available || !connected || composerBusy}
      />

      <div
        id="companion-panel-watch-feed-chat"
        role="region"
        aria-label="观剧流对话"
        className="flex min-h-72 flex-1 flex-col max-workspace:min-h-56"
      >
        <ChatThread
          key={JSON.stringify([activeProfileId, sessionCwd, viewportEpoch])}
          threadId={`${listKey}:${activeProfileId}:${viewportEpoch}`}
          messages={activeMessages}
          streamingSpend={busy ? persistTurns[persistTurns.length - 1]?.spend : undefined}
          prompting={busy}
          listRef={listRef}
          viewportRef={viewportRef}
          initialScroll={initialScroll}
          onScrollSnapshot={handleScrollSnapshot}
          composer={composerNode}
          welcome={welcomeNode}
          sessionBanner={bannerNode}
          components={slots}
        />
      </div>
    </ChatShell>
  );
}
