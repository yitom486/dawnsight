import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { invoke } from "@tauri-apps/api/core";

import { usePlayerStore, useTrackStore } from "@/features/player";
import { useProgressStore } from "@dawnsight/player-ui";

import type { StoryArchive } from "../types";
import { StoryArchivePanel } from "./StoryArchivePanel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {},
}));

function makeArchive(overrides: Partial<StoryArchive> = {}): StoryArchive {
  return {
    seriesStableId: "tmdb:tv:999",
    seriesTitle: "悬疑长剧示例",
    isSeries: true,
    currentSeason: 1,
    currentEpisode: 5,
    positionMs: 320_000,
    scopeMode: "up_to_anchor",
    coverage: {
      totalEpisodes: 24,
      episodesInScope: 5,
      indexedSubtitleEpisodes: 5,
      analyzedChapterEpisodes: 3,
    },
    stats: {
      entityCount: 2,
      eventCount: 1,
      relationCount: 1,
      foreshadowOpenCount: 1,
      foreshadowResolvedCount: 0,
      inferredCount: 1,
    },
    entities: [
      {
        id: 1,
        kind: "character",
        displayName: "林远",
        aliases: ["小林", "林记者"],
        summary: "追查旧案的记者",
        firstSeenSeason: 1,
        firstSeenEpisode: 1,
        firstSeenMs: 180_000,
        source: "chat",
        userLocked: false,
      },
      {
        id: 2,
        kind: "character",
        displayName: "苏晴",
        aliases: [],
        summary: "法医顾问",
        firstSeenSeason: 1,
        firstSeenEpisode: 2,
        firstSeenMs: 60_000,
        source: "chapter",
        userLocked: false,
      },
    ],
    claims: [
      {
        id: 10,
        kind: "relation",
        epistemic: "observed",
        status: "active",
        subjectName: "林远",
        objectName: "苏晴",
        predicate: "合作 → 怀疑",
        title: "林远与苏晴关系变化",
        summary: "第5集发现苏晴隐瞒了化验单。",
        revealedSeason: 1,
        revealedEpisode: 5,
        revealedMs: 300_000,
        occurred: { season: 1, episode: 2, positionMs: 60_000 },
        confidence: 0.9,
        sourceAgent: "chat",
        userLocked: false,
        evidence: [
          {
            season: 1,
            episode: 5,
            startMs: 280_000,
            endMs: 295_000,
            quote: "化验单为什么少了一页？",
            mediaType: "subtitle",
          },
        ],
      },
      {
        id: 11,
        kind: "event",
        epistemic: "observed",
        status: "active",
        subjectName: "林远",
        objectName: null,
        predicate: null,
        title: "发现神秘信件",
        summary: "林远在书房抽屉夹层找到匿名信。",
        revealedSeason: 1,
        revealedEpisode: 3,
        revealedMs: 755_000,
        confidence: 0.95,
        sourceAgent: "chapter",
        userLocked: false,
        evidence: [
          {
            season: 1,
            episode: 3,
            startMs: 755_000,
            endMs: 770_000,
            quote: "这封信是谁留下的？",
            mediaType: "subtitle",
          },
        ],
      },
      {
        id: 12,
        kind: "foreshadow",
        epistemic: "inferred",
        status: "active",
        subjectName: "林远",
        objectName: null,
        predicate: null,
        title: "匿名信寄件人身份",
        summary: "可能与十年前旧案的目击者有关。",
        revealedSeason: 1,
        revealedEpisode: 4,
        revealedMs: 500_000,
        confidence: 0.7,
        sourceAgent: "chat",
        userLocked: false,
        evidence: [],
      },
    ],
    ...overrides,
  };
}

