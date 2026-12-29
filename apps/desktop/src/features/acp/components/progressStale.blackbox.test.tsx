import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import userEvent from "@testing-library/user-event";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { useAcpSessionStore } from "@dawnsight/chat-ui/acpSessionStore";

import { AcpPanel } from "./AcpPanel";
import { resetChatStoreEphemeralState } from "../chatRestore";

type ChannelHandler = { onmessage: ((event: unknown) => void) | null };

const { channels } = vi.hoisted(() => ({
  channels: [] as ChannelHandler[],
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage: ((event: unknown) => void) | null = null;
    constructor() {
      channels.push(this);
    }
  },
}));

import { invoke } from "@tauri-apps/api/core";

const mockStatus = {
  available: true,
  adapterFound: true,
  codexFound: true,
  activeProfileId: "codex",
  profiles: [],
  message: "ok",
  sessionActive: false,
  busy: false,
};

function renderPanel() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <AcpPanel />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  channels.length = 0;
  localStorage.clear();
  resetChatStoreEphemeralState();
  useAcpSessionStore.setState({ savedSessions: {} });
  useAcpProfilesStore.setState({ activeProfileId: "codex" });
  usePlayerStore.setState({ currentFile: null, status: "Idle" });
  vi.mocked(invoke).mockImplementation((cmd: string) => {
    if (cmd === "acp_status") return Promise.resolve(mockStatus);
    if (cmd === "acp_connect") return Promise.resolve(null);
    // 发送后挂起：回合结束靠 Channel 事件推进，mutation 保持 pending。
    if (cmd === "acp_prompt") return new Promise(() => {});
    return Promise.resolve(null);
  });
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("progress ownership blackbox: late events never resurrect stale text", () => {
  it("offers native steering only with a live token and never cancels or queues", async () => {
    renderPanel();
    await screen.findByText("已连接");
    const idle = screen.getByPlaceholderText(/输入问题/);
    fireEvent.change(idle, { target: { value: "请总结一下" } });
    fireEvent.keyDown(idle, { key: "Enter" });
    await waitFor(() => expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "acp_prompt")).toHaveLength(1));
    const promptChannel = channels[channels.length - 1];
    const composer = screen.getByPlaceholderText(/回复进行中/);
    expect(screen.queryByRole("button", { name: "纠偏当前回合" })).toBeNull();

    await act(async () => promptChannel?.onmessage?.({ type: "steeringReady", turnToken: "native-turn-1" }));
    fireEvent.change(composer, { target: { value: "只看这一章" } });
    fireEvent.click(screen.getByRole("button", { name: "纠偏当前回合" }));
    await waitFor(() => expect(composer).toHaveValue(""));
    expect(invoke).toHaveBeenCalledWith("acp_steer", { profileId: "codex", turnToken: "native-turn-1", text: "只看这一章" });
    expect(vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "acp_prompt")).toHaveLength(1);
    expect(invoke).not.toHaveBeenCalledWith("acp_cancel");

    await act(async () => {
      promptChannel?.onmessage?.({ type: "finished", text: "纠偏回合结束" });
      promptChannel?.onmessage?.({ type: "steeringReady", turnToken: "late-token" });
    });
    expect(screen.queryByRole("button", { name: "纠偏当前回合" })).toBeNull();
  });

  it("turns a completed evidence payload into an OpenUI card bound to the video at send time", async () => {
    const source = "/videos/evidence.mp4";
    usePlayerStore.setState({ currentFile: source, status: "Paused", durationMs: 60_000 });
    renderPanel();
    await screen.findByText("已连接");
    const composer = screen.getByPlaceholderText(/输入问题/);
    fireEvent.change(composer, { target: { value: "给我一张章节证据卡" } });
    fireEvent.keyDown(composer, { key: "Enter", shiftKey: false });
    await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "acp_prompt")).toBe(true));
    const channel = channels[channels.length - 1];
    await act(async () => {
      channel?.onmessage?.({ type: "finished", text: JSON.stringify({
        version: "chapter_recap.v1", summary: "试图达成共识",
        evidence: [{ text: "可核对的台词摘录", ref: "[00:12]" }],
      }) });
    });
    const evidence = await screen.findByRole("region", { name: "章节证据" }, { timeout: 10_000 });
    expect(evidence.querySelector("[data-chat-open-ui]")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "跳转到 [00:12]" })).toBeInTheDocument();
    await act(async () => { usePlayerStore.setState({ currentFile: "/videos/other.mp4" }); });
    expect(screen.queryByRole("button", { name: "跳转到 [00:12]" })).not.toBeInTheDocument();
  });

  it("ignores a progress event arriving after its run finished", async () => {
    renderPanel();
    await waitFor(() => {
      expect(screen.getByText("已连接")).toBeInTheDocument();
    });

    // 真实发送一轮。
    const composer = screen.getByPlaceholderText(/输入问题/);
    fireEvent.change(composer, { target: { value: "请总结一下" } });
    fireEvent.keyDown(composer, { key: "Enter", shiftKey: false });
    await waitFor(() => {
      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "acp_prompt"),
      ).toHaveLength(1);
    });
    const promptChannel = channels[channels.length - 1];
    expect(promptChannel?.onmessage).toBeTypeOf("function");

    // 运行中进度正常显示。
    await act(async () => {
      promptChannel?.onmessage?.({ type: "progress", message: "正在发送问题…" });
    });
    expect(await screen.findByText("正在发送问题…")).toBeInTheDocument();

    // 回答落定：行清掉。
    await act(async () => {
      promptChannel?.onmessage?.({ type: "finished", text: "答完了" });
    });
    await waitFor(() => {
      expect(screen.queryByText("正在发送问题…")).not.toBeInTheDocument();
    });

    // 同一轮的迟到 progress（乱序送达）：不许复活旧文案。
    await act(async () => {
      promptChannel?.onmessage?.({ type: "progress", message: "正在发送问题…" });
    });
    await waitFor(() => {
      expect(screen.queryByText("正在发送问题…")).not.toBeInTheDocument();
    });
    // 气泡内容不受影响。
    expect(screen.getByText("答完了")).toBeInTheDocument();
  });

  it("surfaces a providerNotice emitted during acp_connect", async () => {
    let settleConnect!: () => void;
    const connectPromise = new Promise<null>((resolve) => {
      settleConnect = () => resolve(null);
    });
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "acp_status") return Promise.resolve(mockStatus);
      if (cmd === "acp_connect") return connectPromise;
      if (cmd === "acp_prompt") return new Promise(() => {});
      return Promise.resolve(null);
    });

    renderPanel();
    await waitFor(() => {
      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "acp_connect"),
      ).toHaveLength(1);
    });
    const connectChannel = channels[channels.length - 1];
    expect(connectChannel?.onmessage).toBeTypeOf("function");

    await act(async () => {
      connectChannel?.onmessage?.({ type: "providerNotice", kind: "quota" });
    });
    expect(
      await screen.findByText("Agent 提示额度受限，请查看用量"),
    ).toBeInTheDocument();

    await act(async () => {
      settleConnect();
    });
    await screen.findByText("已连接");
    expect(
      screen.getByText("Agent 提示额度受限，请查看用量"),
    ).toBeInTheDocument();
  });
});

