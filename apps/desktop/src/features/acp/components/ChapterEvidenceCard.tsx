import { Button } from "@dawnsight/ui";
import { action, createLibrary, defineComponent, useTriggerAction } from "@openuidev/react-lang";
import { ChatOpenUICard } from "@yitom/chat-ui/open-ui";
import { createContext, useContext, useMemo, useState } from "react";
import { z } from "zod/v4";

import { usePlayerStore } from "@/features/player";
import { canSeekEvidence, type ChapterEvidence } from "../chapterEvidence";

type EvidenceCardData = {
  evidence: ChapterEvidence;
  source?: string;
  version?: string;
};

const EvidenceCardContext = createContext<EvidenceCardData | null>(null);

function ChapterBody({ evidence, source, version, onlyJumpable, onToggle }: EvidenceCardData & {
  onlyJumpable?: boolean;
  onToggle?: () => void;
}) {
  const currentFile = usePlayerStore((s) => (s.mediaVersion ?? undefined) === version ? s.currentFile : null);
  const durationMs = usePlayerStore((s) => s.durationMs);
  const [error, setError] = useState(false);
  const jumpable = evidence.rows.filter((row) => canSeekEvidence(source, currentFile, durationMs, row));
  const canFilter = jumpable.length > 0 && jumpable.length < evidence.rows.length;
  const filtered = canFilter && onlyJumpable === true;
  const rows = filtered ? jumpable : evidence.rows;

  return (
    <div className="space-y-2 text-sm">
      <p className="whitespace-pre-wrap break-words">{evidence.summary}</p>
      {onToggle && canFilter && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          aria-pressed={filtered}
          onClick={onToggle}
        >
          仅显示可跳转引用
        </Button>
      )}
      <ul aria-label="证据引用" className="space-y-2">
        {rows.map((row, index) => (
          <li key={index} className="rounded-md border border-border p-2">
            <p className="whitespace-pre-wrap break-words">{row.text}</p>
            {row.ref && (canSeekEvidence(source, currentFile, durationMs, row) ? (
              <button type="button"
                className="mt-1 rounded px-1 text-primary hover:underline focus-visible:outline-2 focus-visible:outline-ring"
                aria-label={`跳转到 ${row.ref}`}
                onClick={() => {
                  const live = usePlayerStore.getState();
                  if ((live.mediaVersion ?? undefined) === version && canSeekEvidence(source, live.currentFile, live.durationMs, row)) {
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

const Evidence = defineComponent({
  name: "ChapterEvidence",
  description: "Validated evidence with an optional seekable-reference filter",
  props: z.object({ onlyJumpable: z.boolean(), toggle: action() }),
  component: function EvidenceView({ props }) {
    const data = useContext(EvidenceCardContext);
    const trigger = useTriggerAction();
    if (!data) return null;
    return (
      <ChapterBody
        {...data}
        onlyJumpable={props.onlyJumpable}
        onToggle={() => trigger("仅显示可跳转引用", undefined, props.toggle)}
      />
    );
  },
});

const evidenceLibrary = createLibrary({ root: "ChapterEvidence", components: [Evidence] });
// The program is fixed. Validated model data stays in the host component.
const evidenceProgram = [
  "root = ChapterEvidence($onlyJumpable, @Set($onlyJumpable, !$onlyJumpable))",
  "$onlyJumpable = false",
].join("\n");

export default function ChapterEvidenceCard({ id, evidence, source, version }: EvidenceCardData & { id: string }) {
  const data = useMemo(() => ({ evidence, source, version }), [evidence, source, version]);
  return (
    <section aria-label="章节证据" className="space-y-2 rounded-lg border border-border bg-card p-3 text-card-foreground">
      <h3 className="text-sm font-medium">{evidence.title}</h3>
      <EvidenceCardContext.Provider value={data}>
        <ChatOpenUICard
          key={id}
          library={evidenceLibrary}
          program={evidenceProgram}
          fallback={<ChapterBody {...data} />}
        />
      </EvidenceCardContext.Provider>
    </section>
  );
}