function renderPanel() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <StoryArchivePanel />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useTrackStore.setState({ subtitleChoiceId: "embedded:1" });
  usePlayerStore.setState({
    currentFile: "/videos/show/S01E05.mkv",
    currentTimeMs: 320_000,
    durationMs: 2_700_000,
    status: "Paused",
    seek: vi.fn(async () => undefined),
    openPath: vi.fn(async () => true),
  });
  useProgressStore.setState({ byPath: {} });
  vi.mocked(invoke).mockImplementation(async (cmd: string) => {
    switch (cmd) {
      case "story_archive_get":
        return makeArchive();
      case "story_knowledge_cues":
        return [{ startMs: 309000, endMs: 311000, quote: "我也收到信了。" }];
      case "story_claim_update":
        return {
          ...makeArchive().claims[0]!,
          status: "confirmed",
          userLocked: true,
          sourceAgent: "user",
        };
      case "story_claim_delete":
      case "story_entity_delete":
        return true;
      case "story_entity_update":
        return {
          ...makeArchive().entities[0]!,
          summary: "已校对简介",
          userLocked: true,
          source: "user",
        };
      case "story_memory_clear":
        return { claimsDeleted: 1, entitiesDeleted: 0 };
      case "library_resolve_episode_file":
        return "/videos/show/S01E03.mkv";
      default:
        return null;
    }
  });
});

afterEach(() => {
  cleanup();
});

