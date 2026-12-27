import type { ChatMessage } from "@yitom/chat-core";
import type { ChatActivity } from "./types";

/** Public chat presentation differs by build, never by individual component. */
export type ChatPresentationMode = "development" | "release";

const BUILTIN_SAFE_TOOL_NAMES = new Set([
  "execute_code",
  "code_mode",
  "run_code",
  "web_search",
  "search_web",
  "read_file",
  "view_image",
  "commandexecution",
  "shell",
  "bash",
  "grep",
  "search",
]);

const DEFAULT_THOUGHT_FALLBACK = "正在梳理剧情内容";
const DEFAULT_PLAN_FALLBACK = "正在规划分析步骤";
const TITLE_SUMMARY_SEPARATOR = " · ";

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

function stripToolNamespace(raw: string): string {
  const trimmed = raw.trim();
  const match = /^(?:mcp__[a-z0-9_-]+__|[a-z0-9_-]+[/:.])(.+)$/i.exec(trimmed);
  return match?.[1]?.trim() || trimmed;
}

export function safeToolIdentifierForFields(
  title?: string | null,
  toolCallId?: string | null,
): string | null {
  for (const candidate of [title, toolCallId]) {
    const raw = candidate?.trim() ?? "";
    if (!raw) continue;
    // Strip any already-appended safe summary suffix before checking identifier.
    const head = raw.split(TITLE_SUMMARY_SEPARATOR)[0]?.trim() ?? raw;
    const normalized = stripToolNamespace(head);
    if (/^(?:dawnsight|lumina|mcp|acp)_[a-z0-9_]{1,96}$/i.test(normalized)) {
      return normalized;
    }
    if (BUILTIN_SAFE_TOOL_NAMES.has(normalized.toLowerCase())) {
      return normalized;
    }
  }
  return null;
}

export function containsLocalPath(text: string): boolean {
  return (
    /(?:^|\s)[a-z]:[\\/]/i.test(text) ||
    /(?:^|\s)\/(?:home|users|tmp|var|etc|opt|mnt|private)\//i.test(text) ||
    text.includes("\\\\")
  );
}

