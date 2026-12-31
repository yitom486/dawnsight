// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import guidance from "../../../../crates/dawnsight-mcp/src/chat_genui.md?raw";
import cardsGuide from "../../../../crates/dawnsight-mcp/src/display_cards.md?raw";
import replayGuide from "../../../../crates/dawnsight-mcp/src/display_replay.md?raw";
import type { AssistantAction } from "../assistantBlocks";
import type { ChatTurn } from "../types";
import { ChatThread } from "./chat/ChatThread";
import { DawnsightGenUiBlock, parseTimestampMs } from "./genUiCatalog";

;(globalThis as unknown as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

describe("parseTimestampMs", () => {
  it("parses milliseconds, seconds, and clock strings safely", () => {
    expect(parseTimestampMs(192000)).toBe(192000);
    expect(parseTimestampMs("03:12")).toBe(192000);
    expect(parseTimestampMs("[1:02:15]")).toBe(3735000);
    expect(parseTimestampMs(undefined, 42.5)).toBe(42500);
    expect(parseTimestampMs("invalid")).toBeNull();
    expect(parseTimestampMs(-10)).toBeNull();
  });
});

describe("Dawnsight GenUI video primitives (VideoMoment & FrameStrip)", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  async function renderCard(nodes: object[], streaming = false) {
    const onAssistantAction = vi.fn<(action: AssistantAction) => void>();
    const turn: ChatTurn = {
      id: "review",
      userText: "复盘本集",
      answer: [
        "```gen-ui",
        ...nodes.map((node) => JSON.stringify(node)),
        streaming ? "" : "```",
      ].join("\n"),
      status: streaming ? "streaming" : "done",
      activities: [],
      showActivities: false,
    };
    await act(async () => {
      root.render(<ChatThread turns={[turn]} components={{ onAssistantAction }} />);
    });
    return onAssistantAction;
  }

  it("keeps invalid computed timestamps inert and enables replay after local correction", async () => {
    const onAction = await renderCard([
      { meta: { root: "panel" } },
      { computed: { point: "30000 / (ready ? 2 : 0)" } },
      { id: "panel", type: "Stack", children: ["toggle", "moment"] },
      { id: "toggle", type: "Switch", props: { id: "ready", label: "启用" } },
      { id: "moment", type: "VideoMoment", props: { label: "重逢", startMs: "{{point}}" } },
    ]);
    const moment = () => container.querySelector('[data-testid="dawnsight-gen-ui-video-moment"]');
    expect(container.textContent).toContain("部分指标暂时无法计算");
    expect(moment()?.textContent).toContain("重逢");
    expect(moment()?.querySelector("button")).toBeNull();
    act(() => container.querySelector<HTMLButtonElement>('[role="switch"]')!.click());
    expect(container.textContent).not.toContain("部分指标暂时无法计算");
    expect(moment()?.textContent).toContain("0:15");
    expect(onAction).not.toHaveBeenCalled();
    act(() => moment()!.querySelector("button")!.click());
    expect(onAction).toHaveBeenCalledWith({ type: "seek", anchor: { startMs: 15000 } });
  });

  it("repairs chart rows while retaining original, loaded and displayed counts", async () => {
    const rows = Array.from({ length: 600 }, (_, i) => ({ x: String(i), y: i }));
    await renderCard([{ id: "plot", type: "Chart", props: { rows, chartType: "doughnut" } }]);
    const chart = container.querySelector('[data-testid="gen-ui-chart"]');
    expect(chart?.getAttribute("data-chart-type")).toBe("donut");
    expect(container.textContent).toContain("输入 600 项，仅保留 500 项");
    expect(container.textContent).toContain("仅显示前 40 条，原始输入 600 条");
    expect(container.textContent).not.toContain("共 500 条");
  });

  it.each([["frames", 12], ["items", 13], ["frames", 501]] as const)(
    "reports the actual frame strip size for %s with %i entries and permits an explicit zero",
    async (field, count) => {
      const frames = Array.from({ length: count }, (_, i) => ({ startMs: i * 1000 }));
      const onAction = await renderCard([{ id: "shots", type: "FrameStrip", props: { [field]: frames } }]);
      const strip = container.querySelector('[data-testid="dawnsight-gen-ui-frame-strip"]')!;
      expect(strip.querySelectorAll("button")).toHaveLength(12);
      if (count > 12) expect(strip.textContent).toContain(`输入 ${count} 项，展示 12 项`);
      else expect(strip.querySelector('[role="status"]')).toBeNull();
      expect(onAction).not.toHaveBeenCalled();
      act(() => strip.querySelector("button")!.click());
      expect(onAction).toHaveBeenCalledWith({ type: "seek", anchor: { startMs: 0 } });
    },
  );

  it("keeps playback and note actions disabled until the video card closes", async () => {
    const nodes = [
      { meta: { root: "moment" } },
      { id: "moment", type: "VideoMoment", props: { label: "开场", startMs: 0 } },
    ];
    const pending = await renderCard(nodes, true);
    const moment = () => container.querySelector('[data-testid="dawnsight-gen-ui-video-moment"]')!;
    expect(moment().closest("[inert]")).not.toBeNull();
    const disabledStates = () => Array.from(moment().querySelectorAll("button"), (button) => button.disabled);
    expect(disabledStates()).toEqual([true, true]);
    expect(pending).not.toHaveBeenCalled();

    const done = await renderCard(nodes);
    expect(moment().closest("[inert]")).toBeNull();
    expect(disabledStates()).toEqual([false, false]);
    act(() => moment().querySelector("button")!.click());
    expect(done).toHaveBeenCalledExactlyOnceWith({ type: "seek", anchor: { startMs: 0 } });
  });

  it("matches each strip's own truncation, including dotted IDs and invalid rows", async () => {
    const shots = Array.from({ length: 502 }, (_, startMs) => ({ startMs }));
    await renderCard([
      { meta: { root: "panel" } },
      { id: "panel", type: "Stack", children: ["one", "two.shots"] },
      { id: "one", type: "FrameStrip", props: { frames: shots.slice(1) } },
      { id: "two.shots", type: "FrameStrip", props: { items: [null, ...shots] } },
    ]);
    const [one, two] = container.querySelectorAll('[data-testid="dawnsight-gen-ui-frame-strip"]');
    expect(one.textContent).toContain("输入 501 项，展示 12 项");
    expect(two.textContent).toContain("输入 503 项，展示 11 项");
  });

  it("keeps the originating question on a replay action after a later turn", async () => {
    const onTurnAction = vi.fn();
    const first: ChatTurn = {
      id: "first",
      anchorMs: 18000,
      userText: "刚刚发生了什么？",
      answer: [
        "```gen-ui",
        JSON.stringify({ id: "moment", type: "VideoMoment", props: { startMs: 15000 } }),
        "```",
      ].join("\n"),
      status: "done",
      activities: [],
      showActivities: false,
    };
    const second = { ...first, id: "later", anchorMs: 90000, answer: "新的回答" };
    await act(async () => {
      root.render(<ChatThread turns={[first, second]} components={{ onTurnAction }} />);
    });
    const seek = container.querySelector<HTMLButtonElement>('[data-testid="dawnsight-gen-ui-video-moment"] button');
    act(() => seek!.click());
    expect(onTurnAction).toHaveBeenCalledExactlyOnceWith({ type: "seek", anchor: { startMs: 15000 } }, first);
  });

  it("only the optional guides carry examples, and both render as inline cards", async () => {
    expect(guidance).toContain("dawnsight_get_display_guide");
    expect(guidance).not.toMatch(/```|Timeline|VideoMoment|FrameStrip/);
    const fences = [cardsGuide, replayGuide].flatMap((guide) =>
      guide.match(/```gen-ui[\s\S]*?```/g) ?? [],
    );
    expect(fences).toHaveLength(2);
    const turns = fences.map((answer, i): ChatTurn => ({
      id: `example-${i}`,
      userText: "复盘",
      answer,
      status: "done",
      activities: [],
      showActivities: false,
    }));
    await act(async () => {
      root.render(<ChatThread turns={turns} components={{}} />);
    });
    expect(container.querySelector('[data-testid="gen-ui-timeline"]')?.textContent).toContain("读信后改口");
    expect(container.querySelector('[data-testid="dawnsight-gen-ui-video-moment"]')?.textContent).toContain("我不走了");
  });

  it("renders VideoMoment with seek and save-note actions and blocks unsafe frameUrl", () => {
    const onAction = vi.fn<(action: AssistantAction) => void>();

    act(() => {
      root.render(
        <DawnsightGenUiBlock
          onAction={onAction}
          result={{
            schemaVersion: 1,
            kind: "gen-ui",
            id: "g-video-moment-1",
            title: "关键转折",
            spec: {
              root: "m1",
              elements: {
                m1: {
                  type: "VideoMoment",
                  props: {
                    time: "03:12",
                    endTime: "03:40",
                    label: "真相揭晓",
                    speaker: "主角",
                    quote: "这封信从来都不是寄给你的。",
                    note: "呼应第一集伏笔",
                    frameUrl: "javascript:alert(1)",
                  },
                },
              },
            },
          }}
        />,
      );
    });

    const card = container.querySelector('[data-testid="dawnsight-gen-ui-video-moment"]');
    expect(card?.textContent).toContain("3:12–3:40");
    expect(card?.textContent).toContain("这封信从来都不是寄给你的。");
    expect(card?.querySelector("img")).toBeNull();

    const seekBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("跳播"),
    );
    act(() => {
      seekBtn?.click();
    });
    expect(onAction).toHaveBeenCalledWith({
      type: "seek",
      anchor: { startMs: 192000, endMs: 220000 },
    });

    const noteBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("记笔记"),
    );
    act(() => {
      noteBtn?.click();
    });
    expect(onAction).toHaveBeenCalledWith({
      type: "save-note",
      anchor: { startMs: 192000, endMs: 220000 },
      content: "[3:12–3:40] 真相揭晓 「这封信从来都不是寄给你的。」 呼应第一集伏笔",
    });
  });

  it("renders FrameStrip and triggers seek when clicking a frame", () => {
    const onAction = vi.fn<(action: AssistantAction) => void>();

    act(() => {
      root.render(
        <DawnsightGenUiBlock
          onAction={onAction}
          result={{
            schemaVersion: 1,
            kind: "gen-ui",
            id: "g-frame-strip-1",
            title: "关键镜头",
            spec: {
              root: "strip",
              elements: {
                strip: {
                  type: "FrameStrip",
                  props: {
                    title: "冲突三连拍",
                    frames: [
                      { startMs: 65000, label: "入场", caption: "雨夜推门", frameUrl: "https://example.com/f1.jpg" },
                      { time: "02:30", label: "对峙", caption: "亮出证据" },
                    ],
                  },
                },
              },
            },
          }}
        />,
      );
    });

    const strip = container.querySelector('[data-testid="dawnsight-gen-ui-frame-strip"]');
    expect(strip?.textContent).toContain("冲突三连拍");
    expect(strip?.querySelector("img")?.getAttribute("src")).toBe("https://example.com/f1.jpg");

    const frameBtn = Array.from(strip!.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("2:30") && b.textContent?.includes("对峙"),
    );
    act(() => {
      frameBtn?.click();
    });
    expect(onAction).toHaveBeenCalledWith({
      type: "seek",
      anchor: { startMs: 150000 },
    });
  });

  it("renders inline ```gen-ui fences in ChatThread with VideoMoment, Chart(radar), Quiz, and zoomable=false", async () => {
    const onAssistantAction = vi.fn<(action: AssistantAction) => void>();
    const genUiFence = [
      "下面是本集核心梳理：",
      "",
      "```gen-ui",
      JSON.stringify({ meta: { title: "本集复盘", root: "r" } }),
      JSON.stringify({ id: "r", type: "Stack", children: ["vm", "ch", "qz"] }),
      JSON.stringify({
        id: "vm",
        type: "VideoMoment",
        props: { startMs: 125000, label: "关键台词", quote: "时间会给出答案。" },
      }),
      JSON.stringify({
        id: "ch",
        type: "Chart",
        props: {
          chartType: "radar",
          title: "角色维度",
          xKey: "dim",
          max: 100,
          data: [
            { dim: "理性", s: 85 },
            { dim: "冲动", s: 40 },
            { dim: "忠诚", s: 95 },
          ],
          series: [{ key: "s", label: "主角" }],
        },
      }),
      JSON.stringify({
        id: "qz",
        type: "Quiz",
        props: {
          title: "台词理解",
          questions: [
            {
              id: "q1",
              prompt: "这句台词发生在第几分钟？",
              options: ["第 1 分钟", "第 2 分钟"],
              answer: "第 2 分钟",
              explanation: "125 秒即 2 分 05 秒。",
            },
          ],
        },
      }),
      "```",
    ].join("\n");

    const turn: ChatTurn = {
      id: "turn-genui-1",
      userText: "帮我复盘一下这段剧情并出个小测验",
      answer: genUiFence,
      status: "done",
      activities: [],
      showActivities: false,
    };

    await act(async () => {
      root.render(
        <ChatThread
          turns={[turn]}
          components={{ onAssistantAction }}
        />,
      );
      await Promise.resolve();
    });

    const moment = container.querySelector('[data-testid="dawnsight-gen-ui-video-moment"]');
    expect(moment?.textContent).toContain("2:05");
    expect(container.querySelector('[data-testid="gen-ui-chart"]')?.getAttribute("data-chart-type")).toBe("radar");
    // 严格遵守 Dawnsight libmpv HWND 边界：内联 GenUI 卡片不提供放大弹层按钮
    const zoomBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => /放大|全屏/.test(b.getAttribute("aria-label") ?? b.textContent ?? ""),
    );
    expect(zoomBtn).toBeUndefined();

    const seekBtn = Array.from(moment!.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("跳播"),
    );
    act(() => {
      seekBtn?.click();
    });
    expect(onAssistantAction).toHaveBeenCalledWith({
      type: "seek",
      anchor: { startMs: 125000 },
    });

    const optBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent === "第 2 分钟",
    );
    act(() => {
      optBtn?.click();
    });
    const checkBtn = Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
      (b) => b.textContent?.includes("检查答案"),
    );
    act(() => {
      checkBtn?.click();
    });
    expect(container.querySelector('[data-testid="gen-ui-quiz-score"]')?.textContent).toContain("1 / 1");
  });
});
