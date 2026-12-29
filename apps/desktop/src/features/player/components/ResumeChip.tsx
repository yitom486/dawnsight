/** MX Player-style resume chip: overlay only — must not reflow PlayerBar. */

import { useEffect } from "react";
import { X } from "lucide-react";

import { formatTime } from "@/lib/format";
import { Button } from "@dawnsight/ui/button";
import { cn } from "@dawnsight/ui/utils";

import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";

const AUTO_DISMISS_MS = 4_000;

export function ResumeChip() {
  const toast = usePlayerStore((s) => s.resumeToast);
  const underlay = usePlayerStore((s) => s.underlay);
  const cinema = useUiStore((s) => s.fullscreen);
  const dismissResumeToast = usePlayerStore((s) => s.dismissResumeToast);
  const restartFromBeginning = usePlayerStore((s) => s.restartFromBeginning);

  useEffect(() => {
    if (!toast) return;
    const id = window.setTimeout(() => {
      dismissResumeToast();
    }, AUTO_DISMISS_MS);
    return () => window.clearTimeout(id);
  }, [toast, dismissResumeToast]);

  if (!toast) return null;

  return (
    <div
      data-resume-chip=""
      className={cn(
        "pointer-events-none absolute inset-x-0 z-40 flex items-center justify-center",
        underlay ? "bottom-full mb-3 group-has-[[data-seek-preview-placement=above]]/cinema:hidden" : "inset-y-0",
      )}
      role="status"
    >
      <div
        className={cn(
          "pointer-events-auto flex max-w-full items-center gap-2 rounded-md border px-2.5 py-1 text-xs shadow-md",
          cinema
            ? "border-player-control/50 bg-player-surface/85 text-player-control-foreground backdrop-blur-sm"
            : "border-border/80 bg-muted/95 text-secondary-foreground",
        )}
      >
        <span className="truncate text-muted-foreground">
          已从 {formatTime(toast.positionMs)} 继续
        </span>
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="h-6 shrink-0 px-2 text-xs"
          onClick={() => void restartFromBeginning()}
        >
          从头播放
        </Button>
        <Button
          type="button"
          size="sm"
          variant="ghost"
          className="h-6 w-6 shrink-0 rounded p-0.5 text-muted-foreground"
          aria-label="关闭"
          onClick={() => dismissResumeToast()}
        >
          <X className="size-3.5" />
        </Button>
      </div>
    </div>
  );
}
