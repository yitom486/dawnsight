import { create } from "zustand";
import { persist } from "zustand/middleware";

import {
  DEFAULT_TRANSCRIPT_WINDOW_PRESET,
  normalizeTranscriptWindowPreset,
  type AcpClientSettings,
  type TranscriptWindowPreset,
} from "./types";

type AcpSettingsStore = AcpClientSettings & {
  modelSelectionsByProfile: Record<string, { modelId: string; reasoningEffort: string }>;
  modelDefaultsInitializedByProfile: Record<string, boolean>;
  markModelDefaultsInitialized: (profileId: string) => void;
  selectModelProfile: (previousId: string, nextId: string) => void;
  transcriptWindowPreset: TranscriptWindowPreset;
  patchSettings: (
    patch: Partial<AcpClientSettings> & {
      transcriptWindowPreset?: TranscriptWindowPreset;
    },
  ) => void;
};

const DEFAULT_SETTINGS: Omit<AcpSettingsStore, "patchSettings" | "selectModelProfile" | "markModelDefaultsInitialized"> = {
  modelSelectionsByProfile: {},
  modelDefaultsInitializedByProfile: {},
  permissionMode: "auto",
  thinkingLevel: "minimal",
  agentMode: "default",
  visionCapable: true,
  modelId: "",
  reasoningEffort: "",
  transcriptWindowPreset: DEFAULT_TRANSCRIPT_WINDOW_PRESET,
};

export function mergeAcpSettings(
  persisted: unknown,
  current: AcpSettingsStore,
): AcpSettingsStore {
  const saved = (persisted ?? {}) as Partial<
    AcpClientSettings & { transcriptWindowPreset?: unknown }
  >;
  return {
    ...current,
    modelSelectionsByProfile: (persisted as Partial<AcpSettingsStore> | null)?.modelSelectionsByProfile ?? {},
    modelDefaultsInitializedByProfile: (persisted as Partial<AcpSettingsStore> | null)?.modelDefaultsInitializedByProfile ?? {},
    permissionMode:
      saved.permissionMode ?? current.permissionMode ?? DEFAULT_SETTINGS.permissionMode,
    thinkingLevel:
      saved.thinkingLevel ?? current.thinkingLevel ?? DEFAULT_SETTINGS.thinkingLevel,
    agentMode: saved.agentMode ?? current.agentMode ?? DEFAULT_SETTINGS.agentMode,
    visionCapable:
      saved.visionCapable ?? current.visionCapable ?? DEFAULT_SETTINGS.visionCapable,
    modelId: saved.modelId ?? current.modelId ?? DEFAULT_SETTINGS.modelId,
    reasoningEffort:
      saved.reasoningEffort ?? current.reasoningEffort ?? DEFAULT_SETTINGS.reasoningEffort,
    transcriptWindowPreset: normalizeTranscriptWindowPreset(
      saved.transcriptWindowPreset ??
        current.transcriptWindowPreset ??
        DEFAULT_TRANSCRIPT_WINDOW_PRESET,
    ),
  };
}

/** Agent client prefs (permission, mode, thinking display); persisted in WebView storage. */
export const useAcpSettingsStore = create<AcpSettingsStore>()(
  persist(
    (set) => ({
      ...DEFAULT_SETTINGS,
      markModelDefaultsInitialized: (profileId) => set((state) => ({ modelDefaultsInitializedByProfile: { ...state.modelDefaultsInitializedByProfile, [profileId]: true } })),
      selectModelProfile: (previousId, nextId) => set((state) => ({
        allowVideoClips: undefined,
        modelSelectionsByProfile: { ...state.modelSelectionsByProfile, [previousId]: { modelId: state.modelId ?? "", reasoningEffort: state.reasoningEffort ?? "" } },
        modelId: state.modelSelectionsByProfile[nextId]?.modelId ?? "",
        reasoningEffort: state.modelSelectionsByProfile[nextId]?.reasoningEffort ?? "",
      })),
      patchSettings: (patch) =>
        set((state) => ({
          ...state,
          ...patch,
          transcriptWindowPreset:
            patch.transcriptWindowPreset === undefined
              ? state.transcriptWindowPreset
              : normalizeTranscriptWindowPreset(patch.transcriptWindowPreset),
        })),
    }),
    {
      name: "dawnsight-acp-settings",
      partialize: (state) => ({
        modelSelectionsByProfile: state.modelSelectionsByProfile,
        modelDefaultsInitializedByProfile: state.modelDefaultsInitializedByProfile,
        permissionMode: state.permissionMode,
        thinkingLevel: state.thinkingLevel,
        agentMode: state.agentMode,
        visionCapable: state.visionCapable,
        modelId: state.modelId,
        reasoningEffort: state.reasoningEffort,
        transcriptWindowPreset: state.transcriptWindowPreset,
      }),
      merge: (persisted, current) => mergeAcpSettings(persisted, current),
    },
  ),
);

export function clientSettingsFromStore(
  settings: AcpClientSettings,
): AcpClientSettings {
  return {
    permissionMode: settings.permissionMode,
    thinkingLevel: settings.thinkingLevel,
    agentMode: settings.agentMode,
    transcriptWindowPreset: normalizeTranscriptWindowPreset(
      settings.transcriptWindowPreset,
    ),
    visionCapable: settings.visionCapable ?? true,
    allowVideoClips: settings.visionCapable === false ? false : settings.allowVideoClips,
    modelId: settings.modelId?.trim() || null,
    reasoningEffort: settings.reasoningEffort?.trim() || null,
  };
}
