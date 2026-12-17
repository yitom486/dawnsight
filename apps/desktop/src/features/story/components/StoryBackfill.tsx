import { formatSpend } from "@dawnsight/chat-ui/spend";
import { useEffect, useRef, useState } from "react";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { Button } from "@dawnsight/ui/button";
import { Checkbox } from "@dawnsight/ui/checkbox";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { Input } from "@dawnsight/ui/input";
import { discoverAcpModels, getAcpStatus } from "@/features/acp/api";
import { errorMessage } from "@/lib/format";
import {
  type EarlierEpisode, type BackfillProgress, previewBackfill, runBackfill, cancelBackfill,
} from "../backfill";

type Props = {
  localOnly: boolean;
  mediaPath: string;
  season: number;
  episode: number;
  onClose: (saved: boolean) => void;
  refresh: () => Promise<void>;
};

const label = (e: Pick<EarlierEpisode, "season" | "episode">) => `第 ${e.season} 季 · 第 ${e.episode} 集`;

function selectSeason(rows: EarlierEpisode[], season: number, localOnly: boolean) {
  return rows.map((row) => row.season === season && row.tracks.length === 1 &&
    !(localOnly ? row.tracks[0].stored : row.tracks[0].done || row.tracks[0].relationsOnly));
}

export function StoryBackfill({ localOnly, mediaPath, season, episode, onClose, refresh }: Props) {
  const [initial] = useState(() => useAcpProfilesStore.getState().profilesHint());
  const [profiles, setProfiles] = useState(initial);
  const [models, setModels] = useState<{ name: string; value: string }[]>();
  const [model, setModel] = useState("");
  const [modelError, setModelError] = useState("");
  const [rows, setRows] = useState<EarlierEpisode[]>([]);
  const [tracks, setTracks] = useState<string[]>([]);
  const [chosen, setChosen] = useState<boolean[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState("");
  const [progress, setProgress] = useState<BackfillProgress>();
  const [running, setRunning] = useState(false);
  const [stopping, setStopping] = useState(false);
  const [complete, setComplete] = useState(false);
  const job = useRef<string | null>(null);

  useEffect(() => {
    let active = true;
    void previewBackfill(mediaPath).then((items) => {
      if (!active) return;
      setRows(items);
      setTracks(items.map((row) => row.tracks[0]?.token ?? ""));
      setChosen(selectSeason(items, season, localOnly));
    }).catch((e) => { if (active) setError(errorMessage(e)); })
      .finally(() => { if (active) setLoading(false); });
    const discover = async () => {
      if (localOnly) return;
      if (!initial.profiles.length) await getAcpStatus(initial);
      if (!active) return;
      const snapshot = initial.profiles.length ? initial : useAcpProfilesStore.getState().profilesHint();
      if (!snapshot.profiles.some((p) => p.id === initial.activeProfileId)) {
        setModelError("助手未配置，请在设置中检查后重新打开补录。");
        return;
      }
      const configured = { ...snapshot, activeProfileId: initial.activeProfileId };
      setProfiles(configured);
      try {
        const data = await discoverAcpModels(configured, configured.activeProfileId);
        if (!active) return;
        setModels(data.connected ? data.options.models : []);
        if (!data.connected) setModelError("未能获取模型列表，可填写模型 ID。");
      } catch {
        if (active) {
          setModels([]);
          setModelError("未能获取模型列表，可填写模型 ID。");
        }
      }
    };
    void discover().catch(() => {
      if (active) setModelError("助手配置读取失败，请重新打开补录。");
    });
    return () => {
      active = false;
      if (job.current) void cancelBackfill(job.current).catch(() => {});
      job.current = null;
    };
  }, [mediaPath, season, initial, localOnly]);

  const selected = rows.flatMap(({ season, episode }, i) =>
    chosen[i] && tracks[i] ? [{ season, episode, token: tracks[i] }] : []);
  const start = async () => {
    if (job.current || !selected.length || (!localOnly && !models)) return;
    const requestId = crypto.randomUUID();
    // The backend commits in season/episode order. Consume only acknowledged
    // receipts, never the episode whose last block is still being analyzed.
    let acknowledged = 0;
    const update = (value: BackfillProgress) => {
      if (job.current !== requestId) return;
      setProgress(value);
      const count = value.saved + value.skipped;
      if (count <= acknowledged) return;
      const done = new Set(selected.slice(acknowledged, count).map((item) => item.token));
      acknowledged = count;
      setRows((prev) => prev.map((row) => ({
        ...row,
        tracks: row.tracks.map((track) => done.has(track.token) ? { ...track, stored: true, done: !localOnly, relationsOnly: false } : track),
      })));
      setChosen((prev) => prev.map((old, i) => old && !done.has(tracks[i])));
    };
    job.current = requestId;
    setRunning(true);
    setProgress(undefined);
    setError("");
    try {
      const result = await runBackfill({
        requestId, mediaPath, selection: selected,
        target: localOnly ? { mode: "local" } : { mode: "analysis", profiles, modelId: model.trim() || null },
      }, update);
      if (job.current !== requestId) return;
      update(result);
      setComplete(true);
    } catch (cause) {
      if (job.current === requestId) setError(errorMessage(cause));
    } finally {
      if (job.current === requestId) {
        job.current = null;
        setRunning(false);
        setStopping(false);
      }
      void refresh();
    }
  };

  const stop = async () => {
    if (!job.current) return;
    setStopping(true);
    try {
      await cancelBackfill(job.current);
    } catch (cause) {
      setError(errorMessage(cause));
      setStopping(false);
    }
  };

  return (
    <section aria-label={localOnly ? "本地导入字幕" : "补录前集剧情"} className="flex min-h-0 flex-1 flex-col text-xs">
      <div className="space-y-2 border-b p-3">
        <div className="flex items-center justify-between gap-2">
          <h2 className="font-semibold">{localOnly ? "本地导入前集字幕" : "AI 补录前集剧情"}</h2>
          <Button size="sm" variant="ghost" disabled={running} onClick={() => onClose(false)}>{localOnly ? "返回字幕库" : "返回档案"}</Button>
        </div>
        <p className="leading-relaxed text-muted-foreground">
          当前在{label({ season, episode })}。只选你已看完的集数。
          {localOnly
            ? "只在本机保存完整台词与时间，不调用 AI，不改变观看记录。"
            : "会把所选各集的完整字幕分批发给 AI，提取有原句依据的关系和剧情，不改变观看记录。"}
        </p>
        {!localOnly && rows.some(r => r.tracks.some(t => t.relationsOnly)) && (
          <p>旧版已分析的字幕可手动勾选「仅补关系」。会重读整轨，不改写原剧情，证据不足时可能新增 0 条。</p>
        )}
        {!localOnly && <>
        <label className="block space-y-1">
          <span>补录模型 · {profiles.profiles.find((p) => p.id === profiles.activeProfileId)?.name ?? profiles.activeProfileId}</span>
          {models?.length ? (
            <NativeSelect size="sm" className="w-full" aria-label="补录模型" value={model}
              disabled={running || complete} onChange={(e) => setModel(e.target.value)}>
              <NativeSelectOption value="">使用助手默认模型</NativeSelectOption>
              {models.map((m) => <NativeSelectOption key={m.value} value={m.value}>{m.name}</NativeSelectOption>)}
            </NativeSelect>
          ) : (
            <Input aria-label="补录模型" value={model} disabled={!models || running || complete}
              onChange={(e) => setModel(e.target.value)}
              placeholder={!models ? modelError ? "助手不可用" : "正在读取模型…" : "填写模型 ID，留空使用助手默认模型"} />
          )}
        </label>
        <p className="text-muted-foreground">{modelError}仅用于本次补录，不更改聊天模型。</p>
        </>}
        {!running && !complete && rows.length > 1 && (
          <div className="flex flex-wrap items-center gap-1">
            <span className="mr-auto text-muted-foreground">已选 {selected.length} 集</span>
            <Button variant="ghost" size="sm" className="h-6 px-1.5 text-[11px]"
              onClick={() => setChosen(selectSeason(rows, season, localOnly))}>仅选本季单轨</Button>
            <Button variant="ghost" size="sm" className="h-6 px-1.5 text-[11px]" disabled={!selected.length}
              onClick={() => setChosen(rows.map(() => false))}>清空选择</Button>
          </div>
        )}
      </div>
      <div className="min-h-0 flex-1 divide-y overflow-y-auto px-3">
        {loading && <p className="py-3">正在检查前集字幕…</p>}
        {!loading && !rows.length && !error && <p className="py-3">媒体库中没有可补录的前集。</p>}
        {rows.map((row, i) => {
          const track = row.tracks.find((t) => t.token === tracks[i]);
          const title = label(row);
          return (
            <div className="space-y-1.5 py-2" key={title}>
              <label className="flex items-center gap-2">
                <Checkbox checked={chosen[i] ?? false} disabled={!track || (localOnly ? track.stored : track.done) || running || complete}
                  onCheckedChange={(v) => setChosen((prev) => prev.map((old, n) => n === i ? v : old))} />
                <span>{title}</span>
                {track?.stored && <span className="text-muted-foreground">{track.done ? "已分析" : track.relationsOnly ? "仅补关系" : "已存原文"}</span>}
                {row.problem && <span className="text-muted-foreground">{row.problem}</span>}
              </label>
              {row.tracks.length > 1 ? (
                <NativeSelect size="sm" className="w-full" aria-label={title + "字幕"} value={tracks[i]}
                  disabled={running || complete} onChange={(e) => {
                    const value = e.target.value;
                    setTracks((prev) => prev.map((old, n) => n === i ? value : old));
                    setChosen((prev) => prev.map((old, n) => n === i ? false : old));
                  }}>
                  {row.tracks.map((t) => <NativeSelectOption key={t.token} value={t.token}>{t.label}{t.done ? " · 已分析" : t.relationsOnly ? " · 仅补关系" : t.stored ? " · 已存原文" : ""}</NativeSelectOption>)}
                </NativeSelect>
              ) : track && <p className="truncate pl-6 text-muted-foreground" title={track.label}>{track.label}</p>}
            </div>
          );
        })}
      </div>
      <div className="space-y-2 border-t p-3">
        {progress && <div role="status" className="space-y-1">
          {!complete && <p>{label(progress)}{progress.blocks > 0 ? ` · ${progress.lines} 句 · 第 ${progress.block}/${progress.blocks} 批` : " · 核对字幕"}</p>}
          {progress.spend && <p>{formatSpend(progress.spend)}</p>}
          <p>已入库 {progress.saved} 集，{!localOnly && `写入 ${progress.memories} 条剧情，`}跳过 {progress.skipped} 集。{progress.protected > 0 && `保留 ${progress.protected} 条人工校对。`}</p>
        </div>}
        {error && <p role="alert" className="text-destructive">{error}</p>}
        {running ? <>
          <p className="text-muted-foreground">离开此面板将停止任务，已入库的集数会保留。</p>
          <Button variant="outline" size="sm" disabled={stopping} onClick={() => void stop()}>{stopping ? "正在停止…" : "停止补录"}</Button>
        </> : complete ? (
          <Button size="sm" onClick={() => onClose(true)}>{localOnly ? "浏览已存字幕" : "查看剧情时间线"}</Button>
        ) : (
          <Button size="sm" className="w-full" disabled={!selected.length || (!localOnly && !models) || loading} onClick={() => void start()}>
            {localOnly ? "仅本地入库" : "分析并入库"} · {selected.length} 集
          </Button>
        )}
      </div>
    </section>
  );
}
