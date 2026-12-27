import { skipToken, useQuery } from "@tanstack/react-query";
import { isRemotePath } from "@dawnsight/player-ui";
import { previewFrame } from "../api";
import { usePlayerStore } from "../store";

/** Only issue a local command after the pointer settles. Query cancellation
 * also clears the timer when the row unmounts or the gesture changes. */
function dwell(signal: AbortSignal, ms: number) {
  return new Promise<boolean>((resolve) => {
    const timer = window.setTimeout(() => {
      signal.removeEventListener("abort", cancel);
      resolve(true);
    }, ms);
    function cancel() {
      window.clearTimeout(timer);
      resolve(false);
    }
    signal.addEventListener("abort", cancel, { once: true });
    if (signal.aborted) cancel();
  });
}

async function loadPicture(revision: number, target: number, limit: number, allowFuture: boolean) {
  const frame = await previewFrame(revision, target, limit, allowFuture);
  if (!frame?.data || !Number.isSafeInteger(frame.ptsMs) ||
      frame.ptsMs < target || frame.ptsMs > limit) return null;
  return { time: frame.ptsMs, src: `data:image/jpeg;base64,${frame.data}` };
}

export function useFramePreview(targetMs: number | null, maxMs: number, allowFuture = false) {
  const revision = usePlayerStore((s) => s.revision);
  const session = usePlayerStore((s) => s.formatSession);
  const local = usePlayerStore((s) =>
    !!s.currentFile && s.sourceKind === "local" && !isRemotePath(s.currentFile) &&
    !s.replay && !s.busy && !s.error && (s.status === "Playing" || s.status === "Paused"));
  const dragging = usePlayerStore((s) => s.isSeeking);
  const target = local && targetMs !== null && Number.isSafeInteger(targetMs) && targetMs >= 0 &&
    Number.isSafeInteger(maxMs) && targetMs <= maxMs ? targetMs : null;
  // The decoder will never look beyond this window. Avoid re-requesting a
  // stationary hover on every position tick as playback continues.
  const limit = target === null ? null : Math.min(maxMs, target + 250);
  const { data } = useQuery({
    queryKey: ["player", "frame-preview", session, revision, target, limit, allowFuture],
    queryFn: target === null || limit === null ? skipToken : async ({ signal }) => {
      if (!dragging && !await dwell(signal, 135)) return null;
      const picture = await loadPicture(revision, target, limit, allowFuture);
      return signal.aborted ? null : picture?.src ?? null;
    },
    networkMode: "always",
    gcTime: 0,
    staleTime: Infinity,
    retry: false,
  });
  return data ?? null;
}

/** Only called with eligible neighbours of a successfully decoded centre
 * frame. The native worker prioritizes the newest request, so never fan out
 * concurrent reads. Moving away aborts the rest of the strip immediately. */
export function usePreviewNeighbors(times: number[], allowFuture: boolean) {
  const revision = usePlayerStore((s) => s.revision);
  const session = usePlayerStore((s) => s.formatSession);
  const { data } = useQuery({
    queryKey: ["player", "preview-neighbors", session, revision, times, allowFuture],
    queryFn: !times.length ? skipToken : async ({ signal }) => {
      if (!await dwell(signal, 230)) return [];
      const deadline = performance.now() + 1200;
      const pictures = [];
      for (const time of times) {
        if (signal.aborted || performance.now() >= deadline) break;
        const picture = await loadPicture(revision, time, time + 250, allowFuture).catch(() => null);
        if (picture) pictures.push(picture);
      }
      return pictures.sort((a, b) => a.time - b.time);
    },
    networkMode: "always",
    gcTime: 0,
    staleTime: Infinity,
    retry: false,
  });
  return data ?? [];
}
