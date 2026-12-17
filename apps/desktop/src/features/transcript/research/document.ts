import { formatSpend } from "@dawnsight/chat-ui/spend";
import { formatTime } from "@/lib/format";
import type { Report, Reference, Sample } from "./api";

export const formats = ["md", "txt", "html", "pptx"] as const;
export type Format = (typeof formats)[number];
export function range(q: { startMs: number; endMs: number }) {
  const stamp = (ms: number) =>
    formatTime(ms) +
    (ms % 1000 ? "." + String(ms % 1000).padStart(3, "0") : "");
  return stamp(q.startMs) + " – " + stamp(q.endMs);
}
export function sampleLabel(s: Sample) {
  return [
    range(s),
    s.followUp ? "模型补看" : "",
    s.change ? "画面变化" : "",
    s.line ? "字幕第 " + s.line + " 句" : "",
  ]
    .filter(Boolean)
    .join(" · ");
}
export function scope(r: Report) {
  const text = r.lines
    ? "所选字幕共 " + r.lines + " 句"
    : "仅画面，未分析台词或音频";
  const visual = r.visual?.length
    ? (r.keyframesOnly ? "编码关键帧" : "全片") +
      "抽样 " +
      r.visual.length +
      " 张" +
      (r.imageLimit ? "（上限 " + r.imageLimit + " 张）" : "") +
      (r.reused ? " · 复用缓存观察" : "") +
      "，每个时间窗仅一张静帧"
    : "未分析画面";
  const usage = r.usage
    ? "生成报告调用 " +
      r.usage.requests +
      " 次 · 发送 " +
      r.usage.images +
      " 张图 · 复用字幕 " +
      r.usage.resumed +
      " 段" +
      (r.usage.resumedImages
        ? " · 复用画面 " + r.usage.resumedImages + " 张"
        : "") +
      (r.usage.resumedSummaries
        ? " · 复用摘要 " + r.usage.resumedSummaries + " 次"
        : "")
    : "";
  return [text, visual, usage, formatSpend(r.usage?.spend), "AI 解读仅供参考"].filter(Boolean).join(" · ");
}

export function referenceUrl(r: Reference) {
  if (!/^[1-9][0-9]{0,19}$/.test(r.revision)) throw new Error("资料版本无效");
  return "https://zh.wikipedia.org/w/index.php?oldid=" + r.revision;
}
export const attribution = (r: Reference) =>
  "中文维基百科贡献者 · 《" + r.title + "》 · CC BY-SA 4.0";
const html = (s: string) =>
  s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
const markdown = (s: string) =>
  html(
    s
      .replace(/([\\`*_{}[\]()#+.!|~-])/g, "\\$1")
      .replace(/\s+/g, " ")
      .trim(),
  );

export function documentText(report: Report, format: Exclude<Format, "pptx">) {
  const lines: string[] = [];
  const write = (
    tag: "h1" | "h2" | "h3" | "p" | "blockquote",
    text: string,
  ) => {
    if (format === "html") {
      lines.push("<" + tag + ">" + html(text) + "</" + tag + ">");
    } else if (format === "md") {
      const prefix = {
        h1: "# ",
        h2: "## ",
        h3: "### ",
        p: "",
        blockquote: "> ",
      };
      lines.push(prefix[tag] + markdown(text));
    } else {
      lines.push(text);
    }
  };
  if (format === "html") {
    lines.push(
      '<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>' +
        html(report.title) +
        "</title><style>body{max-width:48rem;margin:3rem auto;padding:0 1rem;font:1rem/1.8 system-ui;overflow-wrap:anywhere}blockquote{margin:1rem 0;padding-left:1rem;border-left:3px solid currentColor}h2{margin-top:2em}</style><main>",
    );
  }
  write("h1", report.title);
  write("p", scope(report));
  if (report.focus) write("p", "分析重点 · " + report.focus);
  if (report.modelId) write("p", "报告模型 · " + report.modelId);
  write("p", report.summary);
  if (report.visual?.length) {
    write("h2", "画面抽样 · AI 观察");
    for (const sample of report.visual)
      write("p", sampleLabel(sample) + "  " + sample.observation);
  }
  for (const section of report.sections) {
    write("h2", range(section) + "  " + section.title);
    if (report.sections.length > 1 || report.visual?.length)
      write("p", section.summary);
    section.points.forEach((point, i) => {
      write("h3", "要点 " + (i + 1));
      write("p", point.idea);
      for (const q of point.evidence)
        write("blockquote", "原句 " + range(q) + "  " + q.text);
      if (point.expansion) write("p", "AI 扩展（待核实） · " + point.expansion);
      if (point.reference) {
        const ref = point.reference;
        const url = referenceUrl(ref);
        write("p", "外部资料 · " + attribution(ref));
        write("blockquote", ref.quote);
        lines.push(
          format === "html"
            ? '<p><a href="' + url + '">查看引用版本</a></p>'
            : format === "md"
              ? "[查看引用版本](" + url + ")"
              : url,
        );
        write("p", "AI 解读（待核实） · " + ref.explanation);
        if (ref.spend) write("p", formatSpend(ref.spend));
      }
    });
  }
  if (report.discussion?.length) {
    write("h2", "报告追问 · AI 解读");
    report.discussion.forEach((turn, i) => {
      write("h3", i + 1 + " · " + turn.label);
      write("p", "问题 · " + turn.question);
      write("p", "回答 · " + turn.answer);
      if (turn.spend) write("p", formatSpend(turn.spend));
      if (turn.modelId) write("p", "模型 · " + turn.modelId);
    });
  }
  if (format === "html") lines.push("</main></html>");
  return lines.join("\n\n") + "\n";
}
