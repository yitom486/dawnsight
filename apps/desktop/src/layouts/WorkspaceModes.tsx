import { BookOpenText, Columns3, MonitorPlay } from "lucide-react";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { ChatToggleButton } from "@dawnsight/chat-ui/components/ChatToggleButton";
import { Button } from "@dawnsight/ui/button";
import { useUiStore } from "@/features/player/uiStore";
import { PAIRED_MIN_WIDTH, usePairAvailable, usePairedWorkspace } from "./useRightPanelSize";

const modeStyle = "h-7 w-auto gap-1.5 rounded-md px-3 text-xs text-muted-foreground hover:text-foreground aria-pressed:bg-surface-overlay aria-pressed:text-foreground aria-pressed:shadow-sm max-[760px]:w-8 max-[760px]:px-0";

/** Changing workspace only changes the available space around the live surface. */
export function WorkspaceModes() {
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const closeChat = useChatUiStore((s) => s.closeChat);
  const openChat = useChatUiStore((s) => s.openChat);
  const reading = useUiStore((s) => s.sidebarOpen);
  const settings = useUiStore((s) => s.sidebarTab === "settings");
  const setSidebarOpen = useUiStore((s) => s.setSidebarOpen);
  const paired = usePairedWorkspace();
  const canPair = usePairAvailable();

  const selectPanel = (open: boolean) => {
    closeChat();
    setSidebarOpen(open);
  };

  return (
    <div
      role="group"
      aria-label="窗口布局"
      className="mr-2 flex items-center gap-0.5 rounded-lg border border-border bg-background p-0.5 max-[560px]:mr-0"
    >
      <Button
        variant="ghost"
        type="button"
        className={modeStyle}
        aria-pressed={!settings && !reading && !chatOpen}
        aria-label="观影"
        title="观影 · 收起侧面板"
        onClick={() => selectPanel(false)}
      >
        <MonitorPlay />
        <span className="max-[760px]:hidden">观影</span>
      </Button>
      <Button
        variant="ghost"
        type="button"
        className={modeStyle}
        aria-pressed={!settings && reading && !chatOpen}
        aria-label="阅读"
        title="阅读 · 展开工作区"
        onClick={() => selectPanel(true)}
      >
        <BookOpenText />
        <span className="max-[760px]:hidden">阅读</span>
      </Button>
      {!settings && (
        <>
          <ChatToggleButton
            className={modeStyle}
            showLabel
            onSelectSolo={paired ? () => setSidebarOpen(false) : undefined}
          />
          <span
            className="flex max-[760px]:hidden"
            title={canPair ? "并排显示阅读工具和 AI 对话" : `窗口宽度达到 ${PAIRED_MIN_WIDTH} 像素后可并排显示`}
          >
            <Button
              variant="ghost"
              type="button"
              className={modeStyle}
              aria-pressed={paired}
              disabled={!canPair}
              onClick={() => {
                if (paired) return selectPanel(true);
                setSidebarOpen(true, true);
                openChat();
              }}
            >
              <Columns3 />
              并排
            </Button>
          </span>
        </>
      )}
    </div>
  );
}
