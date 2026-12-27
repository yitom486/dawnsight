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
  const activity = useChatUiStore((s) => s.backgroundActivity);
  const toggleChat = useChatUiStore((s) => s.toggleChat);

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            type="button"
            variant={chatOpen && !onSelectSolo ? "secondary" : "ghost"}
            size="icon"
            className={cn("relative size-8", className)}
            aria-description={activity ? `后台对话${activity}` : undefined}
            aria-label={onSelectSolo ? "仅显示 AI 对话" : chatOpen ? "收起 AI 对话" : "打开 AI 对话"}
            aria-pressed={chatOpen && !onSelectSolo}
            onClick={onSelectSolo ?? toggleChat}
          >
            <Sparkles className="size-4 text-ai" />
            {activity && (
              <span
                aria-hidden="true"
                className={cn("absolute right-0.5 top-0.5 size-2 rounded-full ring-1 ring-background",
                  activity === "回答失败" ? "bg-destructive" :
                  activity === "等待确认" ? "bg-warning" :
                  activity === "新回复" ? "bg-success" : "bg-primary")}
              />
            )}
            {showLabel && <span className="max-[760px]:hidden">AI 对话</span>}
          </Button>
        }
      />
      <TooltipContent>
        {onSelectSolo ? "仅显示 AI 对话" : chatOpen ? "收起对话 (Esc)" : "AI 对话"}
        {activity && ` · 后台对话${activity}`}
      </TooltipContent>
    </Tooltip>
  );
}
