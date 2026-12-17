import { describe, expect, it } from "vitest";
import { documentText } from "./document";
import { pages, slideDeck } from "./slides";
import type { Report } from "./api";

const report: Report = {
  handle: 1,
  title: "<script>alert(1)</script>",
  summary: "原理概括",
  lines: 1,
  sections: [
    {
      title: "讲解",
      summary: "原理概括",
      startMs: 65000,
      endMs: 69000,
      points: [
        {
          idea: "关键概念",
          expansion: "额外反例",
          evidence: [
            {
              startMs: 65000,
              endMs: 69000,
              text: "![x](https://example.org) <img src=x>",
            },
          ],
        },
      ],
    },
  ],
};

describe("字幕报告", () => {
  it("exports follow-ups separately from the original evidence", async () => {
    const copy = structuredClone(report);
    copy.discussion = [
      {
        spend: { requests: 1, reported: 1, snapshots: 0, uncachedInputTokens: 48,
          cachedReadTokens: 32, cachedWriteTokens: 0, outputTokens: 21, reasoningTokens: 7 },
        label: "报告摘要",
        target: { kind: "summary" },
        question: "可靠性如何？",
        answer: "尚需核验 <script>",
        modelId: "small",
      },
    ];
    for (const format of ["txt", "md", "html"] as const) {
      const text = documentText(copy, format);
      for (const value of ["可靠性如何", "尚需核验", "small", "1:05", "101 tokens", "缓存读 32"])
        expect(text).toContain(value);
      if (format !== "txt") expect(text).not.toContain("<script>");
    }
    const deck = atob(await slideDeck(copy));
    expect(deck).toContain("ppt/slides/slide4.xml");
    expect(deck).toContain("ppt/notesSlides/notesSlide4.xml");
  });
  it("keeps timestamps, labels and safe inert model text in document exports", () => {
    for (const fmt of ["txt", "md", "html"] as const) {
      const content = documentText(report, fmt);
      expect(content).toContain("1:05");
      expect(content).toContain("额外反例");
      expect(content).toContain("待核实");
      if (fmt !== "txt") {
        expect(content).not.toContain("<script>");
        expect(content).not.toContain("<img");
      }
    }
    expect(documentText(report, "md")).not.toContain("![x](");
    expect(documentText(report, "txt")).toContain("<img src=x>");
  });
  it("preserves distinct sample windows, article revision, quote and interpretation", async () => {
    const r = structuredClone(report);
    r.visual = [{ startMs: 500, endMs: 1000, observation: "图中数据" }];
    const reference = {
      title: "测试 <script>",
      revision: "42",
      quote: "逐字摘录",
      explanation: "结合案例",
    };
    r.sections[0].points[0].reference = reference;
    for (const fmt of ["md", "txt", "html"] as const) {
      const data = documentText(r, fmt);
      for (const text of [
        "图中数据",
        "逐字摘录",
        "结合案例",
        "oldid=42",
        "维基百科贡献者",
      ])
        expect(data).toContain(text);
    }
    const html = documentText(r, "html");
    expect(html).toContain("0:00.500");
    expect(html).toContain(
      'href="https://zh.wikipedia.org/w/index.php?oldid=42"',
    );
    expect(html).not.toContain("<script>");
    expect(atob(await slideDeck(r))).toContain("ppt/slides/slide6.xml");
    reference.revision = '42" onclick="oops';
    expect(() => documentText(r, "html")).toThrow();
  });
  it("paginates long CJK explanations without splitting emoji or dropping the end", () => {
    const text = "重点🔎".repeat(340);
    const chunks = pages(text);
    expect(chunks.length).toBeGreaterThan(4);
    expect(chunks.join("").replace(/\n/g, "")).toBe(text);
  });
  it("generates an actual presentation with editable slides and notes", async () => {
    const data = atob(await slideDeck(report));
    expect(data.startsWith("PK")).toBe(true);
    expect(data).toContain("ppt/slides/slide3.xml");
    expect(data).toContain("ppt/notesSlides/notesSlide2.xml");
  });
});
