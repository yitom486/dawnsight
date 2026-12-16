import { useState } from "react";
import { Play } from "lucide-react";

import { resolveEpisodeFile } from "@/features/library/api";
import { usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import { useProgressStore } from "@dawnsight/player-ui";
import { Button } from "@dawnsight/ui/button";
import { cn } from "@dawnsight/ui/utils";

import type { StoryEvidence } from "../types";

export function formatEpisodeMoment(
  season: number,
  episode: number,
  ms: number,
  precise = false,
): string {
  const ep = String(episode).padStart(2, "0");
  const prefix = season > 1 ? `第${season}季 第${ep}集` : `第 ${ep} 集`;
  const fraction = precise && ms % 1000 ? "." + String(ms % 1000).padStart(3, "0") : "";
  return `${prefix} · ${formatTime(ms)}${fraction}`;
}

type StoryEvidenceRowProps = {
  evidence: StoryEvidence;
  currentSeason: number;
  currentEpisode: number;
  compact?: boolean;
  readOnly?: boolean;
};

/**
 * Clickable story evidence jump button.
 *
 * Same episode seeks immediately; cross-episode evidence resolves the target
 * file and asks for an inline confirmation before switching media (never uses
 * a modal overlay that could collide with the native libmpv HWND).
 */
export function StoryEvidenceRow({
  evidence,
  currentSeason,
  currentEpisode,
  compact = false,
  readOnly = false,
}: StoryEvidenceRowProps) {
  const currentFile = usePlayerStore((s) => s.currentFile);
  const [confirmPath, setConfirmPath] = useState<string | null>(null);
  const [jumping, setJumping] = useState(false);
  const [jumpError, setJumpError] = useState<string | null>(null);

  const isSameEpisode =
    evidence.season === currentSeason && evidence.episode === currentEpisode;
  const label = formatEpisodeMoment(
    evidence.season,
    evidence.episode,
    evidence.startMs,
  );

  if (readOnly) {
    return (
      <p className="text-[11px] text-muted-foreground">
        {label}{!compact && evidence.quote ? ` “${evidence.quote}”` : ""}
      </p>
    );
  }

  const handleClick = () => {
    setJumpError(null);
    if (isSameEpisode) {
      void usePlayerStore.getState().seek(evidence.startMs);
      return;
    }
    if (!currentFile) {
      setJumpError("当前未打开本地视频，无法跨集跳转。");
      return;
    }
    setJumping(true);
    void resolveEpisodeFile(currentFile, evidence.season, evidence.episode)
      .then((targetPath) => {
        if (targetPath === currentFile) {
          void usePlayerStore.getState().seek(evidence.startMs);
          setConfirmPath(null);
        } else {
          setConfirmPath(targetPath);
        }
      })
      .catch((error: unknown) => {
        setJumpError(errorMessage(error));
      })
      .finally(() => {
        setJumping(false);
      });
  };

  const handleConfirmSwitch = () => {
    if (!confirmPath) return;
    setJumping(true);
    setJumpError(null);
    void (async () => {
      try {
        const store = usePlayerStore.getState();
        if (store.currentFile) {
          useProgressStore
            .getState()
            .saveProgress(store.currentFile, store.replay?.returnMs ?? store.currentTimeMs);
        }
        const opened = await store.openPath(confirmPath, {
          rebuildPlaylist: true,
        });
        if (!opened) return;
        await store.seek(evidence.startMs);
        setConfirmPath(null);
      } catch (error: unknown) {
        setJumpError(errorMessage(error));
      } finally {
        setJumping(false);
      }
    })();
  };

  return (
    <div className="space-y-1">
      <div className="flex flex-wrap items-center gap-1.5">
        <Button
          type="button"
          size="sm"
          variant="ghost"
          disabled={jumping}
          onClick={handleClick}
          title={
            isSameEpisode
              ? `跳转到 ${label}`
              : `切换分集并跳转到 ${label}`
          }
          className={cn(
            "h-auto min-w-0 justify-start gap-1 rounded px-1.5 py-0.5 text-[11px] font-medium text-primary hover:bg-primary/10 hover:text-primary",
            compact && "px-1",
          )}
        >
          <Play className="size-2.5 shrink-0 fill-current" />
          <span className="truncate">{label}</span>
        </Button>
        {evidence.quote && !compact ? (
          <span className="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">
            “{evidence.quote}”
          </span>
        ) : null}
      </div>

      {confirmPath ? (
        <div className="flex flex-wrap items-center gap-1.5 rounded-md border border-border bg-muted/40 px-2 py-1 text-[11px]">
          <span className="text-muted-foreground">
            切换到第 {String(evidence.episode).padStart(2, "0")} 集并保存当前进度？
          </span>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            disabled={jumping}
            className="h-5 px-2 text-[11px]"
            onClick={handleConfirmSwitch}
          >
            切换并跳转
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={jumping}
            className="h-5 px-1.5 text-[11px]"
            onClick={() => setConfirmPath(null)}
          >
            取消
          </Button>
        </div>
      ) : null}

      {jumpError ? (
        <p className="text-[11px] text-destructive" role="alert">
          {jumpError}
        </p>
      ) : null}
    </div>
  );
}
