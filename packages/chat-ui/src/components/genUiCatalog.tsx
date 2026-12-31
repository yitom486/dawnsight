import { Button, cn } from "@dawnsight/ui";
import {
  DEFAULT_GEN_UI_CATALOG,
  GenUiCard,
  resolveGenUiValue,
  type GenUiCatalog,
  type GenUiComponentProps,
} from "@yitom/chat-ui/gen-ui";
import {
  Bookmark,
  BookmarkPlus,
  Check,
  CircleAlert,
  CircleDot,
  Clock3,
  Film,
  HelpCircle,
  Play,
  X,
} from "lucide-react";
import {
  createContext,
  useContext,
  useMemo,
  type ReactNode,
} from "react";

import type {
  AssistantAction,
  AssistantActionChip,
  SpoilerLevel,
} from "../assistantBlocks";
import { ActionChip } from "./ActionChip";
import {
  formatBlockTime,
  type GenUiBlockResult,
} from "./assistantBlocksToGenUi";
import { SpoilerGuard } from "./SpoilerGuard";

type DawnsightGenUiContextValue = {
  actions?: readonly AssistantActionChip[];
  onAction?: (action: AssistantAction) => void;
  renderMarkdown?: (markdown: string) => ReactNode;
};

const DawnsightGenUiContext = createContext<DawnsightGenUiContextValue>({});

function surfaceClassName(
  surface: unknown,
  density: unknown,
): string {
  const compact = density === "compact";
  if (surface === "document") {
    return cn(
      "space-y-3 text-foreground",
      compact ? "text-xs" : "text-sm",
    );
  }
  if (surface === "card") {
    return compact
      ? "space-y-2 rounded-md border border-border bg-background/70 p-2"
      : "space-y-3 rounded-lg border border-border bg-background p-3 shadow-sm";
  }
  return compact
    ? "space-y-2 rounded-md border border-border bg-muted/20 p-2"
    : "space-y-3 rounded-lg border border-border bg-muted/20 p-3";
}

function DawnsightSurface({ props, children }: GenUiComponentProps) {
  const Tag = props.as === "article" ? "article" : "section";
  const blockKind = typeof props.blockKind === "string" ? props.blockKind : undefined;
  const taskId = typeof props.taskId === "string" ? props.taskId : undefined;
  const ariaLabel = typeof props.ariaLabel === "string" ? props.ariaLabel : undefined;
  const ariaLabelledBy =
    typeof props.ariaLabelledBy === "string" ? props.ariaLabelledBy : undefined;

  return (
    <Tag
      className={surfaceClassName(props.surface, props.density)}
      aria-label={ariaLabel}
      aria-labelledby={ariaLabelledBy}
      data-block-kind={blockKind}
      data-task-id={taskId}
    >
      {children}
    </Tag>
  );
}

function renderHeadingIcon(icon: unknown, compact: boolean): ReactNode {
  if (typeof icon !== "string") return null;
  if (icon === "question") {
    return (
      <HelpCircle
        className={cn("mt-0.5 shrink-0 text-primary", compact ? "size-3.5" : "size-4")}
        aria-hidden
      />
    );
  }
  switch (icon) {
    case "queued":
      return <Clock3 className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />;
    case "running":
      return <CircleDot className="mt-0.5 size-4 shrink-0 text-primary" aria-hidden />;
    case "succeeded":
      return <Check className="mt-0.5 size-4 shrink-0 text-primary" aria-hidden />;
    case "failed":
      return <CircleAlert className="mt-0.5 size-4 shrink-0 text-destructive" aria-hidden />;
    case "cancelled":
      return <X className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />;
    default:
      return null;
  }
}

