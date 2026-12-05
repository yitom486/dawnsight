import { invoke } from "@tauri-apps/api/core";
import { useQuery } from "@tanstack/react-query";
import {
  ChatQuotaBadge,
  type ChatAgentQuota,
  type ChatQuotaWindow,
} from "@yitom/chat-ui";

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

function toChatQuotaWindow(window: QuotaWindow): ChatQuotaWindow {
  return {
    label: window.label,
    percentLeft: window.percentLeft,
    ...(window.group?.trim() ? { group: window.group } : {}),
    ...(window.windowDurationMins != null
      ? { windowDurationMins: window.windowDurationMins }
      : {}),
    ...(window.resetsAt != null ? { resetsAt: window.resetsAt } : {}),
  };
}

function toChatAgentQuota(quota: Quota): ChatAgentQuota {
  const mapped = quota.windows.map(toChatQuotaWindow);
  return {
    status: quota.status,
    ...(mapped[0] ? { primaryWindow: mapped[0] } : {}),
    ...(mapped[1] ? { secondaryWindow: mapped[1] } : {}),
    ...(mapped.length > 2 ? { extraWindows: mapped.slice(2) } : {}),
  };
}

/**
 * Probes ACP provider quota only while the chat session is idle and adapts
 * the payload into `@yitom/chat-ui`'s in-flow `ChatQuotaBadge` (non-portal,
 * HWND-safe).
 */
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

  return (
    <ChatQuotaBadge
      quota={toChatAgentQuota(quota)}
      refreshing={query.isFetching}
      onRefresh={() => {
        void query.refetch();
      }}
    />
  );
}
