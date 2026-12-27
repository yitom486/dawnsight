import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { AcpQuestionCard, type AcpQuestion } from "./AcpQuestionCard";

const { invoke, openUrl } = vi.hoisted(() => ({
  invoke: vi.fn().mockResolvedValue(undefined),
  openUrl: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));

const form: AcpQuestion = {
  type: "elicitationRequest", requestId: "elicit_form", mode: "form", message: "选择字幕",
  schema: {
    type: "object", required: ["track"],
    properties: {
      track: { type: "string", title: "字幕轨", enum: ["Japanese", "English"] },
      glossary: { type: "boolean", title: "附术语表" },
    },
  },
};

describe("AcpQuestionCard", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(cleanup);

  it("blocks empty required fields then sends one typed, correlated response", async () => {
    const done = vi.fn();
    render(<AcpQuestionCard profileId="codex" question={form} onDone={done} />);
    fireEvent.click(screen.getByRole("button", { name: "提交回答" }));
    expect(invoke).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent("字幕轨");
    fireEvent.change(screen.getByLabelText(/字幕轨/), { target: { value: "Japanese" } });
    fireEvent.change(screen.getByLabelText("附术语表"), { target: { value: "false" } });
    fireEvent.click(screen.getByRole("button", { name: "提交回答" }));
    await waitFor(() => expect(done).toHaveBeenCalledWith("elicit_form"));
    expect(invoke).toHaveBeenCalledWith("acp_respond_elicitation", {
      profileId: "codex",
      requestId: "elicit_form",
      response: { action: "accept", content: { track: "Japanese", glossary: false } },
    });
  });

  it("never opens a URL implicitly and does not open unsupported schemes", async () => {
    const url = { ...form, mode: "url" as const, url: "https://example.org/verify" };
    const { rerender } = render(<AcpQuestionCard profileId="codex" question={url} onDone={vi.fn()} />);
    expect(openUrl).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "打开链接" }));
    expect(openUrl).toHaveBeenCalledWith("https://example.org/verify");
    rerender(<AcpQuestionCard profileId="codex" question={{ ...url, url: "file:///tmp/private" }} onDone={vi.fn()} />);
    expect(screen.queryByRole("button", { name: "打开链接" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "提交回答" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    await waitFor(() => expect(invoke).toHaveBeenCalledWith("acp_respond_elicitation", {
      profileId: "codex",
      requestId: "elicit_form", response: { action: "cancel" },
    }));
  });
});
