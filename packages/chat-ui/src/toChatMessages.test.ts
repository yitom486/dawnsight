import { describe, expect, it } from "vitest";

import {
  normalizeToolStatus,
  turnIdFromMessageId,
  turnsToChatMessages,
} from "./toChatMessages";
import type { ChatTurn } from "./types";

function makeTurn(overrides: Partial<ChatTurn> = {}): ChatTurn {
  return {
    id: "turn-1",
    userText: "这段台词说了什么？",
    answer: "他们约定了明天见面。",
    status: "done",
    activities: [],
    showActivities: false,
    ...overrides,
  };
}

describe("turnsToChatMessages", () => {
  it("maps notices, user prompt with image attachments, and finished answer", () => {
    const messages = turnsToChatMessages(
      [
        makeTurn({
          images: [
            {
              id: "img-1",
              mimeType: "image/png",
              dataUrl: "data:image/png;base64,AAAA",
            },
          ],
        }),
      ],
      {
        notices: [
          { id: "n1", content: "已切换到新会话" },
          { id: "n2", content: "   " },
        ],
        presentationMode: "release",
      },
    );

    expect(messages).toHaveLength(3);
    expect(messages[0]).toMatchObject({
      id: "notice:n1",
      role: "system",
      text: "已切换到新会话",
    });
    expect(messages[1]).toMatchObject({
      id: "turn-1:user",
      role: "user",
      text: "这段台词说了什么？",
      attachments: [
        {
          id: "img-1",
          kind: "image",
          name: "发送的图片",
          mimeType: "image/png",
          previewUrl: "data:image/png;base64,AAAA",
        },
      ],
    });
    expect(messages[2]).toMatchObject({
      id: "turn-1:agent",
      role: "agent",
      text: "他们约定了明天见面。",
      streaming: false,
    });
  });

  it("projects activities safely without leaking raw paths or stderr", () => {
    const turn = makeTurn({
      id: "t-sec",
      status: "streaming",
      answer: "",
      activities: [
        {
          id: "tool-1",
          kind: "tool",
          toolCallId: "call-1",
          title: "dawnsight_get_transcript_window",
          status: "failed",
          text: "stderr: C:\\private\\video.mkv",
        },
        {
          id: "thought-1",
          kind: "thought",
          text: "raw secret thought",
        },
        {
          id: "plan-1",
          kind: "plan",
          text: "raw secret plan",
        },
      ],
    });

    const releaseMessages = turnsToChatMessages([turn], {
      presentationMode: "release",
    });
    expect(JSON.stringify(releaseMessages)).not.toContain("private");
    expect(JSON.stringify(releaseMessages)).not.toContain("raw secret");
    expect(releaseMessages[1]).toMatchObject({
      id: "t-sec:activity:tool-1",
      role: "tool",
      toolTitle: "未能读取该段台词",
      toolStatus: "failed",
      streaming: false,
      turnEnded: false,
    });
    expect(releaseMessages[2]).toMatchObject({
      id: "t-sec:activity:thought-1",
      role: "thought",
      text: "正在分析该段内容",
      streaming: true,
    });
    expect(releaseMessages[3]).toMatchObject({
      id: "t-sec:activity:plan-1",
      role: "plan",
      toolTitle: "处理计划",
      text: "正在分析该段内容",
      streaming: true,
    });

    const devMessages = turnsToChatMessages([turn], {
      presentationMode: "development",
    });
    expect(JSON.stringify(devMessages)).not.toContain("private");
    expect(devMessages[1]).toMatchObject({
      role: "tool",
      toolTitle: "工具：dawnsight_get_transcript_window",
      toolContentText: "执行未完成",
    });
  });

  it("skips empty user/agent bubbles on hollow done turns unless error or streaming", () => {
    const doneBlank = turnsToChatMessages([
      makeTurn({ id: "blank", userText: "   ", answer: "   ", status: "done" }),
    ]);
    expect(doneBlank).toEqual([]);

    const streamingEmpty = turnsToChatMessages([
      makeTurn({ id: "live", userText: "问", answer: "", status: "streaming" }),
    ]);
    expect(streamingEmpty.map((m) => m.id)).toEqual(["live:user", "live:agent"]);
    expect(streamingEmpty[1]?.streaming).toBe(true);

    const errorTurn = turnsToChatMessages([
      makeTurn({ id: "err", userText: "问", answer: "连接中断", status: "error" }),
    ]);
    expect(errorTurn.map((m) => m.id)).toEqual(["err:user", "err:agent"]);
    expect(errorTurn[1]?.streaming).toBe(false);
  });

  it("normalizes tool statuses honestly without upgrading unknown", () => {
    expect(normalizeToolStatus("running")).toBe("in_progress");
    expect(normalizeToolStatus("in_progress")).toBe("in_progress");
    expect(normalizeToolStatus("pending")).toBe("pending");
    expect(normalizeToolStatus("completed")).toBe("completed");
    expect(normalizeToolStatus("success")).toBe("completed");
    expect(normalizeToolStatus("failed")).toBe("failed");
    expect(normalizeToolStatus("error")).toBe("failed");
    expect(normalizeToolStatus("cancelled")).toBe("cancelled");
    expect(normalizeToolStatus("weird-state")).toBe("weird-state");
    expect(normalizeToolStatus(undefined)).toBe("unknown");
  });

  it("extracts originating turnId from projected message IDs", () => {
    expect(turnIdFromMessageId("turn-1:user")).toBe("turn-1");
    expect(turnIdFromMessageId("turn-1:agent")).toBe("turn-1");
    expect(turnIdFromMessageId("turn-1:activity:tool-1")).toBe("turn-1");
    expect(turnIdFromMessageId("notice:n1")).toBeNull();
  });
});
