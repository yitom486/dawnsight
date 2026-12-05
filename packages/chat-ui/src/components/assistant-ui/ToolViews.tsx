/**
 * Adapted visual reference from Beautiful UI (https://www.beautifului.dev/,
 * MIT © 2026 Shane Levine, https://www.beautifului.dev/license) — implemented
 * with Dawnsight shared primitives; not verbatim upstream source.
 *
 * Chat-ui binding for the props-only `community-ai` blocks. This layer resolves
 * display status text via the existing `activityStatus.ts`/`toolStatus.ts`
 * helpers and renders REAL activity data only:
 *
 * - Tool results come from the bound `ChatActivity` (already-merged business
 *   text in `activity.text`, never raw JSON). The integrator (message layer)
 *   looks the activity up by toolCallId from the bound host message and passes
 *   it here as `activity` — these components never look anything up and never
 *   start tool execution.
 * - Failures show the fixed business hint from `toolFailureHint` (never
 *   technical details); the toggle/detail labels below preserve the current
 *   `ChatActivityFeed` copy and are overridable via props.
 * - Approval routing preserves the `PermissionPrompt` contract: the option
 *   whose kind starts with "allow" approves, the option whose kind includes
 *   "reject"/"deny" rejects; `onApprove`/`onReject` are integrator-provided.
 */
import { useId, useState } from "react";
import {
  BeuiAgentProgress,
  BuiApprovalCard,
  BuiThinking,
  useElapsedSeconds,
} from "@yitom/chat-ui";

import { ContextCard } from "@dawnsight/ui/community-ai/context-card";
import { TaskRow } from "@dawnsight/ui/community-ai/task-row";
import { ToolChip } from "@dawnsight/ui/community-ai/tool-chip";
import type { ToolStatusTone } from "@dawnsight/ui/community-ai/tool-chip";

import { isToolRunning } from "../../activityStatus";
import {
  isToolCancelled,
  isToolFailed,
  isToolSucceeded,
  parseToolDetail,
  toolFailureHint,
  toolStatusLabel,
} from "../../toolStatus";
import type { ChatActivity, PermissionOption } from "../../types";

export type ToolActivityViewProps = {
  /** Real bound activity (looked up by toolCallId by the message layer). */
  activity: ChatActivity;
  defaultExpanded?: boolean;
  /** Toggle copy; defaults preserve the current activity-feed wording. */
  expandLabel?: string;
  collapseLabel?: string;
  failureExpandLabel?: string;
};

/**
 * Collapsed `ToolChip` ↔ expanded `TaskRow` for one tool activity. The detail
 * is the real activity text (failure business hint first, else parsed detail);
 * when there is no detail the chip renders without a toggle. Never executes.
 */
export function ToolActivityView({
  activity,
  defaultExpanded = false,
  expandLabel = "查看输出",
  collapseLabel = "收起",
  failureExpandLabel = "查看原因",
}: ToolActivityViewProps) {
  const [expanded, setExpanded] = useState(defaultExpanded);
  const title = activity.title ?? activity.toolCallId ?? "";
  const status = toolStatusLabel(activity.status);
  const tone = toStatusTone(activity.status);
  const failed = isToolFailed(activity.status);
  const detail = toolFailureHint(activity.status, activity.text) ??
    parseToolDetail(activity.text);

  if (!expanded || !detail) {
    return (
      <ToolChip
        title={title}
        status={status}
        tone={tone}
        expanded={false}
        onToggle={detail ? () => setExpanded(true) : undefined}
      />
    );
  }
  return (
    <TaskRow
      title={title}
      status={status}
      tone={tone}
      detail={detail}
      expanded
      onToggle={(open) => {
        if (!open) setExpanded(false);
      }}
      expandLabel={failed ? failureExpandLabel : expandLabel}
      collapseLabel={collapseLabel}
    />
  );
}

function toStatusTone(status?: string): ToolStatusTone {
  if (status === "pending") return "pending";
  if (isToolRunning(status)) return "running";
  if (isToolSucceeded(status)) return "success";
  if (isToolFailed(status)) return "failed";
  if (isToolCancelled(status)) return "cancelled";
  return "unknown";
}

export type ApprovalViewProps = {
  /** Prompt title composed by the caller (approval subject). */
  title: string;
  /** Permission options, mapped 1:1 to card actions. */
  options: PermissionOption[];
  /** While the integrator's response call is in flight. */
  busy?: boolean;
  /** Integrator-provided; follows the PermissionPrompt contract. */
  onApprove: (optionId: string) => void;
  /** Integrator-provided; follows the PermissionPrompt contract. */
  onReject: (optionId: string | null) => void;
  /**
   * Fallback button labels when an option arrives without a name (ACP normally
   * provides names). The integrator passes the current copy (允许 / 拒绝).
   */
  approveFallbackLabel?: string;
  rejectFallbackLabel?: string;
};