function DawnsightHeading({ props, children }: GenUiComponentProps) {
  const { renderMarkdown } = useContext(DawnsightGenUiContext);
  const level = props.level === 4 ? 4 : 3;
  const compact = props.compact === true;
  const variant = typeof props.variant === "string" ? props.variant : undefined;
  const id = typeof props.id === "string" ? props.id : undefined;
  const text = typeof props.text === "string" ? props.text : "";
  const markdown = typeof props.markdown === "string" ? props.markdown : "";
  const eyebrow = typeof props.eyebrow === "string" ? props.eyebrow : undefined;
  const subtitle = typeof props.subtitle === "string" ? props.subtitle : undefined;
  const iconNode = renderHeadingIcon(props.icon, compact);

  if (level === 4) {
    return <h4 className="font-medium text-foreground">{text}</h4>;
  }

  const headingContent = markdown
    ? renderMarkdown
      ? renderMarkdown(markdown)
      : markdown
    : text;

  const titleClassName =
    variant === "document"
      ? "font-semibold leading-tight"
      : variant === "card"
        ? compact
          ? "text-xs font-semibold text-foreground"
          : "text-sm font-semibold text-foreground"
        : variant === "question"
          ? cn("font-medium text-foreground", compact ? "text-xs" : "text-sm")
          : "font-medium text-foreground";

  if (iconNode || props.layout === "row-between") {
    return (
      <div className="flex items-start gap-2">
        {iconNode}
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 id={id} className={titleClassName}>
              {headingContent}
            </h3>
            {children}
          </div>
          {subtitle ? (
            <p className="mt-1 text-xs text-muted-foreground">{subtitle}</p>
          ) : null}
        </div>
      </div>
    );
  }

  return (
    <header className="space-y-1">
      {eyebrow ? (
        <p className="text-[10px] font-medium uppercase tracking-wide text-muted-foreground">
          {eyebrow}
        </p>
      ) : null}
      <h3 id={id} className={titleClassName}>
        {headingContent}
      </h3>
      {subtitle ? (
        <p className="text-[10px] text-muted-foreground">{subtitle}</p>
      ) : null}
    </header>
  );
}

function DawnsightMarkdown({ props }: GenUiComponentProps) {
  const { renderMarkdown } = useContext(DawnsightGenUiContext);
  const variant = typeof props.variant === "string" ? props.variant : "body";
  const items = Array.isArray(props.items)
    ? props.items.filter((item): item is string => typeof item === "string")
    : null;

  if (items) {
    const listClass =
      variant === "compact-list"
        ? "list-disc space-y-0.5 pl-4 text-xs leading-relaxed text-foreground/90"
        : "list-disc space-y-1 pl-5 leading-relaxed text-foreground/90";
    return (
      <ul className={listClass}>
        {items.map((item, index) => (
          <li key={index}>{renderMarkdown ? renderMarkdown(item) : item}</li>
        ))}
      </ul>
    );
  }

  const content = typeof props.content === "string" ? props.content : "";
  if (!content) return null;

  if (variant === "paragraph") {
    return (
      <div className="whitespace-pre-wrap break-words leading-relaxed text-foreground/90">
        {renderMarkdown ? renderMarkdown(content) : content}
      </div>
    );
  }

  const bodyClass =
    variant === "compact"
      ? "whitespace-pre-wrap break-words text-xs leading-relaxed text-foreground/90"
      : "whitespace-pre-wrap break-words leading-relaxed text-foreground/90";

  if (renderMarkdown) {
    return <div className={bodyClass}>{renderMarkdown(content)}</div>;
  }
  return <p className={bodyClass}>{content}</p>;
}

function DawnsightSpoilerGuard({ props, children }: GenUiComponentProps) {
  const level: SpoilerLevel =
    props.level === "current" || props.level === "future" ? props.level : "none";
  return <SpoilerGuard level={level}>{children}</SpoilerGuard>;
}

function DawnsightActionRow({ props }: GenUiComponentProps) {
  const { actions, onAction } = useContext(DawnsightGenUiContext);
  if (!actions?.length) return null;

  return (
    <div
      className={cn(
        "flex flex-wrap gap-2",
        props.compactSpacing === true ? undefined : "pt-1",
      )}
    >
      {actions.map((chip) => (
        <ActionChip key={chip.id} chip={chip} onAction={onAction} />
      ))}
    </div>
  );
}

const SharedProgress = DEFAULT_GEN_UI_CATALOG.Progress;

function DawnsightProgress(component: GenUiComponentProps) {
  const { props } = component;
  const label = typeof props.label === "string" ? props.label : "进度";
  const progress = typeof props.value === "number" && Number.isFinite(props.value)
    ? Math.min(100, Math.max(0, props.value))
    : 0;

  return (
    <div role="progressbar" aria-label={label} aria-valuenow={progress}>
      <SharedProgress {...component} />
    </div>
  );
}

