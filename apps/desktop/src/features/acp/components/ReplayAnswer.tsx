import { useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { startReplay, usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import type { WatchedPreview } from "../api";
import type { ReplayPreview } from "../types";

export function ReplayAnswer({ replay, interpretation }: {
  replay: ReplayPreview;
  interpretation?: WatchedPreview["interpretation"];
}) {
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
      {interpretation?.length ? (
        <section aria-label="AI 解读" className="mb-2 w-full space-y-3">
          <p className="font-medium text-muted-foreground">AI 解读 · 推断请对照{replay.segments.some((s) => s.visual) ? "原片" : "原句"}</p>
          {interpretation.map(({ text, sources }, i) => (
            <div key={i} className="space-y-1">
              <p className="text-sm leading-relaxed whitespace-pre-wrap wrap-anywhere">{text}</p>
              <div className="flex flex-wrap gap-1">
                {sources.map(number => {
                  const item = replay.segments[number - 1];
                  if (!item) return null;
                  return (
                    <Button key={number} size="sm" variant="outline"
                      className="h-6 px-2 text-xs tabular-nums"
                      aria-label={`回看原句 ${number}，${item.quote}`}
                      disabled={pending || active} onClick={() => void play(number - 1)}>
                      原句 {number}
                    </Button>
                  );
                })}
              </div>
            </div>
          ))}
        </section>
      ) : null}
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
            {interpretation?.length ? `${index + 1} · ` : ""}
            {item.episode ? `第${item.episode[0]}季 第${item.episode[1]}集${item.visual ? " · 已取帧" : ""}` : item.visual ? "本集画面" : "本集字幕"} {formatTime(item.startMs)}–{formatTime(item.endMs)}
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
