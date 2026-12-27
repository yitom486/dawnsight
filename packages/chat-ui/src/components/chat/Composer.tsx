import {
  forwardRef,
  useEffect,
  useImperativeHandle,
  useRef,
  type ReactNode,
} from "react";
import { ChatComposer, type ChatComposerHandle } from "@yitom/chat-ui";
import { ArrowUp, ListPlus, Loader2, Zap } from "lucide-react";
import { Button } from "@dawnsight/ui/button";

import { previewQueuedText, type QueuedPrompt } from "../../promptQueue";
import type { ChatImageAttachment } from "../../types";
import { ComposerAttachmentStrip } from "./Attachments";

export type AssistantComposerHandle = {
  focusInput: () => void;
};

export type AssistantComposerProps = {
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  disabled?: boolean;
  /** Keep a local draft editable without allowing dispatch or queuing. */
  sendDisabled?: boolean;
  busy?: boolean;
  queue?: QueuedPrompt[];
  onRemoveQueued?: (id: string) => void;
  onClearQueue?: () => void;
  attachments?: ChatImageAttachment[];
  onPasteImages?: (files: File[]) => void;
  onRemoveAttachment?: (id: string) => void;
  onSend: () => void;
  onBargeIn?: () => void;
  onSteer?: () => void;
  steeringPending?: boolean;
  onCancel?: () => void;
  /** App-owned model/permission controls row slot. */
  controls?: ReactNode;
};

const BUSY_PLACEHOLDER = "回复进行中：Enter 排队，Ctrl+Enter 插队发送…";

/**
 * Dawnsight composer wrapper over `@yitom/chat-ui`'s `ChatComposer`.
 * Owns the queue header, pasted-image strip, settle refocus, and 4-way
 * running controls while delegating textarea sizing and IME/Enter gating
 * to `ChatComposer`.
 */
export const AssistantComposer = forwardRef<
  AssistantComposerHandle,
  AssistantComposerProps
