import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { usePlayerStore } from "@/features/player";

import { SubtitleWorkshopPanel } from "./SubtitleWorkshopPanel";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: vi.fn().mockImplementation(() => ({ onmessage: null })),
}));

import { invoke } from "@tauri-apps/api/core";

const LONG_RELEASE = `超长发布组标题不断尾ReleaseNameWithoutSpaces${"长".repeat(48)}尾`;

function mockBackend(
  overrides: Record<string, (cmd: string, args?: unknown) => Promise<unknown>> = {},
) {
  vi.mocked(invoke).mockImplementation((cmd: string, args?: unknown) => {
    if (overrides[cmd]) return overrides[cmd](cmd, args);
    if (cmd === "subtitle_providers" || cmd === "subtitle_provider_status")
      return Promise.resolve([{ id: "subdl", hasKey: false }]);
    if (cmd === "subtitle_list_choices") return Promise.resolve([]);
    if (cmd === "subtitle_load_choice") return Promise.resolve({ choiceId: null, cues: [] });
    if (cmd === "asr_status")
      return Promise.resolve({ available: false, installSupported: false, models: [], catalog: [] });
    if (cmd === "media_inspect")
      return Promise.resolve({ path: "C:\\v\\a.mp4", streams: [], chapters: [] });
    if (cmd === "library_context_for_media") return Promise.resolve(null);
    if (cmd === "library_parse_filename") return Promise.resolve(null);
    if (cmd === "library_agent_models_discover") return Promise.resolve(null);
    if (cmd === "acp_models_discover")
      return Promise.resolve({ connected: false, options: { models: [], reasoning: [] }, message: "" });
    return Promise.resolve(null);
  });
}

function renderWorkshop() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return render(
    <QueryClientProvider client={client}>
      <SubtitleWorkshopPanel />
    </QueryClientProvider>,
  );
}

/** Rendered copy and naming attributes, excluding the editable secret field. */
function surfacedText() {
  const clone = document.documentElement.cloneNode(true) as HTMLElement;
  for (const el of Array.from(clone.querySelectorAll('input[type="password"]'))) {
    (el as HTMLInputElement).value = "";
    el.removeAttribute("value");
  }
  const attrs: string[] = [];
  for (const el of Array.from(clone.querySelectorAll("*"))) {
    for (const attr of ["title", "aria-label", "aria-description", "alt"]) {
      const v = el.getAttribute(attr);
      if (v) attrs.push(v);
    }
  }
  return { html: clone.outerHTML, attrs: attrs.join("\n") };
}

beforeEach(() => {
  mockBackend();
  usePlayerStore.setState({
    currentFile: "C:\\v\\a.mp4",
    status: "Paused",
    currentTimeMs: 500,
  });
  localStorage.clear();
});

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  localStorage.clear();
});

