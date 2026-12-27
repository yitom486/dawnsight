import { useEffect, useRef, useState } from "react";
import { errorMessage } from "@/lib/format";

import { respondAcpPermission } from "../api";
import type { PendingPermission } from "../types";
import { ApprovalView } from "@dawnsight/chat-ui/components/chat/ToolViews";

type Props = {
  profileId: string;
  queue: readonly PendingPermission[];
  onDone: (requestId: string) => void;
};

/**
 * 审批提示：同样的 `PendingPermission` 契约（allow 前缀批准、
 * reject/deny 否决，缺名回退文案），视觉走社区 Approval 卡。
 */
export function PermissionPrompt({ queue, onDone, profileId }: Props) {
  const [selected, select] = useState<string>();
  const index = Math.max(
    0,
    queue.findIndex((item) => item.requestId === selected),
  );
  const pending = queue[index];
  if (!pending) return null;
  return (
    <RequestCard
      key={pending.requestId}
      profileId={profileId}
      pending={pending}
      index={index}
      queue={queue}
      onDone={onDone}
      select={select}
    />
  );
}

function RequestCard({
  profileId,
  pending,
  index,
  queue,
  onDone,
  select,
}: Props & {
  pending: PendingPermission;
  index: number;
  select: (id: string) => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const responding = useRef(false);
  const currentRequest = useRef(pending.requestId);
  currentRequest.current = pending.requestId;
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  const respond = (optionId: string | null) => {
    if (responding.current) return;
    responding.current = true;
    const requestId = pending.requestId;
    setBusy(true);
    setError(null);
    void respondAcpPermission(requestId, optionId, profileId)
      .then(() => {
        // The profile controller outlives its card when the user switches away.
        onDone(requestId);
      })
      .catch((err) => {
        if (mounted.current && currentRequest.current === requestId)
          setError(errorMessage(err));
      })
      .finally(() => {
        responding.current = false;
        if (mounted.current && currentRequest.current === requestId)
          setBusy(false);
      });
  };
  return (
    <div className="space-y-2">
      <ApprovalView
        requestKey={pending.requestId}
        queueIndex={index}
        queueTotal={queue.length}
        onPrev={() => {
          if (!responding.current && index > 0)
            select(queue[index - 1].requestId);
        }}
        onNext={() => {
          if (!responding.current && index + 1 < queue.length)
            select(queue[index + 1].requestId);
        }}
        title={`需要你的审批：${pending.title ?? pending.toolCallId ?? "工具调用"}`}
        options={pending.options}
        busy={busy}
        approveFallbackLabel="允许"
        rejectFallbackLabel="拒绝"
        onApprove={(optionId) => respond(optionId)}
        onReject={(optionId) => respond(optionId)}
      />
      {error ? (
        <p role="alert" className="break-words text-xs text-destructive">
          {error}
        </p>
      ) : null}
    </div>
  );
}
