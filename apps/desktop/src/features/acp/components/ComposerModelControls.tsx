import { useId, useState } from "react";
import { SlidersHorizontal } from "lucide-react";
import { Button } from "@dawnsight/ui/button";
import { Checkbox } from "@dawnsight/ui/checkbox";
import { Input } from "@dawnsight/ui/input";
import { Label } from "@dawnsight/ui/label";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { cn } from "@dawnsight/ui/utils";

import type { AcpStatus, PermissionMode } from "../types";
import { useAgentModelControls } from "../useAgentModelControls";
import { useCursorConfigControls } from "../useCursorConfigControls";
import {
  currentBooleanValue,
  currentSelectValue,
} from "@dawnsight/chat-ui/modelConfig";
import type { SessionConfigOption } from "@dawnsight/chat-ui/types";

const compactSelectClassName = cn(
  "w-full min-w-0 [&_[data-slot=native-select]]:h-7 [&_select]:truncate [&_select]:bg-background",
  "[&_select]:pl-1.5 [&_select]:pr-5 [&_select]:text-[length:var(--text-ui-label)] [&_select]:focus-visible:ring-1",
  "[&_[data-slot=native-select-icon]]:right-1 [&_[data-slot=native-select-icon]]:size-3",
);

/**
 * 参数化 Agent（cursor）的一个 select 维度。值绑定 agent 下发的 current，
 * 空位表示“不动、沿用 agent 默认”（空值从不下发，listed 门槛在 hook 里卡）。
 */
function CursorDimSelect({
  option,
  emptyLabel,
  disabled,
  onPick,
}: {
  option: SessionConfigOption;
  emptyLabel: string;
  disabled: boolean;
  onPick: (value: string) => void;
}) {
  if (option.kind.kind !== "select") return null;
  const values = option.kind.options;
  const selected = currentSelectValue(option);
  return (
    <NativeSelect
      size="sm"
      className={compactSelectClassName}
      value={selected}
      disabled={disabled}
      aria-label={emptyLabel}
      title={values.find((item) => item.value === selected)?.name ?? option.description ?? option.name}
      onChange={(e) => {
        const next = e.target.value;
        if (!next) return;
        onPick(next);
      }}
    >
      <NativeSelectOption value="">{emptyLabel}</NativeSelectOption>
      {values.map((item) => (
        <NativeSelectOption key={item.value} value={item.value} title={item.description ?? undefined}>
          {item.name}
        </NativeSelectOption>
      ))}
    </NativeSelect>
  );
}

type Props = {
  status: AcpStatus | undefined;
  busy?: boolean;
  sessionConnected?: boolean;
};

