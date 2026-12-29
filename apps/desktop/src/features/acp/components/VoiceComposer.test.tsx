import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { type ComponentProps } from "react";
import { VoiceComposer } from "./VoiceComposer";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

type Settings = Partial<ComponentProps<typeof VoiceComposer>>;
const button = (name: string) => screen.getByRole("button", { name });
const click = (name: string) => fireEvent.click(button(name));
const input = () => screen.getByPlaceholderText("输入问题…");
const calls = (command: string) => vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === command);
const recording = { durationMs: 1320, audioBase64: "test-audio" };
const local = { available: true, models: [{ id: "base" }, { id: "large" }] };

function mount(settings: Settings = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { gcTime: Infinity } } });
  const onChange = vi.fn();
  const onSend = vi.fn();
  const onSendAudio = vi.fn();
  const view = (next: Settings) => (
    <QueryClientProvider client={client}>
      <VoiceComposer
        active
        scopeKey="gpt/first"
        nativeAudio
        value="已有草稿"
        onChange={onChange}
        onSend={onSend}
        onSendAudio={onSendAudio}
        {...settings}
        {...next}
      />
    </QueryClientProvider>
  );
  const result = render(view({}));
  return { onChange, onSend, onSendAudio, update: (next: Settings) => result.rerender(view(next)) };
}

async function open(mode: "local" | "audio" = "local") {
  click("语音输入");
  if (mode === "audio") {
    fireEvent.change(screen.getByLabelText("语音输入方式"), { target: { value: mode } });
  } else {
    await screen.findByLabelText("语音转写模型");
  }
}

beforeEach(() => {
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "asr_status") return local;
    if (cmd === "voice_stop") {
      return (args as { mode: string }).mode === "local"
        ? { text: "  角色是谁？  ", durationMs: 1000 }
        : recording;
    }
    return null;
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  localStorage.clear();
  vi.useRealTimers();
  vi.resetAllMocks();
});

it("keeps local dictation editable offline, appends to the latest draft and never auto-sends", async () => {
  const { onChange, onSend, onSendAudio, update } = mount({ disabled: true });
  expect(invoke).not.toHaveBeenCalled();
  await open();
  expect(calls("voice_start")).toHaveLength(0);
  expect(screen.getByLabelText("语音输入方式")).toHaveValue("local");
  fireEvent.change(screen.getByLabelText("语音转写模型"), { target: { value: "large" } });
  click("开始录音");
  await screen.findByText("停止并转写");
  update({ value: "新草稿" });
  click("停止并转写");
  await waitFor(() => expect(onChange).toHaveBeenCalledWith("新草稿\n角色是谁？"));
  expect(calls("voice_stop")).toEqual([["voice_stop", {
    requestId: expect.any(String), mode: "local", modelId: "large",
  }]]);
  expect(input()).toBeEnabled();
  expect(button("发送")).toBeDisabled();
  fireEvent.keyDown(input(), { key: "Enter" });
  expect(onSend).not.toHaveBeenCalled();
  expect(onSendAudio).not.toHaveBeenCalled();
  cleanup();
  mount();
  await open();
  expect(screen.getByLabelText("语音转写模型")).toHaveValue("large");
  expect(JSON.stringify(localStorage)).not.toContain("角色是谁");
});

it("lets the user inspect and dismiss visual actions by keyboard without submitting", async () => {
  const user = userEvent.setup();
  const onVisual = vi.fn();
  const { onSend, update } = mount();
  expect(screen.queryByRole("button", { name: "画面提问" })).not.toBeInTheDocument();
  update({ visual: { ready: true, onSend: onVisual } });
  const trigger = button("画面提问");
  trigger.focus();
  await user.keyboard("{Enter}");
  expect(await screen.findByRole("menuitem", { name: "分析刚才画面 · 发送 4 帧" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "找相似画面 · 发送 4 帧" })).toBeInTheDocument();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(trigger).toHaveFocus());
  expect(onVisual).not.toHaveBeenCalled();
  expect(onSend).not.toHaveBeenCalled();
});

it("requires a separate confirmation for raw audio and never stores it or sends it on Enter", async () => {
  const onVisual = vi.fn();
  const { onChange, onSend, onSendAudio } = mount({ visual: { ready: true, onSend: onVisual } });
  await open("audio");
  click("开始录音");
  await screen.findByText("停止录音");
  expect(button("画面提问")).toBeDisabled();
  click("停止录音");
  await screen.findByText(/未发送/);
  expect(button("画面提问")).toBeDisabled();
  expect(calls("voice_stop")[0]?.[1]).toMatchObject({ mode: "audio", modelId: null });
  fireEvent.keyDown(input(), { key: "Enter" });
  expect(button("发送")).toBeDisabled();
  expect(onSend).not.toHaveBeenCalled();
  expect(onSendAudio).not.toHaveBeenCalled();
  expect(onChange).not.toHaveBeenCalled();
  expect(JSON.stringify(localStorage)).not.toContain(recording.audioBase64);
  click("发送原声");
  expect(onSendAudio).toHaveBeenCalledExactlyOnceWith(recording.audioBase64);
  expect(onVisual).not.toHaveBeenCalled();
  expect(button("画面提问")).toBeEnabled();
  expect(screen.queryByText(/未发送/)).toBeNull();
});

