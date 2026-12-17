import { hasActiveToolActivity } from "./activityStatus";
import { composeAssistantAnswer } from "./assistantAnswer";
import type { AcpEvent, ChatActivity, ChatTurn, ThinkingLevel } from "./types";
import { hintForAcpFailure } from "./failureHints";
import { mergeToolDetail } from "./toolStatus";

function nextSeq(seq: { n: number }): string {
  seq.n += 1;
  return String(seq.n);
}

/** Keep new turn ids above any restored history ids (avoids duplicate turn-1, etc.). */
export function syncTurnIdSeq(seq: { n: number }, turns: ChatTurn[]): void {
  let max = seq.n;
  for (const turn of turns) {
    const match =
      /^turn-(\d+)-\d+$/.exec(turn.id) ?? /^turn-(\d+)$/.exec(turn.id);
    if (!match) continue;
    const value = Number(match[1]);
    if (Number.isFinite(value) && value > max) {
      max = value;
    }
  }
  seq.n = max;
}

/**
 * Seal pre-tool agent text into segments for final composition.
 * The last safely-composed `answer` stays visible through tool execution:
 * blanking already-displayed prose on every toolCall is a visible-text loss
 * (F1). The raw draft (may hold half-JSON or thought overlap) only feeds the
 * final composition — the view never renders it directly.
 */
function sealAgentSegment(turn: ChatTurn): ChatTurn {
  const pending = (turn.agentDraft ?? turn.answer).trim();
  if (!pending) {
    return { ...turn, agentDraft: "" };
  }
  return {
    ...turn,
    agentSegments: [...(turn.agentSegments ?? []), pending],
    agentDraft: "",
  };
}

function lastAgentSegment(turn: ChatTurn): string {
  const draft = turn.agentDraft?.trim();
  if (draft) return draft;
  const segments = turn.agentSegments ?? [];
  for (let index = segments.length - 1; index >= 0; index -= 1) {
    const segment = segments[index]?.trim();
    if (segment) return segment;
  }
  return turn.answer.trim();
}

export function createTurn(
  seq: { n: number },
  userText: string,
  anchorMs?: number | null,
): ChatTurn {
  const id = `turn-${nextSeq(seq)}-${Date.now()}`;
  return {
    id,
    userText,
    answer: "",
    status: "streaming",
    activities: [],
    showActivities: true,
    anchorMs: anchorMs ?? null,
  };
}

export function applyAcpEventToTurn(
  turn: ChatTurn,
  event: AcpEvent,
  thinkingLevel: ThinkingLevel,
): ChatTurn {
  switch (event.type) {
    case "turnSpend":
      return turn.status === "streaming" ? { ...turn, spend: event.spend } : turn;
    case "agentRevision":
      return turn.status === "streaming"
        ? { ...turn, agentDraft: event.text, agentSegments: [],
            answer: composeAssistantAnswer(event.text, turn.activities) }
        : turn;
    case "agentMessage": {
      const draft = `${turn.agentDraft ?? ""}${event.text}`;
      if (hasActiveToolActivity(turn.activities)) {
        // 工具期新文本只进草稿：可见正文冻结在上一次安全合成，
        // 半截 JSON/thought 重叠绝不直接上屏（F1）。
        return {
          ...turn,
          agentDraft: draft,
          status: "streaming",
        };
      }
      return {
        ...turn,
        agentDraft: draft,
        answer: composeAssistantAnswer(draft, turn.activities),
        status: "streaming",
      };
    }
    case "agentThought":
      if (thinkingLevel !== "verbose") return turn;
      return {
        ...turn,
        activities: appendThought(turn.activities, event.text),
      };
    case "toolCall": {
      const sealed = sealAgentSegment(turn);
      return {
        ...sealed,
        activities: upsertTool(sealed.activities, {
          id: `tool-${event.toolCallId}`,
          kind: "tool",
          toolCallId: event.toolCallId,
          title: event.title ?? event.toolCallId,
          status: event.status ?? "pending",
          text: mergeToolDetail(undefined, event.detail ?? undefined, false),
        }),
      };
    }
    case "toolCallUpdate":
      return {
        ...turn,
        activities: upsertTool(turn.activities, {
          id: `tool-${event.toolCallId}`,
          kind: "tool",
          toolCallId: event.toolCallId,
          title: event.title ?? undefined,
          status: event.status ?? undefined,
          text: mergeToolDetail(
            turn.activities.find(
              (activity) =>
                activity.kind === "tool" && activity.toolCallId === event.toolCallId,
            )?.text,
            event.detail ?? undefined,
            event.appendDetail ?? false,
          ),
        }),
      };
    case "plan":
      if (thinkingLevel !== "verbose") return turn;
      return {
        ...turn,
        activities: [
          ...turn.activities.filter((a) => a.kind !== "plan"),
          {
            id: `plan-${turn.id}`,
            kind: "plan",
            text: event.text,
          },
        ],
      };
    case "finished": {
      const rawFinal = event.text.trim() || lastAgentSegment(turn);
      const finalText = composeAssistantAnswer(rawFinal, turn.activities);
      const hasActivities = turn.activities.length > 0;
      return {
        ...turn,
        answer: finalText,
        agentDraft: undefined,
        agentSegments: undefined,
        status: "done",
        showActivities: thinkingLevel === "verbose" && hasActivities,
        activities: hasActivities ? turn.activities : [],
      };
    }
    case "failed":
      return {
        ...turn,
        answer: event.message,
        agentDraft: undefined,
        agentSegments: undefined,
        errorHint: hintForAcpFailure(event.code),
        status: "error",
        showActivities: false,
        activities: [],
      };
    default:
      return turn;
  }
}

function appendThought(activities: ChatActivity[], chunk: string): ChatActivity[] {
  const last = activities[activities.length - 1];
  if (last?.kind === "thought") {
    return [
      ...activities.slice(0, -1),
      { ...last, text: `${last.text ?? ""}${chunk}` },
    ];
  }
  return [
    ...activities,
    { id: `thought-${activities.length}`, kind: "thought", text: chunk },
  ];
}

function upsertTool(activities: ChatActivity[], item: ChatActivity): ChatActivity[] {
  const idx = activities.findIndex(
    (a) => a.kind === "tool" && a.toolCallId === item.toolCallId,
  );
  if (idx >= 0) {
    const next = [...activities];
    const previous = next[idx];
    next[idx] = {
      ...previous,
      ...item,
      title: item.title ?? previous.title,
      status: item.status ?? previous.status,
      text: item.text ?? previous.text,
    };
    return next;
  }
  return [...activities, item];
}

export type SystemNotice = { id: string; content: string };

export function pushNotice(
  notices: SystemNotice[],
  seq: { n: number },
  content: string,
): SystemNotice[] {
  return [...notices, { id: `sys-${nextSeq(seq)}`, content }];
}