it("only a completed host offer can start replay, and only after a user click", async () => {
  usePlayerStore.setState({
    currentFile: "/videos/episode.mp4", status: "Paused",
    currentTimeMs: 30000, durationMs: 60000,
  });
  renderPanel();
  await screen.findByText("已连接");
  const composer = screen.getByPlaceholderText(/输入问题/);
  fireEvent.change(composer, { target: { value: "她为什么留下？" } });
  fireEvent.keyDown(composer, { key: "Enter" });
  await waitFor(() => expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "acp_prompt")).toBe(true));
  const channel = channels[channels.length - 1];
  const text = [
    "她决定留下。",
    "```gen-ui",
    JSON.stringify({ meta: { root: "line" } }),
    JSON.stringify({ id: "line", type: "VideoMoment", props: {
      startMs: 12000, label: "决定留下", quote: "我不走了。", sourceRef: "turn:1",
    } }),
    "```",
  ].join("\n");
  await act(async () => channel?.onmessage?.({ type: "agentMessage", text }));
  expect(screen.queryByText(/看原片/)).toBeNull();
  await act(async () => channel?.onmessage?.({
    type: "finished", text, stopReason: "end_turn",
    replay: {
      id: "host-plan", totalMs: 2000, omissions: [],
      segments: [{ startMs: 12000, endMs: 14000, quote: "我不走了。" }],
    },
  }));
  const play = await screen.findByRole("button", { name: /看原片 · 1 段/ });
  expect(vi.mocked(invoke).mock.calls.some(([cmd]) =>
    ["player_seek", "player_play", "player_start_replay"].includes(cmd))).toBe(false);
  fireEvent.click(play);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("player_start_replay", { id: "host-plan", index: null }));
});

