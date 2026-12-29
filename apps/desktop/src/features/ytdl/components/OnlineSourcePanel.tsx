/** Online playback details live in the reader. URL entry and login stay in settings. */

import { useId, useState } from "react";
import { useQuery } from "@tanstack/react-query";

import { Alert } from "@dawnsight/ui/alert";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { ytdlResolveKey } from "@dawnsight/query-keys";
import { OnlineSourceSettings } from "@/features/ytdl/components/OnlineSourceSettings";
import { playerStatusText, usePlayerStore } from "@/features/player";
import { errorMessage, formatPlayerError } from "@/lib/format";
import { getCachedYtdlResolve } from "../api";

export type OnlineSourcePanelView = "workspace" | "settings";

export type OnlineSourcePanelProps = {
  view?: OnlineSourcePanelView;
  /**
   * Composition-layer callback to the existing online settings category.
   * Only the app shell knows the settings navigation; the feature never
   * imports settings or owns cross-domain navigation state.
   */
  onOpenSettings?: () => void;
};

export function OnlineSourcePanel({
  view = "workspace",
  onOpenSettings,
}: OnlineSourcePanelProps) {
  return view === "settings" ? (
    <OnlineSettingsContent />
  ) : (
    <OnlineWorkspaceContent onOpenSettings={onOpenSettings} />
  );
}

/** Host part of a trusted webpage URL; signed stream params never surface. */
function sourceHost(webpageUrl?: string | null): string | null {
  if (!webpageUrl) return null;
  try {
    const host = new URL(webpageUrl).hostname.replace(/^www\./, "");
    return host || null;
  } catch {
    return null;
  }
}

function OnlineWorkspaceContent({
  onOpenSettings,
}: {
  onOpenSettings?: () => void;
}) {
  const busy = usePlayerStore((s) => s.busy);
  const status = usePlayerStore((s) => s.status);
  const currentFile = usePlayerStore((s) => s.currentFile);
  const sourceKind = usePlayerStore((s) => s.sourceKind);
  const error = usePlayerStore((s) => s.error);

  const playingRemote =
    sourceKind === "remote" && Boolean(currentFile) && status !== "Error";
  const mediaQuery = useQuery({
    queryKey: ytdlResolveKey(currentFile),
    queryFn: () => getCachedYtdlResolve(currentFile as string),
    enabled: playingRemote,
    staleTime: Infinity,
  });

  const isRemote = sourceKind === "remote" && currentFile != null;
  const failed = status === "Error";
  const cached = mediaQuery.data ?? null;
  const statusText = playerStatusText(status, { hasMedia: currentFile != null });

  // Title prefers the cached trusted title; never fabricate one and never
  // pour the raw input URL (with its signed params) into the heading.
  const title =
    cached?.title?.trim() && cached.title.trim().length > 0
      ? cached.title.trim()
      : "在线视频";
  const extractor = cached?.extractor?.trim() || null;
  const host = sourceHost(cached?.webpageUrl ?? (isRemote ? currentFile : null));
  const sourceText =
    extractor && host && extractor !== host
      ? `${extractor} · ${host}`
      : (extractor ?? host ?? "在线");
  const countsText = cached
    ? ` · ${cached.chapters.length} 个章节 · ${cached.subtitles.length} 条字幕`
    : null;
  const pendingText =
    !cached && !failed
      ? busy || mediaQuery.isPending
        ? "正在读取在线媒体信息…"
        : "暂无缓存信息"
      : null;

  return (
    <section className="flex min-h-0 flex-1 flex-col overflow-y-auto px-3 py-3 text-xs">
      {isRemote ? (
        <div className="space-y-1.5">
          <p
            className="truncate text-[length:var(--text-ui-body)] leading-[var(--text-ui-body--line-height)] font-medium text-foreground"
            title={title}
          >
            {title}
          </p>
          <p
            className="truncate text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground"
            title={sourceText}
          >
            来源：{sourceText}
          </p>
          <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground">
            {statusText}
            {countsText}
          </p>
          {failed && error ? (
            <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-destructive">
              {formatPlayerError(error)}
            </p>
          ) : null}
          {!failed && !cached ? (
            mediaQuery.isError ? (
              <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-destructive">
                {errorMessage(mediaQuery.error)}
              </p>
            ) : (
              <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground">
                {pendingText}
              </p>
            )
          ) : null}
        </div>
      ) : currentFile ? (
        <div className="space-y-1.5">
          <p
            className="truncate text-[length:var(--text-ui-body)] leading-[var(--text-ui-body--line-height)] font-medium text-foreground"
            title={currentFile}
          >
            当前为本地媒体：{currentFile}
          </p>
          <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground">
            {statusText}
          </p>
        </div>
      ) : (
        <p className="text-muted-foreground">尚未打开在线媒体。</p>
      )}
      <div className="mt-3 border-t border-border pt-3">
        {onOpenSettings ? (
          <Button type="button" size="sm" variant="outline" onClick={onOpenSettings}>
            打开在线资源设置
          </Button>
        ) : (
          <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground">
            在线 URL 与登录配置请前往设置「在线资源」。
          </p>
        )}
      </div>
    </section>
  );
}

