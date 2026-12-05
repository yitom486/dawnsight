import { invoke } from "@tauri-apps/api/core";
import { useQuery } from "@tanstack/react-query";
import { Gauge } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import { cn } from "@dawnsight/ui/utils";

type QuotaWindow = {
  label: string;
  group?: string | null;
  percentLeft: number;
  windowDurationMins?: number | null;
  resetsAt?: string | number | null;
};

type Quota = {
  status: "ok" | "warning" | "exhausted";
  windows: QuotaWindow[];
};

function resetLabel(value: QuotaWindow["resetsAt"]): string | null {
  if (value == null) return null;
  const timestamp =
    typeof value === "number"
      ? (value < 1e12 ? value * 1000 : value)
      : /^\d{4}-\d{2}-\d{2}T/.test(value) ? Date.parse(value) : NaN;
  if (!Number.isFinite(timestamp)) return typeof value === "string" ? value : null;
  return new Intl.DateTimeFormat("zh-CN", {
    month: "numeric",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  }).format(timestamp);
}

function formatWindowLabel(window: QuotaWindow): string {
  const duration = window.windowDurationMins;
  if (duration === 300) return "5 小时";
  if (duration === 1440) return "每日";
  if (duration === 10080) return "每周";
  return window.label;
}

/** Does not probe without a live chat session, start a provider CLI itself,
 * or render an error for providers without a subscription quota. */
export function AcpQuotaBadge({
  profileId,
  sessionId,
  busy,
}: {
  profileId: string;
  sessionId: string;
  busy: boolean;
}) {
  const query = useQuery({
    queryKey: ["acp-quota", profileId, sessionId],
    enabled: !busy,
    queryFn: () =>
      invoke<Quota | null>("acp_session_quota", { profileId, sessionId }),
    retry: false,
    staleTime: 60_000,
    refetchInterval: busy ? false : 120_000,
    refetchOnWindowFocus: false,
  });
  const quota = query.isError ? null : query.data;
  if (!quota || !Array.isArray(quota.windows)) return null;
  if (quota.windows.length === 0 && quota.status === "ok") return null;
  const lowest = quota.windows.reduce<QuotaWindow | null>(
    (previous, window) => !previous || window.percentLeft < previous.percentLeft ? window : previous,
    null,
  );
  const exhausted = quota.status === "exhausted" || lowest?.percentLeft === 0;
  const warning = quota.status === "warning" || (lowest?.percentLeft ?? 100) <= 15;
  const badge = exhausted
    ? "额度用尽"
    : lowest ? `${Math.floor(lowest.percentLeft)}%` : "额度受限";

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className={cn(
              "h-7 gap-1 px-1.5 text-[length:var(--text-ui-label)] tabular-nums",
              exhausted ? "text-destructive" : warning ? "text-warning" : "text-muted-foreground",
            )}
            aria-label={`Agent 使用额度：${badge}`}
          >
            <Gauge aria-hidden className="size-3.5 shrink-0" />
            {badge}
          </Button>
        }
      />
      <DropdownMenuContent align="end" className="z-[100] min-w-44">
        <DropdownMenuGroup>
          <DropdownMenuLabel>Agent 使用额度</DropdownMenuLabel>
          <DropdownMenuSeparator />
          {quota.windows.length ? (
            <ul className="space-y-2 px-2 py-1.5 text-xs">
              {quota.windows.map((window, index) => {
                const reset = resetLabel(window.resetsAt);
                return (
                  <li key={`${window.group ?? ""}:${window.label}:${index}`}>
                    <div className="flex items-center justify-between gap-3">
                      <span>{window.group ? `${window.group} · ` : ""}{formatWindowLabel(window)}</span>
                      <span className="tabular-nums">{Math.floor(window.percentLeft)}% 剩余</span>
                    </div>
                    {reset ? <div className="text-muted-foreground">{reset} 重置</div> : null}
                  </li>
                );
              })}
            </ul>
          ) : (
            <p className="px-2 py-1.5 text-xs text-muted-foreground">{badge}</p>
          )}
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