describe("OnlineSubtitleSection presentation", () => {
  it("keeps drafts when collapsed and never starts a search or import on expansion", async () => {
    let release!: (value: unknown) => void;
    const parsed = new Promise((resolve) => { release = resolve; });
    mockBackend({ library_parse_filename: () => parsed });
    renderWorkshop();
    const online = screen.getByRole("button", { name: "在线字幕" });
    fireEvent.click(online);
    fireEvent.change(await screen.findByLabelText("片名"), { target: { value: "示例影片" } });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), { target: { value: "draft-secret" } });
    fireEvent.click(online);
    await waitFor(() => expect(screen.queryByLabelText("片名")).not.toBeInTheDocument());
    expect(document.body.textContent).not.toContain("draft-secret");
    release({ key: "迟到的片名", season: 2 });
    fireEvent.click(online);
    await waitFor(() => expect(screen.getByLabelText("季")).toHaveValue("2"));
    expect(screen.getByLabelText("片名")).toHaveValue("示例影片");
    expect(screen.getByLabelText(/SubDL Key/)).toHaveValue("draft-secret");
    const commands = vi.mocked(invoke).mock.calls.map(([cmd]) => cmd);
    expect(commands).not.toContain("subtitle_search_online");
    expect(commands).not.toContain("research_import");
  });

  it("names fields with their visible Chinese labels", async () => {
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    expect(screen.getByLabelText(/SubDL Key/)).toBeInTheDocument();
    expect(screen.getByLabelText("片名")).toBeInTheDocument();
    expect(screen.getByLabelText("季")).toBeInTheDocument();
    expect(screen.getByLabelText("集")).toBeInTheDocument();
    expect(screen.getByLabelText("优先语言")).toBeInTheDocument();
  });

  it("distinguishes provider loading from unconfigured", async () => {
    let release!: (value: unknown) => void;
    const gate = new Promise((resolve) => {
      release = resolve;
    });
    mockBackend({
      subtitle_providers: () => gate as Promise<unknown>,
      subtitle_provider_status: () => gate as Promise<unknown>,
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText(/检查中/)).toBeInTheDocument();
    });
    expect(screen.queryByText(/未配置/)).not.toBeInTheDocument();
    release([{ id: "subdl", hasKey: false }]);
    await waitFor(() => {
      expect(screen.getByText(/未配置/)).toBeInTheDocument();
    });
  });

  it("shows a mapped provider failure instead of a stuck loader", async () => {
    mockBackend({
      subtitle_providers: () => Promise.reject(new TypeError("providers exploded")),
      subtitle_provider_status: () => Promise.reject(new TypeError("providers exploded")),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.queryByText(/检查中/)).not.toBeInTheDocument();
    });
    expect(screen.getByText("操作失败，请重试")).toBeInTheDocument();
    expect(screen.queryByText(/providers exploded/)).not.toBeInTheDocument();
  });

  it("checks the typed key without saving and keeps it on failure", async () => {
    mockBackend({
      subtitle_validate_provider_key: () =>
        Promise.resolve({ verified: false, message: "Key 无效，请检查后重试" }),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), {
      target: { value: "test-key-123" },
    });
    fireEvent.click(screen.getByRole("button", { name: "检测" }));
    await waitFor(() => {
      expect(screen.getByText("Key 无效，请检查后重试")).toBeInTheDocument();
    });
    expect(
      (screen.getByLabelText(/SubDL Key/) as HTMLInputElement).value,
    ).toBe("test-key-123");
    expect(
      vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "subtitle_set_provider_key"),
    ).toBe(false);
  });

  it("maps a technical check failure without leaking internals", async () => {
    mockBackend({
      subtitle_validate_provider_key: () =>
        Promise.reject(new TypeError("CHECK_BACKEND exploded")),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), {
      target: { value: "test-key-123" },
    });
    fireEvent.click(screen.getByRole("button", { name: "检测" }));
    await waitFor(() => {
      expect(screen.getByText("操作失败，请重试")).toBeInTheDocument();
    });
    expect(screen.queryByText(/CHECK_BACKEND exploded/)).not.toBeInTheDocument();
    expect(document.body.textContent ?? "").not.toMatch(/TypeError|details/i);
  });

  it("saves the key once and clears the field", async () => {
    mockBackend({
      subtitle_set_provider_key: () => Promise.resolve({ id: "subdl", hasKey: true }),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), {
      target: { value: "save-me" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存 Key" }));
    await waitFor(() => {
      expect(
        vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "subtitle_set_provider_key"),
      ).toHaveLength(1);
    });
    expect(
      vi.mocked(invoke).mock.calls.find(([cmd]) => cmd === "subtitle_set_provider_key")?.[1],
    ).toMatchObject({ key: "save-me" });
    await waitFor(() => {
      expect((screen.getByLabelText(/SubDL Key/) as HTMLInputElement).value).toBe("");
    });
  });

  it("keeps the typed key when saving fails", async () => {
    mockBackend({
      subtitle_set_provider_key: () =>
        Promise.reject(new TypeError("SAVE_BACKEND exploded")),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), {
      target: { value: "keep-me" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存 Key" }));
    await waitFor(() => {
      expect(screen.getByText("操作失败，请重试")).toBeInTheDocument();
    });
    expect(
      (screen.getByLabelText(/SubDL Key/) as HTMLInputElement).value,
    ).toBe("keep-me");
    expect(screen.queryByText(/SAVE_BACKEND exploded/)).not.toBeInTheDocument();
  });

  it("maps a technical search failure without clearing the inputs", async () => {
    mockBackend({
      subtitle_search_online: () =>
        Promise.reject(new TypeError("SEARCH_BACKEND exploded")),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText("片名"), {
      target: { value: "Our Beloved Summer" },
    });
    fireEvent.click(screen.getByRole("button", { name: "搜索字幕" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toBeInTheDocument();
    });
    expect(screen.getByText("操作失败，请重试")).toBeInTheDocument();
    expect(screen.getByLabelText("片名")).toHaveValue("Our Beloved Summer");
    expect(screen.queryByText(/SEARCH_BACKEND exploded/)).not.toBeInTheDocument();
  });

  it("maps a technical download failure and keeps the row retryable", async () => {
    mockBackend({
      subtitle_search_online: () =>
        Promise.resolve([
          {
            provider: "subdl",
            language: "zh",
            releaseName: LONG_RELEASE,
            format: "srt",
            sizeBytes: 12345,
            cached: false,
          },
        ]),
      subtitle_download_candidate: () =>
        Promise.reject(new TypeError("DOWNLOAD_BACKEND exploded")),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole("button", { name: "搜索字幕" }));
    await waitFor(() => {
      expect(screen.getByText(LONG_RELEASE, { exact: false })).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole("button", { name: "下载" }));
    await waitFor(() => {
      expect(screen.getByRole("alert")).toBeInTheDocument();
    });
    expect(screen.getByText("操作失败，请重试")).toBeInTheDocument();
    expect(screen.queryByText(/DOWNLOAD_BACKEND exploded/)).not.toBeInTheDocument();
    expect(screen.getByText(LONG_RELEASE, { exact: false })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "下载" })).toBeEnabled();
  });

  it("renders long candidate names in full with cached state as text", async () => {
    mockBackend({
      subtitle_search_online: () =>
        Promise.resolve([
          {
            provider: "subdl",
            language: "zh",
            releaseName: LONG_RELEASE,
            format: "srt",
            sizeBytes: 12345,
            cached: true,
          },
        ]),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole("button", { name: "搜索字幕" }));
    await waitFor(() => {
      expect(screen.getByText(LONG_RELEASE, { exact: false })).toBeInTheDocument();
    });
    expect(screen.getByText(/已缓存/)).toBeInTheDocument();
  });

  it("disables everything while busy with zero additional calls", async () => {
    let release!: (value: unknown) => void;
    const gate = new Promise((resolve) => {
      release = resolve;
    });
    mockBackend({
      subtitle_search_online: () => gate as Promise<unknown>,
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.click(screen.getByRole("button", { name: "搜索字幕" }));
    await waitFor(() => {
      expect(screen.getByRole("button", { name: "搜索中…" })).toBeDisabled();
    });
    expect(screen.getByLabelText(/SubDL Key/)).toBeDisabled();
    const before = vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "subtitle_search_online").length;
    fireEvent.click(screen.getByRole("button", { name: "搜索中…" }));
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "subtitle_search_online"),
    ).toHaveLength(before);
    release([]);
    await waitFor(() => {
      expect(screen.getByText(/没有找到可用字幕/)).toBeInTheDocument();
    });
  });

  it("never surfaces the typed key outside its field", async () => {
    mockBackend({
      subtitle_validate_provider_key: () =>
        Promise.resolve({ verified: false, message: "Key 无效" }),
    });
    renderWorkshop();
    fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
    await waitFor(() => {
      expect(screen.getByText("搜索字幕")).toBeInTheDocument();
    });
    fireEvent.change(screen.getByLabelText(/SubDL Key/), {
      target: { value: "super-secret-key-999" },
    });
    fireEvent.click(screen.getByRole("button", { name: "检测" }));
    await waitFor(() => {
      expect(screen.getByText("Key 无效")).toBeInTheDocument();
    });
    const surfaced = surfacedText();
    expect(surfaced.html).not.toContain("super-secret-key-999");
    expect(surfaced.attrs).not.toContain("super-secret");
  });
});

it("only searches for missing subtitles after consent and defers ambiguous imports", async () => {
  const search = vi.fn(async () => ({
    kind: "candidates",
    items: [
      {
        language: "zh",
        provider: "subdl",
        releaseName: "候选甲",
        cached: false,
        format: "srt",
        sizeBytes: 32,
      },
      {
        language: "zh",
        provider: "subdl",
        releaseName: "候选乙",
        cached: false,
        format: "srt",
        sizeBytes: 31,
      },
    ],
  }));
  mockBackend({
    subtitle_provider_status: async () => [{ id: "subdl", hasKey: true }],
    research_import: search,
  });
  renderWorkshop();
  fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
  const button = await screen.findByRole("button", { name: "自动匹配并入库" });
  await waitFor(() => expect(button).toBeEnabled());
  expect(search).not.toHaveBeenCalled();
  fireEvent.click(button);
  await screen.findByText(/无法确认唯一匹配/);
  expect(search).toHaveBeenCalledTimes(1);
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(
        ([cmd]) =>
          cmd === "subtitle_download_candidate" || cmd === "research_report",
      ),
  ).toBe(false);
});

it("separates saving from analysis, labels expanded ideas and exports without another model call", async () => {
  const run = vi.fn(async () => ({
    title: "知识整理",
    summary: "核心原理",
    lines: 1,
    sections: [
      {
        title: "概念",
        summary: "核心原理",
        startMs: 1000,
        endMs: 3000,
        points: [
          {
            idea: "原文要点",
            expansion: "关联反例",
            evidence: [{ text: "字幕依据", startMs: 1000, endMs: 3000 }],
          },
        ],
      },
    ],
  }));
  const save = vi.fn(async () => false);
  mockBackend({
    subtitle_list_choices: async () => [
      { id: "embedded:1", label: "中文讲义", supported: true },
    ],
    research_import: async () => ({
      kind: "saved",
      choice: "embedded:1",
      lines: 1,
      added: true,
    }),
    research_report: run,
    research_export: save,
  });
  renderWorkshop();
  fireEvent.click(await screen.findByRole("button", { name: "仅本地入库" }));
  await screen.findByText(/已入库 1 句/);
  expect(run).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
  expect(screen.queryByRole("button", { name: "自动匹配并入库" })).toBeNull();
  fireEvent.change(screen.getByLabelText("本次报告模型"), {
    target: { value: "small" },
  });
  fireEvent.change(screen.getByLabelText("分析重点"), {
    target: { value: "举反例" },
  });
  fireEvent.click(screen.getByRole("button", { name: "生成详细报告" }));
  await screen.findByText(/待核实.*关联反例/);
  expect(run).toHaveBeenCalledWith(
    "research_report",
    expect.objectContaining({
      task: expect.objectContaining({
        choice: "embedded:1",
        focus: "举反例",
        frames: 0,
        expand: true,
        modelId: "small",
      }),
    }),
  );
  fireEvent.click(screen.getByRole("button", { name: "MD" }));
  await screen.findByText("已取消导出");
  expect(save).toHaveBeenCalledWith(
    "research_export",
    expect.objectContaining({ content: expect.stringContaining("字幕依据") }),
  );
  expect(run).toHaveBeenCalledTimes(1);
});

it("uses one-shot sampling, keeps existing evidence when a reference lookup fails and exports the pinned article", async () => {
  const original = {
    handle: 71, title: "课题", summary: "整片", lines: 1,
    visual: [{ startMs: 5000, endMs: 7000, observation: "图表" }],
    sections: [{ title: "第一章", summary: "原始摘要", startMs: 100, endMs: 900, points: [
      { idea: "原文要点", expansion: null, evidence: [{ text: "原始字幕", startMs: 100, endMs: 900 }] },
    ] }],
  };
  const run = vi.fn(async () => original);
  const lookup = vi.fn().mockImplementationOnce(async () => {
    const reference = { title: "统计学", revision: "456", quote: "样本数量会影响统计误差", explanation: "注意样本大小" };
    return { ...original, handle: 72, sections: original.sections.map(s => ({
      ...s, points: s.points.map(p => ({ ...p, reference })),
    })) };
  }).mockRejectedValueOnce({ code: "InternalError", message: "资料不可用", details: "secret" });
  const save = vi.fn(async () => true);
  mockBackend({
    subtitle_list_choices: async () => [{ id: "embedded:1", label: "讲义", supported: true }],
    research_report: run, research_reference: lookup, research_export: save,
  });
  renderWorkshop();
  const samples = await screen.findByLabelText("本次画面抽样") as HTMLSelectElement;
  expect(samples.value).toBe("0");
  fireEvent.change(samples, { target: { value: "custom" } });
  fireEvent.change(screen.getByLabelText("图片上限"), { target: { value: "8" } });
  fireEvent.click(screen.getByRole("button", { name: "生成详细报告" }));
  await screen.findByText(/0:05.*图表/);
  expect(run).toHaveBeenCalledWith("research_report", expect.objectContaining({
    task: expect.objectContaining({ frames: 8 }),
  }));
  expect(samples.value).toBe("0");
  expect(lookup).not.toHaveBeenCalled();
  expect(screen.getByText("原始摘要")).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "查外部资料" }));
  fireEvent.change(screen.getByLabelText("中文维基百科词条"), { target: { value: " 统计学 " } });
  fireEvent.click(screen.getByRole("button", { name: "查询并扩展" }));
  await screen.findByText(/注意样本大小/);
  expect(lookup.mock.calls[0][1].task).toEqual({
    topic: "统计学", handle: 71, section: 0, point: 0, mediaPath: expect.any(String), profiles: expect.any(Object), modelId: expect.toBeOneOf([null, expect.any(String)]), requestId: expect.any(String),
  });
  fireEvent.click(screen.getByRole("button", { name: "更换资料" }));
  fireEvent.change(screen.getByLabelText("中文维基百科词条"), { target: { value: "未知" } });
  fireEvent.click(screen.getByRole("button", { name: "查询并替换资料" }));
  await screen.findByText("资料不可用");
  expect(screen.queryByText(/secret/)).toBeNull();
  expect(screen.getByText(/原始字幕/)).toBeTruthy();
  expect(screen.getByText(/注意样本大小/)).toBeTruthy();
  fireEvent.click(screen.getByRole("button", { name: "HTML" }));
  await screen.findByText("文件已保存");
  expect(save).toHaveBeenCalledWith("research_export", expect.objectContaining({
    content: expect.stringContaining("https://zh.wikipedia.org/w/index.php?oldid=456"),
  }));
  expect(run).toHaveBeenCalledTimes(1);
});

it("only opens requested history and preserves the active draft when a late reply is cancelled", async () => {
  const mediaPath = "C:\\v\\a.mp4";
  const first = {
    handle: 14, title: "旧版", summary: "已有报告的摘要", lines: 0, sections: [],
    visual: [{ startMs: 5000, endMs: 7000, observation: "图表" }],
  };
  const versions = vi.fn(async () => [{ id: 3, title: first.title, savedMs: 1234 }]);
  const open = vi.fn(async () => first);
  const close = vi.fn(async () => {});
  const save = vi.fn(async () => 4);
  const answer = { ...first, handle: 15, discussion: [
    { label: "报告摘要", question: "有结论吗", answer: "缺少数据", modelId: null },
  ] };
  let finish!: (reply: typeof answer) => void;
  const ask = vi.fn().mockImplementationOnce(async () => answer)
    .mockImplementationOnce(() => new Promise<typeof answer>(resolve => { finish = resolve; }));
  mockBackend({
    research_open: open, research_versions: versions, research_ask: ask, research_save: save,
    research_close: close, research_cancel: async () => {},
  });
  renderWorkshop();
  const button = (name: string) => screen.findByRole("button", { name });
  const send = async (value: string) => {
    fireEvent.change(screen.getByLabelText("追问报告"), { target: { value } });
    fireEvent.click(await button("发送追问"));
  };
  const history = await button("本片报告历史");
  expect(versions).not.toHaveBeenCalled();
  fireEvent.click(history);
  const read = await button("打开所选版本");
  expect(open).not.toHaveBeenCalled();
  fireEvent.click(read);
  await screen.findByText("已打开报告版本 #3");
  expect(open).toHaveBeenCalledWith("research_open", { mediaPath, id: 3 });
  expect(ask).not.toHaveBeenCalled();
  expect(vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "research_report")).toBe(false);
  await send("有结论吗");
  await screen.findByText("缺少数据");
  expect(ask).toHaveBeenCalledWith("research_ask", { task: expect.objectContaining({
    handle: 14, target: { kind: "summary" }, question: "有结论吗",
  }) });
  expect(screen.queryByText("回看画面")).toBeNull();
  fireEvent.change(screen.getByLabelText("追问范围"), { target: { value: "1" } });
  await send("图表呢");
  await waitFor(() => expect(ask).toHaveBeenCalledTimes(2));
  expect(ask).toHaveBeenLastCalledWith("research_ask", { task: expect.objectContaining({
    handle: 15, target: { kind: "sample", index: 0 }, question: "图表呢",
  }) });
  fireEvent.click(await button("停止分析"));
  finish({ ...answer, handle: 16, summary: "迟到的结果" });
  await waitFor(() => expect(close).toHaveBeenCalledWith("research_close", { handle: 16 }));
  expect(screen.queryByText("迟到的结果")).toBeNull();
  expect(screen.getByLabelText("追问报告")).toHaveValue("图表呢");
  fireEvent.click(await button("保存报告版本"));
  await screen.findByText("已保存报告版本 #4");
  expect(save).toHaveBeenCalledWith("research_save", { mediaPath, handle: 15 });
});