/** 模型始终保留在工具栏。窄面板或多参数 Agent 按需展开其余选项。 */
export function ComposerModelControls({ status, busy, sessionConnected }: Props) {
  const {
    permissionMode,
    modelId,
    reasoningEffort,
    modelOptions,
    reasoningOptions,
    selectedModelLabel,
    selectedReasoningLabel,
    controlsDisabled,
    controlError,
    staleModelNotice,
    hasModelOptions,
    hasReasoningOptions,
    patchSettings,
    applyModelSelection,
  } = useAgentModelControls({
    status,
    busy,
    sessionConnected,
  });
  const cursor = useCursorConfigControls({
    status,
    busy,
    sessionConnected,
  });

  const [expanded, setExpanded] = useState(false);
  // buildModelOptions includes the saved value after the first keystroke.
  // Keep the input mounted until the user finishes editing that value.
  const [editingModelId, setEditingModelId] = useState(false);
  const settingsId = useId();
  const permissionLabel = permissionMode === "auto" ? "自动批准" : "每次询问";
  const inlineWhenWide = !cursor.hasCursorDims && !busy;

  return (
    <>
      <div className="min-w-0 flex-1 max-w-[15rem]">
        {cursor.dims.model ? (
          <CursorDimSelect
            option={cursor.dims.model}
            emptyLabel="模型"
            disabled={cursor.controlsDisabled}
            onPick={(value) =>
              void cursor.applyConfigOption(cursor.dims.model?.id ?? "", value)
            }
          />
        ) : hasModelOptions && !editingModelId ? (
          <NativeSelect
            size="sm"
            className={compactSelectClassName}
            value={modelId}
            disabled={controlsDisabled}
            aria-label="模型"
            title={selectedModelLabel}
            onChange={(e) => {
              void applyModelSelection({ modelId: e.target.value });
            }}
          >
            <NativeSelectOption value="">Agent 默认</NativeSelectOption>
            {modelOptions.map((option) => (
              <NativeSelectOption key={option.value} value={option.value}>
                {option.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        ) : (
          <Input
            className="h-7 min-w-0 rounded-md px-2 text-[length:var(--text-ui-label)]"
            value={modelId}
            disabled={controlsDisabled}
            placeholder="模型 ID"
            aria-label="模型 ID"
            title={modelId || "模型 ID"}
            onChange={(e) => {
              setEditingModelId(true);
              patchSettings({ modelId: e.target.value });
            }}
            onBlur={() => {
              setEditingModelId(false);
              if (modelId.trim()) {
                void applyModelSelection({ modelId });
              }
            }}
          />
        )}
      </div>
      <Button
        type="button"
        size="icon"
        variant={expanded ? "secondary" : "ghost"}
        className={cn("size-7 shrink-0", inlineWhenWide && "@[430px]/composer:hidden")}
        aria-label="模型设置"
        aria-controls={settingsId}
        aria-expanded={expanded}
        title={`模型设置 · ${permissionLabel}`}
        onClick={() => setExpanded((open) => !open)}
      >
        <SlidersHorizontal aria-hidden="true" />
      </Button>
      <div
        id={settingsId}
        className={cn(
          "order-last min-w-0 basis-full grid-cols-2 items-center gap-1 @[380px]/composer:grid-cols-3",
          expanded ? "grid" : "hidden",
          inlineWhenWide && "@[430px]/composer:contents @[430px]/composer:[&>*]:w-24",
        )}
      >
        <NativeSelect
          size="sm"
          className={compactSelectClassName}
          value={permissionMode}
          disabled={controlsDisabled}
          aria-label="权限模式"
          title={`权限模式 · ${permissionLabel}`}
          onChange={(e) =>
            patchSettings({
              permissionMode: e.target.value as PermissionMode,
            })
          }
        >
          <NativeSelectOption value="auto">自动批准</NativeSelectOption>
          <NativeSelectOption value="ask">每次询问</NativeSelectOption>
        </NativeSelect>

        {cursor.hasCursorDims ? (
          <>
            {cursor.dims.mode ? (
              <CursorDimSelect
                option={cursor.dims.mode}
                emptyLabel="模式"
                disabled={cursor.controlsDisabled}
                onPick={(value) =>
                  void cursor.applyConfigOption(cursor.dims.mode?.id ?? "", value)
                }
              />
            ) : null}
            {cursor.dims.effort ? (
              <CursorDimSelect
                option={cursor.dims.effort}
                emptyLabel="思考"
                disabled={cursor.controlsDisabled}
                onPick={(value) =>
                  void cursor.applyConfigOption(cursor.dims.effort?.id ?? "", value)
                }
              />
            ) : cursor.suffixThinking ? (
              <NativeSelect
                size="sm"
                className={compactSelectClassName}
                value={cursor.suffixThinking.current}
                disabled={cursor.controlsDisabled}
                aria-label="思考"
                onChange={(e) => {
                  if (!e.target.value || !cursor.suffixThinking) return;
                  cursor.applySuffixPatch(
                    cursor.suffixThinking.key,
                    e.target.value,
                  );
                }}
              >
                {cursor.suffixThinking.candidates.map((candidate) => (
                  <NativeSelectOption key={candidate} value={candidate}>
                    {candidate}
                  </NativeSelectOption>
                ))}
              </NativeSelect>
            ) : null}
            {cursor.dims.context ? (
              <CursorDimSelect
                option={cursor.dims.context}
                emptyLabel="上下文"
                disabled={cursor.controlsDisabled}
                onPick={(value) =>
                  void cursor.applyConfigOption(cursor.dims.context?.id ?? "", value)
                }
              />
            ) : null}
            {cursor.dims.fastToggle &&
            cursor.dims.fastToggle.kind.kind === "boolean" ? (
              <Label
                className="flex shrink-0 cursor-pointer items-center gap-1 px-1 text-[length:var(--text-ui-label)] text-muted-foreground hover:text-foreground"
                title={cursor.dims.fastToggle.description ?? "Fast 模式"}
              >
                <Checkbox
                  checked={currentBooleanValue(cursor.dims.fastToggle)}
                  disabled={cursor.controlsDisabled}
                  aria-label="Fast"
                  onCheckedChange={(checked) => {
                    const id = cursor.dims.fastToggle?.id ?? "";
                    void cursor.applyConfigOption(
                      id,
                      checked === true ? "true" : "false",
                    );
                  }}
                />
                Fast
              </Label>
            ) : cursor.suffixFast ? (
              <Label
                className="flex shrink-0 cursor-pointer items-center gap-1 px-1 text-[length:var(--text-ui-label)] text-muted-foreground hover:text-foreground"
                title="Fast 模式"
              >
                <Checkbox
                  checked={cursor.suffixFast.checked}
                  disabled={cursor.controlsDisabled}
                  aria-label="Fast"
                  onCheckedChange={(checked) => {
                    cursor.applySuffixPatch(
                      "fast",
                      checked === true ? "true" : "false",
                    );
                  }}
                />
                Fast
              </Label>
            ) : null}
            {cursor.dims.fastSelect ? (
              <CursorDimSelect
                option={cursor.dims.fastSelect}
                emptyLabel={cursor.dims.fastSelect.name || "更多设置"}
                disabled={cursor.controlsDisabled}
                onPick={(value) =>
                  void cursor.applyConfigOption(
                    cursor.dims.fastSelect?.id ?? "",
                    value,
                  )
                }
              />
            ) : null}
          </>
        ) : hasReasoningOptions ? (
          <NativeSelect
            size="sm"
            className={compactSelectClassName}
            value={reasoningEffort}
            disabled={controlsDisabled}
            aria-label="思考程度"
            title={`思考程度 · ${selectedReasoningLabel}`}
            onChange={(e) => {
              void applyModelSelection({ reasoningEffort: e.target.value });
            }}
          >
            <NativeSelectOption value="">默认</NativeSelectOption>
            {reasoningOptions.map((option) => (
              <NativeSelectOption key={option.value} value={option.value}>
                {option.name}
              </NativeSelectOption>
            ))}
          </NativeSelect>
        ) : null}
      </div>

      {controlError ?? cursor.controlError ? (
        <p className="order-last mt-1 min-w-0 basis-full break-words text-[length:var(--text-ui-label)] leading-relaxed text-destructive">
          {controlError ?? cursor.controlError}
        </p>
      ) : cursor.applying ? (
        <p className="order-last mt-1 min-w-0 basis-full break-words text-[length:var(--text-ui-label)] leading-relaxed text-muted-foreground">
          正在应用 Agent 配置…（cursor 切换模型需要几秒，请稍候）
        </p>
      ) : staleModelNotice ? (
        <p className="order-last mt-1 min-w-0 basis-full break-words text-[length:var(--text-ui-label)] leading-relaxed text-muted-foreground">
          {staleModelNotice}
        </p>
      ) : null}
    </>
  );
}
