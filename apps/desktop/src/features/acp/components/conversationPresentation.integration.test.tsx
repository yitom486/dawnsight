import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";

import { applyAcpEventToTurn, createTurn } from "@dawnsight/chat-ui/chatTurns";
import type { ChatPresentationMode } from "@dawnsight/chat-ui/presentationPolicy";
import {
  ChatThread,
  type ChatBusinessSlots,
} from "@dawnsight/chat-ui/components/chat/ChatThread";

import type { LoadedTranscriptEvent } from "../api";
import { mapLoadedTranscript } from "../conversationTranscript";
import { normalizeChatAnswer } from "../shortcutOutput";
import type { ChatTurn } from "../types";
import { ChatMarkdownLazy } from "./ChatMarkdownLazy";

const DESKTOP_SLOTS: ChatBusinessSlots = {
  renderMarkdown: (markdown, opts) => (
    <ChatMarkdownLazy content={markdown} streaming={opts?.streaming} />
  ),
  normalizeAnswer: normalizeChatAnswer,
};

function renderTurn(turn: ChatTurn, presentationMode: ChatPresentationMode = "release") {
  return render(
    <ChatThread
      turns={[turn]}
      presentationMode={presentationMode}
      components={DESKTOP_SLOTS}
    />,
  );
}

afterEach(cleanup);

// 预热 React.lazy 的 ChatMarkdown 分包。
beforeAll(async () => {
  await import("./ChatMarkdown");
});