it("requires a valid single-use budget without subtitles and labels visual-only reports", async () => {
  const run = vi.fn(async () => ({
    title: "无声画面", summary: "可见物体", lines: 0, imageLimit: 17, reused: true, keyframesOnly: true,
    visual: [{ startMs: 3000, endMs: 3500, observation: "新图案", followUp: true }],
    sections: [],
  }));
  mockBackend({ research_report: run });
  renderWorkshop();
  const select = await screen.findByLabelText("本次画面抽样");
  const generate = screen.getByRole("button", { name: "生成详细报告" });
  expect(generate).toBeDisabled();
  expect(screen.queryByRole("button", { name: "仅本地入库" })).toBeNull();
  fireEvent.change(select, { target: { value: "custom" } });
  const input = screen.getByLabelText("图片上限");
  for (const value of ["","0","1.5","121"]) {
    fireEvent.change(input, { target: { value } });
    expect(generate).toBeDisabled();
  }
  fireEvent.change(input, { target: { value: "17" } });
  fireEvent.click(screen.getByText("保存并复用本机画面缓存"));
  fireEvent.click(generate);
  await screen.findByText(/仅画面.*编码关键帧.*17 张.*复用缓存观察/);
  expect(screen.getByText(/模型补看.*新图案/)).toBeTruthy();
  expect(run).toHaveBeenCalledWith("research_report", expect.objectContaining({
    task: expect.objectContaining({ choice: "", frames: 17, cache: true, expand: false }),
  }));
  expect(select).toHaveValue("0");
  fireEvent.change(select, { target: { value: "48" } });
  expect(screen.getByRole("checkbox", { name: "保存并复用本机画面缓存" })).not.toBeChecked();
});

