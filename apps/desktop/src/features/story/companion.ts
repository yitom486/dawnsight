import { type Spend } from "@dawnsight/chat-ui/spend";
import { useEffect } from "react";
import { create } from "zustand";
import { invoke } from "@tauri-apps/api/core";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { getAcpStatus } from "@/features/acp/api";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { errorMessage } from "@/lib/format";

export const modes = {
  quiet: "安静提醒",
  story: "剧情解析",
  language: "语言学习",
};
export type Mode = keyof typeof modes;
type Session = {
  path: string;
  choice: string | null;
  profileId: string;
  modelId: string | null;
  mode: Mode;
  minutes: number;
};
type Tip = { text: string; quote: string; startMs: number };
type Outcome = {
  spend?: Spend;
  track: string;
  throughMs: number;
  called: boolean;
  tip: Tip | null;
};
type Runtime = {
  spend?: Spend;
  session?: Session;
  tip?: Tip;
  error?: string;
  calls: number;
  busy: boolean;
};
const idle: Runtime = {
  spend: undefined,
  session: undefined,
  tip: undefined,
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

function eligible(session: Session) {
  const s = usePlayerStore.getState();
  return (
    s.currentFile === session.path &&
    s.sourceKind === "local" &&
    !s.isSeeking &&
    !s.replay &&
    (s.status === "Playing" || s.status === "Paused") &&
    (useTrackStore.getState().subtitleChoiceId ?? null) === session.choice
  );
}

// Mounted under the player, independently of the archive tab.
export function useCompanionRunner() {
  const session = useCompanion((s) => s.session);
  useEffect(() => {
    if (!session) return;
    let alive = true;
    let job: string | undefined;
    let afterMs = 0;
    let track: string | undefined;
    let nextAt = 0;
    let lastAnchor = -1;
    let hide: ReturnType<typeof setTimeout> | undefined;
    const seen = new Set<string>();
    const current = () => alive && useCompanion.getState().session === session;
    const valid = () => current() && eligible(session);
    const stopIfInvalid = () => {
      if (current() && !eligible(session)) stopCompanion();
    };
    let profiles = useAcpProfilesStore.getState().profilesHint();
    async function run(first = false) {
      if (!session || !valid() || job || Date.now() < nextAt) return;
      const { error, calls } = useCompanion.getState();
      const { status, currentTimeMs } = usePlayerStore.getState();
      if (
        error ||
        calls >= 12 ||
        (!first && (status !== "Playing" || currentTimeMs <= lastAnchor))
      )
        return;
      lastAnchor = currentTimeMs;
      nextAt = Date.now() + session.minutes * 60000;
      const id = crypto.randomUUID();
      job = id;
      useCompanion.setState({ busy: true });
      try {
        if (!profiles.profiles.length) {
          await getAcpStatus(profiles);
          if (!valid()) return;
          profiles = useAcpProfilesStore.getState().profilesHint();
        }
        if (!profiles.profiles.some((p) => p.id === session.profileId)) {
          useCompanion.setState({
            error: "所选助手不可用，请关闭陪看后重新选择。",
          });
          return;
        }
        const response = await invoke<Outcome>("companion_next", {
          task: {
            mediaPath: session.path,
            choice: session.choice,
            mode: session.mode,
            requestId: id,
            profiles: { ...profiles, activeProfileId: session.profileId },
            modelId: session.modelId,
            afterMs,
            track,
          },
        });
        if (!valid()) return;
        track = response.track;
        afterMs = response.throughMs;
        if (response.called) useCompanion.setState({ calls: calls + 1, spend: response.spend });
        else nextAt = Date.now() + 15000;
        const tip = response.tip;
        if (!tip || seen.has(tip.text) || seen.has(tip.quote)) return;
        seen.add(tip.text);
        seen.add(tip.quote);
        useCompanion.setState({ tip });
        clearTimeout(hide);
        hide = setTimeout(() => {
          if (current()) useCompanion.setState({ tip: undefined });
        }, 20000);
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
    const first = setTimeout(() => void run(true), 0);
    const timer = setInterval(() => void run(), 5000);
    return () => {
      alive = false;
      watch();
      tracks();
      clearTimeout(first);
      clearTimeout(hide);
      clearInterval(timer);
      if (job)
        void invoke("companion_cancel", { requestId: job }).catch(() => {});
    };
  }, [session]);
}
