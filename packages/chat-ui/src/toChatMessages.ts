import type { AcpMessageAttachment, ChatMessage } from "@yitom/chat-core";

import { isToolRunning } from "./activityStatus";
import {
  presentChatActivities,
  type ChatPresentationMode,
} from "./presentationPolicy";
import type { ChatTurn } from "./types";

export interface ChatNotice {
  id: string;
  content: string;
}

export interface TurnsToChatMessagesOptions {
  notices?: readonly ChatNotice[];
  presentationMode?: ChatPresentationMode;
}

const DEFAULT_PRESENTATION_MODE: ChatPresentationMode =
  import.meta.env?.DEV ? "development" : "release";

export function normalizeToolStatus(status?: string): string {
  switch (status) {
    case "running":
    case "in_progress":
      return "in_progress";
    case "pending":
      return "pending";
    case "completed":
    case "success":
      return "completed";
    case "failed":
    case "error":
      return "failed";
    case "cancelled":
      return "cancelled";
    default:
      return status?.trim() || "unknown";
  }
}

/** Extract the originating Dawnsight `ChatTurn.id` from a projected `ChatMessage.id`. */
export function turnIdFromMessageId(messageId: string): string | null {
  if (messageId.endsWith(":user")) {
    return messageId.slice(0, -":user".length);
  }
  if (messageId.endsWith(":agent")) {
    return messageId.slice(0, -":agent".length);
  }
  const activityMarker = messageId.indexOf(":activity:");
  if (activityMarker > 0) {
    return messageId.slice(0, activityMarker);
  }
  return null;
}

function toAttachments(turn: ChatTurn): AcpMessageAttachment[] | undefined {
  if (!turn.images || turn.images.length === 0) return undefined;
  return turn.images.map((image) => ({
    id: image.id,
    kind: "image",
    name: "发送的图片",
    mimeType: image.mimeType,
    previewUrl: image.dataUrl,
  }));
}

export function turnsToChatMessages(
  turns: readonly ChatTurn[],
  options: TurnsToChatMessagesOptions = {},
): ChatMessage[] {
  const mode = options.presentationMode ?? DEFAULT_PRESENTATION_MODE;
  const messages: ChatMessage[] = [];

  for (const notice of options.notices ?? []) {
    if (!notice.content.trim()) continue;
    messages.push({
      id: `notice:${notice.id}`,
      role: "system",
      text: notice.content,
      createdAt: 0,
    });
  }

  for (const turn of turns) {
    const attachments = toAttachments(turn);
    if (turn.userText.trim().length > 0 || (attachments?.length ?? 0) > 0) {
      messages.push({
        id: `${turn.id}:user`,
        role: "user",
        text: turn.userText,
        createdAt: 0,
        ...(attachments ? { attachments } : {}),
      });
    }

    const safeActivities = presentChatActivities(turn.activities, mode);
    const turnStreaming = turn.status === "streaming";
    for (const activity of safeActivities) {
      if (activity.kind === "tool") {
        messages.push({
          id: `${turn.id}:activity:${activity.id}`,
          role: "tool",
          text: activity.text ?? "",
          createdAt: 0,
          streaming: turnStreaming && isToolRunning(activity.status),
          toolCallId: activity.toolCallId ?? activity.id,
          toolTitle: activity.title ?? "工具调用",
          toolStatus: normalizeToolStatus(activity.status),
          ...(activity.text ? { toolContentText: activity.text } : {}),
          turnEnded: !turnStreaming,
        });
      } else if (activity.kind === "thought") {
        messages.push({
          id: `${turn.id}:activity:${activity.id}`,
          role: "thought",
          text: activity.text?.trim() || "…",
          createdAt: 0,
          streaming: turnStreaming,
        });
      } else {
        messages.push({
          id: `${turn.id}:activity:${activity.id}`,
          role: "plan",
          text: activity.text ?? "",
          createdAt: 0,
          streaming: turnStreaming,
          toolTitle: activity.title ?? "处理计划",
        });
      }
    }

    const shouldEmitAgent =
      turnStreaming ||
      turn.status === "error" ||
      turn.answer.trim().length > 0 ||
      Boolean(turn.annotationProposal) ||
      Boolean(turn.annotationProposalSaved);
    if (shouldEmitAgent) {
      messages.push({
        id: `${turn.id}:agent`,
        role: "agent",
        text: turn.answer,
        createdAt: 0,
        streaming: turnStreaming,
      });
    }
  }

  return messages;
}
