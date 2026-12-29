import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { ChevronDown } from "lucide-react";
import { useEffect, useId, useMemo, useState } from "react";

import { Alert } from "@dawnsight/ui/alert";
import { Button } from "@dawnsight/ui/button";
import { Checkbox } from "@dawnsight/ui/checkbox";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@dawnsight/ui/collapsible";
import { Field as SharedField, FieldLabel } from "@dawnsight/ui/field";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { Progress } from "@dawnsight/ui/progress";
import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { usePlayerStore } from "@/features/player";
import { playerStatusText } from "@/features/player";
import { errorMessage } from "@/lib/format";

import { libraryRootFromPlaybackPath } from "../playbackRoot";
import { SeriesReadingSection } from "./SeriesReadingSection";

import {
  applyTmdbMediaMatch,
  applyWikipediaPage,
  listWikipediaStatuses,
  listTmdbStatuses,
  refreshTmdbMetadata,
  refreshWikipediaPage,
  deleteMetadataCredential,
  discoverLibraryAgentModels,
  discoverLibraryModels,
  getLibraryStatus,
  getMetadataCredentialStatus,
  listLibraryGroups,
  listPendingMediaGroups,
  previewMediaMatch,
  previewWikipediaEnrichment,
  scanLibraryNow,
  saveMetadataCredentials,
  searchTmdbDirect,
  setManualMediaTitle,
  startLibraryWatch,
  stopLibraryWatch,
  validateMetadataCredentials,
  validateTmdbCredentials,
} from "../api";
import { useLibrarySettingsStore } from "../settingsStore";
import { pickSingleCandidate } from "../autoMatch";
import {
  isAgentResolverReady,
  isDirectResolverReady,
} from "../resolverSettings";
import {
  buildModelOptions,
  buildReasoningOptions,
  mergeModelDefaults,
} from "@dawnsight/chat-ui/modelConfig";
import type {
  CredentialKind,
  CredentialValidationResult,
  CredentialValidationItem,
  AgentModelDiscoveryResult,
  MediaGroup,
  MetadataWriteResult,
  ModelDiscoveryResult,
  PendingMediaGroup,
  ResolverPreview,
  ResolverRunConfig,
  LibraryScanEvent,
  TmdbCandidate,
  TmdbFieldSelection,
  WikiEnrichmentCandidate,
  WikiEnrichmentPreview,
  WikiGroupStatus,
  TmdbGroupStatus,
  WikiMatchMethod,
} from "../types";

export type MediaLibraryPanelView = "workspace" | "settings";

export function MediaLibraryPanel({
  view = "workspace",
}: {
  view?: MediaLibraryPanelView;
}) {
  return view === "settings" ? (
    <LibrarySettingsContent />
  ) : (
    <LibraryWorkspaceContent />
  );
}

function LibraryWorkspaceContent() {
  const currentFile = usePlayerStore((state) => state.currentFile);
  const playbackStatus = usePlayerStore((state) => state.status);

  // The panel frame already titles this tab; the workspace keeps only its
  // description and the live current-media line (no second heading or
  // duplicate landmark label).
  return (
    <div className="flex min-h-0 flex-1 flex-col overflow-auto text-xs">
      <div className="shrink-0 border-b border-border px-3 py-3">
        <p className="text-muted-foreground">
          浏览系列、阅读进度，并从真实媒体条目继续播放。
        </p>
        {currentFile ? (
          <p
            className="mt-2 truncate text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] text-muted-foreground"
            title={currentFile}
          >
            当前媒体：{currentFile} ·{" "}
            {playerStatusText(playbackStatus, { hasMedia: true })}
          </p>
        ) : (
          <p className="mt-2 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] text-muted-foreground">
            尚未打开媒体；可从播放区打开本地文件或在线资源。
          </p>
        )}
      </div>
      <SeriesReadingSection />
    </div>
  );
}

