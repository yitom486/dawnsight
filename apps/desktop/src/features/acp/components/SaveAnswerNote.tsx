import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { Button } from "@dawnsight/ui/button";
import { errorMessage, formatTime } from "@/lib/format";

import { createNote } from "@/features/notes/api";
import { notesKey } from "@dawnsight/query-keys";
import { usePlayerStore } from "@/features/player";
import { normalizeChatAnswer } from "../shortcutOutput";
import type { ChatTurn } from "../types";

/**
 * Save any done answer as a note (two-step inline confirm, no dialog over
 * video). Reuses the confirm-before-write chain; QuickNoteDialog keeps its
 * live-position semantics untouched.
 *
 * QueryClient is only touched inside the mounted confirm step, so turns
 * rendered without a query context (tests, history previews) keep working.
 */
export function SaveAnswerNote({ turn }: { turn: ChatTurn }) {
  const [confirming, setConfirming] = useState(false);
  const [saved, setSaved] = useState(false);

  if (turn.status !== "done" || !turn.answer.trim()) return null;
  const visible = normalizeChatAnswer(turn);
  if (typeof visible === "string" && visible !== turn.answer) return null;
  if (saved) {
    return (
      <p className="text-[11px] text-success">
        已保存为批注
      </p>
    );
  }
  if (!confirming) {
    return (
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="h-7 rounded-none px-1 py-0 text-[11px] font-normal text-muted-foreground hover:bg-transparent hover:text-foreground"
        onClick={() => setConfirming(true)}
      >
        存为批注
      </Button>
    );
  }
  return (
    <ConfirmSaveNote
      turn={turn}
      onSaved={() => {
        setConfirming(false);
        setSaved(true);
      }}
      onCancel={() => setConfirming(false)}
    />
  );
}

function ConfirmSaveNote({
  turn,
  onSaved,
  onCancel,
}: {
  turn: ChatTurn;
  onSaved: () => void;
  onCancel: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const queryClient = useQueryClient();
  const anchorMs = turn.anchorMs;
  const mediaPath = turn.evidenceMediaPath;
  if (!mediaPath || anchorMs == null) return <span>缺少原视频或提问位置，无法保存</span>;

  return (
    <span className="inline-flex flex-wrap items-center gap-1 text-[11px]">
      <span className="text-muted-foreground">
        保存到 {formatTime(anchorMs)} 的批注？
      </span>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="h-7 rounded-none px-1 py-0 font-medium text-info hover:bg-transparent hover:text-info-foreground disabled:opacity-50"
        disabled={busy}
        onClick={() => {
          void (async () => {
            const live = usePlayerStore.getState();
            if (live.currentFile !== mediaPath || (live.mediaVersion ?? undefined) !== turn.evidenceMediaVersion) {
              setError("请先打开提问时的原视频");
              return;
            }
            setBusy(true);
            setError(null);
            try {
              await createNote({
                mediaPath,
                positionMs: anchorMs,
                body: turn.answer.trim(),
                includeQuotes: false,
              });
              await queryClient.invalidateQueries({
                queryKey: notesKey(mediaPath),
              });
              onSaved();
            } catch (cause) {
              setError(errorMessage(cause));
            } finally {
              setBusy(false);
            }
          })();
        }}
      >
        {busy ? "保存中…" : "保存"}
      </Button>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="h-7 rounded-none px-1 py-0 text-[11px] font-normal text-muted-foreground hover:bg-transparent hover:text-foreground"
        disabled={busy}
        onClick={onCancel}
      >
        取消
      </Button>
      {error ? <span className="text-destructive">{error}</span> : null}
    </span>
  );
}
