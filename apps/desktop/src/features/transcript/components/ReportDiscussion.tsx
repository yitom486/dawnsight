import { formatSpend } from "@dawnsight/chat-ui/spend";
import { useEffect, useRef, useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { Checkbox } from "@dawnsight/ui/checkbox";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import type { Report, StudyQuestion, Target } from "../research/api";
import { range } from "../research/document";

type Props = {
  report: Report;
  busy: boolean;
  canReview?: boolean;
  modelLabel: string;
  ask: (request: StudyQuestion) => void;
};
export function ReportDiscussion({
  report,
  busy,
  modelLabel,
  canReview,
  ask,
}: Props) {
  const [review, setReview] = useState(false);
  const [sequence, setSequence] = useState(false);
  const [sound, setSound] = useState(false);
  const reset = () => {
    setReview(false);
    setSequence(false);
    setSound(false);
  };
  const [input, setInput] = useState("");
  const [index, setIndex] = useState(0);
  const choices: { label: string; target: Target }[] = [
    { label: "报告摘要", target: { kind: "summary" } },
  ];
  report.sections.forEach((s, section) =>
    s.points.forEach((p, point) =>
      choices.push({
        label: section + 1 + "." + (point + 1) + " · " + p.idea.slice(0, 52),
        target: { kind: "point", section, point },
      }),
    ),
  );
  report.visual?.forEach((sample, i) =>
    choices.push({
      label: "画面 " + (i + 1) + " · " + range(sample),
      target: { kind: "sample", index: i },
    }),
  );
  const conversation = report.discussion ?? [];
  const log = useRef<HTMLDivElement>(null);
  useEffect(() => {
    setInput("");
    if (log.current) log.current.scrollTop = log.current.scrollHeight;
  }, [conversation.length]);
  const selected = choices[index] ?? choices[0];
  const timed = canReview && selected.target.kind === "sample" && sequence;
  const inspect = canReview && selected.target.kind === "sample" && review;
  return (
    <section
      aria-label="报告追问"
      className="space-y-2 border-t border-border pt-2"
    >
      <h4 className="font-medium">继续追问</h4>
      {conversation.length > 0 && (
        <div
          ref={log}
          className="max-h-64 space-y-3 overflow-auto break-words"
          role="log"
        >
          {conversation.map((turn, i) => (
            <div key={i} className="space-y-1">
              <p className="text-muted-foreground">
                {i + 1} · {turn.label}
                {turn.modelId ? " · " + turn.modelId : ""}
                {turn.spend && " · " + formatSpend(turn.spend)}
              </p>
              <p className="font-medium">{turn.question}</p>
              <p className="whitespace-pre-wrap leading-relaxed">
                {turn.answer}
              </p>
            </div>
          ))}
        </div>
      )}
      <NativeSelect
        size="sm"
        aria-label="追问范围"
        className="w-full"
        value={index}
        disabled={busy}
        onChange={(e) => {
          reset();
          setIndex(Number(e.target.value));
        }}
      >
        {choices.map((c, i) => (
          <NativeSelectOption value={i} key={i}>
            {c.label}
          </NativeSelectOption>
        ))}
      </NativeSelect>
      {selected.target.kind === "sample" &&
        (canReview ? (
          <>
            <label className="flex items-center gap-2">
              <Checkbox
                checked={review}
                disabled={busy}
                onCheckedChange={(v) => {
                  reset();
                  setReview(v);
                }}
              />
              本次高清复查 · 最多发送全图和局部各 1 张
            </label>
            <label className="flex items-center gap-2">
              <Checkbox
                checked={sequence}
                disabled={busy}
                onCheckedChange={(v) => {
                  reset();
                  setSequence(v);
                }}
              />
              时序对照 · 前后各 2 秒内至多 3 张图和同期字幕
            </label>
            {timed && (
              <label className="flex items-center gap-2">
                <Checkbox
                  checked={sound}
                  disabled={busy}
                  onCheckedChange={setSound}
                />
                本次附首音轨原声 · 最长 4 秒，需助手支持音频
              </label>
            )}
          </>
        ) : (
          <p>高清复查需开启助手的视觉与视频片段权限。</p>
        ))}
      <p className="text-muted-foreground">
        将摘要、选中内容和最近三轮问答发给 {modelLabel}
        {timed
          ? sound
            ? "。会发送图片、同期字幕和原声，可能含未看剧情。"
            : "。将发送相邻画面和同期字幕，可能含未看剧情，原声留在本机。"
          : inspect
            ? "。附当前样本的图片及首音轨音量变化（如可用），最多两次调用，原始声音留在本机。"
            : "。仅使用报告文字，不重传图片。"}
      </p>
      <div className="flex gap-2">
        <Input
          aria-label="追问报告"
          placeholder="例如，这条结论有哪些局限？"
          maxLength={500}
          disabled={busy}
          value={input}
          onChange={(e) => setInput(e.target.value)}
        />
        <Button
          size="sm"
          disabled={busy || !input.trim()}
          onClick={() => {
            reset();
            ask({
              target: selected.target,
              question: input.trim(),
              ...(inspect ? { review: true } : {}),
              ...(timed ? { sequence: true, sound } : {}),
            });
          }}
        >
          发送追问
        </Button>
      </div>
    </section>
  );
}
