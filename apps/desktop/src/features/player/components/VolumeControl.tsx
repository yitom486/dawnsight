import { useRef, useState } from "react";
import { Volume2, VolumeX } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import { PlayerSlider } from "./PlayerSlider";
import { cn } from "@dawnsight/ui/utils";

import { usePlayerStore } from "../store";

type Props = {
  /** Icon + vertical slider on hover (stays inside bottom HTML chrome). */
  variant?: "horizontal" | "hover-vertical";
  className?: string;
  onHoverChange?: (hovering: boolean) => void;
};

export function VolumeControl({
  variant = "horizontal",
  className,
  onHoverChange,
}: Props) {
  const volume = usePlayerStore((s) => s.volume);
  const setVolume = usePlayerStore((s) => s.setVolume);
  const [dragging, setDragging] = useState(false);
  const [draft, setDraft] = useState(volume);
  const dragVolume = useRef(volume);

  const shown = dragging ? draft : volume;
  const muted = shown <= 0;

  const muteToggle = () => void setVolume(muted ? 100 : 0);

  if (variant === "hover-vertical") {
    return (
      <div
        className={cn("group/vol relative flex shrink-0 items-end", className)}
        onMouseEnter={() => onHoverChange?.(true)}
        onMouseLeave={() => onHoverChange?.(false)}
      >
        <div
          className={cn(
            "mr-1 flex h-0 items-center overflow-hidden opacity-0 transition-all duration-200",
            "group-hover/vol:h-20 group-hover/vol:opacity-100",
            dragging && "h-20 opacity-100",
          )}
        >
          <PlayerSlider
            orientation="vertical"
            className="h-20 w-4"
            min={0}
            max={100}
            step={1}
            value={shown}
            onValueChange={(value) => {
              const next = Array.isArray(value) ? (value[0] ?? 0) : value;
              dragVolume.current = next;
              setDragging(true);
              setDraft(next);
            }}
            onValueCommitted={(value) => {
              const next = Array.isArray(value) ? (value[0] ?? dragVolume.current) : value;
              setDragging(false);
              void setVolume(next);
            }}
            aria-label="音量"
          />
        </div>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          className="size-8 text-player-control-foreground hover:bg-player-control-hover/60"
          aria-label={muted ? "取消静音" : "静音"}
          onClick={muteToggle}
        >
          {muted ? (
            <VolumeX className="size-4" />
          ) : (
            <Volume2 className="size-4" />
          )}
        </Button>
      </div>
    );
  }

  return (
    <div className={cn("flex w-36 items-center gap-1", className)} title="↑ / ↓ 调整音量">
      <Button
        type="button"
        variant="ghost"
        size="icon"
        className="size-8 shrink-0"
        aria-label={muted ? "取消静音" : "静音"}
        aria-keyshortcuts="M"
        title={muted ? "取消静音 (M)" : "静音 (M)"}
        onClick={muteToggle}
      >
        {muted ? (
          <VolumeX className="size-4" />
        ) : (
          <Volume2 className="size-4" />
        )}
      </Button>
      <PlayerSlider
        className="min-w-0 flex-1 @max-[600px]/player:hidden"
        tone="neutral"
        min={0}
        max={100}
        step={1}
        value={shown}
        onValueChange={(value) => {
          const next = Array.isArray(value) ? (value[0] ?? 0) : value;
          dragVolume.current = next;
          setDragging(true);
          setDraft(next);
        }}
        onValueCommitted={(value) => {
          const next = Array.isArray(value) ? (value[0] ?? dragVolume.current) : value;
          setDragging(false);
          void setVolume(next);
        }}
        aria-label="音量"
      />
    </div>
  );
}
