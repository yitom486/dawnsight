import { useMemo, type ReactNode } from "react";

import type {
  AssistantAction,
  StructuredResultBlock,
} from "../assistantBlocks";
import { structuredResultBlockToGenUi } from "./assistantBlocksToGenUi";
import { DawnsightGenUiBlock } from "./genUiCatalog";

type Props = {
  block: StructuredResultBlock;
  onAction?: (action: AssistantAction) => void;
  density?: "default" | "compact";
  /** Injected markdown renderer (with citation linkify); falls back to plain text. */
  renderMarkdown?: (markdown: string) => ReactNode;
};

/**
 * Render a structured contract as a document inside the conversation via
 * `@yitom/chat-ui/gen-ui` bare GenUiCard (no portal zoom, SSR-safe).
 */
export function StructuredResult({
  block,
  onAction,
  density = "default",
  renderMarkdown,
}: Props) {
  const result = useMemo(
    () => structuredResultBlockToGenUi(block, density),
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
