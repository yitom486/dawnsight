import type { Cue, MediaChapter } from "@dawnsight/contracts";
import type { ChapterDraftSnapshot } from "@/features/chapters/api";
import type { Note } from "@/features/notes/types";

export type TimelineItem = {
  key: string;
  kind: "chapter" | "ai" | "note" | "cue";
  at: number;
  revealAt: number;
  title: string;
  quote?: string;
};

export type TimelineFilter = "all" | "chapter" | "note" | "cue";

type Sources = {
  path: string;
  duration: number;
  chapters?: MediaChapter[];
  drafts?: ChapterDraftSnapshot[];
  notes?: Note[];
  cues?: Cue[];
};

export const timelineLabels = { chapter: "章节", ai: "AI 章节", note: "笔记", cue: "台词" };

export function normalizeTerm(text: string) {
  return text.trim().normalize("NFKC").toLowerCase();
}

/** Every time comes from a real source. A note containing quotes is revealed
 * only once the last quoted line has finished, even for a note anchored earlier. */
export function timelineItems({ path, duration, chapters, drafts, notes, cues }: Sources) {
  const items: TimelineItem[] = [];
  if (!Number.isFinite(duration) || duration <= 0) return items;
  const keys = new Set<string>();
  function append(item: TimelineItem) {
    if (!Number.isSafeInteger(item.at) || item.at < 0 || item.at >= duration ||
        !Number.isSafeInteger(item.revealAt) || item.revealAt < item.at ||
        item.revealAt > duration || keys.has(item.key)) return;
    keys.add(item.key);
    items.push(item);
  }

  chapters?.forEach(({ id, startMs, title }, index) => {
    append({
      key: `chapter-${id}-${startMs}`, kind: "chapter",
      at: startMs, revealAt: startMs, title: title?.trim() || `章节 ${index + 1}`,
    });
  });
  drafts?.forEach(({ stableId, startMs, endMs, title, status }, index) => {
    if (status !== "generated" || endMs <= startMs || !stableId) return;
    append({
      key: `ai-${stableId}`, kind: "ai", at: startMs, revealAt: endMs,
      title: title?.trim() || `AI 章节 ${index + 1}`,
    });
  });
  notes?.forEach(({ id, mediaPath, positionMs, body, quotes }) => {
    if (mediaPath !== path || quotes.some((q) =>
      !Number.isSafeInteger(q.startMs) || q.startMs < 0 || q.endMs <= q.startMs)) return;
    const quote = quotes.map((q) => q.text.trim()).join(" ").trim();
    append({
      key: `note-${id}`, kind: "note", at: positionMs,
      revealAt: quotes.reduce((last, q) => Math.max(last, q.endMs), positionMs),
      title: body.trim() || quote || "画面笔记", quote: body.trim() ? quote : undefined,
    });
  });
  cues?.forEach(({ index, startMs, endMs, text }) => {
    if (endMs <= startMs || !text.trim()) return;
    append({
      key: `cue-${index}-${startMs}`, kind: "cue", at: startMs,
      revealAt: endMs, title: text.trim(),
    });
  });
  return items.sort((a, b) => a.at - b.at);
}

export function filterTimeline(items: TimelineItem[], filter: TimelineFilter, term: string) {
  const query = normalizeTerm(term);
  return items.filter((item) => {
    if (filter !== "all" && item.kind !== filter && !(filter === "chapter" && item.kind === "ai")) return false;
    if (filter === "all" && !query && item.kind === "cue") return false;
    return !query || normalizeTerm(item.title).includes(query) ||
      (item.quote && normalizeTerm(item.quote).includes(query));
  });
}

/** Last time at or before the playback head. The clock can advance several
 * times a second without requiring a transcript-wide render each time. */
export function timelineIndex(times: number[], position: number) {
  let lo = 0;
  let hi = times.length;
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2);
    if (times[mid] <= position) lo = mid + 1;
    else hi = mid;
  }
  return lo - 1;
}
