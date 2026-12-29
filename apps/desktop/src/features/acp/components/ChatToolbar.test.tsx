import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";

import { ChatToolbar } from "./ChatToolbar";

const PROFILES = [
  { id: "codex", name: "Codex（默认）", available: true },
  { id: "claude", name: "Claude", available: false },
];

function renderToolbar(props: Partial<React.ComponentProps<typeof ChatToolbar>> = {}) {
  const callbacks = {
    onSwitchProfile: vi.fn(),
    onQuickNoteOpenChange: vi.fn(),
    onQuickNoteSaved: vi.fn(),
    onNewChat: vi.fn(),
    onOpenHistory: vi.fn(),
    onReconnect: vi.fn(),
  };
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  const ui = (
    <QueryClientProvider client={client}>
      <ChatToolbar
        agentLabel="Codex（默认）"
        connectionState="connected"
        profiles={PROFILES}
        activeProfileId="codex"
        {...callbacks}
        {...props}
      />
    </QueryClientProvider>
  );
  const result = render(ui);
  return { ...callbacks, ...result };
}

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ChatToolbar", () => {
  it("keeps quiet states to a dot but still names them for screen readers", () => {
    renderToolbar({ connectionState: "connecting" });
    expect(screen.getByText("连接中")).toHaveClass("sr-only");
  });

  it("spells out failures next to the agent name", () => {
    renderToolbar({ connectionState: "error" });
    expect(screen.getByText("连接失败")).not.toHaveClass("sr-only");
  });

  it("prefers statusError over statusLine", () => {
    renderToolbar({ statusError: "连接失败：超时", statusLine: "回合进行中…" });
    expect(screen.getByText("连接失败：超时")).toBeInTheDocument();
    expect(screen.queryByText("回合进行中…")).not.toBeInTheDocument();
  });

  it("renders long status text in full without truncation", () => {
    const longError = `连接失败：超时${"错".repeat(40)}NoSpaces${"x".repeat(48)}尾`;
    renderToolbar({ statusError: longError });
    expect(screen.getByText(longError, { exact: false })).toBeInTheDocument();
  });

  it("keeps the chat title, session metadata and quota in on-demand details", async () => {
    const user = userEvent.setup();
    const metadata = ["这集谁最有趣？", "工作目录：D:\\video", "已恢复上次对话记忆", "配额 85%"];
    renderToolbar({
      chatTitle: metadata[0],
      sessionInfo: metadata[1],
      sessionBanner: metadata[2],
      quotaBadge: <span>{metadata[3]}</span>,
    });
    for (const text of metadata) expect(screen.queryByText(text)).toBeNull();
    const more = screen.getByRole("button", { name: "更多对话操作" });
    await user.click(more);
    await user.click(await screen.findByRole("menuitem", { name: "对话详情" }));
    for (const text of metadata) expect(screen.getByText(text)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "收起对话详情" }));
    expect(screen.queryByRole("region", { name: "对话详情" })).toBeNull();
    expect(more).toHaveFocus();
  });

  it("keeps queue updates and actionable background activity visible without opening details", () => {
    const { onSwitchProfile } = renderToolbar({
      busy: true,
      activity: { codex: "正在回答", claude: "新回复" },
      sessionInfo: "工作目录：D:\\video",
      statusLine: "回合进行中…（已排队 2 条）",
    });
    expect(screen.getByText("正在回答")).toHaveClass("sr-only");
    expect(screen.getByText(/已排队 2 条/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Claude.*新回复/ }));
    expect(onSwitchProfile).toHaveBeenCalledWith("claude");
  });

  it("renders a plain label when there is only one profile", () => {
    renderToolbar({ profiles: [PROFILES[0]!], onSwitchProfile: vi.fn() });
    expect(screen.queryByRole("button", { name: "切换 Agent" })).not.toBeInTheDocument();
    expect(screen.getByText("Codex（默认）")).toBeInTheDocument();
  });

  it("switches to another profile exactly once with its id", async () => {
    const user = userEvent.setup();
    const { onSwitchProfile } = renderToolbar({});
    await user.click(screen.getByRole("button", { name: "切换 Agent" }));
    await user.click(await screen.findByRole("menuitem", { name: /Claude/ }));
    expect(onSwitchProfile).toHaveBeenCalledTimes(1);
    expect(onSwitchProfile).toHaveBeenCalledWith("claude");
  });

  it("does not call back for the already-active profile", async () => {
    const user = userEvent.setup();
    const { onSwitchProfile } = renderToolbar({});
    await user.click(screen.getByRole("button", { name: "切换 Agent" }));
    await user.click(await screen.findByRole("menuitem", { name: /Codex/ }));
    expect(onSwitchProfile).not.toHaveBeenCalled();
  });

  it("still offers an unavailable profile (availability is a hint, not a gate)", async () => {
    const user = userEvent.setup();
    const { onSwitchProfile } = renderToolbar({});
    await user.click(screen.getByRole("button", { name: "切换 Agent" }));
    const item = await screen.findByRole("menuitem", { name: /Claude/ });
    expect(item).not.toHaveAttribute("disabled");
    await user.click(item);
    expect(onSwitchProfile).toHaveBeenCalledWith("claude");
  });

  it("keeps the profile switcher available during a turn", async () => {
    const user = userEvent.setup();
    const { onSwitchProfile } = renderToolbar({ busy: true });
    await user.click(screen.getByRole("button", { name: "切换 Agent" }));
    await user.click(await screen.findByRole("menuitem", { name: /Claude/ }));
    expect(onSwitchProfile).toHaveBeenCalledWith("claude");
  });

  it("allows the host to explicitly disable profile changes", async () => {
    const user = userEvent.setup();
    const { onSwitchProfile } = renderToolbar({ switchDisabled: true });
    expect(screen.getByRole("button", { name: "切换 Agent" })).toBeDisabled();
    await user.click(screen.getByRole("button", { name: "切换 Agent" }));
    expect(onSwitchProfile).not.toHaveBeenCalled();
  });

  it("wires history/new/reconnect actions with exact counts", () => {
    const { onNewChat, onOpenHistory, onReconnect } = renderToolbar({
      connectionState: "error",
      historyCount: 12,
    });
    fireEvent.click(screen.getByRole("button", { name: "新建对话" }));
    fireEvent.click(screen.getByRole("button", { name: "历史对话" }));
    fireEvent.click(screen.getByRole("button", { name: "重连" }));
    expect(onNewChat).toHaveBeenCalledTimes(1);
    expect(onOpenHistory).toHaveBeenCalledTimes(1);
    expect(onReconnect).toHaveBeenCalledTimes(1);
    expect(screen.getByText("9+")).toBeInTheDocument();
  });

  it("caps the history badge at 9+ and hides it at zero", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const { rerender } = render(
      <QueryClientProvider client={client}>
        <ChatToolbar
          agentLabel="Codex（默认）"
          connectionState="connected"
          historyCount={0}
          onNewChat={vi.fn()}
          onOpenHistory={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(screen.queryByText("9+")).not.toBeInTheDocument();
    rerender(
      <QueryClientProvider client={client}>
        <ChatToolbar
          agentLabel="Codex（默认）"
          connectionState="connected"
          historyCount={9}
          onNewChat={vi.fn()}
          onOpenHistory={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByText("9")).toBeInTheDocument();
  });

  it("shows reconnect only for idle/error states", () => {
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    const { rerender } = render(
      <QueryClientProvider client={client}>
        <ChatToolbar
          agentLabel="Codex（默认）"
          connectionState="connected"
          onNewChat={vi.fn()}
          onReconnect={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(screen.queryByRole("button", { name: "重连" })).not.toBeInTheDocument();
    rerender(
      <QueryClientProvider client={client}>
        <ChatToolbar
          agentLabel="Codex（默认）"
          connectionState="idle"
          onNewChat={vi.fn()}
          onReconnect={vi.fn()}
        />
      </QueryClientProvider>,
    );
    expect(screen.getByRole("button", { name: "重连" })).toBeInTheDocument();
  });

  it("opens and closes the quick note through the real trigger", async () => {
    const user = userEvent.setup();
    const onQuickNoteOpenChange = vi.fn();
    renderToolbar({ onQuickNoteOpenChange });
    const trigger = screen.getByRole("button", { name: "更多对话操作" });
    expect(trigger.tagName).toBe("BUTTON");
    await user.click(trigger);
    await user.click(await screen.findByRole("menuitem", { name: "快速写批注" }));
    await waitFor(() => expect(onQuickNoteOpenChange).toHaveBeenCalledWith(true));
  });

  it("disables tool actions while busy", () => {
    renderToolbar({ busy: true, connectionState: "error" });
    expect(screen.getByRole("button", { name: "新建对话" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "历史对话" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "重连" })).toBeDisabled();
  });
});
