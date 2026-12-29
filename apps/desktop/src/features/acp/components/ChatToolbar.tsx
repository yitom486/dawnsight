import {
  ChatPanelHeader,
  ChatStatusBadge,
  type ChatStatusTone,
} from "@yitom/chat-ui";
import {
  Check,
  ChevronDown,
  History,
  Info,
  MoreHorizontal,
  Plus,
  RefreshCw,
  Settings2,
  StickyNote,
  ShieldCheck,
  X,
} from "lucide-react";
import { useRef, useState, type ReactNode } from "react";

import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import { QuickNoteDialog } from "@/features/notes/components/QuickNoteDialog";
import { cn } from "@dawnsight/ui/utils";

import type { AcpConnectionState } from "../types";
import { ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";

export type ProfileActivity = "已连接" | "未连接" | "正在连接" | "正在回答" | "等待确认" | "新回复" | "回答失败";

type Props = {
  activity?: Record<string, ProfileActivity>;
  agentLabel: string;
  chatTitle?: string | null;
  connectionState: AcpConnectionState;
  statusLine?: string | null;
  sessionInfo?: string | null;
  sessionBanner?: string | null;
  statusError?: string | null;
  loading?: boolean;
  busy?: boolean;
  historyCount?: number;
  quotaBadge?: ReactNode;
  companionTrigger?: ReactNode;
  renderSettings?: (onClose: () => void) => ReactNode;
  quickNoteDisabled?: boolean;
  quickNoteOpen?: boolean;
  /** 多 Agent 一键切换：有且仅当 profiles > 1 且给了 onSwitchProfile 才渲染下拉。 */
  profiles?: { id: string; name: string; available: boolean }[];
  activeProfileId?: string;
  switchDisabled?: boolean;
  onSwitchProfile?: (id: string) => void;
  onQuickNoteOpenChange?: (open: boolean) => void;
  onQuickNoteSaved?: () => void;
  onWatchedChat?: () => void;
  onNewChat: () => void;
  onOpenHistory?: () => void;
  onReconnect?: () => void;
};

const CONNECTION_LABEL: Record<AcpConnectionState, string> = {
  unavailable: "未配置",
  idle: "未连接",
  connecting: "连接中",
  connected: "已连接",
  error: "连接失败",
};

const CONNECTION_TONE: Record<AcpConnectionState, ChatStatusTone> = {
  connected: "positive",
  connecting: "warning",
  error: "danger",
  idle: "neutral",
  unavailable: "neutral",
};

/** Only failures need words; connected/connecting read from the dot (plus the
 * composer placeholder while connecting), so the header stays one line. */
const QUIET_STATES: ReadonlySet<AcpConnectionState> = new Set([
  "connected",
  "connecting",
]);

/** Header — delegates layout & connection status pill to `@yitom/chat-ui` `ChatPanelHeader` + `ChatStatusBadge`. */
export function ChatToolbar({
  agentLabel,
  chatTitle,
  connectionState,
  statusLine,
  sessionInfo,
  sessionBanner,
  statusError,
  loading,
  busy,
  historyCount = 0,
  quotaBadge,
  companionTrigger,
  renderSettings,
  quickNoteDisabled,
  quickNoteOpen = false,
  profiles,
  activeProfileId,
  switchDisabled,
  activity,
  onSwitchProfile,
  onQuickNoteOpenChange,
  onQuickNoteSaved,
  onNewChat,
  onWatchedChat,
  onOpenHistory,
  onReconnect,
}: Props) {
  const quickNoteAnchorRef = useRef<HTMLDivElement>(null);
  const moreButtonRef = useRef<HTMLButtonElement>(null);
  const [panel, setPanel] = useState<"details" | "settings" | null>(null);
  const hasDetails = Boolean(chatTitle || sessionInfo || sessionBanner || quotaBadge);
  const closePanel = () => {
    setPanel(null);
    moreButtonRef.current?.focus();
  };
  const canSwitchAgent =
    onSwitchProfile && (profiles?.length ?? 0) > 1 && activeProfileId;
  const currentActivity = activeProfileId && activity?.[activeProfileId];
  const responding = currentActivity === "正在回答" && connectionState === "connected";
  const statusLabel = responding ? currentActivity : CONNECTION_LABEL[connectionState];

  const titleNode = canSwitchAgent ? (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-7 max-w-full cursor-pointer gap-1 rounded-md border border-transparent bg-transparent px-1 font-sans text-[length:var(--text-ui-meta)] font-medium text-foreground outline-none hover:bg-transparent hover:border-border focus-visible:border-border focus-visible:ring-0 disabled:cursor-default disabled:opacity-60"
            disabled={switchDisabled}
            aria-label="切换 Agent"
            title={`切换 Agent：${agentLabel}（各家会话记忆独立保留）`}
          >
            <span className="min-w-0 flex-1 truncate text-left">
              {agentLabel}
            </span>
            <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" />
          </Button>
        }
      />
      <DropdownMenuContent
        align="start"
        side="bottom"
        className="z-[100] min-w-[12rem] max-w-[15rem]"
      >
        {profiles?.map((profile) => {
          const isActive = profile.id === activeProfileId;
          return (
            <DropdownMenuItem
              key={profile.id}
              aria-label={profile.name}
              disabled={switchDisabled}
              aria-current={isActive ? "true" : undefined}
              className="cursor-pointer gap-2"
              onClick={() => {
                if (!isActive) {
                  onSwitchProfile(profile.id);
                }
              }}
            >
              <span
                className={cn(
                  "size-1.5 shrink-0 rounded-full",
                  profile.available
                    ? "bg-success"
                    : "bg-muted-foreground/50",
                )}
              />
              <span className="min-w-0 flex-1 truncate" title={profile.name}>
                {profile.name}
              </span>
              {activity?.[profile.id] && <span className="text-xs text-muted-foreground">{activity[profile.id]}</span>}
              {isActive ? <Check className="size-3.5 shrink-0" /> : null}
            </DropdownMenuItem>
          );
        })}
      </DropdownMenuContent>
    </DropdownMenu>
  ) : (
    <span title={agentLabel} className="block truncate font-sans text-[length:var(--text-ui-meta)] font-medium text-foreground">
      {agentLabel}
    </span>
  );

  const statusNode = (
    <ChatStatusBadge
      tone={CONNECTION_TONE[connectionState]}
      pulse={responding || connectionState === "connecting"}
      title={statusLabel}
      className={cn(
        "shrink-0 text-[length:var(--text-ui-label)]",
        connectionState !== "error" && "text-muted-foreground",
      )}
      label={
        <span className={QUIET_STATES.has(connectionState) ? "sr-only" : "@max-[320px]/toolbar:sr-only"}>
          {statusLabel}
        </span>
      }
    />
  );

  const actionsNode = (
    <>
      {(connectionState === "error" || connectionState === "idle") && onReconnect ? (
        <Button
          size="sm"
          variant="outline"
          className="h-7 px-2 text-[length:var(--text-ui-label)] @max-[320px]/toolbar:w-7 @max-[320px]/toolbar:px-0"
          title="重连"
          disabled={busy || loading}
          onClick={onReconnect}
        >
          <RefreshCw className="size-3.5 @[320px]/toolbar:hidden" />
          <span className="@max-[320px]/toolbar:sr-only">重连</span>
        </Button>
      ) : null}
      {companionTrigger}
      {onWatchedChat ? (
        <Button
          size="icon"
          variant="ghost"
          className="size-7"
          disabled={busy}
          aria-label="已看问答"
          title="已看问答 · 只查已看过的本集台词"
          onClick={onWatchedChat}
        >
          <ShieldCheck className="size-4" />
        </Button>
      ) : null}
      {onOpenHistory ? (
        <Button
          size="icon"
          variant="ghost"
          className="relative size-7"
          disabled={busy}
          aria-label="历史对话"
          title="历史对话"
          onClick={onOpenHistory}
        >
          <History className="size-3.5" />
          {historyCount > 0 ? (
            <span className="absolute -right-0.5 -top-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-primary px-0.5 text-[length:var(--text-ui-label)] leading-none text-primary-foreground">
              {historyCount > 9 ? "9+" : historyCount}
            </span>
          ) : null}
        </Button>
      ) : null}
      <Button
        size="icon"
        variant="ghost"
        className="size-7"
        disabled={busy}
        aria-label="新建对话"
        title="新建对话"
        onClick={onNewChat}
      >
        <Plus className="size-3.5" />
      </Button>
      {onQuickNoteOpenChange || hasDetails || renderSettings ? (
        <div ref={quickNoteAnchorRef}>
          <DropdownMenu>
            <DropdownMenuTrigger
              render={
                <Button
                  ref={moreButtonRef}
                  size="icon"
                  variant="ghost"
                  className="size-7"
                  aria-label="更多对话操作"
                  title="更多"
                >
                  <MoreHorizontal className="size-3.5" />
                </Button>
              }
            />
            <DropdownMenuContent
              align="end"
              side="bottom"
              className="z-[100] min-w-[10rem]"
            >
              {onQuickNoteOpenChange && (
                <DropdownMenuItem
                  disabled={busy || quickNoteDisabled}
                  onClick={() => onQuickNoteOpenChange(!quickNoteOpen)}
                >
                  <StickyNote />
                  快速写批注
                </DropdownMenuItem>
              )}
              {hasDetails && (
                <DropdownMenuItem onClick={() => setPanel(panel === "details" ? null : "details")}>
                  <Info />
                  {panel === "details" ? "收起对话详情" : "对话详情"}
                </DropdownMenuItem>
              )}
              {renderSettings && (
                <DropdownMenuItem onClick={() => setPanel(panel === "settings" ? null : "settings")}>
                  <Settings2 />
                  {panel === "settings" ? "收起 Agent 设置" : "Agent 设置"}
                </DropdownMenuItem>
              )}
            </DropdownMenuContent>
          </DropdownMenu>
        </div>
      ) : null}
    </>
  );

  return (
    <ChatColumn className="@container/toolbar shrink-0 space-y-1 border-b border-border py-2">
      <div className="relative">
        <ChatPanelHeader
          className="items-center gap-1 border-b-0 px-0 py-0 [&>div:first-child>div]:flex-nowrap [&>div:first-child>div]:gap-1 [&>div:first-child>div>span:first-child]:min-w-0"
          title={titleNode}
          status={statusNode}
          actions={actionsNode}
        />

        {activity && onSwitchProfile && (
          <div className="flex flex-wrap gap-1 empty:hidden" aria-live="polite" aria-label="后台对话">
            {profiles?.map(({ id, name }) => {
              const state = activity[id];
              if (id === activeProfileId || !state || state === "未连接" || state === "已连接") return null;
              return (
                <Button
                  type="button"
                  variant="secondary"
                  className="mt-1 h-6 max-w-full gap-1.5 px-2 text-xs"
                  key={id}
                  onClick={() => onSwitchProfile(id)}
                >
                  <span className={cn("size-1.5 shrink-0 rounded-full",
                    state === "回答失败" ? "bg-destructive" : state === "新回复" ? "bg-success" : "bg-primary")} />
                  <span className="truncate">{name}</span>
                  <span>{state}</span>
                </Button>
              );
            })}
          </div>
        )}
        {onQuickNoteOpenChange ? (
          <QuickNoteDialog
            open={quickNoteOpen}
            onOpenChange={onQuickNoteOpenChange}
            onSaved={onQuickNoteSaved}
            anchorRef={quickNoteAnchorRef}
            triggerRef={moreButtonRef}
          />
        ) : null}
      </div>

      {statusError ? (
        <p role="alert" className="wrap-anywhere text-[length:var(--text-ui-label)] text-destructive">
          {statusError}
        </p>
      ) : statusLine ? (
        <p role="status" className="wrap-anywhere text-[length:var(--text-ui-label)] text-muted-foreground">
          {statusLine}
        </p>
      ) : null}
      {panel === "details" && hasDetails && (
        <section aria-label="对话详情" className="space-y-1 text-xs text-muted-foreground">
          <div className="flex items-center justify-between gap-2">
            <span className="font-medium">对话详情</span>
            <Button size="icon" variant="ghost" className="size-7" aria-label="收起对话详情" onClick={closePanel}>
              <X className="size-3.5" />
            </Button>
          </div>
          <div className="max-h-[25dvh] space-y-1 overflow-y-auto wrap-anywhere">
            {chatTitle && <p className="text-foreground">{chatTitle}</p>}
            {sessionInfo && <p>{sessionInfo}</p>}
            {sessionBanner && <p>{sessionBanner}</p>}
          </div>
          {quotaBadge && (
            <div className="flex justify-end empty:hidden [&_[role=dialog]]:max-w-[100cqw]">
              {quotaBadge}
            </div>
          )}
        </section>
      )}
      {panel === "settings" && renderSettings?.(closePanel)}
    </ChatColumn>
  );
}
