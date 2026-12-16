import { useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { startReplay, usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import type { ReplayPreview } from "../types";

export function ReplayAnswer({ replay }: { replay: ReplayPreview }) {
  const active = usePlayerStore((s) => Boolean(s.replay));
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const play = async (index?: number) => {
    setPending(true);
    setError("");
    try {
      await startReplay(replay.id, index);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setPending(false);
    }
  };
  return (
    <div className="flex min-w-0 flex-col items-start gap-1 text-xs">
      {replay.segments.length > 0 && (
        <Button size="sm" variant="secondary" disabled={pending || active} onClick={() => void play()}>
          看原片 · {replay.segments.length} 段 · {(replay.totalMs / 1000).toFixed(1)} 秒
        </Button>
      )}
      {replay.segments.map((item, index) => (
        <Button
          key={`${item.episode?.join("-") ?? "local"}-${item.startMs}-${item.endMs}`}
          className="h-auto max-w-full whitespace-normal text-left text-xs font-normal"
          variant="ghost"
          size="sm"
          disabled={pending || active}
          onClick={() => void play(index)}
        >
          <span className="shrink-0 tabular-nums text-muted-foreground">
            {item.episode ? `第${item.episode[0]}季 第${item.episode[1]}集` : "本集字幕"} {formatTime(item.startMs)}–{formatTime(item.endMs)}
          </span>
          <span className="line-clamp-2">{item.quote}</span>
        </Button>
      ))}
      {replay.omissions.length > 0 && (
        <p className="text-muted-foreground">已省略 {replay.omissions.length} 段，{[...new Set(replay.omissions)].join("，")}</p>
      )}
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </div>
  );
}
