import { memo, useMemo, useRef, useState } from "react";
import { skipToken, useQuery } from "@tanstack/react-query";
import { BookOpenText, Captions, LocateFixed, Search, Sparkles, StickyNote } from "lucide-react";

import { isRemotePath } from "@dawnsight/player-ui";
import { notesKey, subtitleChoicesKey, transcriptKey, ytdlResolveKey } from "@dawnsight/query-keys";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { Switch } from "@dawnsight/ui/switch";
import { cn } from "@dawnsight/ui/utils";
import { useChapterSegmentation } from "@/features/chapters/hooks/useChapterSegmentation";
import { useMediaInfoQuery } from "@/features/media";
import { listNotes } from "@/features/notes/api";
import { listSubtitleChoices, loadSubtitleChoice } from "@/features/transcript/api";
import { getCachedYtdlResolve } from "@/features/ytdl/api";
import { formatTime } from "@/lib/format";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { usePublishMarkers } from "./TimelineMarkers";
import { filterTimeline, timelineIndex, timelineItems, timelineLabels, type TimelineFilter, type TimelineItem } from "./timeline";

const filters = [
  ["all", "全部"], ["chapter", "章节"], ["note", "笔记"], ["cue", "台词"],
] as const;
const icons = { chapter: BookOpenText, ai: Sparkles, note: StickyNote, cue: Captions };
const pageSize = 60;

export function TimelinePanel() {
  const path = usePlayerStore((s) => s.currentFile);
  const replay = usePlayerStore((s) => Boolean(s.replay));
  const ready = usePlayerStore((s) => s.status !== "Idle" && s.status !== "Loading" && s.status !== "Error");
  const session = usePlayerStore((s) => s.formatSession);

  if (!path || replay || !ready) {
    return (
      <p className="p-4 text-sm leading-relaxed text-muted-foreground">
        {replay ? "返回正片后可继续查看时间轴。" : "打开视频后，可以按章节、笔记或台词定位原片。"}
      </p>
    );
  }
  return <MediaTimeline key={JSON.stringify([path, session])} path={path} />;
}

function MediaTimeline({ path }: { path: string }) {
  const [filter, setFilter] = useState<TimelineFilter>("all");
  const [term, setTerm] = useState("");
  const [showLater, setShowLater] = useState(false);
  const remote = usePlayerStore((s) => s.sourceKind === "remote") || isRemotePath(path);
  const durationMs = usePlayerStore((s) => s.durationMs > 0 ? s.durationMs : s.durationHintMs);
  const choiceId = useTrackStore((s) => s.subtitleChoiceId);
  const media = useMediaInfoQuery();
  const online = useQuery({
    queryKey: ytdlResolveKey(path),
    queryFn: () => getCachedYtdlResolve(path),
    enabled: remote, retry: false, staleTime: Infinity,
  });
  const source = remote ? online : media;
  const chapters = source.data?.chapters;
  const duration = durationMs || source.data?.durationMs || 0;
  // Only read persisted results. Generation is an explicit action in Chapters.
  const segmentation = useChapterSegmentation({
    enabled: !source.isLoading,
    resegment: Boolean(chapters?.length),
  });
  const drafts = segmentation.status === "completed" ? segmentation.snapshot?.draftChapters : undefined;
  const notes = useQuery({
    queryKey: notesKey(path), queryFn: () => listNotes(path), retry: false,
  });
  const searchCues = filter === "cue" || (filter === "all" && Boolean(term.trim()));
  const choices = useQuery({
    queryKey: subtitleChoicesKey(path), queryFn: () => listSubtitleChoices(path),
    enabled: searchCues, retry: false, staleTime: Infinity,
  });
  const selected = choices.data?.find((choice) => choice.id === choiceId && choice.supported);
  const transcript = useQuery({
    queryKey: transcriptKey(path, choiceId),
    queryFn: selected ? () => loadSubtitleChoice(path, selected.id) : skipToken,
    enabled: Boolean(selected && searchCues), retry: false, staleTime: Infinity,
  });
  const cues = searchCues && selected && transcript.data?.choiceId === selected.id
    ? transcript.data.cues : undefined;
  const items = useMemo(() => timelineItems({
    path, duration, chapters, drafts, notes: notes.data, cues,
  }), [path, duration, chapters, drafts, notes.data, cues]);
  const matches = useMemo(() => filterTimeline(items, filter, term), [items, filter, term]);
  const releases = useMemo(() => matches.map((item) => item.revealAt).sort((a, b) => a - b), [matches]);
  const limit = usePlayerStore((s) => {
    if (showLater) return duration;
    const clock = s.isSeeking ? s.seekOriginMs ?? -1 : s.currentTimeMs;
    return releases[timelineIndex(releases, clock)] ?? -1;
  });
  const results = useMemo(() => matches.filter((item) => item.revealAt <= limit), [matches, limit]);
  usePublishMarkers(path, results, showLater);
  const loading = source.isLoading || notes.isLoading || segmentation.isIdentityPending ||
    (searchCues && (choices.isLoading || transcript.isLoading));
  const partial = source.isError || notes.isError || Boolean(segmentation.errorMessage) ||
    (searchCues && (choices.isError || transcript.isError));

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="space-y-2 border-b border-border px-3 py-2.5">
        <div className="relative">
          <Search aria-hidden className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input type="search" aria-label="搜索时间轴" placeholder="搜索章节、笔记或台词"
            className="h-9 rounded-lg bg-background pl-9 text-sm" value={term}
            onChange={(event) => setTerm(event.target.value)} />
        </div>
        <div role="group" aria-label="按来源筛选" className="grid grid-cols-4 gap-1">
          {filters.map(([id, label]) => (
            <Button type="button" key={id} variant="ghost" size="sm"
              aria-pressed={filter === id} onClick={() => setFilter(id)}
              className="h-7 min-w-0 rounded-md px-1 text-xs text-muted-foreground aria-pressed:bg-ai/15 aria-pressed:text-ai">
              {label}
            </Button>
          ))}
        </div>
      </div>
      <TimelineResults key={JSON.stringify([filter, term, choiceId])}
        path={path} results={results} showLater={showLater} onShowLater={setShowLater}
        partial={partial} loading={loading}
        empty={!duration ? "还没有可用的时长信息。" :
          filter === "cue" && !selected ? "请先在文稿中选择可用的文本字幕。" :
          !showLater ? "当前进度内没有匹配内容。" : "没有匹配内容。"} />
    </div>
  );
}

