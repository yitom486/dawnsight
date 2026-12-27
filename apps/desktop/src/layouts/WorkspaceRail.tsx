import type { LucideIcon } from "lucide-react";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { Button } from "@dawnsight/ui/button";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@dawnsight/ui/tooltip";
import { cn } from "@dawnsight/ui/utils";

import type { SidebarTab } from "@/features/player";

export type WorkspaceRailItem = {
  id: SidebarTab;
  label: string;
  icon: LucideIcon;
};

type WorkspaceRailProps = {
  items: readonly WorkspaceRailItem[];
  activeTab: SidebarTab | null;
  horizontal?: boolean;
  paired?: boolean;
  onSelect: (tab: SidebarTab) => void;
};

const shortLabels: Partial<Record<SidebarTab, string>> = {
  playlist: "选集",
  story: "剧情",
  online: "在线",
};

export function WorkspaceRail({ items, activeTab, horizontal, paired, onSelect }: WorkspaceRailProps) {
  const closeChat = useChatUiStore((state) => state.closeChat);

  return (
    <nav
      aria-label="工作区导航"
      className={cn(
        "relative z-10 flex shrink-0 items-center border-border bg-sidebar px-1.5 [scrollbar-width:none]",
        horizontal
          ? "h-11 w-full justify-center-safe overflow-x-auto border-b py-1"
          : "w-16 flex-col gap-1 overflow-y-auto border-r py-3",
      )}
    >
      {items.map(({ id, label, icon: Icon }) => {
        const selected = activeTab === id;
        return (
          <div
            key={id}
            className={cn(
              horizontal ? "min-w-8 max-w-16 flex-1" : "w-full",
              !horizontal && id === "library" && "mt-1.5 border-t border-border pt-2.5",
              !horizontal && id === "settings" && "mt-auto pt-2",
            )}
          >
            <Tooltip>
              <TooltipTrigger
                render={
                  <Button
                    type="button"
                    variant="ghost"
                    className={cn(
                      "relative w-full flex-col gap-1 rounded-xl p-0 text-[11px] font-medium motion-reduce:transition-none",
                      horizontal ? "h-9" : "h-13 [@media(max-height:600px)]:h-9",
                      selected
                        ? "bg-ai/15 text-ai hover:bg-ai/20 hover:text-ai"
                        : "text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
                    )}
                    aria-label={label}
                    aria-pressed={selected}
                    aria-current={selected ? "page" : undefined}
                    data-active={selected}
                    onClick={() => {
                      if (!paired || id === "settings") closeChat();
                      onSelect(id);
                    }}
                  >
                    <Icon className="size-[18px]" strokeWidth={1.7} />
                    <span className={horizontal ? "sr-only" : "[@media(max-height:600px)]:sr-only"}>
                      {shortLabels[id] ?? label}
                    </span>
                  </Button>
                }
              />
              <TooltipContent side={horizontal ? "top" : "right"}>{label}</TooltipContent>
            </Tooltip>
          </div>
        );
      })}
    </nav>
  );
}
