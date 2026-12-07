import { describe, expect, it } from "vitest";
import type { ChatMessage } from "@yitom/chat-core";

import { presentChatActivities, presentToolMessage } from "./presentationPolicy";

describe("presentChatActivities", () => {
  const rawActivities = [
    {
      id: "tool-1",
      kind: "tool" as const,
      title: "dawnsight_get_transcript_window",
      toolCallId: "call-1",
      status: "running",
      text: '{"path":"C:\\\\private\\\\episode.mkv","stderr":"raw"}',
    },
    {
      id: "thought-1",
      kind: "thought" as const,
      text: "Designing JSON schema with a private system prompt",
    },
  ];

  it("keeps only an allowlisted tool identifier and safe labels in development", () => {
    const presented = presentChatActivities(rawActivities, "development");
    expect(presented[0]).toMatchObject({
      title: "工具：dawnsight_get_transcript_window",
      text: "正在执行",
    });
    expect(JSON.stringify(presented)).not.toMatch(/private|stderr|JSON schema/);
    expect(presented[1]).toMatchObject({
      title: "思路整理",
      text: "正在整理回答思路",
    });
  });

  it("uses business aliases and no implementation identifier in release", () => {
    const presented = presentChatActivities(rawActivities, "release");
    expect(presented[0]).toMatchObject({ title: "正在读取该段台词" });
    expect(JSON.stringify(presented)).not.toMatch(
      /dawnsight_get_transcript_window|private|stderr|JSON schema/,
    );
  });
});

describe("presentToolMessage", () => {
  it("is idempotent across repeated enrich passes and strips unsafe payloads", () => {
    const raw: ChatMessage = {
      id: "tool-1",
      role: "tool",
      toolCallId: "call-1",
      toolTitle: "dawnsight_get_transcript_window",
      toolKind: "read",
      toolStatus: "running",
      toolContentText: '{"path":"C:\\\\private\\\\episode.mkv","stderr":"raw"}',
      toolDiffs: [{ path: "C:\\secret.srt", oldText: "a", newText: "b" }],
      toolLocations: [{ path: "C:\\secret.srt", line: 12 }],
      toolInputSummary: { path: "C:\\secret.srt" },
      text: '{"path":"C:\\\\private\\\\episode.mkv"}',
      createdAt: 1,
    };

    const devOnce = presentToolMessage(raw, "development");
    const devTwice = presentToolMessage(devOnce, "development");
    expect(devTwice).toEqual(devOnce);
    expect(devOnce).toMatchObject({
      toolName: "dawnsight_get_transcript_window",
      toolTitle: "工具：dawnsight_get_transcript_window",
      toolStatus: "in_progress",
      toolContentText: "正在执行",
      text: "正在执行",
    });
    expect(JSON.stringify(devOnce)).not.toMatch(/private|secret|stderr/);

    const releaseOnce = presentToolMessage(raw, "release");
    const releaseDone = presentToolMessage(
      { ...releaseOnce, toolStatus: "completed" },
      "release",
    );
    expect(releaseOnce.toolTitle).toBe("正在读取该段台词");
    expect(releaseDone.toolTitle).toBe("已读取该段台词");
    expect(releaseDone.toolStatus).toBe("completed");
    expect(JSON.stringify(releaseDone)).not.toMatch(
      /dawnsight_get_transcript_window|private|secret|stderr/,
    );
  });
});