it("uses the draft focus but validates the live revision when sending a visual question", async () => {
  usePlayerStore.setState({
    currentFile: "/film.mkv", status: "Paused", durationMs: 9000, currentTimeMs: 1500, revision: 7,
  });
  renderPanel();
  await screen.findByText("已连接");
  const user = userEvent.setup();
  const action = screen.getByRole("button", { name: "画面提问" });
  act(() => usePlayerStore.setState({ isSeeking: true }));
  expect(action).toBeDisabled();
  act(() => usePlayerStore.setState({ isSeeking: false }));
  fireEvent.change(screen.getByPlaceholderText(/输入问题/), { target: { value: "他拿了什么？" } });
  const prompts = () => vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "acp_prompt");
  await user.click(action);
  const recent = await screen.findByRole("menuitem", { name: "分析刚才画面 · 发送 4 帧" });
  act(() => usePlayerStore.setState({ currentTimeMs: 5300, revision: 8 }));
  expect(prompts()).toHaveLength(0);
  await user.click(recent);
  await waitFor(() => expect(prompts()).toHaveLength(1));
  expect(prompts()[0][1]).toMatchObject({
    text: "他拿了什么？", visualRevision: 8, images: [],
    context: { mediaPath: "/film.mkv", positionMs: 1500 },
  });
  expect(prompts()[0][1]).not.toHaveProperty("visualRecall");
  expect(action).toBeDisabled();
  fireEvent.click(action);
  expect(prompts()).toHaveLength(1);
});

it("requests earlier watched frames explicitly and locks both actions for the turn", async () => {
  usePlayerStore.setState({
    currentFile: "/film.mkv", status: "Paused", durationMs: 140000, currentTimeMs: 138000, revision: 9,
  });
  renderPanel();
  await screen.findByText("已连接");
  const user = userEvent.setup();
  const action = screen.getByRole("button", { name: "画面提问" });
  fireEvent.change(screen.getByPlaceholderText(/输入问题/), { target: { value: "还是同一辆车吗？" } });
  await user.click(action);
  await user.click(await screen.findByRole("menuitem", { name: "找相似画面 · 发送 4 帧" }));
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("acp_prompt", expect.objectContaining({
    text: "还是同一辆车吗？", visualRevision: 9, visualRecall: true, images: [],
    context: expect.objectContaining({ mediaPath: "/film.mkv", positionMs: 138000 }),
  })));
  expect(action).toBeDisabled();
  expect(screen.queryByRole("menuitem", { name: /找相似画面/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: /分析刚才画面/ })).not.toBeInTheDocument();
});

it("keeps a draft on its original episode until explicitly rebound", async () => {
  usePlayerStore.setState({ currentFile: "/A.mkv", status: "Paused", currentTimeMs: 850000 });
  renderPanel();
  await screen.findByText("已连接");
  const input = screen.getByPlaceholderText(/输入问题/);
  fireEvent.change(input, { target: { value: "为什么？" } });
  act(() => usePlayerStore.setState({ currentFile: "/B.mkv", currentTimeMs: 3000 }));
  fireEvent.keyDown(input, { key: "Enter" });
  expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "acp_prompt")).toBe(false);
  expect(input).toHaveValue("为什么？");
  fireEvent.click(screen.getByText("改问当前内容"));
  act(() => usePlayerStore.setState({ currentTimeMs: 5500 }));
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("acp_prompt", expect.objectContaining({
    context: expect.objectContaining({ mediaPath: "/B.mkv", positionMs: 3000 }),
  })));
});
