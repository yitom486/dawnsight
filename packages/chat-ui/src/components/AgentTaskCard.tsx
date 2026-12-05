import { useMemo } from "react";

import type { AgentTaskStatusBlock } from "../assistantBlocks";
import { agentTaskBlockToGenUi } from "./assistantBlocksToGenUi";
import { DawnsightGenUiBlock } from "./genUiCatalog";

type Props = {
  block: AgentTaskStatusBlock;
};

export function AgentTaskCard({ block }: Props) {
  const result = useMemo(() => agentTaskBlockToGenUi(block), [block]);
  return <DawnsightGenUiBlock result={result} />;
}
