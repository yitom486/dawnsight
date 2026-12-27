import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player";
import { ytdlResolveKey } from "@dawnsight/query-keys";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { useModelCatalogStore } from "@dawnsight/chat-ui/modelCatalogStore";
import { useChapterAgentSettingsStore } from "@dawnsight/chat-ui/chapterAgentSettingsStore";

import { ChaptersPanel, type ChaptersPanelProps } from "./ChaptersPanel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

import { invoke } from "@tauri-apps/api/core";

let chapters: unknown[] = [];
let onlineResolve: unknown = null;
let libraryContext: unknown = null;
const segmentationSnapshot = {
  id: 1,
  taskKey: "chapter-segmentation:C:\\v\\a.mp4:C:\\v\\a.mp4",
  taskType: "chapter_segmentation",
  episodeId: null,
  chapterId: null,
  episodeIdentity: { kind: "legacy", reason: "metadata_unavailable" },
  status: "pending",
  sessionId: null,
  promptVersion: "1.0",
  outputContractVersion: "chapter_tool_workflow.v1",
  attemptCount: 0,
  retryCount: 0,
  maxAttempts: 3,
  failureCode: null,
  failureMessage: null,
  validationSummary: null,
  canRetry: false,
  retryAction: null,
  agentConfigured: true,
  outputJson: null,
  draftChapters: [],
  createdAtMs: 1,
  updatedAtMs: 1,
};

function renderPanel(props: ChaptersPanelProps = {}, client?: QueryClient) {
  const queryClient =
    client ??
    new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
  return render(
    <QueryClientProvider client={queryClient}>
      <ChaptersPanel {...props} />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  chapters = [];
  onlineResolve = null;
  libraryContext = null;
  // Cross-test isolation: the defaults-merge effect in the shared hook writes
  // global settings (e.g. advertised options backfill a blank modelId), so
  // reset all three stores or later tests inherit earlier tests' world.
  useAcpProfilesStore.setState({ activeProfileId: "codex", profiles: [] });
  useChapterAgentSettingsStore.setState({ profileId: null, selections: {}, defaultsInitializedByProfile: {} });
  useAcpSettingsStore.getState().patchSettings({ modelId: "", reasoningEffort: "" });
  useModelCatalogStore.getState().resetModelCatalog();
  vi.mocked(invoke).mockImplementation((cmd: string) => {
    if (cmd === "media_inspect")
      return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
    if (cmd === "ytdl_cached_resolve") return Promise.resolve(onlineResolve);
    if (cmd === "library_context_for_media") return Promise.resolve(libraryContext);
    if (cmd === "chapter_segmentation_status")
      return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
    if (cmd === "chapter_segmentation_start")
      return Promise.resolve(segmentationSnapshot);
    if (cmd === "player_seek")
      return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
    return Promise.resolve(null);
  });
  usePlayerStore.setState({
    currentFile: "C:\\v\\a.mp4",
    sourceKind: null,
    status: "Paused",
    currentTimeMs: 500,
    durationMs: 0,
    replay: null,
    isSeeking: false,
    seekOriginMs: null,
  });
  localStorage.clear();
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
  localStorage.clear();
});

