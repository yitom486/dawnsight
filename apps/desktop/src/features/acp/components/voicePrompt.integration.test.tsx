import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { useAcpSessionStore } from "@dawnsight/chat-ui/acpSessionStore";
import { useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { flushChatRestore, resetChatStoreEphemeralState } from "../chatRestore";
import { usePlayerStore } from "@/features/player";
import { AcpPanel } from "./AcpPanel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class { onmessage: ((event: unknown) => void) | null = null; },
}));

const recording = "temporary-recording-not-for-history";
const calls = (cmd: string) => vi.mocked(invoke).mock.calls.filter(([name]) => name === cmd);
const click = (name: string) => fireEvent.click(screen.getByRole("button", { name }));
const profiles = [
  { id: "codex", name: "ChatGPT", kind: "Codex", command: "codex", available: true },
  { id: "antigravity", name: "Antigravity", kind: "Custom", command: "other", available: true },
];

beforeEach(() => {
  resetChatStoreEphemeralState();
  usePlayerStore.setState({ currentFile: "/movie.mp4", status: "Paused", currentTimeMs: 26000 });
  useAcpProfilesStore.setState({ activeProfileId: "codex", profiles: [] });
  useAcpSessionStore.setState({ savedSessions: {} });
  useAcpSettingsStore.setState({ modelId: "", reasoningEffort: "" });
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "acp_status") {
      const profile = (args as { profiles: { activeProfileId: string } }).profiles.activeProfileId;
      return {
        available: true, activeProfileId: profile, profiles,
        sessionActive: true, liveProfileId: profile, liveSessionId: profile + "-thread", liveCwd: "/workspace/test",
        sessionModelOptions: { models: [], reasoningEfforts: [], currentModelId: "voice-model" },
        audioPrompts: profile === "codex",
      };
    }
    if (cmd === "asr_status") return { available: true, models: [{ id: "tiny" }] };
    if (cmd === "voice_stop") {
      return (args as { mode: string }).mode === "audio"
        ? { audioBase64: recording, durationMs: 700 }
        : { text: "请解释这句", durationMs: 700 };
    }
    if (cmd === "acp_prompt") {
      const channel = (args as { onEvent: { onmessage: (e: unknown) => void } }).onEvent;
      channel.onmessage({ type: "finished", text: "已收到" });
      return "已收到";
    }
    return null;
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity } } });
  render(<QueryClientProvider client={client}><AcpPanel /></QueryClientProvider>);
});
afterEach(() => {
  cleanup();
  resetChatStoreEphemeralState();
  vi.resetAllMocks();
  localStorage.clear();
});

async function prepareAudio() {
  const input = await screen.findByPlaceholderText(/输入问题/);
  fireEvent.change(input, { target: { value: "听一下这段" } });
  click("语音输入");
  fireEvent.change(screen.getByLabelText("语音输入方式"), { target: { value: "audio" } });
  click("开始录音");
  fireEvent.click(await screen.findByText("停止录音"));
  await screen.findByText(/未发送/);
  expect(calls("acp_prompt")).toHaveLength(0);
}

it("submits to the explicit live thread and model only, with a text-only chat snapshot", async () => {
  await prepareAudio();
  click("发送原声");
  await waitFor(() => expect(calls("acp_prompt")).toHaveLength(1));
  expect(calls("acp_prompt")[0]?.[1]).toMatchObject({
    text: "听一下这段",
    profileId: "codex",
    recording: { data: recording, sessionId: "codex-thread", modelId: "voice-model" },
  });
  await screen.findByText("已收到");
  await act(async () => flushChatRestore());
  const snapshots = JSON.stringify(calls("chat_snapshot_upsert"));
  expect(snapshots).toContain("语音消息");
  expect(snapshots).toContain("codex-thread");
  expect(calls("acp_connect")).toHaveLength(0);
  expect(snapshots).not.toContain(recording);
  expect(JSON.stringify(localStorage)).not.toContain(recording);
});

it("drops an unsent clip on hot switch, restores the draft, and sends no audio on text submit", async () => {
  await prepareAudio();
  act(() => useAcpProfilesStore.getState().switchActiveProfileId("antigravity"));
  expect(screen.queryByText(/未发送/)).toBeNull();
  expect(await screen.findByPlaceholderText(/输入问题/)).toHaveValue("");
  act(() => useAcpProfilesStore.getState().switchActiveProfileId("codex"));
  const input = await screen.findByPlaceholderText(/输入问题/);
  expect(input).toHaveValue("听一下这段");
  expect(screen.queryByText(/未发送/)).toBeNull();
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(calls("acp_prompt")).toHaveLength(1));
  expect(calls("acp_prompt")[0]?.[1]).not.toHaveProperty("recording");
});

it("keeps dictation in the draft until the user edits and sends it as text", async () => {
  const input = await screen.findByPlaceholderText(/输入问题/);
  click("语音输入");
  await screen.findByLabelText("语音转写模型");
  click("开始录音");
  const stop = await screen.findByText("停止并转写");
  act(() => usePlayerStore.setState({ currentTimeMs: 45000 }));
  fireEvent.click(stop);
  await waitFor(() => expect(input).toHaveValue("请解释这句"));
  expect(calls("acp_prompt")).toHaveLength(0);
  fireEvent.change(input, { target: { value: "请解释这句话。" } });
  click("发送");
  await waitFor(() => expect(calls("acp_prompt")).toHaveLength(1));
  const request = calls("acp_prompt")[0]?.[1];
  expect(request).toMatchObject({ text: "请解释这句话。", profileId: "codex", context: { positionMs: 26000 } });
  expect(request).not.toHaveProperty("recording");
});

it("anchors audio-only questions when recording actually starts", async () => {
  await screen.findByPlaceholderText(/输入问题/);
  click("语音输入");
  fireEvent.change(screen.getByLabelText("语音输入方式"), { target: { value: "audio" } });
  click("开始录音");
  const stop = await screen.findByText("停止录音");
  act(() => usePlayerStore.setState({ currentTimeMs: 41000 }));
  fireEvent.click(stop);
  await screen.findByText(/未发送/);
  click("发送原声");
  await waitFor(() => expect(calls("acp_prompt")[0]?.[1]).toMatchObject({
    context: { positionMs: 26000, mediaPath: "/movie.mp4" },
  }));
});

it("keeps the ordinary draft intact while running a shortcut at its own position", async () => {
  const input = await screen.findByPlaceholderText(/输入问题/);
  fireEvent.change(input, { target: { value: "原问题" } });
  act(() => usePlayerStore.setState({ currentTimeMs: 38000 }));
  const toggle = screen.queryByRole("button", { name: "展开观剧助手" });
  if (toggle) fireEvent.click(toggle);
  click("本段总结");
  await waitFor(() => expect(calls("acp_prompt")[0]?.[1]).toMatchObject({
    taskId: "chapter_recap", context: { positionMs: 38000 },
  }));
  await screen.findByText("已收到");
  expect(input).toHaveValue("原问题");
  act(() => usePlayerStore.setState({ currentTimeMs: 59000 }));
  fireEvent.keyDown(input, { key: "Enter" });
  await waitFor(() => expect(calls("acp_prompt")[1]?.[1]).toMatchObject({
    text: "原问题", context: { positionMs: 26000 },
  }));
});
