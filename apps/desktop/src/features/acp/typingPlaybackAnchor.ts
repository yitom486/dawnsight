import { useCallback, useRef, useState } from "react";

import { captureFocus } from "@/features/player/questionFocus";
import { sameSource, type QuestionFocus } from "./questionFocus";

/** Max gap between draft edits before the next keystroke starts a new anchor. */
export const TYPING_ANCHOR_IDLE_MS = 10_000;

export type TypingAnchorState = {
  positionMs: number;
  lastInputAt: number;
};

export function nextTypingAnchorState(
  prev: TypingAnchorState | null,
  now: number,
  positionMs: number,
  hasContent: boolean,
  idleMs = TYPING_ANCHOR_IDLE_MS,
): TypingAnchorState | null {
  if (!hasContent) return null;
  if (!prev || now - prev.lastInputAt > idleMs) {
    return { positionMs, lastInputAt: now };
  }
  return { positionMs: prev.positionMs, lastInputAt: now };
}

export function useTypingPlaybackAnchor(initial?: QuestionFocus) {
  const [focus, setFocus] = useState(initial);
  const current = useRef(initial);
  const lastInput = useRef(Date.now());
  const restoreFocus = useCallback((next?: QuestionFocus, now = Date.now()) => {
    current.current = next;
    lastInput.current = now;
    setFocus(next);
  }, []);
  const clearTypingAnchor = useCallback(() => restoreFocus(), [restoreFocus]);
  const syncAnchorForDraft = useCallback((draft: string, now = Date.now()) => {
    if (!draft.trim()) return clearTypingAnchor();
    const prev = current.current;
    const live = captureFocus();
    // Never migrate a draft across sources on a keystroke, even after idle.
    if (prev && (prev.origin !== "typing" || !sameSource(prev, live))) return;
    const next = nextTypingAnchorState(prev ? {
      positionMs: prev.positionMs, lastInputAt: lastInput.current,
    } : null, now, live.positionMs, true);
    if (!prev || next?.positionMs !== prev.positionMs) restoreFocus(live, now);
    else lastInput.current = now;
  }, [clearTypingAnchor, restoreFocus]);

  const seedAnchorPositionMs = useCallback((positionMs: number, selectedEndMs?: number) => {
    restoreFocus({ ...captureFocus("selection"), positionMs, selectedEndMs });
  }, [restoreFocus]);
  const peekFocus = useCallback(() => current.current, []);

  return { focus, peekFocus, restoreFocus, handleDraftChange: syncAnchorForDraft,
    clearTypingAnchor, seedAnchorPositionMs };
}