describe("ChaptersPanel container chapters and AI entry", () => {
  it("loads a representative image through an opaque ref and renders the detail preview", async () => {
    const draftChapters = [
      {
        id: 12,
        stableId: "chapter-01",
        startMs: 0,
        endMs: 30_000,
        title: "开场",
        mainline: "两人重新见面。",
        status: "generated",
        updatedAtMs: 2,
        detail: {
          recap: "前情提要",
          watchPoints: ["留意两人的关系变化"],
          mainline: "两人重新见面。",
          outlook: "后续看点",
          questions: ["他们会如何回应？"],
          draftKey: "draft-1",
          evidenceAssetRefs: ["chapter-asset:11"],
          coverAssetRef: "chapter-asset:11",
          assets: [{ resourceRef: "chapter-asset:11", kind: "screenshot", width: 640, height: 360, capturedAtMs: 1_000 }],
          revisionNumber: 1,
          revisionStatus: "accepted",
          source: "chapter_agent",
          promptVersion: "1.0",
          contentVersion: "v1",
        },
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({ ...segmentationSnapshot, status: "running", draftChapters });
      if (cmd === "chapter_asset_get")
        return Promise.resolve({ mime: "image/png", data: "iVBORw0KGgo=" });
      return Promise.resolve(null);
    });

    renderPanel();

    await screen.findByText("开场");
    expect(screen.getByText("播放到对应位置后显示画面")).toBeInTheDocument();
    expect(invokeCmds("chapter_asset_get")).toHaveLength(0);
    act(() => usePlayerStore.setState({ currentTimeMs: 5_000, isSeeking: true, seekOriginMs: 500 }));
    expect(invokeCmds("chapter_asset_get")).toHaveLength(0);
    act(() => usePlayerStore.setState({ currentTimeMs: 1_000, isSeeking: false, seekOriginMs: null }));
    await waitFor(() => {
      expect(screen.getByAltText("章节代表画面")).toBeInTheDocument();
    });
    const assetCalls = invokeCmds("chapter_asset_get");
    expect(assetCalls).toHaveLength(1);
    expect(assetCalls[0]?.[1]).toEqual({ resourceRef: "chapter-asset:11" });
    expect(screen.getByRole("heading", { name: "前情提要" })).toBeInTheDocument();
    expect(screen.queryByText(/C:\\v\\a\.mp4|chapter-assets|stderr|JSON-RPC/i)).not.toBeInTheDocument();
    act(() => usePlayerStore.setState({ currentTimeMs: 200 }));
    expect(screen.queryByAltText("章节代表画面")).toBeNull();
    act(() => usePlayerStore.setState({
      currentTimeMs: 10_000,
      replay: { id: 1, index: 0, count: 1, returnMs: 200, restoreFailed: false, returning: false, archiveAnchor: false },
    }));
    expect(screen.queryByText("开场")).toBeNull();
    expect(screen.queryByAltText("章节代表画面")).toBeNull();
  });

  it("only reads a visible thumbnail from the current chapter's eligible evidence and drops it on media change", async () => {
    const observers = new Map<Element, (visible: boolean) => void>();
    vi.stubGlobal("IntersectionObserver", class {
      constructor(private notify: (entries: { isIntersecting: boolean }[]) => void) {}
      observe(node: Element) {
        observers.set(node, (isIntersecting) => this.notify([{ isIntersecting }]));
      }
      disconnect() {}
    });
    const drafts = [
      { id: 1, stableId: "opening", startMs: 0, endMs: 10_000, title: "开场", status: "generated" },
      {
        id: 2, stableId: "second", startMs: 10_000, endMs: 20_000, title: "山谷", status: "generated",
        detail: {
          coverAssetRef: "chapter-asset:1",
          evidenceAssetRefs: ["chapter-asset:2", "chapter-asset:4", "/raw/secret.jpg"],
          assets: [
            { resourceRef: "chapter-asset:1", capturedAtMs: 18_000 },
            { resourceRef: "chapter-asset:2", capturedAtMs: 9_999 },
            { resourceRef: "chapter-asset:3", capturedAtMs: 10_000 },
            { resourceRef: "/raw/secret.jpg", capturedAtMs: 11_000 },
            { resourceRef: "chapter-asset:4", capturedAtMs: 12_000 },
          ],
        },
      },
    ];
    usePlayerStore.setState({ currentTimeMs: 13_000 });
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === "media_inspect") return { streams: [], chapters: [] };
      if (cmd === "chapter_segmentation_status") return usePlayerStore.getState().currentFile === "other.mp4"
        ? null : { ...segmentationSnapshot, status: "succeeded", draftChapters: drafts };
      if (cmd === "chapter_asset_get") return { mime: "image/png", data: "iVBORw0KGgo=" };
      return null;
    });
    renderPanel();
    const second = await screen.findByRole("button", { name: /山谷/ });
    expect(invokeCmds("chapter_asset_get")).toHaveLength(0);
    const target = [...observers].find(([node]) => second.contains(node));
    expect(target).toBeDefined();
    act(() => target?.[1](true));
    await waitFor(() => expect(second.querySelector("img")).toHaveAttribute("src", "data:image/png;base64,iVBORw0KGgo="));
    expect(invokeCmds("chapter_asset_get")).toHaveLength(1);
    expect(invokeCmds("chapter_asset_get")[0][1]).toEqual({ resourceRef: "chapter-asset:4" });
    act(() => usePlayerStore.setState({ currentTimeMs: 11_000 }));
    expect(second.querySelector("img")).toBeNull();
    act(() => usePlayerStore.setState({ currentFile: "other.mp4" }));
    expect(screen.queryByText("山谷")).toBeNull();
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);
  });

  it("keeps a stable placeholder when the representative image is missing", async () => {
    const draftChapters = [
      {
        id: 12,
        stableId: "chapter-01",
        startMs: 0,
        endMs: 30_000,
        title: "开场",
        mainline: null,
        status: "generated",
        updatedAtMs: 2,
        detail: {
          recap: null,
          watchPoints: [],
          mainline: null,
          outlook: null,
          questions: [],
          draftKey: null,
          evidenceAssetRefs: ["chapter-asset:404"],
          coverAssetRef: "chapter-asset:404",
          assets: [{ resourceRef: "chapter-asset:404", kind: "cover", capturedAtMs: 100 }],
          revisionNumber: 1,
          revisionStatus: "accepted",
          source: "chapter_agent",
          promptVersion: "1.0",
          contentVersion: "v1",
        },
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({ ...segmentationSnapshot, status: "running", draftChapters });
      if (cmd === "chapter_asset_get") return Promise.resolve(null);
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByText("代表画面暂不可用")).toBeInTheDocument();
    });
    expect(screen.getByRole("img", { name: "章节代表画面占位" })).toBeInTheDocument();
    expect(invokeCmds("chapter_asset_get")).toHaveLength(1);
  });

  it("renders the durable outline skeleton while the task is still running", async () => {
    const draftChapters = [
      {
        id: 12,
        stableId: "chapter-01",
        startMs: 0,
        endMs: 30_000,
        title: "开场",
        mainline: null,
        status: "waiting_evidence",
        updatedAtMs: 2,
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({
          ...segmentationSnapshot,
          status: "running",
          draftChapters,
        });
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByText("开场")).toBeInTheDocument();
      expect(screen.getByText("等待取证")).toBeInTheDocument();
    });
    expect(screen.getByText(/AI 章节草稿/)).toBeInTheDocument();
  });

  it("renders persisted chapter detail fields after selecting a draft", async () => {
    const draftChapters = [
      {
        id: 12,
        stableId: "chapter-01",
        startMs: 0,
        endMs: 30_000,
        title: "开场",
        mainline: "两人重新见面并确认了新的约定。",
        status: "generated",
        updatedAtMs: 2,
        detail: {
          recap: "上一章两人暂时分开。",
          watchPoints: ["留意两人的语气变化"],
          mainline: "两人重新见面并确认了新的约定。",
          outlook: "下一段将进入新的合作。",
          questions: ["这次约定会带来什么变化？"],
          draftKey: "chapter-01",
          evidenceAssetRefs: ["chapter-asset:7"],
          coverAssetRef: "chapter-asset:7",
          assets: [],
          revisionNumber: 2,
          revisionStatus: "accepted",
          source: "agent",
          promptVersion: "chapter-segment.v1",
          contentVersion: "watch-feed.v1",
        },
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({ ...segmentationSnapshot, status: "running", draftChapters });
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByText("前情提要")).toBeInTheDocument();
      expect(screen.getByText("上一章两人暂时分开。")).toBeInTheDocument();
    });
    expect(screen.getByText("本章不剧透的观看重点")).toBeInTheDocument();
    expect(screen.getByText("留意两人的语气变化")).toBeInTheDocument();
    expect(screen.getByText("本章剧情")).toBeInTheDocument();
    expect(screen.getByText("后续看点")).toBeInTheDocument();
    expect(screen.getByText("可以留意的问题")).toBeInTheDocument();
    expect(screen.getByText("含代表画面")).toBeInTheDocument();
    expect(screen.queryByText(/chapter-asset:7|chapter-segment|watch-feed/i)).not.toBeInTheDocument();
  });

  it("shows the no-chapter reminder and does not auto-start AI segmentation by default", async () => {
    const onStartAiSegmentation = vi.fn();
    renderPanel({ onStartAiSegmentation });

    await waitFor(() => {
      expect(screen.getByText("该文件暂无容器章节。")).toBeInTheDocument();
    });

    const button = screen.getByRole("button", { name: "开始 AI 分段" });
    expect(button).not.toBeDisabled();
    expect(onStartAiSegmentation).not.toHaveBeenCalled();
  });

  it("shows real container chapters and seeks when one is clicked", async () => {
    chapters = [
      { id: 1, startMs: 0, endMs: 10_000, title: "正片" },
      { id: 2, startMs: 30_000, endMs: null, title: "结尾" },
    ];
    renderPanel();

    await waitFor(() => {
      expect(screen.getByText("正片")).toBeInTheDocument();
    });
    expect(screen.getByText("结尾")).toBeInTheDocument();
    expect(screen.queryByText("该文件暂无容器章节。")).not.toBeInTheDocument();

    fireEvent.click(screen.getByText("结尾"));
    await waitFor(() => {
      expect(invokeCmds("player_seek")).toHaveLength(1);
    });
  });

  it("requests only the local chapter opening and discards a late frame after leaving the row", async () => {
    chapters = [
      { id: 7, startMs: 5_890, endMs: 6_000, title: "回声" },
      { id: 8, startMs: 6_000, endMs: 20_000, title: "长路" },
    ];
    usePlayerStore.setState({ sourceKind: "local", durationMs: 20_000, currentTimeMs: 12_000 });
    const revision = usePlayerStore.getState().revision;
    let finish: ((value: { ptsMs: number; data: string }) => void) | undefined;
    const pending = new Promise<{ ptsMs: number; data: string }>((resolve) => { finish = resolve; });
    const otherCommands = vi.mocked(invoke).getMockImplementation();
    vi.mocked(invoke).mockImplementation((cmd, args) => cmd === "player_preview_frame"
      ? pending
      : otherCommands?.(cmd, args) ?? Promise.resolve(null));
    renderPanel();

    const row = await screen.findByRole("button", { name: /回声/ });
    expect(invokeCmds("player_preview_frame")).toHaveLength(0);
    fireEvent.pointerOver(row);
    await waitFor(() => expect(invokeCmds("player_preview_frame")).toHaveLength(1));
    expect(invokeCmds("player_preview_frame")[0]?.[1]).toEqual({
      revision, targetMs: 5_890, maxMs: 5_999, allowFuture: false,
    });
    fireEvent.pointerOut(row);
    await act(async () => {
      finish?.({ ptsMs: 5_900, data: "/9j/2Q==" });
      await pending;
    });
    expect(row.querySelector("img")).toBeNull();
    expect(invokeCmds("player_seek")).toHaveLength(0);
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);
  });

  it("toggles between real chapters and resegment drafts without losing the real list", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: 10_000, title: "正片" }];
    const draftChapters = [
      {
        id: 12,
        stableId: "ai-01",
        startMs: 0,
        endMs: 30_000,
        title: "AI开场",
        mainline: null,
        status: "generated",
        updatedAtMs: 2,
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status") {
        const resegment = Boolean(
          (args as { request?: { resegment?: boolean } } | undefined)?.request?.resegment,
        );
        if (resegment)
          return Promise.resolve({ ...segmentationSnapshot, status: "succeeded", draftChapters });
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      }
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    await waitFor(() =>
      expect(screen.getByRole("tablist", { name: "章节来源切换" })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("button", { name: "AI重分段草稿" }));
    expect(await screen.findByText("AI开场")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "真实章节" }));
    expect(screen.getByText("正片")).toBeInTheDocument();
  });

  it("starts AI segmentation when the ready entry is clicked", async () => {
    const onStartAiSegmentation = vi.fn();
    renderPanel({
      aiSegmentationStatus: "ready",
      onStartAiSegmentation,
    });

    await waitFor(() => {
      expect(screen.getByText("该文件暂无容器章节。")).toBeInTheDocument();
    });

    const button = screen.getByRole("button", { name: "开始 AI 分段" });
    expect(button).not.toBeDisabled();
    fireEvent.click(button);
    expect(onStartAiSegmentation).toHaveBeenCalledTimes(1);
  });

  it.each([
    { status: "pending" as const, buttonName: "已排队，等待执行…" },
    { status: "unavailable" as const, buttonName: "开始 AI 分段" },
  ])(
    "does not start AI segmentation when the status is $status",
    async ({ status, buttonName }) => {
      const onStartAiSegmentation = vi.fn();
      renderPanel({ aiSegmentationStatus: status, onStartAiSegmentation });

      await waitFor(() => {
        expect(screen.getByText("该文件暂无容器章节。")).toBeInTheDocument();
      });

      const button = screen.getByRole("button", { name: buttonName });
      expect(button).toBeDisabled();
      fireEvent.click(button);
      expect(onStartAiSegmentation).not.toHaveBeenCalled();
    },
  );

  it("renders a persisted pending task and does not start it again", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve(segmentationSnapshot);
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "已排队，等待执行…" })).toBeDisabled();
    });
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);
    expect(
      screen.getByText(
        "任务已保存，章节 Agent 正在独立执行；不会写入自由聊天，也不会自动重复启动。",
      ),
    ).toBeInTheDocument();
  });

  it("shows a safe failure reason and offers a durable retry within the budget", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({
          ...segmentationSnapshot,
          status: "validation_failure",
          attemptCount: 1,
          retryCount: 3,
          failureCode: "ValidationFailed",
          failureMessage: "章节分段结果未通过校验。",
          validationSummary: "章节结果缺少必要内容。",
          canRetry: true,
          retryAction: "retry",
        });
      if (cmd === "chapter_segmentation_start")
        return Promise.resolve(segmentationSnapshot);
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "再次尝试" })).toBeEnabled();
    });
    expect(screen.getByText("章节分段结果未通过校验。")).toBeInTheDocument();
    expect(screen.getByText("章节结果缺少必要内容。")).toBeInTheDocument();
    expect(screen.getByText("已尝试 1 / 3 次。")).toBeInTheDocument();
    expect(screen.getByText(/不会写入自由聊天/)).toBeInTheDocument();
    expect(screen.queryByText(/stderr|JSON-RPC|sqlite|C:\\v\\a\.mp4/i)).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "再次尝试" }));
    await waitFor(() => {
      expect(invokeCmds("chapter_segmentation_start")).toHaveLength(1);
    });
  });

  it("shows the attempt limit and disables retry after a terminal failure", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({
          ...segmentationSnapshot,
          status: "failed",
          attemptCount: 3,
          retryCount: 3,
          failureCode: "ValidationFailed",
          failureMessage: "章节分段结果未通过校验。",
          validationSummary: "章节时间范围或顺序不符合视频时间轴。",
          canRetry: false,
          retryAction: null,
        });
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByRole("button", { name: "AI 分段失败" })).toBeDisabled();
    });
    expect(screen.getByText("已尝试 3 / 3 次，已达到尝试上限。")).toBeInTheDocument();
    expect(screen.getByText(/已达到自动校验和作业尝试上限/)).toBeInTheDocument();
  });

  it("asks for Agent configuration when a persisted task is waiting without one", async () => {
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.resolve({
          ...segmentationSnapshot,
          status: "pending",
          agentConfigured: false,
          retryAction: "configure_agent",
        });
      return Promise.resolve(null);
    });

    renderPanel();

    await waitFor(() => {
      expect(screen.getByText(/尚未配置可用的 AI Agent/)).toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: "已排队，等待执行…" })).toBeDisabled();
  });

  it("prevents duplicate starts while the start mutation is pending", async () => {
    let resolveStart: ((value: unknown) => void) | undefined;
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "chapter_segmentation_status")
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      if (cmd === "chapter_segmentation_start")
        return new Promise((resolve) => {
          resolveStart = resolve;
        });
      return Promise.resolve(null);
    });

    renderPanel();
    const button = await screen.findByRole("button", { name: "开始 AI 分段" });
    fireEvent.click(button);

    await waitFor(() => expect(button).toBeDisabled());
    fireEvent.click(button);
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(1);

    resolveStart?.(segmentationSnapshot);
  });

  it("waits for library identity before querying or starting segmentation", async () => {
    let resolveContext: ((value: unknown) => void) | undefined;
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
      if (cmd === "library_context_for_media")
        return new Promise((resolve) => {
          resolveContext = resolve;
        });
      return Promise.resolve(null);
    });

    renderPanel();
    await waitFor(() => {
      expect(screen.getByText("该文件暂无容器章节。")).toBeInTheDocument();
    });
    const button = screen.getByRole("button", { name: "开始 AI 分段" });
    expect(button).toBeDisabled();
    expect(invokeCmds("chapter_segmentation_status")).toHaveLength(0);
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);

    resolveContext?.(null);
    await waitFor(() => expect(button).toBeEnabled());
  });

  it("passes authoritative library identity and uses the stable episode key", async () => {
    libraryContext = {
      mediaPath: "C:\\v\\a.mp4",
      group: {
        kind: "series",
        tmdbId: 123,
        title: "示例剧集",
      },
      item: {
        kind: "episode",
        tmdbId: 456,
        seriesTmdbId: 123,
        season: 2,
        episode: 7,
        title: "第七集",
      },
    };
    renderPanel();

    const button = await screen.findByRole("button", { name: "开始 AI 分段" });
    expect(button).toBeEnabled();
    fireEvent.click(button);
    await waitFor(() => {
      expect(invokeCmds("chapter_segmentation_start")).toHaveLength(1);
    });
    const [, args] = invokeCmds("chapter_segmentation_start")[0] as [
      string,
      { request: Record<string, unknown> },
    ];
    expect(args.request.episodeKey).toBe("s02e07");
    expect(args.request.episodeIdentity).toEqual({
      kind: "authoritative",
      seriesStableId: "tmdb:tv:123",
      episodeStableId: "s02e07",
      season: 2,
      episode: 7,
      seriesTitle: "示例剧集",
      title: "第七集",
    });
  });
});

