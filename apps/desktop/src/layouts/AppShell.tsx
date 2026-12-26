import { useEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import {
  ArrowUpCircle,
  CheckCircle2,
  Download,
  FileText,
  Info,
  Loader2,
  Maximize2,
  Minimize2,
  MoreHorizontal,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import { getVersion } from "@tauri-apps/api/app";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@dawnsight/ui/tooltip";
import { ChatToggleButton } from "@dawnsight/chat-ui/components/ChatToggleButton";
import { usePlayerStore, useUiStore } from "@/features/player";
import { formatBytes, useUpdaterStore, type UpdaterPhase } from "@/features/updater";
import { errorMessage } from "@/lib/format";
import { getStartupNotice, revealLogDir, type SystemStartupNotice } from "@/lib/system";
import dawnsightLogo from "../../src-tauri/icons/dawnsight-logo.png";

// Source and installers share one repo: release.yml publishes to its Releases.
const RELEASES_URL = "https://github.com/yitom486/dawnsight/releases";
const REPO_URL = "https://github.com/yitom486/dawnsight";
const STARTUP_UPDATE_CHECK_DELAY_MS = 4_000;

type AppShellProps = {
  children: ReactNode;
};

import { WindowControls } from "./WindowControls";

export { WindowControls };

export function FullscreenToggleButton() {
  const fullscreen = useUiStore((s) => s.fullscreen);
  const toggleFullscreen = useUiStore((s) => s.toggleFullscreen);

  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
          type="button"
          variant="ghost"
          size="icon" className="size-8"
          onClick={() => void toggleFullscreen()}
          aria-label={fullscreen ? "退出全屏" : "全屏"}
          >
            {fullscreen ? (
              <Minimize2 className="size-4" />
            ) : (
              <Maximize2 className="size-4" />
            )}
          </Button>
        }
      />
      <TooltipContent>
        {fullscreen ? "退出全屏 (Esc / F)" : "全屏 (F)"}
      </TooltipContent>
    </Tooltip>
  );
}

function downloadPercent(phase: Extract<UpdaterPhase, { kind: "downloading" }>): number | null {
  if (phase.stage === "verifying" || phase.stage === "installing") return 100;
  if (!phase.totalDownloadBytes || phase.totalDownloadBytes <= 0) return null;
  return Math.min(
    100,
    Math.max(0, Math.round((phase.downloadedBytes / phase.totalDownloadBytes) * 100)),
  );
}

/** Non-intrusive title-bar pill kept strictly inside `<header>` (never over HWND). */
function HeaderUpdatePill() {
  const phase = useUpdaterStore((s) => s.phase);
  const setAboutOpen = useUiStore((s) => s.setAboutOpen);

  if (phase.kind === "available" && !phase.dismissed) {
    return (
      <Button
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => setAboutOpen(true)}
        className="mr-1 h-7 gap-1.5 rounded-full border border-ai/30 bg-ai/10 px-2.5 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] font-medium text-ai hover:bg-ai/15"
      >
        <ArrowUpCircle className="size-3.5 shrink-0" />
        <span>新版本 {phase.info.version}</span>
      </Button>
    );
  }

  if (phase.kind === "downloading") {
    const pct = downloadPercent(phase);
    return (
      <Button
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => setAboutOpen(true)}
        className="mr-1 h-7 gap-1.5 rounded-full border border-ai/30 bg-ai/10 px-2.5 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] font-medium text-ai hover:bg-ai/15 tabular-nums"
      >
        <Loader2 className="size-3.5 shrink-0 animate-spin" />
        <span>{pct !== null ? `更新中 ${pct}%` : "更新中…"}</span>
      </Button>
    );
  }

  if (phase.kind === "readyToRestart") {
    return (
      <Button
        type="button"
        variant="ghost"
        size="sm"
        onClick={() => setAboutOpen(true)}
        className="mr-1 h-7 gap-1.5 rounded-full border border-ai/40 bg-ai/15 px-2.5 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] font-medium text-ai hover:bg-ai/20"
      >
        <RotateCcw className="size-3.5 shrink-0" />
        <span>重启以更新</span>
      </Button>
    );
  }

  return null;
}

