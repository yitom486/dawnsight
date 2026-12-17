import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useState } from "react";
import {
  BookOpen,
  RefreshCw,
  Search,
  ShieldCheck,
  ShieldOff,
  Trash2,
} from "lucide-react";

import { usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import { storyArchiveKey, storyArchiveRootKey } from "@dawnsight/query-keys";
import { Badge } from "@dawnsight/ui/badge";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { ScrollArea } from "@dawnsight/ui/scroll-area";
import { Separator } from "@dawnsight/ui/separator";
import { cn } from "@dawnsight/ui/utils";

import {
  clearStoryMemory,
  deleteStoryClaim,
  deleteStoryEntity,
  editCharacterAlias,
  getStoryArchive,
  updateStoryClaim,
  updateStoryEntity,
} from "../api";
import type {
  StoryArchive,
  StoryClaim,
  StoryClaimStatus,
  StoryEntityKind,
  StoryScopeMode,
} from "../types";
import { namesForSearch } from "../depth";
import { Pages, RelationHistory, StoryRecap } from "./StoryHistory";
import { SubtitleShelf } from "./SubtitleShelf";
import { CompanionSettings } from "./Companion";
import { StoryAutomation } from "./StoryAutomation";
import { useStoryPreferences } from "../automatic";
import { StoryBackfill } from "./StoryBackfill";
import { StoryClaimCard } from "./StoryClaimCard";
import { StoryEntityCard } from "./StoryEntityCard";
import { formatEpisodeMoment } from "./StoryEvidenceRow";

type ArchiveTab = "entities" | "relations" | "timeline" | "foreshadow" | "recap" | "knowledge";

const ARCHIVE_TABS: readonly { id: ArchiveTab; label: string }[] = [
  { id: "entities", label: "人物" },
  { id: "relations", label: "关系" },
  { id: "timeline", label: "时间线" },
  { id: "foreshadow", label: "伏笔" },
  { id: "recap", label: "回顾" },
  { id: "knowledge", label: "知识库" },
];

const SCOPE_OPTIONS: readonly {
  value: StoryScopeMode;
  label: string;
  shortLabel: string;
}[] = [
  { value: "up_to_anchor", label: "按当前进度防剧透", shortLabel: "防剧透" },
  { value: "strict", label: "严格 · 只看进度内已看证据", shortLabel: "严格" },
  { value: "rewatch", label: "二刷 · 查看全部已看证据", shortLabel: "二刷" },
  { value: "current_episode", label: "看到本集完整内容", shortLabel: "本集" },
  { value: "full_series", label: "查看全剧档案（含剧透）", shortLabel: "全剧" },
];

const ANCHOR_BUCKET_MS = 15_000;

function matchesSearch(needle: string, fields: (string | null | undefined)[]): boolean {
  if (!needle) return true;
  return fields.some((field) => field != null && field.toLowerCase().includes(needle));
}

function entityRichnessScore(
  entity: StoryArchive["entities"][number],
  claimCountByName: Map<string, number>,
): number {
  const names = new Set(
    [entity.displayName, ...entity.aliases]
      .map((value) => value.trim().toLowerCase())
      .filter((value) => value.length > 0),
  );
  let claimCount = 0;
  for (const name of names) {
    claimCount += claimCountByName.get(name) ?? 0;
  }
  const summary = entity.summary?.trim() ?? "";
  const hasRichSummary = summary.length > 0 && !summary.startsWith("演员：");
  const hasActorStub = summary.length > 0;
  const hasNonMetadataSource = entity.source !== "metadata_cast";

  return (
    claimCount * 100 +
    (entity.userLocked ? 50 : 0) +
    (hasRichSummary ? 20 : hasActorStub ? 4 : 0) +
    (hasNonMetadataSource ? 10 : 0) +
    Math.min(entity.aliases.length, 5) * 2
  );
}

export function StoryArchivePanel() {
  const mediaPath = usePlayerStore((s) => s.currentFile);
  const currentTimeMs = usePlayerStore((s) => s.seekOriginMs ?? s.replay?.returnMs ?? s.currentTimeMs);
  const revision = usePlayerStore((s) => s.replay?.id ?? s.revision);
  const queryClient = useQueryClient();

  const [backfill, setBackfill] = useState<{ view: "local" | "analysis" | "shelf"; path: string; season: number; episode: number } | null>(null);
  useEffect(() => {
    setBackfill((current) => current?.path === mediaPath ? current : null);
  }, [mediaPath]);
  const [scopeMode, setScopeMode] = useState<StoryScopeMode>("up_to_anchor");
  const watchedOnly = scopeMode === "strict" || scopeMode === "rewatch";
  const [activeTab, setActiveTab] = useState<ArchiveTab>("entities");
  const [searchText, setSearchText] = useState("");
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);
  const [pendingClear, setPendingClear] = useState<"episode" | "series" | null>(null);

  // Coarse 15s bucket avoids re-querying SQLite on every playback progress tick
  // while unlocking newly revealed moments naturally as the user watches.
  const anchorBucketMs =
    scopeMode === "up_to_anchor" || watchedOnly
      ? Math.floor(currentTimeMs / ANCHOR_BUCKET_MS) * ANCHOR_BUCKET_MS
      : 0;

  const archiveQuery = useQuery({
    queryKey: [...storyArchiveKey(mediaPath, scopeMode), anchorBucketMs, revision] as const,
    queryFn: () =>
      getStoryArchive({
        mediaPath: mediaPath!,
        positionMs: currentTimeMs,
        scopeMode,
      }),
    enabled: Boolean(mediaPath),
    retry: false,
    staleTime: watchedOnly ? 0 : 3_000,
    gcTime: 0,
    refetchOnMount: "always",
    refetchOnWindowFocus: true,
    placeholderData: (previousData, previousQuery) =>
      !watchedOnly && previousData?.scopeMode === scopeMode && mediaPath &&
      previousQuery?.queryKey[1] === mediaPath && previousData.positionMs <= currentTimeMs
        ? previousData
        : undefined,
  });

  const handleManualRefresh = async () => {
    setActionError(null);
    const result = await archiveQuery.refetch();
    if (result.error) {
      setActionNotice(null);
      setActionError(errorMessage(result.error));
      return;
    }
    setActionNotice("已从本地数据库同步最新剧情档案。");
  };

  const invalidateArchive = async () => {
    await queryClient.invalidateQueries({
      queryKey: storyArchiveRootKey(mediaPath),
    });
  };

  const claimUpdateMutation = useMutation({
    mutationFn: (input: {
      claimId: number;
      title: string;
      summary: string;
      status: StoryClaimStatus;
      predicate: string | null;
    }) =>
      updateStoryClaim({
        mediaPath: mediaPath!,
        ...input,
      }),
    onSuccess: async () => {
      setActionError(null);
      setActionNotice("已保存并锁定该条剧情记忆，AI 后续不会覆盖。");
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });

  const claimDeleteMutation = useMutation({
    mutationFn: (claimId: number) =>
      deleteStoryClaim({ mediaPath: mediaPath!, claimId }),
    onSuccess: async () => {
      setActionError(null);
      setActionNotice("已删除该条剧情记忆。");
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });

  const entityUpdateMutation = useMutation({
    mutationFn: (input: {
      entityId: number;
      displayName: string;
      kind: StoryEntityKind;
      summary: string | null;
    }) =>
      updateStoryEntity({
        mediaPath: mediaPath!,
        ...input,
      }),
    onSuccess: async () => {
      setActionError(null);
      setActionNotice("已更新并锁定该档案条目。");
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });

  const entityDeleteMutation = useMutation({
    mutationFn: (entityId: number) =>
      deleteStoryEntity({ mediaPath: mediaPath!, entityId }),
    onSuccess: async () => {
      setActionError(null);
      setActionNotice("已删除该人物/实体档案。");
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });

  const clearMutation = useMutation({
    mutationFn: (mode: "episode" | "series") => {
      const archive = archiveQuery.data;
      if (archive?.seriesStableId) useStoryPreferences.getState().configure(archive.seriesStableId);
      return clearStoryMemory({
        mediaPath: mediaPath!,
        season: mode === "episode" ? archive?.currentSeason ?? 1 : null,
        episode: mode === "episode" ? archive?.currentEpisode ?? 1 : null,
      });
    },
    onSuccess: async (report, mode) => {
      setPendingClear(null);
      setActionError(null);
      setActionNotice(
        mode === "episode"
          ? `已清理本集 ${report.claimsDeleted} 条 AI 剧情记忆（私人笔记不受影响）。`
          : `已清空本剧 ${report.entitiesDeleted} 条档案与 ${report.claimsDeleted} 条记忆（私人笔记不受影响）。`,
      );
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });

  const aliasMutation = useMutation({
    mutationFn: editCharacterAlias,
    onSuccess: async (_, input) => {
      setActionError(null);
      setActionNotice(input.remove ? "已撤销手动别名。" : "已确认别名，原有台词和历史记录保留。");
      await invalidateArchive();
    },
    onError: (error: unknown) => {
      setActionNotice(null);
      setActionError(errorMessage(error));
    },
  });
  const busy =
    watchedOnly || aliasMutation.isPending ||
    claimUpdateMutation.isPending ||
    claimDeleteMutation.isPending ||
    entityUpdateMutation.isPending ||
    entityDeleteMutation.isPending ||
    clearMutation.isPending;

  // Never paint a broader result during a scope change or backward seek.
  const data = archiveQuery.data;
  const archive = (
    archiveQuery.isError || data?.scopeMode !== scopeMode ||
    ((scopeMode === "strict" || scopeMode === "up_to_anchor") && data.positionMs > currentTimeMs)
  ) ? null : data ?? null;
  const needle = searchText.trim().toLowerCase();

  const filteredEntities = useMemo(() => {
    if (!archive) return [];
    const claimCountByName = new Map<string, number>();
    const knownMatches = new Set<number>();
    for (const claim of archive.claims) {
      for (const mark of claim.knownBy ?? []) {
        if (matchesSearch(needle, [claim.title, claim.summary, mark.quote])) knownMatches.add(mark.entityId);
      }
      for (const raw of [claim.subjectName, claim.objectName]) {
        const key = raw?.trim().toLowerCase() ?? "";
        if (key) {
          claimCountByName.set(key, (claimCountByName.get(key) ?? 0) + 1);
        }
      }
    }
    return archive.entities
      .filter((entity) =>
        knownMatches.has(entity.id) || matchesSearch(needle, [
          entity.displayName,
          entity.summary,
          ...entity.aliases,
        ]),
      )
      .map((entity, index) => ({
        entity,
        index,
        score: entityRichnessScore(entity, claimCountByName),
      }))
      .sort((a, b) => b.score - a.score || a.index - b.index)
      .map((item) => item.entity);
  }, [archive, needle]);

  const filteredClaims = useMemo(() => {
    if (!archive) return [];
    const aliases = namesForSearch(archive.entities);
    return archive.claims.filter((claim) =>
      matchesSearch(needle, [
        claim.title,
        claim.summary,
        claim.subjectName,
        claim.objectName,
        claim.predicate,
        ...aliases(claim.subjectName),
        ...aliases(claim.objectName),
        ...claim.evidence.map(e => e.quote),
        ...(claim.knownBy ?? []).flatMap((item) => [item.name, item.quote]),
      ]),
    );
  }, [archive, needle]);

  const relationClaims = useMemo(
    () => filteredClaims.filter((claim) => claim.kind === "relation"),
    [filteredClaims],
  );

  const timelineClaims = useMemo(
    () =>
      filteredClaims.filter(
        (claim) =>
          claim.kind === "event" ||
          claim.kind === "fact" ||
          claim.kind === "reveal",
      ),
    [filteredClaims],
  );

  const openForeshadows = useMemo(
    () =>
      filteredClaims.filter(
        (claim) =>
          claim.kind === "foreshadow" &&
          claim.status !== "resolved" &&
          claim.status !== "superseded",
      ),
    [filteredClaims],
  );

  const resolvedForeshadows = useMemo(
    () =>
      filteredClaims.filter(
        (claim) =>
          claim.kind === "foreshadow" &&
          (claim.status === "resolved" || claim.status === "superseded"),
      ),
    [filteredClaims],
  );

  if (!mediaPath) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2 p-6 text-center text-xs text-muted-foreground">
        <BookOpen className="size-7 text-muted-foreground/60" />
        <p className="font-medium text-foreground">打开视频后自动展示剧情档案</p>
        <p className="max-w-56 leading-relaxed">
          AI 在章节分析或聊天过程中会自动维护人物、关系与伏笔档案，你可随时按防剧透进度查阅、跳播核对或纠错。
        </p>
      </div>
    );
  }

  const spoilerProtected = scopeMode !== "full_series";
  const currentSeason = archive?.currentSeason ?? 1;
  const currentEpisode = archive?.currentEpisode ?? 1;

  if (backfill?.path === mediaPath && !watchedOnly) {
    if (backfill.view === "shelf") {
      return <SubtitleShelf key={mediaPath} mediaPath={mediaPath}
        onClose={() => setBackfill(null)}
        onImport={(view) => setBackfill({ ...backfill, view })} />;
    }
    return <StoryBackfill localOnly={backfill.view === "local"} key={mediaPath} season={backfill.season} episode={backfill.episode} mediaPath={mediaPath}
      refresh={invalidateArchive} onClose={(timeline) => {
        if (backfill.view === "local") {
          setBackfill({ ...backfill, view: "shelf" });
          return;
        }
        setBackfill(null);
        if (timeline) {
          setSearchText("");
          setActiveTab("timeline");
        }
      }} />;
  }

  const openShelf = () => setBackfill({ path: mediaPath, season: currentSeason, episode: currentEpisode, view: "shelf" });
  const actors = archive?.entities.filter((entity) => entity.kind === "character") ?? [];
  const renderClaimList = (items: StoryClaim[], emptyText: string) => {
    if (items.length === 0) {
      return (
        <p className="py-6 text-center text-xs text-muted-foreground">
          {emptyText}
        </p>
      );
    }
    return (
      <div className="space-y-2">
        <Pages items={items}>{(claim) => (
          <StoryClaimCard
            key={JSON.stringify([mediaPath, scopeMode, claim.id])}
            claim={claim}
            actors={actors}
            seriesStableId={archive?.seriesStableId ?? ""}
            currentSeason={currentSeason}
            currentEpisode={currentEpisode}
            busy={busy}
            replayScope={archive && (scopeMode === "strict" || scopeMode === "rewatch")
              ? { scopeMode, positionMs: archive.positionMs } : undefined}
            readOnly={watchedOnly}
            onUpdate={async (input) => {
              await claimUpdateMutation.mutateAsync(input);
            }}
            onDelete={async (claimId) => {
              await claimDeleteMutation.mutateAsync(claimId);
            }}
          />
        )}</Pages>
      </div>
    );
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
      {/* Header: series title, watch progress, spoiler scope selector */}
      <div className="shrink-0 space-y-2 border-b border-border px-3 py-2.5">
        <div className="flex items-start justify-between gap-2">
          <div className="min-w-0 flex-1">
            <p className="truncate text-xs font-semibold text-foreground">
              {archive?.seriesTitle ?? "正在读取剧情档案…"}
            </p>
            <p className="text-[11px] text-muted-foreground">
              {archive?.isSeries
                ? `当前位置 ${formatEpisodeMoment(currentSeason, currentEpisode, currentTimeMs)}`
                : `当前位置 ${formatTime(currentTimeMs)}`}
            </p>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            <Badge
              variant="outline"
              className={cn(
                "gap-1 px-1.5 py-0.5 text-[10px]",
                spoilerProtected
                  ? "border-success/40 bg-success/10 text-foreground dark:text-success"
                  : "border-destructive/40 bg-destructive/10 text-destructive",
              )}
            >
              {spoilerProtected ? (
                <ShieldCheck className="size-3" />
              ) : (
                <ShieldOff className="size-3" />
              )}
              {SCOPE_OPTIONS.find((item) => item.value === scopeMode)?.shortLabel}
            </Badge>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              aria-label="刷新剧情档案"
              disabled={archiveQuery.isFetching}
              className="size-6 p-0 text-muted-foreground"
              onClick={() => void handleManualRefresh()}
            >
              <RefreshCw
                className={cn("size-3.5", archiveQuery.isFetching && "animate-spin")}
              />
            </Button>
          </div>
        </div>

        <div className="flex items-center gap-1.5">
          <select
            value={scopeMode}
            onChange={(e) => {
              setScopeMode(e.target.value as StoryScopeMode);
              setPendingClear(null);
              setActionError(null);
              setActionNotice(null);
              setSearchText("");
            }}
            aria-label="防剧透范围"
            className="h-7 min-w-0 flex-1 rounded-md border border-input bg-background px-2 text-[11px] text-foreground"
          >
            {SCOPE_OPTIONS.map((opt) => (
              <option
                key={opt.value}
                value={opt.value}
                className="bg-popover text-popover-foreground"
              >
                {opt.label}
              </option>
            ))}
          </select>
          {archive?.isSeries && !watchedOnly && (
            <Button size="sm" variant="outline" className="h-7 shrink-0 text-xs" disabled={busy}
              onClick={openShelf}>字幕库</Button>
          )}
          {archive?.isSeries && !watchedOnly && (
            <Button size="sm" variant="outline" className="h-7 shrink-0 text-xs" disabled={busy}
              onClick={() => setBackfill({ path: mediaPath, season: currentSeason, episode: currentEpisode, view: "analysis" })}>AI 补录前集</Button>
          )}
        </div>

        {watchedOnly ? (
          <p className="text-[11px] leading-relaxed text-muted-foreground" role="status">
            {archive && (archive.coverage.watchedMs == null
              ? "暂时无法核验当前剧集，已隐藏档案。"
              : archive.coverage.watchedMs === 0
                ? "本集尚无可确认的正片观看记录。"
                : `本集已确认观看 ${formatTime(archive.coverage.watchedMs)}。`)}
            {scopeMode === "strict"
              ? "仅显示当前进度内有完整观看记录的证据。"
              : "可查看以前看过的后续剧情，仍排除跳过的片段。"}
            可回看已标记的角色原句，档案只读，聊天设置不变。
          </p>
        ) : null}

        {archive ? (
          <div className="grid grid-cols-4 gap-1 rounded-md bg-muted/40 p-1 text-center">
            {(
              [
                { tab: "entities", count: archive.stats.entityCount, label: "人物/实体" },
                { tab: "relations", count: archive.stats.relationCount, label: "关系" },
                { tab: "timeline", count: archive.stats.eventCount, label: "事件" },
                { tab: "foreshadow", count: archive.stats.foreshadowOpenCount, label: "未解伏笔" },
              ] as const
            ).map((tile) => {
              const active = activeTab === tile.tab;
              return (
                <button
                  key={tile.tab}
                  type="button"
                  onClick={() => setActiveTab(tile.tab)}
                  aria-label={`查看${tile.label}（${tile.count}）`}
                  className={cn(
                    "rounded px-1 py-1 transition-colors hover:bg-background/70",
                    active && "bg-background shadow-xs",
                  )}
                >
                  <p className="text-xs font-semibold text-foreground">
                    {tile.count}
                  </p>
                  <p className="text-[10px] text-muted-foreground">
                    {tile.label}
                  </p>
                </button>
              );
            })}
          </div>
        ) : null}

        {/* Tabs */}
        <div
          role="tablist"
          aria-label="剧情档案分类"
          className="grid grid-cols-6 gap-1 rounded-md bg-muted/40 p-0.5"
        >
          {ARCHIVE_TABS.map((tab) => {
            const active = activeTab === tab.id;
            return (
              <button
                key={tab.id}
                type="button"
                role="tab"
                aria-selected={active}
                onClick={() => setActiveTab(tab.id)}
                className={cn(
                  "rounded px-1.5 py-1 text-[11px] font-medium transition-colors",
                  active
                    ? "bg-background text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {tab.label}
              </button>
            );
          })}
        </div>

        {mediaPath && <CompanionSettings path={mediaPath} key={mediaPath}/>}
        {archive?.isSeries && mediaPath && !watchedOnly && archive.seriesStableId.startsWith("tmdb:tv:") && (
          <StoryAutomation key={archive.seriesStableId} series={archive.seriesStableId} path={mediaPath} />
        )}
        {activeTab !== "knowledge" ? (
          <div className="relative">
            <Search className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
            <Input
              value={searchText}
              onChange={(e) => setSearchText(e.target.value)}
              placeholder="筛选人物、别名、关系或剧情关键词…"
              aria-label="筛选剧情档案"
              className="h-7 pl-7 text-xs"
            />
          </div>
        ) : null}
      </div>

      {/* Notices & errors */}
      {archiveQuery.isError ? (
        <div className="shrink-0 space-y-1.5 border-b border-border bg-destructive/5 px-3 py-2 text-xs">
          <p className="text-destructive" role="alert">
            {errorMessage(archiveQuery.error)}
          </p>
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="h-6 px-2 text-[11px]"
            onClick={() => void archiveQuery.refetch()}
          >
            重试
          </Button>
        </div>
      ) : null}

      {actionError ? (
        <div className="shrink-0 border-b border-border bg-destructive/5 px-3 py-1.5 text-[11px] text-destructive" role="alert">
          {actionError}
        </div>
      ) : null}

      {actionNotice ? (
        <div className="shrink-0 flex items-center justify-between gap-2 border-b border-border bg-primary/5 px-3 py-1.5 text-[11px] text-foreground">
          <span>{actionNotice}</span>
          <button
            type="button"
            className="text-muted-foreground hover:text-foreground"
            onClick={() => setActionNotice(null)}
          >
            关闭
          </button>
        </div>
      ) : null}

      {/* Main scrollable body */}
      <ScrollArea key={scopeMode} className="min-h-0 flex-1">
        <div className="space-y-2.5 p-3">
          {archiveQuery.isLoading && !archive ? (
            <p className="py-8 text-center text-xs text-muted-foreground">
              正在加载剧情档案…
            </p>
          ) : null}

          {archive && activeTab === "entities" ? (
            filteredEntities.length === 0 ? (
              <div className="space-y-1 py-8 text-center text-xs text-muted-foreground">
                <p>当前进度下暂无人物或实体档案。</p>
                <p className="text-[11px]">
                  无需手动录入：你在聊剧情或生成章节时，AI 会自动沉淀人物、别名与经历。
                </p>
              </div>
            ) : (
              <div className="space-y-2">
                <Pages items={filteredEntities}>{(entity) => (
                  <StoryEntityCard
                    key={JSON.stringify([mediaPath, scopeMode, entity.id, entity.aliases])}
                    onAlias={scopeMode === "up_to_anchor" && archive.isSeries && archive.seriesStableId.startsWith("tmdb:tv:") && mediaPath
                      ? (alias, remove) => aliasMutation.mutate({mediaPath, series:archive.seriesStableId, entityId:entity.id, alias, remove})
                      : undefined}
                    entity={entity}
                    claims={archive.claims}
                    currentSeason={currentSeason}
                    currentEpisode={currentEpisode}
                    busy={busy}
                    readOnly={watchedOnly}
                    onUpdate={async (input) => {
                      await entityUpdateMutation.mutateAsync(input);
                    }}
                    onDelete={async (entityId) => {
                      await entityDeleteMutation.mutateAsync(entityId);
                    }}
                  />
                )}</Pages>
              </div>
            )
          ) : null}

          {archive && activeTab === "relations" && (
            <RelationHistory key={JSON.stringify([mediaPath,scopeMode])} claims={relationClaims} render={renderClaimList}/>
          )}
          {archive && activeTab === "recap" && (
            <StoryRecap key={JSON.stringify([mediaPath,scopeMode])} claims={filteredClaims} entities={archive.entities} render={renderClaimList}/>
          )}
          {archive && activeTab === "timeline"
            ? renderClaimList(
                timelineClaims,
                "当前范围内暂无事件。可整理已看台词或补录已看完的前集。",
              )
            : null}

          {archive && activeTab === "foreshadow" ? (
            <div className="space-y-3">
              <div className="space-y-1.5">
                <p className="text-[11px] font-medium text-foreground">
                  尚未揭晓 / 进行中（{openForeshadows.length}）
                </p>
                {renderClaimList(
                  openForeshadows,
                  "当前进度下暂无未回收的伏笔线索。",
                )}
              </div>
              {resolvedForeshadows.length > 0 ? (
                <>
                  <Separator />
                  <div className="space-y-1.5">
                    <p className="text-[11px] font-medium text-muted-foreground">
                      已回收 / 已揭晓（{resolvedForeshadows.length}）
                    </p>
                    {renderClaimList(resolvedForeshadows, "")}
                  </div>
                </>
              ) : null}
            </div>
          ) : null}

          {archive && activeTab === "knowledge" ? (
            <div className="space-y-3 text-xs">
              <section className="space-y-2 rounded-lg border border-border bg-card/70 p-3">
                <p className="font-medium text-foreground">知识覆盖度</p>
                {archive.isSeries && !watchedOnly && (
                  <Button size="sm" variant="outline" className="w-full text-xs" disabled={busy} onClick={openShelf}>
                    <Search className="size-3.5" /> 导入或搜索前集字幕
                  </Button>
                )}
                <dl className="space-y-1.5 text-[11px]">
                  {watchedOnly ? (
                    <div className="flex items-center justify-between gap-2">
                      <dt className="text-muted-foreground">有正片观看记录的集数</dt>
                      <dd>{archive.coverage.episodesInScope} 集</dd>
                    </div>
                  ) : (
                    <>
                      <div className="flex items-center justify-between gap-2">
                        <dt className="text-muted-foreground">字幕全文索引</dt>
                        <dd className="font-medium text-foreground">
                          {archive.coverage.indexedSubtitleEpisodes} /{" "}
                          {archive.coverage.episodesInScope} 集（共{" "}
                          {archive.coverage.totalEpisodes} 集）
                        </dd>
                      </div>
                      <div className="flex items-center justify-between gap-2">
                        <dt className="text-muted-foreground">章节分析完成</dt>
                        <dd className="font-medium text-foreground">
                          {archive.coverage.analyzedChapterEpisodes} /{" "}
                          {archive.coverage.episodesInScope} 集
                        </dd>
                      </div>
                    </>
                  )}
                  <div className="flex items-center justify-between gap-2">
                    <dt className="text-muted-foreground">待核实的 AI 推断</dt>
                    <dd className="font-medium text-foreground">
                      {archive.stats.inferredCount} 条
                    </dd>
                  </div>
                  <div className="flex items-center justify-between gap-2">
                    <dt className="text-muted-foreground">已回收伏笔</dt>
                    <dd className="font-medium text-foreground">
                      {archive.stats.foreshadowResolvedCount} 条
                    </dd>
                  </div>
                </dl>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  AI 剧情记忆在主聊天与章节 Agent 之间自动共享，切换模型不会丢失；你手动编辑或确认的条目会被锁定，不会被后续 AI 覆盖。
                </p>
              </section>

              <section className="space-y-2 rounded-lg border border-border bg-card/70 p-3">
                <p className="font-medium text-foreground">记忆维护</p>
                <p className="text-[11px] leading-relaxed text-muted-foreground">
                  清理操作仅移除 AI 沉淀的剧情记忆，不会影响你的私人笔记、已发布章节或字幕索引。
                </p>

                <div className="flex flex-wrap gap-2 pt-1">
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    className="h-7 gap-1 text-[11px]"
                    onClick={() => setPendingClear("episode")}
                  >
                    <Trash2 className="size-3" />
                    清理第 {String(currentEpisode).padStart(2, "0")} 集记忆
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    disabled={busy}
                    className="h-7 gap-1 text-[11px] text-destructive hover:text-destructive"
                    onClick={() => setPendingClear("series")}
                  >
                    <Trash2 className="size-3" />
                    清空整部剧记忆
                  </Button>
                </div>

                {pendingClear ? (
                  <div className="space-y-2 rounded-md border border-destructive/40 bg-destructive/5 p-2.5 text-[11px]">
                    <p className="font-medium text-destructive">
                      {pendingClear === "episode"
                        ? `确认清理第 ${String(currentEpisode).padStart(2, "0")} 集的剧情记忆及关联的角色获知标记？`
                        : `确认清空《${archive.seriesTitle}》的全部剧情记忆、角色获知标记与人物档案？`}
                    </p>
                    <p>确认后将同时关闭本剧的自动整理。</p>
                    <div className="flex items-center gap-1.5">
                      <Button
                        type="button"
                        size="sm"
                        variant="destructive"
                        disabled={busy}
                        className="h-6 px-2.5 text-[11px]"
                        onClick={() => void clearMutation.mutateAsync(pendingClear)}
                      >
                        确认清理
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        disabled={busy}
                        className="h-6 px-2 text-[11px]"
                        onClick={() => setPendingClear(null)}
                      >
                        取消
                      </Button>
                    </div>
                  </div>
                ) : null}
              </section>
            </div>
          ) : null}
        </div>
      </ScrollArea>
    </div>
  );
}
