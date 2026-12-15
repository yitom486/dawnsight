import { describe, expect, it } from "vitest";

import { createDawnsightChatSession } from "./dawnsightSession";
import type { ChatTurn } from "./types";

describe("createDawnsightChatSession", () => {
  it("isolates threads per profile and clears pending permission on disconnect/error", () => {
    const session = createDawnsightChatSession({
      initialProfileId: "codex",
      presentationMode: "release",
    });
    const seq = { n: 0 };
    const codexTurn = session.beginTurn("codex", {
      text: "codex question",
      images: [],
      anchorMs: 12_000,
      thinkingLevel: "minimal",
      idSeq: seq,
    });
    session.ingestAcpEvent(
      codexTurn,
      { type: "finished", text: "codex answer" },
      "minimal",
    );

    session.requestPermission(
      {
        type: "permissionRequest",
        requestId: "req-1",
        toolCallId: "tool-1",
        title: "dawnsight_get_transcript_window",
        options: [{ optionId: "allow", name: "允许", kind: "allow" }],
      },
      "codex",
    );
    expect(session.getPendingPermission()?.requestId).toBe("req-1");

    session.setConnectionStatus("error");
    expect(session.getPendingPermission()).toBeNull();

    session.ensureProfile("cursor", true);
    expect(session.getMessages("cursor")).toEqual([]);
    expect(session.exportTurns("codex").map((t) => t.userText)).toEqual([
      "codex question",
    ]);
  });

  it("runs live events through ChatSessionStore, preserves F1 pre-tool prose, and strips English preamble", () => {
    const session = createDawnsightChatSession({
      initialProfileId: "codex",
      presentationMode: "release",
    });
    const seq = { n: 0 };
    const turnId = session.beginTurn("codex", {
      text: "这段讲了什么",
      images: [],
      anchorMs: 42_000,
      thinkingLevel: "minimal",
      idSeq: seq,
    });

    session.ingestAcpEvent(
      turnId,
      {
        type: "agentMessage",
        text: "Natural English: What is happening?\n\n我先查字幕。",
      },
      "minimal",
    );
    expect(session.getTurnById(turnId)?.answer).toBe("我先查字幕。");

    session.ingestAcpEvent(
      turnId,
      {
        type: "toolCall",
        toolCallId: "t1",
        title: "dawnsight_get_transcript_window",
        status: "running",
        detail: '{"path":"C:\\\\private\\\\show.mkv"}',
      },
      "minimal",
    );
    const toolMsg = session.getMessages("codex").find((m) => m.role === "tool");
    expect(toolMsg?.toolTitle).toBe("正在读取该段台词");
    expect(JSON.stringify(toolMsg)).not.toMatch(/private|show\.mkv/);
    expect(session.countDawnsightToolCalls("codex")).toBe(1);

    // During running tool, interim prose must NOT overwrite visible text.
    session.ingestAcpEvent(
      turnId,
      { type: "agentMessage", text: '{"half_json":' },
      "minimal",
    );
    expect(session.getTurnById(turnId)?.answer).toBe("我先查字幕。");

    const updateRes = session.ingestAcpEvent(
      turnId,
      {
        type: "toolCallUpdate",
        toolCallId: "t1",
        status: "completed",
      },
      "minimal",
    );
    expect(updateRes.fetchProposal).toBe(false);

    session.ingestAcpEvent(
      turnId,
      {
        type: "finished",
        text: "Natural English: Summary\n\n两人决定离开。",
      },
      "minimal",
    );
    const finishedTurn = session.getTurnById(turnId);
    expect(finishedTurn?.status).toBe("done");
    expect(finishedTurn?.answer).toBe("两人决定离开。");
    expect(finishedTurn?.anchorMs).toBe(42_000);
    expect(
      session.getMessages("codex").filter((m) => m.role === "agent"),
    ).toHaveLength(1);
  });

  it("rolls back failed turn and preserves errorHint without leaking tool internals", () => {
    const session = createDawnsightChatSession({
      initialProfileId: "codex",
      presentationMode: "release",
    });
    const seq = { n: 0 };
    const t1 = session.beginTurn("codex", {
      text: "第一问",
      images: [],
      thinkingLevel: "minimal",
      idSeq: seq,
    });
    session.ingestAcpEvent(
      t1,
      { type: "finished", text: "第一答" },
      "minimal",
    );

    const t2 = session.beginTurn("codex", {
      text: "第二问",
      images: [],
      thinkingLevel: "verbose",
      idSeq: seq,
    });
    session.ingestAcpEvent(
      t2,
      { type: "agentThought", text: "secret thinking" },
      "verbose",
    );
    session.ingestAcpEvent(
      t2,
      { type: "agentMessage", text: "partial garbage" },
      "verbose",
    );
    session.ingestAcpEvent(
      t2,
      { type: "failed", code: "AuthRequired", message: "请先登录 Agent" },
      "verbose",
    );

    const exported = session.exportTurns("codex");
    expect(exported).toHaveLength(2);
    expect(exported[0]?.answer).toBe("第一答");
    expect(exported[1]?.status).toBe("error");
    expect(exported[1]?.answer).toBe("请先登录 Agent");
    expect(exported[1]?.errorHint).toBeTruthy();
    expect(exported[1]?.activities).toEqual([]);
  });

  it("seals agentDraft on interleaved agentThought and plan so Codex-style streams never duplicate earlier text", () => {
    const session = createDawnsightChatSession({
      initialProfileId: "codex",
      presentationMode: "release",
    });
    const seq = { n: 0 };
    const turnId = session.beginTurn("codex", {
      text: "吴贞喜的言行有哪些可疑之处",
      images: [],
      anchorMs: 2_951_000,
      thinkingLevel: "verbose",
      idSeq: seq,
    });

    session.ingestAcpEvent(
      turnId,
      { type: "agentMessage", text: "1. 她急于安排女儿的未来，却没有了解女儿的过去。" },
      "verbose",
    );
    session.ingestAcpEvent(
      turnId,
      { type: "agentThought", text: "double-checking the second motive" },
      "verbose",
    );
    session.ingestAcpEvent(
      turnId,
      { type: "agentMessage", text: "2. 恩雅直接戳穿了两种可能的动机。" },
      "verbose",
    );

    const agentMessages = session
      .getMessages("codex")
      .filter((m) => m.role === "agent");
    expect(agentMessages).toHaveLength(2);
    expect(agentMessages[0]?.text).toBe(
      "1. 她急于安排女儿的未来，却没有了解女儿的过去。",
    );
    expect(agentMessages[1]?.text).toBe("2. 恩雅直接戳穿了两种可能的动机。");
    expect(agentMessages[1]?.text).not.toContain("她急于安排女儿的未来");

    // Plan interruption also starts a clean segment without replaying prior text.
    session.ingestAcpEvent(
      turnId,
      { type: "plan", text: "summarize ending" },
      "verbose",
    );
    session.ingestAcpEvent(
      turnId,
      { type: "agentMessage", text: "3. 综上，表面上是补偿，实则是隔离。" },
      "verbose",
    );
    const afterPlanAgents = session
      .getMessages("codex")
      .filter((m) => m.role === "agent");
    expect(afterPlanAgents).toHaveLength(3);
    expect(afterPlanAgents[2]?.text).toBe("3. 综上，表面上是补偿，实则是隔离。");
    expect(afterPlanAgents[2]?.text).not.toContain("恩雅直接戳穿");
  });

  it("round-trips SQLite ChatTurn snapshots through hydrateTurns and exportTurns without including notices", () => {
    const initialTurns: ChatTurn[] = [
      {
        id: "turn-3-100",
        userText: "梳理本章",
        answer: "本章总结内容",
        status: "done",
        activities: [
          {
            id: "tool-call-1",
            kind: "tool",
            toolCallId: "call-1",
            title: "dawnsight_propose_video_annotation",
            status: "completed",
          },
        ],
        showActivities: true,
        anchorMs: 95_000,
        shortcutTaskId: "chapter_recap",
        evidenceMediaPath: "D:\\video.mp4",
        annotationProposalSaved: true,
      },
    ];
    const session = createDawnsightChatSession({
      initialProfileId: "codex",
      initialTurns,
      presentationMode: "development",
    });
    session.appendNotice("codex", "已保存为批注");
    expect(
      session.getMessages("codex").some((m) => m.role === "system"),
    ).toBe(true);

    const exported = session.exportTurns("codex");
    expect(exported).toHaveLength(1);
    expect(exported[0]).toMatchObject({
      id: "turn-3-100",
      userText: "梳理本章",
      answer: "本章总结内容",
      status: "done",
      anchorMs: 95_000,
      shortcutTaskId: "chapter_recap",
      evidenceMediaPath: "D:\\video.mp4",
      annotationProposalSaved: true,
    });
    expect(session.countDawnsightToolCalls("codex")).toBe(1);
  });
});

it("keeps replay controls only on a live completed answer, outside saved history", () => {
  const session = createDawnsightChatSession({ initialProfileId: "codex" });
  const id = session.beginTurn("codex", {
    text: "为什么？", anchorMs: 42000, images: [], thinkingLevel: "minimal", idSeq: { n: 0 },
  });
  const replay = { id: "local", segments: [], totalMs: 0, omissions: ["原始证据已失效或无法核实"] };
  session.ingestAcpEvent(id, { type: "finished", text: "保留文字解释", replay }, "minimal");
  expect(session.getTurnById(id)).toMatchObject({ answer: "保留文字解释", replay });
  expect(session.exportTurns("codex")[0]).not.toHaveProperty("replay");
  session.hydrateTurns("codex", [{ ...session.exportTurns("codex")[0]!, replay }]);
  expect(session.getTurnById(id)?.replay).toBeUndefined();
});