it("cancels the owned request on leaving the workshop", async () => {
  const cancel = vi.fn(async () => null);
  mockBackend({
    subtitle_list_choices: async () => [
      { id: "embedded:1", label: "讲义", supported: true },
    ],
    research_report: async () => new Promise(() => {}),
    research_cancel: cancel,
  });
  const view = renderWorkshop();
  fireEvent.click(await screen.findByRole("button", { name: "生成详细报告" }));
  await screen.findByRole("button", { name: "停止分析" });
  const request = vi
    .mocked(invoke)
    .mock.calls.find(([cmd]) => cmd === "research_report")?.[1] as {
    task: { requestId: string };
  };
  view.unmount();
  expect(cancel).toHaveBeenCalledWith("research_cancel", {
    requestId: request.task.requestId,
  });
});

it("refreshes an automatically imported track without starting an AI turn", async () => {
  let available = false;
  const track = {
    id: "cache:subdl:zh",
    label: "下载 · subdl · zh",
    supported: true,
    source: "Sidecar",
  };
  mockBackend({
    subtitle_provider_status: async () => [{ id: "subdl", hasKey: true }],
    subtitle_list_choices: async () => (available ? [track] : []),
    research_import: async () => {
      available = true;
      return { kind: "saved", choice: track.id, lines: 12, added: true };
    },
  });
  renderWorkshop();
  fireEvent.click(screen.getByRole("button", { name: "在线字幕" }));
  const button = await screen.findByRole("button", { name: "自动匹配并入库" });
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  await screen.findByText("在线字幕已入库 · 12 句");
  await screen.findByRole("button", { name: "生成详细报告" });
  expect(screen.getByLabelText("报告字幕轨")).toHaveValue(track.id);
  expect(
    vi.mocked(invoke).mock.calls.some(([cmd]) => cmd === "research_report"),
  ).toBe(false);
});
