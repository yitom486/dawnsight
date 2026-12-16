import { Button } from "@dawnsight/ui/button";
import { errorMessage, formatTime } from "@/lib/format";
import { controlReplay } from "../api";
import { usePlayerStore } from "../store";

export function ReplayControls() {
  const replay = usePlayerStore((s) => s.replay);
  if (!replay) return null;
  const handle = (action: "return" | "question" | "continue") => {
    void controlReplay(replay.id, action).catch((cause) => {
      usePlayerStore.getState().setStatusMessage(errorMessage(cause));
    });
  };
  return (
    <div className="flex flex-wrap items-center gap-1 text-xs">
      <span className="tabular-nums" role="status">
        {replay.episodeLabel && !replay.returning && !replay.restoreFailed && replay.episodeLabel + " · "}
        {replay.restoreFailed ? "返回正片失败" : replay.returning ? "正在返回" : `回看 ${replay.index + 1}/${replay.count}`}
      </span>
      <Button variant="secondary" size="sm" disabled={replay.returning} onClick={() => handle("return")}>
        {replay.restoreFailed ? "重试返回" : "结束并返回"} {formatTime(replay.returnMs)}
      </Button>
      <Button variant="ghost" size="sm" disabled={replay.returning} onClick={() => handle("question")}>{replay.archiveAnchor ? "回到档案位置" : "回到提问点"}</Button>
      <Button variant="ghost" size="sm" disabled={!!replay.episodeLabel && replay.episodePositionMs == null && !replay.restoreFailed} onClick={() => handle("continue")}>从这里继续</Button>
    </div>
  );
}
