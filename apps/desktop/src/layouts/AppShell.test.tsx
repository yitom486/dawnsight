import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { TooltipProvider } from "@dawnsight/ui/tooltip";
import { useUiStore } from "@/features/player";
import { useUpdaterStore, type UpdateInstallOutcome, type UpdaterEvent } from "@/features/updater";

import { AppShell } from "./AppShell";

vi.mock("@tauri-apps/api/app", () => ({
  getVersion: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: vi.fn(),
  revealItemInDir: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@/lib/system", () => ({
  getStartupNotice: vi.fn(async () => null),
  revealLogDir: vi.fn(),
}));

vi.mock("@/features/updater/api", () => ({
  checkForUpdate: vi.fn(),
  downloadAndInstallUpdate: vi.fn(),
  restartToApplyUpdate: vi.fn(),
}));

import { getVersion } from "@tauri-apps/api/app";
import { openUrl } from "@tauri-apps/plugin-opener";
import * as updaterApi from "@/features/updater/api";

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

beforeEach(() => {
  useChatUiStore.setState({
    chatMounted: false,
    chatOpen: false,
    acpResponding: false,
  });
  useUiStore.setState({
    aboutOpen: false,
  });
  useUpdaterStore.getState().resetForTest();
});

describe("AboutDialog", () => {
  it("renders the branded application title bar", () => {
    vi.mocked(getVersion).mockResolvedValue("0.3.0");
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    expect(screen.getByRole("banner", { name: "应用标题栏" })).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Dawnsight" })).toBeInTheDocument();
    expect(screen.getByText("AI Video Reader")).toBeInTheDocument();
  });

  it("shows the runtime version in the about dialog", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.3.0");
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    await waitFor(() => {
      expect(screen.getByText("版本 0.3.0")).toBeInTheDocument();
    });
  });

  it("opens the github repo page from the about dialog", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.4.0");
    vi.mocked(openUrl).mockResolvedValue(undefined);
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    await user.click(await screen.findByRole("button", { name: "GitHub 仓库" }));
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/yitom486/dawnsight",
    );
  });

  it("opens the release page from the about dialog", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.3.0");
    vi.mocked(openUrl).mockResolvedValue(undefined);
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    await user.click(await screen.findByRole("button", { name: "发布页" }));
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/yitom486/dawnsight/releases",
    );
  });

  it("checks for updates in the about dialog and shows up-to-date status", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.4.5");
    vi.mocked(updaterApi.checkForUpdate).mockResolvedValueOnce({
      currentVersion: "0.4.5",
      available: null,
    });
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    await user.click(await screen.findByRole("button", { name: "检查更新" }));
    expect(await screen.findByText("已是最新版本")).toBeInTheDocument();
  });

  it("shows header pill when update is available, displays delta progress, and restarts", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.4.5");
    useUpdaterStore.setState({
      phase: {
        kind: "available",
        info: {
          version: "0.4.6",
          notes: "支持增量更新",
          pubDate: null,
        },
        dismissed: false,
      },
    });
    let emitEvent!: (ev: UpdaterEvent) => void;
    let resolveInstall!: (outcome: UpdateInstallOutcome) => void;
    vi.mocked(updaterApi.downloadAndInstallUpdate).mockImplementationOnce(
      async (_expected, onEvent: (ev: UpdaterEvent) => void) => {
        emitEvent = onEvent;
        onEvent({
          type: "Downloading",
          payload: {
            mode: "delta",
            downloadedBytes: 6_000_000,
            totalDownloadBytes: 12_000_000,
            reusedBytes: 118_000_000,
            totalArtifactBytes: 130_000_000,
          },
        });
        return await new Promise<UpdateInstallOutcome>((resolve) => {
          resolveInstall = resolve;
        });
      },
    );
    vi.mocked(updaterApi.restartToApplyUpdate).mockResolvedValueOnce(undefined);

    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    const pill = screen.getByRole("button", { name: "新版本 0.4.6" });
    await user.click(pill);
    expect(await screen.findByText("发现新版本 v0.4.6")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "立即更新" }));
    expect(await screen.findByText(/已复用本地/)).toBeInTheDocument();

    emitEvent({ type: "ReadyToRestart", payload: { version: "0.4.6" } });
    resolveInstall({
      version: "0.4.6",
      transferMode: "delta",
      downloadedBytes: 12_000_000,
      reusedBytes: 118_000_000,
      totalArtifactBytes: 130_000_000,
      needsRestart: true,
    });
    expect(await screen.findByText("v0.4.6 已准备就绪")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "立即重启" }));
    expect(updaterApi.restartToApplyUpdate).toHaveBeenCalledTimes(1);
  });

  it("renders updater error message without leaking technical details", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.4.5");
    vi.mocked(updaterApi.checkForUpdate).mockRejectedValueOnce({
      code: "CheckFailed",
      message: "无法检查应用更新，请检查网络后重试",
      details: "minisign: invalid base64 stderr",
    });

    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    await user.click(await screen.findByRole("button", { name: "检查更新" }));

    expect(
      await screen.findByText("无法检查应用更新，请检查网络后重试"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/minisign/i)).not.toBeInTheDocument();
  });

  it("closes the about dialog when clicking 知道了 or close button", async () => {
    vi.mocked(getVersion).mockResolvedValue("0.3.0");
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div />
        </AppShell>
      </TooltipProvider>,
    );

    await user.click(screen.getByRole("button", { name: "更多" }));
    await user.click(await screen.findByRole("menuitem", { name: "关于 Dawnsight" }));
    expect(await screen.findByRole("dialog")).toBeInTheDocument();
    expect(useUiStore.getState().aboutOpen).toBe(true);

    await user.click(screen.getByRole("button", { name: "知道了" }));
    await waitFor(() => {
      expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    });
    expect(useUiStore.getState().aboutOpen).toBe(false);
  });
});

describe("AppShell AI entry", () => {
  it("toggles the AI sibling entry without changing the ordinary workspace content", async () => {
    const user = userEvent.setup();
    render(
      <TooltipProvider>
        <AppShell>
          <div data-testid="ordinary-workspace" />
        </AppShell>
      </TooltipProvider>,
    );

    expect(screen.getByTestId("ordinary-workspace")).toBeInTheDocument();
    const toggle = screen.getByRole("button", { name: "打开 AI 对话" });
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("ordinary-workspace")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "收起 AI 对话" }));
    expect(screen.getByRole("button", { name: "打开 AI 对话" })).toHaveAttribute(
      "aria-pressed",
      "false",
    );
  });
});

it.todo("switches between WorkspacePanelFrame and ChatDock siblings with inert focus isolation");
