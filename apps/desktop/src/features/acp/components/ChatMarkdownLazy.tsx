import { Suspense, lazy, memo, type ReactNode } from "react";

import { cn } from "@dawnsight/ui/utils";

const ChatMarkdownInner = lazy(() =>
  import("./ChatMarkdown").then((module) => ({
    default: module.ChatMarkdown,
  })),
);

type Props = {
  content: string;
  className?: string;
  streaming?: boolean;
  fallback?: ReactNode;
};

/**
 * Shared lazy boundary for the markdown renderer.
 * Both `ChatThread` and `WatchFeedView` go through here so completed messages
 * skip re-renders during streaming and the heavy chunk never lands in initial JS.
 */
export const ChatMarkdownLazy = memo(function ChatMarkdownLazy({
  content,
  className,
  streaming = false,
  fallback,
}: Props) {
  return (
    <Suspense
      fallback={
        fallback ?? (
          <span
            className={cn(
              "whitespace-pre-wrap break-words text-sm leading-5",
              className,
            )}
          >
            {content}
          </span>
        )
      }
    >
      <ChatMarkdownInner
        content={content}
        className={className}
        streaming={streaming}
      />
    </Suspense>
  );
});
