import { useEffect, useRef, useState } from "react";
import { ChevronLeft, ChevronRight, Play, RefreshCw, Search } from "lucide-react";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import {
  type SavedTrack, type SubtitleMatch, type SubtitlePage, type SubtitleQuery,
  replaySaved, searchSaved,
} from "../shelf";

type Props = {
  mediaPath: string;
  onImport: (mode: "local" | "analysis") => void;
  onClose: () => void;
};

function sourceName(track: SavedTrack) {
  return `第 ${track.season} 季 · 第 ${track.episode} 集 · ${track.label}`;
}

function Line({ hit, track, mediaPath, onTitle }: {
  hit: SubtitleMatch;
  track: SavedTrack;
  mediaPath: string;
  onTitle: (title: string) => void;
}) {
  const [expanded, setExpanded] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState("");
  const replaying = usePlayerStore((state) => !!state.replay);
  const replay = async () => {
    setPending(true);
    setError("");
    try {
      await replaySaved(mediaPath, usePlayerStore.getState().revision, hit);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setPending(false);
    }
  };
  return (
    <article className="space-y-1.5 py-3">
      <div className="flex items-center justify-between gap-2 text-[11px] text-muted-foreground">
        <span className="truncate" title={sourceName(track)}>{sourceName(track)}</span>
        <span className="shrink-0 tabular-nums">{formatTime(hit.startMs)} – {formatTime(hit.endMs)}</span>
      </div>
      <div className="space-y-1 whitespace-pre-wrap break-words leading-relaxed">
        {expanded && hit.before.length > 0 && <p className="text-muted-foreground">{hit.before.join("\n")}</p>}
        <p className="border-l-2 border-primary pl-2 text-sm">{hit.quote}</p>
        {expanded && hit.after.length > 0 && <p className="text-muted-foreground">{hit.after.join("\n")}</p>}
      </div>
      {hit.aliases.length > 0 && (
        <p className="text-[11px] text-muted-foreground">档案别名 · {hit.aliases.join("、")}</p>
      )}
      {hit.titles.map((label) => (
        <Button key={JSON.stringify(label)} size="sm" variant="ghost"
          className="h-auto max-w-full justify-start gap-1.5 whitespace-normal px-1 py-1 text-left text-[11px]"
          aria-label={`跨集查找剧情「${label.title}」`} onClick={() => onTitle(label.title)}>
          <Search className="size-3 shrink-0" />
          <span className="shrink-0 text-muted-foreground">
            {label.matched ? "标题命中" : "相关剧情"} · {label.confirmed ? "已确认" : "待核实"}
          </span>
          <span className="min-w-0 break-words">{label.title}</span>
        </Button>
      ))}
      <div className="flex flex-wrap items-center gap-2">
        {(hit.before.length > 0 || hit.after.length > 0) && (
          <Button size="sm" variant="ghost" className="h-6 px-1 text-[11px]"
            aria-expanded={expanded} onClick={() => setExpanded(!expanded)}>
            {expanded ? "收起上下文" : "看上下文"}
          </Button>
        )}
        {hit.playable && (
          <Button size="sm" variant="outline" className="h-6 text-[11px]" disabled={pending || replaying}
            onClick={() => void replay()}>
            <Play className="size-3" />{pending ? "核对原片…" : "回看原句"}
          </Button>
        )}
      </div>
      {error && <p role="alert" className="text-destructive">{error}</p>}
    </article>
  );
}

const initial: SubtitleQuery = { text: "", related: false, source: null, snapshot: null, offset: 0 };