const REMOTE_URL = "https://www.youtube.com/watch?v=remote1";

function renderRemote(props: ChaptersPanelProps = {}) {
  usePlayerStore.setState({
    currentFile: REMOTE_URL,
    sourceKind: "remote",
    status: "Paused",
    currentTimeMs: 500,
  });
  renderPanel(props);
}

function invokeCmds(cmd: string) {
  return vi.mocked(invoke).mock.calls.filter(([name]) => name === cmd);
}

describe("ChaptersPanel online chapters", () => {
  it("lists cached resolve chapters without fresh resolve or probe", async () => {
    onlineResolve = {
      chapters: [
        { id: 1, startMs: 0, endMs: 60_000, title: " 开场 " },
        { id: 2, startMs: 60_000, endMs: null, title: "" },
      ],
    };
    renderRemote();
    await waitFor(() => {
      // Title is trimmed, empty title falls back to 章节 N.
      expect(screen.getByText("开场")).toBeInTheDocument();
    });
    expect(screen.getByText("章节 2")).toBeInTheDocument();
    expect(invokeCmds("ytdl_cached_resolve")).toHaveLength(1);
    expect(invokeCmds("ytdl_resolve")).toHaveLength(0);
    expect(invokeCmds("media_inspect")).toHaveLength(0);
    expect(invokeCmds("subtitle_load_choice")).toHaveLength(0);
  });

  it("shows the no-chapter reminder without generating fallback chapters", async () => {
    onlineResolve = { chapters: [] };
    renderRemote();
    await waitFor(() => {
      expect(screen.getByText("该在线视频暂无真实章节。")).toBeInTheDocument();
    });
    expect(screen.getByRole("button", { name: "开始 AI 分段" })).toBeInTheDocument();
  });

  it("seeks when an online chapter is clicked", async () => {
    onlineResolve = {
      chapters: [{ id: 7, startMs: 30_000, endMs: null, title: "中段" }],
    };
    renderRemote();
    await waitFor(() => {
      expect(screen.getByText("中段")).toBeInTheDocument();
    });
    fireEvent.click(screen.getByText("中段"));
    await waitFor(() => {
      expect(invokeCmds("player_seek")).toHaveLength(1);
    });
  });

  it("shares one frozen query key shape across surfaces", () => {
    expect(ytdlResolveKey(REMOTE_URL)).toEqual(["ytdl-resolve", REMOTE_URL]);
  });
});

