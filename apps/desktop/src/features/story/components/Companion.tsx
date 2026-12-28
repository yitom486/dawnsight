import { formatSpend } from "@dawnsight/chat-ui/spend";
import { MessageCircle, MessageCirclePlus } from "lucide-react";
import { useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { formatTime } from "@/lib/format";
import {
  callLimits,
  modes,
  type Mode,
  openQuestion,
  startCompanion,
  stopCompanion,
  useCompanion,
  useCompanionRunner,
} from "../companion";

export function CompanionSettings({ path }: { path: string }) {
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<Mode>("quiet");
  const [minutes, setMinutes] = useState(3);
  const [maxCalls, setMaxCalls] = useState<(typeof callLimits)[number]>(12);
  const [model, setModel] = useState("");
  const session = useCompanion((s) => s.session);
  const calls = useCompanion((s) => s.calls);
  const profileId = useAcpProfilesStore((s) => s.activeProfileId);
  const canStart = usePlayerStore(
    (s) =>
      s.sourceKind === "local" &&
      !s.replay &&
      !s.isSeeking &&
      s.currentFile === path &&
      (s.status === "Playing" || s.status === "Paused"),
  );
  if (!canStart) return null;
  if (session)
    return (
      <p className="text-xs text-muted-foreground">
        本片陪看 · {modes[session.mode]} · {session.minutes ? `每 ${session.minutes} 分钟` : "仅手动"}
        {" · "}已调用 {calls}/{session.maxCalls}
      </p>
    );
  return (
    <section aria-label="AI 主动陪看" className="space-y-1 text-xs">
      <Button
        size="sm"
        className="h-6 text-xs"
        variant="outline"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <MessageCircle aria-hidden="true" />
        AI 主动陪看
      </Button>
      {open && (
        <div className="space-y-2 rounded-lg border bg-muted/30 p-2">
          <div className="grid grid-cols-2 gap-2">
            <NativeSelect
              size="sm"
              aria-label="陪看模式"
              className="w-full min-w-0"
              value={mode}
              onChange={(e) => setMode(e.target.value as Mode)}
            >
              {Object.entries(modes).map(([id, label]) => (
                <NativeSelectOption value={id} key={id}>
                  {label}
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <NativeSelect
              size="sm"
              aria-label="陪看频率"
              className="w-full min-w-0"
              value={minutes}
              onChange={(e) => setMinutes(Number(e.target.value))}
            >
              <NativeSelectOption value={0}>仅手动提问</NativeSelectOption>
              {[1, 3, 5].map((n) => (
                <NativeSelectOption key={n} value={n}>
                  每 {n} 分钟
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <NativeSelect
              size="sm"
              aria-label="陪看调用上限"
              className="w-full min-w-0"
              value={maxCalls}
              onChange={(e) => setMaxCalls(callLimits[e.target.selectedIndex] ?? 1)}
            >
              {callLimits.map((n) => (
                <NativeSelectOption key={n} value={n}>
                  最多 {n} 次
                </NativeSelectOption>
              ))}
            </NativeSelect>
            <Input
              aria-label="陪看模型"
              placeholder="默认模型"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              maxLength={512}
              className="h-8 min-w-0 text-xs"
            />
          </div>
          <p className="break-words leading-5 text-muted-foreground">
            {minutes
              ? "开启时检查一次，播放中定时提醒。播放器隐藏时暂停提醒。提问和提醒共用次数，助手保持沉默也计次。"
              : "只在你发送问题时调用。"}
            每次只发本次问题和近 45 秒内完整看过的最多 12 句字幕给 {profileId}，
            不发音画，可能产生费用。换片、换轨、调整字幕时间、拖动或回看会关闭。
          </p>
          <Button
            size="sm"
            className="h-8 w-full text-xs"
            onClick={() => {
              setOpen(false);
              startCompanion({
                path,
                mode,
                minutes,
                maxCalls,
                subtitleDelayMs: usePlayerStore.getState().subtitleDelayMs ?? 0,
                modelId: model.trim() || null,
                profileId,
                choice: useTrackStore.getState().subtitleChoiceId ?? null,
              });
            }}
          >
            开启本片陪看
          </Button>
        </div>
      )}
    </section>
  );
}

function QuestionForm({ anchorMs, ask }: { anchorMs: number; ask: (text: string) => void }) {
  const [text, setText] = useState("");
  const cancel = () => useCompanion.setState({ composerAt: undefined });
  return (
    <form
      className="flex flex-wrap items-center gap-1.5"
      onSubmit={(event) => {
        event.preventDefault();
        ask(text);
      }}
    >
      <span className="text-muted-foreground tabular-nums">
        截至 {formatTime(anchorMs)}
      </span>
      <Input
        autoFocus
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Escape" && !e.nativeEvent.isComposing) {
            e.preventDefault();
            cancel();
          }
        }}
        aria-label="陪看问题"
        className="h-8 min-w-28 flex-1 text-xs"
        maxLength={200}
        placeholder="问问这段台词，单次提问不带聊天记录"
      />
      <Button size="sm" className="h-8 text-xs" disabled={!text.trim()}>
        发送问题
      </Button>
      <Button size="sm" type="button" variant="ghost" className="h-8 text-xs" onClick={cancel}>
        取消
      </Button>
    </form>
  );
}

export function CompanionBar({ visible }: { visible: boolean }) {
  const ask = useCompanionRunner(visible);
  const { session, tip, busy, error, calls, spend, expanded, composerAt, notice } = useCompanion();
  if (!session) return null;
  const exhausted = calls >= session.maxCalls;
  const waiting = session.minutes ? "等待新的已看台词" : "仅手动提问";
  const status = busy ? "正在核对已看字幕…" : exhausted || composerAt != null ? "" : waiting;
  return (
    <section
      aria-label="陪看提示"
      className="shrink-0 space-y-1 border-t bg-muted/40 px-3 py-1 text-xs"
    >
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
        <div className="min-w-0 flex-[1_1_12rem] break-words leading-5" role="status">
          <span className="mr-2 text-muted-foreground tabular-nums">
            {modes[session.mode]} · {calls}/{session.maxCalls}
            {spend?.reported ? <span title={formatSpend(spend)}> · 上次 {formatSpend(spend, true)}</span> : null}
          </span>
          {error ? (
            <span className="text-destructive">{error}</span>
          ) : (
            <>
              <span>{tip?.text ?? notice ?? status}</span>
              {exhausted && <span className="ml-1 text-muted-foreground">本次已达调用上限</span>}
            </>
          )}
        </div>
        <div className="ml-auto flex flex-wrap items-center gap-1">
          {tip && (
            <Button
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs"
              aria-expanded={expanded}
              onClick={() => useCompanion.setState({ expanded: !expanded })}
            >
              {expanded ? "收起原句" : "查看原句"}
            </Button>
          )}
          {!error && !busy && !exhausted && composerAt == null && (
            <Button size="sm" variant="secondary" className="h-7 gap-1 px-2 text-xs" onClick={openQuestion}>
              <MessageCirclePlus aria-hidden="true" />
              {tip ? "追问这段" : "问一句"}
            </Button>
          )}
          <Button size="sm" variant="outline" className="h-7 px-2 text-xs" onClick={stopCompanion}>
            关闭陪看
          </Button>
        </div>
      </div>
      {tip && expanded && (
        <p className="max-h-16 overflow-auto break-words border-l-2 border-primary/40 pl-2 leading-5 text-muted-foreground">
          {formatTime(tip.startMs + session.subtitleDelayMs)} · {tip.quote}
        </p>
      )}
      {composerAt != null && <QuestionForm anchorMs={composerAt} ask={ask} />}
    </section>
  );
}
