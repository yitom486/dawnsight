import { createElement, memo, useCallback, useMemo } from "react";
import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { ChatTurn } from "../types";
import {
  ChatThread,
  type ChatBusinessSlots,
} from "@dawnsight/chat-ui/components/assistant-ui/ChatThread";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(() => Promise.resolve(null)),
}));

const mdCounts = new Map<string, number>();

vi.mock("./ChatMarkdownLazy", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./ChatMarkdownLazy")>();
  const CountingLazy = memo(function CountingLazy(props: {
    content: string;
    streaming?: boolean;
  }) {
    mdCounts.set(props.content, (mdCounts.get(props.content) ?? 0) + 1);
    return createElement(actual.ChatMarkdownLazy, props);
  });
  return {
    ...actual,
    ChatMarkdownLazy: CountingLazy,
  };
});

const { ChatMarkdownLazy } = await import("./ChatMarkdownLazy");

function makeDoneTurn(index: number): ChatTurn {
  return {
    id: `done-${index}`,
    userText: `第 ${index} 个问题：这段剧情讲了什么？`,
    answer:
      `这是第 ${index} 个已完成回答，包含中文标点，` +
      `以及一个表格：\n\n| 列 A | 列 B |\n| --- | --- |\n| 甲 | 乙 |\n`,
    status: "done",
    activities: [],
    showActivities: false,
  };
}

function makeStreamingTurn(answer: string): ChatTurn {
  return {
    id: "live",
    userText: "正在问的那个问题",
    answer,
    status: "streaming",
    activities: [],
    showActivities: true,
  };
}

const PIECES = Array.from(
  { length: 200 },
  (_, i) =>
    i === 50
      ? "\n\n```text\n未闭合的代码块开始"
      : `这是第${i}片，含中文逗号，`,
);

describe("chat streaming rerender baseline", () => {
  beforeEach(() => {
    mdCounts.clear();
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it(
    "memoized ChatMarkdownLazy + ChatThread: mounted done turns skip rerenders across 200 increments",
    { timeout: 60_000 },
    () => {
      const doneTurns = Array.from({ length: 100 }, (_, index) =>
        makeDoneTurn(index),
      );
      let liveAnswer = "开头。";

      function Harness({ answer }: { answer: string }) {
        const onAssistantAction = useCallback(() => {}, []);
        const slots = useMemo<ChatBusinessSlots>(
          () => ({
            onAssistantAction,
            renderMarkdown: (markdown, opts) => (
              <ChatMarkdownLazy content={markdown} streaming={opts?.streaming} />
            ),
          }),
          [onAssistantAction],
        );
        return (
          <ChatThread
            turns={[...doneTurns, makeStreamingTurn(answer)]}
            initialScroll={{
              scrollTop: 99_999,
              pinned: false,
              windowStart: 0,
              windowCount: 250,
            }}
            components={slots}
          />
        );
      }

      const rendered = render(<Harness answer={liveAnswer} />);
      for (const piece of PIECES) {
        liveAnswer += piece;
        rendered.rerender(<Harness answer={liveAnswer} />);
      }

      expect(screen.getByText(/这是第199片/)).toBeInTheDocument();

      const oldCounts = doneTurns.map(
        (turn) => mdCounts.get(turn.answer) ?? 0,
      );
      const maxOld = Math.max(...oldCounts);
      expect(maxOld).toBeLessThanOrEqual(2);
    },
  );
});
