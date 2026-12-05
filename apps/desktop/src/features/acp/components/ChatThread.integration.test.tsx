import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";

import {
  ChatThread,
  type ChatBusinessSlots,
} from "@dawnsight/chat-ui/components/assistant-ui/ChatThread";
import type { ChatTurn } from "../types";

function makeTurn(
  id: string,
  status: ChatTurn["status"],
  answer: string,
  errorHint?: string,
): ChatTurn {
  return {
    id,
    userText: "Question",
    answer,
    status,
    activities: [],
    showActivities: false,
    ...(errorHint ? { errorHint } : {}),
  };
}

const PLAIN_SLOTS: ChatBusinessSlots = {
  renderMarkdown: (markdown) => (
    <span className="whitespace-pre-wrap break-words">{markdown}</span>
  ),
};

describe("ChatThread streaming & terminal presentation", () => {
  afterEach(cleanup);

  it("streams incremental answer text and settles cleanly on done", () => {
    const { rerender } = render(
      <ChatThread
        turns={[makeTurn("t1", "streaming", "正在分析")]}
        components={PLAIN_SLOTS}
      />,
    );
    expect(screen.getByText("正在分析")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "复制回答原文" })).not.toBeInTheDocument();

    rerender(
      <ChatThread
        turns={[makeTurn("t1", "done", "已经整理完成。")]}
        components={PLAIN_SLOTS}
      />,
    );
    expect(screen.getByText("已经整理完成。")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "复制回答原文" })).toBeInTheDocument();
  });

  it("renders error styling and errorHint without a copy action", () => {
    const { container } = render(
      <ChatThread
        turns={[makeTurn("t-err", "error", "无法连接模型服务", "请检查网络或切换配置")]}
        components={PLAIN_SLOTS}
      />,
    );
    expect(screen.getByText("无法连接模型服务")).toBeInTheDocument();
    expect(screen.getByText("请检查网络或切换配置")).toBeInTheDocument();
    expect(container.querySelector(".bg-destructive\\/10")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "复制回答原文" })).not.toBeInTheDocument();
  });
});
