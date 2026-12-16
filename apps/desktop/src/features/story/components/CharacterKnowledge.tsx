import { useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import { Button } from "@dawnsight/ui/button";
import { storyArchiveRootKey } from "@dawnsight/query-keys";
import { getKnowledgeLines, recordKnowledge, removeKnowledge } from "../api";
import type { KnowledgeLine, KnowledgeSource, StoryClaim, StoryEntity } from "../types";
import { formatEpisodeMoment } from "./StoryEvidenceRow";

type Props = {
  claim: StoryClaim;
  actors: StoryEntity[];
  seriesStableId: string;
  busy: boolean;
  readOnly?: boolean;
};

export function CharacterKnowledge({ claim, actors, seriesStableId, busy, readOnly }: Props) {
  const client = useQueryClient();
  const mediaPath = usePlayerStore((s) => s.currentFile);
  const choiceId = useTrackStore((s) => s.subtitleChoiceId);
  const revision = usePlayerStore((s) => s.revision);
  const blocked = usePlayerStore((s) => !!s.replay || s.isSeeking);
  const [confirm, setConfirm] = useState<number | null>(null);
  const [actor, setActor] = useState<StoryEntity>();
  const [line, setLine] = useState<KnowledgeLine>();
  const [source, setSource] = useState<KnowledgeSource>();
  const candidates = useMutation({ mutationFn: getKnowledgeLines, retry: false });
  const save = useMutation({
    mutationFn: async (id?: number) => {
      if (id !== undefined && mediaPath) {
        await removeKnowledge(mediaPath, seriesStableId, id);
      } else if (source && actor && line) {
        await recordKnowledge(source, claim, actor, line);
      } else {
        throw new Error("请选择人物和台词");
      }
    },
    onSuccess: async () => {
      setConfirm(null);
      setSource(undefined);
      candidates.reset();
      await client.invalidateQueries({ queryKey: storyArchiveRootKey(mediaPath) });
    },
  });
  const editing = !!source && source.seriesStableId === seriesStableId &&
    source.mediaPath === mediaPath && source.choiceId === choiceId &&
    source.revision === revision && !blocked;
  const canMark = !readOnly && !!mediaPath && !/^https?:\/\//i.test(mediaPath) &&
    (claim.epistemic === "observed" || claim.status === "confirmed") &&
    claim.status !== "disputed" && claim.status !== "superseded";
  const start = () => {
    if (!mediaPath || !choiceId || blocked) return;
    const request = {
      seriesStableId, mediaPath, choiceId, revision,
      positionMs: usePlayerStore.getState().currentTimeMs,
    };
    setSource(request);
    setActor(undefined);
    setLine(undefined);
    setConfirm(null);
    save.reset();
    candidates.mutate(request);
  };
  const disabled = busy || save.isPending;
  if (!claim.knownBy?.length && !canMark) return null;

  return (
    <div className="space-y-1.5 border-t border-border/60 pt-1.5 text-[11px]">
      {claim.knownBy?.map((mark) => (
        <div key={mark.id} className="space-y-1 rounded-md bg-muted/40 p-2">
          <p>
            <span className="font-medium">{mark.name}</span>
            {" 至 "}{formatEpisodeMoment(mark.season, mark.episode, mark.knownByMs, true)} 已知 · 手动标记
          </p>
          <p className="break-words text-muted-foreground">“{mark.quote}”</p>
          {!readOnly && !editing && (
            <div className="flex justify-end gap-1">
              {confirm === mark.id ? (
                <>
                  <Button size="sm" variant="ghost" disabled={disabled} onClick={() => setConfirm(null)}>取消</Button>
                  <Button size="sm" variant="destructive" disabled={disabled} onClick={() => save.mutate(mark.id)}>
                    确认移除
                  </Button>
                </>
              ) : (
                <Button size="sm" variant="ghost" className="h-6 px-1 text-[11px]"
                  disabled={disabled} onClick={() => setConfirm(mark.id)}>
                  移除标记
                </Button>
              )}
            </div>
          )}
        </div>
      ))}
      {canMark && !editing && (
        <Button size="sm" variant="ghost" className="h-6 px-1 text-[11px] text-primary"
          disabled={disabled || blocked || !choiceId || !actors.length}
          title={!actors.length ? "当前范围内没有可选人物" : !choiceId ? "请先选择本集文本字幕" : undefined}
          onClick={start}>
          标记角色获知
        </Button>
      )}
      {canMark && editing && (
        <div className="space-y-2 rounded-md border border-border p-2">
          <p>谁在这句台词结束时已知道这件事？</p>
          <div className="flex max-h-24 flex-wrap gap-1 overflow-auto">
            {actors.map((item) => (
              <Button key={item.id} size="sm" variant={actor?.id === item.id ? "secondary" : "outline"}
                aria-pressed={actor?.id === item.id} onClick={() => setActor(item)}>
                {item.displayName}
              </Button>
            ))}
          </div>
          <p className="text-muted-foreground">只列当前位置之前完整看过的最近 24 句。</p>
          {candidates.isPending && <p role="status">正在核对字幕…</p>}
          {candidates.isError && <p role="alert">{errorMessage(candidates.error)}</p>}
          {candidates.data?.length === 0 && <p>暂无符合条件的台词。</p>}
          <div className="max-h-44 space-y-1 overflow-auto">
            {candidates.data?.map((item, index) => (
              <Button key={index} size="sm" variant={line === item ? "secondary" : "ghost"}
                className="h-auto w-full justify-start whitespace-normal text-left text-[11px]"
                aria-pressed={line === item} onClick={() => setLine(item)}>
                <span className="shrink-0 tabular-nums">{formatTime(item.startMs)}–{formatTime(item.endMs)}</span>
                <span className="break-words">{item.quote}</span>
              </Button>
            ))}
          </div>
          <div className="flex justify-end gap-1">
            <Button size="sm" variant="ghost" disabled={save.isPending} onClick={() => {
              setSource(undefined);
              candidates.reset();
              save.reset();
            }}>取消</Button>
            <Button size="sm" disabled={disabled || !line || !actors.some((item) => item.id === actor?.id && item.displayName === actor.displayName)} onClick={() => save.mutate(undefined)}>
              保存标记
            </Button>
          </div>
        </div>
      )}
      {save.isError && <p role="alert" className="text-destructive">{errorMessage(save.error)}</p>}
    </div>
  );
}