>(function AssistantComposer(
  {
    value,
    onChange,
    placeholder = "输入问题…",
    disabled,
    sendDisabled,
    busy,
    queue = [],
    onRemoveQueued,
    onClearQueue,
    attachments = [],
    onPasteImages,
    onRemoveAttachment,
    onSend,
    onBargeIn,
    onSteer,
    steeringPending,
    onCancel,
    controls,
  },
  ref,
) {
  const composerRef = useRef<ChatComposerHandle>(null);

  useImperativeHandle(
    ref,
    () => ({
      focusInput: () => {
        composerRef.current?.focus();
      },
    }),
    [],
  );

  // Refocus the textarea once a busy turn settles back to idle.
  const wasBusyRef = useRef(Boolean(busy));
  useEffect(() => {
    const wasBusy = wasBusyRef.current;
    wasBusyRef.current = Boolean(busy);
    if (wasBusy && !busy && !disabled) {
      composerRef.current?.focus();
    }
  }, [busy, disabled]);

  const hasText = value.trim().length > 0;
  const hasImages = attachments.length > 0;
  const canPrimarySend = !disabled && !sendDisabled && (hasText || hasImages);
  const canEnqueue = canPrimarySend && Boolean(busy);
  const canBargeIn = canEnqueue && Boolean(onBargeIn);

  const queueHeader =
    queue.length > 0 ? (
      <div className="mb-2 rounded-xl border border-border/70 bg-muted/30 px-2.5 py-1.5">
        <div className="mb-1 flex items-center justify-between gap-2">
          <p className="text-[length:var(--text-chat-meta)] text-muted-foreground">
            排队 {queue.length} 条 · 当前回合结束后自动发送
          </p>
          {onClearQueue ? (
            <Button
              variant="ghost"
              size="sm"
              type="button"
              className="h-7 shrink-0 rounded-md px-1 py-0 text-[length:var(--text-chat-meta)] font-normal text-muted-foreground hover:text-foreground"
              onClick={onClearQueue}
            >
              清空
            </Button>
          ) : null}
        </div>
        <ul className="space-y-1">
          {queue.map((item, index) => (
            <li
              key={item.id}
              className="flex items-center gap-2 text-[length:var(--text-chat-meta)] text-foreground"
            >
              <span className="shrink-0 text-muted-foreground">
                {index + 1}.
              </span>
              <span className="min-w-0 flex-1 truncate">
                {item.images && item.images.length > 0
                  ? `图片×${item.images.length} ${previewQueuedText(item.text)}`
                  : previewQueuedText(item.text)}
              </span>
              {onRemoveQueued ? (
                <Button
                  variant="ghost"
                  size="sm"
                  type="button"
                  className="h-7 shrink-0 rounded-md px-1 py-0 text-[length:var(--text-chat-meta)] font-normal text-muted-foreground hover:text-destructive"
                  aria-label="移除排队"
                  onClick={() => onRemoveQueued(item.id)}
                >
                  移除
                </Button>
              ) : null}
            </li>
          ))}
        </ul>
      </div>
    ) : null;

  return (
    <div className="w-full">
      <ChatComposer
        ref={composerRef}
        value={value}
        onValueChange={onChange}
        disabled={disabled}
        running={Boolean(busy)}
        hasAttachments={hasImages}
        placeholder={placeholder}
        runningPlaceholder={BUSY_PLACEHOLDER}
        headerSlot={queueHeader}
        attachmentsSlot={
          <ComposerAttachmentStrip
            attachments={attachments}
            onRemoveAttachment={onRemoveAttachment}
          />
        }
        onPasteFiles={(files) => {
          const images = files.filter((file) =>
            file.type.startsWith("image/"),
          );
          if (images.length === 0 || !onPasteImages) return false;
          onPasteImages(images);
          return true;
        }}
        onSubmit={() => {
          if (!canPrimarySend) return false;
          onSend();
          // Integrator owns draft clearing across idle/queue/barge transitions.
          return false;
        }}
        onModifierEnter={
          canBargeIn
            ? () => {
                onBargeIn?.();
                return false;
              }
            : undefined
        }
        enterBehaviorWhileRunning="submit"
        toolbarStart={
          controls ? (
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-x-1.5 gap-y-1">
              {controls}
            </div>
          ) : null
        }
        hideDefaultSend
        renderActions={() => (
          <>
            {busy ? (
              <Button
                variant="ghost"
                size="sm"
                type="button"
                className="h-8 shrink-0 rounded-md px-2 text-[length:var(--text-chat-meta)] text-muted-foreground hover:text-foreground"
                aria-label="取消当前回合"
                title="取消当前回合（队列保留）"
                onClick={() => onCancel?.()}
              >
                取消
              </Button>
            ) : null}
            {busy && onBargeIn ? (
              <Button
                variant="ghost"
                size="sm"
                type="button"
                className="flex h-8 items-center gap-1 rounded-md border border-border bg-background px-2 text-[length:var(--text-chat-meta)] text-foreground disabled:opacity-50"
                disabled={!canBargeIn}
                aria-label="插队发送"
                title="打断当前回合并优先发送（Ctrl+Enter）"
                onClick={() => onBargeIn()}
              >
                <Zap className="size-3.5" />
                插队
              </Button>
            ) : null}
            {busy && onSteer ? (
              <Button
                variant="ghost"
                size="sm"
                type="button"
                className="h-8 shrink-0 rounded-md border border-border px-2 text-[length:var(--text-chat-meta)] disabled:opacity-50"
                disabled={disabled || sendDisabled || !hasText || hasImages || steeringPending}
                aria-label="纠偏当前回合"
                title="把这段文字发送给当前回合，不打断也不新开回合"
                onClick={onSteer}
              >
                {steeringPending ? "发送中" : "纠偏"}
              </Button>
            ) : null}
            <Button
              variant="default"
              size="icon"
              type="button"
              className="flex h-9 w-9 shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground disabled:opacity-50"
              disabled={!canPrimarySend}
              aria-label={busy ? "加入排队" : "发送"}
              title={busy ? "加入排队（Enter）" : "发送（Enter）"}
              onClick={() => {
                if (canPrimarySend) onSend();
              }}
            >
              {busy ? (
                canEnqueue ? (
                  <ListPlus className="size-4" />
                ) : (
                  <Loader2 className="size-4 animate-spin" />
                )
              ) : (
                <ArrowUp className="size-4" />
              )}
            </Button>
          </>
        )}
      />
    </div>
  );
});
