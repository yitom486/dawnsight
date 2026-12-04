import { GenUiCard, type GenUiCatalog, type GenUiComponentProps } from "@yitom/chat-ui";
import type { ComponentProps } from "react";
import { useMemo, useState } from "react";
import "@yitom/chat-ui/styles.css";

import { usePlayerStore } from "@/features/player";
import { canSeekEvidence, type ChapterEvidence } from "../chapterEvidence";

type Result = ComponentProps<typeof GenUiCard>["result"];

function ChapterBody({ props }: GenUiComponentProps) {
  // The renderer receives only this host-created spec. No element from the
  // model is handed to the shared catalog directly.
  const evidence = props.evidence as ChapterEvidence;
  const source = typeof props.source === "string" ? props.source : undefined;
  const currentFile = usePlayerStore((s) => s.currentFile);
  const durationMs = usePlayerStore((s) => s.durationMs);
  const [error, setError] = useState(false);
  return (
    <div className="space-y-2 text-sm">
      <p className="whitespace-pre-wrap break-words">{evidence.summary}</p>
      <ul aria-label="证据引用" className="space-y-2">
        {evidence.rows.map((row, index) => (
          <li key={index} className="rounded-md border border-border p-2">
            <p className="whitespace-pre-wrap break-words">{row.text}</p>
            {row.ref && (canSeekEvidence(source, currentFile, durationMs, row) ? (
              <button type="button"
                className="mt-1 rounded px-1 text-primary hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                aria-label={`跳转到 ${row.ref}`}
                onClick={() => {
                  const live = usePlayerStore.getState();
                  if (canSeekEvidence(source, live.currentFile, live.durationMs, row)) {
                    setError(false);
                    void live.seek(row.startMs).catch(() => setError(true));
                  }
                }}
              >{row.ref}</button>
            ) : <span className="mt-1 block text-xs text-muted-foreground">{row.ref}</span>)}
          </li>
        ))}
      </ul>
      {(!source || source !== currentFile) && (
        <p className="text-xs text-muted-foreground">当前视频未与此卡片匹配，引用仅供阅读。</p>
      )}
      {evidence.uncertainty.map((text, index) => (
        <p key={index} className="text-xs text-muted-foreground">待确认：{text}</p>
      ))}
      {error && <p role="alert" className="text-xs text-destructive">暂时无法跳到该时间点。</p>}
    </div>
  );
}

const catalog: GenUiCatalog = { DawnsightChapterEvidence: ChapterBody };

export default function ChapterEvidenceCard({ id, evidence, source }: {
  id: string; evidence: ChapterEvidence; source?: string;
}) {
  const result = useMemo<Result>(() => ({
    id,
    title: evidence.title,
    kind: "gen-ui",
    schemaVersion: 1,
    summary: "章节证据 · 时间引用",
    spec: { root: "proof", elements: {
      proof: { type: "DawnsightChapterEvidence", props: { evidence, source } },
    } },
  }), [id, evidence, source]);
  return <GenUiCard result={result} catalog={catalog} />;
}
