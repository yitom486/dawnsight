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
  type Sample, inspectBackfill, languages, recommendTrack,
  type EarlierEpisode, type BackfillProgress, previewBackfill, runBackfill, cancelBackfill,
} from "../backfill";

import { ReviewItems, SubtitleSample } from "./BackfillEvidence";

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
  return rows.map((row) => row.season === season && row.tracks.length === 1 && !row.tracks[0].suspect &&
    !(localOnly ? row.tracks[0].stored : row.tracks[0].done || row.tracks[0].relationsOnly));
}

export function StoryBackfill({ localOnly, mediaPath, season, episode, onClose, refresh }: Props) {
  const [initial] = useState(() => useAcpProfilesStore.getState().profilesHint());
  const [profiles, setProfiles] = useState(initial);
  const [models, setModels] = useState<{ name: string; value: string }[]>();
  const [model, setModel] = useState("");
  const [preferred, setPreferred] = useState("ko");
  const [language, setLanguage] = useState("zh");
  const [review, setReview] = useState(false);
  const [keep, setKeep] = useState<boolean[]>([]);
  const [inspecting, setInspecting] = useState("");
  const [samples, setSamples] = useState<Record<string, Sample>>({});
  const [confirmed, setConfirmed] = useState<Record<string, boolean>>({});
  const [restart, setRestart] = useState<Record<string, boolean>>({});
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
      if (!localOnly && items.some((row) => row.tracks.some((t) => t.pending))) setReview(true);
      setTracks(items.map((row) => recommendTrack(row.tracks)?.token ?? ""));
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
        if (data.connected && data.options.models.some((m) => m.value === data.options.currentModelId)) {
          setModel(data.options.currentModelId ?? "");
        }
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

  const draft = progress?.review;
  const inspect = async (row: EarlierEpisode, token: string) => {
    setInspecting(token);
    setError("");
    try {
      const sample = await inspectBackfill(mediaPath, { season: row.season, episode: row.episode, token });
      setSamples((prev) => ({ ...prev, [token]: sample }));
      setConfirmed((prev) => ({ ...prev, [token]: false }));
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setInspecting("");
    }
  };
  const applyPreference = () => {
    const matches = rows.map((row) => row.season === season ? recommendTrack(row.tracks, preferred) : undefined);
    setTracks(tracks.map((token, i) => matches[i]?.token ?? token));
    setChosen(matches.map((track) => !!track && !(localOnly ? track.stored : track.done || track.relationsOnly)));
  };
  const selected = rows.flatMap(({ season, episode }, i) => {
    const token = tracks[i];
    if (!chosen[i] || !token) return [];
    return [{ season, episode, token, sampleHash: samples[token]?.hash, restart: restart[token] }];
  });
  const needsCheck = !localOnly && rows.some((row, i) => chosen[i] && !confirmed[tracks[i]] &&
    (samples[tracks[i]]?.sparse || row.tracks.some((t) => t.token === tracks[i] && t.suspect)));
  const kept = keep.flatMap((v, i) => v ? [i] : []);
  const start = async () => {
    if (job.current || !selected.length || (!localOnly && !models)) return;
    const requestId = crypto.randomUUID();
    // The backend commits in season/episode order. Consume only acknowledged
    // receipts, never the episode whose last block is still being analyzed.
    let acknowledged = 0;
    const previous = progress;
    const pending = new Set<string>();
    const update = (value: BackfillProgress) => {
      if (job.current !== requestId) return;
      setProgress({
        ...value,
        saved: value.saved + (previous?.saved ?? 0),
        skipped: value.skipped + (previous?.skipped ?? 0),
        memories: value.memories + (previous?.memories ?? 0),
        protected: value.protected + (previous?.protected ?? 0),
      });
      if (value.verified > 0 && !localOnly) {
        const token = selected.find((s) => s.season === value.season && s.episode === value.episode)?.token;
        if (token && !pending.has(token)) {
          pending.add(token);
          setRestart((prev) => prev[token] ? { ...prev, [token]: false } : prev);
          setRows((prev) => prev.map((row) => row.season === value.season && row.episode === value.episode
            ? { ...row, tracks: row.tracks.map((t) => t.token === token && !t.done ? { ...t, pending: true } : t) }
            : row));
        }
      }
      const count = value.saved + value.skipped;
      if (count <= acknowledged) return;
      const done = new Set(selected.slice(acknowledged, count).map((item) => item.token));
      acknowledged = count;
      setRows((prev) => prev.map((row) => ({
        ...row,
        tracks: row.tracks.map((track) => done.has(track.token) ? { ...track, stored: true, pending: localOnly && track.pending, done: !localOnly, relationsOnly: false } : track),
      })));
      setChosen((prev) => prev.map((old, i) => old && !done.has(tracks[i])));
    };
    job.current = requestId;
    setRunning(true);
    setProgress((prev) => prev && { ...prev, review: undefined, issue: undefined });
    setError("");
    try {
      const result = await runBackfill({
        requestId, mediaPath, selection: selected,
        target: localOnly ? { mode: "local" } : { mode: "analysis", profiles, modelId: model.trim() || null,
          language, review, approval: draft ? { digest: draft.digest, keep: kept } : undefined },
      }, update);
      if (job.current !== requestId) return;
      update(result);
      setKeep(result.review?.items.map(() => true) ?? []);
      setComplete(!result.review);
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
      <div className="max-h-[45%] space-y-2 overflow-y-auto border-b p-3">
        <div className="flex items-center justify-between gap-2">
          <h2 className="font-semibold">{localOnly ? "本地导入前集字幕" : "AI 补录前集剧情"}</h2>
          <Button size="sm" variant="ghost" disabled={running} onClick={() => onClose(false)}>{localOnly ? "返回字幕库" : "返回档案"}</Button>
        </div>
        {draft ? (
          <p>审核{label(progress)}，取消勾选可排除不准确的剧情。确认后本集标记为已分析。</p>
        ) : !running && !complete && <>
        <p className="leading-relaxed text-muted-foreground">
          当前在{label({ season, episode })}。只选你已看完的集数。
          {localOnly
            ? "只在本机保存完整台词与时间，不调用 AI，不改变观看记录。"
            : "会把所选各集的完整字幕分批发给 AI，提取有原句依据的关系和剧情，不改变观看记录。"}
        </p>
        {rows.some((row) => row.tracks.length > 1) && (
          <div className="flex flex-wrap items-center gap-2">
            <span>字幕</span>
            <NativeSelect size="sm" aria-label="首选字幕语言" value={preferred} onChange={(e) => setPreferred(e.target.value)}>
              {Object.entries({ ko: "韩语", zh: "中文", en: "英语", ja: "日语" }).map(([code, name]) =>
                <NativeSelectOption key={code} value={code}>{name}</NativeSelectOption>)}
            </NativeSelect>
            <Button size="sm" variant="outline" onClick={applyPreference}>仅选本季匹配轨</Button>
          </div>
        )}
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
        <p className="text-muted-foreground">{modelError}不更改聊天模型。{models && !model.trim() && "助手默认型号可能变化，建议指定型号续做。"}</p>
        <div className="flex flex-wrap items-center gap-2">
          <span>解读</span>
          <NativeSelect size="sm" aria-label="解读语言" value={language} onChange={(e) => setLanguage(e.target.value)}>
            {Object.entries(languages).map(([code, name]) =>
              <NativeSelectOption key={code} value={code}>{name}</NativeSelectOption>)}
          </NativeSelect>
          <label className="flex items-center gap-1"><Checkbox checked={review} onCheckedChange={setReview} />逐集审核后入库</label>
        </div>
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
        </>}
      </div>
      <div className="min-h-0 flex-1 divide-y overflow-y-auto px-3" key={draft?.digest ?? "tracks"}>
        {draft ? <ReviewItems draft={draft} keep={keep} toggle={(i, checked) => setKeep((prev) => prev.map((v, n) => i === n ? checked : v))} /> : <>
        {loading && <p className="py-3">正在检查前集字幕…</p>}
        {!loading && !rows.length && !error && <p className="py-3">媒体库中没有可补录的前集。</p>}
        {rows.map((row, i) => {
          const track = row.tracks.find((t) => t.token === tracks[i]);
          const title = label(row);
          const token = tracks[i];
          const sample = samples[token];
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
              {track && !running && !complete && <>
                <div className="flex flex-wrap items-center gap-2 pl-6">
                  <Button size="sm" variant="ghost" className="h-6 px-1" aria-label={title + "预览字幕"}
                    disabled={!!inspecting} onClick={() => void inspect(row, token)}>
                    {inspecting === token ? "读取中…" : sample ? "重新预览" : "预览字幕"}
                  </Button>
                  {!sample && !!track.packets && <span className="text-muted-foreground">约 {track.packets} 条</span>}
                  {!localOnly && track.pending && <label className="flex items-center gap-1">
                    <Checkbox checked={restart[token] ?? false} onCheckedChange={(v) => setRestart((prev) => ({ ...prev, [token]: v }))} />
                    放弃本轨草稿，重新分析本集
                  </label>}
                </div>
                {sample && <SubtitleSample sample={sample} />}
                {(track.suspect || sample?.sparse) && (
                  <div className="space-y-1 rounded-md border p-2">
                    <p>可能是强制字幕或台词不完整，建议核对其他轨道。</p>
                    {!localOnly && sample && <label className="flex items-center gap-2">
                      <Checkbox checked={confirmed[token] ?? false} onCheckedChange={(v) => setConfirmed((prev) => ({ ...prev, [token]: v }))} />
                      已核对，仍使用这条字幕
                    </label>}
                  </div>
                )}
              </>}
            </div>
          );
        })}
        </>}
      </div>
      <div className="max-h-[38%] space-y-2 overflow-y-auto border-t p-3">
        {!localOnly && !complete && !draft && !running && <p className="text-muted-foreground">人名和引文保留原文。同一字幕、解读语言和模型配置可续做。</p>}
        {needsCheck && <p>请先预览并确认所选的疑似不完整字幕，或改选其他轨道。</p>}
        {progress && <div role="status" className="space-y-1">
          {!complete && <p>{label(progress)}{progress.blocks > 0 ? ` · ${progress.lines} 句 · 第 ${progress.block}/${progress.blocks} 批` : " · 核对字幕"}</p>}
          {!complete && progress.blocks > 0 && <p>本集已核验 {progress.verified} 批，复用 {progress.reused} 批，提取 {progress.accepted} 条。</p>}
          {progress.issue && <p>{running && progress.attempt > 1 && `修复中 · ${progress.attempt - 1}/2 · `}{progress.issue}</p>}
          {progress.spend && <p>本次请求 · {formatSpend(progress.spend)}</p>}
          <p>已入库 {progress.saved} 集，{!localOnly && `写入 ${progress.memories} 条剧情，`}跳过 {progress.skipped} 集。{progress.protected > 0 && `保留 ${progress.protected} 条人工校对。`}</p>
        </div>}
        {error && <p role="alert" className="text-destructive">{error}</p>}
        {running ? <>
          <p className="text-muted-foreground">离开面板会停止任务，已入库的集数和已核验批次会保留。</p>
          <Button variant="outline" size="sm" disabled={stopping} onClick={() => void stop()}>{stopping ? "正在停止…" : "停止补录"}</Button>
        </> : draft ? (
          <div className="flex flex-wrap gap-2">
            <Button size="sm" variant="outline" onClick={() => setProgress({ ...progress, review: undefined })}>返回调整</Button>
            <Button size="sm" disabled={!!keep.length && !kept.length} onClick={() => void start()}>
              确认入库 · {kept.length} 条{selected.length > 1 && "，继续下一集"}
            </Button>
          </div>
        ) : complete ? (
          <Button size="sm" onClick={() => onClose(true)}>{localOnly ? "浏览已存字幕" : "查看剧情时间线"}</Button>
        ) : (
          <Button size="sm" className="w-full" disabled={!selected.length || (!localOnly && !models) || loading || !!inspecting || needsCheck} onClick={() => void start()}>
            {localOnly ? "仅本地入库" : review ? "分析并审核" : "分析并入库"} · {selected.length} 集
          </Button>
        )}
      </div>
    </section>
  );
}
