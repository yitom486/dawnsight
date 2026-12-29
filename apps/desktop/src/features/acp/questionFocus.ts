import type { QuestionFocus } from "@dawnsight/chat-ui/types";
export type { QuestionFocus } from "@dawnsight/chat-ui/types";

export function sameSource(a: QuestionFocus, b: QuestionFocus) {
  return a.mediaPath === b.mediaPath && a.mediaVersion === b.mediaVersion &&
    a.subtitleChoiceId === b.subtitleChoiceId && a.subtitleDelayMs === b.subtitleDelayMs &&
    a.audioStreamIndex === b.audioStreamIndex;
}

export function isQuestionFocus(value: unknown): value is QuestionFocus {
  if (!value || typeof value !== "object") return false;
  const f = value as QuestionFocus;
  const nullable = (v: unknown) => v === null || typeof v === "string";
  const time = (v: number) => Number.isSafeInteger(v) && v >= 0;
  return nullable(f.mediaPath) && nullable(f.mediaVersion) && nullable(f.subtitleChoiceId) &&
    Number.isSafeInteger(f.subtitleDelayMs) && (f.audioStreamIndex === null || time(f.audioStreamIndex)) &&
    time(f.positionMs) && ["typing", "selection", "voice", "manual"].includes(f.origin) &&
    (f.selectedEndMs === undefined || (f.origin === "selection" &&
      time(f.selectedEndMs) && f.selectedEndMs > f.positionMs));
}
