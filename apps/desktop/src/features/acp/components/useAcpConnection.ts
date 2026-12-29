import {
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import { useMutation, type QueryClient } from "@tanstack/react-query";

import { errorMessage } from "@/lib/format";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import {
  clientSettingsFromStore,
  useAcpSettingsStore,
} from "@dawnsight/chat-ui/acpSettingsStore";
import { useAcpSessionStore } from "@dawnsight/chat-ui/acpSessionStore";
import { syncTurnIdSeq, type SystemNotice } from "@dawnsight/chat-ui/chatTurns";
import { resumeOutcomeNotice } from "@dawnsight/chat-ui/conversationContext";
import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";

import { acpConnect, acpNewChat, acpSwitchSession } from "../api";
import type {
  AcpConnectionState,
  AcpEvent,
  ChatTurn,
  PendingPermission,
  ResumeOutcome,
  SavedSessionHint,
} from "../types";
import {
  clearPersistedSessionHintFor,
  persistSessionHintFor,
  type ChatRestoreSnapshot,
} from "../chatRestore";
import { mapLoadedTranscript } from "../conversationTranscript";
import { claimProgressOwner, type ProgressOwner } from "../progressOwner";
import { fetchAgentTranscript } from "../queries";

/** 原 AcpPanel 内的首句标题 helper：本轮见过的用户首句覆盖原生垃圾标题。 */
export function firstUserTextOf(turns: ChatTurn[]): string | null {
  const text = turns
    .find((turn) => turn.userText.trim())
    ?.userText.trim()
    .slice(0, 64);
  return text || null;
}

export type UseAcpConnectionInput = {
  queryClient: QueryClient;
  activeProfileId: string;
  foreground: boolean;
  sessionCwd: string | undefined;
  profilesSig: string;
  available: boolean;
  sessionActive: boolean;
  liveSessionId?: string | null;
  liveCwd?: string | null;
  statusLoading: boolean;
  promptBusy: boolean;
  turnsRef: { current: ChatTurn[] };
  idSeq: { n: number };
  pushSystem: (content: string) => void;
  setTurns: Dispatch<SetStateAction<ChatTurn[]>>;
  setNotices: Dispatch<SetStateAction<SystemNotice[]>>;
  clearDraft: () => void;
  clearPromptQueue: () => void;
  clearProposals: () => void;
  setPendingPermission: (value: PendingPermission | null) => void;
  onInteraction?: (event: AcpEvent) => void;
  seedHandledProposals: (turns: ChatTurn[]) => void;
  initialRestore: ChatRestoreSnapshot | null;
  /** F2：scope 替换（resume 错位清 turns）前停滚动跟随。 */
  stopScroll: () => void;
};

/**
 * 连接域（零行为搬运，原 AcpPanel 内逻辑）：连接态/对账 ref/切换 epoch、
 * handleSessionSaved、新建/切换会话 mutation、connectKey + 两 connect effect。
 */
export function useAcpConnection(input: UseAcpConnectionInput) {
  const {
    queryClient,
    activeProfileId,
    foreground,
    sessionCwd,
    profilesSig,
    available,
    sessionActive,
    liveSessionId,
    liveCwd,
    statusLoading,
    promptBusy,
    turnsRef,
    idSeq,
    pushSystem,
    setTurns,
    setNotices,
    clearDraft,
    clearPromptQueue,
    clearProposals,
    setPendingPermission,
    onInteraction,
    seedHandledProposals,
    initialRestore,
    stopScroll,
  } = input;

  const setSavedSessionFor = useAcpSessionStore((s) => s.setSavedSessionFor);
  const clearSavedSessionFor = useAcpSessionStore(
    (s) => s.clearSavedSessionFor,
  );

  const [connectionState, setConnectionState] =
    useState<AcpConnectionState>("idle");
  const [connectAttempt, setConnectAttempt] = useState(0);
  const attached = useRef<{ key: string; observed: boolean } | null>(null);
  const generation = useRef(0);
  const confirmedScope = useRef<string | null>(null);
  const [progress, setProgress] = useState<string | null>(null);
  const [lastSessionResolution, setLastSessionResolution] = useState<{
    outcome: ResumeOutcome | "fresh";
    sessionId: string;
  } | null>(null);
  const [sessionBanner, setSessionBanner] = useState<string | null>(null);
  const [titleOverrides, setTitleOverrides] = useState<Record<string, string>>(
    {},
  );
  const resumeExpectedSessionIdRef = useRef<string | null>(null);
  const resumeNoticePendingRef = useRef(false);
  const progressOwnerRef = useRef<ProgressOwner>(null);
  const transcriptLoadSeqRef = useRef(0);
  // 秒开恢复的对账基线：尝试恢复的正是摆出来的那个旧会话、且用户还没
  // 说过话，后端却落了另一个新会话 → 清掉缓存，不把旧线程盖在新会话上。
  // 基线来自挂载同步快照（initialRestore）或切换 effect；B3 冷启动内存为
  // 空时由 hydrate 回填经 seedRestoreBaseline 补记一次。
  const restoreRef = useRef<{
    sessionId: string | null;
    turnCount: number;
  } | null>(
    initialRestore
      ? {
          sessionId:
            useAcpSessionStore.getState().savedSessionFor(initialRestore.profileId)
              ?.sessionId ?? null,
          turnCount: initialRestore.turns.length,
        }
      : null,
  );
  const resumeAttemptedRef = useRef<SavedSessionHint | null>(null);
  // 切换/新建失败时回填用的旧 hint：mutation 内先清后调，失败即丢则下次
  // 只能建新会话攒 stub。回填只发生在 store 仍为空时（期间若有新
  // sessionSaved 落定，说明新真相已到，绝不覆盖）。
  const clearedHintRef = useRef<{
    owner: string;
    hint: SavedSessionHint | null;
  } | null>(null);
  const restoreClearedHint = (
    owner: string,
    hint: SavedSessionHint | null,
  ): boolean => {
    if (!hint?.sessionId) return false;
    const current = useAcpSessionStore.getState().savedSessionFor(owner);
    if (current?.sessionId) return false;
    const snapshot = {
      sessionId: hint.sessionId,
      profileId: owner,
      cwd: hint.cwd,
    };
    setSavedSessionFor(owner, snapshot);
    persistSessionHintFor(owner, snapshot);
    return true;
  };
  const connectKey = `${activeProfileId}:${profilesSig}:${sessionCwd ?? ""}`;

  // 保存会话结果，供对话详情和恢复失败提示使用。
  const handleSessionSaved = (
    event: Extract<AcpEvent, { type: "sessionSaved" }>,
  ) => {
    if (event.profileId !== activeProfileId) return;
    const expectedSessionId = resumeExpectedSessionIdRef.current;
    const shortId = event.sessionId.slice(0, 8);
    if (expectedSessionId) {
      if (resumeNoticePendingRef.current) {
        setSessionBanner(
          `${resumeOutcomeNotice({
            outcome: event.resume,
            sessionMatchedRequest: event.sessionId === expectedSessionId,
          })}（${shortId}）`,
        );
      }
      resumeExpectedSessionIdRef.current = null;
      resumeNoticePendingRef.current = false;
    } else if (event.resume) {
      // 自动重连也可能回退到新会话。
      setSessionBanner(
        `${resumeOutcomeNotice({
          outcome: event.resume,
          sessionMatchedRequest: false,
        })}（${shortId}）`,
      );
    } else {
      setSessionBanner(`已连接，开始新对话（${shortId}）`);
    }
    // 旧后端没有 resume 字段。仅显式恢复历史时，按请求与返回的 ID 判断结果。
    const fallback = expectedSessionId
      ? event.sessionId === expectedSessionId ? "resumed" : "unavailable"
      : "fresh";
    setLastSessionResolution({
      outcome: event.resume ?? fallback,
      sessionId: event.sessionId,
    });
    // resume 成功但面板是空的（目标画像本地快照缺失）：把远端真实文本捞回来。
    // 单 stdio 上 resume 与 load 绝不并发：sessionSaved 到达即 resume 落定。
    if (
      event.resume === "resumed" &&
      resumeExpectedSessionIdRef.current === null &&
      turnsRef.current.length === 0
    ) {
      const scope = {
        profileId: event.profileId,
        cwd: sessionCwd ?? null,
        sessionId: event.sessionId,
      };
      const loadSeq = transcriptLoadSeqRef.current + 1;
      transcriptLoadSeqRef.current = loadSeq;
      void (async () => {
        try {
          const events = await fetchAgentTranscript(queryClient, scope);
          if (transcriptLoadSeqRef.current !== loadSeq) return;
          if (turnsRef.current.length > 0) return;
          const loaded = mapLoadedTranscript(events);
          if (loaded.length === 0) return;
          syncTurnIdSeq(idSeq, loaded);
          seedHandledProposals(loaded);
          setTurns([...loaded]);
        } catch {
          // 读不到就留白：快照本来就是空的，不报假错。
        }
      })();
    }
    const restore = restoreRef.current;
    restoreRef.current = null;
    const attempted = resumeAttemptedRef.current;
    resumeAttemptedRef.current = null;
    if (
      restore?.sessionId &&
      attempted?.sessionId === restore.sessionId &&
      event.sessionId !== restore.sessionId &&
      turnsRef.current.length === restore.turnCount
    ) {
      // 旧会话不在了（后端给了新 id），且用户还没说过话：清掉秒开摆出来的旧 turns。
      // F2：内容替换前先停 hook，防旧锁定把新内容拉走。
      stopScroll();
      setTurns([]);
      setNotices([]);
      clearDraft();
    }
    // 落键即真相：hint 按事件自带的 profileId 分键存放。
    // B3：内存落键后 void 写穿 DB（失败仅日志 + 留队重试，内存保留，
    // 下次 trailing 重试），热路径不 await。
    const nextHint = {
      sessionId: event.sessionId,
      profileId: event.profileId,
      cwd: event.cwd,
      ...(event.promptRevision ? { promptRevision: event.promptRevision } : {}),
    };
    setSavedSessionFor(event.profileId, nextHint);
    persistSessionHintFor(event.profileId, nextHint);
    // 新线程要出现在历史列表里：通知列表缓存失效。
    void queryClient.invalidateQueries({ queryKey: ["acp-session-list"] });
    // 本轮见过的用户首句覆盖原生垃圾标题（只记一次，不覆盖已有）。
    setTitleOverrides((prev) => {
      if (prev[event.sessionId]) return prev;
      const text = firstUserTextOf(turnsRef.current);
      if (!text) return prev;
      return { ...prev, [event.sessionId]: text };
    });
  };

  const handleConnectionEvent = (event: AcpEvent) => {
    if (event.type === "progress") {
      setProgress(event.message);
    }
    if (event.type === "providerNotice") {
      const message =
        event.kind === "quota"
          ? "Agent 提示额度受限，请查看用量"
          : "Agent 正在重试请求…";
      setProgress(message);
      if (event.kind === "quota") pushSystem(message);
    }
    if (event.type === "sessionSaved") {
      handleSessionSaved(event);
    }
    if (
      event.type === "elicitationRequest" ||
      event.type === "elicitationCancelled"
    ) {
      onInteraction?.(event);
    }
  };

  const newChatMutation = useMutation({
    mutationFn: async (options?: { preserveTurns?: boolean }) => {
      generation.current += 1;
      const preserveTurns = options?.preserveTurns ?? false;
      const profileState = useAcpProfilesStore.getState();
      const settings = clientSettingsFromStore(useAcpSettingsStore.getState());
      resumeExpectedSessionIdRef.current = null;
      resumeNoticePendingRef.current = false;
      setLastSessionResolution(null);
      setSessionBanner(null);
      // 新建对话只清当前 agent 自家键的 hint，别家的续聊不受影响。
      // B3：内存清完后 void 删 DB hint（失败留队重试）。失败回填见 onError。
      clearedHintRef.current = {
        owner: activeProfileId,
        hint:
          useAcpSessionStore.getState().savedSessionFor(
            activeProfileId,
          ) ?? null,
      };
      clearSavedSessionFor(activeProfileId);
      clearPersistedSessionHintFor(activeProfileId);
      if (!preserveTurns) {
        setTurns([]);
        setNotices([]);
        clearDraft();
        clearPromptQueue();
        clearProposals();
      }
      setProgress(null);
      setPendingPermission(null);
      setConnectionState("connecting");
      setProgress(preserveTurns ? "正在同步 Agent 会话…" : "正在开始新对话…");
      progressOwnerRef.current = claimProgressOwner("sys:new-chat");

      await acpNewChat(
        handleConnectionEvent,
        {
          profileId: activeProfileId,
          cwd: sessionCwd,
          clientSettings: settings,
          profiles: profilesHintFromStore(
            activeProfileId,
            profileState.profiles,
          ),
        },
      );
    },
    onSuccess: async () => {
      confirmedScope.current = connectKey;
      attached.current = { key: connectKey, observed: false };
      setConnectionState("connected");
      setProgress(null);
      progressOwnerRef.current = null;
      await queryClient.invalidateQueries({ queryKey: ["acp-status", activeProfileId] });
    },
    onError: (error) => {
      const cleared = clearedHintRef.current;
      clearedHintRef.current = null;
      const restored = cleared
        ? restoreClearedHint(cleared.owner, cleared.hint)
        : false;
      setConnectionState("error");
      setProgress(null);
      progressOwnerRef.current = null;
      pushSystem(
        restored
          ? `${errorMessage(error)}（原会话已保留，可重试）`
          : errorMessage(error),
      );
    },
  });

  // 同进程切换：不断 Agent 进程，只关旧会话、resume 或新建目标。
  const switchSessionMutation = useMutation({
    mutationFn: async (options: {
      savedSession: SavedSessionHint | null;
    }) => {
      generation.current += 1;
      setLastSessionResolution(null);
      setSessionBanner(null);
      const profileState = useAcpProfilesStore.getState();
      const settings = clientSettingsFromStore(useAcpSettingsStore.getState());
      // 同进程切换只清目标线程所属 agent 自家键的 hint（通常就是当前 profile），
      // 别家的续聊不受影响。B3：内存清完后 void 删 DB hint。
      // 失败回填见 onError：回填的是清掉之前的旧 hint（目标 hint 本来就不在
      // store 里，回填它等于没修）。
      const hintOwner =
        options.savedSession?.profileId ?? activeProfileId;
      clearedHintRef.current = {
        owner: hintOwner,
        hint:
          useAcpSessionStore.getState().savedSessionFor(hintOwner) ?? null,
      };
      clearSavedSessionFor(hintOwner);
      clearPersistedSessionHintFor(hintOwner);
      setConnectionState("connecting");
      progressOwnerRef.current = claimProgressOwner("sys:switch-session");

      await acpSwitchSession(
        handleConnectionEvent,
        {
          profileId: activeProfileId,
          cwd: sessionCwd,
          savedSession: options.savedSession,
          clientSettings: settings,
          profiles: profilesHintFromStore(
            activeProfileId,
            profileState.profiles,
          ),
        },
      );
    },
    onSuccess: async () => {
      confirmedScope.current = connectKey;
      attached.current = { key: connectKey, observed: false };
      setConnectionState("connected");
      setProgress(null);
      progressOwnerRef.current = null;
      await queryClient.invalidateQueries({ queryKey: ["acp-status", activeProfileId] });
    },
    onError: (error) => {
      // 切失败回填切之前的旧 hint（见 mutationFn 的 clearedHintRef），不是
      // 本次目标：目标本来就不在 store 里。store 已有新落定则不动。
      const cleared = clearedHintRef.current;
      clearedHintRef.current = null;
      const restored = cleared
        ? restoreClearedHint(cleared.owner, cleared.hint)
        : false;
      setConnectionState("error");
      setProgress(null);
      progressOwnerRef.current = null;
      pushSystem(
        restored
          ? `${errorMessage(error)}（原会话已保留，可重试）`
          : errorMessage(error),
      );
    },
  });

  const switchingSession = switchSessionMutation.isPending;

  // A mounted controller owns one profile. Changing the visible panel must
  // neither tear down an in-flight connect nor steal its event callback.
  useEffect(() => {
    return () => {
      generation.current += 1;
      attached.current = null;
    };
  }, [connectKey]);

  useEffect(() => {
    if (!foreground || statusLoading || promptBusy || newChatMutation.isPending || switchingSession) return;
    if (!available) {
      setConnectionState("unavailable");
      attached.current = null;
      return;
    }
    if (sessionActive && (confirmedScope.current === null || confirmedScope.current === connectKey)) {
      // The WebView can be restored while the native client is still alive.
      // Rebind a missing hint only on first attachment, never during a switch.
      if (confirmedScope.current === null && liveSessionId && liveCwd &&
          !useAcpSessionStore.getState().savedSessionFor(activeProfileId)) {
        const hint = { profileId: activeProfileId, sessionId: liveSessionId, cwd: liveCwd };
        setSavedSessionFor(activeProfileId, hint);
        persistSessionHintFor(activeProfileId, hint);
      }
      confirmedScope.current = connectKey;
      attached.current = { key: connectKey, observed: true };
      setConnectionState("connected");
      return;
    }
    // A positive status followed by a negative one means the process was
    // lost. An initial negative reply may simply predate a successful open.
    if (attached.current?.observed) {
      attached.current = null;
      setConnectionState("idle");
    }
    if (attached.current?.key === connectKey) return;
    const owner = ++generation.current;
    attached.current = { key: connectKey, observed: false };
    setConnectionState("connecting");
    setProgress("正在连接 Agent…");
    const hint = useAcpSessionStore.getState().savedSessionFor(activeProfileId);
    resumeAttemptedRef.current = hint;
    const args = {
      profileId: activeProfileId,
      cwd: sessionCwd,
      savedSession: hint,
      clientSettings: clientSettingsFromStore(useAcpSettingsStore.getState()),
      profiles: profilesHintFromStore(activeProfileId, useAcpProfilesStore.getState().profiles),
    };

    void acpConnect((event) => {
      if (generation.current === owner) handleConnectionEvent(event);
    }, args).then(() => {
      if (generation.current !== owner) return;
      confirmedScope.current = connectKey;
      setConnectionState("connected");
      setProgress(null);
      void queryClient.invalidateQueries({ queryKey: ["acp-status", activeProfileId] });
    }).catch((error) => {
      if (generation.current !== owner) return;
      setConnectionState("error");
      setProgress(null);
      pushSystem(errorMessage(error));
    });
  }, [
    activeProfileId, foreground, available, promptBusy, connectAttempt, connectKey,
    queryClient, sessionActive, liveSessionId, liveCwd, setSavedSessionFor, sessionCwd, statusLoading, newChatMutation.isPending,
    switchingSession,
  ]);

  const handleReconnect = () => {
    attached.current = null;
    setConnectAttempt((attempt) => attempt + 1);
  };

  /**
   * hydrate 把空白面板 reseeding 时补对账基线（B3 SQLite only）。
   * 冷启动内存镜像为空，挂载同步路径建不出基线；水合把旧世界摆出来时
   * 按同一形状补记一次，已有基线（同步路径已建）不覆盖。调用方只在
   * 面板仍空白的 reseeding 分支里调，绝不覆盖用户已输入。
   */
  const seedRestoreBaseline = (snapshot: ChatRestoreSnapshot) => {
    if (restoreRef.current) return;
    if (snapshot.turns.length === 0 && snapshot.draft.trim().length === 0) {
      return;
    }
    restoreRef.current = {
      sessionId:
        useAcpSessionStore.getState().savedSessionFor(snapshot.profileId)
          ?.sessionId ?? null,
      turnCount: snapshot.turns.length,
    };
  };

  return {
    connectionState, progress, setProgress, progressOwnerRef,
    lastSessionResolution, setLastSessionResolution,
    sessionBanner, setSessionBanner, titleOverrides, setTitleOverrides,
    resumeExpectedSessionIdRef, resumeNoticePendingRef, transcriptLoadSeqRef,
    handleSessionSaved, seedRestoreBaseline,
    newChatMutation, newChatPending: newChatMutation.isPending,
    switchSessionMutation, switchingSession, handleReconnect,
  };
}
