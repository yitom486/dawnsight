import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { CompanionBar, CompanionSettings } from "./components/Companion";
import { stopCompanion, useCompanion } from "./companion";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
const path = "/episode.mkv";
const tick = async (ms = 0) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
const calls = () =>
  vi.mocked(invoke).mock.calls.filter(([key]) => key === "companion_next");
const tip = { startMs: 900, text: "留意这句话", quote: "晚上见。" };
const response = { tip, anchorMs: 2000, throughMs: 1234, track: "file-version", called: true };
const workspace = (visible: boolean) => (
  <>
    <CompanionBar visible={visible} />
    <CompanionSettings path={path} />
  </>
);
let showPlayer: (visible: boolean) => void;

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  usePlayerStore.setState({
    sourceKind: "local",
    currentFile: path,
    currentTimeMs: 2000,
    subtitleDelayMs: 0,
    status: "Playing",
    replay: null,
    isSeeking: false,
  });
  useTrackStore.setState({ subtitleChoiceId: "embedded:1" });
  useAcpProfilesStore.setState({ activeProfileId: "codex", profiles: [] });
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "acp_status")
      return { profiles: [{ id: "codex", kind: "codex", name: "Codex" }] };
    if (cmd === "companion_next") return response;
    return null;
  });
  const { rerender } = render(workspace(true));
  showPlayer = (visible) => rerender(workspace(visible));
});
afterEach(() => {
  cleanup();
  stopCompanion();
  vi.restoreAllMocks();
  vi.useRealTimers();
  localStorage.clear();
});

async function enable() {
  fireEvent.click(screen.getByText("AI 主动陪看"));
  fireEvent.change(screen.getByLabelText("陪看频率"), {
    target: { value: "1" },
  });
  fireEvent.change(screen.getByLabelText("陪看模式"), {
    target: { value: "story" },
  });
  fireEvent.click(screen.getByText("开启本片陪看"));
  await tick();
}
it("waits for consent, limits frequency, suppresses repeats and stops at twelve calls", async () => {
  await tick(180000);
  expect(invoke).not.toHaveBeenCalled();
  await enable();
  expect(calls()[0]?.[1]).toMatchObject({
    task: { afterMs: 0, mode: "story", mediaPath: path },
  });
  fireEvent.click(screen.getByText("查看原句"));
  expect(screen.getByText(/晚上见/)).toBeInTheDocument();
  fireEvent.click(screen.getByText("收起原句"));
  act(() => usePlayerStore.setState({ currentTimeMs: 5000 }));
  await tick(59000);
  expect(calls()).toHaveLength(1);
  await tick(1000);
  expect(calls()[1]?.[1]).toMatchObject({
    task: { afterMs: 1234, track: "file-version" },
  });
  expect(screen.queryByText(/留意这句话/)).toBeNull();
  for (let i = 0; i < 13; i++) {
    act(() => usePlayerStore.setState({ currentTimeMs: 6000 + i * 1000 }));
    await tick(60000);
  }
  expect(calls()).toHaveLength(12);
  expect(screen.getByText("本次已达调用上限")).toBeInTheDocument();
});
it.each(["off", "file", "track", "seek", "delay", "replay"])(
  "cancels an active turn on %s and drops late replies",
  async (reason) => {
    let finish = () => {};
    const pending = new Promise((resolve) => {
      finish = () => resolve(response);
    });
    vi.mocked(invoke).mockImplementation(async (key) =>
      key === "acp_status"
        ? { profiles: [{ id: "codex", kind: "codex", name: "Codex" }] }
        : key === "companion_next"
          ? pending
          : null,
    );
    await enable();
    expect(calls()).toHaveLength(1);
    act(() => {
      if (reason === "off") fireEvent.click(screen.getByText("关闭陪看"));
      if (reason === "file")
        usePlayerStore.setState({ currentFile: "/next.mkv" });
      if (reason === "track")
        useTrackStore.setState({ subtitleChoiceId: "embedded:2" });
      if (reason === "seek") usePlayerStore.setState({ isSeeking: true });
      if (reason === "delay") usePlayerStore.setState({ subtitleDelayMs: 1000 });
      if (reason === "replay")
        usePlayerStore.setState({
          replay: {
            id: 1, index: 0, count: 1, returnMs: 2000,
            restoreFailed: false, returning: false, archiveAnchor: false,
          },
        });
    });
    expect(invoke).toHaveBeenCalledWith("companion_cancel", {
      requestId: expect.any(String),
    });
    finish();
    await tick(300000);
    expect(calls()).toHaveLength(1);
    expect(useCompanion.getState().session).toBeUndefined();
    expect(screen.queryByText(/留意这句话/)).toBeNull();
  },
);