const TimelineResults = memo(function TimelineResults({
  path, results, showLater, onShowLater, partial, loading, empty,
}: {
  path: string; results: TimelineItem[]; showLater: boolean;
  onShowLater: (next: boolean) => void; partial: boolean; loading: boolean; empty: string;
}) {
  const [requestedPage, setPage] = useState(0);
  const pageCount = Math.max(1, Math.ceil(results.length / pageSize));
  const page = Math.min(requestedPage, pageCount - 1);
  const start = page * pageSize;
  const current = useRef<HTMLButtonElement>(null);
  const times = useMemo(() => results.map((item) => item.at), [results]);
  const active = usePlayerStore((s) => timelineIndex(times, s.isSeeking ? s.seekOriginMs ?? -1 : s.currentTimeMs));
  const locate = () => {
    setPage(Math.floor(active / pageSize));
    requestAnimationFrame(() => {
      current.current?.scrollIntoView({ block: "center" });
      current.current?.focus({ preventScroll: true });
    });
  };

  return (
    <>
      <div className="flex items-center gap-1 px-3 py-1.5 text-xs text-muted-foreground">
        <span role="status" className="tabular-nums">{loading ? "读取中…" : `${results.length} 个位置`}</span>
        <Button type="button" variant="ghost" size="icon" className="size-7" disabled={active < 0}
          aria-label="定位到当前条目" title="定位到当前条目" onClick={locate}>
          <LocateFixed className="size-3.5" />
        </Button>
        <span className="ml-auto mr-1">显示后续</span>
        <Switch size="sm" aria-label="显示后续" checked={showLater}
          onCheckedChange={(next) => {
            setPage(0);
            onShowLater(next);
          }} />
      </div>
      <div key={`${page}-${showLater}`} className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        {partial && <p className="px-2 pb-2 text-xs text-muted-foreground">部分内容暂时无法读取。</p>}
        {!loading && !results.length && <p className="px-2 py-4 text-sm text-muted-foreground">{empty}</p>}
        <ol aria-label="时间轴结果">
          {results.slice(start, start + pageSize).map((item, index) => {
            const Icon = icons[item.kind];
            const selected = active === start + index;
            return (
              <li key={item.key} className="relative pl-5">
                <span aria-hidden className="absolute inset-y-0 left-2 w-px bg-border" />
                <span aria-hidden className={cn(
                  "absolute left-2 top-5 size-2 -translate-x-1/2 rounded-full ring-4 ring-card",
                  item.kind === "note" || item.kind === "ai" ? "bg-ai" : "bg-muted-foreground/60",
                  selected && "bg-playback-accent",
                )} />
                <Button type="button" variant="ghost" ref={selected ? current : undefined}
                  aria-current={selected ? "time" : undefined}
                  className="h-auto w-full flex-col items-start gap-1 rounded-lg p-2.5 text-left font-normal whitespace-normal aria-[current=time]:bg-playback-accent/10"
                  onClick={() => {
                    const player = usePlayerStore.getState();
                    if (player.currentFile === path && !player.replay && !player.busy && !player.isSeeking) {
                      void player.seek(item.at);
                    }
                  }}>
                  <span className="flex w-full items-center gap-1.5 text-xs text-muted-foreground">
                    <span className={cn("mr-1 font-medium tabular-nums", selected && "text-playback-accent")}>{formatTime(item.at)}</span>
                    <Icon className="size-3.5" aria-hidden />
                    {timelineLabels[item.kind]}
                    {selected && <span className="ml-auto text-playback-accent">当前</span>}
                  </span>
                  <span className="line-clamp-3 w-full text-sm leading-relaxed [overflow-wrap:anywhere]">{item.title}</span>
                  {item.quote && <span className="line-clamp-2 w-full text-xs text-muted-foreground [overflow-wrap:anywhere]">{item.quote}</span>}
                </Button>
              </li>
            );
          })}
        </ol>
      </div>
      {pageCount > 1 && (
        <div className="flex items-center justify-between border-t border-border px-2 py-1">
          <Button type="button" variant="ghost" size="sm" className="h-7 text-xs"
            disabled={!page} onClick={() => setPage(page - 1)}>上一页</Button>
          <span className="text-xs text-muted-foreground tabular-nums">{page + 1} / {pageCount}</span>
          <Button type="button" variant="ghost" size="sm" className="h-7 text-xs"
            disabled={page + 1 >= pageCount} onClick={() => setPage(page + 1)}>下一页</Button>
        </div>
      )}
    </>
  );
});
