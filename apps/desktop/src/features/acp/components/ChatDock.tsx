import { useEffect } from "react";

import { PanelErrorBoundary } from "@/components/PanelErrorBoundary";
import { cn } from "@dawnsight/ui/utils";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { AcpPanel } from "./AcpPanel";

/** Layout dock, not a WebView overlay.
 * The libmpv HWND owns its rectangle, so chat must claim a sibling layout
 * column instead of visually floating over video pixels. It stays mounted
 * when hidden so an active ACP session survives close/reopen.
 *
 * 无标题栏：标题栏只剩静态“AI 对话”四个字（X 已删），纯占高。
 * 收起走标题栏的 AI 对话开关和 Esc；读屏用 aside 的 label。
 * 宽度由 App 行里的 RightPanelResizeHandle 统一调节（全屏单独记忆宽度）。
 */
export function ChatDock({ hidden = false, width }: { hidden?: boolean; width?: number }) {
  const chatMounted = useChatUiStore((s) => s.chatMounted);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const closeChat = useChatUiStore((s) => s.closeChat);
  const dockWidth = useChatUiStore((s) => s.dockWidth);

  useEffect(() => {
    if (!chatOpen || hidden) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (event.key === "Escape") {
        event.preventDefault();
        closeChat();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [chatOpen, closeChat, hidden]);

  if (!chatMounted) return null;

  return (
    <aside
      data-panel-boundary=""
      aria-hidden={hidden || !chatOpen}
      aria-label="AI 对话"
      inert={hidden || !chatOpen}
      className={cn(
        "@container/chat-dock relative z-10 flex min-h-0 shrink-0 flex-col overflow-hidden border-l border-border bg-card",
        "transition-colors duration-200",
        chatOpen
          ? "max-w-full max-workspace:h-[clamp(48%,22rem,62%)] max-workspace:w-full! max-workspace:border-t max-workspace:border-l-0"
          : "pointer-events-none h-0 w-0 border-l-0",
      )}
      style={chatOpen ? { width: width ?? dockWidth } : undefined}
    >
      <PanelErrorBoundary
        scope="chat-dock"
        panelLabel="对话"
        className="flex min-h-0 w-full flex-1 flex-col overflow-hidden"
      >
        <AcpPanel visible={!hidden && chatOpen} />
      </PanelErrorBoundary>
    </aside>
  );
}
