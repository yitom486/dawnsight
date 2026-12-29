import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { useModelCatalogStore } from "@dawnsight/chat-ui/modelCatalogStore";
import { AiAutomationSettingsPanel } from "./AiAutomationSettingsPanel";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));

const status = {
  available: true,
  activeProfileId: "codex",
  profiles: [{ id: "codex", name: "ChatGPT", kind: "Codex", available: true }],
  codexPath: "/local/bin/codex",
  sessionModelOptions: {
    currentModelId: "small",
    models: [{ value: "small", name: "Small" }],
    reasoningEfforts: [],
  },
};

function renderSettings() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <AiAutomationSettingsPanel />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
  invoke.mockReset();
  useAcpProfilesStore.setState(useAcpProfilesStore.getInitialState(), true);
  useAcpSettingsStore.setState(useAcpSettingsStore.getInitialState(), true);
  useModelCatalogStore.setState(useModelCatalogStore.getInitialState(), true);
});

describe("AI 与自动化", () => {
  it("shows privacy controls immediately and keeps technical options behind one keyboard toggle", async () => {
    const user = userEvent.setup();
    invoke.mockResolvedValue(status);
    renderSettings();

    const vision = await screen.findByRole("switch", { name: "允许助手截取画面" });
    expect(screen.getByLabelText("Agent")).toHaveValue("codex");
    expect(screen.getByText(/可用模型 1 个/)).toBeVisible();
    const clips = screen.getByLabelText("原生音视频片段");
    expect(clips).toHaveAccessibleDescription(/60 秒.*20 秒.*重连/);
    await user.selectOptions(clips, "deny");
    await user.click(vision);
    expect(useAcpSettingsStore.getState()).toMatchObject({
      allowVideoClips: false,
      visionCapable: false,
    });
    expect(vision).toHaveAccessibleDescription(/新建对话/);
    expect(screen.queryByText(/本机 Codex 路径/)).not.toBeInTheDocument();
    const advanced = screen.getByRole("button", { name: "高级设置" });
    advanced.focus();
    await user.keyboard(" ");
    expect(screen.getByText(/本机 Codex 路径/)).toBeVisible();
    await user.selectOptions(screen.getByLabelText("Code Mode 工具编排"), "off");
    await user.click(advanced);
    expect(advanced).toHaveAttribute("aria-expanded", "false");
    expect(useAcpSettingsStore.getState().codeMode).toBe("off");
    expect(invoke.mock.calls.every(([command]) => command === "acp_status")).toBe(true);
  });

  it("offers six chat spoiler presets without granting clip access or connecting an agent", async () => {
    const user = userEvent.setup();
    invoke.mockResolvedValue(status);
    useAcpSettingsStore.getState().patchSettings({ visionCapable: false, allowVideoClips: false });
    renderSettings();
    const choice = await screen.findByLabelText("普通问答防剧透范围");
    expect(choice).toHaveValue("standard");
    expect(choice.querySelectorAll("option")).toHaveLength(6);
    for (const spoilerPreset of ["noPreview", "strict", "standard", "relaxed", "episode", "series"]) {
      await user.selectOptions(choice, spoilerPreset);
      expect(useAcpSettingsStore.getState()).toMatchObject({
        spoilerPreset, visionCapable: false, allowVideoClips: false, transcriptWindowPreset: "standard",
      });
    }
    expect(choice).toHaveAccessibleDescription(/后续剧集.*已排队/);
    expect(invoke.mock.calls.every(([command]) => command === "acp_status")).toBe(true);
  });

  it("shows a retry without exposing technical details when reading settings fails", async () => {
    const user = userEvent.setup();
    invoke.mockRejectedValueOnce({
      code: "Unavailable", message: "暂时无法读取助手配置", details: "/private/diagnostics",
    }).mockResolvedValue(status);
    renderSettings();
    expect(await screen.findByRole("alert")).toHaveTextContent("暂时无法读取助手配置");
    expect(screen.queryByText(/diagnostics/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByLabelText("思考展示")).toBeVisible();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });
});