function mockPreview() {
  const audio = {
    src: "",
    play: vi.fn(async () => {}),
    pause: vi.fn(),
    removeAttribute: vi.fn(),
    load: vi.fn(),
    onended: null as (() => void) | null,
    onerror: null as (() => void) | null,
  };
  vi.stubGlobal("Audio", vi.fn(function () { return audio; }));
  return audio;
}

async function recordAudio() {
  await open("audio");
  click("开始录音");
  await screen.findByText("停止录音");
  click("停止录音");
  await screen.findByText(/未发送/);
}

it("previews only on request and still needs explicit confirmation after listening", async () => {
  const audio = mockPreview();
  const { onSend, onSendAudio } = mount();
  await recordAudio();
  expect(audio.play).not.toHaveBeenCalled();
  click("试听原声");
  expect(audio.src).toBe("data:audio/wav;base64," + recording.audioBase64);
  expect(audio.play).toHaveBeenCalledOnce();
  click("停止试听");
  expect(audio.pause).toHaveBeenCalledOnce();
  expect(audio.removeAttribute).toHaveBeenCalledWith("src");
  click("试听原声");
  act(() => audio.onended?.());
  expect(button("试听原声")).toBeEnabled();
  expect(onSendAudio).not.toHaveBeenCalled();
  expect(onSend).not.toHaveBeenCalled();
  expect(JSON.stringify(localStorage)).not.toContain(recording.audioBase64);
  click("试听原声");
  click("发送原声");
  expect(audio.pause).toHaveBeenCalledTimes(3);
  expect(onSendAudio).toHaveBeenCalledExactlyOnceWith(recording.audioBase64);
});

it.each(["discard", "switch", "close"])("releases the preview on %s and ignores a late failure", async (reason) => {
  const audio = mockPreview();
  let fail = () => {};
  audio.play.mockImplementationOnce(() => new Promise<void>((_, reject) => {
    fail = () => reject(new Error("private device"));
  }));
  const { update, onSendAudio } = mount();
  await recordAudio();
  click("试听原声");
  if (reason === "discard") click("丢弃录音");
  if (reason === "switch") update({ scopeKey: "other" });
  if (reason === "close") update({ active: false });
  await act(async () => fail());
  expect(audio.pause).toHaveBeenCalledOnce();
  expect(audio.removeAttribute).toHaveBeenCalledWith("src");
  expect(audio.onended).toBeNull();
  expect(audio.onerror).toBeNull();
  expect(screen.queryByRole("alert")).toBeNull();
  expect(screen.queryByText(/未发送/)).toBeNull();
  expect(onSendAudio).not.toHaveBeenCalled();
});

it("lets the user retry a failed preview without exposing device details or sending the clip", async () => {
  const audio = mockPreview();
  audio.play.mockRejectedValueOnce(new Error("/dev/private"));
  const { onSendAudio } = mount();
  await recordAudio();
  click("试听原声");
  expect(await screen.findByRole("alert")).toHaveTextContent("无法试听");
  expect(screen.queryByText(/private/)).toBeNull();
  click("试听原声");
  expect(screen.queryByRole("alert")).toBeNull();
  expect(audio.play).toHaveBeenCalledTimes(2);
  expect(onSendAudio).not.toHaveBeenCalled();
});

it("does not silently replace a removed local model with the default one", async () => {
  mount();
  await open();
  fireEvent.change(screen.getByLabelText("语音转写模型"), { target: { value: "large" } });
  cleanup();
  vi.mocked(invoke).mockResolvedValueOnce({ available: true, models: [{ id: "base" }] });
  mount();
  await open();
  expect(button("开始录音")).toBeDisabled();
  expect(screen.getByText(/请重新选择转写模型/)).toBeInTheDocument();
  expect(calls("voice_start")).toHaveLength(0);
  fireEvent.change(screen.getByLabelText("语音转写模型"), { target: { value: "" } });
  click("开始录音");
  await screen.findByText("停止并转写");
  click("停止并转写");
  await screen.findByText("开始录音");
  expect(calls("voice_stop")[0]?.[1]).toMatchObject({ mode: "local", modelId: null });
});

