/** Counts reported by the provider. Output already includes reasoning. */
export type Spend = {
  requests: number;
  reported: number;
  snapshots: number;
  uncachedInputTokens: number;
  cachedReadTokens: number;
  cachedWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd?: number;
};

export function formatSpend(s?: Spend, compact = false): string {
  if (!s?.reported) return "";
  const fields = [
    s.requests,
    s.reported,
    s.snapshots,
    s.uncachedInputTokens,
    s.cachedReadTokens,
    s.cachedWriteTokens,
    s.outputTokens,
    s.reasoningTokens,
  ];
  if (
    fields.some((n) => !Number.isSafeInteger(n) || n < 0) ||
    s.reported > s.requests ||
    s.snapshots > s.reported ||
    s.reasoningTokens > s.outputTokens
  )
    return "";
  const total =
    s.uncachedInputTokens +
    s.cachedReadTokens +
    s.cachedWriteTokens +
    s.outputTokens;
  if (!Number.isSafeInteger(total)) return "";
  const prefix = [
    s.reported < s.requests && `仅 ${s.reported}/${s.requests} 次有数据`,
    s.snapshots && (s.snapshots === s.reported ? "用量快照" : "含单步快照"),
  ].filter(Boolean);
  const count = (n: number) => n.toLocaleString("zh-CN");
  const tokens = `${count(total)} tokens`;
  const details = compact
    ? []
    : [
        `新输入 ${count(s.uncachedInputTokens)}`,
        s.cachedReadTokens && `缓存读 ${count(s.cachedReadTokens)}`,
        s.cachedWriteTokens && `缓存写 ${count(s.cachedWriteTokens)}`,
        `输出 ${count(s.outputTokens)}` +
          (s.reasoningTokens ? `（含推理 ${count(s.reasoningTokens)}）` : ""),
        !prefix.length &&
          s.costUsd != null &&
          Number.isFinite(s.costUsd) &&
          s.costUsd >= 0 &&
          `模型报告 $${Number(s.costUsd.toPrecision(6))}`,
      ];
  return [...prefix, tokens, ...details].filter(Boolean).join(" · ");
}
