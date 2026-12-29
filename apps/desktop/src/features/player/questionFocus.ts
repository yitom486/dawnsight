import type { QuestionFocus } from "@dawnsight/chat-ui/types";
import { persistedPosition, usePlayerStore } from "./store";
import { useTrackStore } from "./trackStore";

export function captureFocus(origin: QuestionFocus["origin"] = "typing"): QuestionFocus {
  const player = usePlayerStore.getState();
  const track = useTrackStore.getState();
  return {
    origin,
    positionMs: persistedPosition(player),
    mediaPath: player.currentFile ?? null,
    mediaVersion: player.mediaVersion ?? null,
    subtitleChoiceId: track.subtitleChoiceId ?? null,
    subtitleDelayMs: player.subtitleDelayMs ?? 0,
    audioStreamIndex: track.audioStreamIndex ?? null,
  };
}