describe("StoryArchivePanel", () => {
  it("renders a quiet empty state without querying when no media is open", () => {
    usePlayerStore.setState({ currentFile: null });
    renderPanel();
    expect(screen.getByText("打开视频后自动展示剧情档案")).toBeInTheDocument();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("displays overview stats, spoiler switch, entity drill-down, and locks user edits", async () => {
    const user = userEvent.setup();
    renderPanel();

    expect(await screen.findByText("悬疑长剧示例")).toBeInTheDocument();
    expect(screen.getByText("林远")).toBeInTheDocument();
    expect(screen.getByText("别名：小林、林记者")).toBeInTheDocument();

    // Expand entity detail card to view relations and milestones
    await user.click(screen.getByText("林远"));
    expect(screen.getByText("相关人物与关系")).toBeInTheDocument();
    expect(screen.getByText("合作 → 怀疑")).toBeInTheDocument();
    expect(screen.getByText("关键经历")).toBeInTheDocument();
    expect(screen.getByText("发现神秘信件")).toBeInTheDocument();

    // Inline edit entity and save (locks row)
    await user.click(screen.getByRole("button", { name: "编辑" }));
    const bioInput = screen.getByLabelText("档案实体简介");
    await user.clear(bioInput);
    await user.type(bioInput, "已校对简介");
    await user.click(screen.getByRole("button", { name: "保存并锁定" }));

    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("story_entity_update", {
        input: {
          mediaPath: "/videos/show/S01E05.mkv",
          entityId: 1,
          displayName: "林远",
          kind: "character",
          summary: "已校对简介",
        },
      });
    });

    // Switch spoiler scope to full_series
    await user.selectOptions(screen.getByLabelText("防剧透范围"), "full_series");
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith(
        "story_archive_get",
        expect.objectContaining({ scopeMode: "full_series" }),
      );
    });
  });

  it("hides stale results immediately when tightening scope and never reuses unfiltered data", async () => {
    const user = userEvent.setup();
    renderPanel();
    expect(await screen.findByText("林远")).toBeInTheDocument();
    const select = screen.getByLabelText("防剧透范围");
    let resolveStrict!: (value: StoryArchive) => void;
    vi.mocked(invoke).mockReturnValueOnce(new Promise<StoryArchive>((resolve) => {
      resolveStrict = resolve;
    }));
    await user.selectOptions(select, "strict");
    expect(screen.queryByText("林远")).toBeNull();
    expect(invoke).toHaveBeenLastCalledWith("story_archive_get",
      expect.objectContaining({ scopeMode: "strict", positionMs: 320_000 }));
    resolveStrict(makeArchive({
      scopeMode: "strict",
      entities: [],
      claims: [],
      coverage: { ...makeArchive().coverage, watchedMs: 0 },
    }));
    expect(await screen.findByText(/本集尚无可确认/)).toBeInTheDocument();
    await user.selectOptions(select, "rewatch");
    await waitFor(() => expect(invoke).toHaveBeenLastCalledWith("story_archive_get",
      expect.objectContaining({ scopeMode: "rewatch" })));
    // The mock returned an unfiltered archive with a mismatched scope.
    expect(screen.queryByText("林远")).toBeNull();
  });

  it("supports same-episode seek, cross-episode confirmed jump, foreshadow resolve, and memory clear", async () => {
    const user = userEvent.setup();
    const seekMock = vi.fn(async () => undefined);
    const openPathMock = vi.fn(async () => true);
    usePlayerStore.setState({ seek: seekMock, openPath: openPathMock });
    renderPanel();

    await screen.findByText("悬疑长剧示例");

    // Same-episode evidence jump in 关系 tab seeks immediately
    await user.click(screen.getByRole("tab", { name: "关系" }));
    expect(screen.getByText("发生于 第 02 集 · 1:00")).toBeInTheDocument();
    expect(screen.getByText("揭晓于 第 05 集 · 5:00")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /第 05 集 · 4:40/ }));
    expect(seekMock).toHaveBeenCalledWith(280_000);

    // Cross-episode evidence jump in 时间线 tab prompts inline confirm then opens + seeks
    await user.click(screen.getByRole("tab", { name: "时间线" }));
    await user.click(screen.getByRole("button", { name: /第 03 集 · 12:35/ }));
    expect(
      await screen.findByText(/切换到第 03 集并保存当前进度/),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "切换并跳转" }));
    await waitFor(() => {
      expect(openPathMock).toHaveBeenCalledWith("/videos/show/S01E03.mkv", {
        rebuildPlaylist: true,
      });
      expect(seekMock).toHaveBeenCalledWith(755_000);
    });

    // Mark foreshadowing resolved in 伏笔 tab
    await user.click(screen.getByRole("tab", { name: "伏笔" }));
    expect(screen.getByText("匿名信寄件人身份")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "标为已回收" }));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("story_claim_update", {
        input: expect.objectContaining({ claimId: 12, status: "resolved" }),
      });
    });

    // Knowledge coverage + inline confirmed clear in 知识库 tab
    await user.click(screen.getByRole("tab", { name: "知识库" }));
    expect(screen.getByText("5 / 5 集（共 24 集）")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /清理第 05 集记忆/ }));
    await user.click(screen.getByRole("button", { name: "确认清理" }));
    await waitFor(() => {
      expect(invoke).toHaveBeenCalledWith("story_memory_clear", {
        mediaPath: "/videos/show/S01E05.mkv",
        season: 1,
        episode: 5,
      });
    });
  });

  it("ranks AI-enriched entities ahead of empty cast stubs, supports stat-tile tab jumps, and shows refresh sync feedback", async () => {
    const user = userEvent.setup();
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd !== "story_archive_get") return null;
      return makeArchive({
        entities: [
          {
            id: 99,
            kind: "character",
            displayName: "Empty Cast Stub",
            aliases: [],
            summary: null,
            firstSeenSeason: null,
            firstSeenEpisode: null,
            firstSeenMs: null,
            source: "metadata_cast",
            userLocked: false,
          },
          ...makeArchive().entities,
        ],
      });
    });

    renderPanel();
    await screen.findByText("悬疑长剧示例");

    const cards = screen.getAllByRole("article");
    expect(cards[0]).toHaveTextContent("林远");
    expect(cards[cards.length - 1]).toHaveTextContent("Empty Cast Stub");

    // Clicking the Relations stat tile jumps directly to the Relations tab
    await user.click(screen.getByRole("button", { name: "查看关系（1）" }));
    expect(screen.getByText("合作 → 怀疑")).toBeInTheDocument();
    expect(screen.getByText("第5集发现苏晴隐瞒了化验单。")).toBeInTheDocument();

    // Clicking manual refresh refetches from SQLite and shows sync confirmation
    await user.click(screen.getByRole("button", { name: "刷新剧情档案" }));
    expect(
      await screen.findByText("已从本地数据库同步最新剧情档案。"),
    ).toBeInTheDocument();
  });
});

