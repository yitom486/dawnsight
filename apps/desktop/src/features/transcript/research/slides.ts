import { formatSpend } from "@dawnsight/chat-ui/spend";
import type { Report } from "./api";
import {
  sampleLabel,
  attribution,
  referenceUrl,
  range,
  scope,
} from "./document";

// Limit visible lines, including hard breaks. Keep full citations in speaker notes.
export function pages(text: string) {
  const lines: string[] = [];
  for (const line of text.trim().split(/\r?\n/)) {
    const chars = Array.from(line);
    if (!chars.length) lines.push("");
    for (let i = 0; i < chars.length; i += 30)
      lines.push(chars.slice(i, i + 30).join(""));
  }
  const chunks: string[] = [];
  for (let i = 0; i < lines.length; i += 7)
    chunks.push(lines.slice(i, i + 7).join("\n"));
  return chunks.filter((p) => p.trim());
}

export async function slideDeck(report: Report) {
  const { default: Presentation } = await import("pptxgenjs");
  const deck = new Presentation();
  deck.layout = "LAYOUT_WIDE";
  deck.title = report.title;
  deck.author = "Dawnsight";
  let count = 0;
  const add = (
    title: string,
    caption: string,
    text: string,
    notes: string,
    extended = false,
    source?: string,
  ) => {
    const parts = pages(text);
    parts.forEach((part, i) => {
      const slide = deck.addSlide();
      const accent = extended ? "9D501B" : "11695E";
      const fontFace = "Microsoft YaHei";
      slide.background = { color: "F8FAFC" };
      slide.addText(
        caption +
          (parts.length > 1 ? "   ·   " + (i + 1) + "/" + parts.length : ""),
        {
          x: 0.8,
          y: 0.4,
          w: 11.7,
          h: 0.38,
          fontFace,
          bold: true,
          fontSize: 14,
          color: accent,
          ...(source ? { hyperlink: { url: source } } : {}),
        },
      );
      slide.addText(title, {
        x: 0.8,
        y: 0.92,
        w: 11.7,
        h: 1.15,
        fontFace,
        bold: true,
        fontSize: 26,
        fit: "shrink",
        color: "172B43",
      });
      slide.addText(part, {
        x: 0.8,
        y: 2.25,
        w: 11.7,
        h: 4.22,
        fontFace,
        fontSize: 21,
        fit: "shrink",
        valign: "top",
        color: "243A51",
      });
      slide.addText(
        "DAWNSIGHT     /     字幕研究报告                                      " +
          ++count,
        {
          x: 0.8,
          y: 6.83,
          w: 11.7,
          h: 0.3,
          fontFace,
          fontSize: 12,
          color: accent,
        },
      );
      slide.addNotes(notes);
    });
  };
  add(
    report.title,
    report.visual?.length
      ? (report.lines ? "字幕与画面抽样摘要   ·   " : "仅画面抽样摘要   ·   ") +
          report.visual.length +
          " 张"
      : "全轨摘要   ·   " + report.lines + " 句",
    report.summary,
    [scope(report), report.focus, report.modelId].filter(Boolean).join("\n"),
  );
  for (const sample of report.visual ?? [])
    add(
      "画面抽样 · AI 观察",
      sampleLabel(sample) + "   ·   单张静帧",
      sample.observation,
      scope(report),
    );
  for (const section of report.sections) {
    if (report.sections.length > 1 || report.visual?.length)
      add(section.title, range(section), section.summary, scope(report));
    section.points.forEach((point, i) => {
      const refs = point.evidence
        .map((q) => range(q) + "  " + q.text)
        .join("\n");
      const label = range(point.evidence[0]) + "   ·   要点 " + (i + 1);
      add(section.title, label, point.idea, "字幕原句\n" + refs);
      if (point.expansion)
        add(
          section.title,
          "AI 扩展 · 待核实   /   " + label,
          point.expansion,
          "扩展仅供参考。关联原句\n" + refs,
          true,
        );
      if (point.reference) {
        const ref = point.reference;
        const url = referenceUrl(ref);
        add(
          "外部资料 · " + ref.title,
          "打开引用版本   /   " + label,
          "原文摘录 · " +
            ref.quote +
            "\nAI 解读（待核实） · " +
            ref.explanation,
          [attribution(ref), formatSpend(ref.spend)].filter(Boolean).join("\n") +
            "\n" +
            url +
            "\n" +
            ref.quote +
            "\n关联要点\n" +
            point.idea,
          true,
          url,
        );
      }
    });
  }
  for (const [i, turn] of (report.discussion ?? []).entries()) {
    add(
      "报告追问 " + (i + 1),
      turn.label,
      "问题 · " + turn.question + "\nAI 解读 · " + turn.answer,
      [turn.modelId, formatSpend(turn.spend), turn.question, turn.answer].filter(Boolean).join("\n"),
      true,
    );
  }
  const result = await deck.write({ outputType: "base64", compression: true });
  if (typeof result !== "string" || !result.length)
    throw new Error("无法生成幻灯片");
  return result;
}