function configure(minutes: number, limit: number) {
  fireEvent.click(screen.getByText("AI 主动陪看"));
  for (const [field, value] of [
    ["陪看模式", "chat"],
    ["陪看频率", String(minutes)],
    ["陪看调用上限", String(limit)],
  ] as const) {
    fireEvent.change(screen.getByLabelText(field), { target: { value } });
  }
  fireEvent.click(screen.getByText("开启本片陪看"));
}

async function send(text: string) {
  fireEvent.change(screen.getByLabelText("陪看问题"), { target: { value: text } });
  fireEvent.click(screen.getByText("发送问题"));
  await tick();
}

it("manual mode stays offline until submit and freezes the time when the composer opens", async () => {
  act(() => usePlayerStore.setState({ status: "Paused", subtitleDelayMs: 750 }));
  configure(0, 1);
  await tick(300000);
  fireEvent.click(screen.getByText("问一句"));
  expect(screen.getByText("发送问题")).toBeDisabled();
  act(() => usePlayerStore.setState({ status: "Playing", currentTimeMs: 60000 }));
  await tick(90000);
  expect(invoke).not.toHaveBeenCalled();
  await send("  他为什么笑？  ");
  expect(calls()[0]?.[1]).toMatchObject({
    task: {
      mode: "chat",
      question: { text: "他为什么笑？", anchorMs: 2000 },
      subtitleDelayMs: 750,
    },
  });
  expect(screen.getByText(tip.text)).toBeInTheDocument();
  expect(screen.queryByLabelText("陪看问题")).toBeNull();
  expect(screen.queryByText("问一句")).toBeNull();
  expect(screen.queryByText("追问这段")).toBeNull();
  await tick(600000);
  expect(calls()).toHaveLength(1);
});

it("holds the original quote during reading and asks about its window without sending AI text", async () => {
  configure(1, 3);
  await tick();
  fireEvent.click(screen.getByText("查看原句"));
  act(() => usePlayerStore.setState({ currentTimeMs: 60000 }));
  await tick(90000);
  expect(screen.getByText(/晚上见/)).toBeInTheDocument();
  fireEvent.click(screen.getByText("追问这段"));
  await tick(90000);
  expect(calls()).toHaveLength(1);
  await send("怎么理解？");
  const args = calls()[1]?.[1];
  expect(args).toMatchObject({
    task: { question: { text: "怎么理解？", anchorMs: 2000 }, track: "file-version" },
  });
  expect(JSON.stringify(args)).not.toMatch(/留意这句话|晚上见/);
  expect(screen.getByText(tip.text)).toBeInTheDocument();
  expect(screen.getByText("查看原句")).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByRole("status")).toHaveTextContent("2/3");
});

it("does not debit empty windows and counts a silent model turn against the shared cap", async () => {
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "acp_status") return { profiles: [{ id: "codex", kind: "codex", name: "Codex" }] };
    return { ...response, called: calls().length > 1, tip: null };
  });
  configure(1, 1);
  await tick();
  expect(screen.getByRole("status")).toHaveTextContent("0/1");
  fireEvent.click(screen.getByText("问一句"));
  await send("这是什么意思？");
  expect(screen.getByRole("status")).toHaveTextContent("1/1");
  expect(screen.getByText("这段台词不足以回答问题")).toBeInTheDocument();
  act(() => usePlayerStore.setState({ currentTimeMs: 55000 }));
  await tick(240000);
  expect(calls()).toHaveLength(2);
  expect(screen.getByText("本次已达调用上限")).toBeInTheDocument();
});

