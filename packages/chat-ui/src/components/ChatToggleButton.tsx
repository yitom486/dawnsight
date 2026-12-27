import { Sparkles } from "lucide-react";

import { Button, Tooltip, TooltipContent, TooltipTrigger, cn } from "@dawnsight/ui";

import { useChatUiStore } from "../chatUiStore";

/** In a split workspace the AI mode button expands chat into the single dock. */
export function ChatToggleButton({
  className,
  showLabel,
  onSelectSolo,
}: {
  className?: string;
  showLabel?: boolean;
  onSelectSolo?: () => void;
}) {
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const toggleChat = useChatUiStore((s) => s.toggleChat);

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant={chatOpen && !onSelectSolo ? "secondary" : "ghost"}
            size="icon"
            className={cn("size-8", className)}
            aria-label={onSelectSolo ? "仅显示 AI 对话" : chatOpen ? "收起 AI 对话" : "打开 AI 对话"}
            aria-pressed={chatOpen && !onSelectSolo}
            onClick={onSelectSolo ?? toggleChat}
          >
            <Sparkles className="size-4 text-ai" />
            {showLabel && <span className="max-[760px]:hidden">AI 对话</span>}
          </Button>
        }
      />
      <TooltipContent>
        {onSelectSolo ? "仅显示 AI 对话" : chatOpen ? "收起对话 (Esc)" : "AI 对话"}
      </TooltipContent>
    </Tooltip>
  );
}