function containsUnsafeTechnicalContent(text: string): boolean {
  const lower = text.toLowerCase();
  if (
    containsLocalPath(text) ||
    /\bstderr\b|\bstdout\b|\bstack trace\b|\bjson schema\b|\bsystem prompt\b/i.test(
      lower,
    ) ||
    /^\s*[{[]/.test(text)
  ) {
    return true;
  }
  return false;
}

/**
 * Sanitize a short tool input/action summary so release UI can show concrete
 * business context (e.g. episode number, character name, time span) while
 * strictly blocking paths, raw JSON payloads, or diagnostics.
 */
export function sanitizeToolSummary(raw?: string | null): string | undefined {
  if (!raw) return undefined;
  const collapsed = raw.replace(/\s+/g, " ").trim();
  if (!collapsed || collapsed.length > 120) return undefined;
  if (containsUnsafeTechnicalContent(collapsed)) return undefined;
  if (
    collapsed === "正在执行" ||
    collapsed === "执行完成" ||
    collapsed === "执行未完成" ||
    collapsed === "等待执行" ||
    collapsed === "已取消"
  ) {
    return undefined;
  }
  return collapsed;
}

/**
 * Sanitize free-form agent thought / plan text for display.
 *
 * Strips local paths, JSON dumps, stderr, and internal prompt/schema mentions
 * while letting real user-facing reasoning and plan steps come through so the
 * user can tell what the agent is actually working on.
 */
export function sanitizeActivityText(
  raw: string | null | undefined,
  fallback: string = DEFAULT_THOUGHT_FALLBACK,
): string {
  if (!raw) return fallback;
  const trimmed = raw.trim();
  if (!trimmed || containsUnsafeTechnicalContent(trimmed)) {
    return fallback;
  }
  // Replace any leaked raw tool identifiers with friendly Chinese verbs.
  const replaced = trimmed.replace(
    /\b(?:mcp__[a-z0-9_-]+__)?(?:dawnsight|lumina)_[a-z0-9_]{1,96}\b/gi,
    (match) => releaseToolVerb(stripToolNamespace(match)),
  );
  const cleaned = replaced.replace(/\s+/g, " ").trim();
  if (!cleaned) return fallback;
  return cleaned.length > 240 ? `${cleaned.slice(0, 240)}…` : cleaned;
}

function truncateSummaryForTitle(summary: string, maxChars = 36): string {
  const chars = Array.from(summary);
  if (chars.length <= maxChars) return summary;
  return `${chars.slice(0, maxChars).join("")}…`;
}

function splitExistingTitleSummary(existingTitle?: string): {
  baseTitle?: string;
  existingSummary?: string;
} {
  if (!existingTitle) return {};
  const idx = existingTitle.indexOf(TITLE_SUMMARY_SEPARATOR);
  if (idx < 0) return { baseTitle: existingTitle };
  const baseTitle = existingTitle.slice(0, idx).trim();
  const existingSummary = sanitizeToolSummary(
    existingTitle.slice(idx + TITLE_SUMMARY_SEPARATOR.length),
  );
  return { baseTitle, existingSummary };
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
  const { baseTitle, existingSummary } = splitExistingTitleSummary(
    message.toolTitle,
  );
  const identifier = safeToolIdentifierForFields(
    message.toolName ?? baseTitle ?? message.toolTitle,
    message.toolCallId,
  );
  const safeStatus = safeToolStatus(message.toolStatus);
  const status = safeStatus ? normalizeToolStatus(safeStatus) : "unknown";
  const businessSummary =
    sanitizeToolSummary(message.toolContentText) ?? existingSummary;

  const baseLabel =
    mode === "development"
      ? identifier
        ? `工具：${identifier}`
        : "工具调用"
      : releaseToolLabel(identifier, safeStatus, baseTitle);
  const toolTitle = businessSummary
    ? `${baseLabel}${TITLE_SUMMARY_SEPARATOR}${truncateSummaryForTitle(businessSummary)}`
    : baseLabel;

  const summary =
    mode === "development"
      ? businessSummary ?? debugToolSummary(safeStatus)
      : businessSummary;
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
 * for diagnosis; release mode receives a business-facing action label plus
 * strictly sanitized business scope context.
 */
export function presentChatActivities(
  activities: readonly ChatActivity[],
  mode: ChatPresentationMode,
): ChatActivity[] {
  return activities.map((activity) => {
    if (activity.kind === "tool") {
      const { baseTitle, existingSummary } = splitExistingTitleSummary(
        activity.title,
      );
      const identifier = safeToolIdentifier(activity);
      const businessSummary =
        sanitizeToolSummary(activity.text) ?? existingSummary;
      const baseLabel =
        mode === "development"
          ? identifier
            ? `工具：${identifier}`
            : "工具调用"
          : releaseToolLabel(identifier, activity.status, baseTitle);
      return {
        id: activity.id,
        kind: "tool",
        ...(activity.toolCallId ? { toolCallId: activity.toolCallId } : {}),
        title: businessSummary
          ? `${baseLabel}${TITLE_SUMMARY_SEPARATOR}${truncateSummaryForTitle(businessSummary)}`
          : baseLabel,
        status: safeToolStatus(activity.status),
        text:
          mode === "development"
            ? businessSummary ?? debugToolSummary(activity.status)
            : businessSummary,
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
            : DEFAULT_PLAN_FALLBACK,
      };
    }

    return {
      id: activity.id,
      kind: "thought",
      title: "思路整理",
      text:
        mode === "development"
          ? "正在整理回答思路"
          : DEFAULT_THOUGHT_FALLBACK,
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
  "检索剧情档案",
  "记录剧情记忆",
  "检索人物跨集线索",
  "读取分集台词",
  "读取全剧分集列表",
  "读取剧集背景",
  "搜索本集台词",
  "读取该段台词",
  "读取字幕台词",
  "收听原声音频",
  "观看原生视频",
  "分析画面",
  "分析音频信号",
  "定位播放进度",
  "收集章节台词",
  "查阅展示说明",
  "整理视频章节",
  "获取播放位置",
  "读取剧集信息",
  "整理批注",
  "批量编排工具",
  "联网检索资料",
  "读取媒体资源",
  "执行本地分析",
  "处理剧情任务",
] as const;

function releaseToolVerb(
  identifier: string | null,
  existingTitle?: string,
): string {
  const value = identifier?.toLowerCase() ?? "";
  if (value.includes("get_display_guide")) {
    return "查阅展示说明";
  }
  if (value.includes("query_story")) {
    return "检索剧情档案";
  }
  if (value.includes("record_story_memory")) {
    return "记录剧情记忆";
  }
  if (value.includes("entity_timeline")) {
    return "检索人物跨集线索";
  }
  if (value.includes("episode_transcript")) {
    return "读取分集台词";
  }
  if (value.includes("episode_index")) {
    return "读取全剧分集列表";
  }
  if (value.includes("library_context")) {
    return "读取剧集背景";
  }
  if (value.includes("search_transcript")) {
    return "搜索本集台词";
  }
  if (value.includes("transcript_window")) {
    return "读取该段台词";
  }
  if (value.includes("capture_audio_clip")) {
    return "收听原声音频";
  }
  if (value.includes("capture_video_clip")) {
    return "观看原生视频";
  }
  if (value.includes("audio_marks")) {
    return "分析音频信号";
  }
  if (value.includes("seek_playback")) {
    return "定位播放进度";
  }
  if (value.includes("collect_chapter_evidence")) {
    return "收集章节台词";
  }
  if (
    value.includes("chapter_outline") ||
    value.includes("chapter_draft") ||
    value.includes("finalize_chapter")
  ) {
    return "整理视频章节";
  }
  if (value.includes("transcript") || value.includes("subtitle")) {
    return "读取字幕台词";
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
  if (
    value.includes("execute_code") ||
    value.includes("code_mode") ||
    value.includes("run_code")
  ) {
    return "批量编排工具";
  }
  if (value.includes("web_search") || value.includes("search_web")) {
    return "联网检索资料";
  }
  if (value.includes("read_file") || value.includes("view_image")) {
    return "读取媒体资源";
  }
  if (
    value.includes("commandexecution") ||
    value === "shell" ||
    value === "bash"
  ) {
    return "执行本地分析";
  }
  if (existingTitle) {
    for (const verb of RELEASE_VERBS) {
      if (existingTitle.includes(verb)) return verb;
    }
  }
  return "处理剧情任务";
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