it.each([false, true])("gates confirmed inferences on user confirmation (%s)", async (userLocked) => {
  const user = userEvent.setup();
  const archive = makeArchive();
  archive.claims[1] = {
    ...archive.claims[1]!, epistemic: "inferred", status: "confirmed", userLocked,
    sourceAgent: userLocked ? "user" : "chapter",
  };
  vi.mocked(invoke).mockResolvedValueOnce(archive);
  renderPanel();
  await user.click(await screen.findByRole("tab", { name: "时间线" }));
  expect(screen.getByText("发现神秘信件")).toBeInTheDocument();
  expect(!!screen.queryByText("标记角色获知")).toBe(userLocked);
  expect(!!screen.queryByText("待核实")).toBe(!userLocked);
});

it("requires an explicit actor and a complete line before marking knowledge", async () => {
  const user = userEvent.setup();
  renderPanel();
  await user.click(await screen.findByRole("tab", { name: "时间线" }));
  await user.click(screen.getByRole("button", { name: "标记角色获知" }));
  const save = screen.getByRole("button", { name: "保存标记" });
  expect(save).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "苏晴" }));
  expect(save).toBeDisabled();
  await user.click(await screen.findByText("我也收到信了。"));
  expect(save).toBeEnabled();
  await user.click(save);
  await waitFor(() => expect(invoke).toHaveBeenCalledWith("story_knowledge_record", {
    input: {
      claimId: 11, name: "苏晴", entityId: 2, title: "发现神秘信件",
      summary: "林远在书房抽屉夹层找到匿名信。", predicate: null,
      source: {
        mediaPath: "/videos/show/S01E05.mkv", seriesStableId: "tmdb:tv:999",
        choiceId: "embedded:1", revision: expect.any(Number), positionMs: 320000,
      },
      line: { startMs: 309000, endMs: 311000, quote: "我也收到信了。" },
    },
  }));
  await waitFor(() => expect(screen.queryByText("保存标记")).toBeNull());
});

it("keeps the witness separate from the subject and hides it immediately in strict mode", async () => {
  const user = userEvent.setup();
  const archive = makeArchive();
  archive.claims[1]!.knownBy = [{
    id: 77, entityId: 2, name: "苏晴", season: 1, episode: 5, startMs: 309000, knownByMs: 311000,
    quote: "我也收到信了。",
  }];
  vi.mocked(invoke).mockResolvedValueOnce(archive);
  renderPanel();
  await user.click(await screen.findByText("苏晴"));
  expect(screen.getByText("已知事实 · 手动标记")).toBeInTheDocument();
  expect(screen.getByText(/我也收到信了/)).toBeInTheDocument();
  await user.click(screen.getByRole("tab", { name: "时间线" }));
  await user.click(screen.getByText("移除标记"));
  expect(invoke).not.toHaveBeenCalledWith("story_knowledge_remove", expect.anything());
  await user.click(screen.getByText("取消"));
  vi.mocked(invoke).mockResolvedValueOnce(makeArchive({ scopeMode: "strict" }));
  await user.selectOptions(screen.getByLabelText("防剧透范围"), "strict");
  expect(screen.queryByText(/我也收到信了/)).toBeNull();
  expect(await screen.findByText("发现神秘信件")).toBeInTheDocument();
  expect(screen.queryByText("标记角色获知")).toBeNull();
});

