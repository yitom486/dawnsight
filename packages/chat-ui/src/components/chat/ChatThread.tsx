import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
  type ReactNode,
  type Ref,
} from "react";
import {
  ChatMessageList,
  type ChatMarkdownRenderProps,
  type ChatMarkdownTheme,
  type ChatMessageListHandle,
  type ChatScrollSnapshot,
  type InlineGenUiRenderProps,
} from "@yitom/chat-ui";
import { GenUiCard } from "@yitom/chat-ui/gen-ui";
import { GenUiSource } from "@yitom/genui-react";
import { stripInlineGenUiForCopy, type ChatMessage } from "@yitom/chat-core";
import { cn } from "@dawnsight/ui";

import { formatSpend } from "../../spend";
import { waitingLabel } from "../../activityStatus";
import {
  looksLikeStructuredJson,
  parseAssistantBlocksText,
  type AssistantAction,
} from "../../assistantBlocks";
import { blocksToPlainText } from "../../assistantBlocksText";
import type { ChatPresentationMode } from "../../presentationPolicy";
import {
  turnIdFromMessageId,
  turnsToChatMessages,
  type ChatNotice,
} from "../../toChatMessages";
import type { ChatTurn } from "../../types";
import {
  DAWNSIGHT_GEN_UI_CATALOG,
  DawnsightGenUiProvider,
  parseTimestampMs,
} from "../genUiCatalog";
import { RichBlockRenderer } from "../RichBlockRenderer";
import { LoadingStateView, ThoughtTraceView } from "./ToolViews";

export type { ChatMessageListHandle, ChatScrollSnapshot };

/**
 * Integrator-owned business slots rendered inside `@yitom/chat-ui`'s
 * `ChatMessageList`. Keep callbacks memoized so completed turns skip
 * re-renders during active token streaming.
 */
export type ChatBusinessSlots = {
  /** Look up a turn directly by a `ChatMessage.id` (`@yitom/chat-session` native path). */
  resolveMessageTurn?: (messageId: string) => ChatTurn | undefined;
  /** Look up a turn by its stable id (fallback when not in current `turns`). */
  resolveTurn?: (turnId: string) => ChatTurn | undefined;
  /** Render markdown via the host's lazy markdown boundary. */
  renderMarkdown?: (
    markdown: string,
    opts?: { streaming?: boolean },
  ) => ReactNode;
  /** Business actions from assistant-block cards (seek / save-note / ask). */
  onAssistantAction?: (action: AssistantAction) => void;
  onTurnAction?: (action: AssistantAction, source?: ChatTurn) => void;
  /** Annotation proposal UI (app owns workspace + card). */
  renderAnnotationProposal?: (turn: ChatTurn) => ReactNode;
  /** Anchor chip for the frozen question anchor of a user turn. */
  renderAnchorChip?: (anchorMs: number, turn: ChatTurn) => ReactNode;
  /** Custom rich structured answer renderer (e.g. ChapterEvidenceCard). */
  renderStructuredAnswer?: (turn: ChatTurn, text: string) => ReactNode;
  /** Extra footer controls for a done turn (e.g. SaveAnswerNote). */
  renderMessageFooterExtra?: (turn: ChatTurn) => ReactNode;
  /** Normalize the raw answer before block parsing, display, or copy. */
  normalizeAnswer?: (turn: ChatTurn) => string | { literalJson: string };
};

export type ChatThreadProps = {
  /** Native `@yitom/chat-session` feed messages (skips `turnsToChatMessages` projection). */
  messages?: ChatMessage[];
  streamingSpend?: ChatTurn["spend"];
  /** Legacy turn array path (still used by standalone component tests). */
  turns?: readonly ChatTurn[];
  threadId?: string;
  prompting?: boolean;
  notices?: readonly ChatNotice[];
  presentationMode?: ChatPresentationMode;
  listRef?: Ref<ChatMessageListHandle>;
  /** Populated with the inner `[data-testid="chat-viewport"]` scroll node. */
  viewportRef?: MutableRefObject<HTMLDivElement | null>;
  initialScroll?: ChatScrollSnapshot | null;
  onScrollSnapshot?: (threadId: string, snapshot: ChatScrollSnapshot) => void;
  composer?: ReactNode;
  welcome?: ReactNode;
  sessionBanner?: ReactNode;
  components?: ChatBusinessSlots;
  className?: string;
  theme?: ChatMarkdownTheme;
};

