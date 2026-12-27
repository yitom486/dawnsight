import { Minus, Plus, Sparkles } from "lucide-react";
import { useState } from "react";

import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@dawnsight/ui/collapsible";
import type { AssistantAction } from "@dawnsight/chat-ui/assistantBlocks";
import { ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";
import { cn } from "@dawnsight/ui/utils";

import type { CompanionTaskId } from "./CompanionQuickActions";
import { WatchFeedView } from "./WatchFeedView";

const STORAGE_KEY = "dawnsight-companion-header-expanded-v2";

function readInitialExpanded(): boolean {
  // In the stacked layout the composer shares the space below the video.
  const defaultExpanded = window.innerWidth >= 710 && window.innerHeight >= 540;
  try {
    const preference = localStorage.getItem(STORAGE_KEY);
    return preference === null ? defaultExpanded : preference === "1";
  } catch {
    return defaultExpanded;
  }
}

type Props = {
  onSelectTask: (taskId: CompanionTaskId) => void;
  quickActionsDisabled?: boolean;
  onAssistantAction?: (action: AssistantAction) => void;
};

/**
 * 置顶的观剧助手手风琴：观剧流上下文 + 快捷操作收进一个
 * 可展开/收缩的块，小窗口首次打开时收起为单行，不属于下方聊天滚动流。
 * 自由聊天就是直接在输入框提问，不再有单独的模式切换。
 */
export function CompanionHeaderPanel({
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
    <ChatColumn
      className="shrink-0 border-b border-border py-2"
      data-companion-header
    >
      {/* 整行即开关：点标题、副标题、图标任意处都展开/收起，右端 +/- 只是视觉指示。 */}
      <Collapsible open={expanded} onOpenChange={handleExpandedChange}>
        <CollapsibleTrigger
          aria-label={expanded ? "收起观剧助手" : "展开观剧助手"}
          title={expanded ? "收起观剧上下文与快捷操作" : "展开观剧上下文与快捷操作"}
          className={cn(
            "-mx-1 flex w-[calc(100%+0.5rem)] items-center gap-2 rounded-md px-1 py-0.5 text-left",
            "transition-colors hover:bg-muted/40",
            "focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
          )}
        >
          <Sparkles className="size-3.5 shrink-0 text-primary" aria-hidden />
          <span className="min-w-0 flex-1 truncate text-[length:var(--text-ui-meta)] font-medium text-foreground">
            AI 观剧流
          </span>
          {expanded ? (
            <Minus className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
          ) : (
            <Plus className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
          )}
        </CollapsibleTrigger>

        {expanded ? (
          <CollapsibleContent className="space-y-2 pt-2">
            <WatchFeedView
              onSelectTask={onSelectTask}
              onAssistantAction={onAssistantAction}
              quickActionsDisabled={quickActionsDisabled}
            />
          </CollapsibleContent>
        ) : null}
      </Collapsible>
    </ChatColumn>
  );
}