function OnlineSettingsContent() {
  const busy = usePlayerStore((s) => s.busy);
  const openUrl = usePlayerStore((s) => s.openUrl);
  const error = usePlayerStore((s) => s.error);
  const status = usePlayerStore((s) => s.status);
  const currentFile = usePlayerStore((s) => s.currentFile);
  const sourceKind = usePlayerStore((s) => s.sourceKind);
  const [url, setUrl] = useState("");
  const urlInputId = useId();
  const urlHelpId = useId();

  const canSubmit =
    /^https?:\/\//i.test(url.trim()) && url.trim().length > 10;

  const submit = async () => {
    if (!canSubmit || busy) return;
    const submitted = url.trim();
    await openUrl(submitted);
    if (usePlayerStore.getState().status !== "Error") {
      setUrl("");
    }
  };

  const openFailed = status === "Error" && Boolean(error?.message);
  const playingRemote =
    sourceKind === "remote" && Boolean(currentFile) && status !== "Error";
  const mediaQuery = useQuery({
    queryKey: ytdlResolveKey(currentFile),
    queryFn: () => getCachedYtdlResolve(currentFile as string),
    enabled: playingRemote,
    staleTime: Infinity,
  });

  // The desktop player may wrap a resolver rejection as a generic LoadError.
  const loginRequired = openFailed && (
    error?.code === "LoginRequired" || error?.code === "AuthRequired" ||
    (error?.code === "LoadError" && /登录|Cookie/i.test(error.message))
  );

  return (
    <div className="@container/online min-w-0 space-y-6">
      <section className="space-y-2">
        <h3 className="text-sm font-medium">打开在线视频</h3>
        <div className="flex flex-col gap-2 @[380px]/online:flex-row">
          <label htmlFor={urlInputId} className="sr-only">在线视频 URL</label>
          <Input
            id={urlInputId}
            autoFocus
            aria-describedby={urlHelpId}
            type="url"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            placeholder="https://www.youtube.com/watch?v=…"
            className="text-sm @[380px]/online:flex-1"
            disabled={busy}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
              if (e.key === "Enter") {
                e.preventDefault();
                void submit();
              }
            }}
          />
          <Button
            type="button"
            size="sm"
            disabled={!canSubmit || busy}
            onClick={() => void submit()}
          >
            {busy ? "解析打开中…" : "打开链接"}
          </Button>
        </div>
        <p id={urlHelpId} className="text-xs text-muted-foreground" aria-live="polite">
          {busy ? "正在解析在线视频，可能需要十几秒…" : "粘贴完整链接，按 Enter 打开。"}
        </p>
        {openFailed ? (
          <Alert variant="destructive" className="wrap-anywhere px-3 py-2 text-xs">
            <p className="font-medium">未能打开在线视频</p>
            <p>{formatPlayerError(error)}</p>
            {loginRequired && (
              <p className="text-muted-foreground">请在下方导入 cookies.txt，确认登录态可读后重试。</p>
            )}
          </Alert>
        ) : null}
        {playingRemote ? (
          <div className="space-y-1 wrap-anywhere text-xs text-muted-foreground">
            <p>当前在线源：{sourceHost(currentFile) ?? "在线视频"}</p>
            {mediaQuery.data ? (
              <p>
                {mediaQuery.data.title ?? "在线视频"} ·{" "}
                {mediaQuery.data.chapters.length} 个章节 ·{" "}
                {mediaQuery.data.subtitles.length} 条字幕轨道
              </p>
            ) : mediaQuery.isError ? (
              <p role="alert" className="text-destructive">{errorMessage(mediaQuery.error)}</p>
            ) : null}
          </div>
        ) : null}
      </section>

      <OnlineSourceSettings loginRequired={loginRequired} />
    </div>
  );
}