function LibrarySettingsContent() {
  const queryClient = useQueryClient();
  const roots = useLibrarySettingsStore((state) => state.roots);
  const rootsFollowPlayback = useLibrarySettingsStore(
    (state) => state.rootsFollowPlayback,
  );
  const pollIntervalSecs = useLibrarySettingsStore((state) => state.pollIntervalSecs);
  const privacyAcknowledged = useLibrarySettingsStore((state) => state.privacyAcknowledged);
  const resolverProvider = useLibrarySettingsStore((state) => state.resolverProvider);
  const agentProfileId = useLibrarySettingsStore((state) => state.agentProfileId);
  const agentModelId = useLibrarySettingsStore((state) => state.agentModelId);
  const agentReasoningEffort = useLibrarySettingsStore((state) => state.agentReasoningEffort);
  const modelBaseUrl = useLibrarySettingsStore((state) => state.modelBaseUrl);
  const modelId = useLibrarySettingsStore((state) => state.modelId);
  const tmdbLanguage = useLibrarySettingsStore((state) => state.tmdbLanguage);
  const patchSettings = useLibrarySettingsStore((state) => state.patchSettings);
  const currentFile = usePlayerStore((state) => state.currentFile);
  const activeAcpProfileId = useAcpProfilesStore((state) => state.activeProfileId);
  const acpProfiles = useAcpProfilesStore((state) => state.profiles);
  const [error, setError] = useState<string | null>(null);
  const [titles, setTitles] = useState<Record<string, string>>({});
  const [previews, setPreviews] = useState<Record<string, ResolverPreview>>({});
  const [wikiPreviews, setWikiPreviews] = useState<Record<string, WikiEnrichmentPreview>>({});
  const [modelApiKey, setModelApiKey] = useState("");
  const [tmdbAccessToken, setTmdbAccessToken] = useState("");
  const [validation, setValidation] = useState<CredentialValidationResult | null>(null);
  const [tmdbValidation, setTmdbValidation] = useState<CredentialValidationItem | null>(null);
  const [modelConnection, setModelConnection] = useState<ModelDiscoveryResult | null>(null);
  const [agentConnection, setAgentConnection] = useState<AgentModelDiscoveryResult | null>(null);
  const [scanProgress, setScanProgress] = useState<LibraryScanEvent | null>(null);

  const statusQuery = useQuery({
    queryKey: ["library-status"],
    queryFn: getLibraryStatus,
    refetchInterval: (query) => query.state.data?.running ? 5_000 : false,
  });
  const watcherRefreshMs = statusQuery.data?.running
    ? Math.max(5, statusQuery.data.pollIntervalSecs) * 1_000
    : false;
  const pendingQuery = useQuery({
    queryKey: ["library-pending"],
    queryFn: listPendingMediaGroups,
    enabled: Boolean(statusQuery.data?.running),
    refetchInterval: watcherRefreshMs,
  });
  const primaryRoot = statusQuery.data?.roots[0] ?? roots[0] ?? "";
  const matchedQuery = useQuery({
    queryKey: ["library-groups", primaryRoot],
    queryFn: () => listLibraryGroups(primaryRoot),
    enabled: Boolean(statusQuery.data?.running && primaryRoot),
    refetchInterval: watcherRefreshMs,
  });
  const matchedGroups = useMemo(
    () =>
      (matchedQuery.data ?? []).filter(
        (group) => group.resolution.state === "matched",
      ),
    [matchedQuery.data],
  );
  // 首次展开才加载每组元数据。之后保留卡片，避免收起时丢失进行中的操作和反馈。
  const [openedMatchesRoot, setOpenedMatchesRoot] = useState<string | null>(null);
  const loadMatchedDetails = primaryRoot === openedMatchesRoot && matchedGroups.length > 0;
  const wikiStatusQuery = useQuery({
    queryKey: ["library-wiki-status", primaryRoot],
    queryFn: () => listWikipediaStatuses(primaryRoot),
    enabled: loadMatchedDetails,
  });
  const wikiStatusByKey = useMemo(() => {
    const map: Record<string, WikiGroupStatus> = {};
    for (const item of wikiStatusQuery.data ?? []) {
      map[item.groupKey] = item;
    }
    return map;
  }, [wikiStatusQuery.data]);
  const tmdbStatusQuery = useQuery({
    queryKey: ["library-tmdb-status", primaryRoot],
    queryFn: () => listTmdbStatuses(primaryRoot),
    enabled: loadMatchedDetails,
  });
  const tmdbStatusByKey = useMemo(() => {
    const map: Record<string, TmdbGroupStatus> = {};
    for (const item of tmdbStatusQuery.data ?? []) {
      map[item.groupKey] = item;
    }
    return map;
  }, [tmdbStatusQuery.data]);
  const credentialStatusQuery = useQuery({
    queryKey: ["library-credential-status"],
    queryFn: getMetadataCredentialStatus,
  });
  const selectedAgentProfileId = acpProfiles.some((profile) => profile.id === agentProfileId)
    ? agentProfileId
    : activeAcpProfileId;

  useEffect(() => {
    if (agentProfileId.trim() || !activeAcpProfileId) return;
    patchSettings({ agentProfileId: activeAcpProfileId });
  }, [activeAcpProfileId, agentProfileId, patchSettings]);

  const config = useMemo<ResolverRunConfig>(
    () => {
      const profiles = profilesHintFromStore(activeAcpProfileId, acpProfiles);
      const provider = resolverProvider === "acpAgent"
          ? {
            kind: "acpAgent" as const,
            profileId: selectedAgentProfileId,
            profiles,
            modelId: agentModelId || undefined,
            reasoningEffort: agentReasoningEffort || undefined,
          }
        : {
            kind: "directApi" as const,
            // Environment variables remain a development/CI fallback only.
            model: { baseUrl: modelBaseUrl, modelId, apiKeyEnv: "DAWNSIGHT_METADATA_MODEL_API_KEY" },
          };
      return {
        privacyAcknowledged,
        provider,
        tmdb: { accessTokenEnv: "DAWNSIGHT_TMDB_ACCESS_TOKEN", language: tmdbLanguage },
      };
    },
    [activeAcpProfileId, acpProfiles, agentModelId, agentReasoningEffort, modelBaseUrl, modelId, privacyAcknowledged, resolverProvider, selectedAgentProfileId, tmdbLanguage],
  );
  const refresh = async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["library-status"] }),
      queryClient.invalidateQueries({ queryKey: ["library-pending"] }),
    ]);
  };
  const persistPendingCredentials = async () => {
    const nextModelApiKey = modelApiKey.trim();
    const nextTmdbAccessToken = tmdbAccessToken.trim();
    if (!nextModelApiKey && !nextTmdbAccessToken) return;
    await saveMetadataCredentials({
      modelApiKey: nextModelApiKey || undefined,
      tmdbAccessToken: nextTmdbAccessToken || undefined,
    });
    setModelApiKey("");
    setTmdbAccessToken("");
    await queryClient.invalidateQueries({ queryKey: ["library-credential-status"] });
  };
  const startMutation = useMutation({
    mutationFn: () => startLibraryWatch({ roots, pollIntervalSecs }, setScanProgress),
    onSuccess: () => void refresh(),
    onError: (err) => setError(errorMessage(err)),
  });
  const stopMutation = useMutation({
    mutationFn: stopLibraryWatch,
    onSuccess: () => void refresh(),
    onError: (err) => setError(errorMessage(err)),
  });
  const scanNowMutation = useMutation({
    mutationFn: scanLibraryNow,
    onSuccess: () => void refresh(),
    onError: (err) => setError(errorMessage(err)),
  });
  const saveCredentialsMutation = useMutation({
    mutationFn: () => saveMetadataCredentials({
      modelApiKey: modelApiKey || undefined,
      tmdbAccessToken: tmdbAccessToken || undefined,
    }),
    onSuccess: () => {
      setModelApiKey("");
      setTmdbAccessToken("");
      setValidation(null);
      void queryClient.invalidateQueries({ queryKey: ["library-credential-status"] });
    },
    onError: (err) => setError(errorMessage(err)),
  });
  const deleteCredentialMutation = useMutation({
    mutationFn: (kind: CredentialKind) => deleteMetadataCredential(kind),
    onSuccess: () => {
      setValidation(null);
      void queryClient.invalidateQueries({ queryKey: ["library-credential-status"] });
    },
    onError: (err) => setError(errorMessage(err)),
  });
  const validateCredentialsMutation = useMutation({
    mutationFn: async () => {
      await persistPendingCredentials();
      return validateMetadataCredentials({
        provider: config.provider,
        tmdb: config.tmdb,
      });
    },
    onSuccess: (result) => setValidation(result),
    onError: (err) => setError(errorMessage(err)),
  });
  const validateTmdbMutation = useMutation({
    mutationFn: async () => {
      await persistPendingCredentials();
      return validateTmdbCredentials(config.tmdb);
    },
    onSuccess: setTmdbValidation,
    onError: (err) => setError(errorMessage(err)),
  });
  const discoverModelsMutation = useMutation({
    mutationFn: async () => {
      if (modelApiKey.trim()) {
        await saveMetadataCredentials({ modelApiKey: modelApiKey.trim() });
        setModelApiKey("");
        await queryClient.invalidateQueries({ queryKey: ["library-credential-status"] });
      }
      return discoverLibraryModels({
        baseUrl: modelBaseUrl,
        apiKeyEnv: "DAWNSIGHT_METADATA_MODEL_API_KEY",
      });
    },
    onSuccess: setModelConnection,
    onError: (err) => setError(errorMessage(err)),
  });
  const discoverAgentModelsMutation = useMutation({
    mutationFn: () => discoverLibraryAgentModels({
      profileId: selectedAgentProfileId,
      profiles: profilesHintFromStore(activeAcpProfileId, acpProfiles),
    }),
    onSuccess: (result) => {
      setAgentConnection(result);
      if (!result.connected) return;
      const saved = useLibrarySettingsStore.getState();
      // 媒体库 store 用 agentModelId 前缀命名（与直连 modelId 同 store 防撞），
      // 统一模块只认 modelId/reasoningEffort，进出各转一次键。
      const patch = mergeModelDefaults(
        {
          modelId: saved.agentModelId,
          reasoningEffort: saved.agentReasoningEffort,
        },
        result.options,
      );
      if (Object.keys(patch).length > 0) {
        patchSettings({
          ...(patch.modelId !== undefined
            ? { agentModelId: patch.modelId }
            : {}),
          ...(patch.reasoningEffort !== undefined
            ? { agentReasoningEffort: patch.reasoningEffort }
            : {}),
        });
      }
    },
    onError: (err) => setError(errorMessage(err)),
  });
  const directModelReady = isDirectResolverReady({
    modelId,
    modelBaseUrl,
    modelApiKeySaved: Boolean(credentialStatusQuery.data?.modelApiKeySaved),
    pendingApiKey: modelApiKey,
  });
  const agentModelReady = isAgentResolverReady(agentModelId);
  const resolverReady = resolverProvider === "directApi" ? directModelReady : agentModelReady;
  const selectedModelOption = modelConnection?.models.includes(modelId) ? modelId : "__manual__";
  const agentModelOptions = buildModelOptions(
    agentConnection?.options ?? null,
    agentModelId,
  );
  const agentReasoningOptions = buildReasoningOptions(
    agentConnection?.options ?? null,
    agentReasoningEffort,
  );
  const showAgentModelPicker = Boolean(
    agentConnection?.connected || agentModelId.trim(),
  );
  const showDirectModelPicker = Boolean(
    modelConnection?.connected ||
      (modelId.trim() &&
        modelBaseUrl.trim() &&
        credentialStatusQuery.data?.modelApiKeySaved),
  );
  const tmdbTokenSaved = Boolean(credentialStatusQuery.data?.tmdbAccessTokenSaved);
  const playbackRoot = libraryRootFromPlaybackPath(currentFile);

  return (
    <div className="flex min-w-0 flex-col gap-4 text-xs">
      <section className="space-y-2">
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-medium">目录扫描</h2>
          <span className="flex items-center gap-1.5 text-muted-foreground">
            {statusQuery.data?.running && <span className="size-1.5 rounded-full bg-success" aria-hidden />}
            {statusQuery.data
              ? statusQuery.data.running ? "运行中" : "未启动"
              : statusQuery.isError ? "状态未知" : "正在读取状态…"}
          </span>
        </div>
        {statusQuery.isError && !statusQuery.data ? (
          <p role="alert" className="break-words text-destructive">
            {errorMessage(statusQuery.error)}
          </p>
        ) : null}
        <div className="space-y-1 text-muted-foreground">
          {roots.length ? (
            roots.map((root) => <p key={root} className="wrap-anywhere text-sm text-foreground">{root}</p>)
          ) : rootsFollowPlayback && !playbackRoot ? (
            <p>打开视频后将自动使用其所在目录</p>
          ) : (
            <p>尚未选择媒体目录</p>
          )}
          <p>
            {roots.length > 0 && (rootsFollowPlayback ? "跟随当前播放目录，选择目录后固定。" : "目录已固定，切换视频时保持不变。")}
            扫描和索引仅在本机进行。
          </p>
          {statusQuery.data?.lastScanAtMs ? (
            <p className="tabular-nums">上次成功扫描 {formatScanTime(statusQuery.data.lastScanAtMs)} · 已索引 {statusQuery.data.indexedFiles} 个文件</p>
          ) : null}
        </div>
        <Collapsible>
          <div className="flex flex-wrap items-center gap-2">
            <Button size="sm" variant="outline" onClick={async () => {
              try {
                const selected = await open({ directory: true, multiple: true });
                if (!selected) return;
                setError(null);
                patchSettings({
                  roots: Array.isArray(selected) ? selected : [selected],
                  rootsFollowPlayback: false,
                });
              } catch (err) {
                setError(errorMessage(err));
              }
            }}>选择目录</Button>
            {!rootsFollowPlayback ? (
              <Button
                size="sm"
                variant="outline"
                disabled={!playbackRoot}
                onClick={() => {
                  if (!playbackRoot) return;
                  patchSettings({ roots: [playbackRoot], rootsFollowPlayback: true });
                }}
              >
                跟随播放目录
              </Button>
            ) : null}
            <Button
              size="sm"
              disabled={!roots.length || startMutation.isPending}
              onClick={() => {
                setError(null);
                setScanProgress({ type: "Started", payload: { rootCount: roots.length } });
                startMutation.mutate();
              }}
            >
              {startMutation.isPending ? "正在扫描" : "启动扫描"}
            </Button>
            <Button size="sm" variant="outline" disabled={!statusQuery.data?.running || stopMutation.isPending} onClick={() => stopMutation.mutate()}>
              停止
            </Button>
            <CollapsibleTrigger
              render={<Button type="button" size="sm" variant="ghost" />}
              className="gap-1 px-2 text-xs text-muted-foreground aria-expanded:[&>svg]:rotate-180"
            >
              扫描周期
              <ChevronDown aria-hidden />
            </CollapsibleTrigger>
          </div>
          <CollapsibleContent className="pt-2">
            <SharedField orientation="horizontal" className="w-fit flex-wrap items-center gap-2 text-muted-foreground">
              <FieldLabel htmlFor="library-scan-poll-interval" className="text-xs">
                扫描周期（秒）
              </FieldLabel>
              <Input
                id="library-scan-poll-interval"
                className="h-8 w-20"
                type="number"
                min={5}
                value={pollIntervalSecs}
                onChange={(event) =>
                  patchSettings({
                    pollIntervalSecs: Math.max(5, Number(event.target.value) || 5),
                  })
                }
              />
              <span>最短 5 秒，下次启动扫描时生效。</span>
            </SharedField>
          </CollapsibleContent>
        </Collapsible>
        {scanProgress ? <ScanProgressCard event={scanProgress} busy={startMutation.isPending} /> : null}
        {statusQuery.data?.lastScanError ? (
          <Alert
            variant="destructive"
            className="space-y-2 rounded-md border-destructive/50 p-2 text-destructive"
          >
            <p className="break-words">上一次扫描失败：{errorMessage(statusQuery.data.lastScanError)}</p>
            <p className="text-muted-foreground">
              守护服务会在下个扫描周期自动重试；你也可以立即重试。
            </p>
            <Button
              size="sm"
              variant="outline"
              disabled={
                scanNowMutation.isPending || !statusQuery.data.roots.length
              }
              onClick={() => scanNowMutation.mutate()}
            >
              {scanNowMutation.isPending ? "重试中" : "立即重试"}
            </Button>
          </Alert>
        ) : null}
      </section>

      <Collapsible className="border-y border-border py-2">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <CollapsibleTrigger
            render={<Button type="button" size="sm" variant="ghost" />}
            className="-ml-2 gap-1 px-2 text-sm font-medium aria-expanded:[&>svg]:rotate-180"
          >
            智能匹配设置
            <ChevronDown aria-hidden />
          </CollapsibleTrigger>
          <span className="text-muted-foreground">
            {privacyAcknowledged ? "已允许发送文件名和相对目录名" : "未授权发送文件名和相对目录名"}
          </span>
        </div>
        {credentialStatusQuery.isError && !credentialStatusQuery.data && (
          <p role="alert" className="wrap-anywhere text-destructive">{errorMessage(credentialStatusQuery.error)}</p>
        )}
        <CollapsibleContent keepMounted className="space-y-3 py-2">
          <Field label="智能匹配来源" id="library-resolver-provider">
            <NativeSelect
              id="library-resolver-provider"
              size="sm"
              className="w-full"
              value={resolverProvider}
              onChange={(e) => {
                setValidation(null);
                setModelConnection(null);
                setAgentConnection(null);
                patchSettings({
                  resolverProvider: e.target.value as "acpAgent" | "directApi",
                });
              }}
            >
              <NativeSelectOption value="directApi">
                独立模型服务（推荐）
              </NativeSelectOption>
              <NativeSelectOption value="acpAgent">
                复用 Dawnsight Agent（高级）
              </NativeSelectOption>
            </NativeSelect>
          </Field>
          {resolverProvider === "acpAgent" ? <>
            <Field label="用于智能匹配的 Agent" id="library-agent-profile">
              <NativeSelect
                id="library-agent-profile"
                size="sm"
                className="w-full"
                value={selectedAgentProfileId}
                onChange={(e) => {
                  setValidation(null);
                  setAgentConnection(null);
                  patchSettings({
                    agentProfileId: e.target.value,
                    agentModelId: "",
                    agentReasoningEffort: "",
                  });
                }}
              >
                {acpProfiles.map((profile) => (
                  <NativeSelectOption key={profile.id} value={profile.id}>
                    {profile.name}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>
            <div className="space-y-1"><Button size="sm" variant="outline" disabled={!selectedAgentProfileId || discoverAgentModelsMutation.isPending} onClick={() => discoverAgentModelsMutation.mutate()}>{discoverAgentModelsMutation.isPending ? "连接中" : agentModelId ? "刷新 Agent 模型列表" : "连接 Agent 并获取模型"}</Button>{agentConnection ? (agentConnection.connected ? (<p className="flex min-w-0 items-start gap-1.5 text-foreground"><span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-success" /><span className="min-w-0 break-words">{agentConnection.message}</span></p>) : (<p className="break-words text-destructive">{agentConnection.message}</p>)) : agentModelId ? <p className="break-words text-muted-foreground">已保存媒体匹配模型：{agentModelId}{agentReasoningEffort ? ` · ${agentReasoningEffort}` : ""}。重启后可直接智能匹配；仅在更换模型时需要刷新列表。</p> : <p className="text-muted-foreground">先连接 Agent，再选择本次媒体匹配使用的模型；不会复用或改写聊天会话。</p>}</div>
            {showAgentModelPicker && agentModelOptions.length ? <>
              <Field label="用于媒体匹配的模型" id="library-agent-model">
                <NativeSelect
                  id="library-agent-model"
                  size="sm"
                  className="w-full"
                  value={agentModelId}
                  onChange={(e) => {
                    setValidation(null);
                    patchSettings({ agentModelId: e.target.value });
                  }}
                >
                  <NativeSelectOption value="">请选择模型</NativeSelectOption>
                  {agentModelOptions.map((option) => (
                    <NativeSelectOption key={option.value} value={option.value}>
                      {option.name}
                    </NativeSelectOption>
                  ))}
                </NativeSelect>
              </Field>
              <p className="text-muted-foreground">文件名解析是轻量任务：优先选择账户可用的低成本/mini 模型，而非最长任务或旗舰模型。</p>
              {agentReasoningOptions.length ? (
                <Field label="推理强度" id="library-agent-reasoning">
                  <NativeSelect
                    id="library-agent-reasoning"
                    size="sm"
                    className="w-full"
                    value={agentReasoningEffort}
                    onChange={(e) => {
                      setValidation(null);
                      patchSettings({ agentReasoningEffort: e.target.value });
                    }}
                  >
                    <NativeSelectOption value="">
                      使用模型默认值
                    </NativeSelectOption>
                    {agentReasoningOptions.map((option) => (
                      <NativeSelectOption key={option.value} value={option.value}>
                        {option.name}
                      </NativeSelectOption>
                    ))}
                  </NativeSelect>
                </Field>
              ) : null}
              <p className="text-muted-foreground">建议设为 low 或 minimal（若该模型提供），以降低文件名匹配的延迟与成本。</p>
            </> : null}
            <p className="text-muted-foreground">每次识别创建独立短会话，发出请求前会应用这里选定的模型与推理强度；不读取或写入 AI 对话历史，也不允许工具、文件系统或终端访问。</p>
          </> : <>
            <Field label="模型服务地址" id="library-model-base-url">
              <Input
                id="library-model-base-url"
                className="h-7 w-full rounded border border-border bg-background px-2 text-sm"
                value={modelBaseUrl}
                onChange={(e) => {
                  setValidation(null);
                  setModelConnection(null);
                  patchSettings({ modelBaseUrl: e.target.value });
                }}
                placeholder="https://…/v1"
              />
            </Field>
            <Field label="模型 API Key（留空则沿用已保存密钥）" id="library-model-api-key">
              <Input
                id="library-model-api-key"
                className="h-7 w-full rounded border border-border bg-background px-2 text-sm"
                type="password"
                autoComplete="off"
                value={modelApiKey}
                onChange={(e) => {
                  setValidation(null);
                  setModelConnection(null);
                  setModelApiKey(e.target.value);
                }}
                placeholder={credentialStatusQuery.data?.modelApiKeySaved ? "已保存到此设备" : "输入后保存到此设备"}
              />
            </Field>
            <div className="space-y-1"><Button size="sm" variant="outline" disabled={!modelBaseUrl.trim() || (!modelApiKey.trim() && !credentialStatusQuery.data?.modelApiKeySaved) || discoverModelsMutation.isPending} onClick={() => discoverModelsMutation.mutate()}>{modelApiKey.trim() ? "保存并连接" : "连接并获取模型"}</Button>{modelConnection ? (modelConnection.connected ? (<p className="flex min-w-0 items-start gap-1.5 text-foreground"><span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-success" /><span className="min-w-0 break-words">{modelConnection.message}</span></p>) : (<p className="break-words text-destructive">{modelConnection.message}</p>)) : <p className="text-muted-foreground">连接成功后再选择模型；模型服务和聊天 Agent 的配置彼此独立。</p>}</div>
            {showDirectModelPicker ? (
              <Field
                label="用于媒体匹配的模型"
                id={
                  !modelConnection?.connected ||
                  !modelConnection.models.length ||
                  selectedModelOption === "__manual__"
                    ? "library-model-id"
                    : "library-model-choice"
                }
              >
                {modelConnection?.connected && modelConnection.models.length ? (
                  <NativeSelect
                    id="library-model-choice"
                    size="sm"
                    className="w-full"
                    value={selectedModelOption}
                    onChange={(e) => {
                      setValidation(null);
                      patchSettings({
                        modelId: e.target.value === "__manual__" ? "" : e.target.value,
                      });
                    }}
                  >
                    <NativeSelectOption value="">请选择模型</NativeSelectOption>
                    {modelConnection.models.map((model) => (
                      <NativeSelectOption key={model} value={model}>
                        {model}
                      </NativeSelectOption>
                    ))}
                    <NativeSelectOption value="__manual__">
                      手动输入模型 ID
                    </NativeSelectOption>
                  </NativeSelect>
                ) : null}
                {(!modelConnection?.connected ||
                  !modelConnection.models.length ||
                  selectedModelOption === "__manual__") ? (
                  <Input
                    id="library-model-id"
                    className="h-7 w-full rounded border border-border bg-background px-2 text-sm"
                    value={modelId}
                    onChange={(e) => {
                      setValidation(null);
                      patchSettings({ modelId: e.target.value });
                    }}
                    placeholder="输入兼容服务的模型 ID"
                  />
                ) : null}
              </Field>
            ) : null}
          </>}
          <Field
            label={tmdbTokenSaved && !tmdbAccessToken.trim() ? "TMDb Read Access Token（已保存到此设备）" : "TMDb Read Access Token（留空则不更新）"}
            id="library-tmdb-token"
          >
            <Input
              id="library-tmdb-token"
              className="h-7 w-full rounded border border-border bg-background px-2 text-sm"
              type="password"
              autoComplete="off"
              value={tmdbAccessToken}
              onChange={(e) => {
                setValidation(null);
                setTmdbValidation(null);
                setTmdbAccessToken(e.target.value);
              }}
              placeholder={tmdbTokenSaved ? "已保存，无需重新输入；仅在更换 Token 时填写" : "输入后保存到此设备"}
            />
          </Field>
          <div className="space-y-1 text-muted-foreground">
            <p>密钥保存在当前 Windows 用户的系统安全凭据中，不会写入 `.dawnsight`、项目文件或浏览器设置。</p>
            <p>{tmdbAccessToken.trim() ? "已输入新 TMDb Token，点击“保存到此设备”后才会长期保存。" : tmdbTokenSaved ? "TMDb Token 已安全保存到此设备，可直接用于 TMDb 匹配与维基补充，无需重新输入。" : "尚未保存 TMDb Token。"}</p>
            <div className="flex flex-wrap gap-1">
              <Button size="sm" disabled={(!modelApiKey && !tmdbAccessToken) || saveCredentialsMutation.isPending} onClick={() => saveCredentialsMutation.mutate()}>保存到此设备</Button>
              <Button size="sm" variant="outline" disabled={validateCredentialsMutation.isPending} onClick={() => validateCredentialsMutation.mutate()}>{modelApiKey.trim() || tmdbAccessToken.trim() ? "保存并验证全部配置" : "验证全部配置"}</Button>
              <Button size="sm" variant="outline" disabled={(!tmdbAccessToken.trim() && !credentialStatusQuery.data?.tmdbAccessTokenSaved) || validateTmdbMutation.isPending} onClick={() => validateTmdbMutation.mutate()}>{tmdbAccessToken.trim() ? "保存并验证 TMDb" : "验证 TMDb Token"}</Button>
              {resolverProvider === "directApi" ? <Button size="sm" variant="outline" disabled={!credentialStatusQuery.data?.modelApiKeySaved || deleteCredentialMutation.isPending} onClick={() => deleteCredentialMutation.mutate("modelApiKey")}>删除模型密钥</Button> : null}
              <Button size="sm" variant="outline" disabled={!credentialStatusQuery.data?.tmdbAccessTokenSaved || deleteCredentialMutation.isPending} onClick={() => deleteCredentialMutation.mutate("tmdbAccessToken")}>删除 TMDb Token</Button>
            </div>
            {validation ? <div className="space-y-1 rounded bg-muted/40 p-2"><ValidationItem label={resolverProvider === "acpAgent" ? "Agent" : "模型服务"} item={validation.model} /><ValidationItem label="TMDb" item={validation.tmdb} /></div> : null}
            {tmdbValidation ? <div className="rounded bg-muted/40 p-2"><ValidationItem label="TMDb" item={tmdbValidation} /></div> : null}
            <p>验证不会发送视频、字幕、笔记、文件名或绝对路径；“验证全部配置”会产生一次极小的模型或 Agent 调用，TMDb 单独验证不会。</p>
          </div>
          <SharedField orientation="horizontal" className="items-start gap-2 text-muted-foreground">
            <Checkbox
              id="library-privacy-acknowledgement"
              checked={privacyAcknowledged}
              onCheckedChange={(checked) =>
                patchSettings({ privacyAcknowledged: checked === true })
              }
            />
            <FieldLabel
              htmlFor="library-privacy-acknowledgement"
              className="text-xs leading-relaxed text-muted-foreground"
            >
              允许将文件名和相对目录名发送到所选解析器；不会发送视频、字幕、笔记或绝对路径。
            </FieldLabel>
          </SharedField>
        </CollapsibleContent>
      </Collapsible>

      {error ? <p className="break-words text-destructive" role="alert">{error}{" "}<Button type="button" size="sm" variant="ghost" className="h-7 rounded-none px-2 py-0 text-xs text-destructive underline" aria-label="关闭错误提示" onClick={() => setError(null)}>关闭</Button></p> : null}
      <section className="min-h-0 space-y-2">
        <h2 className="text-sm font-medium tabular-nums">待匹配分组{pendingQuery.data ? `（${pendingQuery.data.length}）` : ""}</h2>
        {!statusQuery.data?.running ? (
          <p className="text-muted-foreground">启动媒体库扫描后，这里会列出待匹配分组。</p>
        ) : pendingQuery.isLoading && !pendingQuery.data ? (
          <p className="text-muted-foreground">正在读取待匹配分组…</p>
        ) : pendingQuery.isError && !pendingQuery.data ? (
          <p role="alert" className="wrap-anywhere text-destructive">{errorMessage(pendingQuery.error)}</p>
        ) : (pendingQuery.data ?? []).length === 0 ? (
          <p className="text-muted-foreground">暂无待匹配分组。</p>
        ) : null}
        {(pendingQuery.data ?? []).map((pending) => (
          <PendingGroupCard
            key={`${pending.root}:${pending.group.key}`}
            pending={pending}
            title={titles[pending.group.key] ?? pending.group.manualTitle ?? pending.group.displayName}
            preview={previews[pending.group.key]}
            disabled={!statusQuery.data?.running || !resolverReady}
            directDisabled={!statusQuery.data?.running || !privacyAcknowledged || !tmdbTokenSaved}
            onTitle={(title) => setTitles((state) => ({ ...state, [pending.group.key]: title }))}
            onSaveTitle={async (title) => {
              setError(null);
              await setManualMediaTitle({ root: pending.root, groupKey: pending.group.key, title });
              await refresh();
            }}
            onSearchTitle={async (title) => {
              setError(null);
              return searchTmdbDirect({ root: pending.root, groupKey: pending.group.key, title, privacyAcknowledged, tmdb: config.tmdb });
            }}
            onOneClickMatch={async (title) => {
              setError(null);
              const found = await searchTmdbDirect({ root: pending.root, groupKey: pending.group.key, title, privacyAcknowledged, tmdb: config.tmdb });
              const pick = pickSingleCandidate(found, title);
              if (!pick) return { kind: "needPick", candidates: found } as OneClickOutcome;
              return { kind: "picked", candidate: pick } as OneClickOutcome;
            }}
            onAttachWiki={async () => {
              try {
                const wikiPreview = await previewWikipediaEnrichment({ root: pending.root, groupKey: pending.group.key, tmdb: config.tmdb });
                if (!wikiPreview.needsUserPick && wikiPreview.recommended && !wikiPreview.conflict) {
                  await applyWikipediaPage({
                    root: pending.root,
                    groupKey: pending.group.key,
                    candidate: wikiPreview.recommended,
                    matchMethod: matchMethodForCandidate(wikiPreview.recommended, false),
                    candidatesConsidered: wikiCandidatesConsidered(wikiPreview),
                  });
                  await queryClient.refetchQueries({ queryKey: ["library-wiki-status", primaryRoot] });
                  return { attached: true, footnote: null } as WikiAttachOutcome;
                }
                return { attached: false, footnote: "维基需手动选（去已匹配分组继续）" } as WikiAttachOutcome;
              } catch (err) {
                return { attached: false, footnote: `维基附带失败：${errorMessage(err)}` } as WikiAttachOutcome;
              }
            }}
            onPreview={async () => {
              setError(null);
              const preview = await previewMediaMatch({ root: pending.root, groupKey: pending.group.key, config });
              setPreviews((state) => ({ ...state, [pending.group.key]: preview }));
            }}
            onApply={async (tmdbId, mediaType, fields) => {
              setError(null);
              const result = await applyTmdbMediaMatch({ root: pending.root, groupKey: pending.group.key, tmdbId, mediaType, tmdb: config.tmdb, fields });
              await refresh();
              return result;
            }}
            onError={(err) => setError(errorMessage(err))}
          />
        ))}
      </section>

      {matchedQuery.isLoading && !matchedQuery.data ? (
        <section className="min-h-0 space-y-2">
          <h2 className="text-sm font-medium">已匹配分组</h2>
          <p className="text-muted-foreground">正在读取已匹配分组…</p>
        </section>
      ) : matchedQuery.isError && !matchedQuery.data ? (
        <section className="min-h-0 space-y-2">
          <h2 className="text-sm font-medium">已匹配分组</h2>
          <p role="alert" className="wrap-anywhere text-destructive">{errorMessage(matchedQuery.error)}</p>
        </section>
      ) : matchedGroups.length > 0 ? (
        <Collapsible
          key={primaryRoot}
          className="border-t border-border pt-2"
          onOpenChange={(expanded) => {
            if (expanded) setOpenedMatchesRoot(primaryRoot);
          }}
        >
          <CollapsibleTrigger
            render={<Button type="button" size="sm" variant="ghost" />}
            className="-ml-2 gap-1 px-2 text-sm font-medium tabular-nums aria-expanded:[&>svg]:rotate-180"
          >
            已匹配分组（{matchedGroups.length}）
            <ChevronDown aria-hidden />
          </CollapsibleTrigger>
          <CollapsibleContent keepMounted={loadMatchedDetails} className="space-y-2 pt-1">
            <p className="text-muted-foreground">
              联网并保存 TMDb Token 后，可刷新演员、分集等信息，或从维基补充英文摘要和角色小传。
            </p>
            {loadMatchedDetails && matchedGroups.map((group) => (
              <MatchedGroupCard
                key={`${primaryRoot}:${group.key}`}
                group={group}
                preview={wikiPreviews[group.key]}
                wikiStatus={wikiStatusByKey[group.key]}
                tmdbStatus={tmdbStatusByKey[group.key]}
                disabled={!credentialStatusQuery.data?.tmdbAccessTokenSaved}
                onPreview={async (autoApply) => {
                  const preview = await previewWikipediaEnrichment({
                    root: primaryRoot,
                    groupKey: group.key,
                    tmdb: config.tmdb,
                  });
                  setWikiPreviews((state) => ({ ...state, [group.key]: preview }));
                  if (
                    autoApply &&
                    !preview.needsUserPick &&
                    preview.recommended &&
                    !preview.conflict
                  ) {
                    await applyWikipediaPage({
                      root: primaryRoot,
                      groupKey: group.key,
                      candidate: preview.recommended,
                      matchMethod: matchMethodForCandidate(preview.recommended, false),
                      candidatesConsidered: wikiCandidatesConsidered(preview),
                    });
                    await queryClient.refetchQueries({
                      queryKey: ["library-wiki-status", primaryRoot],
                    });
                    setWikiPreviews((state) => {
                      const next = { ...state };
                      delete next[group.key];
                      return next;
                    });
                    return preview;
                  }
                  return preview;
                }}
                onApply={async (candidate, matchMethod, candidatesConsidered) => {
                  await applyWikipediaPage({
                    root: primaryRoot,
                    groupKey: group.key,
                    candidate,
                    matchMethod,
                    candidatesConsidered,
                  });
                  await queryClient.refetchQueries({
                    queryKey: ["library-wiki-status", primaryRoot],
                  });
                  setWikiPreviews((state) => {
                    const next = { ...state };
                    delete next[group.key];
                    return next;
                  });
                }}
                onRefreshTmdb={async () => {
                  await refreshTmdbMetadata({
                    root: primaryRoot,
                    groupKey: group.key,
                    tmdb: config.tmdb,
                  });
                  await queryClient.refetchQueries({
                    queryKey: ["library-tmdb-status", primaryRoot],
                  });
                }}
                onRefresh={async () => {
                  await refreshWikipediaPage({
                    root: primaryRoot,
                    groupKey: group.key,
                  });
                  await queryClient.refetchQueries({
                    queryKey: ["library-wiki-status", primaryRoot],
                  });
                  setWikiPreviews((state) => {
                    const next = { ...state };
                    delete next[group.key];
                    return next;
                  });
                }}
                onError={(err) => setError(errorMessage(err))}
              />
            ))}
          </CollapsibleContent>
        </Collapsible>
      ) : null}
    </div>
  );
}

function formatScanTime(timestamp: number): string {
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return "时间未知";
  return date.toLocaleString("zh-CN", { hour12: false });
}

function ScanProgressCard({ event, busy }: { event: LibraryScanEvent; busy: boolean }) {
  if (event.type === "Failed") {
    return (
      <Alert
        variant="destructive"
        className="rounded-md border-destructive/50 p-2 text-destructive"
      >
        <p className="break-words">首次扫描失败：{errorMessage(event.payload)}</p>
      </Alert>
    );
  }
  if (event.type === "Finished") return <div className="flex items-start gap-2 rounded-md border border-success/40 p-2 text-foreground"><span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-success" />首次扫描完成：已索引 {event.payload.indexedFiles} 个文件，发现 {event.payload.pendingGroups} 个待匹配分组。</div>;
  const rootCount = event.payload.rootCount;
  const rootsCompleted = event.type === "Progress" ? event.payload.rootsCompleted : 0;
  const indexedFiles = event.type === "Progress" ? event.payload.indexedFiles : 0;
  const progressValue = rootCount
    ? Math.min(100, Math.max(8, (rootsCompleted / rootCount) * 100))
    : 8;
  return (
    <div
      className="rounded-md border border-border bg-muted/40 p-2 text-muted-foreground"
      role="status"
    >
      <p>{busy ? "正在首次扫描媒体目录…" : "正在准备扫描…"}</p>
      <p className="tabular-nums">
        目录进度：{rootsCompleted} / {rootCount} · 已发现 {indexedFiles} 个视频文件
      </p>
      <Progress
        value={progressValue}
        aria-label="目录扫描进度"
        className="mt-1 w-full [&_[data-slot=progress-track]]:h-1 [&_[data-slot=progress-track]]:bg-border"
      />
    </div>
  );
}

function ValidationItem({ label, item }: { label: string; item: CredentialValidationResult["model"] }) {
  return item.verified ? (
    <p className="flex min-w-0 items-start gap-1.5 text-foreground"><span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-success" /><span className="min-w-0 break-words">{label}：{item.message}</span></p>
  ) : (
    <p className="break-words text-destructive">{label}：{item.message}</p>
  );
}

function wikiCandidatesConsidered(preview: WikiEnrichmentPreview): number {
  return preview.searchCandidates.length + (preview.wikidataCandidate ? 1 : 0);
}

function matchMethodForCandidate(
  candidate: WikiEnrichmentCandidate,
  userSelected: boolean,
): WikiMatchMethod {
  if (userSelected) return "userSelected";
  return candidate.source === "wikidata" ? "wikidata" : "search";
}

function formatWikiUpdatedAt(updatedAtMs: number): string {
  if (!updatedAtMs) return "未知";
  return new Date(updatedAtMs).toLocaleDateString("zh-CN", {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}

function staleDaysLabel(staleAfterMs: number): number {
  return Math.round(staleAfterMs / (24 * 60 * 60 * 1000));
}

function MatchedGroupCard({
  group,
  preview,
  wikiStatus,
  tmdbStatus,
  disabled,
  onPreview,
  onApply,
  onRefreshTmdb,
  onRefresh,
  onError,
}: {
  group: MediaGroup;
  preview?: WikiEnrichmentPreview;
  wikiStatus?: WikiGroupStatus;
  tmdbStatus?: TmdbGroupStatus;
  disabled: boolean;
  onPreview: (autoApply: boolean) => Promise<WikiEnrichmentPreview>;
  onApply: (
    candidate: WikiEnrichmentCandidate,
    matchMethod: WikiMatchMethod,
    candidatesConsidered: number,
  ) => Promise<void>;
  onRefreshTmdb: () => Promise<void>;
  onRefresh: () => Promise<void>;
  onError: (error: unknown) => void;
}) {
  const [busy, setBusy] = useState<"preview" | "refresh" | "tmdb" | "apply" | null>(null);
  const [applyingKey, setApplyingKey] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const existing = wikiStatus?.existing ?? preview?.existing ?? null;
  const isStale = wikiStatus?.isStale ?? preview?.isStale ?? false;
  const staleAfterMs = wikiStatus?.staleAfterMs ?? preview?.staleAfterMs ?? 0;
  const showPreviewPanel = Boolean(preview);
  const isBusy = busy !== null;

  const candidates = [
    ...(preview?.wikidataCandidate ? [preview.wikidataCandidate] : []),
    ...(preview?.searchCandidates ?? []),
  ].filter(
    (candidate, index, list) =>
      list.findIndex(
        (item) =>
          item.pageTitle === candidate.pageTitle &&
          item.pageLang === candidate.pageLang,
      ) === index,
  );

  const run = async (
    action: "preview" | "refresh" | "tmdb" | "apply",
    fn: () => Promise<void>,
    applyingCandidateKey?: string,
  ) => {
    setBusy(action);
    setApplyingKey(applyingCandidateKey ?? null);
    setNotice(null);
    try {
      await fn();
    } catch (error) {
      onError(error);
    } finally {
      setBusy(null);
      setApplyingKey(null);
    }
  };

  const candidateKey = (candidate: WikiEnrichmentCandidate) =>
    `${candidate.pageLang}:${candidate.pageTitle}`;

  return (
    <div className="space-y-2 rounded-md border border-border p-2">
      <p className="break-words text-[length:var(--text-ui-body)] font-medium text-foreground">{group.displayName}</p>
      <p className="text-muted-foreground">
        {group.files.length} 个文件 · TMDb 已匹配
      </p>
      <div className="space-y-1 text-xs">
        {tmdbStatus && tmdbStatus.updatedAtMs > 0 ? (
          <p className="break-words text-muted-foreground">
            TMDb：{tmdbStatus.title ?? group.displayName}
            {tmdbStatus.castCount > 0 ? ` · ${tmdbStatus.castCount} 位演员` : ""}
            {tmdbStatus.creatorsCount > 0 ? ` · ${tmdbStatus.creatorsCount} 位创作者` : ""}
            {tmdbStatus.episodeFileCount > 0
              ? ` · ${tmdbStatus.episodeFileCount} 集元数据`
              : ""}
            {tmdbStatus.network ? ` · ${tmdbStatus.network}` : ""}
            {tmdbStatus.status ? ` · ${tmdbStatus.status}` : ""}
            {" · 更新于 "}
            {formatWikiUpdatedAt(tmdbStatus.updatedAtMs)}
          </p>
        ) : (
          <p className="flex min-w-0 items-start gap-1.5 text-foreground">
            <span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-warning" />
            <span>TMDb 元数据较旧或缺少演员/创作者，建议刷新。</span>
          </p>
        )}
        <Button
          size="sm"
          variant="outline"
          disabled={disabled || isBusy}
          onClick={() =>
            void run("tmdb", async () => {
              await onRefreshTmdb();
              setNotice("TMDb 元数据已刷新");
            })
          }
        >
          {busy === "tmdb" ? "刷新中…" : "刷新 TMDb"}
        </Button>
      </div>
      {existing ? (
        <div className="space-y-1 text-xs">
          <p className="flex min-w-0 items-start gap-1.5 text-foreground">
            <span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-success" />
            <span className="min-w-0 break-words">已补充：{existing.pageTitle} · 更新于{" "}
            {formatWikiUpdatedAt(Number(existing.updatedAtMs))}</span>
          </p>
          {isStale ? (
            <p className="flex min-w-0 items-start gap-1.5 text-foreground">
              <span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-warning" />
              <span>已超过 {staleDaysLabel(staleAfterMs)} 天未刷新，建议更新维基内容。</span>
            </p>
          ) : null}
        </div>
      ) : null}
      {notice ? (
        <p className="flex min-w-0 items-start gap-1.5 text-xs text-foreground"><span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-success" /><span className="min-w-0 break-words">{notice}</span></p>
      ) : null}
      <div className="flex flex-wrap gap-1">
        {existing ? (
          <>
            <Button
              size="sm"
              variant="outline"
              disabled={disabled || isBusy}
              onClick={() =>
                void run("refresh", async () => {
                  await onRefresh();
                  setNotice("维基内容已刷新");
                })
              }
            >
              {busy === "refresh" ? "刷新中…" : "刷新维基"}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={disabled || isBusy}
              onClick={() => void run("preview", async () => { await onPreview(false); })}
            >
              {busy === "preview" ? "加载中…" : "重新选择…"}
            </Button>
          </>
        ) : (
          <Button
            size="sm"
            variant="outline"
            disabled={disabled || isBusy}
            onClick={() => void run("preview", async () => { await onPreview(true); })}
          >
            {busy === "preview" ? "补充中…" : "补充维基（英文）"}
          </Button>
        )}
      </div>
      {showPreviewPanel && preview ? (
        <div className="space-y-1 rounded bg-muted/40 p-2 text-xs">
          {preview.conflict ? (
            <p className="flex min-w-0 items-start gap-1.5 text-foreground">
              <span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-warning" />
              <span>Wikidata 与搜索结果不一致，请选择正确页面。</span>
            </p>
          ) : null}
          {preview.zhwikiReference ? (
            <div className="space-y-1 rounded border border-border/60 p-2">
              <p className="font-medium">
                中文维基对照（只读，不写入本地）
                {preview.zhwikiReference.alignedWithEn
                  ? " · 与英文页面对齐"
                  : " · 未与当前英文页面对齐"}
              </p>
              <p className="break-words font-medium">
                {preview.zhwikiReference.pageTitle}
              </p>
              {preview.zhwikiReference.extract ? (
                <p className="break-words text-muted-foreground">
                  {preview.zhwikiReference.extract}
                </p>
              ) : null}
            </div>
          ) : null}
          {candidates.map((candidate) => {
            const key = candidateKey(candidate);
            const isSelected =
              existing?.pageTitle === candidate.pageTitle &&
              existing.pageLang === candidate.pageLang;
            return (
              <div
                key={key}
                className="flex items-start justify-between gap-2"
              >
                <div className="min-w-0">
                  <p className="break-words font-medium">{candidate.pageTitle}</p>
                  {candidate.extract ? (
                    <p className="break-words text-muted-foreground">
                      {candidate.extract}
                    </p>
                  ) : null}
                </div>
                {preview.needsUserPick || preview.conflict || existing ? (
                  <Button
                    size="sm"
                    variant={isSelected ? "default" : "outline"}
                    disabled={disabled || isBusy}
                    onClick={() =>
                      void run(
                        "apply",
                        async () => {
                          await onApply(
                            candidate,
                            matchMethodForCandidate(candidate, true),
                            wikiCandidatesConsidered(preview),
                          );
                          setNotice(`已写入：${candidate.pageTitle}`);
                        },
                        key,
                      )
                    }
                  >
                    {busy === "apply" && applyingKey === key
                      ? "写入中…"
                      : isSelected
                        ? "当前选用"
                        : "选用"}
                  </Button>
                ) : null}
              </div>
            );
          })}
          {candidates.length === 0 ? (
            <p className="text-muted-foreground">未找到英文维基页面。</p>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

const FULL_TMDB_FIELDS: TmdbFieldSelection = { basic: true, cast: true, episodes: true };

/** One-click match orchestration result. Thrown errors (search/apply) stay
 * red panel errors; wiki outcomes always resolve (never throw) so every
 * confirm path renders one honest notice — including partial success. */
type OneClickOutcome =
  | { kind: "picked"; candidate: TmdbCandidate }
  | { kind: "needPick"; candidates: TmdbCandidate[] };

type WikiAttachOutcome = { attached: boolean; footnote: string | null };

function PendingGroupCard({ pending, title, preview, disabled, directDisabled, onTitle, onSaveTitle, onSearchTitle, onOneClickMatch, onAttachWiki, onPreview, onApply, onError }: {
  pending: PendingMediaGroup; title: string; preview?: ResolverPreview; disabled: boolean;
  directDisabled: boolean;
  onTitle: (value: string) => void; onSaveTitle: (value: string) => Promise<void>;
  onSearchTitle: (value: string) => Promise<TmdbCandidate[]>;
  onOneClickMatch: (value: string) => Promise<OneClickOutcome>;
  onAttachWiki: () => Promise<WikiAttachOutcome>;
  onPreview: () => Promise<void>; onApply: (id: number, type: "movie" | "tv", fields: TmdbFieldSelection) => Promise<MetadataWriteResult>;
  onError: (error: unknown) => void;
}) {
  const [busy, setBusy] = useState<"preview" | "apply" | "save" | "search" | "auto" | null>(null);
  const [applyingId, setApplyingId] = useState<number | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [direct, setDirect] = useState<TmdbCandidate[] | null>(null);
  const [withCast, setWithCast] = useState(true);
  const [withEpisodes, setWithEpisodes] = useState(true);
  // Checkbox ids must be unique per card: Base UI locates each control
  // label through the passed id, so static ids collide across cards.
  // Business labels stay identical.
  const fieldId = useId();
  const isBusy = busy !== null;
  const first = preview?.candidates[0] ?? null;

  const run = async (
    action: "preview" | "apply" | "save" | "search" | "auto",
    fn: () => Promise<void>,
    applyingCandidateId?: number,
  ) => {
    setBusy(action);
    setApplyingId(applyingCandidateId ?? null);
    setNotice(null);
    try {
      await fn();
    } catch (error) {
      onError(error);
    } finally {
      setBusy(null);
      setApplyingId(null);
    }
  };

  const doConfirm = async (candidate: TmdbCandidate, fields: TmdbFieldSelection, head: string) => {
    const result = await onApply(candidate.tmdbId, candidate.mediaType, fields);
    const wiki = await onAttachWiki();
    setDirect(null);
    const filesText = `写入 ${result.writtenFiles.length} 个文件`;
    setNotice(wiki.attached ? `${head}：${candidate.title}，${filesText}（含维基补充）` : `${head}：${candidate.title}，${filesText}；${wiki.footnote}`);
  };

  const confirmCandidate = (candidate: TmdbCandidate, fields: TmdbFieldSelection, head: string) =>
    run("apply", () => doConfirm(candidate, fields, head), candidate.tmdbId);

  return <div className="space-y-2 rounded-md border border-border p-2">
    <p className="break-words text-[length:var(--text-ui-body)] font-medium text-foreground">{pending.group.displayName}</p>
    <p className="text-muted-foreground">{pending.group.files.length} 个文件 · {pending.group.kind === "series" ? "剧集候选" : "电影候选"}</p>
    <div className="flex gap-1"><Input aria-label="媒体匹配标题" className="h-7 min-w-0 flex-1 rounded border border-border bg-background px-2 text-sm" value={title} placeholder="输入作品名后一键匹配" disabled={isBusy} onChange={(e) => onTitle(e.target.value)} /><Button size="sm" disabled={!title.trim() || directDisabled || isBusy} onClick={() => {
      setDirect(null);
      void run("auto", async () => {
        const outcome = await onOneClickMatch(title);
        if (outcome.kind === "needPick") {
          setDirect(outcome.candidates);
          if (outcome.candidates.length > 0) setNotice("搜到多个相似结果，请手动确认一个");
          return;
        }
        setApplyingId(outcome.candidate.tmdbId);
        await doConfirm(outcome.candidate, FULL_TMDB_FIELDS, "一键匹配成功");
      });
    }}>{busy === "auto" ? "匹配中…" : "一键匹配"}</Button></div>
    <div className="flex flex-wrap items-center gap-2"><Button size="sm" variant="outline" disabled={!title.trim() || directDisabled || isBusy} onClick={() => { setDirect(null); void run("search", async () => { setDirect(await onSearchTitle(title)); }); }}>{busy === "search" ? "查询中…" : "手动选"}</Button><Button size="sm" variant="outline" disabled={disabled || isBusy} onClick={() => void run("preview", onPreview)}>{busy === "preview" ? "识别中…" : "智能识别"}</Button><Button type="button" size="sm" variant="ghost" className="h-7 rounded-none px-2 py-0 text-xs text-muted-foreground underline" disabled={!title.trim() || isBusy} onClick={() => void run("save", async () => { await onSaveTitle(title); setNotice("标题已保存（未联网）"); })}>{busy === "save" ? "保存中…" : "仅存标题不上网"}</Button></div>
    {direct ? <div className="space-y-1 rounded bg-muted/40 p-2">
      <p className="text-muted-foreground">只把你输入的标题发给 TMDb；勾选要拉取的字段后确认。</p>
      <div className="flex flex-wrap gap-2 text-muted-foreground">
        <SharedField orientation="horizontal" className="w-fit items-center gap-1">
          <FieldLabel className="w-fit items-center gap-1 text-xs text-muted-foreground">
            <Checkbox id={`${fieldId}-basic`} checked disabled />
            基本信息（含简介，必需）
          </FieldLabel>
        </SharedField>
        <SharedField orientation="horizontal" className="w-fit items-center gap-1">
          <FieldLabel className="w-fit items-center gap-1 text-xs text-muted-foreground">
            <Checkbox id={`${fieldId}-cast`} checked={withCast} disabled={isBusy} onCheckedChange={(checked) => setWithCast(checked === true)} />
            演员阵容
          </FieldLabel>
        </SharedField>
        <SharedField orientation="horizontal" className="w-fit items-center gap-1">
          <FieldLabel className="w-fit items-center gap-1 text-xs text-muted-foreground">
            <Checkbox id={`${fieldId}-episodes`} checked={withEpisodes} disabled={isBusy} onCheckedChange={(checked) => setWithEpisodes(checked === true)} />
            分集信息
          </FieldLabel>
        </SharedField>
      </div>
      {direct.length === 0 ? <p className="text-muted-foreground">TMDb 没有返回候选，换个标题再试。</p> : null}
      {direct.map((candidate) => <div key={`${candidate.mediaType}:${candidate.tmdbId}`} className="flex items-center justify-between gap-2"><span className="min-w-0 flex-1 break-words">[{candidate.mediaType === "tv" ? "剧集" : "电影"}] {candidate.title}{candidate.year ? ` (${candidate.year})` : ""}</span><Button size="sm" variant="outline" disabled={directDisabled || isBusy} onClick={() => void confirmCandidate(candidate, { basic: true, cast: withCast, episodes: withEpisodes }, "已确认")}>{busy === "apply" && applyingId === candidate.tmdbId ? "写入中…" : "确认拉取"}</Button></div>)}
    </div> : null}
    {preview ? <div className="space-y-1 rounded bg-muted/40 p-2"><p>识别：{preview.intent.title} · {preview.intent.mediaType}</p>
      {first ? <Button size="sm" className="h-auto min-h-7 max-w-full whitespace-normal break-words text-left" disabled={disabled || isBusy} onClick={() => void confirmCandidate(first, FULL_TMDB_FIELDS, "已确认")}>{busy === "apply" && applyingId === first.tmdbId ? "确认中…" : `确认首选：${first.title}${first.year ? ` (${first.year})` : ""}`}</Button> : null}
      {preview.candidates.map((candidate) => <div key={candidate.tmdbId} className="flex items-center justify-between gap-2"><span className="min-w-0 flex-1 break-words">{candidate.title}{candidate.year ? ` (${candidate.year})` : ""}</span><Button size="sm" variant="outline" disabled={disabled || isBusy} onClick={() => void confirmCandidate(candidate, FULL_TMDB_FIELDS, "已确认")}>{busy === "apply" && applyingId === candidate.tmdbId ? "确认中…" : "确认"}</Button></div>)}
    </div> : null}
    {notice ? <p className="flex min-w-0 items-start gap-1.5 text-xs text-foreground"><span aria-hidden="true" className="mt-1.5 size-1.5 shrink-0 rounded-full bg-success" /><span className="min-w-0 break-words">{notice}</span></p> : null}
  </div>;
}

function Field({
  label,
  id,
  children,
}: {
  label: string;
  id: string;
  children: React.ReactNode;
}) {
  return (
    <SharedField className="gap-1">
      <FieldLabel htmlFor={id} className="text-xs text-muted-foreground">
        {label}
      </FieldLabel>
      {children}
    </SharedField>
  );
}
