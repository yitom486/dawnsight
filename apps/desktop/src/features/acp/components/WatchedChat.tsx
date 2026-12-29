import { formatSpend } from "@dawnsight/chat-ui/spend";
import { useEffect, useRef, useState } from "react";
import { ArrowLeft, ShieldCheck } from "lucide-react";
import { ChatShell } from "@dawnsight/chat-ui/components/ChatShell";
import { AssistantComposer } from "@dawnsight/chat-ui/components/chat/Composer";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";
import { clientSettingsFromStore, useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { Input } from "@dawnsight/ui/input";
import { Button } from "@dawnsight/ui/button";
import { usePlayerStore } from "@/features/player";
import { errorMessage, formatTime } from "@/lib/format";
import { askWatchedDialogue, cancelWatchedDialogue, searchWatchedDialogue, type SearchPage, type SearchStep, type WatchedRequest, type WatchedPreview } from "../api";
import { useTypingPlaybackAnchor } from "../typingPlaybackAnchor";
import { WatchedSources, type Selection } from "./WatchedSources";
import { ReplayAnswer } from "./ReplayAnswer";

type Props = {
  mediaPath: string | null;
  subtitleChoiceId?: string | null;
  onExit: () => void;
};

type Mode = "strict" | "rewatch";

// Each mode has its own transient composer. Normal chat history, markdown,
// attachments and shortcut actions never mount in this view.
export function WatchedChat(props: Props) {
  const delay = usePlayerStore((s) => s.subtitleDelayMs);
  const version = usePlayerStore((s) => s.mediaVersion);
  const [local, setLocal] = useState(false);
  const [mode, setMode] = useState<Mode>("strict");
  return (
    <ChatShell>
      <div className="flex items-center gap-1 py-2">
        <Button size="icon" variant="ghost" aria-label="返回普通对话" title="返回普通对话" onClick={props.onExit}>
          <ArrowLeft className="size-4" />
        </Button>
        <h2 className="mr-auto text-sm font-medium">已看问答</h2>
        {(["strict", "rewatch"] as const).map((value) => (
          <Button key={value} size="sm" variant={mode === value ? "secondary" : "ghost"}
            aria-pressed={mode === value} onClick={() => setMode(value)}>
            {value === "strict" ? "严格" : "二刷"}
          </Button>
        ))}
      </div>
      <WatchedQuestion key={JSON.stringify([mode, props.mediaPath, props.subtitleChoiceId, delay, version])} {...props} mode={mode} local={local} onLocalChange={setLocal} />
    </ChatShell>
  );
}

function askWithProfile(question: WatchedRequest) {
  const { activeProfileId, profiles } = useAcpProfilesStore.getState();
  return askWatchedDialogue(
    question,
    profilesHintFromStore(activeProfileId, profiles),
    clientSettingsFromStore(useAcpSettingsStore.getState()),
  );
}

function WatchedQuestion({ mediaPath, subtitleChoiceId, mode, local, onLocalChange }: Props & {
  mode: Mode;
  local: boolean;
  onLocalChange: (local: boolean) => void;
}) {
  const canView = useAcpSettingsStore((s) => s.visionCapable && s.allowVideoClips !== false);
  const [allowFrames, setAllowFrames] = useState(false);
  const [sources, setSources] = useState<Selection[]>([]);
  const granted = useRef<string | null>(null);
  const [questionDraft, setQuestionDraft] = useState("");
  const [searchDraft, setSearchDraft] = useState("");
  const draft = local ? searchDraft : questionDraft;
  const [pending, setPending] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [error, setError] = useState("");
  const [answer, setAnswer] = useState<{ text: string; anchor: number; replay: (WatchedPreview & { page?: SearchPage }) | null }>();
  const page = answer?.replay?.page;
  const request = useRef<{ id: string; cancelled: boolean } | null>(null);
  const questionAnchor = useTypingPlaybackAnchor();
  const searchAnchor = useTypingPlaybackAnchor();
  const blocked = usePlayerStore((s) => s.isSeeking || !!s.replay || !["Playing", "Paused"].includes(s.status));
  // Subscribe before the answer arrives so an immediate rewind cannot be
  // missed by a selector still closing over the previous (empty) answer.
  const position = usePlayerStore((s) =>
    mode === "strict" ? (s.seekOriginMs ?? s.replay?.returnMs ?? s.currentTimeMs) : null,
  );
  const hidden = position !== null && !!answer && position < answer.anchor;
  const missing = !mediaPath || !subtitleChoiceId || !/^(sidecar|embedded):/.test(subtitleChoiceId);

  const revoke = () => {
    const id = granted.current;
    granted.current = null;
    if (id) void cancelWatchedDialogue(id).catch(() => {});
  };

  useEffect(() => () => {
    revoke();
    const turn = request.current;
    request.current = null;
    if (turn && !turn.cancelled) void cancelWatchedDialogue(turn.id).catch(() => {});
  }, []);

  const switchSearch = (next: boolean) => {
    if (request.current || local === next) return;
    revoke();
    // Never place an offline query in the AI composer.
    setAllowFrames(false);
    setSearchDraft("");
    searchAnchor.clearTypingAnchor();
    setAnswer(undefined);
    setError("");
    onLocalChange(next);
  };

  const cancel = async () => {
    const turn = request.current;
    if (!turn || turn.cancelled) return;
    turn.cancelled = true;
    setCancelling(true);
    try {
      await cancelWatchedDialogue(turn.id);
    } catch (cause) {
      if (request.current === turn) {
        turn.cancelled = false;
        setError(errorMessage(cause));
        setCancelling(false);
      }
    }
  };

  const send = async (direction?: SearchStep["direction"]) => {
    const text = draft.trim();
    if (!text || request.current || missing || blocked) return;
    const previous = direction && local && page && answer?.replay && !hidden ? answer : undefined;
    if (direction && !previous) return;
    const id = crypto.randomUUID();
    const turn = { id, cancelled: false };
    request.current = turn;
    // A continuation consumes the old grant on the host. Cancelling it
    // first would invalidate the very page we need to advance from.
    if (!previous) revoke();
    setPending(true);
    setError("");
    setAnswer(undefined);
    const player = usePlayerStore.getState();
    const anchor = previous?.anchor ?? Math.min((local ? searchAnchor : questionAnchor).peekFocus()?.positionMs ?? player.currentTimeMs, player.currentTimeMs);
    try {
      const question = {
        requestId: id, mediaPath, subtitleChoiceId, mode, text, revision: player.revision, positionMs: anchor,
        ...(!local && allowFrames && canView ? { allowFrames: true as const } : {}),
        ...(sources.length ? { sources: sources.map(({ season, episode, token }) => ({ season, episode, token })) } : {}),
      };
      const replay: (WatchedPreview & { page?: SearchPage }) | null = local
        ? await searchWatchedDialogue(direction && previous?.replay
          ? { ...question, page: { from: previous.replay.id, direction } }
          : question)
        : await askWithProfile(question);
      if (request.current !== turn) return;
      if (turn.cancelled) {
        setError(local ? "已丢弃本次搜索结果" : "取消前回答已完成，已丢弃结果");
        return;
      }
      if (replay) granted.current = id;
      setAnswer({ text, anchor: replay?.page?.anchorMs ?? anchor, replay });
      if (!local) {
        questionAnchor.clearTypingAnchor();
        setQuestionDraft("");
      }
    } catch (cause) {
      if (request.current === turn) setError(errorMessage(cause));
    } finally {
      if (request.current === turn) {
        setAllowFrames(false);
        if (previous && granted.current !== id) revoke();
        request.current = null;
        setCancelling(false);
        setPending(false);
      }
    }
  };

  return (
    <>
      <div className="flex gap-1 pb-2">
        <Button type="button" size="sm" variant={local ? "ghost" : "secondary"}
          aria-pressed={!local} disabled={pending} onClick={() => switchSearch(false)}>AI 问答</Button>
        <Button type="button" size="sm" variant={local ? "secondary" : "ghost"}
          aria-pressed={local} disabled={pending} onClick={() => switchSearch(true)}>本地搜索</Button>
      </div>
      <div className="flex items-start gap-2 border-y py-3 text-xs leading-relaxed text-muted-foreground">
        <ShieldCheck className="mt-0.5 size-4 shrink-0 text-primary" />
        <p>
          {mode === "strict" ? "只查当前位置前完整看过的台词，可添加前集。" : "也查当前位置后看过的台词，可添加后续剧集。"}
          {local
            ? "只在本机查找原文，不调用 AI。用 | 分隔最多 8 个词，匹配任意一个，每页最多 6 段。"
            : "在本地检索所选各集的已看台词，参考人物知情标记，首批最多发给 AI 96 句。AI 可按需补查本次范围内的其他已看台词。用「」优先找原话。以“第2章：”开头只查各集第 2 个内嵌章节。不发送剧情档案和聊天历史。默认只查台词。"}
        </p>
      </div>
      <div className="min-h-0 flex-1 space-y-4 overflow-y-auto py-4 text-sm">
        {!missing && (
          <WatchedSources mediaPath={mediaPath} mode={mode} sources={sources} disabled={pending || blocked}
            onChange={(next) => {
              revoke();
              setAnswer(undefined);
              setError("");
              setAllowFrames(false);
              setSources(next);
            }}
          />
        )}
        {!local && !missing && canView && (
          <div className="space-y-1">
            <Button type="button" size="sm" variant={allowFrames ? "secondary" : "outline"}
              aria-pressed={allowFrames} disabled={pending || blocked}
              onClick={() => setAllowFrames(!allowFrames)}>
              {allowFrames ? "本次已允许 AI 查画面" : "本次允许 AI 查画面"}
            </Button>
            <p className="text-xs text-muted-foreground">开启后，AI 可按需获取所选各集已看台词期间的画面，最多 6 张。仅限本次提问。</p>
          </div>
        )}
        {missing ? <p>请打开本地视频并选择本集的文本字幕。</p> : null}
        {pending && <p role="status">{cancelling ? "正在取消…" : allowFrames ? "正在核对已看内容…" : "正在核对已看台词…"}</p>}
        {answer && (hidden ? <p>{local ? "当前进度早于搜索位置，已隐藏结果。" : "当前进度早于提问位置，已隐藏上次回答。"}</p> : (
          <>
            <div className="ml-auto w-fit max-w-full rounded-lg bg-muted px-3 py-2 break-words">
              <span className="mr-2 text-xs tabular-nums text-muted-foreground">{formatTime(answer.anchor)}</span>
              {answer.text}
            </div>
            {local && page && page.pages > 1 && (
              <nav aria-label="搜索结果翻页" className="flex flex-wrap items-center justify-between gap-1">
                <Button size="sm" variant="outline" disabled={blocked || page.number === 1}
                  onClick={() => void send("previous")}>上一页</Button>
                <span role="status" className="text-xs tabular-nums text-muted-foreground">
                  第 {page.number} / {page.pages} 页 · 共 {page.total} 段
                </span>
                <Button size="sm" variant="outline" disabled={blocked || page.number === page.pages}
                  onClick={() => void send("next")}>下一页</Button>
              </nav>
            )}
            {answer.replay?.spend && <p className="text-xs text-muted-foreground">{formatSpend(answer.replay.spend)}</p>}
            {answer.replay ? <ReplayAnswer replay={answer.replay} interpretation={local ? undefined : answer.replay.interpretation} /> : <p>{local ? "已看范围内没有匹配的原句。" : "已查的台词中没有找到相关原句。"}</p>}
          </>
        ))}
        {error && <p role="alert" className="text-destructive">{error}</p>}
      </div>
      <div className="pb-3">
        {local ? (
          <form className="flex items-center gap-2" onSubmit={(event) => {
            event.preventDefault();
            void send();
          }}>
            <Input aria-label="搜索已看台词" placeholder="小林 | 林医生" value={draft}
              disabled={missing || blocked || pending} autoComplete="off"
              onChange={(event) => {
                revoke();
                setAnswer(undefined);
                setError("");
                setSearchDraft(event.target.value);
                searchAnchor.handleDraftChange(event.target.value);
              }}
            />
            {pending ? (
              <Button type="button" variant="ghost" disabled={cancelling} onClick={() => void cancel()}>取消搜索</Button>
            ) : (
              <Button type="submit" disabled={missing || blocked || !draft.trim()}>搜索</Button>
            )}
          </form>
        ) : (
          <AssistantComposer value={draft} disabled={missing || blocked || pending}
            placeholder={blocked ? "请先结束回看或定位" : sources.length ? "用所选各集的台词回答问题…" : "用本集台词回答问题…"}
            onChange={(value) => { setQuestionDraft(value); questionAnchor.handleDraftChange(value); }}
            onSend={() => void send()}
            controls={pending && <Button size="sm" variant="ghost" disabled={cancelling} onClick={() => void cancel()}>取消提问</Button>}
          />
        )}
      </div>
    </>
  );
}
