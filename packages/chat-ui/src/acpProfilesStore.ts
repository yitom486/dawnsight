import { create } from "zustand";
import { persist } from "zustand/middleware";
import { useAcpSettingsStore } from "./acpSettingsStore";

import {
  defaultAgentProfiles,
  normalizeProfileInput,
  profilesHintFromStore,
} from "./defaultAgentProfiles";
import type {
  AgentProfileInput,
  AgentProfileStatus,
  AgentProfilesHint,
} from "./types";

/** Normalize legacy transport-scoped profile ids onto the unified product ids. */
export function normalizeProfileId(id: string): string {
  const trimmed = id.trim();
  if (trimmed === "codex-native" || trimmed === "codex-acp") return "codex";
  if (trimmed === "claude-native" || trimmed === "claude-sdk") return "claude";
  if (trimmed === "cursor-cli") return "cursor";
  return trimmed;
}

/** Never revive legacy launch commands or environment variables from storage. */
export function mergeProfiles(
  persisted: unknown,
  fallback: AgentProfileInput[],
): AgentProfileInput[] {
  void persisted;
  return [...fallback];
}

function savedId(id: unknown): string {
  return typeof id === "string" ? normalizeProfileId(id) : "";
}

function selectModel(previous: string, next: string) {
  if (previous !== next) {
    useAcpSettingsStore.getState().selectModelProfile(previous, next);
  }
}

type AcpProfilesStore = {
  activeProfileId: string;
  /** A saved choice awaiting the first nonempty engine registry. Never used in IPC hints. */
  pendingProfileId: string | null;
  profiles: AgentProfileInput[];
  /** Bare key setter for hydration. Prefer switchActiveProfileId for UI switches. */
  setActiveProfileId: (id: string, pendingProfileId?: string | null) => void;
  /**
   * 切换前台助手并保存、恢复各自的模型选择。已打开的会话继续在后台
   * 接收事件，队列、权限请求和草稿由各自的会话保留。
   */
  switchActiveProfileId: (id: string) => void;
  profilesHint: () => AgentProfilesHint;
  /**
   * Adopt the engine runtime registry (`acp_status` profiles) as the whole
   * lineup, replacing whatever was there. The engine is the only lineup
   * source: no custom entries are preserved, merged, or reordered — stale
   * app-side copies can never resurface as duplicate rows. No-op when the
   * lineup is empty (engine down carries no information) or nothing changed
   * (status polls stay quiet).
   */
  syncEngineProfiles: (engine: AgentProfileStatus[]) => void;
};

/** Persist only the selection. The engine supplies the entire launch registry. */
export const useAcpProfilesStore = create<AcpProfilesStore>()(
  persist(
    (set, get) => ({
      activeProfileId: "codex",
      pendingProfileId: null,
      profiles: defaultAgentProfiles(),
      setActiveProfileId: (activeProfileId, pendingProfileId = null) =>
        set({ activeProfileId, pendingProfileId }),
      switchActiveProfileId: (id) => {
        const next = normalizeProfileId(id);
        const { activeProfileId, pendingProfileId, setActiveProfileId } = get();
        if (!next || (next === activeProfileId && !pendingProfileId)) return;
        selectModel(normalizeProfileId(activeProfileId), next);
        setActiveProfileId(next);
      },
      profilesHint: () =>
        profilesHintFromStore(get().activeProfileId, get().profiles),
      syncEngineProfiles: (engine) => {
        // An empty lineup carries no information (engine down, error
        // payload): never destroy local state on it.
        if (!Array.isArray(engine) || engine.length === 0) return;
        const profiles = engine
          .filter((item) => typeof item?.id === "string" && item.id.trim())
          .map((item) =>
            normalizeProfileInput({
              id: item.id,
              name: item.name,
              kind: item.kind,
              command: item.command ?? "",
              args: item.args ?? [],
              env: item.env ?? {},
            }),
          );
        const first = profiles[0];
        if (!first) return;
        const state = get();
        const current = normalizeProfileId(state.activeProfileId);
        const activeProfileId =
          profiles.find((p) => p.id === state.pendingProfileId)?.id ??
          profiles.find((p) => p.id === current)?.id ??
          first.id;
        if (
          !state.pendingProfileId &&
          activeProfileId === state.activeProfileId &&
          JSON.stringify(profiles) === JSON.stringify(state.profiles)
        ) {
          return;
        }
        selectModel(current, activeProfileId);
        set({ profiles, activeProfileId, pendingProfileId: null });
      },
    }),
    {
      name: "dawnsight-acp-profiles",
      partialize: (state) => ({
        activeProfileId: state.activeProfileId,
        pendingProfileId: state.pendingProfileId ?? undefined,
      }),
      merge: (persisted, current) => {
        const saved = (persisted ?? {}) as Partial<AcpProfilesStore>;
        const profiles = mergeProfiles(saved.profiles, current.profiles);
        // The settings store's current model belongs to the last active key.
        // Park it under that key until the registry confirms the saved choice.
        const owner = savedId(saved.activeProfileId) || current.activeProfileId;
        const desired = savedId(saved.pendingProfileId) || owner;
        const activeProfileId = profiles.some((p) => p.id === desired)
          ? desired
          : current.activeProfileId;
        selectModel(owner, activeProfileId);
        return {
          ...current,
          activeProfileId,
          pendingProfileId:
            !profiles.length && desired !== activeProfileId ? desired : null,
          profiles,
        };
      },
      // Keep the model owner and pending key paired across another restart,
      // even if the user never opens chat and no registry arrives.
      onRehydrateStorage: () => (state) => {
        state?.setActiveProfileId(state.activeProfileId, state.pendingProfileId);
      },
    },
  ),
);