/** Low-frequency app actions (log export, about) live behind one ⋯ trigger. */
function AppMenu() {
  const setAboutOpen = useUiStore((s) => s.setAboutOpen);
  const phase = useUpdaterStore((s) => s.phase);
  const hasNotice =
    phase.kind === "available" || phase.kind === "readyToRestart";

  // Crash/log export: reveal the file-log directory in the OS file manager.
  const openLogDir = () => {
    void revealLogDir().catch((error: unknown) => {
      usePlayerStore.getState().setStatusMessage(errorMessage(error));
    });
  };

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="relative size-8"
            aria-label="更多"
            title="更多"
          >
            <MoreHorizontal className="size-4" />
            {hasNotice ? (
              <span
                aria-hidden="true"
                className="absolute right-1.5 top-1.5 size-1.5 rounded-full bg-ai"
              />
            ) : null}
          </Button>
        }
      />
      <DropdownMenuContent align="end" side="bottom" className="z-[100] min-w-[12rem]">
        <DropdownMenuItem className="cursor-pointer gap-2" onClick={openLogDir}>
          <FileText className="size-4 text-muted-foreground" />
          打开日志目录
        </DropdownMenuItem>
        <DropdownMenuItem
          className="cursor-pointer justify-between gap-2"
          onClick={() => setAboutOpen(true)}
        >
          <span className="flex items-center gap-2">
            <Info className="size-4 text-muted-foreground" />
            关于 Dawnsight
          </span>
          {hasNotice ? (
            <span className="rounded-full bg-ai/15 px-1.5 py-0.5 text-[10px] font-medium text-ai">
              有更新
            </span>
          ) : null}
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

function renderNotesLines(notes: string | null) {
  if (!notes) return null;
  const lines = notes
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
  if (lines.length === 0) return null;
  return (
    <div className="max-h-28 overflow-y-auto rounded-md border border-border/70 bg-background/60 px-3 py-2 text-xs text-muted-foreground space-y-1">
      {lines.map((line, index) => (
        <p key={`${index}-${line.slice(0, 16)}`} className="leading-relaxed">
          {line}
        </p>
      ))}
    </div>
  );
}

