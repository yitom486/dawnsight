import { useQuery } from "@tanstack/react-query";

import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";

import { Button } from "@dawnsight/ui/button";
import { errorMessage } from "@/lib/format";
import { acpQueryKeys } from "@/features/acp/queries";
import { getAcpStatus } from "@/features/acp/api";
import { AgentSettingsPanel } from "@/features/acp/components/AgentSettingsPanel";
import { profilesSignature } from "@dawnsight/chat-ui/profilesSignature";

export function AiAutomationSettingsPanel() {
  const activeProfileId = useAcpProfilesStore((state) => state.activeProfileId);
  const profiles = useAcpProfilesStore((state) => state.profiles);
  const statusQuery = useQuery({
    queryKey: acpQueryKeys.status(activeProfileId, profilesSignature(profiles)),
    queryFn: () =>
      getAcpStatus(profilesHintFromStore(activeProfileId, profiles)),
    staleTime: 15_000,
  });

  if (statusQuery.isPending) {
    return <p role="status" className="text-sm text-muted-foreground">正在读取助手配置…</p>;
  }

  return (
    <>
      {statusQuery.isError && (
        <div className="mb-3 flex flex-wrap items-center gap-2">
          <p role="alert" className="text-sm text-destructive">{errorMessage(statusQuery.error)}</p>
          <Button size="sm" variant="outline" onClick={() => void statusQuery.refetch()}>重试</Button>
        </div>
      )}
      {statusQuery.data && <AgentSettingsPanel status={statusQuery.data} />}
    </>
  );
}
