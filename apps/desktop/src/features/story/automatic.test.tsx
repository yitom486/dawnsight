import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { usePlayerStore, useTrackStore } from "@/features/player";
import {
  useStoryInitialization,
  useStoryPreferences,
  useStoryRuntime,
} from "./automatic";
import { StoryAutomation } from "./components/StoryAutomation";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
const path = "/show/S01E02.mkv";
const series = "tmdb:tv:123";
function Host() {
  useStoryInitialization();
  return <StoryAutomation path={path} series={series} />;
}
function mount() {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <Host />
    </QueryClientProvider>,
  );
}
beforeEach(() => {
  vi.clearAllMocks();
  usePlayerStore.setState({
    currentFile: path,
    status: "Paused",
    sourceKind: "local",
    replay: null,
  });
  useTrackStore.setState({ subtitleChoiceId: "embedded:1" });
  useStoryPreferences.setState({ enabled: {} });
  useStoryRuntime.setState({ request: undefined, status: undefined });
  useAcpProfilesStore.setState({ activeProfileId: "codex", profiles: [] });
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "story_prepare") return series;
    if (cmd === "acp_status")
      return { profiles: [{ id: "codex", kind: "codex", name: "Codex" }] };
    if (cmd === "story_auto_run") return new Promise(() => {});
    return null;
  });
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
});

it("prepares local data without authorization and cancels a pinned request when disabled", async () => {
  mount();
  await act(async () => {});
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("story_prepare", { mediaPath: path });
  fireEvent.click(screen.getByText("自动整理关系与事件"));
  fireEvent.change(screen.getByLabelText("自动整理模型"), {
    target: { value: "small" },
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByText("为本剧开启"));
  await waitFor(() =>
    expect(invoke).toHaveBeenCalledWith("story_auto_run", expect.anything()),
  );
  const args = vi
    .mocked(invoke)
    .mock.calls.find(([cmd]) => cmd === "story_auto_run")?.[1] as {
    task: { requestId: string };
  };
  expect(args.task).toMatchObject({
    mediaPath: path,
    series,
    choice: "embedded:1",
    modelId: "small",
    profiles: { activeProfileId: "codex" },
  });
  fireEvent.click(screen.getByText("关闭自动整理"));
  expect(invoke).toHaveBeenCalledWith("story_auto_cancel", {
    requestId: args.task.requestId,
  });
  expect(useStoryPreferences.getState().enabled[series]).toBeUndefined();
});

it("does not run a saved opt-in on paused startup, and stops the playback job on file change", async () => {
  vi.useFakeTimers();
  useStoryPreferences
    .getState()
    .configure(series, { profileId: "codex", modelId: null });
  mount();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(240000);
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  act(() => usePlayerStore.setState({ status: "Playing" }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(60000);
  });
  expect(invoke).toHaveBeenCalledWith("story_auto_run", expect.anything());
  await act(async () =>
    usePlayerStore.setState({
      currentFile: "https://example.invalid/video",
      sourceKind: "remote",
    }),
  );
  expect(invoke).toHaveBeenLastCalledWith(
    "story_auto_cancel",
    expect.anything(),
  );
  await act(async () => {
    await vi.advanceTimersByTimeAsync(480000);
  });
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "story_auto_run"),
  ).toHaveLength(1);
});

it("does not apply another series' permission to this show", async () => {
  vi.useFakeTimers();
  useStoryPreferences
    .getState()
    .configure("tmdb:tv:999", { profileId: "codex", modelId: null });
  mount();
  await act(async () => {});
  act(() => usePlayerStore.setState({ status: "Playing" }));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(240000);
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(screen.getByText("自动整理关系与事件")).toBeInTheDocument();
});