/** About dialog: product intro + runtime version + incremental auto-updater. */
function AboutDialog() {
  const [version, setVersion] = useState("…");
  const aboutOpen = useUiStore((s) => s.aboutOpen);
  const setAboutOpen = useUiStore((s) => s.setAboutOpen);
  const phase = useUpdaterStore((s) => s.phase);
  const checkUpdate = useUpdaterStore((s) => s.check);
  const installUpdate = useUpdaterStore((s) => s.installUpdate);
  const restartNow = useUpdaterStore((s) => s.restartNow);
  const dismissBanner = useUpdaterStore((s) => s.dismissBanner);

  useEffect(() => {
    let cancelled = false;
    void getVersion()
      .then((value) => {
        if (!cancelled) setVersion(value);
      })
      .catch(() => {
        if (!cancelled) setVersion("未知");
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Close on Escape key press
  useEffect(() => {
    if (!aboutOpen) return;
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setAboutOpen(false);
      }
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [aboutOpen, setAboutOpen]);

  const openRepo = () => {
    void openUrl(REPO_URL).catch((error: unknown) => {
      usePlayerStore.getState().setStatusMessage(errorMessage(error));
    });
  };

  const openReleases = () => {
    void openUrl(RELEASES_URL).catch((error: unknown) => {
      usePlayerStore.getState().setStatusMessage(errorMessage(error));
    });
  };

  const renderUpdaterSection = () => {
    switch (phase.kind) {
      case "idle":
        return (
          <div className="flex items-center justify-between gap-3 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5">
            <div className="min-w-0">
              <p className="text-xs font-medium text-foreground">自动更新</p>
              <p className="text-xs text-muted-foreground">检查是否有可用的新版本</p>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => void checkUpdate({ silent: false })}
              className="shrink-0 gap-1.5"
            >
              <RefreshCw className="size-3.5" />
              检查更新
            </Button>
          </div>
        );

      case "checking":
        return (
          <div className="flex items-center justify-between gap-3 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5">
            <div className="flex items-center gap-2 text-xs text-muted-foreground">
              <Loader2 className="size-4 animate-spin text-ai" />
              <span>正在检查更新…</span>
            </div>
          </div>
        );

      case "upToDate":
        return (
          <div className="flex items-center justify-between gap-3 rounded-lg border border-border bg-muted/40 px-3.5 py-2.5">
            <div className="flex items-center gap-2 min-w-0">
              <CheckCircle2 className="size-4 shrink-0 text-ai" />
              <div className="min-w-0">
                <p className="text-xs font-medium text-foreground">已是最新版本</p>
                <p className="text-xs text-muted-foreground">
                  当前版本 {phase.currentVersion}
                </p>
              </div>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => void checkUpdate({ silent: false })}
              className="shrink-0 gap-1.5"
            >
              <RefreshCw className="size-3.5" />
              重新检查
            </Button>
          </div>
        );

      case "available":
        return (
          <div className="flex flex-col gap-2.5 rounded-lg border border-ai/30 bg-ai/5 p-3.5">
            <div className="flex items-center justify-between gap-2">
              <div className="flex items-center gap-2 min-w-0">
                <ArrowUpCircle className="size-4 shrink-0 text-ai" />
                <p className="text-xs font-semibold text-foreground">
                  发现新版本 v{phase.info.version}
                </p>
              </div>
              <span className="shrink-0 text-[11px] text-muted-foreground">
                优先增量下载
              </span>
            </div>
            {renderNotesLines(phase.info.notes)}
            <div className="flex items-center justify-end gap-2">
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={dismissBanner}
              >
                暂不更新
              </Button>
              <Button
                type="button"
                size="sm"
                onClick={() => void installUpdate()}
                className="gap-1.5"
              >
                <Download className="size-3.5" />
                立即更新
              </Button>
            </div>
          </div>
        );

      case "downloading": {
        const pct = downloadPercent(phase);
        const stageText =
          phase.stage === "planning"
            ? "正在计算增量差异…"
            : phase.stage === "verifying"
              ? "正在校验更新签名…"
              : phase.stage === "installing"
                ? "正在安装更新…"
                : phase.mode === "delta"
                  ? "正在增量下载更新…"
                  : "正在下载完整更新包…";
        return (
          <div className="flex flex-col gap-2 rounded-lg border border-ai/30 bg-ai/5 p-3.5">
            <div className="flex items-center justify-between gap-2 text-xs">
              <span className="flex items-center gap-1.5 font-medium text-foreground">
                <Loader2 className="size-3.5 animate-spin text-ai" />
                {stageText}
              </span>
              <span className="tabular-nums text-muted-foreground">
                {pct !== null ? `${pct}%` : "…"}
              </span>
            </div>
            <div
              role="progressbar"
              aria-valuemin={0}
              aria-valuemax={100}
              aria-valuenow={pct ?? undefined}
              className="h-1.5 w-full overflow-hidden rounded-full bg-muted"
            >
              <div
                className="h-full rounded-full bg-ai transition-all duration-150"
                style={{ width: `${pct ?? 15}%` }}
              />
            </div>
            <div className="flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground tabular-nums">
              {phase.mode === "delta" && phase.reusedBytes > 0 ? (
                <span>
                  已复用本地 {formatBytes(phase.reusedBytes)}，本次仅下载{" "}
                  {phase.totalDownloadBytes !== null
                    ? formatBytes(phase.totalDownloadBytes)
                    : "…"}
                </span>
              ) : (
                <span>v{phase.version}</span>
              )}
              {phase.totalDownloadBytes !== null ? (
                <span>
                  {formatBytes(phase.downloadedBytes)} /{" "}
                  {formatBytes(phase.totalDownloadBytes)}
                </span>
              ) : null}
            </div>
          </div>
        );
      }

      case "readyToRestart":
        return (
          <div className="flex flex-col gap-2.5 rounded-lg border border-ai/35 bg-ai/10 p-3.5">
            <div className="flex items-center justify-between gap-3">
              <div className="min-w-0">
                <p className="text-xs font-semibold text-foreground">
                  v{phase.version} 已准备就绪
                </p>
                <p className="text-xs text-muted-foreground">
                  {phase.transferMode === "delta" && phase.reusedBytes > 0
                    ? `增量更新已复用 ${formatBytes(phase.reusedBytes)}，重启后即可使用新版本`
                    : "重启应用即可切换至新版本"}
                </p>
              </div>
              <Button
                type="button"
                size="sm"
                onClick={() => void restartNow()}
                className="shrink-0 gap-1.5"
              >
                <RotateCcw className="size-3.5" />
                立即重启
              </Button>
            </div>
          </div>
        );

      case "error":
        return (
          <div className="flex flex-col gap-2.5 rounded-lg border border-destructive/40 bg-destructive/10 p-3.5">
            <p className="text-xs font-medium text-foreground">{phase.message}</p>
            <div className="flex items-center justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={openReleases}
              >
                前往发布页
              </Button>
              <Button
                type="button"
                size="sm"
                onClick={() =>
                  void (phase.previousAvailable
                    ? installUpdate()
                    : checkUpdate({ silent: false }))
                }
              >
                重试
              </Button>
            </div>
          </div>
        );
    }
  };

  return (
    <>
      {aboutOpen && typeof document !== "undefined"
        ? createPortal(
            <div
              role="dialog"
              aria-modal="true"
              aria-labelledby="about-dialog-title"
              className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
              onClick={(e) => {
                if (e.target === e.currentTarget) {
                  setAboutOpen(false);
                }
              }}
            >
              <div
                className="relative flex flex-col gap-4 border border-border bg-card text-foreground max-w-md w-full rounded-[var(--radius-ui-container)] p-6 shadow-lg"
                onClick={(e) => e.stopPropagation()}
              >
                <button
                  type="button"
                  onClick={() => setAboutOpen(false)}
                  className="absolute right-4 top-4 rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground transition-colors cursor-pointer"
                  aria-label="关闭"
                >
                  <X className="size-4" />
                </button>

                <div className="flex items-center gap-[var(--space-ui-4)] pr-6">
                  <img
                    src={dawnsightLogo}
                    alt="Dawnsight Logo"
                    className="size-11 rounded-xl border border-border object-cover shadow-sm pointer-events-none shrink-0"
                  />
                  <div className="flex flex-col text-left min-w-0">
                    <div className="flex items-center gap-2">
                      <h2
                        id="about-dialog-title"
                        className="text-base font-semibold text-foreground tracking-tight"
                      >
                        Dawnsight
                      </h2>
                      <span className="rounded-full bg-ai/10 border border-ai/30 px-2 py-0.5 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] font-medium text-ai">
                        AI Video Reader
                      </span>
                    </div>
                    <p className="text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground mt-0.5">
                      版本 {version}
                    </p>
                  </div>
                </div>

                <p className="text-sm text-muted-foreground leading-relaxed">
                  桌面端 AI 观影阅读器：用原生播放器播放本地视频，把字幕文稿、章节、笔记与可选的
                  AI 对话放在同一个阅读工作流里。
                </p>

                {renderUpdaterSection()}

                <div className="mt-2 flex flex-row items-center justify-end gap-2">
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={openRepo}
                  >
                    GitHub 仓库
                  </Button>
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    onClick={openReleases}
                  >
                    发布页
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    onClick={() => setAboutOpen(false)}
                  >
                    知道了
                  </Button>
                </div>
              </div>
            </div>,
            document.body,
          )
        : null}
    </>
  );
}

/** Desktop app chrome: slim title bar + main content. */
export function AppShell({ children }: AppShellProps) {
  const [startupNotice, setStartupNotice] = useState<SystemStartupNotice | null>(null);
  const fullscreen = useUiStore((s) => s.fullscreen);
  const fileLabel = usePlayerStore((s) => {
    if (!s.currentFile) return null;
    const parts = s.currentFile.split(/[/\\]/);
    return parts[parts.length - 1] || s.currentFile;
  });
  const fileFormat = fileLabel?.match(/\.([^.]+)$/)?.[1]?.toUpperCase() ?? null;
  const playlist = usePlayerStore((s) => s.playlist);
  const playlistIndex = usePlayerStore((s) => s.playlistIndex);
  const underlayActive = usePlayerStore(
    (s) => Boolean(s.underlay) && Boolean(s.currentFile),
  );

  useEffect(() => {
    let cancelled = false;
    void getStartupNotice()
      .then((notice) => {
        if (!cancelled) setStartupNotice(notice);
      })
      .catch(() => {
        if (!cancelled) setStartupNotice(null);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void useUpdaterStore.getState().check({ silent: true });
    }, STARTUP_UPDATE_CHECK_DELAY_MS);
    return () => {
      window.clearTimeout(timer);
    };
  }, []);

  return (
    <div
      className={
        underlayActive
          ? "relative flex h-svh flex-col overflow-hidden bg-transparent text-foreground"
          : "relative flex h-svh flex-col overflow-hidden bg-background text-foreground"
      }
    >
      {startupNotice ? (
        <div
          role="status"
          className="absolute inset-x-3 top-3 z-50 flex items-center justify-between gap-3 rounded-lg border border-border bg-card px-3 py-2 text-xs shadow-lg"
        >
          <span className="text-muted-foreground">{startupNotice.message}</span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => setStartupNotice(null)}
          >
            知道了
          </Button>
        </div>
      ) : null}
      {!fullscreen ? (
        <header
          aria-label="应用标题栏"
          data-tauri-drag-region
          onDoubleClick={async (e) => {
            if ((e.target as HTMLElement).closest("button, a, input, [role='button'], [data-tauri-drag-region='none']")) return;
            try {
              await getCurrentWindow().toggleMaximize();
            } catch {
              // Ignored in non-Tauri / test environments
            }
          }}
          className="flex h-11 shrink-0 select-none items-center justify-between border-b border-border bg-surface-elevated pl-3 pr-0 shadow-sm"
        >
          <div
            className="flex min-w-0 shrink-0 items-center gap-2.5 cursor-default"
            data-tauri-drag-region
          >
            <img
              src={dawnsightLogo}
              alt="Dawnsight"
              className="size-7 rounded-lg border border-ai/40 object-cover shadow-sm pointer-events-none"
            />
            <div className="flex min-w-0 items-baseline gap-2" data-tauri-drag-region>
              <p className="text-sm font-semibold tracking-tight text-surface-foreground">
                Dawnsight
              </p>
              <p className="hidden text-xs text-muted-foreground sm:inline">
                AI Video Reader
              </p>
            </div>
          </div>
          <div aria-hidden="true" className="hidden h-4 w-px shrink-0 bg-border/80 min-[1100px]:block" />
          <div
            className="flex min-w-0 flex-1 items-center justify-center gap-[var(--space-ui-2)] px-3 cursor-default"
            data-tauri-drag-region
          >
            <span className="truncate text-[length:var(--text-ui-body)] leading-[var(--text-ui-body--line-height)] font-medium text-foreground" title={fileLabel ?? undefined} data-tauri-drag-region>
              {fileLabel ?? "未打开文件"}
            </span>
            {fileFormat ? (
              <span className="shrink-0 rounded border border-border/80 bg-muted px-1.5 py-0.5 text-[length:var(--text-ui-label)] leading-[var(--text-ui-label--line-height)] font-medium tracking-wide text-muted-foreground">
                {fileFormat}
              </span>
            ) : null}
            {playlist.length > 1 && playlistIndex >= 0 ? (
              <span className="shrink-0 text-[length:var(--text-ui-meta)] leading-[var(--text-ui-meta--line-height)] text-muted-foreground tabular-nums">
                {playlistIndex + 1}/{playlist.length}
              </span>
            ) : null}
          </div>
          <div className="flex h-full shrink-0 items-center gap-0.5" data-tauri-drag-region="none">
            <HeaderUpdatePill />
            <ChatToggleButton />
            <FullscreenToggleButton />
            <AppMenu />
            <div aria-hidden="true" className="mx-1 h-4 w-px bg-border/80" />
            <WindowControls />
          </div>
        </header>
      ) : null}
      <main className="flex min-h-0 flex-1 flex-col">{children}</main>
      <AboutDialog />
    </div>
  );
}
