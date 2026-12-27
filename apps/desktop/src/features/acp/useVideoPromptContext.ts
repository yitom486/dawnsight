import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";

import { ytdlResolveKey } from "@dawnsight/query-keys";
import { usePlayerStore } from "@/features/player";
import { useTrackStore } from "@/features/player/trackStore";
import { getCachedYtdlResolve } from "@/features/ytdl";
import { useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { transcriptWindowRadiusSec } from "@dawnsight/chat-ui/types";

import { buildVideoPromptContext } from "./context";
import type { VideoPromptContext } from "./types";

/** Collect minimal playback context for the current prompt turn. */
export function useVideoPromptContext(foreground = true): VideoPromptContext | undefined {
  const path = usePlayerStore((s) => s.currentFile);
  const status = usePlayerStore((s) => s.status);
  const positionMs = usePlayerStore((s) => foreground ? s.currentTimeMs : 0);
  const durationMs = usePlayerStore((s) => s.durationMs);
  const subtitleChoiceId = useTrackStore((s) => s.subtitleChoiceId);
  const transcriptWindowPreset = useAcpSettingsStore(
    (s) => s.transcriptWindowPreset,
  );

  const mediaReady =
    Boolean(path) &&
    status !== "Idle" &&
    status !== "Loading" &&
    status !== "Error";

  const onlineQuery = useQuery({
    queryKey: ytdlResolveKey(path),
    queryFn: () => getCachedYtdlResolve(path as string),
    enabled: foreground && mediaReady && /^https?:\/\//i.test(path ?? ""),
    staleTime: Infinity,
  });

  return useMemo(
    () =>
      buildVideoPromptContext({
        mediaPath: path,
        mediaTitle: onlineQuery.data?.title,
        positionMs,
        durationMs: durationMs || onlineQuery.data?.durationMs || undefined,
        subtitleChoiceId,
        transcriptWindowRadiusSec: transcriptWindowRadiusSec(
          transcriptWindowPreset,
        ),
      }),
    [
      path,
      onlineQuery.data?.title,
      onlineQuery.data?.durationMs,
      positionMs,
      durationMs,
      subtitleChoiceId,
      transcriptWindowPreset,
    ],
  );
}