function resolveDocumentTheme(): ChatMarkdownTheme {
  if (typeof document === "undefined") return "dark";
  return document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

function useDocumentTheme(override?: ChatMarkdownTheme): ChatMarkdownTheme {
  const [docTheme, setDocTheme] = useState<ChatMarkdownTheme>(resolveDocumentTheme);
  useEffect(() => {
    if (override) return;
    if (typeof document === "undefined" || typeof MutationObserver === "undefined") return;
    const root = document.documentElement;
    const sync = () => setDocTheme(resolveDocumentTheme());
    const observer = new MutationObserver(sync);
    observer.observe(root, { attributes: true, attributeFilter: ["data-theme", "class"] });
    return () => observer.disconnect();
  }, [override]);
  return override ?? docTheme;
}

/**
 * Conversation viewport backed by `@yitom/chat-ui`'s `ChatMessageList` with a
 * fixed composer dock underneath. All message list chrome, activity grouping,
 * history paging, stick-to-bottom scrolling, and copy controls live in
 * `@yitom/chat-ui`.
 */
export const ChatThread = memo(function ChatThread({
  messages: nativeMessages,
  streamingSpend,
  turns,
  threadId = "default",
  prompting,
  notices,
  presentationMode,
  listRef,
  viewportRef,
  initialScroll,
  onScrollSnapshot,
  composer,
  welcome,
  sessionBanner,
  components,
  className,
  theme: themeOverride,
}: ChatThreadProps) {
  const rootRef = useRef<HTMLDivElement | null>(null);
  const theme = useDocumentTheme(themeOverride);
  const isPrompting =
    prompting ??
    (nativeMessages
      ? nativeMessages.some((msg) => Boolean(msg.streaming))
      : (turns ?? []).some((turn) => turn.status === "streaming"));

  const messages = useMemo(
    () =>
      nativeMessages
        ? nativeMessages
        : turnsToChatMessages(turns ?? [], { notices, presentationMode }),
    [nativeMessages, turns, notices, presentationMode],
  );

  const turnById = useMemo(
    () => new Map((turns ?? []).map((turn) => [turn.id, turn])),
    [turns],
  );
  const turnByIdRef = useRef<Map<string, ChatTurn>>(turnById);
  turnByIdRef.current = turnById;

  const resolveMessageTurn = components?.resolveMessageTurn;
  const resolveMessageTurnRef = useRef(resolveMessageTurn);
  resolveMessageTurnRef.current = resolveMessageTurn;
  const resolveTurn = components?.resolveTurn;
  const resolveTurnRef = useRef(resolveTurn);
  resolveTurnRef.current = resolveTurn;
  const hostMarkdown = components?.renderMarkdown;
  const normalizeAnswer = components?.normalizeAnswer;
  const renderStructuredAnswer = components?.renderStructuredAnswer;
  const legacyAction = components?.onAssistantAction;
  const onAssistantAction = useMemo(() => components?.onTurnAction ??
    (legacyAction ? (action: AssistantAction) => legacyAction(action) : undefined),
    [components?.onTurnAction, legacyAction]);
  const renderAnchorChip = components?.renderAnchorChip;
  const renderAnnotationProposal = components?.renderAnnotationProposal;
  const renderMessageFooterExtra = components?.renderMessageFooterExtra;

  const findTurnByMessageId = useCallback(
    (messageId: string): ChatTurn | undefined => {
      const direct = resolveMessageTurnRef.current?.(messageId);
      if (direct) return direct;
      const turnId = turnIdFromMessageId(messageId);
      if (!turnId) return undefined;
      return turnByIdRef.current.get(turnId) ?? resolveTurnRef.current?.(turnId);
    },
    [],
  );

  // One turn can stream multiple ordered `role: "agent"` segments separated by
  // tool/thought/plan messages. Turn-level projections (final shortcut answer
  // normalization, structured cards, annotation proposals, save-note footer)
  // belong strictly to the turn's latest agent message; earlier segments render
  // and copy only their own `message.text`.
  const primaryAgentMessageIdByTurnId = useMemo(() => {
    const map = new Map<string, string>();
    for (const msg of messages) {
      if (msg.role !== "agent") continue;
      const turn = findTurnByMessageId(msg.id);
      if (turn) {
        map.set(turn.id, msg.id);
      }
    }
    return map;
  }, [messages, turns, findTurnByMessageId]);

  const isPrimaryAgentMessage = useCallback(
    (message: ChatMessage, turn: ChatTurn): boolean => {
      const primaryId = primaryAgentMessageIdByTurnId.get(turn.id);
      return !primaryId || primaryId === message.id;
    },
    [primaryAgentMessageIdByTurnId],
  );

  // Keep external `viewportRef` synced to `@yitom/chat-ui`'s internal
  // `[data-testid="chat-viewport"]` element so history scroll-to-top works.
  useLayoutEffect(() => {
    if (!viewportRef) return;
    const viewport =
      rootRef.current?.querySelector<HTMLDivElement>('[data-testid="chat-viewport"]') ??
      null;
    viewportRef.current = viewport;
    return () => {
      viewportRef.current = null;
    };
  }, [viewportRef, threadId, messages.length]);

  const renderMarkdown = useMemo(() => {
    if (!hostMarkdown) return undefined;
    return (props: ChatMarkdownRenderProps) =>
      hostMarkdown(props.text, { streaming: props.streaming });
  }, [hostMarkdown]);

  // Earlier segments have their own text. Apply the same payload checks to
  // those segments without projecting the final answer into every bubble.
  const messageText = useCallback(
    (message: ChatMessage, turn: ChatTurn, primary: boolean) => {
      if (!normalizeAnswer) return message.text;
      if (primary) return turn.status === "streaming" ? message.text : normalizeAnswer(turn);
      if (message.streaming || !looksLikeStructuredJson(message.text)) return message.text;
      return normalizeAnswer({ ...turn, status: "done", answer: message.text });
    },
    [normalizeAnswer],
  );

  const renderAssistantBody = useCallback(
    (message: ChatMessage): ReactNode | undefined => {
      const turn = findTurnByMessageId(message.id);
      if (!turn) return undefined;

      const isPrimary = isPrimaryAgentMessage(message, turn);
      const isRunning = isPrimary ? turn.status === "streaming" : Boolean(message.streaming);
      const isError = isPrimary && turn.status === "error";
      const sourceText = messageText(message, turn, isPrimary);
      if (typeof sourceText !== "string") {
        return (
          <pre className="whitespace-pre-wrap break-words">
            <code>{sourceText.literalJson}</code>
          </pre>
        );
      }
      if (!isPrimary && !sourceText.trim()) return <></>;

      if (isError) {
        return (
          <div className="space-y-1">
            <div className="w-full min-w-0 whitespace-pre-wrap break-words rounded-lg bg-destructive/10 px-3 py-2 text-[length:var(--text-chat-body)] leading-[var(--text-chat-body--line-height)] text-destructive">
              {sourceText}
            </div>
            {turn.errorHint ? (
              <p className="text-[length:var(--text-chat-meta)] leading-[var(--text-chat-meta--line-height)] text-muted-foreground">
                {turn.errorHint}
              </p>
            ) : null}
          </div>
        );
      }

      if (isPrimary && turn.status === "done" && renderStructuredAnswer) {
        const structuredNode = renderStructuredAnswer(turn, sourceText);
        if (structuredNode) return structuredNode;
      }

      // Wait for a complete code fence before allowing the host to classify it.
      const pendingExample = isRunning && !turn.shortcutTaskId && /^```json\s/i.test(sourceText.trimStart());
      const structured = sourceText && !pendingExample
        ? parseAssistantBlocksText(sourceText, { streaming: isRunning })
        : null;
      const richBlocks = structured?.blocks ?? [];
      if (richBlocks.length > 0) {
        return (
          <RichBlockRenderer
            blocks={richBlocks}
            onAction={onAssistantAction && ((action) => onAssistantAction(action, turn))}
            renderMarkdown={(markdown, opts) =>
              hostMarkdown ? (
                hostMarkdown(markdown, {
                  streaming: opts?.streaming ?? isRunning,
                })
              ) : (
                <span className="whitespace-pre-wrap break-words">{markdown}</span>
              )
            }
          />
        );
      }

      if (looksLikeStructuredJson(sourceText)) {
        return (
          <p className="text-[length:var(--text-chat-body)] text-muted-foreground">
            {isRunning ? "正在整理结构化结果…" : "该结构化结果暂时无法展示，请稍后重试。"}
          </p>
        );
      }

      if (!sourceText.trim()) {
        return isRunning ? (
          <LoadingStateView label={waitingLabel(turn.activities)} />
        ) : (
          <></>
        );
      }

      if (sourceText !== message.text) {
        return hostMarkdown ? (
          hostMarkdown(sourceText, { streaming: isRunning })
        ) : (
          <span className="whitespace-pre-wrap break-words">{sourceText}</span>
        );
      }

      return undefined;
    },
    [
      findTurnByMessageId,
      isPrimaryAgentMessage,
      messageText,
      renderStructuredAnswer,
      onAssistantAction,
      hostMarkdown,
    ],
  );

  const getCopyText = useCallback(
    (message: ChatMessage): string => {
      const turn = findTurnByMessageId(message.id);
      if (!turn) return message.text;
      if (turn.status === "error" || turn.status === "streaming") return "";
      const isPrimary = isPrimaryAgentMessage(message, turn);
      const sourceText = messageText(message, turn, isPrimary);
      if (typeof sourceText !== "string") return sourceText.literalJson;
      if (!sourceText.trim()) return "";
      const structured = parseAssistantBlocksText(sourceText, { streaming: false });
      const richBlocks = structured?.blocks ?? [];
      if (richBlocks.length) return blocksToPlainText(richBlocks);
      if (looksLikeStructuredJson(sourceText)) return "";
      return stripInlineGenUiForCopy(sourceText);
    },
    [findTurnByMessageId, isPrimaryAgentMessage, messageText],
  );

  const handleInlineGenUiAction = useCallback(
    (source: ChatTurn | undefined, action: string, payload?: Record<string, unknown>) => {
      if (!onAssistantAction) return;
      const dispatch = (value: AssistantAction) => onAssistantAction(value, source);
      if (action === "seek") {
        const startMs = parseTimestampMs(
          payload?.startMs ?? payload?.positionMs ?? payload?.time,
          payload?.startSec,
        );
        if (startMs !== null) {
          const endMs = parseTimestampMs(payload?.endMs, payload?.endSec);
          dispatch({
            type: "seek",
            anchor: {
              startMs,
              ...(endMs !== null && endMs > startMs ? { endMs } : {}),
            },
          });
        }
        return;
      }
      if (action === "save-note") {
        const content =
          typeof payload?.content === "string" ? payload.content.trim() : "";
        const startMs = parseTimestampMs(
          payload?.startMs ?? payload?.positionMs ?? payload?.time,
          payload?.startSec,
        );
        if (content && startMs !== null) {
          dispatch({
            type: "save-note",
            anchor: { startMs },
            content,
          });
        }
        return;
      }
      if (action === "ask") {
        const prompt =
          typeof payload?.prompt === "string" ? payload.prompt.trim() : "";
        if (prompt) {
          const startMs = parseTimestampMs(
            payload?.startMs ?? payload?.positionMs ?? payload?.time,
            payload?.startSec,
          );
          dispatch({
            type: "ask",
            ...(startMs !== null ? { anchor: { startMs } } : {}),
            prompt,
          });
        }
      }
    },
    [onAssistantAction],
  );

  const renderInlineGenUi = useCallback(
    (props: InlineGenUiRenderProps) => {
      // @yitom/chat-ui card ids include the originating message and byte offset.
      const message = /^inline-gen-ui-(.+)-\d+$/.exec(props.cardId);
      const source = message ? findTurnByMessageId(message[1]) : undefined;
      return (
        <DawnsightGenUiProvider
          onAction={onAssistantAction && ((action) => onAssistantAction(action, source))}
          renderMarkdown={
            hostMarkdown
              ? (markdown) => hostMarkdown(markdown, { streaming: props.streaming })
              : undefined
          }
        >
          <GenUiSource
            cardId={props.cardId}
            raw={props.raw}
            closed={props.closed}
            patches={props.patches}
            autoRepair
          >
            {(result) => (
              <GenUiCard
                result={result}
                threadId={props.threadId}
                streaming={!props.closed && props.streaming}
                prompting={props.prompting}
                onSubmit={props.onSubmit}
                catalog={DAWNSIGHT_GEN_UI_CATALOG}
                chrome={result.chrome ?? "minimal"}
                zoomable={false}
                strictComputed
                onAction={(action, payload) => handleInlineGenUiAction(source, action, payload)}
              />
            )}
          </GenUiSource>
        </DawnsightGenUiProvider>
      );
    },
    [findTurnByMessageId, handleInlineGenUiAction, hostMarkdown, onAssistantAction],
  );

  const renderMessageExtras = useCallback(
    (message: ChatMessage): ReactNode => {
      const turn = findTurnByMessageId(message.id);
      if (!turn) return null;
      if (message.role === "user") {
        return turn.anchorMs != null ? (renderAnchorChip?.(turn.anchorMs, turn) ?? null) : null;
      }
      if (message.role === "agent") {
        if (!isPrimaryAgentMessage(message, turn)) return null;
        if (turn.annotationProposalSaved) {
          return (
            <div className="mt-2 rounded-lg border border-success/30 bg-success/10 px-3 py-2 text-[length:var(--text-chat-meta)] leading-[var(--text-chat-meta--line-height)] text-success-foreground">
              批注已写入笔记库
            </div>
          );
        }
        if (turn.annotationProposal && renderAnnotationProposal) {
          return renderAnnotationProposal(turn);
        }
      }
      return null;
    },
    [
      findTurnByMessageId,
      isPrimaryAgentMessage,
      renderAnchorChip,
      renderAnnotationProposal,
    ],
  );

  const renderMessageFooter = useCallback(
    (message: ChatMessage): ReactNode => {
      if (message.role !== "agent") return null;
      const turn = findTurnByMessageId(message.id);
      if (
        !turn ||
        !isPrimaryAgentMessage(message, turn) ||
        turn.status !== "done" ||
        !turn.answer.trim()
      ) {
        return null;
      }
      const usage = formatSpend(turn.spend);
      const extra = renderMessageFooterExtra?.(turn);
      if (!usage) return extra ?? null;
      return (
        <>
          <p className="text-xs leading-relaxed text-muted-foreground">{usage}</p>
          {extra}
        </>
      );
    },
    [findTurnByMessageId, isPrimaryAgentMessage, renderMessageFooterExtra],
  );

  const renderPlanCard = useCallback(
    (message: ChatMessage): ReactNode => (
      <ThoughtTraceView
        title={message.toolTitle ?? "处理计划"}
        text={message.text}
        live={Boolean(message.streaming)}
      />
    ),
    [],
  );

  return (
    <div
      ref={rootRef}
      data-slot="dawnsight-chat-thread"
      className={cn("flex min-h-0 flex-1 flex-col overflow-hidden", className)}
    >
      {sessionBanner ? <div className="shrink-0">{sessionBanner}</div> : null}

      <ChatMessageList
        ref={listRef}
        messages={messages}
        threadId={threadId}
        prompting={isPrompting}
        usageText={isPrompting && streamingSpend ? formatSpend(streamingSpend, true) : undefined}
        theme={theme}
        initialScroll={initialScroll}
        onScrollSnapshot={onScrollSnapshot}
        emptyState={welcome}
        renderMarkdown={renderMarkdown}
        renderAssistantBody={renderAssistantBody}
        renderInlineGenUi={renderInlineGenUi}
        getCopyText={getCopyText}
        renderMessageExtras={renderMessageExtras}
        renderMessageFooter={renderMessageFooter}
        renderPlanCard={renderPlanCard}
      />

      {composer ? (
        <div
          data-slot="dawnsight-chat-composer"
          className="max-h-[65%] shrink-0 overflow-y-auto px-3 pb-3 pt-1 @max-[340px]/chat-dock:max-h-[80%] @max-[340px]/chat-dock:px-0"
        >
          <div className="mx-auto w-full max-w-[52rem]">{composer}</div>
        </div>
      ) : null}
    </div>
  );
});