describe("conversation presentation integration", () => {
  it("preserves explicitly requested JSON data across history restoration", () => {
    const json = '[{"title":"初遇","time":"[03:12]"}]';
    const [turn] = mapLoadedTranscript([
      { role: "user", text: "请输出 json" },
      { role: "agent", text: "```json\n" + json + "\n```" },
    ]);
    const { container } = renderTurn(turn!);
    expect(container.querySelector("pre code")?.textContent).toBe(json);
    expect(container.querySelector("[data-rich-blocks]")).toBeNull();
  });

  it("projects an original-shaped restored transcript into a safe rich card", async () => {
    const originalReplay: LoadedTranscriptEvent[] = [
      {
        role: "user",
        text: [
          "台词上下文窗口建议：当前播放点前后各 30 秒；读取当前台词时优先使用该范围。",
          "请梳理目前剧情。",
        ].join("\n"),
      },
      { role: "agent", text: "Designing JSON schema for plot summary" },
      { role: "tool", text: "dawnsight_get_transcript_window { path: 'D:/private.mkv' }" },
      { role: "agent", text: "Confirming timestamp boundaries for summary" },
      {
        role: "agent",
        text: JSON.stringify({
          version: "plot_summary.v1",
          scope: { label: "截至当前播放位置" },
          summary: "两位主角在争执后重新确认了彼此的心意。",
          evidence: [
            { source: "transcript_window", text: "字幕提到两人决定一起回去。" },
          ],
        }),
      },
    ];

    const [turn] = mapLoadedTranscript(originalReplay);
    expect(turn?.shortcutTaskId).toBe("plot_summary");
    expect(turn?.activities).toEqual([]);

    renderTurn(turn!, "release");

    expect(
      await screen.findByRole("heading", { name: "剧情梳理" }),
    ).toBeInTheDocument();
    expect(
      screen.getByText("两位主角在争执后重新确认了彼此的心意。"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/plot_summary\.v1/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Designing JSON schema/)).not.toBeInTheDocument();
    expect(screen.queryByText(/Confirming timestamp/)).not.toBeInTheDocument();
    expect(screen.queryByText(/dawnsight_get_transcript_window/)).not.toBeInTheDocument();
    expect(screen.queryByText(/台词上下文窗口建议/)).not.toBeInTheDocument();
  });

  it("keeps development diagnostics separate and release status business-facing", () => {
    const sequence = { n: 0 };
    let turn = createTurn(sequence, "这段在讲什么？");
    turn = applyAcpEventToTurn(
      turn,
      { type: "agentThought", text: "Planning with C:\\private\\prompt.md" },
      "verbose",
    );
    turn = applyAcpEventToTurn(
      turn,
      { type: "plan", text: "Read transcript then return JSON" },
      "verbose",
    );
    turn = applyAcpEventToTurn(
      turn,
      {
        type: "toolCall",
        toolCallId: "call-1",
        title: "dawnsight_get_transcript_window",
        status: "running",
        detail: '{"path":"C:\\\\private\\\\video.mkv","stderr":"no"}',
      },
      "verbose",
    );

    const development = renderTurn(turn, "development");
    expect(
      screen.getAllByText(/工具：dawnsight_get_transcript_window/).length,
    ).toBeGreaterThan(0);
    expect(screen.queryByText(/private\\\\video|prompt\.md|stderr/)).not.toBeInTheDocument();
    development.unmount();

    const release = renderTurn(turn, "release");
    expect(screen.getAllByText(/正在读取该段台词/).length).toBeGreaterThan(0);
    expect(screen.queryByText(/dawnsight_get_transcript_window/)).not.toBeInTheDocument();
    expect(screen.queryByText(/private\\\\video|prompt\.md|stderr/)).not.toBeInTheDocument();
    release.unmount();

    const done = applyAcpEventToTurn(
      turn,
      { type: "finished", text: "最终回答只保留这句话。" },
      "verbose",
    );
    const completedRelease = renderTurn(done, "release");
    expect(screen.getByText("最终回答只保留这句话。")).toBeInTheDocument();
    expect(screen.queryByText("正在读取该段台词")).not.toBeInTheDocument();
    expect(screen.queryByText(/dawnsight_get_transcript_window/)).not.toBeInTheDocument();
    completedRelease.unmount();

    renderTurn(done, "development");
    expect(screen.getByText("最终回答只保留这句话。")).toBeInTheDocument();
    expect(screen.getByText(/工作记录 · 工具调用 1/)).toBeInTheDocument();
  });

  it("retains already-visible safe prose through the real toolCall reducer", async () => {
    let turn = createTurn({ n: 0 }, "解释这一段");
    turn = applyAcpEventToTurn(
      turn,
      { type: "agentMessage", text: "这段双方已经达成共识。" },
      "minimal",
    );
    const view = renderTurn(turn, "release");
    expect(
      await screen.findByText((_, element) =>
        element?.tagName === "P" && element.textContent === "这段双方已经达成共识。",
      ),
    ).toBeInTheDocument();
    turn = applyAcpEventToTurn(
      turn,
      {
        type: "toolCall",
        toolCallId: "a",
        title: "dawnsight_get_transcript_window",
        status: "running",
      },
      "minimal",
    );
    view.rerender(
      <ChatThread turns={[turn]} presentationMode="release" components={DESKTOP_SLOTS} />,
    );
    expect(view.container.querySelector(".chat-markdown")).toHaveTextContent("这段双方已经达成共识。");
    turn = applyAcpEventToTurn(
      turn,
      { type: "agentMessage", text: "正在整理台词细节。" },
      "minimal",
    );
    view.rerender(
      <ChatThread turns={[turn]} presentationMode="release" components={DESKTOP_SLOTS} />,
    );
    expect(view.container.querySelector(".chat-markdown")).toHaveTextContent("这段双方已经达成共识。");
    view.unmount();
  });

  it("retains an honest expandable process summary after release completion", async () => {
    let turn = createTurn({ n: 0 }, "这段在讲什么？");
    turn = applyAcpEventToTurn(
      turn,
      {
        type: "toolCall",
        toolCallId: "call-1",
        title: "dawnsight_get_transcript_window",
        status: "running",
      },
      "verbose",
    );
    turn = applyAcpEventToTurn(
      turn,
      { type: "toolCallUpdate", toolCallId: "call-1", status: "completed" },
      "verbose",
    );
    turn = applyAcpEventToTurn(
      turn,
      { type: "finished", text: "最终回答。" },
      "verbose",
    );

    const completed = renderTurn(turn, "release");
    const trigger = screen.getByText(/工作记录 · 工具调用 1/);
    expect(trigger).toBeInTheDocument();
    expect(screen.queryByText("已读取该段台词")).not.toBeInTheDocument();
    fireEvent.click(trigger.closest("button") as Element);
    expect(await screen.findByText("已读取该段台词")).toBeInTheDocument();
    expect(screen.queryByText(/dawnsight_get_transcript_window/)).not.toBeInTheDocument();
    completed.unmount();

    let bare = createTurn({ n: 0 }, "旧问题");
    bare = applyAcpEventToTurn(
      bare,
      { type: "finished", text: "旧回答。" },
      "verbose",
    );
    renderTurn(bare, "release");
    expect(screen.queryByText(/工作记录/)).not.toBeInTheDocument();
  });

  it("labels cancelled and failed tools distinctly in release mode", () => {
    let turn = createTurn({ n: 0 }, "这段在讲什么？");
    turn = applyAcpEventToTurn(
      turn,
      {
        type: "toolCall",
        toolCallId: "call-1",
        title: "dawnsight_get_transcript_window",
        status: "running",
      },
      "verbose",
    );
    turn = applyAcpEventToTurn(
      turn,
      { type: "toolCallUpdate", toolCallId: "call-1", status: "cancelled" },
      "verbose",
    );
    const cancelled = renderTurn(turn, "release");
    expect(screen.getByText("已取消读取该段台词")).toBeInTheDocument();
    expect(screen.queryByText("正在读取该段台词")).not.toBeInTheDocument();
    expect(screen.getByText("已取消")).toBeInTheDocument();
    expect(cancelled.container.querySelector(".text-destructive")).toBeNull();
    cancelled.unmount();

    let failed = createTurn({ n: 0 }, "这段在讲什么？");
    failed = applyAcpEventToTurn(
      failed,
      {
        type: "toolCall",
        toolCallId: "call-2",
        title: "dawnsight_get_transcript_window",
        status: "running",
      },
      "verbose",
    );
    failed = applyAcpEventToTurn(
      failed,
      { type: "toolCallUpdate", toolCallId: "call-2", status: "failed" },
      "verbose",
    );
    const blockingFailed = renderTurn(failed, "release");
    expect(screen.getByText("未能读取该段台词")).toBeInTheDocument();
    expect(screen.getByText("失败")).toBeInTheDocument();
    expect(screen.queryByText(/已完成/)).not.toBeInTheDocument();
    blockingFailed.unmount();

    failed = applyAcpEventToTurn(
      failed,
      { type: "finished", text: "换个方式回答。" },
      "verbose",
    );
    renderTurn(failed, "release");
    expect(screen.getByText("换个方式回答。")).toBeInTheDocument();
    expect(screen.getByText(/未完成 1/)).toBeInTheDocument();
    fireEvent.click(screen.getByText(/工作记录 · 工具调用 1/).closest("button")!);
    expect(screen.getByText("未能读取该段台词")).toBeInTheDocument();
    expect(screen.getByText("未完成")).toBeInTheDocument();
    expect(screen.queryByText(/已完成/)).not.toBeInTheDocument();
  });

  it("distinguishes running, pending and unknown tool states in release titles", () => {
    const turnWith = (status?: string) => {
      let turn = createTurn({ n: 0 }, "这段在讲什么？");
      turn = applyAcpEventToTurn(
        turn,
        {
          type: "toolCall",
          toolCallId: "call-x",
          title: "dawnsight_get_transcript_window",
          status: "running",
        },
        "verbose",
      );
      if (status !== "running") {
        turn = applyAcpEventToTurn(
          turn,
          { type: "toolCallUpdate", toolCallId: "call-x", status },
          "verbose",
        );
      }
      return turn;
    };

    const running = renderTurn(turnWith("running"), "release");
    expect(screen.getByText("正在读取该段台词")).toBeInTheDocument();
    running.unmount();

    const pending = renderTurn(turnWith("pending"), "release");
    expect(screen.getByText("等待读取该段台词")).toBeInTheDocument();
    expect(screen.queryByText("正在读取该段台词")).not.toBeInTheDocument();
    pending.unmount();

    const unknown = renderTurn(turnWith("weird-status"), "release");
    expect(screen.getByText("读取该段台词（状态未知）")).toBeInTheDocument();
    expect(screen.queryByText("正在读取该段台词")).not.toBeInTheDocument();
    unknown.unmount();
  });

  it("copies the visible rich answer rather than its internal JSON contract", async () => {
    const writeText = vi.fn(async (_text: string) => {});
    const restoreClipboard = mockClipboard(writeText);
    try {
      let turn = createTurn({ n: 0 }, "总结");
      turn = {
        ...turn,
        status: "done",
        answer: JSON.stringify({
          blocks: [
            {
              id: "narrative-a",
              kind: "narrative",
              markdown: "这是用户看到的结论。",
            },
          ],
        }),
      };
      renderTurn(turn, "release");
      expect(await screen.findByText("这是用户看到的结论。")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "复制回答原文" }));
      await waitFor(() => {
        expect(writeText).toHaveBeenCalledTimes(1);
      });
      expect(writeText.mock.calls[0]?.[0]).toBe("这是用户看到的结论。");
    } finally {
      restoreClipboard();
    }
  });

  it("offers a copy action on plain done turns and handles clipboard denial safely", async () => {
    const writeText = vi.fn(async (_text: string) => {
      throw new Error("denied");
    });
    const restoreClipboard = mockClipboard(writeText);
    try {
      let turn = createTurn({ n: 0 }, "复制我");
      turn = applyAcpEventToTurn(
        turn,
        { type: "finished", text: "可复制的回答。" },
        "verbose",
      );
      renderTurn(turn, "release");
      fireEvent.click(screen.getByRole("button", { name: "复制回答原文" }));
      await waitFor(() => {
        expect(writeText).toHaveBeenCalledWith("可复制的回答。");
      });
      expect(screen.queryByText(/denied/i)).not.toBeInTheDocument();
    } finally {
      restoreClipboard();
    }
  });
});

function mockClipboard(writeText: (text: string) => Promise<void>): () => void {
  const descriptor = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  return () => {
    if (descriptor) {
      Object.defineProperty(navigator, "clipboard", descriptor);
    } else {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  };
}
