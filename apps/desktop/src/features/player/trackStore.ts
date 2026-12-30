/** Shared subtitle/audio track selection (player bar + transcript stay in sync). */

import { create } from "zustand";
import { persist } from "zustand/middleware";

import type { SubtitleChoice } from "@dawnsight/contracts";

import {
  type DirectoryTrackPreference,
  audioPreferenceFromTrack,
  mediaDirectoryKey,
  subtitlePreferenceFromChoice,
} from "@dawnsight/player-ui";

export type CaptionStyle = {
  /** Existing profiles default to author styling. */
  useAss?: boolean;
  size: "small" | "normal" | "large";
  position: "low" | "normal" | "high";
  background: boolean;
};

type TrackState = {
  captionStyle: CaptionStyle;
  setCaptionStyle: (patch: Partial<CaptionStyle>) => void;
  /** 选中的字幕轨：文稿/AI/翻译的数据源。显示开关从不清空它，
   * 空只代表"无可用轨"。 */
  subtitleChoiceId: string | null;
  /** 只管 mpv overlay 是否显示，不影响选中轨与 AI 可读性。 */
  subtitleVisible: boolean;
  audioStreamIndex: number | null;
  directoryPrefs: Record<string, DirectoryTrackPreference>;
  setSubtitleChoiceId: (id: string | null) => void;
  setSubtitleVisible: (visible: boolean) => void;
  setAudioStreamIndex: (index: number | null) => void;
  rememberSubtitleForMedia: (
    mediaPath: string,
    choice: SubtitleChoice | null,
  ) => void;
  rememberAudioForMedia: (
    mediaPath: string,
    track: { index: number; language?: string | null },
  ) => void;
};

export const useTrackStore = create<TrackState>()(
  persist(
    (set) => ({
      captionStyle: { size: "normal", position: "normal", background: false },
      setCaptionStyle: (patch) =>
        set((s) => ({ captionStyle: { ...s.captionStyle, ...patch } })),
      subtitleChoiceId: null,
      subtitleVisible: true,
      audioStreamIndex: null,
      directoryPrefs: {},

      setSubtitleChoiceId: (subtitleChoiceId) => set({ subtitleChoiceId }),
      setSubtitleVisible: (subtitleVisible) => set({ subtitleVisible }),
      setAudioStreamIndex: (audioStreamIndex) => set({ audioStreamIndex }),

      rememberSubtitleForMedia: (mediaPath, choice) => {
        const key = mediaDirectoryKey(mediaPath);
        if (!key) return;
        const subtitle = subtitlePreferenceFromChoice(choice, mediaPath);
        set((state) => ({
          directoryPrefs: {
            ...state.directoryPrefs,
            [key]: {
              audio: state.directoryPrefs[key]?.audio ?? null,
              subtitle,
            },
          },
        }));
      },

      rememberAudioForMedia: (mediaPath, track) => {
        const key = mediaDirectoryKey(mediaPath);
        if (!key) return;
        const audio = audioPreferenceFromTrack(track);
        set((state) => ({
          directoryPrefs: {
            ...state.directoryPrefs,
            [key]: {
              subtitle: state.directoryPrefs[key]?.subtitle ?? null,
              audio,
            },
          },
        }));
      },
    }),
    {
      name: "dawnsight-track-prefs",
      partialize: (state) => ({
        directoryPrefs: state.directoryPrefs,
        subtitleVisible: state.subtitleVisible,
        captionStyle: state.captionStyle,
      }),
      merge: (persisted, current) => {
        const saved = (persisted ?? {}) as Partial<
          Pick<TrackState, "directoryPrefs" | "subtitleVisible" | "captionStyle">
        >;
        const style = saved.captionStyle;
        return {
          ...current,
          captionStyle: {
            size: style?.size === "small" || style?.size === "large" ? style.size : "normal",
            position: style?.position === "low" || style?.position === "high" ? style.position : "normal",
            background: style?.background === true,
            useAss: style?.useAss !== false,
          },
          directoryPrefs:
            saved.directoryPrefs ?? current.directoryPrefs ?? {},
          subtitleVisible: saved.subtitleVisible ?? true,
        };
      },
    },
  ),
);

export function getDirectoryTrackPreference(
  mediaPath: string,
): DirectoryTrackPreference | undefined {
  const key = mediaDirectoryKey(mediaPath);
  if (!key) return undefined;
  return useTrackStore.getState().directoryPrefs[key];
}