it("refuses to render diagnostics or to accept a rejected mark as saved", async () => {
  const user = userEvent.setup();
  renderPanel();
  await user.click(await screen.findByRole("tab", { name: "时间线" }));
  await user.click(screen.getByText("标记角色获知"));
  await user.click(screen.getByRole("button", { name: "林远" }));
  await user.click(await screen.findByText("我也收到信了。"));
  vi.mocked(invoke).mockRejectedValueOnce({ code: "InvalidInput", message: "台词已变化", details: "/private.srt" });
  await user.click(screen.getByText("保存标记"));
  expect((await screen.findByRole("alert")).textContent).toBe("台词已变化");
  expect(screen.getByText("保存标记")).toBeInTheDocument();
  expect(screen.queryByText("移除标记")).toBeNull();
});

it("previews watched sources and plays only explicitly selected marks in episode order", async () => {
  const user = userEvent.setup();
  const archive = makeArchive({ scopeMode: "strict" });
  const mark = { id: 77, entityId: 2, name: "苏晴", season: 1, episode: 4, startMs: 309000,
    knownByMs: 311000, quote: "我也收到信了。" };
  archive.claims[1]!.knownBy = [mark, { ...mark, id: 78, name: "林远" },
    { ...mark, id: 79, episode: 5, quote: "是那封信。" }];
  renderPanel();
  await user.click(await screen.findByRole("tab", { name: "时间线" }));
  vi.mocked(invoke).mockResolvedValueOnce(archive);
  await user.selectOptions(screen.getByLabelText("防剧透范围"), "strict");
  const play = await screen.findByText("连续回看 2 段");
  expect(screen.getByText(/是那封信/)).toBeInTheDocument();
  expect(invoke).not.toHaveBeenCalledWith("story_knowledge_replay", expect.anything());
  vi.mocked(invoke).mockRejectedValueOnce({ code: "InvalidInput", message: "来源已变化", details: "secret.mp4" });
  await user.click(play);
  const input = { mediaPath: "/videos/show/S01E05.mkv", seriesStableId: archive.seriesStableId,
    claimId: archive.claims[1]!.id, revision: expect.any(Number), scopeMode: "strict", positionMs: 320000 };
  expect(invoke).toHaveBeenLastCalledWith("story_knowledge_replay", { input: { ...input, marks: [77, 79] } });
  expect((await screen.findByRole("alert")).textContent).toBe("来源已变化");
  vi.mocked(invoke).mockResolvedValueOnce(undefined);
  await user.click(screen.getByRole("button", { name: /回看原片.*第 05 集/ }));
  expect(invoke).toHaveBeenLastCalledWith("story_knowledge_replay", { input: { ...input, marks: [79] } });
  expect(usePlayerStore.getState().openPath).not.toHaveBeenCalled();
  expect(usePlayerStore.getState().seek).not.toHaveBeenCalled();
});

