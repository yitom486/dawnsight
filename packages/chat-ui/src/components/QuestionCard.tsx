import { useMemo, type ReactNode } from "react";

import type {
  AssistantAction,
  QuestionCardBlock,
} from "../assistantBlocks";
import { questionCardBlockToGenUi } from "./assistantBlocksToGenUi";
import { DawnsightGenUiBlock } from "./genUiCatalog";

type Props = {
  block: QuestionCardBlock;
  onAction?: (action: AssistantAction) => void;
  density?: "default" | "compact";
  renderMarkdown?: (markdown: string) => ReactNode;
};

export function QuestionCard({
  block,
  onAction,
  density = "default",
  renderMarkdown,
}: Props) {
  const result = useMemo(
    () => questionCardBlockToGenUi(block, density),
    [block, density],
  );
  return (
    <DawnsightGenUiBlock
      result={result}
      actions={block.options}
      onAction={onAction}
      renderMarkdown={renderMarkdown}
    />
  );
}
