import { Sparkles } from "lucide-react";
import { useState, type ReactNode } from "react";

import { Button } from "@dawnsight/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@dawnsight/ui/collapsible";
import type { AssistantAction } from "@dawnsight/chat-ui/assistantBlocks";
import { ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";

import type { CompanionTaskId } from "./CompanionQuickActions";
import { WatchFeedView } from "./WatchFeedView";

const STORAGE_KEY = "dawnsight-companion-header-expanded-v2";

function readInitialExpanded(): boolean {
  try {
    return localStorage.getItem(STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

type Props = {
  renderHeader: (trigger: ReactNode) => ReactNode;
  onSelectTask: (taskId: CompanionTaskId) => void;
  quickActionsDisabled?: boolean;
  onAssistantAction?: (action: AssistantAction) => void;
};

/** 开关在对话工具栏内，内容单独占位，收起时不挂载观剧流。 */
export function CompanionHeaderPanel({
  renderHeader,
  onSelectTask,
  quickActionsDisabled,
  onAssistantAction,
}: Props) {
  const [expanded, setExpanded] = useState(readInitialExpanded);

  const handleExpandedChange = (next: boolean) => {
    setExpanded(next);
    try {
      localStorage.setItem(STORAGE_KEY, next ? "1" : "0");
    } catch {
      // 忽略持久化失败，保持本次内存状态。
    }
  };

  return (
    <Collapsible className="contents" open={expanded} onOpenChange={handleExpandedChange}>
      {renderHeader(
        <CollapsibleTrigger
          render={<Button size="icon" variant={expanded ? "secondary" : "ghost"} />}
          aria-label={expanded ? "收起观剧助手" : "展开观剧助手"}
          title={expanded ? "收起 AI 观剧流" : "展开 AI 观剧流与快捷操作"}
          className="size-7 @[400px]/toolbar:w-auto @[400px]/toolbar:gap-1.5 @[400px]/toolbar:px-2"
        >
          <Sparkles className="size-3.5 shrink-0 text-primary" aria-hidden />
          <span className="hidden text-xs @[400px]/toolbar:inline">AI 观剧流</span>
        </CollapsibleTrigger>,
      )}
      {expanded ? (
        <CollapsibleContent className="shrink-0">
          <ChatColumn className="border-b border-border py-2" data-companion-header>
            <WatchFeedView
              onSelectTask={onSelectTask}
              onAssistantAction={onAssistantAction}
              quickActionsDisabled={quickActionsDisabled}
            />
          </ChatColumn>
        </CollapsibleContent>
      ) : null}
    </Collapsible>
  );
}
