import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";

import type { AssistantBlock } from "../assistantBlocks";
import { RichBlockRenderer } from "./RichBlockRenderer";

describe("RichBlockRenderer", () => {
  it("renders only fixed block projections and delegates markdown", () => {
    const renderMarkdown = vi.fn((markdown: string) => <strong>{markdown}</strong>);
    const blocks: AssistantBlock[] = [
      { kind: "narrative", id: "n-1", format: "markdown", markdown: "叙述" },
      {
        kind: "transcript-quote",
        id: "q-1",
        quote: "字幕引用",
        anchor: { startMs: 30_000 },
      },
      {
        kind: "timeline",
        id: "t-1",
        title: "时间线",
        items: [{ id: "t-1-0", atMs: 0, title: "开始" }],
      },
      {
        kind: "structured-result",
        id: "result-1",
        contract: "chapter_recap.v1",
        title: "本段总结",
        metadata: [{ id: "m-1", label: "章节", value: "1792个夏日" }],
        summary: "结构化总结",
        sections: [
          {
            id: "s-1",
            title: "证据",
            paragraphs: [],
            items: ["字幕证据 · [00:10]-[00:20]"],
          },
        ],
        spoilerLevel: "none",
        actions: [],
      },
      {
        kind: "agent-task-status",
        id: "a-1",
        taskId: "task-1",
        title: "章节任务",
        status: "running",
        progress: 45,
      },
    ];

    const markup = renderToStaticMarkup(
      <RichBlockRenderer blocks={blocks} renderMarkdown={renderMarkdown} />,
    );

    expect(renderMarkdown).toHaveBeenCalledWith("叙述");
    // 静态子块（引用/结构化/时间线）固定以 static 模式渲染，不跟随 turn 动画。
    expect(renderMarkdown).toHaveBeenCalledWith("字幕引用", { streaming: false });
    expect(renderMarkdown).toHaveBeenCalledWith("开始", { streaming: false });
    expect(renderMarkdown).toHaveBeenCalledWith("字幕证据 · [00:10]-[00:20]", {
      streaming: false,
    });
    expect(renderMarkdown).toHaveBeenCalledWith("结构化总结", {
      streaming: false,
    });
    expect(markup).toContain("<strong>叙述</strong>");
    expect(markup).toContain("<strong>结构化总结</strong>");
    expect(markup).toContain("字幕证据 · [00:10]-[00:20]");
    expect(markup).toContain("字幕引用");
    expect(markup).toContain("时间线");
    expect(markup).toContain("结构化总结");
    expect(markup).toContain("字幕证据 · [00:10]-[00:20]");
    expect(markup).toContain("处理中");
    expect(markup).toContain('role="progressbar" aria-label="进度" aria-valuenow="45"');
    expect(markup).toContain('data-testid="gen-ui-card"');
    expect(markup).not.toContain("放大查看");
  });

  it("keeps raw HTML as text when no markdown renderer is injected", () => {
    const markup = renderToStaticMarkup(
      <RichBlockRenderer
        blocks={[
          {
            kind: "narrative",
            id: "n-1",
            format: "markdown",
            markdown: "<img src=x onerror=alert(1)>",
          },
        ]}
      />,
    );

    expect(markup).toContain("&lt;img src=x onerror=alert(1)&gt;");
    expect(markup).not.toContain("<img");
  });

  it("keeps spoiler actions hidden until reveal and forwards typed card actions", () => {
    const onAction = vi.fn();
    const container = document.createElement("div");
    const root = createRoot(container);
    const findButton = (label: string) => Array.from(container.querySelectorAll("button"))
      .find((button) => button.textContent === label);
    const clickButton = (label: string) => {
      const button = findButton(label);
      if (!button) throw new Error(`Missing button: ${label}`);
      flushSync(() => button.click());
    };

    try {
      flushSync(() => root.render(
        <RichBlockRenderer
          onAction={onAction}
          blocks={[
            {
              kind: "watch-feed-card",
              id: "feed-1",
              title: "观剧提示",
              summary: "后续内容",
              bullets: [],
              spoilerLevel: "future",
              actions: [
                {
                  id: "seek-1",
                  label: "跳转来源",
                  action: { type: "seek", anchor: { startMs: 90_000 } },
                },
              ],
            },
            {
              kind: "question-card",
              id: "question-1",
              question: "主角为什么离开？",
              options: [
                {
                  id: "ask-1",
                  label: "追问",
                  action: { type: "ask", prompt: "主角为什么离开？" },
                },
              ],
            },
          ]}
        />,
      ));

      expect(container.textContent).toContain("内容含后续剧透");
      expect(container.textContent).not.toContain("后续内容");
      expect(findButton("跳转来源")).toBeUndefined();
      expect(container.querySelectorAll('[data-testid="gen-ui-card"]')).toHaveLength(2);

      clickButton("查看内容");
      expect(container.textContent).toContain("后续内容");
      clickButton("跳转来源");
      clickButton("追问");
      expect(onAction.mock.calls).toEqual([
        [{ type: "seek", anchor: { startMs: 90_000 } }],
        [{ type: "ask", prompt: "主角为什么离开？" }],
      ]);
    } finally {
      root.unmount();
    }
  });
});