/**
 * Wraps `@yitom/chat-ui`'s `BuiApprovalCard`. Options map 1:1; deny-kind
 * options route to `onReject`, everything else routes to `onApprove`.
 * Never calls the permission transport directly — that stays integrator-owned.
 */
export function ApprovalView({
  title,
  options,
  busy = false,
  onApprove,
  onReject,
  approveFallbackLabel,
  rejectFallbackLabel,
}: ApprovalViewProps) {
  return (
    <BuiApprovalCard
      title={title}
      busy={busy}
      requestKey={title}
      options={options.map((option) => ({
        id: option.optionId,
        label:
          option.name?.trim() ||
          (isDenyOption(option)
            ? (rejectFallbackLabel ?? "")
            : (approveFallbackLabel ?? "")) ||
          (isAllowOption(option)
            ? "允许"
            : isDenyOption(option)
              ? "拒绝"
              : "选择此项"),
        kind: option.kind ?? undefined,
      }))}
      onSelect={(optionId) => {
        const selected = options.find((item) => item.optionId === optionId);
        if (!selected) {
          onReject(null);
          return;
        }
        if (isDenyOption(selected)) {
          onReject(selected.optionId);
        } else {
          onApprove(selected.optionId);
        }
      }}
      onCancel={() => onReject(null)}
    />
  );
}

/** Same allow/deny matching as `PermissionPrompt` (kind-prefix protocol). */
function isAllowOption(option: PermissionOption): boolean {
  return option.kind?.startsWith("allow") ?? false;
}

function isDenyOption(option: PermissionOption): boolean {
  return (
    option.kind?.includes("reject") === true ||
    option.kind?.includes("deny") === true
  );
}

export type ContextViewProps = {
  anchorMs: number;
  /** Caller-provided label (timestamp text + short description). */
  label: string;
  /** Integrator-owned seek. */
  onSeek: (anchorMs: number) => void;
};

/** Time-reference chip; seeking stays integrator-owned. */
export function ContextView({ anchorMs, label, onSeek }: ContextViewProps) {
  return <ContextCard anchorMs={anchorMs} label={label} onSeek={onSeek} />;
}

export type ThoughtTraceViewProps = {
  /** Projected header copy ("思考"/"计划" fallbacks resolved by caller). */
  title: string;
  /** Safety-projected body text (already redacted upstream where required). */
  text: string;
  /** Running run: shimmer title + expanded trace. */
  live?: boolean;
  defaultExpanded?: boolean;
};

/**
 * Thinking-trace row, verbatim-adapted from the upstream Thinking header +
 * expand pattern (sparkle, shimmer-while-working, rotating chevron,
 * grid-rows expand, rail). What it never takes from upstream: the timed
 * staging sequence, the variant picker, and fabricated durations
 * ("Thought for 4 seconds") — rows render only caller-provided projected
 * copy, all visible at once, expanded by default while running.
 */
export function ThoughtTraceView({
  title,
  text,
  live = false,
  defaultExpanded,
}: ThoughtTraceViewProps) {
  const [manualExpanded, setManualExpanded] = useState<boolean | null>(null);
  const partKey = useId();
  const autoExpanded = defaultExpanded ?? live;
  const expanded = manualExpanded ?? autoExpanded;
  return (
    <BuiThinking
      state={live ? "running" : "done"}
      titleActive={title}
      titleDone={title}
      rows={[]}
      expanded={expanded}
      onToggle={() => setManualExpanded((current) => !(current ?? autoExpanded))}
      partKey={partKey}
      body={
        <p className="whitespace-pre-wrap break-words py-1 text-[length:var(--text-chat-meta)] leading-relaxed text-muted-foreground">
          {text}
        </p>
      }
    />
  );
}

export type LoadingStateViewProps = {
  /** Real run-state copy (waitingLabel output). */
  label: string;
};

/** Waiting row: pixel grid + label + honest mount-clock. */
export function LoadingStateView({ label }: LoadingStateViewProps) {
  const [startedAt] = useState(() => Date.now());
  const elapsedSeconds = useElapsedSeconds(startedAt, true);
  return (
    <div className="chat-status-enter">
      <BeuiAgentProgress
        label={label}
        elapsedSeconds={elapsedSeconds}
        running
      />
    </div>
  );
}
