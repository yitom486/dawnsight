import { useState } from "react";
import { SlidersHorizontal } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent,
  DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel,
  DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import { errorMessage } from "@/lib/format";
import { setPlayerSubtitleDelay } from "../api";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { fullscreenMenuOffset } from "./SelectionCombobox";

const sizes = [["small", "小"], ["normal", "标准"], ["large", "大"]] as const;
const positions = [["low", "靠下"], ["normal", "标准"], ["high", "靠上"]] as const;

export function SubtitleAppearanceMenu({
  fullscreen, onOpenChange,
}: { fullscreen: boolean; onOpenChange?: (open: boolean) => void }) {
  const style = useTrackStore((s) => s.captionStyle);
  const update = useTrackStore((s) => s.setCaptionStyle);
  const delay = usePlayerStore((s) => s.subtitleDelayMs ?? 0);
  const [pending, setPending] = useState(false);

  const adjust = async (delayMs: number) => {
    if (pending) return;
    setPending(true);
    const { revision } = usePlayerStore.getState();
    try {
      const applied = await setPlayerSubtitleDelay(revision, delayMs);
      if (usePlayerStore.getState().revision === revision) {
        usePlayerStore.setState({ subtitleDelayMs: applied });
      }
    } catch (error) {
      usePlayerStore.getState().setStatusMessage(errorMessage(error));
    } finally {
      setPending(false);
    }
  };

  return (
    <DropdownMenu onOpenChange={onOpenChange}>
      <DropdownMenuTrigger render={
        <Button aria-label="字幕设置" title="字幕设置" size="icon" variant="ghost"
          className="size-8 shrink-0">
          <SlidersHorizontal className="size-4" />
        </Button>
      } />
      <DropdownMenuContent side={fullscreen ? "top" : "bottom"} align="end"
        sideOffset={fullscreen ? fullscreenMenuOffset : 4}
        className="w-60 rounded-xl p-2 shadow-xl">
        <DropdownMenuGroup>
          <DropdownMenuLabel>字幕大小</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={style.size} className="grid grid-cols-3">
            {sizes.map(([value, label]) => (
              <DropdownMenuRadioItem key={value} value={value} closeOnClick={false}
                onClick={() => update({ size: value })}>{label}</DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuGroup>
          <DropdownMenuLabel>字幕位置</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={style.position} className="grid grid-cols-3">
            {positions.map(([value, label]) => (
              <DropdownMenuRadioItem key={value} value={value} closeOnClick={false}
                onClick={() => update({ position: value })}>{label}</DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuCheckboxItem checked={style.useAss !== false} closeOnClick={false}
          onCheckedChange={(useAss) => update({ useAss })}>
          使用 ASS 原始样式
        </DropdownMenuCheckboxItem>
        <DropdownMenuCheckboxItem checked={style.background} closeOnClick={false}
          onCheckedChange={(background) => update({ background })}>
          半透明底色
        </DropdownMenuCheckboxItem>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          <DropdownMenuLabel className="flex items-center justify-between">
            本片字幕时间
            <span className="font-normal tabular-nums text-muted-foreground" aria-live="polite">
              {delay === 0 ? "同步" : (delay > 0 ? "延后 " : "提前 ") + (Math.abs(delay) / 1000).toFixed(1) + " 秒"}
            </span>
          </DropdownMenuLabel>
          <div className="flex justify-between">
            <DropdownMenuItem disabled={pending || delay <= -10000} closeOnClick={false}
              onClick={() => void adjust(delay - 100)}>提前 0.1 秒</DropdownMenuItem>
            <DropdownMenuItem disabled={pending || delay >= 10000} closeOnClick={false}
              onClick={() => void adjust(delay + 100)}>延后 0.1 秒</DropdownMenuItem>
          </div>
          <DropdownMenuItem disabled={pending || delay === 0} closeOnClick={false}
            onClick={() => void adjust(0)}>重置字幕时间</DropdownMenuItem>
        </DropdownMenuGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
