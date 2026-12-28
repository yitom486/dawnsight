import { type Spend } from "@dawnsight/chat-ui/spend";
import { useEffect, useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { getAcpStatus } from "@/features/acp/api";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { errorMessage } from "@/lib/format";

export const modes = {
  quiet: "安静提醒",
  chat: "轻松聊剧",
  story: "剧情解析",
  language: "语言学习",
};
export const callLimits = [1, 3, 6, 12] as const;
export type Mode = keyof typeof modes;
type Session = {
  path: string;
  choice: string | null;
  profileId: string;
  modelId: string | null;
  mode: Mode;
  minutes: number;
  maxCalls: (typeof callLimits)[number];
  subtitleDelayMs: number;
};
type Question = { text: string; anchorMs: number };
type Tip = { text: string; quote: string; startMs: number };
type Outcome = {
  spend?: Spend;
  track: string;
  anchorMs: number;
  throughMs: number;
  called: boolean;
  tip: Tip | null;
};
type Runtime = {
  spend?: Spend;
  session?: Session;
  tip?: Tip & { anchorMs: number };
  composerAt?: number;
  expanded: boolean;
  notice?: string;
  error?: string;
  calls: number;
  busy: boolean;
};
const idle: Runtime = {
  spend: undefined,
  session: undefined,
  tip: undefined,
  composerAt: undefined,
  expanded: false,
  notice: undefined,
  error: undefined,
  calls: 0,
  busy: false,
};
// Ephemeral on purpose. Opening a new file must never carry user consent.
export const useCompanion = create<Runtime>(() => idle);
export function stopCompanion() {
  useCompanion.setState(idle);
}
export function startCompanion(session: Session) {
  useCompanion.setState({ ...idle, session });
}

export function openQuestion() {
  const { session, busy, error, calls, tip } = useCompanion.getState();
  if (!session || busy || error || calls >= session.maxCalls || !eligible(session)) return;
  // Freeze the cited window (or the playhead) before the user starts typing.
  useCompanion.setState({
    composerAt: tip?.anchorMs ?? usePlayerStore.getState().currentTimeMs,
    notice: undefined,
  });
}

function eligible(session: Session) {
  const s = usePlayerStore.getState();
  return (
    s.currentFile === session.path &&
    s.sourceKind === "local" &&
    (s.subtitleDelayMs ?? 0) === session.subtitleDelayMs &&
    !s.isSeeking &&
    !s.replay &&
    (s.status === "Playing" || s.status === "Paused") &&
    (useTrackStore.getState().subtitleChoiceId ?? null) === session.choice
  );
}

function subscribeVisibility(onChange: () => void) {
  document.addEventListener("visibilitychange", onChange);
  return () => document.removeEventListener("visibilitychange", onChange);
}

// Changing workspaces must not restart the session, erase its cursor or
// discard the cost of a request already sent.
export function useCompanionRunner(playerVisible: boolean) {
  const session = useCompanion((s) => s.session);
  const submit = useRef<((question: Question) => void) | null>(null);
  const foreground = useSyncExternalStore(subscribeVisibility, () => !document.hidden);
  const visible = playerVisible && foreground;
  const onScreen = useRef(visible);
  const unread = useRef<Runtime["tip"]>(undefined);
  const tip = useCompanion((s) => s.tip);
  useLayoutEffect(() => {
    onScreen.current = visible;
    if (!visible || !tip) unread.current = tip;
  }, [visible, tip]);
  const visibleTip = useCompanion((s) =>
    !visible || s.expanded || s.composerAt != null ? undefined : s.tip,
  );
  useEffect(() => {
    if (!visibleTip) return;
    const hide = setTimeout(() => {
      const { tip, expanded, composerAt } = useCompanion.getState();
      if (tip === visibleTip && !expanded && composerAt == null)
        useCompanion.setState({ tip: undefined });
    }, 20_000);
    return () => clearTimeout(hide);
  }, [visibleTip]);
  useEffect(() => {
    if (!session) return;
    let alive = true;
    let job: string | undefined;
    let afterMs = 0;
    let track: string | undefined;
    let nextAt = 0;
    let lastAnchor = -1;
    const seen = new Set<string>();
    const current = () => alive && useCompanion.getState().session === session;
    const valid = () => current() && eligible(session);
    const stopIfInvalid = () => {
      if (current() && !eligible(session)) stopCompanion();
    };
    let profiles = useAcpProfilesStore.getState().profilesHint();
    async function run(first = false, question?: Question) {
      if (!session || !valid() || job || !onScreen.current) return;
      const { error, calls, expanded, composerAt } = useCompanion.getState();
      if (error || calls >= session.maxCalls) return;
      const { status, currentTimeMs } = usePlayerStore.getState();
      if (!question) {
        if (!session.minutes || composerAt != null || expanded || unread.current || Date.now() < nextAt)
          return;
        if (!first && (status !== "Playing" || currentTimeMs <= lastAnchor)) return;
      }
      const startedAt = Date.now();
      const id = crypto.randomUUID();
      job = id;
      useCompanion.setState({
        busy: true,
        composerAt: undefined,
        expanded: false,
        tip: undefined,
        notice: undefined,
      });
      try {
        if (!profiles.profiles.length) {
          await getAcpStatus(profiles);
          if (!valid() || (!question && !onScreen.current)) return;
          profiles = useAcpProfilesStore.getState().profilesHint();
        }
        if (!profiles.profiles.some((p) => p.id === session.profileId)) {
          useCompanion.setState({
            error: "所选助手不可用，请关闭陪看后重新选择。",
          });
          return;
        }
        if (!question) lastAnchor = currentTimeMs;
        const response = await invoke<Outcome>("companion_next", {
          task: {
            mediaPath: session.path,
            choice: session.choice,
            mode: session.mode,
            requestId: id,
            profiles: { ...profiles, activeProfileId: session.profileId },
            modelId: session.modelId,
            subtitleDelayMs: session.subtitleDelayMs,
            afterMs: question ? 0 : afterMs,
            question,
            track,
          },
        });
        if (!valid()) return;
        track = response.track;
        // A question may reuse a previously covered window. Never rewind the
        // cursor or send its lines again on the next automatic check.
        afterMs = Math.max(afterMs, response.throughMs);
        if (response.called) {
          nextAt = startedAt + session.minutes * 60_000;
          useCompanion.setState({ calls: calls + 1, spend: response.spend });
        } else if (!question) {
          nextAt = Date.now() + 15_000;
        }
        const tip = response.tip;
        if (!tip) {
          if (question)
            useCompanion.setState({
              notice: response.called
                ? "这段台词不足以回答问题"
                : "这里没有完整看过的台词，未调用模型",
            });
          return;
        }
        if (!question && (seen.has(tip.text) || seen.has(tip.quote))) return;
        seen.add(tip.text);
        seen.add(tip.quote);
        useCompanion.setState({ tip: { ...tip, anchorMs: response.anchorMs } });
      } catch (e) {
        if (valid())
          useCompanion.setState({ error: errorMessage(e), tip: undefined });
      } finally {
        if (current()) useCompanion.setState({ busy: false });
        job = undefined;
      }
    }
    const watch = usePlayerStore.subscribe((s, prev) => {
      stopIfInvalid();
      if (current() && s.currentTimeMs < prev.currentTimeMs - 500)
        stopCompanion();
    });
    const tracks = useTrackStore.subscribe(stopIfInvalid);
    stopIfInvalid();
    // Defer until committed, so a discarded mount never starts an ACP turn.
    submit.current = (question) => void run(false, question);
    const first = session.minutes ? setTimeout(() => void run(true), 0) : undefined;
    const timer = session.minutes ? setInterval(() => void run(), 5000) : undefined;
    return () => {
      alive = false;
      submit.current = null;
      watch();
      tracks();
      clearTimeout(first);
      clearInterval(timer);
      if (job)
        void invoke("companion_cancel", { requestId: job }).catch(() => {});
    };
  }, [session]);
  return (input: string) => {
    const text = input.trim();
    const { composerAt } = useCompanion.getState();
    if (composerAt == null || !text || text.length > 200) return;
    submit.current?.({ text, anchorMs: composerAt });
  };
}
