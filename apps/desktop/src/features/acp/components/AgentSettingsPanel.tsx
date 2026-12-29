import { useId, type ReactNode } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronUp, RefreshCw } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@dawnsight/ui/collapsible";
import { Field, FieldLabel } from "@dawnsight/ui/field";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { Switch } from "@dawnsight/ui/switch";
import { cn } from "@dawnsight/ui/utils";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import {
  clientSettingsFromStore,
  useAcpSettingsStore,
} from "@dawnsight/chat-ui/acpSettingsStore";
import {
  CHAT_SPOILER_PRESETS,
  normalizeChatSpoilerPreset,
  TRANSCRIPT_WINDOW_PRESET_OPTIONS,
  type CodeModePreference,
  type TranscriptWindowPreset,
} from "@dawnsight/chat-ui/types";
import { errorMessage } from "@/lib/format";
import { acpSyncMcpCapabilities } from "../api";
import { acpQueryKeys } from "../queries";
import type { AcpStatus, ThinkingLevel } from "../types";
import { useAgentModelControls } from "../useAgentModelControls";

type Props = {
  status: AcpStatus | undefined;
  busy?: boolean;
  sessionConnected?: boolean;
  sessionCwd?: string;
  onClose?: () => void;
};

/** The settings page and the chat toolbar share preferences, not session ownership. */
export function AgentSettingsPanel({
  status,
  busy,
  sessionConnected,
  sessionCwd,
  onClose,
}: Props) {
  const id = useId();
  const queryClient = useQueryClient();
  const activeProfileId = useAcpProfilesStore((s) => s.activeProfileId);
  const switchActiveProfileId = useAcpProfilesStore((s) => s.switchActiveProfileId);
  const thinkingLevel = useAcpSettingsStore((s) => s.thinkingLevel);
  const clips = useAcpSettingsStore((s) => s.allowVideoClips);
  const codeMode = useAcpSettingsStore((s) => s.codeMode ?? "auto");
  const visionCapable = useAcpSettingsStore((s) => s.visionCapable ?? true);
  const spoilerPreset = useAcpSettingsStore((s) => s.spoilerPreset);
  const transcriptWindowPreset = useAcpSettingsStore((s) => s.transcriptWindowPreset);
  const patchSettings = useAcpSettingsStore((s) => s.patchSettings);
  const syncVision = useMutation({ mutationFn: acpSyncMcpCapabilities });
  const {
    controlsDisabled, controlError, discoverBusy, discoverModels, canDiscover, discoveredOptions,
  } = useAgentModelControls({ status, busy, sessionConnected });

  const profiles = status?.profiles ?? [];
  const isCodex = activeProfileId === "codex" ||
    profiles.some((profile) => profile.id === activeProfileId && profile.kind === "Codex");

  return (
    <div className="@container/agent-settings min-w-0">
      {onClose && (
        <Button variant="ghost" size="sm" onClick={onClose}
          className="mb-2 h-7 w-full justify-between px-0 text-xs text-muted-foreground">
          Agent 设置
          <ChevronUp aria-hidden />
        </Button>
      )}
      <div className={cn(
        "space-y-4 wrap-anywhere",
        onClose && "max-h-[40dvh] overflow-y-auto overscroll-contain pr-3",
      )}>
        <div className="flex items-end gap-2">
          <Preference label="Agent" htmlFor={id + "-profile"} className="flex-1">
            <NativeSelect
              id={id + "-profile"}
              size="sm"
              className="w-full"
              value={activeProfileId}
              disabled={!profiles.length}
              onChange={(e) => {
                if (e.target.value === activeProfileId) return;
                switchActiveProfileId(e.target.value);
                void queryClient.invalidateQueries({ queryKey: acpQueryKeys.statusRoot });
              }}
            >
              {profiles.map((profile) => (
                <NativeSelectOption key={profile.id} value={profile.id}>
                  {profile.available ? profile.name : profile.name + "（不可用）"}
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Preference>
          {canDiscover && (
            <Button
              size="sm"
              variant="outline"
              title="检测可用模型"
              className="h-8 shrink-0 text-xs @max-[320px]/agent-settings:w-8 @max-[320px]/agent-settings:px-0"
              disabled={controlsDisabled}
              onClick={() => void discoverModels()}
            >
              <RefreshCw aria-hidden className={cn("size-3.5", discoverBusy && "motion-safe:animate-spin")} />
              <span className="@max-[320px]/agent-settings:sr-only">
                {discoverBusy ? "检测中…" : "检测可用模型"}
              </span>
            </Button>
          )}
        </div>
        {controlError && <p role="alert" className="text-xs text-destructive">{controlError}</p>}
        {canDiscover && !controlError && discoveredOptions && (
          <p role="status" className="-mt-2 text-xs text-muted-foreground">
            {discoveredOptions.models.length
              ? `可用模型 ${discoveredOptions.models.length} 个，可在对话输入栏切换。`
              : "助手未提供模型列表。"}
          </p>
        )}
        {status && !status.available && (
          <p role="alert" className="text-xs text-destructive">{errorMessage(status)}</p>
        )}
        {!status?.available && status?.hint && <p className="text-xs text-muted-foreground">{status.hint}</p>}
        {status?.codexConfigFound === false && activeProfileId === "codex" && (
          <p className="text-xs text-muted-foreground">未检测到 Codex 配置。若已在终端登录，请重启 Dawnsight。</p>
        )}

        <div className="grid gap-4 @[480px]/agent-settings:grid-cols-2">
          <Preference label="思考展示" htmlFor={id + "-thinking"}>
            <NativeSelect
              id={id + "-thinking"}
              size="sm"
              className="w-full"
              value={thinkingLevel}
              disabled={controlsDisabled}
              onChange={(e) => patchSettings({ thinkingLevel: e.target.value as ThinkingLevel })}
            >
              <NativeSelectOption value="hidden">隐藏</NativeSelectOption>
              <NativeSelectOption value="minimal">回答完成后收起</NativeSelectOption>
              <NativeSelectOption value="verbose">保留思考和工具记录</NativeSelectOption>
            </NativeSelect>
          </Preference>
          <Preference label="台词上下文窗口" htmlFor={id + "-transcript"}>
            <NativeSelect
              id={id + "-transcript"}
              size="sm"
              className="w-full"
              value={transcriptWindowPreset}
              disabled={controlsDisabled}
              onChange={(e) => patchSettings({ transcriptWindowPreset: e.target.value as TranscriptWindowPreset })}
            >
              {TRANSCRIPT_WINDOW_PRESET_OPTIONS.map((option) => (
                <NativeSelectOption key={option.value} value={option.value}>
                  {option.label} · 前后各 {option.radiusSec} 秒
                </NativeSelectOption>
              ))}
            </NativeSelect>
          </Preference>
        </div>

        <Preference label="普通问答防剧透范围" htmlFor={id + "-spoilers"}>
          <NativeSelect
            id={id + "-spoilers"}
            size="sm"
            className="w-full"
            value={spoilerPreset}
            aria-describedby={id + "-spoilers-help"}
            disabled={controlsDisabled}
            onChange={(event) => patchSettings({ spoilerPreset: normalizeChatSpoilerPreset(event.target.value) })}
          >
            {CHAT_SPOILER_PRESETS.map(({ value, label }) => (
              <NativeSelectOption key={value} value={value}>{label}</NativeSelectOption>
            ))}
          </NativeSelect>
          <p id={id + "-spoilers-help"} className="text-xs leading-relaxed text-muted-foreground">
            {spoilerPreset === "series"
              ? "助手可查后续剧集，可能提前揭晓结局。"
              : spoilerPreset === "episode"
                ? "可查本集和前集，不含后续剧集。"
                : "从提问位置计算，最多到本集片尾。只想查完整看过的内容，请用「已看问答」。"}
            从新提交的问题起生效，不改变已排队的问题、聊天历史或音视频片段权限。
          </p>
        </Preference>

        <div className="space-y-4 border-t border-border pt-4">
          <Field orientation="horizontal" className="items-center justify-between">
            <FieldLabel htmlFor={id + "-vision"} className="text-sm font-medium">
              允许助手截取画面
            </FieldLabel>
            <Switch
              id={id + "-vision"}
              checked={visionCapable}
              aria-describedby={id + "-vision-help"}
              disabled={controlsDisabled || syncVision.isPending}
              onCheckedChange={(next) => {
                patchSettings({ visionCapable: next });
                if (sessionConnected) {
                  syncVision.mutate({
                    profileId: activeProfileId,
                    cwd: sessionCwd,
                    clientSettings: clientSettingsFromStore(useAcpSettingsStore.getState()),
                  });
                }
              }}
            />
          </Field>
          <p id={id + "-vision-help"} className="-mt-2 text-xs leading-relaxed text-muted-foreground">
            需要支持图片的模型。助手每次最多可获取 30 张截图。
            {!visionCapable && "关闭后若截图工具仍可见，请新建对话。"}
          </p>
          {syncVision.isError && (
            <p role="alert" className="text-xs text-destructive">
              {errorMessage(syncVision.error)} 请重连助手后再试。
            </p>
          )}
          <Preference label="原生音视频片段" htmlFor={id + "-clips"}>
            <NativeSelect
              id={id + "-clips"}
              size="sm"
              className="w-full"
              aria-describedby={id + "-clips-help"}
              value={clips === undefined ? "auto" : clips ? "allow" : "deny"}
              disabled={controlsDisabled}
              onChange={(event) => {
                const choice = event.target.value;
                patchSettings({ allowVideoClips: choice === "auto" ? undefined : choice === "allow" });
              }}
            >
              <NativeSelectOption value="allow">允许发送本地音视频片段</NativeSelectOption>
              <NativeSelectOption value="deny">不发送音视频片段</NativeSelectOption>
              <NativeSelectOption value="auto">跟随启动环境变量</NativeSelectOption>
            </NativeSelect>
            <p id={id + "-clips-help"} className="text-xs leading-relaxed text-muted-foreground">
              允许后，助手可获取提问前最多 60 秒的音频。开启截图后，还可单独获取最多 20 秒的无声视频。
              已连接的会话需新建对话或重连后生效。
            </p>
          </Preference>
        </div>

        <Collapsible className="border-t border-border pt-2">
          <CollapsibleTrigger
            render={<Button variant="ghost" size="sm" />}
            className="w-full justify-between px-0 text-sm font-medium aria-expanded:[&>svg]:rotate-180"
          >
            高级设置
            <ChevronDown aria-hidden className="size-4" />
          </CollapsibleTrigger>
          <CollapsibleContent className="space-y-3 py-2">
            <Preference label="Code Mode 工具编排" htmlFor={id + "-code"}>
              <NativeSelect
                id={id + "-code"}
                size="sm"
                className="w-full"
                value={codeMode}
                disabled={controlsDisabled || sessionConnected}
                onChange={(e) => patchSettings({ codeMode: e.target.value as CodeModePreference })}
              >
                <NativeSelectOption value="auto">自动（支持时启用）</NativeSelectOption>
                <NativeSelectOption value="off">关闭（原生工具调用）</NativeSelectOption>
              </NativeSelect>
              <p className="text-xs leading-relaxed text-muted-foreground">
                连接前设置。助手可合并执行跨集检索等多步任务。脚本运行不稳定时可关闭。
              </p>
            </Preference>
            <p className="text-xs text-muted-foreground">
              截图默认宽度不超过 768 像素，助手可按需裁剪或提高画质。
            </p>
            {status?.codexPath && isCodex && (
              <p className="text-xs text-muted-foreground">本机 Codex 路径 · {status.codexPath}</p>
            )}
            {status?.available && status.hint && <p className="text-xs text-muted-foreground">{status.hint}</p>}
            {isCodex && status?.responsesOnlyNote && (
              <p className="text-xs text-muted-foreground">{status.responsesOnlyNote}</p>
            )}
          </CollapsibleContent>
        </Collapsible>
      </div>
    </div>
  );
}

function Preference({ label, htmlFor, className, children }: {
  label: string;
  htmlFor: string;
  className?: string;
  children: ReactNode;
}) {
  return (
    <Field className={cn("min-w-0 gap-1.5", className)}>
      <FieldLabel htmlFor={htmlFor} className="text-sm font-medium">{label}</FieldLabel>
      {children}
    </Field>
  );
}
