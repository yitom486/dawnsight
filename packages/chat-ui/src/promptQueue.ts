import type { ChatImageAttachment } from "./types";

export type QueuedPrompt = {
  id: string;
  text: string;
  anchorPositionMs: number;
  /** Pasted images ride along; empty/absent means text-only. */
  images?: ChatImageAttachment[];
};

export function createQueuedPrompt(
  text: string,
  anchorPositionMs: number,
  id = `q-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`,
  images?: ChatImageAttachment[],
): QueuedPrompt {
  return {
    id,
    text: text.trim(),
    anchorPositionMs,
    ...(images && images.length > 0 ? { images: [...images] } : null),
  };
}

/** Append to the end of the queue (FIFO). */
export function enqueuePrompt<T extends QueuedPrompt>(
  queue: T[],
  item: T,
): T[] {
  if (!item.text && !(item.images && item.images.length > 0)) return queue;
  return [...queue, item];
}

/**
 * Barge-in: replace the queue with a single next prompt.
 * Caller should also cancel the in-flight turn.
 */
export function bargeInPrompt<T extends QueuedPrompt>(
  _queue: T[],
  item: T,
): T[] {
  if (!item.text && !(item.images && item.images.length > 0)) return [];
  return [item];
}

export function removeQueuedPrompt<T extends QueuedPrompt>(
  queue: T[],
  id: string,
): T[] {
  return queue.filter((item) => item.id !== id);
}

export function clearPromptQueue(): QueuedPrompt[] {
  return [];
}

/** Take the head item; returns null if empty. */
export function dequeuePrompt<T extends QueuedPrompt>(queue: T[]): {
  next: T | null;
  rest: T[];
} {
  if (queue.length === 0) {
    return { next: null, rest: queue };
  }
  const [next, ...rest] = queue;
  return { next: next ?? null, rest };
}

export function previewQueuedText(text: string, max = 28): string {
  const trimmed = text.trim().replace(/\s+/g, " ");
  if (trimmed.length <= max) return trimmed;
  return `${trimmed.slice(0, max)}…`;
}
