import { useEffect, useState } from "react";
import { CloudDownload } from "lucide-react";
import { useQuery } from "@tanstack/react-query";

import { WorkshopTask } from "./WorkshopTask";
import { importTrack } from "../research/api";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { errorMessage } from "@/lib/format";

import { LANG_PRESETS } from "../../../../../../packages/transcript-ui/src/cueSelectors";
import {
  downloadSubtitleCandidate,
  getSubtitleProviderStatus,
  parseMediaFilename,
  searchOnlineSubtitles,
  setSubtitleProviderKey,
  validateSubtitleProviderKey,
  type ParsedMediaName,
  type SubtitleCandidate,
} from "../api";

/** ISO 639-2/B bibliographic -> 639-1 for the common audio languages. */
const AUDIO_LANG_MAP: Record<string, string> = {
  chi: "zh",
  zho: "zh",
  eng: "en",
  kor: "ko",
  jpn: "ja",
  fre: "fr",
  fra: "fr",
  ger: "de",
  deu: "de",
  spa: "es",
  ita: "it",
  rus: "ru",
  por: "pt",
  ara: "ar",
  hin: "hi",
  tha: "th",
  vie: "vi",
  ind: "id",
  msa: "ms",
  tur: "tr",
  pol: "pl",
  nld: "nl",
  dut: "nl",
  swe: "sv",
  nor: "no",
  dan: "da",
  fin: "fi",
  ell: "el",
  gre: "el",
  heb: "he",
  ukr: "uk",
};

export function guessOriginalLang(audioLanguage: string | null): string | null {
  const raw = audioLanguage?.trim().toLowerCase() ?? "";
  if (raw === "") return null;
  if (/^[a-z]{2}$/.test(raw)) return raw;
  return AUDIO_LANG_MAP[raw] ?? null;
}

function fileStem(path: string): string {
  const base = path.split(/[/\\]/).pop() ?? path;
  const dot = base.lastIndexOf(".");
  return dot > 0 ? base.slice(0, dot) : base;
}