export function SubtitleShelf({ mediaPath, onImport, onClose }: Props) {
  const [draft, setDraft] = useState("");
  const [query, setQuery] = useState(initial);
  const [page, setPage] = useState<SubtitlePage>();
  const [error, setError] = useState("");
  const list = useRef<HTMLDivElement>(null);
  const change = (next: SubtitleQuery) => {
    setPage(undefined);
    setError("");
    setQuery(next);
  };

  useEffect(() => {
    let active = true;
    void searchSaved(mediaPath, query).then((result) => {
      if (!active) return;
      setPage(result);
      if (list.current) list.current.scrollTop = 0;
    }).catch((cause) => { if (active) setError(errorMessage(cause)); });
    return () => { active = false; };
  }, [mediaPath, query]);

  const sources = new Map(page?.sources.map((source) => [source.token, source]));
  const episodes = new Set(page?.sources.map((source) => `${source.season}/${source.episode}`));
  const lines = page?.sources.reduce((sum, source) => sum + source.lines, 0);
  const matchedEpisodes = new Set(page?.sources.filter((s) => s.matches).map((s) => `${s.season}/${s.episode}`));
  const followTitle = (text: string) => {
    setDraft(text);
    change({ ...initial, text, related: true });
  };
  const end = query.offset + (page?.hits.length ?? 0);
  const loading = !page && !error;
  const turn = (offset: number) => change({ ...query, offset, snapshot: page?.snapshot ?? null });

  return (
    <section aria-label="前集字幕库" className="flex min-h-0 flex-1 flex-col text-xs">
      <div className="space-y-2 border-b p-3">
        <div className="flex items-center justify-between">
          <h2 className="font-semibold">前集字幕库</h2>
          <div className="flex items-center gap-1">
            <Button variant="ghost" size="sm" aria-label="刷新字幕库" disabled={loading}
              onClick={() => { setDraft(""); change({ ...initial }); }}>
              <RefreshCw className="size-3.5" />
            </Button>
            <Button size="sm" variant="ghost" onClick={onClose}>返回档案</Button>
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" onClick={() => onImport("local")}>本地导入字幕</Button>
          <Button size="sm" variant="outline" onClick={() => onImport("analysis")}>AI 补录前集</Button>
        </div>
        <p className="leading-relaxed text-muted-foreground">
          {query.related
            ? "联查已存前集的唯一人物别名与剧情标题。点标题跨集查找引用原句，解读仍需核实。"
            : "只查主动保存的前集字幕，不调用 AI。可输入人名、台词或用空格分隔关键词。"}
        </p>
        <form className="flex gap-1.5" onSubmit={(event) => {
          event.preventDefault();
          if (!loading) change({ ...initial, related: query.related, text: draft.trim(), source: query.source });
        }}>
          <Input aria-label="搜索已存字幕" placeholder="输入台词，留空浏览原文" value={draft}
            onChange={(event) => setDraft(event.target.value)} />
          <Button size="sm" disabled={loading} type="submit"><Search className="size-3" />查找</Button>
        </form>
        <div className="flex flex-wrap items-center justify-between gap-1.5">
          <Button size="sm" variant={query.related ? "secondary" : "outline"} className="h-7 px-2 text-[11px]"
            aria-pressed={query.related} disabled={loading}
            onClick={() => change({ ...initial, source: query.source, text: draft.trim(), related: !query.related })}>
            联查别名与剧情{query.related ? " · 已开启" : ""}
          </Button>
          {query.text && page && (
            <span className="text-[11px] text-muted-foreground">{matchedEpisodes.size} 集 · {page.total} 处</span>
          )}
        </div>
        {page && sources.size > 0 && (
          <NativeSelect className="w-full" size="sm" aria-label="选择已存字幕轨道" value={query.source ?? ""}
            onChange={(event) => change({ ...initial, related: query.related, source: event.target.value || null, text: draft.trim() })}>
            <NativeSelectOption value="">全部前集 · {episodes.size} 集 · {sources.size} 条轨道 · {lines} 句</NativeSelectOption>
            {page.sources.map((s) => (
              <NativeSelectOption key={s.token} value={s.token}>
                {query.text && s.matches != null ? `${s.matches} 处 · ` : ""}{sourceName(s)} · {s.lines} 句 · {s.analyzed ? "已分析" : "已存原文"}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        )}
        {page && page.unavailable > 0 && <p className="text-muted-foreground">
          {page.unavailable} 个版本因文件缺失或变更已隐藏，可重新导入。
        </p>}
      </div>
      <div ref={list} className="min-h-0 flex-1 divide-y overflow-y-auto px-3">
        {loading && <p className="py-4" role="status">正在核对字幕版本…</p>}
        {error && <p role="alert" className="py-4 text-destructive">{error}</p>}
        {page && query.text && <p className="break-words py-2 text-muted-foreground">“{query.text}” 的匹配结果</p>}
        {page?.total === 0 && <p className="py-4 text-muted-foreground">
          {!sources.size ? "暂无可用原文。请先导入前集字幕，或用 AI 补录前集。" : "没找到匹配的台词，可缩短关键词或换一条字幕轨。"}
        </p>}
        {page?.hits.map((hit) => {
          const track = sources.get(hit.source);
          return track && <Line key={`${hit.source}:${hit.ordinal}:${hit.span}`} track={track} hit={hit} mediaPath={mediaPath} onTitle={followTitle} />;
        })}
      </div>
      {page && page.total > 0 && (
        <div className="space-y-1.5 border-t px-3 py-2">
          <div className="flex items-center justify-between gap-1">
            <Button size="sm" variant="outline" disabled={!query.offset}
              onClick={() => turn(page.previous)}><ChevronLeft className="size-3" />上一页</Button>
            <span role="status" className="tabular-nums">{query.offset + 1}–{end} / {page.total} 处</span>
            <Button size="sm" variant="outline" disabled={end >= page.total}
              onClick={() => turn(end)}>下一页<ChevronRight className="size-3" /></Button>
          </div>
          <p className="text-[11px] text-muted-foreground">原片回看仅限本机完整看过、可核验的片段。</p>
        </div>
      )}
    </section>
  );
}
