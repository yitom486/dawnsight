import { FolderOpen, Link2, MoreHorizontal, Square } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";

import { usePlayerStore } from "../store";

export function PlaybackActions({
  onOpenChange,
  onOpenOnline,
}: {
  onOpenChange: (open: boolean) => void;
  onOpenOnline: () => void;
}) {
  const underlay = usePlayerStore((s) => s.underlay);
  const busy = usePlayerStore((s) => s.busy);
  const idle = usePlayerStore((s) => s.status === "Idle");
  const openFile = usePlayerStore((s) => s.openFile);
  const stop = usePlayerStore((s) => s.stop);
  const actions = [
    { label: "打开文件", icon: FolderOpen, disabled: busy, run: openFile },
    { label: "打开在线视频", icon: Link2, disabled: false, run: onOpenOnline },
    { label: "停止", icon: Square, disabled: busy || idle, run: stop },
  ];

  // A popup above a native child window would be obscured by the video.
  if (!underlay) {
    return (
      <div className="flex shrink-0 items-center @[560px]/player:border-l @[560px]/player:border-player-control @[560px]/player:pl-1">
        {actions.map(({ label, icon: Icon, disabled, run }) => (
          <Button key={label} type="button" variant="ghost" size="icon"
            className="size-7 @[560px]/player:size-8" aria-label={label} title={label}
            disabled={disabled} onClick={() => void run()}>
            <Icon className="size-4" />
          </Button>
        ))}
      </div>
    );
  }

  return (
    <DropdownMenu onOpenChange={onOpenChange}>
      <DropdownMenuTrigger render={
        <Button type="button" variant="ghost" size="icon" className="size-8 shrink-0"
          title="更多播放操作" aria-label="更多播放操作">
          <MoreHorizontal />
        </Button>
      } />
      <DropdownMenuContent side="top" align="end" sideOffset={8}>
        {actions.map(({ label, icon: Icon, disabled, run }) => (
          <DropdownMenuItem key={label} disabled={disabled} onClick={() => void run()}>
            <Icon className="size-4" />
            {label}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
