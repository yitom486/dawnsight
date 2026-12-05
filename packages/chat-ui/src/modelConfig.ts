import {
  findListedVariantId,
  listedModelOptionValues,
  parseModelVariant,
  rankPrimary,
  selectModelThinkingControl,
  selectSuffixFastState,
  splitConfigOptions,
  type ModelThinkingControl,
  type SuffixFastState,
} from "@yitom/chat-session";

import type {
  AcpSessionModelOptions,
  AcpSessionOption,
  SessionConfigOption,
} from "./types";

export type { ModelThinkingControl, SuffixFastState };

/**
 * 全应用统一的模型配置模块。
 *
 * 对外只认这一套：模型选项整形、会话默认合并、选择归一。composer
 *（`useAgentModelControls`）、字幕 workshop（`useSubtitleWorkshopModels`）、
 * 媒体库 agent 守护（`MediaLibraryPanel`）共用同一实现；以后加新 agent、
 * 改选项规则、给各 profile 配不同模型，只改这里，调用方不用动。
 *
 * 形态分两层，绝不混用：
 * - `ModelSelection`：store 里存的样子，允许空白（空白 = 用 Agent 默认）；
 * - `ResolvedModelSelection`：发往后端的样子，空白已压成 null。
 */

export type ModelSelection = {
  modelId: string;
  reasoningEffort: string;
};

export type ResolvedModelSelection = {
  modelId: string | null;
  reasoningEffort: string | null;
};

function clean(value: string | null | undefined): string {
  return value?.trim() ?? "";
}

/** 入口归一：去空格、null→""，脏输入进不来。 */
export function normalizeModelSelection(input: {
  modelId?: string | null;
  reasoningEffort?: string | null;
}): ModelSelection {
  return {
    modelId: clean(input.modelId),
    reasoningEffort: clean(input.reasoningEffort),
  };
}

/** 出口归一：发往后端前空白压成 null。调用方不许再手写 `?.trim() || null`。 */
export function resolveModelSelection(input: {
  modelId?: string | null;
  reasoningEffort?: string | null;
}): ResolvedModelSelection {
  const normalized = normalizeModelSelection(input);
  return {
    modelId: normalized.modelId ? normalized.modelId : null,
    reasoningEffort: normalized.reasoningEffort
      ? normalized.reasoningEffort
      : null,
  };
}

export function isModelSelectionEmpty(selection: ModelSelection): boolean {
  return selection.modelId === "" && selection.reasoningEffort === "";
}

/**
 * 选项整形：会话下发的列表 + 已保存值。已保存的不在列表里就顶一条
 * “已保存”，手动填的值不断档；断开连接（options 为空）时只剩已保存那条。
 */
export function buildModelOptions(
  options: AcpSessionModelOptions | null | undefined,
  savedModelId: string,
): AcpSessionOption[] {
  const fromSession = options?.models ?? [];
  if (
    savedModelId.trim() &&
    !fromSession.some((option) => option.value === savedModelId)
  ) {
    return [
      { value: savedModelId, name: `${savedModelId}（已保存）` },
      ...fromSession,
    ];
  }
  return fromSession;
}

export function buildReasoningOptions(
  options: AcpSessionModelOptions | null | undefined,
  savedEffort: string,
): AcpSessionOption[] {
  const fromSession = options?.reasoningEfforts ?? [];
  if (
    savedEffort.trim() &&
    !fromSession.some((option) => option.value === savedEffort)
  ) {
    return [
      { value: savedEffort, name: `${savedEffort}（已保存）` },
      ...fromSession,
    ];
  }
  return fromSession;
}

/**
 * 默认合并：只在“没存”时用会话当前值补（模型再退到列表首个）。
 * 已存的值永远不动。连通性由调用方自己先判（discovery 的 connected、
 * optionSource 非空），这里只认 options 有没有。
 */
export function mergeModelDefaults(
  saved: ModelSelection,
  options: AcpSessionModelOptions | null | undefined,
): Partial<ModelSelection> {
  if (!options) return {};

  const patch: Partial<ModelSelection> = {};
  const models = options.models.map((option) => option.value);

  if (!saved.modelId.trim()) {
    const fallback = options.currentModelId?.trim() || models[0] || "";
    if (fallback) patch.modelId = fallback;
  }

  if (!saved.reasoningEffort.trim()) {
    const fallback = options.currentReasoningEffort?.trim();
    if (fallback) patch.reasoningEffort = fallback;
  }

  return patch;
}

