import { useMemo, type ReactNode } from "react";

import type {
  AssistantAction,
  WatchFeedCardBlock,
} from "../assistantBlocks";
import { watchFeedCardBlockToGenUi } from "./assistantBlocksToGenUi";
import { DawnsightGenUiBlock } from "./genUiCatalog";

type Props = {
  block: WatchFeedCardBlock;
  onAction?: (action: AssistantAction) => void;
  density?: "default" | "compact";
  /** Injected markdown renderer (with citation linkify); falls back to plain text. */
  renderMarkdown?: (markdown: string) => ReactNode;
};

export function WatchFeedCard({
  block,
  onAction,
  density = "default",
  renderMarkdown,
}: Props) {
  const result = useMemo(
    () => watchFeedCardBlockToGenUi(block, density),
    [block, density],
  );
  return (
    <DawnsightGenUiBlock
      result={result}
      actions={block.actions}
      onAction={onAction}
      renderMarkdown={renderMarkdown}
    />
  );
}
