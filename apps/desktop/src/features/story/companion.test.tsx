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
const response = { tip, throughMs: 1234, track: "file-version", called: true };

beforeEach(() => {
  vi.useFakeTimers();
  vi.clearAllMocks();
  usePlayerStore.setState({
    sourceKind: "local",
    currentFile: path,
    currentTimeMs: 2000,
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
  render(
    <>
      <CompanionBar />
      <CompanionSettings path={path} />
    </>,
  );
});
afterEach(() => {
  cleanup();
  stopCompanion();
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
it.each(["off", "file", "track", "seek"])(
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