describe("explicit earlier episode import", () => {
  beforeEach(() => {
    useAcpProfilesStore.setState({ activeProfileId: "codex", profiles: [] });
    vi.mocked(invoke).mockImplementation(async (command) => {
      switch (command) {
        case "story_archive_get":
          return makeArchive({ currentSeason: 2, currentEpisode: 7 });
        case "acp_status":
          return { profiles: [{ id: "codex", name: "Codex", kind: "codex" }] };
        case "acp_models_discover":
          return { connected: true, options: { models: [{ name: "Small", value: "small" }] } };
        case "story_subtitle_search":
          return {
            sources: [{ season: 2, episode: 4, token: "track-4", label: "中文", analyzed: false, lines: 2, matches: 1 }],
            snapshot: "version", total: 1, unavailable: 0,
            hits: [{ source: "track-4", ordinal: 0, span: 1, startMs: 2000, endMs: 4500, quote: "一起去看海",
              before: [], after: ["到了就寄信"], playable: true, titles: [], aliases: [] }],
          };
        case "story_subtitle_replay":
          throw { code: "InvalidInput", message: "字幕已变化", details: "sensitive path" };
        case "story_backfill_preview":
          return Array.from({ length: 7 }, (_, index) => ({
            season: index ? 2 : 1,
            episode: index || 8,
            problem: index === 3 ? "没有可用文本字幕" : null,
            tracks: index === 3 ? [] : [
              { label: "中文", token: "zh-" + index, done: false, relationsOnly: index === 1, stored: index === 1 || index === 4 },
              ...(index === 2 ? [
                { label: "英文", token: "en-2", done: false, language: "eng" },
                { label: "韩语强制", token: "ko-forced", language: "kor", suspect: true, packets: 3000, done: false },
                { label: "韩语", token: "ko-full", language: "ko-KR", packets: 896, done: false },
              ] : []),
            ],
          }));
        case "story_backfill_inspect":
          return { hash: "preview", count: 12, firstMs: 1000, lastMs: 9000, sparse: true, examples: [[1000,"안녕하세요"]] };
        case "story_backfill_run":
          return new Promise(() => {});
        default:
          return null;
      }
    });
  });

  afterEach(() => useAcpProfilesStore.setState({ profiles: [] }));

  it("opts into archive links, distinguishes inferred titles and follows an event across tracks", async () => {
    const user = userEvent.setup();
    renderPanel();
    await user.click(await screen.findByRole("button", { name: "字幕库" }));
    const toggle = await screen.findByRole("button", { name: "联查别名与剧情" });
    await screen.findByText("一起去看海");
    expect(toggle).toHaveAttribute("aria-pressed", "false");
    await user.type(screen.getByLabelText("搜索已存字幕"), "周禾");
    vi.mocked(invoke).mockResolvedValueOnce({
      sources: [{ season: 1, episode: 1, label: "中文", token: "a", matches: 1, lines: 100 }],
      hits: [{ source: "a", ordinal: 2, span: 1, quote: "阿禾在灯塔", startMs: 1200, endMs: 2000,
        before: [], after: [], playable: false, aliases: ["周禾 → 阿禾"],
        titles: [{ title: "蓝色车票", matched: false, confirmed: false }] }],
      total: 1, unavailable: 0, snapshot: "links",
    });
    await user.click(toggle);
    expect(await screen.findByText("档案别名 · 周禾 → 阿禾")).toBeInTheDocument();
    expect(screen.getByText("相关剧情 · 待核实")).toBeInTheDocument();
    expect(screen.queryByText("回看原句")).not.toBeInTheDocument();
    expect(screen.getByText("1 集 · 1 处")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "跨集查找剧情「蓝色车票」" }));
    expect(invoke).toHaveBeenLastCalledWith("story_subtitle_search", { input: {
      text: "蓝色车票", source: null, offset: 0, snapshot: null, related: true, mediaPath: "/videos/show/S01E05.mkv",
    } });
    expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd.startsWith("acp_"))).toBe(false);
  });

  it("browses prior quotes and imports only missing versions without a model or ACP status call", async () => {
    const user = userEvent.setup();
    renderPanel();
    await user.click(await screen.findByRole("button", { name: "字幕库" }));
    expect(await screen.findByText("一起去看海")).toBeInTheDocument();
    expect(screen.queryByText("到了就寄信")).not.toBeInTheDocument();
    await user.click(screen.getByText("看上下文"));
    expect(screen.getByText("到了就寄信")).toBeInTheDocument();
    await user.click(screen.getByText("回看原句"));
    expect((await screen.findByRole("alert")).textContent).toBe("字幕已变化");
    expect(invoke).toHaveBeenCalledWith("story_subtitle_replay", {
      input: { mediaPath: "/videos/show/S01E05.mkv", revision: usePlayerStore.getState().revision,
        source: "track-4", ordinal: 0, span: 1 },
    });
    expect(usePlayerStore.getState().openPath).not.toHaveBeenCalled();
    await user.click(screen.getByText("本地导入字幕"));
    expect(screen.queryByLabelText("补录模型")).not.toBeInTheDocument();
    await user.click(await screen.findByText("清空选择"));
    expect(screen.getByText("仅本地入库 · 0 集")).toBeDisabled();
    await user.click(screen.getByText("仅选本季单轨"));
    await user.click(screen.getByText("仅本地入库 · 2 集"));
    const calls = vi.mocked(invoke).mock.calls;
    expect(calls.some(([cmd]) => cmd.startsWith("acp_"))).toBe(false);
    const input = calls.find(([cmd]) => cmd === "story_backfill_run")?.[1];
    expect(input).toMatchObject({
      target: { mode: "local" },
      selection: [5, 6].map((episode) => ({ season: 2, episode, token: "zh-" + episode })),
    });
    expect(input).not.toHaveProperty("profiles");
  });

  it("selects only matching non-forced tracks and requires consent for sparse dialogue", async () => {
    const user = userEvent.setup();
    renderPanel();
    await user.click(await screen.findByRole("button", { name: "AI 补录前集" }));
    await screen.findByRole("combobox", { name: "补录模型" });
    await user.selectOptions(screen.getByLabelText("首选字幕语言"), "ko");
    await user.click(screen.getByText("仅选本季匹配轨"));
    expect(screen.getByLabelText("第 2 季 · 第 2 集字幕")).toHaveValue("ko-full");
    expect(screen.getByText("分析并入库 · 1 集")).toBeEnabled();
    await user.selectOptions(screen.getByLabelText("解读语言"), "en");
    await user.click(screen.getByLabelText("第 2 季 · 第 2 集预览字幕"));
    expect(await screen.findByText("안녕하세요")).toBeInTheDocument();
    expect(screen.getByText("分析并入库 · 1 集")).toBeDisabled();
    expect(invoke).not.toHaveBeenCalledWith("story_backfill_run", expect.anything());
    await user.click(screen.getByRole("checkbox", { name: "已核对，仍使用这条字幕" }));
    await user.click(screen.getByText("逐集审核后入库"));
    await user.click(screen.getByText("分析并审核 · 1 集"));
    expect(invoke).toHaveBeenCalledWith("story_backfill_run", expect.objectContaining({
      selection: [expect.objectContaining({ episode: 2, token: "ko-full", sampleHash: "preview" })],
      target: expect.objectContaining({ language: "en", review: true }),
    }));
  });

  it("loads the profile on first use, requires explicit track consent and cancels on exit", async () => {
    const user = userEvent.setup();
    const view = renderPanel();
    await user.click(await screen.findByRole("button", { name: "AI 补录前集" }));
    const models = await screen.findByRole("combobox", { name: "补录模型" });
    expect(screen.getByText("分析并入库 · 3 集")).toBeEnabled();
    const legacy = screen.getByRole("checkbox", {name:/第 2 季 · 第 1 集/});
    expect(screen.getByText("仅补关系")).toBeInTheDocument();
    expect(legacy).not.toBeChecked();
    await user.click(legacy);
    expect(screen.getByText("分析并入库 · 4 集")).toBeEnabled();
    await user.click(legacy);
    expect(invoke).not.toHaveBeenCalledWith("story_backfill_run", expect.anything());
    expect(screen.getByRole("checkbox", { name: "第 1 季 · 第 8 集" })).not.toBeChecked();
    expect(screen.getByText("没有可用文本字幕")).toBeInTheDocument();
    await user.selectOptions(models, "small");
    await user.selectOptions(screen.getByRole("combobox", { name: "第 2 季 · 第 2 集字幕" }), "en-2");
    await user.click(screen.getByRole("checkbox", { name: "第 2 季 · 第 2 集" }));
    await user.click(screen.getByText("分析并入库 · 4 集"));
    const input = vi.mocked(invoke).mock.calls.find(([name]) => name === "story_backfill_run")?.[1];
    expect(input).toMatchObject({
      target: { mode: "analysis", modelId: "small" },
      selection: [2, 4, 5, 6].map((episode) => ({
        season: 2, episode, token: episode === 2 ? "en-2" : "zh-" + episode,
      })),
    });
    expect(screen.getByText("停止补录")).toBeEnabled();
    view.unmount();
    expect(invoke).toHaveBeenCalledWith("story_backfill_cancel", {
      requestId: (input as { requestId: string }).requestId,
    });
  });
});