/**
 * 下拉显示名：命中列表用列表名，否则回退为空文案。
 * 空文案调用方定（composer 是“Agent 默认”，workshop 是“默认”），
 * 文案差异保留，逻辑统一。
 */
export function selectedOptionLabel(
  options: AcpSessionOption[],
  value: string,
  emptyLabel: string,
): string {
  return (
    options.find((option) => option.value === value)?.name ??
    (value.trim() ? value : emptyLabel)
  );
}

/**
 * 参数化 Agent（cursor）的配置维度归类。对照 Cursor 原生五维度：
 * Agent 模式 / Model / Effort / Context / Fast 开关。
 *
 * 匹配规则只认 agent 下发的东西（category/id/name），缺席的维度就是
 * 该模型没下发——渲染为缺席，绝不硬编假选项：
 * - mode：select 且 category==='mode'，或 id/name 含 mode（collab 除外）；
 * - model：select 且 category==='model'，或 id 含独立 model 词；
 * - effort：select 且 id 含 thought/reason/effort，或 category==='thought_level'；
 * - context：select 且 category==='context'，或 id/name 含 context/ctx；
 * - fastToggle：boolean 且 id 含 fast（category 不限）→ 输入栏可见开关；
 * - fastSelect：select 且 id 含 fast → 进「更多设置」。
 * 展示顺序固定 mode0/model1/effort2/context3；同维度只取首个命中，
 * 其余与未归类的一起进 others（暂不渲染，不断言）。
 */
export type CursorConfigDimensions = {
  mode?: SessionConfigOption;
  model?: SessionConfigOption;
  effort?: SessionConfigOption;
  context?: SessionConfigOption;
  fastToggle?: SessionConfigOption;
  fastSelect?: SessionConfigOption;
  others: SessionConfigOption[];
};

type AcpConfigOptionInput = Parameters<typeof splitConfigOptions>[0][number];

function textOf(value: string | null | undefined): string {
  return value?.trim().toLowerCase() ?? "";
}

function containsWord(haystack: string, word: string): boolean {
  return haystack
    .split(/[^a-z0-9]+/)
    .some((token) => token === word);
}

function inferCategory(option: SessionConfigOption): string | undefined {
  const explicit = option.category?.trim();
  if (explicit) return explicit;
  const idLower = textOf(option.id);
  const nameLower = textOf(option.name);
  const combined = `${idLower} ${nameLower}`;
  if (containsWord(combined, "mode") && !combined.includes("collab")) {
    return "mode";
  }
  if (containsWord(idLower, "model")) {
    return "model";
  }
  if (
    idLower.includes("think") ||
    idLower.includes("thought") ||
    idLower.includes("reason") ||
    idLower.includes("effort")
  ) {
    return "thought_level";
  }
  if (
    combined.includes("context") ||
    /(^|[^a-z])ctx([^a-z]|$)/.test(combined)
  ) {
    return "context";
  }
  return undefined;
}

function toAcpConfigOption(option: SessionConfigOption): AcpConfigOptionInput {
  const category = inferCategory(option);
  if (option.kind.kind === "select") {
    return {
      configId: option.id,
      name: option.name,
      ...(option.description ? { description: option.description } : {}),
      ...(category ? { category } : {}),
      type: "select",
      ...(option.kind.current != null ? { currentValue: option.kind.current } : {}),
      options: option.kind.options.map((item) => ({
        value: item.value,
        name: item.name,
        ...(item.description ? { description: item.description } : {}),
      })),
    };
  }
  if (option.kind.kind === "boolean") {
    return {
      configId: option.id,
      name: option.name,
      ...(option.description ? { description: option.description } : {}),
      ...(category ? { category } : {}),
      type: "boolean",
      currentValue: option.kind.current,
    };
  }
  return {
    configId: option.id,
    name: option.name,
    ...(option.description ? { description: option.description } : {}),
    ...(category ? { category } : {}),
    type: option.kind.kind,
  };
}

