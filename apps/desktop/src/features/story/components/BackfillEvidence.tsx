import { Checkbox } from "@dawnsight/ui/checkbox";
import { formatTime } from "@/lib/format";
import type { Draft, Sample } from "../backfill";

function Quotes({ items }: { items: [number, string][] }) {
  return (
    <div className="space-y-1 border-l pl-2 text-muted-foreground">
      {items.map(([ms, text], index) => (
        <p className="break-words whitespace-pre-wrap" key={index}>
          <span className="mr-2 tabular-nums">{formatTime(ms)}</span>{text}
        </p>
      ))}
    </div>
  );
}

export function SubtitleSample({ sample }: { sample: Sample }) {
  return (
    <div className="space-y-1 rounded-md bg-muted/50 p-2 leading-relaxed">
      <p>{sample.count} 句 · {formatTime(sample.firstMs)} – {formatTime(sample.lastMs)} · 本机抽样</p>
      <Quotes items={sample.examples} />
    </div>
  );
}

export function ReviewItems({ draft, keep, toggle }: {
  draft: Draft; keep: boolean[]; toggle: (index: number, checked: boolean) => void;
}) {
  return (
    <>
      {!draft.items.length && <p className="py-3">未提取到新关系。确认后仅记录已核对本集。</p>}
      {draft.items.map((item, index) => (
        <div className="space-y-2 py-3 leading-relaxed" key={index}>
          <label className="flex items-start gap-2 font-semibold">
            <Checkbox checked={keep[index] ?? false} onCheckedChange={(checked) => toggle(index, checked)} />
            <span className="break-words">{item.title}</span>
          </label>
          {item.names.length > 0 && <p className="break-words">{item.names.join(" · ")}</p>}
          <p className="break-words">{item.summary}</p>
          <Quotes items={item.quotes} />
        </div>
      ))}
    </>
  );
}
