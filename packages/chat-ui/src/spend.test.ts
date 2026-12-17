import { describe, expect, it } from "vitest";
import { createDawnsightChatSession } from "./dawnsightSession";
import { formatSpend, type Spend } from "./spend";
import type { AcpEvent } from "./types";

const spend: Spend = {
  requests: 1,
  reported: 1,
  snapshots: 0,
  uncachedInputTokens: 48,
  cachedReadTokens: 32,
  cachedWriteTokens: 5,
  outputTokens: 21,
  reasoningTokens: 7,
  costUsd: 0.004,
};

describe("Montree turn revisions and spend", () => {
  it("counts reasoning once and labels incomplete provider data", () => {
    expect(formatSpend(spend, true)).toBe("106 tokens");
    expect(formatSpend(spend)).toContain("模型报告 $0.004");
    expect(formatSpend({ ...spend, snapshots: 1 })).toContain("用量快照");
    expect(formatSpend({ ...spend, snapshots: 1 })).not.toContain("$");
    expect(formatSpend({ ...spend, requests: 2 })).toContain("仅 1/2 次有数据");
    expect(formatSpend({ ...spend, requests: 2 })).not.toContain("$");
    expect(formatSpend({ ...spend, outputTokens: -1 })).toBe("");
    expect(formatSpend()).toBe("");
  });

  it("keeps tools, replaces drafts and persists only the latest usage for the right profile", () => {
    const session = createDawnsightChatSession({ initialProfileId: "codex" });
    const id = session.beginTurn("codex", {
      text: "剧情",
      images: [],
      thinkingLevel: "minimal",
      idSeq: { n: 0 },
    });
    const emit = (e: AcpEvent) => session.ingestAcpEvent(id, e, "minimal");
    emit({
      type: "toolCall",
      toolCallId: "r1",
      title: "dawnsight_get_transcript_window",
      status: "completed",
    });
    emit({ type: "agentMessage", text: "废弃草稿" });
    emit({ type: "turnSpend", spend: { ...spend, outputTokens: 10 } });
    emit({ type: "agentRevision", text: "已查。" });
    emit({ type: "agentMessage", text: "已确认。" });
    expect(session.getTurnById(id)?.answer).toBe("已查。已确认。");
    expect(JSON.stringify(session.getMessages("codex"))).not.toContain("废弃");
    emit({ type: "turnSpend", spend });
    emit({ type: "finished", text: "已查。已确认。" });
    emit({ type: "agentRevision", text: "迟到" });
    emit({ type: "turnSpend", spend: { ...spend, outputTokens: 100 } });
    expect(session.getTurnById(id)?.answer).toBe("已查。已确认。");
    expect(session.countDawnsightToolCalls("codex")).toBe(1);
    expect(session.exportTurns("claude")).toEqual([]);
    const saved = session.exportTurns("codex");
    session.hydrateTurns("codex", saved);
    expect(session.getTurnById(id)?.spend).toEqual(spend);
  });
});
