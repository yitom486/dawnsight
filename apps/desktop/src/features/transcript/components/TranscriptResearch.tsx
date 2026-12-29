import { useEffect, useRef, useState } from "react";
import { ChevronDown, History } from "lucide-react";
import { useUiStore } from "@/features/player/uiStore";
import { usePlayerStore } from "@/features/player";
import { ReportDiscussion } from "./ReportDiscussion";
import { ReportPreview, type Lookup } from "./ReportPreview";
import { useMutation } from "@tanstack/react-query";
import { Button } from "@dawnsight/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@dawnsight/ui/collapsible";
import { Checkbox } from "@dawnsight/ui/checkbox";
import { Input } from "@dawnsight/ui/input";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { resolveModelSelection } from "@dawnsight/chat-ui/modelConfig";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { profilesHintFromStore } from "@dawnsight/chat-ui/defaultAgentProfiles";
import { useAcpSettingsStore } from "@dawnsight/chat-ui/acpSettingsStore";
import { getAcpStatus } from "@/features/acp/api";
import type { SubtitleChoice } from "@dawnsight/contracts";
import { errorMessage } from "@/lib/format";
import {
  analyze,
  cancelReport,
  clearParts,
  exportReport,
  importTrack,
  type Report,
  lookupReference,
  askReport,
  openReport,
  saveReport,
  reportVersions,
  closeReport,
  replayReport,
  type StudyQuestion,
  type Version,
  type Citation,
} from "../research/api";
import { documentText, formats, type Format } from "../research/document";
import { slideDeck } from "../research/slides";
import type { useSubtitleWorkshopModels } from "../useSubtitleWorkshopModels";

type Action =
  | "save"
  | "report"
  | "clearParts"
  | "store"
  | "versions"
  | { open: number }
  | { replay: Citation }
  | Lookup
  | StudyQuestion
  | Format;
type Props = {
  mediaPath: string;
  tracks: SubtitleChoice[];
  selected: string | null;
  disabled: boolean;
  models: ReturnType<typeof useSubtitleWorkshopModels>;
};

export function TranscriptResearch({ selected, tracks, ...props }: Props) {
  const [choice, setChoice] = useState("");
  const available = tracks.filter((t) => t.supported);
  const current =
    available.find((t) => t.id === choice) ??
    available.find((t) => t.id === selected) ??
    available[0];
  return (
    <ResearchTask
      key={current?.id ?? "visual-only"}
      {...props}
      tracks={available}
      choice={current?.id ?? ""}
      onChoiceChange={setChoice}
    />
  );
}

