import { formatSpend, type Spend } from "@dawnsight/chat-ui/spend";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useQueryClient } from "@tanstack/react-query";
import { create } from "zustand";
import { persist } from "zustand/middleware";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { storyArchiveRootKey } from "@dawnsight/query-keys";
import { getAcpStatus } from "@/features/acp/api";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { errorMessage } from "@/lib/format";

type Option = { profileId: string; modelId: string | null };
type Prefs = {
  enabled: Record<string, Option>;
  configure: (series: string, option?: Option) => void;
};
export const useStoryPreferences = create<Prefs>()(
  persist(
    (set) => ({
      enabled: {},
      configure: (series, option) =>
        set((state) => {
          const enabled = { ...state.enabled };
          if (option) enabled[series] = option;
          else delete enabled[series];
          return { enabled };
        }),
    }),
    {
      name: "dawnsight-story-automation",
      partialize: (state) => ({ enabled: state.enabled }),
    },
  ),
);

type Status = {
  path: string;
  text: string;
  running?: boolean;
  failed?: boolean;
};
type Runtime = {
  status?: Status;
  request?: { path: string; series: string };
};
export const useStoryRuntime = create<Runtime>(() => ({}));
type Outcome = { spend?: Spend; lines: number; memories: number; protected: number };

// Mounted independently of the archive. A cold open only reads local metadata.
// Model work requires an explicit start or new playback under a saved opt-in.
export function useStoryInitialization() {
  const client = useQueryClient();
  const path = usePlayerStore((s) =>
    s.sourceKind === "local" &&
    !s.replay &&
    (s.status === "Playing" || s.status === "Paused")
      ? s.currentFile
      : null,
  );
  const choice = useTrackStore((s) => s.subtitleChoiceId);
  const [ready, setReady] = useState<{ path: string; series: string }>();
  const consumed = useRef<Runtime["request"]>(undefined);
  const request = useStoryRuntime((s) => s.request);
  // Matching the show in the library may happen after the file opened.
  // Explicit requests carry the archive's new ID. Rust verifies it again.
  const series =
    request?.path === path
      ? request?.series
      : ready?.path === path
        ? ready?.series
        : undefined;
  const option = useStoryPreferences((s) =>
    series ? s.enabled[series] : undefined,
  );
  useEffect(() => {
    setReady(undefined);
    useStoryRuntime.setState({ status: undefined });
    if (!path) return;
    let live = true;
    void invoke<string | null>("story_prepare", { mediaPath: path })
      .then((id) => {
        if (!live || !id) return;
        setReady({ path, series: id });
        void client.invalidateQueries({ queryKey: storyArchiveRootKey(path) });
      })
      .catch((e) => {
        if (live)
          useStoryRuntime.setState({
            status: { path, text: errorMessage(e), failed: true },
          });
      });
    return () => {
      live = false;
      useStoryRuntime.setState({ request: undefined });
    };
  }, [client, path]);

  useEffect(() => {
    if (!path || !series || !option) return;
    let live = true;
    let job: string | undefined;
    let failed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const publish = (text: string, running = false, error = false) => {
      if (live)
        useStoryRuntime.setState({
          status: { path, text, running, failed: error },
        });
    };
    const run = async () => {
      if (!live || job || failed) return;
      const id = crypto.randomUUID();
      job = id;
      publish("正在整理本集已看字幕…", true);
      try {
        const profiles = () => useAcpProfilesStore.getState().profilesHint();
        if (!profiles().profiles.length) await getAcpStatus(profiles());
        if (!live) return;
        const hint = profiles();
        if (!hint.profiles.some((p) => p.id === option.profileId)) {
          failed = true;
          publish("已授权的助手不可用，请关闭后重新选择。", false, true);
          return;
        }
        const outcome = await invoke<Outcome>("story_auto_run", {
          task: {
            mediaPath: path,
            series,
            choice,
            requestId: id,
            profiles: { ...hint, activeProfileId: option.profileId },
            modelId: option.modelId,
          },
        });
        if (!live) return;
        publish(
          outcome.lines
            ? `已整理 ${outcome.lines} 句，写入 ${outcome.memories} 条剧情。` +
                (outcome.protected
                  ? `保留 ${outcome.protected} 条已有记录。`
                  : "") + formatSpend(outcome.spend)
            : "暂无新增的完整已看台词，等待继续播放。",
        );
      } catch (e) {
        failed = true;
        publish(errorMessage(e), false, true);
      } finally {
        job = undefined;
        void client.invalidateQueries({ queryKey: storyArchiveRootKey(path) });
      }
    };
    const schedule = (ms: number) => {
      clearTimeout(timer);
      timer = setTimeout(() => {
        void run();
        if (live && !failed && usePlayerStore.getState().status === "Playing")
          schedule(180000);
      }, ms);
    };
    publish("等待播放，自动整理本集已看字幕。");
    if (
      request &&
      request !== consumed.current &&
      request.path === path &&
      request.series === series
    ) {
      // Consume the action without replaying it on a later track change.
      consumed.current = request;
      void run();
    }
    if (usePlayerStore.getState().status === "Playing") schedule(60000);
    const unsubscribe = usePlayerStore.subscribe((s, prev) => {
      if (s.currentFile !== path || s.replay || s.status === prev.status)
        return;
      if (s.status === "Playing") schedule(60000);
      else if (s.status === "Paused" && prev.status === "Playing")
        schedule(2000);
    });
    return () => {
      live = false;
      clearTimeout(timer);
      unsubscribe();
      if (job)
        void invoke("story_auto_cancel", { requestId: job }).catch(() => {});
    };
  }, [client, path, series, option, choice, request]);
}
