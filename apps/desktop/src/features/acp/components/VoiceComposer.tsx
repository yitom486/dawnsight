import { forwardRef, useId, useLayoutEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { AudioLines, Images, Mic, ScanEye, Square } from "lucide-react";
import {
  AssistantComposer,
  type AssistantComposerHandle,
  type AssistantComposerProps,
} from "@dawnsight/chat-ui/components/chat/Composer";
import { asrStatusKey } from "@dawnsight/query-keys";
import { Button } from "@dawnsight/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@dawnsight/ui/dropdown-menu";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { cn } from "@dawnsight/ui/utils";
import { getAsrStatus } from "@/features/asr";
import { errorMessage, formatTime } from "@/lib/format";
import { RECORDING_LIMIT_MS, useVoiceInput, type VoiceMode } from "../useVoiceInput";

type Props = AssistantComposerProps & {
  active: boolean;
  scopeKey: string;
  nativeAudio: boolean;
  onSendAudio: (base64: string) => void;
  onRecordingStart?: () => void;
  onDictation?: (next: string) => void;
  visual?: { ready: boolean; onSend: (recall: boolean) => void };
};

type Preferences = { mode: VoiceMode; modelId: string };
const key = "dawnsight-voice-input";

function readPreferences(): Preferences {
  try {
    const stored = JSON.parse(localStorage.getItem(key) ?? "{}");
    return {
      mode: stored.mode === "audio" ? "audio" : "local",
      modelId: typeof stored.modelId === "string" ? stored.modelId : "",
    };
  } catch {
    return { mode: "local", modelId: "" };
  }
}

// Keep the preview local to this unsent recording. No file, player service
// or chat history is involved, and removing the clip stops playback.
function RecordingPreview({ audioBase64 }: { audioBase64: string }) {
  const current = useRef<HTMLAudioElement | null>(null);
  const [status, setStatus] = useState<"idle" | "playing" | "failed">("idle");
  function release() {
    const audio = current.current;
    if (!audio) return;
    current.current = null;
    audio.onended = null;
    audio.onerror = null;
    audio.pause();
    audio.removeAttribute("src");
    audio.load();
  }
  useLayoutEffect(() => release, []);

  function toggle() {
    if (current.current) {
      release();
      setStatus("idle");
      return;
    }
    const audio = new Audio();
    current.current = audio;
    const finish = (failed: boolean) => {
      if (current.current !== audio) return;
      release();
      setStatus(failed ? "failed" : "idle");
    };
    audio.onended = () => finish(false);
    audio.onerror = () => finish(true);
    audio.src = `data:audio/wav;base64,${audioBase64}`;
    setStatus("playing");
    void audio.play().catch(() => finish(true));
  }

  return (
    <>
      <Button type="button" variant="secondary" size="sm" className="h-7 px-2 text-xs" onClick={toggle}>
        {status === "playing" ? "停止试听" : "试听原声"}
      </Button>
      {status === "failed" && <p role="alert" className="text-destructive">无法试听，请检查声音输出后重试。</p>}
    </>
  );
}

/** Ordinary chat only. Local dictation edits the draft. Native audio must be
 * confirmed separately and never goes through the text queue or barge-in. */
export const VoiceComposer = forwardRef<AssistantComposerHandle, Props>(function VoiceComposer(
  { scopeKey, active, nativeAudio, onSendAudio, onRecordingStart, onDictation, visual, ...props },
  ref,
) {
  const [open, setOpen] = useState(false);
  const [preferences, setPreferences] = useState(readPreferences);
  const { mode, modelId } = preferences;
  const panelId = useId();
  const local = mode === "local";
  const busy = props.busy || Boolean(props.queue?.length);
  const hasImages = Boolean(props.attachments?.length);
  const audioReady = nativeAudio && !props.disabled && !props.sendDisabled && !hasImages;
  const enabled = active && open && !busy && (local || audioReady);
  const { state, start, stop, cancel, elapsedMs } = useVoiceInput(scopeKey, enabled, (text) => {
    const draft = props.value;
    (onDictation ?? props.onChange)(draft && !/\s$/.test(draft) ? `${draft}\n${text}` : draft + text);
  }, onRecordingStart);
  const inUse = state.phase !== "idle";
  const visualDisabled = !visual?.ready || !active || busy || inUse;
  const asr = useQuery({
    queryKey: asrStatusKey(),
    queryFn: getAsrStatus,
    enabled: active && open && local,
    networkMode: "always",
    retry: false,
    refetchOnWindowFocus: false,
  });
  const models = asr.data?.models ?? [];
  const missingModel = Boolean(modelId && asr.data && !models.some((m) => m.id === modelId));

  useLayoutEffect(() => {
    setOpen(false);
  }, [active, scopeKey]);

  const configure = (next: Preferences) => {
    cancel();
    setPreferences(next);
    try {
      localStorage.setItem(key, JSON.stringify(next));
    } catch {
      // Storage can be unavailable. The current choice still works in memory.
    }
  };
  const localUnavailable = local && (asr.isFetching || asr.isError || !asr.data?.available || missingModel);
  function instruction() {
    if (busy) return "当前回合结束后可使用语音输入。";
    if (local) {
      if (asr.isPending || asr.isFetching) return "正在检查本地转写组件…";
      if (asr.isError) return errorMessage(asr.error);
      if (!asr.data?.available) {
        return asr.data?.installSupported
          ? "请在「设置 → 字幕工作坊」安装语音转写组件和模型。"
          : "请先配置本地语音转写组件和模型，再重新打开语音输入。";
      }
      if (missingModel) return "上次使用的模型已不可用，请重新选择转写模型。";
      return "在本机转写到输入框，可以编辑后再发送。";
    }
    if (!nativeAudio) return "当前助手或模型未声明支持音频，请选择本地转写。";
    if (hasImages) return "发送原声前请先移除图片。";
    if (!audioReady) return "请连接助手后再录制原声。";
    return "确认发送后，当前助手会收到录音和输入框文字，可能产生费用。";
  }

  return (
    <>
      {open && active && (
        <section id={panelId} aria-label="语音输入设置" className="space-y-1.5 rounded-lg border bg-muted/30 p-2 text-xs">
          {state.phase === "idle" ? (
            <>
              <div className="flex flex-wrap items-center gap-1.5">
                <NativeSelect
                  aria-label="语音输入方式"
                  size="sm"
                  className="min-w-0 flex-1 basis-28"
                  value={mode}
                  onChange={(e) => configure({ ...preferences, mode: e.target.value === "audio" ? "audio" : "local" })}
                >
                  <NativeSelectOption value="local">本地转文字</NativeSelectOption>
                  <NativeSelectOption value="audio" disabled={!nativeAudio}>
                    {nativeAudio ? "发送原声" : "发送原声（助手未支持）"}
                  </NativeSelectOption>
                </NativeSelect>
                {local && (models.length > 0 || missingModel) && (
                  <NativeSelect
                    aria-label="语音转写模型"
                    size="sm"
                    className="min-w-0 flex-1 basis-24"
                    value={modelId}
                    onChange={(e) => configure({ ...preferences, modelId: e.target.value })}
                  >
                    <NativeSelectOption value="">默认模型</NativeSelectOption>
                    {missingModel && <NativeSelectOption value={modelId} disabled>原模型不可用</NativeSelectOption>}
                    {models.map((m) => <NativeSelectOption key={m.id} value={m.id}>{m.id}</NativeSelectOption>)}
                  </NativeSelect>
                )}
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  className="h-8 gap-1 px-2 text-xs"
                  disabled={!enabled || localUnavailable}
                  onClick={() => void start(mode, local && modelId ? modelId : null)}
                >
                  <Mic className="size-3.5" aria-hidden="true" />
                  开始录音
                </Button>
              </div>
              <p className="leading-5 text-muted-foreground">
                {instruction()}
                {enabled && !localUnavailable && " 最长 60 秒。"}
              </p>
              {state.error && <p role="alert" className="text-destructive">{state.error}</p>}
            </>
          ) : (
            <div className="flex flex-wrap items-center gap-1.5">
              <div role="status" className="mr-auto flex items-center gap-1 tabular-nums">
                <AudioLines className="size-4 text-ai" aria-hidden="true" />
                {state.phase === "starting" && "正在打开麦克风…"}
                {state.phase === "recording" && (
                  <>录音中 <span role="timer">{formatTime(elapsedMs)} / {formatTime(RECORDING_LIMIT_MS)}</span></>
                )}
                {state.phase === "processing" && (local ? "正在本地转写…" : "正在处理录音…")}
                {state.phase === "ready" && `原声 ${(state.durationMs / 1000).toFixed(1)} 秒 · 未发送`}
              </div>
              {state.phase === "recording" && (
                <Button type="button" size="sm" className="h-7 gap-1 px-2 text-xs" onClick={() => void stop()}>
                  <Square className="size-3 fill-current" aria-hidden="true" />
                  {local ? "停止并转写" : "停止录音"}
                </Button>
              )}
              {state.phase === "ready" && <RecordingPreview audioBase64={state.audioBase64} />}
              {state.phase === "ready" && (
                <Button
                  type="button"
                  size="sm"
                  className="h-7 px-2 text-xs"
                  disabled={!enabled || !audioReady}
                  onClick={() => {
                    cancel();
                    onSendAudio(state.audioBase64);
                  }}
                >
                  发送原声
                </Button>
              )}
              <Button type="button" variant="ghost" size="sm" className="h-7 px-2 text-xs" onClick={cancel}>
                {state.phase === "ready" ? "丢弃录音" : "取消录音"}
              </Button>
              {state.phase === "ready" && <p className="w-full text-muted-foreground">{instruction()}</p>}
            </div>
          )}
        </section>
      )}
      <AssistantComposer
        {...props}
        ref={ref}
        disabled={props.disabled && !(open && active && local)}
        sendDisabled={props.disabled || props.sendDisabled || inUse}
        onPasteImages={inUse && !local ? undefined : props.onPasteImages}
        controls={
          <>
            {visual && (
              <DropdownMenu>
                <DropdownMenuTrigger
                  disabled={visualDisabled}
                  render={
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      className={cn("size-7 shrink-0", busy && "@max-[320px]/composer:hidden")}
                      aria-label="画面提问"
                      title="画面提问（选择后发送 4 帧）"
                    >
                      <ScanEye aria-hidden="true" />
                    </Button>
                  }
                />
                <DropdownMenuContent side="top" align="start" className="z-[100]">
                  <DropdownMenuItem
                    disabled={visualDisabled}
                    title="将最近连续看过的最多 4 秒画面按顺序抽成 4 张图片，连同输入框里的问题发给当前 Agent"
                    onClick={() => visual.onSend(false)}
                  >
                    <ScanEye aria-hidden="true" />
                    分析刚才画面 · 发送 4 帧
                  </DropdownMenuItem>
                  <DropdownMenuItem
                    disabled={visualDisabled}
                    title="在本集前两分钟的已看画面中查找相似片段。找到后，较早和刚才各取 2 张，连同问题发给当前 Agent"
                    onClick={() => visual.onSend(true)}
                  >
                    <Images aria-hidden="true" />
                    找相似画面 · 发送 4 帧
                  </DropdownMenuItem>
                </DropdownMenuContent>
              </DropdownMenu>
            )}
            <Button
              type="button"
              size="icon"
              variant={open ? "secondary" : "ghost"}
              className={cn("size-7 shrink-0", busy && !open && "@max-[320px]/composer:hidden")}
              aria-label="语音输入"
              title={inUse ? "收起并丢弃录音" : "语音输入"}
              aria-controls={open ? panelId : undefined}
              aria-expanded={open}
              disabled={!active || (busy && !open)}
              onClick={() => setOpen(!open)}
            >
              <Mic className="size-4" aria-hidden="true" />
            </Button>
            {props.controls}
          </>
        }
      />
    </>
  );
});
