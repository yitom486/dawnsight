import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player";
import { AnnotationProposalCard } from "@/features/notes/components/AnnotationProposalCard";
import type { AssistantAction } from "@dawnsight/chat-ui/assistantBlocks";
import type { ChatPresentationMode } from "@dawnsight/chat-ui/presentationPolicy";
import {
  ChatThread,
  type ChatBusinessSlots,
} from "@dawnsight/chat-ui/components/chat/ChatThread";
import { ChatShell, ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";

import { normalizeChatAnswer } from "../shortcutOutput";
import type { ChatTurn } from "../types";
import { ChatMarkdownLazy } from "./ChatMarkdownLazy";
import { SaveAnswerNote } from "./SaveAnswerNote";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

function makeTurn(partial: Partial<ChatTurn> & Pick<ChatTurn, "id">): ChatTurn {
  return {
    userText: "用户问题",
    answer: "",
    status: "streaming",
    activities: [],
    showActivities: true,
    ...partial,
  };
}

function makeDesktopSlots(opts?: {
  onAssistantAction?: (action: AssistantAction) => void;
  annotationWorkspace?: string;
  onDismissAnnotation?: () => void;
  onSaveAnnotation?: () => void;
}): ChatBusinessSlots {
  return {
    renderMarkdown: (markdown, renderOpts) => (
      <ChatMarkdownLazy content={markdown} streaming={renderOpts?.streaming} />
    ),
    normalizeAnswer: normalizeChatAnswer,
    onAssistantAction: opts?.onAssistantAction,
    renderAnnotationProposal: (turn) =>
      turn.annotationProposal && opts?.annotationWorkspace ? (
        <AnnotationProposalCard
          className="mt-2"
          proposal={turn.annotationProposal}
          workspace={opts.annotationWorkspace}
          onDismiss={opts.onDismissAnnotation ?? (() => undefined)}
          onSaved={opts.onSaveAnnotation ?? (() => undefined)}
        />
      ) : null,
    renderMessageFooterExtra: (turn) => <SaveAnswerNote turn={turn} />,
  };
}

function renderTurn(
  turn: ChatTurn,
  opts?: {
    presentationMode?: ChatPresentationMode;
    onAssistantAction?: (action: AssistantAction) => void;
    annotationWorkspace?: string;
    onDismissAnnotation?: () => void;
    onSaveAnnotation?: () => void;
  },
) {
  return render(
    <ChatThread
      turns={[turn]}
      presentationMode={opts?.presentationMode ?? "development"}
      components={makeDesktopSlots(opts)}
    />,
  );
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

// 预热 React.lazy 的 ChatMarkdown 分包，避免首个富文本断言超时。
beforeAll(async () => {
  await import("./ChatMarkdown");
});

describe("ChatShell", () => {
  it("uses a unified max-width column", () => {
    const { container } = render(
      <ChatShell>
        <ChatColumn>content</ChatColumn>
      </ChatShell>,
    );
    const column = container.querySelector(".max-w-2xl");
    expect(column).toBeTruthy();
    expect(screen.getByText("content").parentElement).toHaveClass("w-full");
  });
});

describe("ChatThread", () => {
  it.each(["streaming", "done"] as const)(
    "renders leading timestamps and Markdown links while %s",
    async (status) => {
      usePlayerStore.setState({ currentFile: null });
      const turn = makeTurn({
        id: "timestamp",
        answer: "[03:12] 从这里开始。[说明](https://example.com)",
        status,
      });
      render(
        <QueryClientProvider client={new QueryClient()}>
          <ChatThread turns={[turn]} components={makeDesktopSlots()} />
        </QueryClientProvider>,
      );
      expect(await screen.findByTitle("无当前媒体，引用不可验证")).toHaveTextContent("[03:12]");
      expect(screen.queryByRole("button", { name: "[03:12]" })).toBeNull();
      // Streaming Markdown animates the label one character at a time.
      expect(screen.getByRole("link", { name: /^说\s*明$/ })).toHaveAttribute(
        "href", "https://example.com/",
      );
      expect(screen.queryByText("正在整理结构化结果…")).not.toBeInTheDocument();
    },
  );

  it("does not swallow an answer starting with a Markdown link", async () => {
    renderTurn(makeTurn({
      id: "link",
      answer: "[说明](https://example.com) 请看这里。",
      status: "done",
    }));
    expect(await screen.findByRole("link", { name: "说明" })).toBeInTheDocument();
  });

  it.each(["streaming", "done"] as const)(
    "keeps incomplete tool data out of a %s answer",
    (status) => {
      renderTurn(makeTurn({
        id: "partial",
        userText: "解释 JSON",
        answer: '[0,{"details":"内部调试数据"',
        status,
      }));
      expect(screen.queryByText(/内部调试数据/)).toBeNull();
      expect(screen.queryByText("存为批注")).toBeNull();
      expect(screen.getByText(status === "streaming"
        ? "正在整理结构化结果…"
        : "该结构化结果暂时无法展示，请稍后重试。")).toBeInTheDocument();
    },
  );

  it("filters earlier tool payloads independently of the final prose", async () => {
    const turn = makeTurn({ id: "multi", answer: "本轮回答", status: "done" });
    render(
      <ChatThread
        messages={[
          { id: "first", role: "agent", text: '{"details":"内部调试数据"}', createdAt: 1, updatedAt: 1 },
          { id: "between", role: "thought", text: "核对中", createdAt: 2, updatedAt: 2 },
          { id: "last", role: "agent", text: turn.answer, createdAt: 3, updatedAt: 3 },
        ]}
        components={{ ...makeDesktopSlots(), resolveMessageTurn: () => turn }}
      />,
    );
    expect(await screen.findByText("本轮回答")).toBeInTheDocument();
    expect(await screen.findByText("该结构化结果暂时无法展示，请稍后重试。")).toBeInTheDocument();
    expect(screen.queryByText(/内部调试数据/)).toBeNull();
  });

  it("keeps a requested JSON example inert even when it resembles an action", () => {
    const json = JSON.stringify({
      kind: "action", label: "跳转", action: { type: "seek", anchor: { startMs: 1000 } },
    });
    const { container } = renderTurn(makeTurn({
      id: "example",
      userText: "举个 JSON 例子",
      answer: "```json\n" + json + "\n```",
      status: "done",
    }));
    expect(container.querySelector("pre code")?.textContent).toBe(json);
    expect(container.querySelector("[data-rich-blocks]")).toBeNull();
    expect(screen.queryByRole("button", { name: "跳转" })).toBeNull();
  });

  it("shows a final fallback for an incomplete contract", async () => {
    renderTurn(makeTurn({
      id: "incomplete",
      answer: '{"contract":"chapter_recap.v1","recap":"未完成',
      status: "done",
    }));
    expect(await screen.findByText("该结构化结果暂时无法展示，请稍后重试。")).toBeInTheDocument();
    expect(screen.queryByText(/chapter_recap\.v1/)).toBeNull();
  });

  it("renders a complete structured answer through the rich block renderer", async () => {
    renderTurn(
      makeTurn({
        id: "rich-1",
        userText: "整理这段内容",
        answer: JSON.stringify({
          blocks: [
            {
              kind: "watch-feed-card",
              title: "当前观察",
              summary: "结构化输出",
              spoilerLevel: "current",
              actions: [],
            },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(await screen.findByText("当前观察")).toBeInTheDocument();
    expect(screen.getByText("结构化输出")).toBeInTheDocument();
    expect(document.querySelector("[data-rich-blocks]")).toBeInTheDocument();
  });

  it("renders the raw plot summary shortcut contract as a rich card", async () => {
    renderTurn(
      makeTurn({
        id: "plot-summary-1",
        userText: "剧情梳理",
        shortcutTaskId: "plot_summary",
        answer: JSON.stringify({
          version: "plot_summary.v1",
          scope: { mode: "up_to_position", label: "截至当前播放位置" },
          summary: "主角在车站重新确认了调查方向。",
          evidence: [
            {
              source: "transcript_window",
              text: "字幕：我们必须回到车站。",
            },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(
      await screen.findByRole("heading", { name: "剧情梳理" }),
    ).toBeInTheDocument();
    expect(screen.getByText("主角在车站重新确认了调查方向。")).toBeInTheDocument();
    expect(screen.getByText("字幕：我们必须回到车站。")).toBeInTheDocument();
    expect(screen.queryByText(/plot_summary\.v1/)).not.toBeInTheDocument();
    expect(document.querySelector("[data-rich-blocks]")).toBeInTheDocument();
  });

  it("renders another quick task contract without falling back to raw JSON", async () => {
    renderTurn(
      makeTurn({
        id: "chapter-outlook-1",
        userText: "后续看点",
        shortcutTaskId: "chapter_outlook",
        answer: JSON.stringify({
          version: "chapter_outlook.v1",
          items: [{ title: "留意车站里的反应" }],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(
      await screen.findByRole("heading", { name: "后续看点" }),
    ).toBeInTheDocument();
    expect(screen.getByText("留意车站里的反应")).toBeInTheDocument();
    expect(screen.queryByText(/chapter_outlook\.v1/)).not.toBeInTheDocument();
  });

  it("renders the complete chapter contract as a rich chat document", async () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <ChatThread
          turns={[
            makeTurn({
              id: "t-contract",
              answer: JSON.stringify({
                contract: "chapter_recap.v1",
                chapter: {
                  season: 1,
                  episode: 2,
                  title: "1792个夏日",
                  position: "12:09",
                  position_ms: 729_061,
                },
                spoiler_boundary: "current_position",
                recap: "崔雄与国延秀重新面对过去的关系。",
                evidence: [
                  { ref: "[11:38]-[11:59]", fact: "两人讨论未来选择。" },
                ],
                uncertainty: ["当前台词窗口并不完整。"],
              }),
              status: "done",
              showActivities: false,
            }),
          ]}
          presentationMode="development"
          components={makeDesktopSlots()}
        />
      </QueryClientProvider>,
    );

    expect(await screen.findByRole("heading", { name: "本段总结" })).toBeInTheDocument();
    expect(screen.getByText("1792个夏日")).toBeInTheDocument();
    expect(screen.getByText("崔雄与国延秀重新面对过去的关系。")).toBeInTheDocument();
    expect(screen.getByText(/两人讨论未来选择/)).toBeInTheDocument();
    expect(screen.getByText("[11:38]-[11:59]")).toBeInTheDocument();
    expect(screen.getByText("当前台词窗口并不完整。")).toBeInTheDocument();
    expect(screen.queryByText(/chapter_recap\.v1/)).not.toBeInTheDocument();
    expect(screen.queryByText(/spoiler_boundary/)).not.toBeInTheDocument();
  });

  it("renders the question contract as a structured document instead of a fallback", async () => {
    renderTurn(
      makeTurn({
        id: "question-contract-1",
        answer: JSON.stringify({
          contract: "question_candidates.v1",
          questions: [
            "崔雄为什么拒绝开幕日安排？",
            { prompt: "延秀的提议到底是什么？" },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(await screen.findByRole("heading", { name: "观众问题" })).toBeInTheDocument();
    expect(screen.getByText("崔雄为什么拒绝开幕日安排？")).toBeInTheDocument();
    expect(screen.getByText("延秀的提议到底是什么？")).toBeInTheDocument();
    expect(screen.queryByText(/无法展示/)).not.toBeInTheDocument();
  });

  it("renders a version-drifted question contract instead of a fallback", async () => {
    renderTurn(
      makeTurn({
        id: "question-contract-drift",
        answer: JSON.stringify({
          version: "question_candidates.v2",
          questions: ["漂移版问题也能展示？"],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(await screen.findByRole("heading", { name: "观众问题" })).toBeInTheDocument();
    expect(screen.getByText("漂移版问题也能展示？")).toBeInTheDocument();
    expect(screen.queryByText(/无法展示/)).not.toBeInTheDocument();
  });

  it.each([
    {
      task: "chapter_recap",
      title: "本段总结",
      answer: { version: "chapter_recap.v2", recap: "漂移版总结。", evidence: [] },
      body: "漂移版总结。",
    },
    {
      task: "chapter_outlook",
      title: "后续看点",
      answer: { version: "chapter_outlook.v2", items: ["漂移版看点。"] },
      body: "漂移版看点。",
    },
    {
      task: "plot_summary",
      title: "剧情梳理",
      answer: { version: "plot_summary.v2", summary: "漂移版梳理。", evidence: [] },
      body: "漂移版梳理。",
    },
  ])(
    "renders a drifted $task contract instead of swallowing it",
    async ({ title, answer, body }) => {
      renderTurn(
        makeTurn({
          id: `drift-${title}`,
          answer: JSON.stringify(answer),
          status: "done",
          showActivities: false,
        }),
      );

      expect(await screen.findByRole("heading", { name: title })).toBeInTheDocument();
      expect(screen.getByText(body)).toBeInTheDocument();
      expect(screen.queryByText(/无法展示/)).not.toBeInTheDocument();
    },
  );

  it("fails honestly on a metadata-only hollow answer instead of an empty shell", async () => {
    renderTurn(
      makeTurn({
        id: "hollow-outlook-1",
        answer: JSON.stringify({
          version: "chapter_outlook.v1",
          chapter: { title: "1792个夏日" },
          spoiler_boundary: "current_position",
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(
      await screen.findByText("后续看点结果暂时无法展示，请稍后重试。"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "后续看点" })).not.toBeInTheDocument();
  });

  it("renders the field-observed outlook shape with items, questions and ask chips", async () => {
    const onAssistantAction = vi.fn();
    renderTurn(
      makeTurn({
        id: "observed-outlook-1",
        answer: JSON.stringify({
          contract: "chapter_outlook.v1",
          chapter: { title: "1792个夏日" },
          spoiler_boundary: "current_position",
          outlook_items: ["留意灯光变化。"],
          open_questions: ["崔雄为什么拒绝？"],
        }),
        status: "done",
        showActivities: false,
      }),
      { onAssistantAction },
    );

    expect(await screen.findByRole("heading", { name: "后续看点" })).toBeInTheDocument();
    expect(screen.getByText("留意灯光变化。")).toBeInTheDocument();
    expect(screen.getByText("崔雄为什么拒绝？")).toBeInTheDocument();
    expect(screen.queryByText(/无法展示/)).not.toBeInTheDocument();

    const chip = screen.getByRole("button", { name: "问：崔雄为什么拒绝？" });
    fireEvent.click(chip);
    expect(onAssistantAction).toHaveBeenCalledWith({
      type: "ask",
      prompt: "崔雄为什么拒绝？",
    });
  });

  it("sends a structured ask chip with one click", async () => {
    const onAssistantAction = vi.fn();
    renderTurn(
      makeTurn({
        id: "ask-chip-1",
        answer: JSON.stringify({
          contract: "question_candidates.v1",
          questions: ["第一问点即发？"],
        }),
        status: "done",
        showActivities: false,
      }),
      { onAssistantAction },
    );

    const chip = await screen.findByRole("button", { name: "问：第一问点即发？" });
    fireEvent.click(chip);
    expect(onAssistantAction).toHaveBeenCalledWith({
      type: "ask",
      prompt: "第一问点即发？",
    });
  });

  it("sends a question card through its ask option with one click", async () => {
    const onAssistantAction = vi.fn();
    renderTurn(
      makeTurn({
        id: "ask-card-1",
        answer: JSON.stringify({
          blocks: [
            {
              kind: "question-card",
              id: "q-1",
              question: "延秀的提议到底是什么？",
              options: [
                {
                  id: "q-1-ask",
                  label: "直接问",
                  action: { type: "ask", prompt: "延秀的提议到底是什么？" },
                },
              ],
            },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
      { onAssistantAction },
    );

    const chip = await screen.findByRole("button", { name: "直接问" });
    fireEvent.click(chip);
    expect(onAssistantAction).toHaveBeenCalledWith({
      type: "ask",
      prompt: "延秀的提议到底是什么？",
    });
  });

  it("uses a readable fallback when a shortcut contract is malformed", async () => {
    renderTurn(
      makeTurn({
        id: "plot-summary-bad",
        userText: "剧情梳理",
        shortcutTaskId: "plot_summary",
        answer: '{"version":"plot_summary.v1"}',
        status: "done",
        showActivities: false,
      }),
    );

    expect(
      await screen.findByText("剧情梳理结果暂时无法展示，请稍后重试。"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/plot_summary\.v1/)).not.toBeInTheDocument();
  });

  it("forwards rich card actions when an assistant action callback is provided", async () => {
    const onAssistantAction = vi.fn();
    renderTurn(
      makeTurn({
        id: "rich-action-1",
        answer: JSON.stringify({
          blocks: [
            {
              kind: "action-chip",
              label: "跳转到这里",
              action: { type: "seek", anchor: { startMs: 42_000 } },
            },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
      { onAssistantAction },
    );

    const action = await screen.findByRole("button", { name: "跳转到这里" });
    expect(action).not.toBeDisabled();
    fireEvent.click(action);
    expect(onAssistantAction).toHaveBeenCalledWith({
      type: "seek",
      anchor: { startMs: 42_000 },
    });
  });

  it("keeps rich card actions disabled without a callback", async () => {
    renderTurn(
      makeTurn({
        id: "rich-action-2",
        answer: JSON.stringify({
          blocks: [
            {
              kind: "action-chip",
              label: "安全操作",
              action: { type: "ask", anchor: { startMs: 1_000 }, prompt: "解释" },
            },
          ],
        }),
        status: "done",
        showActivities: false,
      }),
    );

    expect(await screen.findByRole("button", { name: "安全操作" })).toBeDisabled();
  });

  it("does not expose a partial structured JSON response while streaming", async () => {
    renderTurn(
      makeTurn({
        id: "streaming-contract",
        shortcutTaskId: "chapter_recap",
        answer: '{"contract":"chapter_recap.v1","recap":"未完成',
        status: "streaming",
      }),
    );

    expect(
      await screen.findByText(
        (_, element) =>
          element?.tagName === "P" &&
          element.textContent === "正在整理结构化结果…",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/chapter_recap\.v1/)).not.toBeInTheDocument();
  });

  it("keeps assistant bubble full column width while streaming", async () => {
    const { container } = renderTurn(
      makeTurn({
        id: "t1",
        answer: "流式片段",
        status: "streaming",
      }),
    );
    const assistant = container.querySelector('[data-message-id="t1:agent"]');
    expect(assistant).toHaveClass("max-w-full");
    expect(assistant).toHaveTextContent("流式片段");
    expect(
      assistant?.closest('[data-status]') ?? assistant,
    ).toBeInTheDocument();
  });

  it("uses the same full-width assistant bubble when done", async () => {
    const { container } = renderTurn(
      makeTurn({
        id: "t2",
        answer: "最终答案",
        status: "done",
        showActivities: false,
      }),
    );
    const assistant = container.querySelector('[data-message-id="t2:agent"]');
    expect(assistant).toHaveClass("max-w-full");
    expect(await screen.findByText("最终答案")).toBeInTheDocument();
  });

  it("shows a safe development trace during streaming", () => {
    renderTurn(
      makeTurn({
        id: "t3",
        activities: [
          {
            id: "tool-1",
            kind: "tool",
            toolCallId: "1",
            title: "dawnsight_get_transcript_window",
            status: "running",
            text: '{"path":"C:\\\\private\\\\video.mkv"}',
          },
        ],
        showActivities: true,
      }),
    );
    expect(screen.getByText("工具：dawnsight_get_transcript_window")).toBeInTheDocument();
    expect(screen.queryByText(/private\\\\video/)).not.toBeInTheDocument();
    expect(screen.getByText("执行中")).toBeInTheDocument();
  });

  it("does not show raw failed tool detail in the debug trace", () => {
    renderTurn(
      makeTurn({
        id: "t5",
        activities: [
          {
            id: "tool-1",
            kind: "tool",
            toolCallId: "1",
            title: "dawnsight_get_playback_context",
            status: "failed",
            text: "stderr: C:\\private\\tool.exe failed",
          },
        ],
        showActivities: true,
      }),
    );
    expect(screen.getByText("工具：dawnsight_get_playback_context")).toBeInTheDocument();
    expect(screen.getByText("失败")).toBeInTheDocument();
    expect(screen.queryByText(/private\\tool/)).not.toBeInTheDocument();
  });

  it("offers expanding tool history after finish via work log", () => {
    const turn: ChatTurn = {
      id: "t4",
      userText: "q",
      answer: "最终答案",
      status: "done",
      showActivities: false,
      activities: [
        {
          id: "tool-1",
          kind: "tool",
          toolCallId: "1",
          title: "读取库信息",
          status: "completed",
          text: "C:\\private\\library.db",
        },
      ],
    };
    renderTurn(turn, { presentationMode: "development" });
    const summaryBtn = screen.getByText(/工作记录 · 工具调用 1/).closest("button");
    expect(summaryBtn).toBeInTheDocument();
    expect(screen.queryByText(/library\.db/)).not.toBeInTheDocument();
    fireEvent.click(summaryBtn!);
    expect(screen.getByText("工具调用")).toBeInTheDocument();
    expect(screen.queryByText(/library\.db/)).not.toBeInTheDocument();
  });

  it("renders annotation proposal card below assistant bubble", () => {
    const client = new QueryClient();
    render(
      <QueryClientProvider client={client}>
        <ChatThread
          turns={[
            makeTurn({
              id: "t6",
              answer: "这是分析",
              status: "done",
              annotationProposal: {
                proposalId: "proposal-1",
                mediaPath: "D:\\show.mkv",
                positionMs: 90_000,
                body: "批注正文",
                includeQuotes: true,
                quotes: [],
                previewMarkdown: "### 1:30\n\n批注正文",
                createdAtMs: 1,
              },
            }),
          ]}
          components={makeDesktopSlots({
            annotationWorkspace: "D:\\",
          })}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByText("Agent 提议批注")).toBeInTheDocument();
    expect(screen.getByText("确认保存")).toBeInTheDocument();
    expect(screen.getByDisplayValue("批注正文")).toBeInTheDocument();
  });

  it("shows saved status after annotation is confirmed", () => {
    renderTurn(
      makeTurn({
        id: "t7",
        answer: "已生成批注提议，待确认。",
        status: "done",
        annotationProposalSaved: true,
      }),
    );
    expect(screen.getByText("批注已写入笔记库")).toBeInTheDocument();
    expect(screen.queryByText("确认保存")).not.toBeInTheDocument();
  });
});

describe("ChatThread save answer as note", () => {
  function renderDoneTurn(turn: ChatTurn) {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    return render(
      <QueryClientProvider client={client}>
        <ChatThread turns={[{ anchorMs: 192_000, evidenceMediaPath: "C:\\v\\a.mp4", ...turn }]} components={makeDesktopSlots()} />
      </QueryClientProvider>,
    );
  }

  beforeEach(() => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "notes_create")
        return Promise.resolve({
          id: "n1",
          mediaPath: "C:\\v\\a.mp4",
          positionMs: 192_000,
          body: "答案正文",
        });
      return Promise.resolve(null);
    });
    usePlayerStore.setState({
      currentFile: "C:\\v\\a.mp4",
      status: "Paused",
      currentTimeMs: 600_000,
    });
  });

  it("saves with the turn anchor after inline confirm", async () => {
    renderDoneTurn(
      makeTurn({
        id: "t8",
        userText: "解释这一段",
        answer: "答案正文",
        status: "done",
        showActivities: false,
        anchorMs: 192_000,
      }),
    );
    fireEvent.click(screen.getByText("存为批注"));
    expect(await screen.findByText(/保存到 3:12 的批注？/)).toBeInTheDocument();
    fireEvent.click(screen.getByText("保存"));
    await waitFor(() => {
      expect(screen.getByText("已保存为批注")).toBeInTheDocument();
    });
    const create = vi
      .mocked(invoke)
      .mock.calls.find(([cmd]) => cmd === "notes_create");
    expect(create?.[1]).toMatchObject({
      input: expect.objectContaining({
        mediaPath: "C:\\v\\a.mp4",
        positionMs: 192_000,
        body: "答案正文",
        includeQuotes: false,
      }),
    });
  });

  it("surfaces backend failures without saving", async () => {
    vi.mocked(invoke).mockImplementation(() => {
      throw { code: "IoError", message: "笔记读写失败" };
    });
    renderDoneTurn(
      makeTurn({
        id: "t9",
        userText: "q",
        answer: "答案正文",
        status: "done",
        showActivities: false,
        anchorMs: 192_000,
      }),
    );
    fireEvent.click(screen.getByText("存为批注"));
    fireEvent.click(await screen.findByText("保存"));
    await waitFor(() => {
      expect(screen.getByText("笔记读写失败")).toBeInTheDocument();
    });
    expect(screen.queryByText("已保存为批注")).not.toBeInTheDocument();
  });

  it("hides the button while streaming or without an answer", () => {
    renderDoneTurn(
      makeTurn({ id: "t10", answer: "片段", status: "streaming" }),
    );
    expect(screen.queryByText("存为批注")).not.toBeInTheDocument();
  });

  it("rejects a media switch after the confirmation was opened", async () => {
    renderDoneTurn(makeTurn({ id: "old", status: "done", answer: "原片回答", anchorMs: 192_000 }));
    fireEvent.click(screen.getByText("存为批注"));
    const confirm = await screen.findByText("保存");
    usePlayerStore.setState({ currentFile: "C:\\v\\b.mp4" });
    fireEvent.click(confirm);
    await screen.findByText("请先打开提问时的原视频");
    expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "notes_create")).toBe(false);
  });

  it("keeps legacy answers without a source read-only", async () => {
    renderDoneTurn(makeTurn({ id: "legacy", status: "done", answer: "旧回答", evidenceMediaPath: undefined }));
    fireEvent.click(screen.getByText("存为批注"));
    await screen.findByText(/缺少原视频/);
    expect(screen.queryByText("保存")).toBeNull();
  });

  it("cancels the confirm without writing", async () => {
    renderDoneTurn(
      makeTurn({
        id: "t11",
        userText: "解释这一段",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    fireEvent.click(screen.getByText("存为批注"));
    await screen.findByText(/保存到 .* 的批注？/);
    fireEvent.click(screen.getByText("取消"));
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "notes_create"),
    ).toHaveLength(0);
    expect(screen.queryByText("已保存为批注")).not.toBeInTheDocument();
  });

  it("rejects repeated saves while pending", async () => {
    let release!: () => void;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "notes_create") return gate;
      return Promise.resolve(null);
    });
    renderDoneTurn(
      makeTurn({
        id: "t12",
        userText: "解释这一段",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    fireEvent.click(screen.getByText("存为批注"));
    fireEvent.click(await screen.findByText("保存"));
    await screen.findByText("保存中…");
    fireEvent.click(screen.getByText("保存中…"));
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "notes_create"),
    ).toHaveLength(1);
    release();
    await screen.findByText("已保存为批注");
  });

  it("asks for media first when nothing is open", async () => {
    usePlayerStore.setState({ currentFile: null });
    renderDoneTurn(
      makeTurn({
        id: "t13",
        userText: "解释这一段",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    fireEvent.click(screen.getByText("存为批注"));
    fireEvent.click(await screen.findByText("保存"));
    await screen.findByText("请先打开提问时的原视频");
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "notes_create"),
    ).toHaveLength(0);
  });
});

describe("ChatThread answer operations", () => {
  function renderOpsTurn(
    turn: ChatTurn,
    presentationMode: ChatPresentationMode = "development",
  ) {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    return render(
      <QueryClientProvider client={client}>
        <ChatThread
          turns={[turn]}
          presentationMode={presentationMode}
          components={makeDesktopSlots()}
        />
      </QueryClientProvider>,
    );
  }

  function stubClipboard(impl: () => Promise<void>) {
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: vi.fn(impl) },
      configurable: true,
    });
  }

  it("shows save and copy as two separate actions", async () => {
    renderOpsTurn(
      makeTurn({
        id: "ops-1",
        userText: "q",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    expect(await screen.findByText("存为批注")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "复制回答原文" })).toBeInTheDocument();
  });

  it("copies the visible text on click", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    stubClipboard(writeText);
    renderOpsTurn(
      makeTurn({
        id: "ops-2",
        userText: "q",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    fireEvent.click(await screen.findByRole("button", { name: "复制回答原文" }));
    await waitFor(() => {
      expect(writeText).toHaveBeenCalledWith("答案正文");
    });
  });

  it("handles clipboard denial silently without technical details", async () => {
    stubClipboard(() => Promise.reject(new DOMException("denied")));
    renderOpsTurn(
      makeTurn({
        id: "ops-3",
        userText: "q",
        answer: "答案正文",
        status: "done",
        showActivities: false,
      }),
    );
    fireEvent.click(await screen.findByRole("button", { name: "复制回答原文" }));
    await waitFor(() => {
      expect(screen.queryByText(/DOMException|denied/i)).not.toBeInTheDocument();
    });
  });

  it("hides copy on error turns and empty answers", () => {
    renderOpsTurn(
      makeTurn({ id: "ops-4", answer: "失败了", status: "error" }),
    );
    expect(screen.queryByRole("button", { name: "复制回答原文" })).not.toBeInTheDocument();
    cleanup();
    renderOpsTurn(
      makeTurn({ id: "ops-5", userText: "q", answer: "   ", status: "done" }),
    );
    expect(screen.queryByRole("button", { name: "复制回答原文" })).not.toBeInTheDocument();
    expect(screen.queryByText("存为批注")).not.toBeInTheDocument();
  });

  it("toggles the release summary open and closed", async () => {
    const { applyAcpEventToTurn, createTurn } = await import(
      "@dawnsight/chat-ui/chatTurns"
    );
    const sequence = { n: 0 };
    let turn = createTurn(sequence, "查一下");
    turn = applyAcpEventToTurn(
      turn,
      { type: "toolCall", toolCallId: "c1", title: "dawnsight_get_transcript_window", status: "running" },
      "verbose",
    );
    turn = applyAcpEventToTurn(turn, { type: "toolCallUpdate", toolCallId: "c1", status: "completed" }, "verbose");
    turn = applyAcpEventToTurn(turn, { type: "finished", text: "查到了。" }, "verbose");
    renderOpsTurn(turn, "release");
    const trigger = await screen.findByText(/工作记录 · 工具调用 1/);
    fireEvent.click(trigger.closest("button") as Element);
    expect(await screen.findByText("已读取该段台词")).toBeInTheDocument();
    fireEvent.click(trigger.closest("button") as Element);
    expect(screen.queryByText("已读取该段台词")).not.toBeInTheDocument();
  });

  it("renders each agent segment independently without overwriting earlier bubbles with turn.answer or duplicating turn extras", async () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const streamingTurn = makeTurn({
      id: "multi-seg-1",
      userText: "分析这一段",
      answer: "第二段最终回答",
      status: "streaming",
      showActivities: true,
    });
    const makeMessages = (isStreaming: boolean) => [
      {
        id: "m-user",
        role: "user" as const,
        text: "分析这一段",
        createdAt: 1,
        updatedAt: 1,
      },
      {
        id: "m-agent-1",
        role: "agent" as const,
        text: "第一段阶段说明",
        createdAt: 2,
        updatedAt: 2,
        streaming: false,
      },
      {
        id: "m-thought",
        role: "thought" as const,
        text: "已分析该段内容",
        createdAt: 3,
        updatedAt: 3,
        streaming: false,
      },
      {
        id: "m-agent-2",
        role: "agent" as const,
        text: "第二段最终回答",
        createdAt: 4,
        updatedAt: 4,
        streaming: isStreaming,
      },
    ];
    const renderTurn = (turn: ChatTurn) => (
      <QueryClientProvider client={client}>
        <ChatThread
          messages={makeMessages(turn.status === "streaming")}
          prompting={turn.status === "streaming"}
          components={{
            ...makeDesktopSlots(),
            resolveMessageTurn: () => turn,
            normalizeAnswer: (t) => t.answer,
            renderAnnotationProposal: () => (
              <div data-testid="single-proposal">批注提议卡</div>
            ),
          }}
        />
      </QueryClientProvider>
    );

    const { container, rerender } = render(renderTurn(streamingTurn));
    await waitFor(() => {
      const first = container.querySelector('[data-message-id="m-agent-1"]');
      const second = container.querySelector('[data-message-id="m-agent-2"]');
      expect(first?.textContent).toContain("第一段阶段说明");
      expect(first?.textContent).not.toContain("第二段最终回答");
      expect(second?.textContent).toContain("第二段最终回答");
      expect(second?.textContent).not.toContain("第一段阶段说明");
    });

    // Once done, turn-level proposal card and save-note footer attach only to the final segment.
    const doneTurn = makeTurn({
      ...streamingTurn,
      status: "done",
      annotationProposal: {
        proposalId: "p-1",
        mediaPath: "D:\\demo.mp4",
        positionMs: 1000,
        body: "笔记内容",
        includeQuotes: false,
        quotes: [],
        previewMarkdown: "笔记内容",
        createdAtMs: 1,
      },
    });
    rerender(renderTurn(doneTurn));
    await waitFor(() => {
      const first = container.querySelector('[data-message-id="m-agent-1"]');
      const second = container.querySelector('[data-message-id="m-agent-2"]');
      expect(first?.textContent).toContain("第一段阶段说明");
      expect(first?.textContent).not.toContain("第二段最终回答");
      expect(second?.textContent).toContain("第二段最终回答");
      expect(screen.getAllByTestId("single-proposal")).toHaveLength(1);
      expect(screen.getAllByText("存为批注")).toHaveLength(1);
    });
  });
});