it.each([
  { nativeAudio: false },
  { disabled: true },
  { attachments: [{ id: "a", mimeType: "image/png", dataUrl: "data:image/png;base64,AA==" }] },
])("does not open the mic or silently change the selected native mode when blocked %j", async (settings) => {
  mount(settings);
  await open("audio");
  expect(button("开始录音")).toBeDisabled();
  click("开始录音");
  expect(calls("voice_start")).toHaveLength(0);
});

it("drops a recorded attachment when its target model becomes unsupported", async () => {
  const { onSendAudio, update } = mount();
  await open("audio");
  click("开始录音");
  await screen.findByText("停止录音");
  click("停止录音");
  await screen.findByText(/未发送/);
  update({ nativeAudio: false });
  update({ nativeAudio: true });
  expect(screen.queryByText(/未发送/)).toBeNull();
  expect(onSendAudio).not.toHaveBeenCalled();
});

it("cancels a pending microphone permission on hide and releases it again on late success", async () => {
  const { update } = mount();
  await open();
  let grant = () => {};
  vi.mocked(invoke).mockImplementationOnce(() => new Promise((resolve) => {
    grant = () => resolve(null);
  }));
  click("开始录音");
  const args = calls("voice_start")[0]?.[1];
  update({ active: false });
  expect(invoke).toHaveBeenCalledWith("voice_cancel", args);
  await act(async () => grant());
  expect(calls("voice_cancel")).toHaveLength(2);
  expect(calls("voice_stop")).toHaveLength(0);
});

it("rejects a late local transcript across a switch away and back", async () => {
  const { update, onChange } = mount();
  await open();
  click("开始录音");
  await screen.findByText("停止并转写");
  let finish = () => {};
  vi.mocked(invoke).mockImplementationOnce(() => new Promise((resolve) => {
    finish = () => resolve({ durationMs: 3000, text: "迟到的内容" });
  }));
  click("停止并转写");
  update({ scopeKey: "antigravity/second" });
  update({ scopeKey: "gpt/first" });
  expect(invoke).toHaveBeenCalledWith("voice_cancel", calls("voice_start")[0]?.[1]);
  await act(async () => finish());
  expect(onChange).not.toHaveBeenCalled();
  expect(screen.queryByText(/正在本地转写/)).toBeNull();
});

it("stops after one minute and discards unsent audio on request", async () => {
  const { onSendAudio } = mount();
  await open("audio");
  vi.useFakeTimers();
  await act(async () => { click("开始录音"); });
  await act(async () => { await vi.advanceTimersByTimeAsync(59_000); });
  expect(screen.getByText(/录音中/)).toHaveTextContent("0:59");
  expect(calls("voice_stop")).toHaveLength(0);
  await act(async () => { await vi.advanceTimersByTimeAsync(1_000); });
  expect(calls("voice_stop")).toHaveLength(1);
  click("丢弃录音");
  expect(onSendAudio).not.toHaveBeenCalled();
  expect(button("发送")).toBeEnabled();
});

it("does not fall back to sending audio when the local model is unavailable", async () => {
  vi.mocked(invoke).mockResolvedValueOnce({ available: false, installSupported: true, models: [] });
  mount();
  click("语音输入");
  await screen.findByText(/安装语音转写组件/);
  expect(button("开始录音")).toBeDisabled();
  expect(calls("voice_start")).toHaveLength(0);
});

it("cancels active capture on request and never submits it to a running turn", async () => {
  const { onSendAudio, update } = mount();
  await open("audio");
  click("开始录音");
  await screen.findByText("停止录音");
  click("取消录音");
  expect(invoke).toHaveBeenCalledWith("voice_cancel", calls("voice_start")[0]?.[1]);
  update({ busy: true });
  expect(button("开始录音")).toBeDisabled();
  expect(calls("voice_stop")).toHaveLength(0);
  expect(onSendAudio).not.toHaveBeenCalled();
});

it("rejects audio in place of a failed local transcript", async () => {
  const { onChange, onSendAudio } = mount();
  await open();
  click("开始录音");
  await screen.findByText("停止并转写");
  vi.mocked(invoke).mockResolvedValueOnce(recording);
  click("停止并转写");
  expect(await screen.findByRole("alert")).toHaveTextContent("请重新录制");
  expect(screen.queryByRole("button", { name: "发送原声" })).toBeNull();
  expect(onSendAudio).not.toHaveBeenCalled();
  expect(onChange).not.toHaveBeenCalled();
});

it("shows a business error without technical microphone details", async () => {
  mount();
  await open();
  vi.mocked(invoke).mockRejectedValueOnce({ code: "Denied", message: "请允许麦克风权限", details: "/dev/device" });
  click("开始录音");
  expect(await screen.findByRole("alert")).toHaveTextContent("请允许麦克风权限");
  expect(screen.queryByText(/dev\/device/)).toBeNull();
  expect(button("开始录音")).toBeEnabled();
});
