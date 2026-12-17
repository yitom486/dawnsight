import { formatSpend } from "@dawnsight/chat-ui/spend";
import { useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { usePlayerStore, useTrackStore } from "@/features/player";
import { formatTime } from "@/lib/format";
import {
  modes,
  type Mode,
  startCompanion,
  stopCompanion,
  useCompanion,
  useCompanionRunner,
} from "../companion";

export function CompanionSettings({ path }: { path: string }) {
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<Mode>("quiet");
  const [minutes, setMinutes] = useState(3);
  const [model, setModel] = useState("");
  const session = useCompanion((s) => s.session);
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
        本片陪看 · {modes[session.mode]} · 已调用 <Count />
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
        AI 主动陪看
      </Button>
      {open && (
        <div className="space-y-2">
          <div className="grid grid-cols-2 gap-1">
            <NativeSelect
              size="sm"
              aria-label="陪看模式"
              className="w-full"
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
              className="w-full"
              value={minutes}
              onChange={(e) => setMinutes(Number(e.target.value))}
            >
              {[1, 3, 5].map((n) => (
                <NativeSelectOption key={n} value={n}>
                  每 {n} 分钟
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </div>
          <p className="leading-5 text-muted-foreground">
            开启时检查一次，随后仅在播放中检查。每次最多发最近 45 秒内完整看过的
            12 句字幕给 {profileId}，本次最多调用 12
            次，可能产生费用。不会发送音画。换片、换轨、拖动或回看会关闭。
          </p>
          <div className="flex gap-1">
            <Input
              aria-label="陪看模型"
              placeholder="模型 ID，留空用默认模型"
              value={model}
              onChange={(e) => setModel(e.target.value)}
              maxLength={512}
              className="h-7 text-xs"
            />
            <Button
              size="sm"
              onClick={() => {
                setOpen(false);
                startCompanion({
                  path,
                  mode,
                  minutes,
                  modelId: model.trim() || null,
                  profileId,
                  choice: useTrackStore.getState().subtitleChoiceId ?? null,
                });
              }}
            >
              开启本片陪看
            </Button>
          </div>
        </div>
      )}
    </section>
  );
}

function Count() {
  const calls = useCompanion((s) => s.calls);
  return <>{calls}/12</>;
}

export function CompanionBar() {
  useCompanionRunner();
  const { session, tip, busy, error, calls, spend } = useCompanion();
  const [expanded, setExpanded] = useState(false);
  if (!session) return null;
  return (
    <section
      aria-label="陪看提示"
      className="flex shrink-0 items-center gap-2 border-t bg-muted/40 px-3 py-1 text-xs"
    >
      <div className="min-w-0 flex-1" role="status">
        <span className="text-muted-foreground">
          {modes[session.mode]} · {calls}/12{" "}
          {spend && <span title={formatSpend(spend)}>· 上次 {formatSpend(spend, true)} </span>}
        </span>
        {error ? (
          <span className="text-destructive">{error}</span>
        ) : tip ? (
          <span className="break-words">{tip.text}</span>
        ) : (
          <span>
            {calls >= 12
              ? "本次已达调用上限"
              : busy
                ? "正在核对已看字幕…"
                : "等待新的已看台词"}
          </span>
        )}
        {tip && expanded && (
          <p className="max-h-16 overflow-auto break-words text-muted-foreground">
            {formatTime(tip.startMs)} · {tip.quote}
          </p>
        )}
      </div>
      {tip && (
        <Button
          size="sm"
          variant="ghost"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
        >
          {expanded ? "收起原句" : "查看原句"}
        </Button>
      )}
      <Button
        size="sm"
        variant="outline"
        onClick={() => {
          setExpanded(false);
          stopCompanion();
        }}
      >
        关闭陪看
      </Button>
    </section>
  );
}