function DawnsightMetaNote({ props }: GenUiComponentProps) {
  const text = typeof props.text === "string" ? props.text : "";
  if (!text) return null;
  const compact = props.compact === true;
  const subdued = props.subdued === true;
  const Icon = props.icon === "bookmark" ? Bookmark : Clock3;

  return (
    <p
      className={cn(
        "flex items-center gap-1.5 text-muted-foreground",
        subdued ? (compact ? "text-[10px]" : "text-[11px]") : "text-xs",
      )}
    >
      <Icon className="size-3.5" aria-hidden />
      {text}
    </p>
  );
}

function resolveText(value: unknown, scope: Record<string, unknown>): string {
  const resolved = resolveGenUiValue(value, scope);
  if (typeof resolved === "string") return resolved.trim();
  if (typeof resolved === "number" || typeof resolved === "boolean") {
    return String(resolved);
  }
  return "";
}

/** 解析毫秒、秒或 `[mm:ss]` / `h:mm:ss` 时间戳为合法非负毫秒。 */
export function parseTimestampMs(raw: unknown, fallbackSec?: unknown): number | null {
  if (typeof raw === "number" && Number.isFinite(raw) && raw >= 0) {
    return Math.round(raw);
  }
  if (typeof raw === "string") {
    const trimmed = raw.trim().replace(/^\[|\]$/g, "");
    if (/^\d+(?:\.\d+)?$/.test(trimmed)) {
      const n = Number(trimmed);
      if (Number.isFinite(n) && n >= 0) return Math.round(n);
    }
    const clock = trimmed.match(/^(?:(\d{1,2}):)?(\d{1,2}):(\d{2})(?:\.(\d{1,3}))?$/);
    if (clock) {
      const h = clock[1] ? Number(clock[1]) : 0;
      const m = Number(clock[2]);
      const s = Number(clock[3]);
      const ms = clock[4] ? Number(clock[4].padEnd(3, "0")) : 0;
      return ((h * 60 + m) * 60 + s) * 1000 + ms;
    }
  }
  if (typeof fallbackSec === "number" && Number.isFinite(fallbackSec) && fallbackSec >= 0) {
    return Math.round(fallbackSec * 1000);
  }
  return null;
}

function isSafeFrameUrl(url: string): boolean {
  const trimmed = url.trim();
  if (!trimmed) return false;
  return (
    trimmed.startsWith("asset://") ||
    trimmed.startsWith("https://asset.localhost/") ||
    trimmed.startsWith("http://asset.localhost/") ||
    trimmed.startsWith("https://") ||
    trimmed.startsWith("data:image/")
  );
}

function resolveSpoilerLevel(raw: unknown): SpoilerLevel {
  return raw === "current" || raw === "future" ? raw : "none";
}

/**
 * 影视宿主扩展组件 `VideoMoment`：时间点 + 台词/镜头摘录 + 可选剧照 + 一键跳播/记笔记（内置防剧透支持）。
 */
