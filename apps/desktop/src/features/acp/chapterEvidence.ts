const MAX_ROWS = 8;
const MAX_JSON_CHARS = 20_000;

export type ChapterEvidenceRow = {
  text: string;
  ref: string;
  startMs: number | null;
  endMs: number | null;
};
export type ChapterEvidence = {
  title: string;
  summary: string;
  rows: ChapterEvidenceRow[];
  uncertainty: string[];
};

function record(value: unknown): Record<string, unknown> | null {
  return value && typeof value === "object" && !Array.isArray(value)
    ? value as Record<string, unknown>
    : null;
}

function clean(value: unknown, max: number): string {
  return typeof value === "string" ? value.trim().slice(0, max) : "";
}

function timeMs(value: string): number {
  return value.split(":").reduce((sum, part) => sum * 60 + Number(part), 0) * 1000;
}

/** Only same-media bare timestamps can be offered as a seek. No model-provided
 * media paths, URLs, HTML, components or actions cross this boundary. */
export function parseEvidenceRange(ref: string): { startMs: number; endMs: number | null } | null {
  const stamp = "(?:[0-9]{1,3}:)?[0-5]?[0-9]:[0-5][0-9]";
  const match = new RegExp(`^\\[(${stamp})\\](?:\\s*[-–—]\\s*\\[(${stamp})\\])?$`).exec(ref);
  if (!match) return null;
  const startMs = timeMs(match[1]);
  const endMs = match[2] ? timeMs(match[2]) : null;
  return endMs === null || endMs >= startMs ? { startMs, endMs } : null;
}

export function parseChapterEvidence(answer: string): ChapterEvidence | null {
  if (answer.length > MAX_JSON_CHARS) return null;
  const source = answer.trim().replace(/^```json\s*([\s\S]*?)\s*```$/i, "$1");
  if (!source.startsWith("{")) return null;
  let data: Record<string, unknown> | null;
  try {
    data = record(JSON.parse(source));
  } catch {
    return null;
  }
  if (!data || (data.version ?? data.contract) !== "chapter_recap.v1") return null;
  const summary = clean(data.summary ?? data.recap ?? data.content ?? data.text, 2500);
  if (!summary) return null;
  const rows = (Array.isArray(data.evidence) ? data.evidence : []).slice(0, MAX_ROWS).flatMap((item) => {
    const row = record(item);
    if (!row) return [];
    const text = clean(row.text ?? row.fact ?? row.quote, 500);
    const ref = clean(row.ref ?? row.reference ?? row.timestamp, 70);
    if (!text) return [];
    const range = parseEvidenceRange(ref);
    return [{ text, ref, startMs: range?.startMs ?? null, endMs: range?.endMs ?? null }];
  });
  // No citable evidence: retain the existing summary rendering.
  if (!rows.length) return null;
  return {
    title: clean(record(data.chapter)?.title, 100) || "章节证据",
    summary,
    rows,
    uncertainty: (Array.isArray(data.uncertainty) ? data.uncertainty : [])
      .slice(0, 4).map((item) => clean(item, 300)).filter(Boolean),
  };
}

function hasControlChar(value: string): boolean {
  for (let i = 0; i < value.length; i += 1) {
    if (value.charCodeAt(i) < 0x20) return true;
  }
  return false;
}

/** Persist only a host-observed local path in the local chat snapshot.
 * Online source URLs might include expiring credentials and stay read-only. */
export function localEvidenceSource(path: string | null | undefined): string | undefined {
  if (!path || path.length > 4096 || hasControlChar(path)) return undefined;
  return /^(?:[a-z]:[\\/]|\\\\|\/(?!\/))/i.test(path) ? path : undefined;
}

export function canSeekEvidence(
  source: string | undefined, currentFile: string | null, durationMs: number, row: ChapterEvidenceRow,
): row is ChapterEvidenceRow & { startMs: number } {
  return Boolean(source && source === currentFile) && Number.isFinite(durationMs) && durationMs > 0
    && row.startMs !== null && Number.isSafeInteger(row.startMs) && row.startMs >= 0 && row.startMs < durationMs
    && (row.endMs === null || (Number.isSafeInteger(row.endMs) && row.endMs >= row.startMs && row.endMs <= durationMs));
}