function formatSize(bytes: number): string {
  if (bytes <= 0) return "未知大小";
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(0)} KB`;
}

type Props = {
  mediaPath: string;
  audioLanguage: string | null;
  disabled: boolean;
  allowAutomatic?: boolean;
  onDownloaded: (choiceId: string) => void | Promise<void>;
};

export function OnlineSubtitleSection({
  mediaPath,
  audioLanguage,
  disabled,
  onDownloaded,
  allowAutomatic,
}: Props) {
  const [keyInput, setKeyInput] = useState("");
  const [keyBusy, setKeyBusy] = useState(false);
  const [checkBusy, setCheckBusy] = useState(false);
  const [keyMessage, setKeyMessage] = useState<string | null>(null);
  const [parsed, setParsed] = useState<ParsedMediaName | null>(null);
  const [draft, setDraft] = useState<{ title?: string; season?: string; episode?: string }>({});
  const title = draft.title ?? parsed?.key.replace(/\./g, " ") ?? fileStem(mediaPath);
  const season = draft.season ?? parsed?.season?.toString() ?? "";
  const episode = draft.episode ?? parsed?.episode?.toString() ?? "";
  const [targetLang, setTargetLang] = useState("zh");
  const [candidates, setCandidates] = useState<SubtitleCandidate[] | null>(null);
  const [notice, setNotice] = useState("");
  const [searchBusy, setSearchBusy] = useState(false);
  const [downloadingKey, setDownloadingKey] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const candidateKey = (candidate: SubtitleCandidate, index: number) =>
    `${candidate.provider}-${candidate.language}-${candidate.releaseName}-${index}`;

  useEffect(() => {
    // The form is keyed by media path. A late filename hint only fills untouched fields.
    let live = true;
    parseMediaFilename(fileStem(mediaPath)).then(
      (hint) => {
        if (live && typeof hint?.key === "string") setParsed(hint);
      },
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [mediaPath]);

  const statusQuery = useQuery({
    queryKey: ["subtitleProviders"],
    queryFn: getSubtitleProviderStatus,
    staleTime: 60_000,
    retry: false,
  });

  const subdl = statusQuery.data?.find((p) => p.id === "subdl");
  const originalLang = guessOriginalLang(audioLanguage);
  const prefer = [
    ...new Set(
      [targetLang, originalLang, "en"].filter(
        (lang): lang is string => Boolean(lang),
      ),
    ),
  ];

  async function handleSaveKey() {
    if (keyBusy) return;
    setKeyBusy(true);
    setKeyMessage(null);
    try {
      await setSubtitleProviderKey("subdl", keyInput);
      await statusQuery.refetch();
      setKeyInput("");
      setKeyMessage("已保存（仅存本机）");
    } catch (err) {
      setKeyMessage(errorMessage(err));
    } finally {
      setKeyBusy(false);
    }
  }

  async function handleCheckKey() {
    if (checkBusy || keyInput.trim() === "") return;
    setCheckBusy(true);
    setKeyMessage(null);
    try {
      const result = await validateSubtitleProviderKey("subdl", keyInput);
      setKeyMessage(result.verified ? "SubDL Key 有效，可保存使用" : result.message);
    } catch (err) {
      setKeyMessage(errorMessage(err));
    } finally {
      setCheckBusy(false);
    }
  }

  async function handleSearch(automatic = false) {
    if (searchBusy || downloadingKey !== null) return;
    setSearchBusy(true);
    setError(null);
    try {
      setNotice("");
      setCandidates(null);
      const query = {
        title: title.trim() || null,
        tmdbId: null,
        season: season.trim() === "" ? null : Number(season),
        episode: episode.trim() === "" ? null : Number(episode),
      };
      let found: SubtitleCandidate[];
      if (automatic) {
        const result = await importTrack(mediaPath, { mode: "online", language: targetLang, fallback: query });
        if (result.kind === "saved") {
          setNotice("在线字幕已入库 · " + result.lines + " 句");
          await onDownloaded(result.choice);
          return;
        }
        found = result.items;
        if (found.length) setNotice("无法确认唯一匹配。请核对版本后下载，再点「仅本地入库」。");
      } else {
        found = await searchOnlineSubtitles(mediaPath, query, prefer);
      }
      setCandidates(found);
      if (found.length === 0) setError("没有找到可用字幕，换个片名或语言试试");
    } catch (err) {
      setCandidates(null);
      setError(errorMessage(err));
    } finally {
      setSearchBusy(false);
    }
  }

  async function handleDownload(candidate: SubtitleCandidate, index: number) {
    if (searchBusy || downloadingKey) return;
    const key = candidateKey(candidate, index);
    setDownloadingKey(key);
    setError(null);
    try {
      const result = await downloadSubtitleCandidate(mediaPath, candidate);
      setCandidates((prev) =>
        prev?.map((item, i) =>
          candidateKey(item, i) === key ? { ...item, cached: true } : item,
        ) ?? null,
      );
      setNotice("");
      await onDownloaded(result.choiceId);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setDownloadingKey(null);
    }
  }

  const progress = searchBusy ? "正在搜索字幕…"
    : downloadingKey !== null ? "正在下载字幕…"
    : keyBusy ? "正在保存密钥…"
    : checkBusy ? "正在检查密钥…"
    : "";
  const busy = disabled || !!progress;

  return (
    <WorkshopTask
      title="在线字幕"
      icon={CloudDownload}
      hint="通过 SubDL 搜索或匹配，不写入视频目录"
      feedback={
        <>
          {progress && <p role="status">{progress}</p>}
          {keyMessage ? (
            <p className="break-words text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] text-muted-foreground">{keyMessage}</p>
          ) : null}
          {statusQuery.isError && !statusQuery.data ? (
            <p className="break-words text-[length:var(--text-ui-label)] leading-snug text-destructive">{errorMessage(statusQuery.error)}</p>
          ) : null}
          {error ? (
            <p className="break-words text-xs text-destructive" role="alert">{error}</p>
          ) : null}
          {notice && <p role="status">{notice}</p>}
        </>
      }
    >
      <div className="flex flex-wrap items-end gap-2">
        <label className="flex min-w-[10rem] flex-1 flex-col gap-1 text-xs">
          <span className="text-muted-foreground">
            SubDL Key
            {subdl?.hasKey
              ? "（已配置）"
              : statusQuery.data
                ? "（未配置）"
                : statusQuery.isError
                  ? "（检查失败）"
                  : "（检查中…）"}
          </span>
          <Input
            type="password"
            className="h-8 w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm disabled:opacity-50"
            value={keyInput}
            disabled={busy}
            placeholder="粘贴 Key 后保存"
            onChange={(e) => setKeyInput(e.target.value)}
          />
        </label>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={busy || keyInput.trim() === ""}
          onClick={() => void handleCheckKey()}
        >
          {checkBusy ? "检测中…" : "检测"}
        </Button>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={busy || keyInput.trim() === ""}
          onClick={() => void handleSaveKey()}
        >
          {keyBusy ? "保存中…" : "保存 Key"}
        </Button>
      </div>
      {allowAutomatic && <>
        <p className="text-muted-foreground">向 SubDL 查询媒体库编号或下方片名、季集。仅在媒体身份和首选语言唯一匹配时自动下载并入库，不调用 AI。</p>
        <Button size="sm" className="self-start" disabled={busy || !subdl?.hasKey || !title.trim()}
          onClick={() => void handleSearch(true)}>自动匹配并入库</Button>
      </>}
      <div className="flex flex-wrap items-end gap-2 border-t border-border/70 pt-[var(--space-ui-4)]">
        <label className="flex min-w-[10rem] flex-[2] flex-col gap-1 text-xs">
          <span className="text-muted-foreground">片名</span>
          <Input
            className="h-8 w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm disabled:opacity-50"
            value={title}
            disabled={busy}
            onChange={(e) => setDraft({ ...draft, title: e.target.value })}
          />
        </label>
        <label className="flex w-16 flex-col gap-1 text-xs">
          <span className="text-muted-foreground">季</span>
          <Input
            className="h-8 w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm disabled:opacity-50"
            value={season}
            disabled={busy}
            inputMode="numeric"
            onChange={(e) => setDraft({ ...draft, season: e.target.value })}
          />
        </label>
        <label className="flex w-16 flex-col gap-1 text-xs">
          <span className="text-muted-foreground">集</span>
          <Input
            className="h-8 w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm disabled:opacity-50"
            value={episode}
            disabled={busy}
            inputMode="numeric"
            onChange={(e) => setDraft({ ...draft, episode: e.target.value })}
          />
        </label>
        <label className="flex min-w-[7rem] flex-1 flex-col gap-1 text-xs">
          <span className="text-muted-foreground">优先语言</span>
          <NativeSelect
            size="sm"
            className="w-full"
            value={targetLang}
            disabled={busy}
            onChange={(e) => setTargetLang(e.target.value)}
          >
            {LANG_PRESETS.map((lang) => (
              <NativeSelectOption key={lang.value} value={lang.value}>
                {lang.label}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </label>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={busy || title.trim() === ""}
          onClick={() => void handleSearch()}
        >
          {searchBusy ? "搜索中…" : "搜索字幕"}
        </Button>
      </div>
      <p className="text-[length:var(--text-ui-label)] leading-snug text-muted-foreground">
        搜索顺序 {prefer.join(" → ")}
        {originalLang ? "（含音轨原语）" : ""}。普通搜索需手动下载。
      </p>

      {candidates && candidates.length > 0 ? (
        <ul className="flex max-h-44 flex-col gap-1 overflow-auto">
          {candidates.map((candidate, index) => {
            const key = candidateKey(candidate, index);
            const rowBusy = downloadingKey === key;
            return (
            <li
              key={key}
              className="flex items-center gap-2 rounded-md border border-border/50 px-2 py-1 text-xs"
            >
              <span className="shrink-0 rounded bg-secondary px-1.5 py-0.5 font-medium">
                {candidate.language}
              </span>
              <span className="min-w-0 flex-1 break-words" title={candidate.releaseName}>
                {candidate.releaseName || candidate.format}
                <span className="ml-1 text-muted-foreground">
                  · {formatSize(candidate.sizeBytes)}
                  {candidate.cached ? " · 已缓存" : ""}
                </span>
              </span>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                className="h-7 shrink-0 px-2 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)]"
                disabled={busy}
                onClick={() => void handleDownload(candidate, index)}
              >
                {rowBusy ? "下载中…" : candidate.cached ? "已下载" : "下载"}
              </Button>
            </li>
            );
          })}
        </ul>
      ) : null}
    </WorkshopTask>
  );
}