describe("ChaptersPanel boundaries", () => {
  it("does not query or start segmentation without a media file", async () => {
    usePlayerStore.setState({ currentFile: null, sourceKind: null });
    renderPanel();

    expect(screen.getByText("打开含章节元数据的视频后显示。")).toBeInTheDocument();
    await Promise.resolve();
    expect(invokeCmds("chapter_segmentation_status")).toHaveLength(0);
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);
  });

  it("shows the resegment entry alongside real chapters without auto-start", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    renderPanel();

    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    expect(
      screen.getByText("容器章节较粗糙，可用 AI 完全重分段（不删除真实章节）。"),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "开始 AI 分段" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "重分段进度" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "重分段运行时" })).toBeInTheDocument();
    expect(screen.getByLabelText("重分段模型")).toBeInTheDocument();
    expect(screen.getByRole("combobox", { name: "重分段思考档" })).toBeInTheDocument();
    expect(invokeCmds("chapter_segmentation_start")).toHaveLength(0);
  });

  it("renders model dropdowns from the Agent-advertised list", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "acp_status")
        return Promise.resolve({
          available: true,
          activeProfileId: "codex",
          profiles: [],
          sessionModelOptions: {
            models: [{ value: "gpt-6.1-sol", name: "GPT 6.1 Sol" }],
            reasoningEfforts: [{ value: "high", name: "High" }],
          },
        });
      if (cmd === "chapter_segmentation_status")
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    expect(await screen.findByRole("option", { name: "GPT 6.1 Sol" })).toBeInTheDocument();
    const modelSelect = screen.getByRole("combobox", { name: "重分段模型" });
    expect(modelSelect.tagName).toBe("SELECT");
    expect(screen.getByRole("combobox", { name: "重分段运行时" })).toBeInTheDocument();
  });

  it("resets to real chapters when the media changes", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: 10_000, title: "正片" }];
    const draftChapters = [
      {
        id: 12,
        stableId: "ai-01",
        startMs: 0,
        endMs: 30_000,
        title: "AI开场",
        mainline: null,
        status: "generated",
        updatedAtMs: 2,
      },
    ];
    vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status") {
        const resegment = Boolean(
          (args as { request?: { resegment?: boolean } } | undefined)?.request?.resegment,
        );
        const mediaPath = (args as { request?: { mediaPath?: string } } | undefined)?.request
          ?.mediaPath;
        if (resegment && mediaPath === "C:\\v\\a.mp4")
          return Promise.resolve({ ...segmentationSnapshot, status: "succeeded", draftChapters });
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      }
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    await waitFor(() =>
      expect(screen.getByRole("tablist", { name: "章节来源切换" })).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByRole("button", { name: "AI重分段草稿" }));
    expect(await screen.findByText("AI开场")).toBeInTheDocument();

    act(() => {
      usePlayerStore.setState({ currentFile: "C:\\v\\b.mp4", sourceKind: null });
    });
    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    expect(screen.queryByRole("tablist", { name: "章节来源切换" })).not.toBeInTheDocument();

    act(() => {
      usePlayerStore.setState({ currentFile: "C:\\v\\a.mp4", sourceKind: null });
    });
  });

  it("marks the verify step failed when validation fails", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status") {
        const resegment = Boolean(
          (args as { request?: { resegment?: boolean } } | undefined)?.request?.resegment,
        );
        if (resegment)
          return Promise.resolve({
            ...segmentationSnapshot,
            status: "validation_failure",
            attemptCount: 1,
            failureMessage: "章节分段结果未通过校验。",
            canRetry: true,
            retryAction: "retry",
          });
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      }
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    await waitFor(() => expect(screen.getByText("校验未过")).toBeInTheDocument());
  });

  it("resets model selection when the runtime is switched", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    act(() => {
      useAcpSettingsStore.getState().patchSettings({ modelId: "gpt-6.1-sol", reasoningEffort: "high" });
    });
    renderPanel();

    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    expect(screen.getByLabelText("重分段模型")).toHaveValue("gpt-6.1-sol");

    act(() => {
      useChapterAgentSettingsStore.getState().selectProfile("opencode-v2");
    });
    await waitFor(() => expect(screen.getByLabelText("重分段模型")).toHaveValue(""));
    // Effort is chapter-relevant again (isolated sessions honor set_config),
    // so it resets with the model on runtime switch.
    expect(useChapterAgentSettingsStore.getState().selections["opencode-v2"]?.reasoningEffort ?? "").toBe("");
    expect(useAcpSettingsStore.getState().reasoningEffort).toBe("high");
    // Per-profile memory: choosing a model under the new runtime, then
    // switching back, restores the original choice instead of blanking it.
    act(() => {
      useChapterAgentSettingsStore.getState().patchSelection({ modelId: "opencode-model-1" });
    });
    act(() => {
      useChapterAgentSettingsStore.getState().selectProfile("codex");
    });
    await waitFor(() => expect(screen.getByLabelText("重分段模型")).toHaveValue("gpt-6.1-sol"));
    // Chapter preferences never mutate the live chat model.
    expect(invokeCmds("library_agent_models_discover")).toHaveLength(0);

    act(() => {
      useAcpProfilesStore.getState().switchActiveProfileId("codex");
      useAcpSettingsStore.getState().patchSettings({ modelId: "", reasoningEffort: "" });
    });
  });

  it("shares the chat status cache instead of fetching its own", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    act(() => {
      useAcpProfilesStore.getState().switchActiveProfileId("codex");
    });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    // Seed exactly the chat panel's key: same profile, same (empty) lineup
    // signature, fresh data. The panel must render the dropdown without any
    // acp_status call of its own.
    client.setQueryData(["acp-status", "codex", ""], {
      available: true,
      activeProfileId: "codex",
      profiles: [],
      sessionModelOptions: {
        models: [{ value: "6.1 Sol", name: "6.1 Sol" }],
        reasoningEfforts: [],
      },
    });
    renderPanel({}, client);

    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    expect(await screen.findByRole("option", { name: "6.1 Sol" })).toBeInTheDocument();
    expect(invokeCmds("acp_status")).toHaveLength(0);
  });

  it("does not require navigating to chat when the live session is on another runtime", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    act(() => {
      useAcpProfilesStore.getState().switchActiveProfileId("opencode-v2");
    });
    vi.mocked(invoke).mockImplementation((cmd: string) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "acp_status")
        return Promise.resolve({
          available: true,
          activeProfileId: "opencode-v2",
          liveProfileId: "codex",
          profiles: [],
          sessionModelOptions: null,
        });
      if (cmd === "chapter_segmentation_status")
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    await waitFor(() => expect(screen.getByText("正片")).toBeInTheDocument());
    await waitFor(() => expect(invokeCmds("acp_models_discover")).toHaveLength(1));
    expect(screen.queryByRole("button", { name: "去 AI 对话连接" })).toBeNull();
    expect(invokeCmds("acp_connect")).toHaveLength(0);

    act(() => {
      useChatUiStore.getState().closeChat();
      useAcpProfilesStore.getState().switchActiveProfileId("codex");
      useAcpSettingsStore.getState().patchSettings({ modelId: "", reasoningEffort: "" });
    });
  });

  it("cancels a queued resegment task from the inline progress region", async () => {
    chapters = [{ id: 1, startMs: 0, endMs: null, title: "正片" }];
    const queued = {
      ...segmentationSnapshot,
      taskKey: "chapter-resegmentation:C:\\v\\a.mp4:C:\\v\\a.mp4",
      taskType: "chapter_resegmentation",
      status: "pending",
      attemptCount: 0,
      draftChapters: [],
    };
    vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
      if (cmd === "media_inspect")
        return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters });
      if (cmd === "library_context_for_media") return Promise.resolve(null);
      if (cmd === "chapter_segmentation_status") {
        const resegment = Boolean(
          (args as { request?: { resegment?: boolean } } | undefined)?.request?.resegment,
        );
        if (resegment) return Promise.resolve(queued);
        return Promise.reject({ code: "NotFound", message: "尚未开始该媒体的 AI 分段" });
      }
      if (cmd === "chapter_segmentation_cancel") return Promise.resolve({ ...queued, status: "failed" });
      if (cmd === "player_seek")
        return Promise.resolve({ status: "Paused", currentTimeMs: 0 });
      return Promise.resolve(null);
    });
    renderPanel();

    const cancelButton = await screen.findByRole("button", { name: "取消任务" });
    await waitFor(() => expect(cancelButton).not.toBeDisabled());
    fireEvent.click(cancelButton);
    await waitFor(() => {
      expect(invokeCmds("chapter_segmentation_cancel").length).toBeGreaterThan(0);
    });
  });
});