export function classifyCursorDimensions(
  options: readonly SessionConfigOption[] | null | undefined,
): CursorConfigDimensions {
  const result: CursorConfigDimensions = { others: [] };
  if (!options || options.length === 0) return result;

  const sourceByMapped = new Map<AcpConfigOptionInput, SessionConfigOption>();
  const mapped = options.map((option) => {
    const acp = toAcpConfigOption(option);
    sourceByMapped.set(acp, option);
    return acp;
  });

  const { primary, secondary, fastToggle } = splitConfigOptions(mapped);
  const used = new Set<SessionConfigOption>();

  for (const item of primary) {
    const source = sourceByMapped.get(item);
    if (!source) continue;
    const rank = rankPrimary(item);
    if (rank === 0 && !result.mode) {
      result.mode = source;
      used.add(source);
    } else if (rank === 1 && !result.model) {
      result.model = source;
      used.add(source);
    } else if (rank === 2 && !result.effort) {
      result.effort = source;
      used.add(source);
    } else if (rank === 3 && !result.context) {
      result.context = source;
      used.add(source);
    }
  }

  if (fastToggle) {
    const source = sourceByMapped.get(fastToggle);
    if (source) {
      result.fastToggle = source;
      used.add(source);
    }
  }

  for (const item of secondary) {
    if (item.type !== "select") continue;
    if (!item.configId.toLowerCase().includes("fast")) continue;
    const source = sourceByMapped.get(item);
    if (source) {
      result.fastSelect = source;
      used.add(source);
      break;
    }
  }

  result.others = options.filter((option) => !used.has(option));
  return result;
}

/** Resolve embedded suffix thinking/fast controls from bracket model variants. */
export function resolveCursorSuffixControls(
  options: readonly SessionConfigOption[] | null | undefined,
): {
  suffixThinking: ModelThinkingControl | null;
  suffixFast: SuffixFastState | null;
} {
  if (!options || options.length === 0) {
    return { suffixThinking: null, suffixFast: null };
  }
  const { primary } = splitConfigOptions(options.map(toAcpConfigOption));
  return {
    suffixThinking: selectModelThinkingControl(primary),
    suffixFast: selectSuffixFastState(primary),
  };
}

/** Resolve an exact advertised variant value for a suffix patch, or null if unlisted. */
export function resolveListedSuffixVariant(
  modelOption: SessionConfigOption,
  patch: { key: string; value: string },
): string | null {
  const mapped = toAcpConfigOption(modelOption);
  if (typeof mapped.currentValue !== "string") return null;
  const parsed = parseModelVariant(mapped.currentValue);
  if (!parsed.base) return null;
  return findListedVariantId(listedModelOptionValues(mapped), parsed, patch);
}

/**
 * listed 门槛：只下发 agent advertised 的原值。select 的 value 必须在
 * options 里，boolean 的 "true"/"false" 永远可发。未命中一律不发——
 * 拼未 listed 值会被拒收（`Invalid params`），这是之前连接即报错的根因。
 */
export function isListedConfigValue(
  option: SessionConfigOption,
  value: string,
): boolean {
  if (option.kind.kind === "boolean") {
    const normalized = value.trim().toLowerCase();
    return normalized === "true" || normalized === "false";
  }
  if (option.kind.kind === "select") {
    return option.kind.options.some((item) => item.value === value);
  }
  return false;
}

/** select 维度当前值（缺席即 ""，表示不动、沿用 agent 默认）。 */
export function currentSelectValue(option: SessionConfigOption): string {
  if (option.kind.kind !== "select") return "";
  return option.kind.current?.trim() ?? "";
}

/** boolean 维度当前值（缺席即 false）。 */
export function currentBooleanValue(option: SessionConfigOption): boolean {
  return option.kind.kind === "boolean" && option.kind.current;
}

/**
 * 乐观写：把某一维度的 current 换成新值（仅改内存快照，不碰列表）。
 * 下发前先让 UI 落定，失败靠失效重拉自愈。
 */
export function withCurrentOption(
  options: AcpSessionModelOptions,
  configId: string,
  value: string,
): AcpSessionModelOptions {
  return {
    ...options,
    extraOptions: (options.extraOptions ?? []).map((option) => {
      if (option.id !== configId) return option;
      if (option.kind.kind === "select") {
        return {
          ...option,
          kind: { ...option.kind, current: value },
        };
      }
      if (option.kind.kind === "boolean") {
        return {
          ...option,
          kind: {
            ...option.kind,
            current: value.trim().toLowerCase() === "true",
          },
        };
      }
      return option;
    }),
  };
}
