import { cn } from "@dawnsight/ui";
import {
  DEFAULT_GEN_UI_CATALOG,
  GenUiCard,
  type GenUiCatalog,
  type GenUiComponentProps,
} from "@yitom/chat-ui/gen-ui";
import {
  Bookmark,
  Check,
  CircleAlert,
  CircleDot,
  Clock3,
  HelpCircle,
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
import type { GenUiBlockResult } from "./assistantBlocksToGenUi";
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

export const DAWNSIGHT_GEN_UI_CATALOG: GenUiCatalog = {
  DawnsightSurface,
  DawnsightHeading,
  DawnsightMarkdown,
  DawnsightSpoilerGuard,
  DawnsightActionRow,
  DawnsightMetaNote,
  Progress: DawnsightProgress,
};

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
  const ctxValue = useMemo<DawnsightGenUiContextValue>(
    () => ({ actions, onAction, renderMarkdown }),
    [actions, onAction, renderMarkdown],
  );

  return (
    <DawnsightGenUiContext.Provider value={ctxValue}>
      <GenUiCard
        result={result}
        catalog={DAWNSIGHT_GEN_UI_CATALOG}
        bare
        zoomable={false}
      />
    </DawnsightGenUiContext.Provider>
  );
}