it("groups reversed pairs, keeps simultaneous accounts and older corrections",async()=>{
 const user=userEvent.setup();
 const archive=makeArchive();
 const first=archive.claims[0]!;
 archive.claims.push({...first,id:41,subjectName:"苏晴",objectName:"林远",summary:"另一种解读"},
 {...first,id:42,status:"superseded",revealedEpisode:2,summary:"此前合作"});
 vi.mocked(invoke).mockResolvedValueOnce(archive);
 renderPanel();
 await user.click(await screen.findByRole("tab",{name:"关系"}));
 expect(screen.getByText(/同一时刻有不同说法/)).toBeInTheDocument();
 expect(screen.getByText("另一种解读")).toBeInTheDocument();
 await user.click(screen.getByRole("button",{name:/收起关系历程/}));
 expect(screen.queryByText("此前合作")).toBeNull();
 await user.click(screen.getByRole("button",{name:/展开关系历程/}));
 expect(screen.getByText("此前合作")).toBeInTheDocument();
 await user.click(screen.getByRole("tab",{name:"回顾"}));
 expect(screen.queryByText(/此前合作/)).toBeNull();
});

it("filters the local recap by character, season and episode and opens evidence",async()=>{
 const user=userEvent.setup();
 const archive=makeArchive();
 archive.claims.push({...archive.claims[0]!,id:55,revealedSeason:2,summary:"第二季重逢"});
 vi.mocked(invoke).mockResolvedValueOnce(archive);
 renderPanel();
 await user.click(await screen.findByRole("tab",{name:"回顾"}));
 expect(screen.getByText(/匿名信/)).toBeInTheDocument();
 await user.selectOptions(screen.getByLabelText("回顾人物"),"2");
 expect(screen.queryByText(/匿名信/)).toBeNull();
 await user.selectOptions(screen.getByLabelText("回顾季"),"1");
 expect(screen.queryByText(/第二季重逢/)).toBeNull();
 await user.selectOptions(screen.getByLabelText("回顾集"),"5");
 await user.click(screen.getByRole("button",{name:/第 1 季 · 第 5 集/}));
 expect(screen.getByRole("button",{name:/第 05 集 · 4:40/})).toBeInTheDocument();
});

it("keeps a cited alias tentative until explicit confirmation",async()=>{
 const user=userEvent.setup();
 const archive=makeArchive();
 archive.claims.push({...archive.claims[1]!,id:444,kind:"fact",predicate:"Lin",sourceAgent:"alias-proposal",
   evidence:[{...archive.claims[1]!.evidence[0]!,quote:"林远也叫 Lin。"}]});
 vi.mocked(invoke).mockResolvedValueOnce(archive);
 renderPanel();
 await user.click(await screen.findByText("林远"));
 await user.click(screen.getByRole("button",{name:"候选 · Lin"}));
 expect(screen.getByLabelText("人物别名")).toHaveValue("Lin");
 expect(invoke).not.toHaveBeenCalledWith("story_alias_edit",expect.anything());
 await user.click(screen.getByRole("button",{name:"确认别名"}));
 await waitFor(()=>expect(invoke).toHaveBeenCalledWith("story_alias_edit",{input:{
   mediaPath:"/videos/show/S01E05.mkv",series:"tmdb:tv:999",entityId:1,alias:"Lin",remove:false
 }}));
});
