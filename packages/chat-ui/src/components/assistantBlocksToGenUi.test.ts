import { describe, expect, it } from "vitest";

import {
  agentTaskBlockToGenUi,
  questionCardBlockToGenUi,
  structuredResultBlockToGenUi,
  watchFeedCardBlockToGenUi,
} from "./assistantBlocksToGenUi";

describe("assistantBlocksToGenUi", () => {
  it("projects agent-task-status into pure JSON GenUi spec with Badge and Progress", () => {
    const result = agentTaskBlockToGenUi({
      kind: "agent-task-status",
      id: "task-1",
      taskId: "recap-job-1",
      title: "章节总结",
      status: "running",
      message: "正在读取字幕片段",
      progress: 45,
    });

    const roundTrip = JSON.parse(JSON.stringify(result)) as typeof result;
    expect(roundTrip.id).toBe("task-1");
    expect(roundTrip.kind).toBe("gen-ui");
    expect(roundTrip.spec.elements.statusBadge?.type).toBe("Badge");
    expect(roundTrip.spec.elements.statusBadge?.props).toEqual({
      label: "处理中",
      tone: "primary",
    });
    expect(roundTrip.spec.elements.message?.type).toBe("Text");
    expect(roundTrip.spec.elements.progress?.type).toBe("Progress");
    expect(roundTrip.spec.elements.progress?.props).toMatchObject({
      label: "进度",
      value: 45,
      max: 100,
    });
  });

  it("projects structured-result with KeyValue metadata, Stack sections, and SpoilerGuard", () => {
    const result = structuredResultBlockToGenUi(
      {
        kind: "structured-result",
        id: "sr-1",
        contract: "chapter_recap.v1",
        title: "本段总结",
        metadata: [{ id: "m1", label: "章节", value: "开场" }],
        summary: "剧情要点 [01:20]",
        sections: [
          {
            id: "s1",
            title: "证据",
            paragraphs: ["第一段"],
            items: ["条目一"],
          },
        ],
        spoilerLevel: "future",
        actions: [
          {
            id: "a1",
            label: "跳转到 01:20",
            action: { type: "seek", anchor: { startMs: 80_000 } },
          },
        ],
      },
      "compact",
    );

    const roundTrip = JSON.parse(JSON.stringify(result)) as typeof result;
    expect(roundTrip.spec.elements.root?.props).toMatchObject({
      as: "article",
      blockKind: "structured-result",
      surface: "document",
      density: "compact",
    });
    expect(roundTrip.spec.elements.metadata?.type).toBe("KeyValue");
    expect(roundTrip.spec.elements.spoilerGuard?.type).toBe("DawnsightSpoilerGuard");
    expect(roundTrip.spec.elements.spoilerGuard?.props).toEqual({ level: "future" });
    expect(roundTrip.spec.elements["sec-0"]?.type).toBe("Stack");
    expect(roundTrip.spec.elements.actions?.type).toBe("DawnsightActionRow");
  });

  it("projects watch-feed-card with compact density and current position note", () => {
    const result = watchFeedCardBlockToGenUi(
      {
        kind: "watch-feed-card",
        id: "wf-1",
        eyebrow: "AI 观剧流",
        title: "当前观察",
        summary: "主角抵达车站",
        bullets: ["细节 1"],
        anchor: { startMs: 90_000 },
        spoilerLevel: "current",
        actions: [],
      },
      "compact",
    );

    const roundTrip = JSON.parse(JSON.stringify(result)) as typeof result;
    expect(roundTrip.spec.elements.root?.props).toMatchObject({
      as: "article",
      blockKind: "watch-feed-card",
      surface: "card",
      density: "compact",
    });
    expect(roundTrip.spec.elements.anchor?.props).toMatchObject({
      icon: "clock",
      text: "来源：1:30",
      compact: true,
    });
    expect(roundTrip.spec.elements.currentNote?.props).toMatchObject({
      icon: "bookmark",
      text: "内容基于当前观看位置",
      compact: true,
    });
  });

  it("projects question-card with empty options fallback Text", () => {
    const emptyResult = questionCardBlockToGenUi({
      kind: "question-card",
      id: "q-empty",
      question: "为什么离开？",
      options: [],
    });

    expect(emptyResult.spec.elements.emptyHint?.type).toBe("Text");
    expect(emptyResult.spec.elements.emptyHint?.props).toEqual({
      content: "可以在对话框中继续追问。",
      variant: "muted",
    });

    const withOptions = questionCardBlockToGenUi({
      kind: "question-card",
      id: "q-opts",
      question: "后续走向？",
      anchor: { chapterId: "chap-2" },
      options: [
        {
          id: "opt-1",
          label: "追问",
          action: { type: "ask", prompt: "后续走向？" },
        },
      ],
    });
    expect(withOptions.spec.elements.header?.props).toMatchObject({
      subtitle: "来源：章节 chap-2",
    });
    expect(withOptions.spec.elements.options?.type).toBe("DawnsightActionRow");
  });
});
