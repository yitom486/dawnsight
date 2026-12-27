import { formatPlayerError } from "@/lib/format";
import { cn } from "@dawnsight/ui/utils";

import { fileName, usePlayerStore } from "../store";
import { playerStatusText } from "./playerStatusText";

export function StatusLine() {
  const status = usePlayerStore((s) => s.status);
  const statusMessage = usePlayerStore((s) => s.statusMessage);
  const currentFile = usePlayerStore((s) => s.currentFile);
  const error = usePlayerStore((s) => s.error);

  const mapped = playerStatusText(status, { hasMedia: currentFile != null });
  const errorText = error ? formatPlayerError(error) : null;
  // The title bar already shows the media name. Keep new notices without
  // repeating that name, a raw path, the mapped state or the error text.
  const extraMessage =
    statusMessage &&
    statusMessage !== mapped &&
    statusMessage !== errorText &&
    statusMessage !== currentFile &&
    statusMessage !== fileName(currentFile)
      ? statusMessage
      : null;
  const statusText = extraMessage ? `${mapped} · ${extraMessage}` : mapped;

  return (
    <div
      className={cn(
        "min-w-0 flex-1 text-xs leading-4 text-player-control-foreground/70",
        errorText || extraMessage
          ? "@max-[540px]/player:col-span-full @max-[540px]/player:row-start-2"
          : "@max-[540px]/player:sr-only",
      )}
    >
      <p role="status" className="truncate" title={statusText}>
        {statusText}
      </p>
      {errorText ? (
        <p role="alert" className="truncate text-destructive" title={errorText}>
          {errorText}
        </p>
      ) : null}
    </div>
  );
}
