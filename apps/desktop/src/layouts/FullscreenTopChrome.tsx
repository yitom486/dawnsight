import type { HTMLAttributes } from "react";

import { ChatToggleButton } from "@dawnsight/chat-ui/components/ChatToggleButton";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { cn } from "@dawnsight/ui/utils";
import { playerStatusText } from "@/features/player/components/playerStatusText";
import { fileName, usePlayerStore } from "@/features/player/store";
import { FullscreenToggleButton } from "./AppShell";

type Props = HTMLAttributes<HTMLDivElement> & {
  overlay: boolean;
  visible: boolean;
};

/** The native child consumes mouse events over video. In that mode a small
 * in-flow header stays reachable, including when the bottom controls recede. */
export function FullscreenTopChrome({ overlay, visible, ...interactions }: Props) {
  const title = usePlayerStore((s) => s.replay?.episodeLabel || fileName(s.currentFile));
  const status = usePlayerStore((s) => s.status);
  const rate = usePlayerStore((s) => s.rate);
  const index = usePlayerStore((s) => s.replay ? -1 : s.playlistIndex);
  const total = usePlayerStore((s) => s.playlist.length);
  const chat = useChatUiStore((s) => s.chatOpen);

  return (
    <div
      role="group"
      aria-label="全屏顶部控制区"
      data-visible={!overlay || visible}
      className={cn(
        "@container/cinema z-30 shrink-0 text-player-control-foreground",
        overlay
          ? "pointer-events-none absolute inset-x-0 top-0 bg-linear-to-b from-player-surface/85 via-player-surface/45 to-transparent pb-8 motion-safe:transition-opacity motion-safe:duration-200"
          : "relative order-first bg-player-chrome",
        overlay && !visible && "opacity-0",
      )}
      {...(!overlay ? interactions : {})}
    >
      <div className={cn(
        "flex items-center gap-3 px-3 @[640px]/cinema:px-6 @[1024px]/cinema:px-9",
        overlay ? "pt-3 @[640px]/cinema:pt-5" : "h-12",
      )}>
        <div className={cn("min-w-0 flex-1", !overlay && "flex items-center gap-4")}>
          <p className={cn(
            "truncate font-semibold",
            overlay ? "text-base @[640px]/cinema:text-xl" : "text-sm",
          )}>{title || "Dawnsight"}</p>
          {title && (
            <div className={cn(
              "flex shrink-0 items-center gap-2 text-xs text-player-control-foreground/80",
              overlay ? "mt-1" : "@max-[540px]/cinema:hidden",
            )}>
              <span className="size-1.5 rounded-full bg-playback-accent" aria-hidden />
              {playerStatusText(status, { hasMedia: true })}
              {rate !== 1 && <span className="tabular-nums">{rate}×</span>}
              {total > 1 && index >= 0 && index < total && (
                <span className="border-l border-player-control-foreground/30 pl-2 tabular-nums">
                  {index + 1} / {total}
                </span>
              )}
            </div>
          )}
        </div>
        {!chat && (
          <span aria-hidden className="hidden text-xs text-player-control-foreground/70 @[640px]/cinema:inline">
            Esc 退出全屏
          </span>
        )}
        <div
          className={cn(
            "flex shrink-0 items-center gap-1 rounded-xl border border-player-control-foreground/15 bg-player-surface/50 p-0.5 backdrop-blur-md",
            overlay && visible && "pointer-events-auto",
          )}
          {...(overlay ? interactions : {})}
        >
          <ChatToggleButton className="text-player-control-foreground hover:bg-player-control-hover" />
          <FullscreenToggleButton />
        </div>
      </div>
    </div>
  );
}