function VideoMoment({ props, runtime }: GenUiComponentProps) {
  const { onAction } = useContext(DawnsightGenUiContext);
  const scope = runtime.resolvedState;
  const startMs =
    parseTimestampMs(resolveGenUiValue(props.startMs ?? props.atMs ?? props.time, scope), resolveGenUiValue(props.startSec, scope));
  const endMs =
    parseTimestampMs(resolveGenUiValue(props.endMs ?? props.endTime, scope), resolveGenUiValue(props.endSec, scope));
  const label = resolveText(props.label ?? props.title, scope);
  const speaker = resolveText(props.speaker, scope);
  const quote = resolveText(props.quote ?? props.excerpt ?? props.text, scope);
  const note = resolveText(props.note ?? props.summary, scope);
  const frameUrl = resolveText(props.frameUrl ?? props.imageUrl, scope);
  const actionLabel = resolveText(props.actionLabel, scope) || "跳播";
  const spoilerLevel = resolveSpoilerLevel(props.spoilerLevel);

  if (startMs === null && !quote && !label) return null;

  const timeLabel =
    startMs !== null
      ? endMs !== null && endMs > startMs
        ? `${formatBlockTime(startMs)}–${formatBlockTime(endMs)}`
        : formatBlockTime(startMs)
      : "";

  const anchor =
    startMs !== null
      ? { startMs, ...(endMs !== null && endMs > startMs ? { endMs } : {}) }
      : null;

  const saveContent = [
    timeLabel ? `[${timeLabel}]` : "",
    label,
    quote ? `「${quote}」` : "",
    note,
  ]
    .filter(Boolean)
    .join(" ");

  const cardBody = (
    <div
      className="min-w-0 space-y-2 rounded-lg border border-border bg-card/80 p-2.5"
      data-testid="dawnsight-gen-ui-video-moment"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {timeLabel ? (
            <span className="inline-flex items-center gap-1 rounded-md bg-primary/10 px-1.5 py-0.5 font-mono text-[11px] font-medium text-primary">
              <Clock3 className="size-3 shrink-0" aria-hidden />
              <span>{timeLabel}</span>
            </span>
          ) : null}
          {label ? (
            <span className="truncate text-xs font-semibold text-foreground">
              {label}
            </span>
          ) : null}
          {speaker ? (
            <span className="rounded bg-muted px-1.5 py-0.5 text-[10px] text-muted-foreground">
              {speaker}
            </span>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {anchor && onAction ? (
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={runtime.streaming}
              className="h-6.5 gap-1 px-2 text-[11px]"
              onClick={() => onAction({ type: "seek", anchor })}
            >
              <Play className="size-3" aria-hidden />
              <span>{actionLabel}</span>
            </Button>
          ) : null}
          {anchor && onAction && saveContent ? (
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={runtime.streaming}
              className="h-6.5 gap-1 px-2 text-[11px] text-muted-foreground hover:text-foreground"
              onClick={() =>
                onAction({
                  type: "save-note",
                  anchor,
                  content: saveContent,
                })
              }
            >
              <BookmarkPlus className="size-3" aria-hidden />
              <span>记笔记</span>
            </Button>
          ) : null}
        </div>
      </div>

      {frameUrl && isSafeFrameUrl(frameUrl) ? (
        <div className="overflow-hidden rounded-md border border-border/70 bg-muted/30">
          <img
            src={frameUrl}
            alt={label || timeLabel || "视频帧"}
            loading="lazy"
            className="max-h-44 w-full object-cover"
          />
        </div>
      ) : null}

      {quote ? (
        <blockquote className="border-l-2 border-primary/50 pl-2.5 text-xs leading-relaxed text-foreground/90 whitespace-pre-wrap break-words">
          {quote}
        </blockquote>
      ) : null}

      {note ? (
        <p className="text-[11px] leading-relaxed text-muted-foreground whitespace-pre-wrap break-words">
          {note}
        </p>
      ) : null}
    </div>
  );

  return spoilerLevel === "none" ? (
    cardBody
  ) : (
    <SpoilerGuard level={spoilerLevel}>{cardBody}</SpoilerGuard>
  );
}

/**
 * 影视宿主扩展组件 `FrameStrip`：多帧/关键节点横排分镜条，点击任意节点跳播。
 */
function FrameStrip({ id, props, runtime }: GenUiComponentProps) {
  const { onAction } = useContext(DawnsightGenUiContext);
  const scope = runtime.resolvedState;
  const title = resolveText(props.title, scope);
  const spoilerLevel = resolveSpoilerLevel(props.spoilerLevel);
  const field = Array.isArray(props.frames) ? "frames" : "items";
  const rawFrames = props[field];
  if (!Array.isArray(rawFrames)) return null;

  // Match the SDK's escaped property path so one strip never borrows another's count.
  const elementPath = /[.[\]"]/.test(id) ? `elements[${JSON.stringify(id)}]` : `elements.${id}`;
  const limit = runtime.result.spec.truncations?.find(
    (issue) => issue.code === "ARRAY_TRUNCATED" && issue.path === `${elementPath}.props.${field}`,
  );
  const inputCount = limit?.originalCount ?? rawFrames.length;

  const frames = rawFrames
    .slice(0, 12)
    .map((item, idx) => {
      if (!item || typeof item !== "object") return null;
      const row = item as Record<string, unknown>;
      const startMs = parseTimestampMs(
        resolveGenUiValue(row.startMs ?? row.atMs ?? row.time, scope),
        resolveGenUiValue(row.startSec, scope),
      );
      const label = resolveText(row.label ?? row.title, scope);
      const caption = resolveText(row.caption ?? row.note ?? row.summary, scope);
      const frameUrl = resolveText(row.frameUrl ?? row.imageUrl, scope);
      if (startMs === null && !label && !caption) return null;
      return {
        key: `${startMs ?? idx}-${idx}`,
        startMs,
        timeLabel: startMs !== null ? formatBlockTime(startMs) : "",
        label,
        caption,
        frameUrl: frameUrl && isSafeFrameUrl(frameUrl) ? frameUrl : "",
      };
    })
    .filter((f): f is NonNullable<typeof f> => f !== null);

  if (inputCount === 0) return null;

  const stripBody = (
    <div className="min-w-0 space-y-2" data-testid="dawnsight-gen-ui-frame-strip">
      {title ? (
        <p className="flex items-center gap-1.5 text-xs font-semibold text-foreground">
          <Film className="size-3.5 text-primary" aria-hidden />
          <span>{title}</span>
        </p>
      ) : null}
      {inputCount > frames.length ? (
        <p role="status" className="text-xs text-muted-foreground">
          关键帧输入 {inputCount} 项，展示 {frames.length} 项
        </p>
      ) : null}
      <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
        {frames.map((frame) => {
          const interactive = frame.startMs !== null && Boolean(onAction) && !runtime.streaming;
          const content = (
            <>
              {frame.frameUrl ? (
                <div className="overflow-hidden rounded border border-border/60 bg-muted/30">
                  <img
                    src={frame.frameUrl}
                    alt={frame.label || frame.timeLabel || "关键帧"}
                    loading="lazy"
                    className="h-24 w-full object-cover"
                  />
                </div>
              ) : null}
              <div className="flex items-center justify-between gap-1.5">
                {frame.timeLabel ? (
                  <span className="inline-flex items-center gap-1 rounded bg-primary/10 px-1.5 py-0.5 font-mono text-[10px] font-medium text-primary">
                    <Play className="size-2.5" aria-hidden />
                    <span>{frame.timeLabel}</span>
                  </span>
                ) : null}
                {frame.label ? (
                  <span className="min-w-0 flex-1 truncate text-[11px] font-medium text-foreground">
                    {frame.label}
                  </span>
                ) : null}
              </div>
              {frame.caption ? (
                <p className="line-clamp-2 text-[10.5px] leading-snug text-muted-foreground">
                  {frame.caption}
                </p>
              ) : null}
            </>
          );

          return interactive ? (
            <button
              key={frame.key}
              type="button"
              onClick={() =>
                onAction?.({ type: "seek", anchor: { startMs: frame.startMs! } })
              }
              className="flex min-w-0 cursor-pointer flex-col gap-1.5 rounded-lg border border-border bg-card/70 p-2 text-left transition-colors hover:border-primary/50 hover:bg-card focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
            >
              {content}
            </button>
          ) : (
            <div
              key={frame.key}
              className="flex min-w-0 flex-col gap-1.5 rounded-lg border border-border bg-card/70 p-2"
            >
              {content}
            </div>
          );
        })}
      </div>
    </div>
  );

  return spoilerLevel === "none" ? (
    stripBody
  ) : (
    <SpoilerGuard level={spoilerLevel}>{stripBody}</SpoilerGuard>
  );
}

export const DAWNSIGHT_GEN_UI_CATALOG: GenUiCatalog = {
  DawnsightSurface,
  DawnsightHeading,
  DawnsightMarkdown,
  DawnsightSpoilerGuard,
  DawnsightActionRow,
  DawnsightMetaNote,
  VideoMoment,
  FrameStrip,
  Progress: DawnsightProgress,
};

export function DawnsightGenUiProvider({
  actions,
  onAction,
  renderMarkdown,
  children,
}: DawnsightGenUiContextValue & { children: ReactNode }) {
  const ctxValue = useMemo<DawnsightGenUiContextValue>(
    () => ({ actions, onAction, renderMarkdown }),
    [actions, onAction, renderMarkdown],
  );
  return (
    <DawnsightGenUiContext.Provider value={ctxValue}>
      {children}
    </DawnsightGenUiContext.Provider>
  );
}

type BlockProps = DawnsightGenUiContextValue & {
  result: GenUiBlockResult;
};

/** 统一以 `@yitom/chat-ui/gen-ui` `GenUiCard` 渲染 DawnSight 结构化块（无外框、无放大弹层）。 */
export function DawnsightGenUiBlock({
  result,
  actions,
  onAction,
  renderMarkdown,
}: BlockProps) {
  return (
    <DawnsightGenUiProvider
      actions={actions}
      onAction={onAction}
      renderMarkdown={renderMarkdown}
    >
      <GenUiCard
        result={result}
        catalog={DAWNSIGHT_GEN_UI_CATALOG}
        strictComputed
        bare
        zoomable={false}
      />
    </DawnsightGenUiProvider>
  );
}
