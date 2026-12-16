import { describe, expect, it } from "vitest";

import { hintForAcpFailure } from "@dawnsight/chat-ui/failureHints";

describe("hintForAcpFailure", () => {
  it("returns actionable Chinese hints without tool names", () => {
    const hint = hintForAcpFailure("ProtocolError");
    expect(hint).toMatch(/新建对话/);
    expect(hint).not.toMatch(/JSON|stderr/i);
    expect(hintForAcpFailure("VisualUnavailable")).toMatch(/未向 Agent 发送/);
    const auth = hintForAcpFailure("NotConfigured");
    expect(auth).toMatch(/codex login|登录/);
    expect(hintForAcpFailure("WorkspaceUnavailable")).toMatch(/重新打开|工作目录/);
  });
});
