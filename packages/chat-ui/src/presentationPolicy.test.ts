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

  it("maps story, episode, audio/video, and code-mode tools with safe business summaries", () => {
    const queryStory: ChatMessage = {
      id: "tool-story",
      role: "tool",
      toolCallId: "call-story",
      toolTitle: "mcp__dawnsight__dawnsight_query_story",
      toolStatus: "in_progress",
      toolContentText: "吴贞喜 · 「亲生女儿」 · 截至当前进度",
      text: "",
      createdAt: 1,
    };
    const guide = presentToolMessage({
      ...queryStory,
      toolTitle: "mcp__dawnsight__dawnsight_get_display_guide",
      toolContentText: undefined,
    }, "release");
    expect(guide.toolTitle).toBe("正在查阅展示说明");
    const presented = presentToolMessage(queryStory, "release");
    expect(presented.toolTitle).toBe(
      "正在检索剧情档案 · 吴贞喜 · 「亲生女儿」 · 截至当前进度",
    );
    expect(presented.toolContentText).toBe("吴贞喜 · 「亲生女儿」 · 截至当前进度");
    // Re-running with completed status preserves the summary and stays idempotent.
    const completed = presentToolMessage(
      { ...presented, toolStatus: "completed" },
      "release",
    );
    expect(completed.toolTitle).toBe(
      "已检索剧情档案 · 吴贞喜 · 「亲生女儿」 · 截至当前进度",
    );
    expect(presentToolMessage(completed, "release")).toEqual(completed);

    const audioClip = presentToolMessage(
      {
        id: "tool-audio",
        role: "tool",
        toolCallId: "call-audio",
        toolTitle: "dawnsight_capture_audio_clip",
        toolStatus: "running",
        toolContentText: "00:18–00:23 · mp3",
        text: "",
        createdAt: 2,
      },
      "release",
    );
    expect(audioClip.toolTitle).toBe("正在收听原声音频 · 00:18–00:23 · mp3");

    const episodeTranscript = presentToolMessage(
      {
        id: "tool-ep",
        role: "tool",
        toolCallId: "call-ep",
        toolTitle: "dawnsight_get_episode_transcript",
        toolStatus: "completed",
        toolContentText: "第 5 集",
        text: "",
        createdAt: 3,
      },
      "release",
    );
    expect(episodeTranscript.toolTitle).toBe("已读取分集台词 · 第 5 集");

    const recordMemory = presentToolMessage(
      {
        id: "tool-rec",
        role: "tool",
        toolCallId: "call-rec",
        toolTitle: "dawnsight_record_story_memory",
        toolStatus: "completed",
        toolContentText: "1 个人物/实体、1 条线索（卞恩雅）",
        text: "",
        createdAt: 4,
      },
      "release",
    );
    expect(recordMemory.toolTitle).toBe(
      "已记录剧情记忆 · 1 个人物/实体、1 条线索（卞恩雅）",
    );
  });
});
