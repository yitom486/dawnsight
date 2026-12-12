import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";

import { Button } from "@dawnsight/ui/button";
import { Checkbox } from "@dawnsight/ui/checkbox";
import {
  Collapsible,
  CollapsibleContent,
  CollapsibleTrigger,
} from "@dawnsight/ui/collapsible";
import { Field as SharedField, FieldLabel } from "@dawnsight/ui/field";
import { Label } from "@dawnsight/ui/label";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";

import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import {
  clientSettingsFromStore,
  useAcpSettingsStore,
} from "@dawnsight/chat-ui/acpSettingsStore";
import {
  TRANSCRIPT_WINDOW_PRESET_OPTIONS,
  type CodeModePreference,
  type TranscriptWindowPreset,
} from "@dawnsight/chat-ui/types";
import type { AgentProfileStatus, ThinkingLevel } from "../types";
import { acpSyncMcpCapabilities } from "../api";
import { useAgentModelControls } from "../useAgentModelControls";
import { ChatColumn } from "@dawnsight/chat-ui/components/ChatShell";

type Props = {
  status: import("../types").AcpStatus | undefined;
  busy?: boolean;
  sessionConnected?: boolean;
  sessionCwd?: string;
};

/** Advanced Agent prefs — model/permission live in ChatComposerBar. */
export function AgentSettingsPanel({
  status,
  busy,
  sessionConnected,
  sessionCwd,
}: Props) {
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);

  const activeProfileId = useAcpProfilesStore((s) => s.activeProfileId);
  // 切换唯一入口：与表头 ChatToolbar 下拉同规则，恒走 switchActiveProfileId。
  // 裸 setActiveProfileId 只留给非切换场景，这里不用。
  const switchActiveProfileId = useAcpProfilesStore((s) => s.switchActiveProfileId);
  const thinkingLevel = useAcpSettingsStore((s) => s.thinkingLevel);
  const clips = useAcpSettingsStore((s) => s.allowVideoClips);
  const codeMode = useAcpSettingsStore((s) => s.codeMode ?? "auto");
  const visionCapable = useAcpSettingsStore((s) => s.visionCapable);
  const transcriptWindowPreset = useAcpSettingsStore(
    (s) => s.transcriptWindowPreset,
  );
  const patchSettings = useAcpSettingsStore((s) => s.patchSettings);

  const {
    controlsDisabled,
    controlError,
    discoverBusy,
    discoverModels,
    canDiscover,
  } = useAgentModelControls({
    status,
    busy,
    sessionConnected,
  });

  const refreshStatus = () => {
    void queryClient.invalidateQueries({ queryKey: ["acp-status"] });
  };

  // Lineup is engine-owned (`status.profiles`): the app adds nothing.
  const profileList = status?.profiles ?? [];
  const active = profileList.find((profile) => profile.id === activeProfileId);
  const showResponsesNote =
    active?.kind === "Codex" || activeProfileId === "codex";

  return (
    <ChatColumn className="shrink-0 border-t border-border py-2">
      <Collapsible open={open} onOpenChange={setOpen}>
        <CollapsibleTrigger className="flex w-full items-center justify-between text-[11px] text-muted-foreground hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
          <span>Agent 设置</span>
          <span>{open ? "收起 ▲" : "展开 ▼"}</span>
        </CollapsibleTrigger>

        {open ? (
          <CollapsibleContent className="mt-2 space-y-3">
            <Field label="Agent" htmlFor="agent-profile">
              <NativeSelect
                id="agent-profile"
                size="sm"
                className="w-full"
                value={activeProfileId}
                disabled={controlsDisabled}
                onChange={(e) => {
                  if (e.target.value === activeProfileId || controlsDisabled) return;
                  switchActiveProfileId(e.target.value);
                  // Model ids are agent-specific (e.g. GPT-5.6 belongs to
                  // Codex); never leak a saved selection into another agent.
                  // permissionMode/thinkingLevel 保持现状不变（全局偏好，
                  // 切 profile 是否保留待产品确认，不擅自改语义）。
                  refreshStatus();
                }}
              >
                {profileList.map((profile) => (
                  <NativeSelectOption key={profile.id} value={profile.id}>
                    {profileLabel(profile)}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            </Field>

            {canDiscover ? (
              <Button
                size="sm"
                variant="outline"
                className="h-7 w-full text-[11px]"
                disabled={controlsDisabled}
                onClick={() => {
                  void discoverModels();
                }}
              >
                {discoverBusy ? "正在检测可用模型…" : "检测可用模型"}
              </Button>
            ) : null}

            <Field label="思考展示" htmlFor="agent-thinking-level">
              <NativeSelect
                id="agent-thinking-level"
                size="sm"
                className="w-full"
                value={thinkingLevel}
                disabled={controlsDisabled}
                onChange={(e) =>
                  patchSettings({
                    thinkingLevel: e.target.value as ThinkingLevel,
                  })
                }
              >
                <NativeSelectOption value="hidden">隐藏</NativeSelectOption>
                <NativeSelectOption value="minimal">流式时显示，完成后收起</NativeSelectOption>
                <NativeSelectOption value="verbose">始终保留思考/工具轨迹</NativeSelectOption>
              </NativeSelect>
            </Field>

            <Field label="台词上下文窗口" htmlFor="agent-transcript-window">
              <NativeSelect
                id="agent-transcript-window"
                size="sm"
                className="w-full"
                value={transcriptWindowPreset}
                disabled={controlsDisabled}
                onChange={(e) =>
                  patchSettings({
                    transcriptWindowPreset: e.target.value as TranscriptWindowPreset,
                  })
                }
              >
                {TRANSCRIPT_WINDOW_PRESET_OPTIONS.map((option) => (
                  <NativeSelectOption key={option.value} value={option.value}>
                    {option.label}（前后各 {option.radiusSec} 秒）
                  </NativeSelectOption>
                ))}
              </NativeSelect>
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                下一轮提问时建议 Agent 读取当前播放点前后的台词范围。
              </p>
            </Field>

            <div className="space-y-1">
              <Label
                htmlFor="agent-vision-capable"
                className="flex cursor-pointer items-center gap-2 text-xs text-foreground"
              >
                <Checkbox
                  id="agent-vision-capable"
                  checked={visionCapable}
                  disabled={controlsDisabled}
                  onCheckedChange={(checked) => {
                    const nextVisionCapable = checked === true;
                    patchSettings({ visionCapable: nextVisionCapable });
                    if (sessionConnected) {
                      void acpSyncMcpCapabilities({
                        cwd: sessionCwd,
                        clientSettings: clientSettingsFromStore({
                          ...useAcpSettingsStore.getState(),
                          visionCapable: nextVisionCapable,
                        }),
                      });
                    }
                  }}
                />
                启用画面截图工具（需视图模型）
              </Label>
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                以发送消息时的播放进度为锚点；默认单帧；前后秒数按约 1 帧/秒采样（单侧最多
                7 秒、共最多 15 帧）；640px JPEG；工具返回后本地即删。关闭后 MCP
                不再暴露截图工具；若 Agent 仍看不到变化，请点「新对话」。
              </p>
            </div>

            <Field label="原生音视频片段" htmlFor="agent-video-clips">
              <NativeSelect
                id="agent-video-clips"
                size="sm"
                className="w-full"
                value={clips === undefined ? "auto" : clips ? "allow" : "deny"}
                disabled={controlsDisabled || sessionConnected || !visionCapable}
                onChange={(event) => {
                  const choice = event.target.value;
                  patchSettings({
                    allowVideoClips: choice === "auto" ? undefined : choice === "allow",
                  });
                }}
              >
                <NativeSelectOption value="auto">跟随启动授权（默认关闭）</NativeSelectOption>
                <NativeSelectOption value="allow">允许发送本地音视频片段</NativeSelectOption>
                <NativeSelectOption value="deny">仅使用截图和字幕</NativeSelectOption>
              </NativeSelect>
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                授权后开放本地音频（最长 60 秒）与原生 MP4 视频片段工具（支持画质与音轨选择），
                其他情况沿用截图和字幕保底。请在连接前设置，切换 Agent 或重启后恢复启动配置。
              </p>
            </Field>

            <Field label="Code Mode 工具编排" htmlFor="agent-code-mode">
              <NativeSelect
                id="agent-code-mode"
                size="sm"
                className="w-full"
                value={codeMode}
                disabled={controlsDisabled || sessionConnected}
                onChange={(event) => {
                  patchSettings({
                    codeMode: event.target.value as CodeModePreference,
                  });
                }}
              >
                <NativeSelectOption value="auto">自动（Agent 支持时启用）</NativeSelectOption>
                <NativeSelectOption value="off">关闭（始终使用原生工具调用）</NativeSelectOption>
              </NativeSelect>
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                跨集检索、时间线聚合与音频信号初筛可在支持 Code Mode 的 Agent 中一次编排完成；
                若当前模型脚本不稳定可关闭退回原生调用。请在连接前设置。
              </p>
            </Field>

            {controlError ? (
              <p className="text-[10px] leading-relaxed text-destructive">
                {controlError}
              </p>
            ) : null}

            {status?.codexPath ? (
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                本机 Codex：{status.codexPath}
              </p>
            ) : null}

            {status?.codexConfigFound === false && activeProfileId === "codex" ? (
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                未检测到 %USERPROFILE%\.codex 配置；若已在终端登录 Codex，请重启 Dawnsight 后再试。
              </p>
            ) : null}

            {status?.hint ? (
              <p className="text-[11px] leading-relaxed text-muted-foreground">
                {status.hint}
              </p>
            ) : null}

            {showResponsesNote && status?.responsesOnlyNote ? (
              <p className="text-[10px] leading-relaxed text-muted-foreground">
                {status.responsesOnlyNote}
              </p>
            ) : null}
          </CollapsibleContent>
        ) : null}
      </Collapsible>
    </ChatColumn>
  );
}

function Field({
  label,
  htmlFor,
  children,
}: {
  label: string;
  htmlFor: string;
  children: React.ReactNode;
}) {
  return (
    <SharedField className="gap-1">
      <FieldLabel
        htmlFor={htmlFor}
        className="w-full text-[10px] font-medium uppercase tracking-wide text-muted-foreground"
      >
        {label}
      </FieldLabel>
      {children}
    </SharedField>
  );
}

function profileLabel(profile: AgentProfileStatus): string {
  const mark = profile.available ? "✓" : "×";
  return `${mark} ${profile.name}`;
}
