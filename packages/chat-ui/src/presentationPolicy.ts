import type { ChatMessage } from "@yitom/chat-core";
import type { ChatActivity } from "./types";

/** Public chat presentation differs by build, never by individual component. */
export type ChatPresentationMode = "development" | "release";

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

export function safeToolIdentifierForFields(
  title?: string | null,
  toolCallId?: string | null,
): string | null {
  for (const candidate of [title, toolCallId]) {
    const value = candidate?.trim() ?? "";
    if (/^(?:dawnsight|lumina|mcp|acp)_[a-z0-9_]{1,96}$/i.test(value)) {
      return value;
    }
  }
  return null;
}

/**
 * Idempotent `@yitom/chat-core` `ChatMessage` projection hook for
 * `createChatSessionStore({ enrichToolMessage })`. Only allowlisted tool
 * identifiers are retained in `toolName`, and all raw payloads/paths/diffs
 * are stripped so repeated `finishTurn` passes never leak or drift.
 */
export function presentToolMessage(
  message: ChatMessage,
  mode: ChatPresentationMode,
): ChatMessage {
  if (message.role !== "tool") return message;
  const identifier = safeToolIdentifierForFields(
    message.toolName ?? message.toolTitle,
    message.toolCallId,
  );
  const safeStatus = safeToolStatus(message.toolStatus);
  const status = safeStatus ? normalizeToolStatus(safeStatus) : "unknown";
  const toolTitle =
    mode === "development"
      ? identifier
        ? `工具：${identifier}`
        : "工具调用"
      : releaseToolLabel(identifier, safeStatus, message.toolTitle);
  const summary =
    mode === "development" ? debugToolSummary(safeStatus) : undefined;
  return {
    id: message.id,
    role: "tool",
    toolCallId: message.toolCallId,
    toolKind: message.toolKind,
    toolStatus: status,
    toolTitle,
    ...(mode === "development" && identifier ? { toolName: identifier } : {}),
    ...(summary ? { toolContentText: summary } : {}),
    text: summary ?? "",
    createdAt: message.createdAt,
    ...(message.updatedAt !== undefined ? { updatedAt: message.updatedAt } : {}),
    ...(message.streaming !== undefined ? { streaming: message.streaming } : {}),
    ...(message.turnEnded !== undefined ? { turnEnded: message.turnEnded } : {}),
    ...(message.presentResult !== undefined
      ? { presentResult: message.presentResult }
      : {}),
  };
}

/**
 * A closed, safe projection of an ACP activity for the WebView.
 *
 * Raw ACP titles and details may contain parameters, file paths, JSON-RPC
 * payloads, or implementation errors. They intentionally do not cross this
 * boundary. Development mode keeps an allowlisted technical tool identifier
 * for diagnosis; release mode receives only a business-facing state.
 */
export function presentChatActivities(
  activities: readonly ChatActivity[],
  mode: ChatPresentationMode,
): ChatActivity[] {
  return activities.map((activity) => {
    if (activity.kind === "tool") {
      const identifier = safeToolIdentifier(activity);
      return {
        id: activity.id,
        kind: "tool",
        ...(activity.toolCallId ? { toolCallId: activity.toolCallId } : {}),
        title:
          mode === "development"
            ? identifier
              ? `工具：${identifier}`
              : "工具调用"
            : releaseToolLabel(identifier, activity.status),
        status: safeToolStatus(activity.status),
        text: mode === "development" ? debugToolSummary(activity.status) : undefined,
      };
    }

    if (activity.kind === "plan") {
      return {
        id: activity.id,
        kind: "plan",
        title: "处理计划",
        text:
          mode === "development"
            ? "正在规划处理步骤"
            : "正在分析该段内容",
      };
    }

    return {
      id: activity.id,
      kind: "thought",
      title: "思路整理",
      text:
        mode === "development"
          ? "正在整理回答思路"
          : "正在分析该段内容",
    };
  });
}

function safeToolIdentifier(activity: ChatActivity): string | null {
  return safeToolIdentifierForFields(activity.title, activity.toolCallId);
}

function releaseToolLabel(
  identifier: string | null,
  status?: string,
  existingTitle?: string,
): string {
  const verb = releaseToolVerb(identifier, existingTitle);
  switch (status) {
    case "completed":
    case "success":
      return `已${verb}`;
    case "cancelled":
      return `已取消${verb}`;
    case "failed":
    case "error":
      return `未能${verb}`;
    case "running":
    case "in_progress":
      return `正在${verb}`;
    case "pending":
      return `等待${verb}`;
    default:
      // F7：未知状态绝不能声称正在执行——运行与未知必须分开。
      return `${verb}（状态未知）`;
  }
}

const RELEASE_VERBS = [
  "读取该段台词",
  "分析画面",
  "获取播放位置",
  "读取剧集信息",
  "整理批注",
] as const;

function releaseToolVerb(
  identifier: string | null,
  existingTitle?: string,
): string {
  const value = identifier?.toLowerCase() ?? "";
  if (value.includes("transcript") || value.includes("subtitle")) {
    return "读取该段台词";
  }
  if (value.includes("frame") || value.includes("capture")) {
    return "分析画面";
  }
  if (value.includes("playback") || value.includes("position")) {
    return "获取播放位置";
  }
  if (value.includes("library") || value.includes("episode")) {
    return "读取剧集信息";
  }
  if (value.includes("annotation") || value.includes("note")) {
    return "整理批注";
  }
  if (existingTitle) {
    for (const verb of RELEASE_VERBS) {
      if (existingTitle.includes(verb)) return verb;
    }
  }
  return "分析该段内容";
}

function safeToolStatus(status?: string): string | undefined {
  switch (status) {
    case "pending":
    case "running":
    case "in_progress":
    case "completed":
    case "success":
    case "failed":
    case "error":
    case "cancelled":
      return status;
    default:
      return undefined;
  }
}

function debugToolSummary(status?: string): string | undefined {
  switch (status) {
    case "pending":
      return "等待执行";
    case "running":
    case "in_progress":
      return "正在执行";
    case "completed":
    case "success":
      return "执行完成";
    case "failed":
    case "error":
      return "执行未完成";
    case "cancelled":
      return "已取消";
    default:
      return undefined;
  }
}