function ResearchTask({
  mediaPath,
  choice,
  tracks,
  onChoiceChange,
  models,
  disabled,
}: Omit<Props, "selected"> & { choice: string; onChoiceChange: (id: string) => void }) {
  const [depth, setDepth] = useState("0");
  const [custom, setCustom] = useState("8");
  const [budget, setBudget] = useState("");
  const invalidBudget =
    budget !== "" &&
    (!Number.isInteger(Number(budget)) ||
      Number(budget) < 1 ||
      Number(budget) > 500);
  const [resume, setResume] = useState(false);
  const [confirmClear, setConfirmClear] = useState(false);
  const [cache, setCache] = useState(false);
  const frames = depth === "custom" ? Number(custom) : Number(depth);
  const validLimit = Number.isInteger(frames) && frames >= 1 && frames <= 120;
  const visionCapable = useAcpSettingsStore((s) => s.visionCapable === true);
  const allowVideoClips = useAcpSettingsStore(
    (s) => s.allowVideoClips === true,
  );
  const [focus, setFocus] = useState("");
  const [modelOverride, setModelOverride] = useState("");
  const [expand, setExpand] = useState(true);
  const [progress, setProgress] = useState("");
  const [notice, setNotice] = useState("");
  const [report, setReport] = useState<Report | null>(null);
  const [discussionKey, setDiscussionKey] = useState(0);
  const [versions, setVersions] = useState<Version[] | null>(null);
  const [selectedVersion, setSelectedVersion] = useState(0);
  const [savedId, setSavedId] = useState<number | null>(null);
  const mounted = useRef(true);
  const install = (
    next: Report,
    id: number | null = null,
    continued = false,
  ) => {
    if (!mounted.current) {
      void closeReport(next.handle).catch(() => {});
      return;
    }
    setReport(next);
    if (!continued) setDiscussionKey(next.handle);
    setSavedId(id);
    setVersions(null);
  };
  useEffect(
    () => () => {
      if (report?.handle) void closeReport(report.handle).catch(() => {});
    },
    [report?.handle],
  );
  const job = useRef<string | null>(null);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      const id = job.current;
      job.current = null;
      if (id) void cancelReport(id).catch(() => {});
    };
  }, []);

  const action = useMutation({
    retry: false,
    gcTime: 0,
    mutationFn: async (mode: Action) => {
      setNotice("");
      setConfirmClear(false);
      if (mode === "clearParts") {
        const count = await clearParts();
        setNotice("已清除 " + count + " 条报告分析进度，保留所有字幕和报告");
        return;
      }
      if (mode === "versions") {
        const data = await reportVersions(mediaPath);
        setVersions(data);
        setSelectedVersion(data[0]?.id ?? 0);
        if (!data.length) setNotice("本片还没有已保存的报告");
        return;
      }
      if (mode === "store") {
        if (!report) return;
        const id = await saveReport(mediaPath, report.handle);
        setSavedId(id);
        setVersions(null);
        setNotice("已保存报告版本 #" + id);
        return;
      }
      if (typeof mode === "object" && "open" in mode) {
        install(await openReport(mediaPath, mode.open), mode.open);
        setDepth("0");
        setCache(false);
        setResume(false);
        setNotice("已打开报告版本 #" + mode.open);
        return;
      }
      if (typeof mode === "object" && "replay" in mode) {
        if (!savedId) return;
        const revision = usePlayerStore.getState().revision;
        await replayReport({
          mediaPath,
          choice,
          id: savedId,
          revision,
          citation: mode.replay,
        });
        if (
          mounted.current &&
          usePlayerStore.getState().currentFile === mediaPath
        )
          useUiStore.getState().setSidebarTab("transcript");
        return;
      }
      if (mode === "save") {
        const result = await importTrack(mediaPath, {
          mode: "selected",
          choice,
        });
        if (result.kind === "saved")
          setNotice(
            (result.added ? "已入库 " : "已在库中 · ") + result.lines + " 句",
          );
        return;
      }
      if (typeof mode === "string" && mode !== "report") {
        if (!report) return;
        const content =
          mode === "pptx"
            ? await slideDeck(report)
            : documentText(report, mode);
        setNotice(
          (await exportReport(mode, content)) ? "文件已保存" : "已取消导出",
        );
        return;
      }
      const requestId = crypto.randomUUID();
      job.current = requestId;
      if (mode === "report") {
        setDepth("0");
        setCache(false);
        setResume(false);
      }
      setProgress(
        typeof mode === "object"
          ? "question" in mode
            ? "正在回答追问…"
            : "正在查询词条并核对引文…"
          : frames
            ? "正在提取画面…"
            : "正在读取字幕…",
      );
      try {
        // The chat panel may never have mounted. Load the runtime registry
        // only on generation, preserving the selected workshop profile.
        let profiles = models.profilesHint;
        if (!profiles.profiles.length) {
          await getAcpStatus(profiles);
          if (job.current !== requestId) return;
          profiles = profilesHintFromStore(
            profiles.activeProfileId,
            useAcpProfilesStore.getState().profiles,
          );
        }
        const modelId =
          modelOverride.trim() || resolveModelSelection(models).modelId;
        if (typeof mode === "object") {
          if (!report) return;
          const context = {
            requestId,
            profiles,
            modelId,
            mediaPath,
            handle: report.handle,
          };
          const next = await ("question" in mode
            ? askReport({
                ...context,
                ...mode,
                ...(mode.review || mode.sequence
                  ? {
                      ...(mode.sequence ? { choice } : {}),
                      settings: { visionCapable, allowVideoClips },
                    }
                  : {}),
              })
            : lookupReference({ ...context, ...mode }));
          if (job.current === requestId) install(next, null, true);
          else await closeReport(next.handle);
          return;
        }
        const result = await analyze(
          {
            requestId,
            mediaPath,
            choice,
            profiles,
            modelId,
            focus: focus.trim(),
            expand: !!choice && expand,
            frames,
            cache: frames > 0 && cache,
            ...(budget ? { callLimit: Number(budget) } : {}),
            ...(resume ? { resume: true } : {}),
            settings: { visionCapable, allowVideoClips },
          },
          (p) => {
            if (job.current === requestId)
              setProgress(
                {
                  read: "分析字幕 ",
                  combine: "综合摘要 ",
                  visual: "分析关键画面 ",
                  scan: "本地扫描画面 ",
                  inspect: "按需补看 ",
                  digest: "整理画面观察 ",
                }[p.stage] +
                  p.current +
                  " / " +
                  p.total,
              );
          },
        );
        if (job.current === requestId) {
          install(result);
        } else await closeReport(result.handle);
      } finally {
        job.current = null;
        setProgress("");
      }
    },
  });
  const busy = disabled || action.isPending;
  const selectedModel =
    modelOverride.trim() || resolveModelSelection(models).modelId;
  return (
    <section aria-label="字幕研究报告" className="flex min-w-0 flex-col gap-3 pb-5 text-xs wrap-anywhere">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h2 className="text-sm font-medium">字幕研究报告</h2>
        <div className="flex flex-wrap items-center gap-x-2">
          <span className="text-muted-foreground">标题和正文可能含未看剧情</span>
          <Button
            size="sm"
            variant="ghost"
            className="h-7 px-1.5 text-xs"
            disabled={busy}
            aria-expanded={versions !== null}
            onClick={() => versions ? setVersions(null) : action.mutate("versions")}
          >
            <History aria-hidden />
            {versions ? "收起报告历史" : "本片报告历史"}
          </Button>
        </div>
      </div>
      {!!versions?.length && (
        <>
          <NativeSelect
            size="sm"
            aria-label="已保存报告"
            className="w-full"
            value={selectedVersion}
            disabled={busy}
            onChange={(e) => setSelectedVersion(Number(e.target.value))}
          >
            {versions.map((v) => (
              <NativeSelectOption key={v.id} value={v.id}>
                #{v.id} · {new Date(v.savedMs).toLocaleString()} · {v.title}
              </NativeSelectOption>
            ))}
          </NativeSelect>
          <Button
            size="sm"
            variant="secondary"
            disabled={busy}
            onClick={() => action.mutate({ open: selectedVersion })}
          >
            {report && !savedId ? "放弃未保存内容并打开" : "打开所选版本"}
          </Button>
        </>
      )}
      {!choice && (
        <p className="text-muted-foreground">
          还没有文本字幕。可在下方在线匹配或整片语音转写，也可单独分析画面。
        </p>
      )}
      <div className={choice
        ? "grid min-w-0 gap-3 @[26rem]/workshop:grid-cols-[1.1fr_2fr_1.2fr] @[36rem]/workshop:grid-cols-3"
        : "grid min-w-0 gap-3 @[26rem]/workshop:grid-cols-2"}
      >
        {choice && (
          <label className="flex min-w-0 flex-col gap-1">
            报告字幕轨
            <NativeSelect
              className="w-full [&>select]:text-ellipsis"
              aria-label="报告字幕轨"
              title={tracks.find((t) => t.id === choice)?.label}
              size="sm"
              disabled={busy}
              value={choice}
              onChange={(e) => onChoiceChange(e.target.value)}
            >
              {tracks.map((t) => (
                <NativeSelectOption key={t.id} value={t.id}>
                  {t.label}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </label>
        )}
        <label className="flex min-w-0 flex-col gap-1">
          本次报告模型
          {models.hasModelOptions ? (
            <NativeSelect
              size="sm"
              className="w-full [&>select]:text-ellipsis"
              title={modelOverride || "沿用工作坊 · " + models.modelLabel}
              value={modelOverride}
              disabled={busy}
              onChange={(e) => setModelOverride(e.target.value)}
            >
              <NativeSelectOption value="">
                沿用 · {models.modelLabel}
              </NativeSelectOption>
              {models.modelOptions.map((m) => (
                <NativeSelectOption key={m.value} value={m.value}>
                  {m.name}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          ) : (
            <Input
              className="h-8"
              value={modelOverride}
              maxLength={512}
              disabled={busy}
              placeholder={"模型 ID，留空沿用工作坊 · " + models.modelLabel}
              onChange={(e) => setModelOverride(e.target.value)}
            />
          )}
        </label>
        <label className="flex min-w-0 flex-col gap-1">
          本次画面抽样
          <NativeSelect
            aria-label="本次画面抽样"
            size="sm"
            className="w-full [&>select]:text-ellipsis"
            disabled={busy}
            value={depth}
            onChange={(e) => setDepth(e.target.value)}
          >
            <NativeSelectOption value="0">
              {choice ? "仅字幕" : "请选择画面分析深度"}
            </NativeSelectOption>
            {[
              ["12", "快速 · 最多 12 张"],
              ["48", "标准 · 最多 48 张"],
              ["120", "深度 · 最多 120 张"],
              ["custom", "自定义上限"],
            ].map(([value, label]) => (
              <NativeSelectOption
                key={value}
                disabled={!visionCapable || !allowVideoClips}
                value={value}
              >
                {label}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        </label>
      </div>
      {depth === "custom" && (
        <label className="flex items-center gap-2">
          图片上限
          <Input
            type="number"
            className="w-24"
            value={custom}
            min={1}
            max={120}
            step={1}
            disabled={busy}
            onChange={(e) => setCustom(e.target.value)}
          />
          {!validLimit && <span role="alert">请输入 1 至 120 的整数</span>}
        </label>
      )}
      {!visionCapable || !allowVideoClips ? (
        <p>抽样需先在助手设置中开启视觉与视频片段权限。</p>
      ) : (
        depth !== "0" &&
        validLimit && (
          <>
            <p>
              本地按画面变化选帧并去重。每批最多 4
              张，含模型补看在内，本次最多发送 {frames} 张。超过 10
              分钟的视频只扫描编码关键帧，可能遗漏短暂动作。
            </p>
            {!choice && <p>仅分析静帧，未听取音频，无法还原对白。</p>}
            <label className="flex items-center gap-2">
              <Checkbox
                checked={cache}
                disabled={busy}
                onCheckedChange={setCache}
              />
              保存并复用本机画面缓存
            </label>
            {cache && (
              <p>
                缓存画面特征。指定模型时还保存观察文字和关联字幕序号，不保存图片。最多保留
                32 条缓存。
              </p>
            )}
          </>
        )
      )}
      <Input
        className="h-8"
        aria-label="分析重点"
        value={focus}
        disabled={busy}
        maxLength={500}
        placeholder="分析重点（选填），如解释原理并举反例"
        onChange={(e) => setFocus(e.target.value)}
      />
      <Collapsible onOpenChange={(open) => { if (!open) setConfirmClear(false); }}>
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <CollapsibleTrigger className="group flex h-7 items-center gap-1 rounded-md font-medium hover:text-primary focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-none">
            报告选项
            <ChevronDown className="size-4 text-muted-foreground group-aria-expanded:rotate-180" aria-hidden />
          </CollapsibleTrigger>
          {invalidBudget && <p role="alert" className="text-destructive">请在报告选项中输入 1 至 500 的整数</p>}
          {budget && !invalidBudget && <span>每次最多调用 {budget} 次</span>}
          {resume && <span>保存并复用分析进度</span>}
          {resume && !selectedModel && (
            <span role="alert" className="text-destructive">复用进度需指定模型</span>
          )}
          {choice && !expand && <span>不扩展关键点</span>}
        </div>
        <CollapsibleContent className="space-y-2 py-2">
          {choice && (
            <label className="flex items-center gap-2">
              <Checkbox
                checked={expand}
                disabled={busy}
                onCheckedChange={setExpand}
              />
              扩展关键点（AI 举例与解释，未经联网核实）
            </label>
          )}
          <label className="flex items-center gap-2">
            每次生成调用上限
            <Input
              aria-label="每次生成调用上限"
              type="number"
              min={1}
              max={500}
              step={1}
              className="h-7 w-32"
              disabled={busy}
              value={budget}
              placeholder="留空不限制"
              onChange={(e) => setBudget(e.target.value)}
            />
          </label>
          {budget && !invalidBudget && (
            <p>达到上限会停止，未完成时不会生成报告。需要续做请勾选保存进度。</p>
          )}
          <div className="space-y-1">
            <label className="flex items-center gap-2">
              <Checkbox
                checked={resume}
                disabled={busy || (!resume && !selectedModel)}
                onCheckedChange={setResume}
              />
              本次保存并复用报告分析进度
            </label>
            {!selectedModel && !resume && <p>需先指定模型。</p>}
            {resume && (
              <p>
                本机最多保存最近 256
                条核验过的字幕解读、画面观察和摘要，不保存图片。中断后使用相同材料、模型和分析要求重新勾选继续。
              </p>
            )}
            <Button
              variant="ghost"
              size="sm"
              className="h-auto max-w-full whitespace-normal"
              disabled={busy}
              onClick={() =>
                confirmClear ? action.mutate("clearParts") : setConfirmClear(true)
              }
            >
              {confirmClear ? "确认清除全部视频的报告分析进度" : "清除本机分析进度"}
            </Button>
            {confirmClear && (
              <Button
                size="sm"
                variant="ghost"
                onClick={() => setConfirmClear(false)}
              >
                取消
              </Button>
            )}
          </div>
        </CollapsibleContent>
      </Collapsible>
      <p className="text-muted-foreground">
        {choice
          ? depth === "0"
            ? "生成时将整轨台词分批发给"
            : "生成时将整轨台词和抽样画面分批发给"
          : "仅将抽样画面发给"}{" "}
        {modelOverride.trim() || models.modelLabel}
        ，包含未观看部分，可能产生费用。保存报告会将原句、观察和追问保存在本机。
      </p>
      <div className="flex flex-wrap items-center gap-2">
        {choice && (
          <Button
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => action.mutate("save")}
          >
            仅本地入库
          </Button>
        )}
        {progress ? (
          <Button
            size="sm"
            variant="outline"
            onClick={() => {
              const id = job.current;
              if (!id) return;
              job.current = null;
              setProgress("正在停止…");
              void cancelReport(id).catch((e) => {
                job.current = id;
                setNotice(errorMessage(e));
              });
            }}
          >
            停止分析
          </Button>
        ) : (
          <Button
            size="sm"
            disabled={
              busy ||
              invalidBudget ||
              (resume && !selectedModel) ||
              (depth === "0"
                ? !choice
                : !validLimit || !visionCapable || !allowVideoClips)
            }
            onClick={() => action.mutate("report")}
          >
            {report ? "重新生成报告" : "生成详细报告"}
          </Button>
        )}
        <span role="status">{notice || progress}</span>
      </div>
      {action.isError && (
        <p role="alert" className="text-destructive">
          {errorMessage(action.error)}
          {report && action.variables === "report" ? " 下方仍为上次报告。" : ""}
        </p>
      )}
      {report && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            {savedId ? (
              <span>
                本机报告 #{savedId} · 只可回看当前位置之前已看过的内容
              </span>
            ) : (
              <>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => action.mutate("store")}
                >
                  保存报告版本
                </Button>
                <span className="text-muted-foreground">
                  尚未保存。保存后可回看，换轨、重生成或离开前请保存。
                </span>
              </>
            )}
          </div>
          <div className="flex flex-wrap items-center gap-1">
            导出
            {formats.map((fmt) => (
              <Button
                key={fmt}
                size="sm"
                variant="secondary"
                disabled={busy}
                onClick={() => action.mutate(fmt)}
              >
                {fmt.toUpperCase()}
              </Button>
            ))}
          </div>
          <ReportPreview
            report={report}
            modelLabel={modelOverride.trim() || models.modelLabel}
            busy={busy}
            onReplay={
              savedId ? (replay) => action.mutate({ replay }) : undefined
            }
            onLookup={action.mutate}
            setNotice={setNotice}
          />
          <ReportDiscussion
            key={discussionKey}
            canReview={visionCapable && allowVideoClips}
            report={report}
            busy={busy}
            modelLabel={modelOverride.trim() || models.modelLabel}
            ask={action.mutate}
          />
        </>
      )}
    </section>
  );
}
