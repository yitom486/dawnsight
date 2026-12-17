import { formatSpend } from "@dawnsight/chat-ui/spend";
import { useState } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import type { Point, Report, Citation } from "../research/api";
import {
  sampleLabel,
  range,
  scope,
  referenceUrl,
  attribution,
} from "../research/document";

export type Lookup = { section: number; point: number; topic: string };

type Props = {
  report: Report;
  busy: boolean;
  modelLabel: string;
  onLookup: (request: Lookup) => void;
  onReplay?: (citation: Citation) => void;
  setNotice: (notice: string) => void;
};

export function ReportPreview({
  report,
  busy,
  modelLabel,
  onLookup,
  onReplay,
  setNotice,
}: Props) {
  const [target, setTarget] = useState<Point | null>(null);
  const [topic, setTopic] = useState("");
  return (
    <article
      aria-label="报告预览"
      className="max-h-80 space-y-3 overflow-auto break-words leading-relaxed"
    >
      <h4 className="text-sm font-medium">{report.title}</h4>
      <p className="text-muted-foreground">{scope(report)}</p>
      {report.focus && <p>分析重点 · {report.focus}</p>}
      {report.modelId && <p>报告模型 · {report.modelId}</p>}
      <p>{report.summary}</p>
      {!!report.visual?.length && (
        <section className="space-y-2">
          <h5 className="font-medium">画面抽样 · AI 观察</h5>
          {report.visual.map((v, index) => (
            <p key={v.startMs}>
              {sampleLabel(v)} · {v.observation}
              {onReplay && (
                <Button
                  variant="link"
                  size="sm"
                  disabled={busy}
                  onClick={() => onReplay({ kind: "sample", index })}
                >
                  回看画面
                </Button>
              )}
            </p>
          ))}
        </section>
      )}
      {report.sections.map((s, i) => (
        <section key={i} className="space-y-2 border-t border-border pt-2">
          <h5 className="font-medium">
            {range(s)} · {s.title}
          </h5>
          {(report.sections.length > 1 || !!report.visual?.length) && (
            <p>{s.summary}</p>
          )}
          {s.points.map((p, j) => (
            <div className="space-y-1" key={j}>
              <p>
                {j + 1}. {p.idea}
              </p>
              {p.evidence.map((q, k) => (
                <blockquote
                  key={k}
                  className="border-l-2 border-border pl-2 text-muted-foreground"
                >
                  {range(q)} · {q.text}
                  {onReplay && (
                    <Button
                      variant="link"
                      size="sm"
                      disabled={busy}
                      onClick={() =>
                        onReplay({
                          kind: "quote",
                          section: i,
                          point: j,
                          quote: k,
                        })
                      }
                    >
                      回看原句
                    </Button>
                  )}
                </blockquote>
              ))}
              {p.expansion && (
                <p className="rounded-md bg-muted p-2">
                  AI 扩展（待核实） · {p.expansion}
                </p>
              )}
              {p.reference && (
                <div className="space-y-1 rounded-md border border-border p-2">
                  <p className="text-muted-foreground">
                    外部资料 · {attribution(p.reference)}
                  </p>
                  <blockquote>{p.reference.quote}</blockquote>
                  <Button
                    size="sm"
                    variant="link"
                    onClick={() => {
                      if (p.reference)
                        void openUrl(referenceUrl(p.reference)).catch(() =>
                          setNotice("无法打开来源，请检查浏览器设置"),
                        );
                    }}
                  >
                    查看引用版本
                  </Button>
                  <p>AI 解读（待核实） · {p.reference.explanation}</p>
                  {p.reference.spend && <p>{formatSpend(p.reference.spend)}</p>}
                </div>
              )}
              {target === p ? (
                <div className="space-y-2 rounded-md bg-muted p-2">
                  <p>
                    仅将所填词条发给中文维基百科。{modelLabel}{" "}
                    会收到此要点与词条简介，可能产生费用。
                  </p>
                  <Input
                    aria-label="中文维基百科词条"
                    maxLength={100}
                    placeholder="准确词条名，如机器学习"
                    value={topic}
                    disabled={busy}
                    onChange={(e) => setTopic(e.target.value)}
                  />
                  <div className="flex flex-wrap gap-1">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy || !topic.trim()}
                      onClick={() =>
                        onLookup({ section: i, point: j, topic: topic.trim() })
                      }
                    >
                      {p.reference ? "查询并替换资料" : "查询并扩展"}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      onClick={() => setTarget(null)}
                    >
                      收起
                    </Button>
                  </div>
                </div>
              ) : (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setTarget(p);
                    setTopic("");
                  }}
                >
                  {p.reference ? "更换资料" : "查外部资料"}
                </Button>
              )}
            </div>
          ))}
        </section>
      ))}
    </article>
  );
}