it("resumes after reading and cancelling a question without forwarding the draft", async () => {
  configure(1, 3);
  await tick();
  fireEvent.click(screen.getByText("查看原句"));
  act(() => usePlayerStore.setState({ currentTimeMs: 61000 }));
  await tick(61000);
  fireEvent.click(screen.getByText("追问这段"));
  const field = screen.getByLabelText("陪看问题");
  fireEvent.change(field, { target: { value: "未发送的问题" } });
  fireEvent.keyDown(field, { key: "Escape" });
  expect(screen.queryByLabelText("陪看问题")).toBeNull();
  expect(calls()).toHaveLength(1);
  fireEvent.click(screen.getByText("收起原句"));
  await tick(5000);
  expect(calls()).toHaveLength(2);
  expect(JSON.stringify(calls())).not.toContain("未发送的问题");
});

it("does not shorten the automatic interval when a question lacks watched evidence", async () => {
  configure(1, 3);
  await tick();
  vi.mocked(invoke).mockResolvedValueOnce({ ...response, called: false, throughMs: 0, tip: null });
  fireEvent.click(screen.getByText("追问这段"));
  await send("哪一句？");
  expect(screen.getByText(/未调用模型/)).toBeInTheDocument();
  expect(screen.getByRole("status")).toHaveTextContent("1/3");
  act(() => usePlayerStore.setState({ currentTimeMs: 61000 }));
  await tick(59000);
  expect(calls()).toHaveLength(2);
  await tick(1000);
  expect(calls()[2]?.[1]).toMatchObject({ task: { afterMs: 1234 } });
});

it("pauses automatic calls in settings without resetting the cursor, budget or interval", async () => {
  configure(1, 3);
  await tick(25_000);
  showPlayer(false);
  act(() => usePlayerStore.setState({ currentTimeMs: 35_000 }));
  await tick(10_000);
  showPlayer(true);
  await tick(10_000);
  expect(calls()).toHaveLength(1);
  showPlayer(false);
  await tick(180_000);
  expect(calls()).toHaveLength(1);
  showPlayer(true);
  await tick(5_000);
  expect(calls()).toHaveLength(2);
  expect(calls()[1]?.[1]).toMatchObject({ task: { afterMs: 1234, track: "file-version" } });
  expect(screen.getByRole("status")).toHaveTextContent("2/3");
  expect(screen.queryByText(tip.text)).toBeNull();
});

it("counts a reply that arrived in the background and leaves time to read it on return", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const setHidden = (value: boolean) => act(() => {
    hidden.mockReturnValue(value);
    document.dispatchEvent(new Event("visibilitychange"));
  });
  let finish = () => {};
  const pending = new Promise((resolve) => { finish = () => resolve(response); });
  configure(1, 3);
  vi.mocked(invoke)
    .mockResolvedValueOnce({ profiles: [{ id: "codex", kind: "codex", name: "Codex" }] })
    .mockReturnValueOnce(pending);
  await tick();
  setHidden(true);
  finish();
  act(() => usePlayerStore.setState({ currentTimeMs: 45_000 }));
  await tick(90_000);
  expect(calls()).toHaveLength(1);
  setHidden(false);
  await tick(19_000);
  expect(screen.getByRole("status")).toHaveTextContent("1/3");
  expect(screen.getByText(tip.text)).toBeInTheDocument();
  await tick(6_000);
  expect(calls()).toHaveLength(2);
});

it("rechecks visibility after discovery before sending any subtitles", async () => {
  let ready = () => {};
  vi.mocked(invoke).mockImplementationOnce(() => new Promise((resolve) => {
    ready = () => resolve({ profiles: [{ id: "codex", kind: "codex", name: "Codex" }] });
  }));
  configure(1, 1);
  await tick();
  showPlayer(false);
  ready();
  await tick(65_000);
  expect(calls()).toHaveLength(0);
  showPlayer(true);
  await tick(5_000);
  expect(calls()).toHaveLength(1);
  expect(screen.getByRole("status")).toHaveTextContent("1/1");
});
