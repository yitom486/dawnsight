import { useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  Lock,
  Pencil,
  Trash2,
} from "lucide-react";

import { Badge } from "@dawnsight/ui/badge";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { Textarea } from "@dawnsight/ui/textarea";

import type { StoryClaim, StoryEntity, StoryEntityKind } from "../types";
import { formatEpisodeMoment, StoryEvidenceRow } from "./StoryEvidenceRow";

const ENTITY_KIND_LABEL: Record<string, string> = {
  character: "人物",
  org: "组织",
  place: "地点",
  item: "物品",
  concept: "概念",
};

const ENTITY_KIND_OPTIONS: readonly {
  value: StoryEntityKind;
  label: string;
}[] = [
  { value: "character", label: "人物" },
  { value: "org", label: "组织" },
  { value: "place", label: "地点" },
  { value: "item", label: "物品" },
  { value: "concept", label: "概念" },
];

type StoryEntityCardProps = {
  entity: StoryEntity;
  claims: StoryClaim[];
  currentSeason: number;
  currentEpisode: number;
  busy: boolean;
  readOnly?: boolean;
  onUpdate: (input: {
    entityId: number;
    displayName: string;
    kind: StoryEntityKind;
    summary: string | null;
  }) => Promise<void>;
  onAlias?: (alias: string, remove: boolean) => void;
  onDelete: (entityId: number) => Promise<void>;
};

export function StoryEntityCard({
  entity,
  claims,
  currentSeason,
  currentEpisode,
  busy,
  readOnly,
  onUpdate,
  onAlias,
  onDelete,
}: StoryEntityCardProps) {
  const [alias, setAlias] = useState("");
  const [expanded, setExpanded] = useState(false);
  const [editing, setEditing] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [displayName, setDisplayName] = useState(entity.displayName);
  const [kind, setKind] = useState<StoryEntityKind>(
    (ENTITY_KIND_OPTIONS.some((opt) => opt.value === entity.kind)
      ? entity.kind
      : "character") as StoryEntityKind,
  );
  const [summary, setSummary] = useState(entity.summary ?? "");

  const entityNames = new Set(
    [entity.displayName, ...entity.aliases]
      .map((value) => value.trim().toLowerCase())
      .filter((value) => value.length > 0),
  );
  const knowledge = expanded ? claims.flatMap((claim) =>
    (claim.knownBy ?? []).filter((item) => item.entityId === entity.id)
      .map((item) => ({ ...item, title: claim.title })),
  ).sort((a, b) => a.season - b.season || a.episode - b.episode || a.knownByMs - b.knownByMs) : [];
  const relatedClaims = claims.filter((claim) => {
    const canonical = entity.displayName.trim().toLowerCase();
    return [claim.subjectName, claim.objectName].some(name=>name?.trim().toLowerCase()===canonical);
  });
  const relationClaims = relatedClaims.filter((c) => c.kind === "relation");
  const milestoneClaims = relatedClaims.filter((c) => c.kind !== "relation" && c.sourceAgent !== "alias-proposal");

  const openEdit = () => {
    setDisplayName(entity.displayName);
    setKind(
      (ENTITY_KIND_OPTIONS.some((opt) => opt.value === entity.kind)
        ? entity.kind
        : "character") as StoryEntityKind,
    );
    setSummary(entity.summary ?? "");
    setConfirmingDelete(false);
    setExpanded(true);
    setEditing(true);
  };

  const handleSave = () => {
    if (!displayName.trim()) return;
    void onUpdate({
      entityId: entity.id,
      displayName: displayName.trim(),
      kind,
      summary: summary.trim() ? summary.trim() : null,
    }).then(() => setEditing(false));
  };

  const firstSeenText =
    entity.firstSeenEpisode != null
      ? formatEpisodeMoment(
          entity.firstSeenSeason ?? 1,
          entity.firstSeenEpisode,
          entity.firstSeenMs ?? 0,
        )
      : null;

  return (
    <article className="rounded-lg border border-border bg-card/70 text-xs">
      <div className="flex items-start gap-2 p-2.5">
        <Button
          type="button"
          size="sm"
          variant="ghost"
          aria-expanded={expanded}
          aria-label={`展开或收起 ${entity.displayName} 档案`}
          className="mt-0.5 size-5 shrink-0 p-0 text-muted-foreground"
          onClick={() => setExpanded((prev) => !prev)}
        >
          {expanded ? (
            <ChevronDown className="size-3.5" />
          ) : (
            <ChevronRight className="size-3.5" />
          )}
        </Button>

        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center justify-between gap-1.5">
            <button
              type="button"
              onClick={() => setExpanded((prev) => !prev)}
              className="truncate text-left text-xs font-semibold text-foreground hover:text-primary"
            >
              {entity.displayName}
            </button>
            <div className="flex flex-wrap items-center gap-1">
              <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
                {ENTITY_KIND_LABEL[entity.kind] ?? entity.kind}
              </Badge>
              {entity.userLocked ? (
                <Badge
                  variant="outline"
                  className="gap-0.5 border-primary/40 bg-primary/10 px-1.5 py-0 text-[10px] text-primary"
                  title="已由你手动修正并锁定，AI 后续不会覆盖"
                >
                  <Lock className="size-2.5" />
                  已锁定
                </Badge>
              ) : null}
              {relatedClaims.length > 0 ? (
                <span className="text-[10px] text-muted-foreground">
                  {relatedClaims.length} 条记录
                </span>
              ) : null}
            </div>
          </div>

          {entity.aliases.length > 0 ? (
            <p className="truncate text-[11px] text-muted-foreground">
              别名：{entity.aliases.join("、")}
            </p>
          ) : null}

          {firstSeenText ? (
            <p className="text-[10px] text-muted-foreground">
              首次出现：{firstSeenText}
            </p>
          ) : null}

          {!expanded && entity.summary ? (
            <p className="line-clamp-2 text-[11px] leading-relaxed text-muted-foreground">
              {entity.summary}
            </p>
          ) : null}
        </div>
      </div>

      {expanded ? (
        <div className="space-y-2.5 border-t border-border/70 px-3 py-2.5">
          {editing ? (
            <div className="space-y-2">
              <div className="flex items-center justify-between gap-2">
                <span className="font-medium text-foreground">
                  编辑档案（保存后锁定）
                </span>
                <select
                  value={kind}
                  onChange={(e) => setKind(e.target.value as StoryEntityKind)}
                  aria-label="档案实体类型"
                  className="h-7 rounded-md border border-input bg-background px-2 text-xs text-foreground"
                >
                  {ENTITY_KIND_OPTIONS.map((opt) => (
                    <option
                      key={opt.value}
                      value={opt.value}
                      className="bg-popover text-popover-foreground"
                    >
                      {opt.label}
                    </option>
                  ))}
                </select>
              </div>
              <Input
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
                placeholder="名称"
                aria-label="档案实体名称"
                className="h-7 text-xs"
              />
              <Textarea
                value={summary}
                onChange={(e) => setSummary(e.target.value)}
                rows={3}
                placeholder="简介（仅填写当前进度已知的信息，避免提前剧透）"
                aria-label="档案实体简介"
                className="min-h-16 text-xs"
              />
              <div className="flex justify-end gap-1.5">
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  className="h-7 px-2 text-xs"
                  onClick={() => setEditing(false)}
                >
                  取消
                </Button>
                <Button
                  type="button"
                  size="sm"
                  disabled={busy || !displayName.trim()}
                  className="h-7 px-2.5 text-xs"
                  onClick={handleSave}
                >
                  保存并锁定
                </Button>
              </div>
            </div>
          ) : (
            <>
              <div className="space-y-1">
                <p className="text-[11px] font-medium text-foreground">简介</p>
                <p className="whitespace-pre-wrap leading-relaxed text-muted-foreground">
                  {entity.summary ?? "暂无简介（AI 在后续分析中会自动补充）。"}
                </p>
              </div>

              {entity.kind === "character" && onAlias && !readOnly && (
                <div className="space-y-1.5">
                  <p className="font-medium">确认别名</p>
                  {relatedClaims.filter(c => c.sourceAgent === "alias-proposal" && c.status === "active" &&
                    c.subjectName === entity.displayName && c.predicate && !entityNames.has(c.predicate.toLowerCase()))
                    .map(c => (
                      <div key={c.id} className="rounded bg-muted p-2 text-muted-foreground">
                        <Button size="sm" variant="link" className="h-auto px-0 text-xs" disabled={busy}
                          onClick={() => setAlias(c.predicate ?? "")}>候选 · {c.predicate}</Button>
                        <p>{formatEpisodeMoment(c.revealedSeason, c.revealedEpisode, c.revealedMs)}</p>
                        {c.evidence.map((ev, i) => <p key={i}>{ev.quote}</p>)}
                      </div>
                    ))}
                  <div className="flex gap-1">
                    <Input aria-label="人物别名" className="h-7 min-w-0 text-xs" maxLength={120}
                      value={alias} placeholder="姓名、昵称或外文名" onChange={e => setAlias(e.target.value)} />
                    <Button size="sm" disabled={busy || !alias.trim()} onClick={() => onAlias(alias.trim(), false)}>确认别名</Button>
                  </div>
                  <p className="text-[11px] text-muted-foreground">从当前播放位置起用于关联。填写已手动确认的别名可撤销。</p>
                  {entity.aliases.some(a => a.toLowerCase() === alias.trim().toLowerCase()) && (
                    <Button size="sm" variant="outline" disabled={busy} onClick={() => onAlias(alias.trim(), true)}>撤销手动别名</Button>
                  )}
                </div>
              )}
              {knowledge.length > 0 && (
                <div className="space-y-1">
                  <p className="text-[11px] font-medium">已知事实 · 手动标记</p>
                  {knowledge.map((item) => (
                    <div key={item.id} className="rounded bg-muted/40 px-2 py-1 text-[11px]">
                      <p>{item.title}</p>
                      <p className="text-muted-foreground">
                        至 {formatEpisodeMoment(item.season, item.episode, item.knownByMs, true)} 已知
                      </p>
                      <p className="break-words">“{item.quote}”</p>
                    </div>
                  ))}
                </div>
              )}

              {relationClaims.length > 0 ? (
                <div className="space-y-1">
                  <p className="text-[11px] font-medium text-foreground">
                    相关人物与关系
                  </p>
                  <ul className="space-y-1">
                    {relationClaims.map((rel) => {
                      const other =
                        rel.subjectName === entity.displayName
                          ? rel.objectName
                          : rel.subjectName;
                      return (
                        <li
                          key={rel.id}
                          className="flex flex-wrap items-center justify-between gap-1 rounded bg-muted/40 px-2 py-1 text-[11px]"
                        >
                          <span className="font-medium text-foreground">
                            {other ?? rel.title}
                          </span>
                          <span className="text-muted-foreground">
                            {rel.predicate ?? rel.summary}
                          </span>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ) : null}

              {milestoneClaims.length > 0 ? (
                <div className="space-y-1.5">
                  <p className="text-[11px] font-medium text-foreground">
                    关键经历
                  </p>
                  <ul className="space-y-1.5">
                    {milestoneClaims.map((claim) => {
                      const primaryEvidence = claim.evidence[0];
                      return (
                        <li
                          key={claim.id}
                          className="space-y-0.5 rounded bg-muted/30 px-2 py-1.5"
                        >
                          <div className="flex items-center justify-between gap-2">
                            <span className="font-medium text-foreground">
                              {claim.title}
                            </span>
                            {!primaryEvidence ? (
                              <span className="shrink-0 text-[10px] text-muted-foreground">
                                {formatEpisodeMoment(
                                  claim.revealedSeason,
                                  claim.revealedEpisode,
                                  claim.revealedMs,
                                )}
                              </span>
                            ) : null}
                          </div>
                          {primaryEvidence ? (
                            <StoryEvidenceRow
                              readOnly={readOnly}
                              evidence={primaryEvidence}
                              currentSeason={currentSeason}
                              currentEpisode={currentEpisode}
                              compact
                            />
                          ) : null}
                          <p className="text-[11px] text-muted-foreground">
                            {claim.summary}
                          </p>
                        </li>
                      );
                    })}
                  </ul>
                </div>
              ) : null}

              <div className="flex flex-wrap items-center justify-end gap-1 pt-1">
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
                  onClick={openEdit}
                >
                  <Pencil className="size-3" />
                  编辑
                </Button>
                {confirmingDelete ? (
                  <span className="inline-flex items-center gap-1 rounded border border-destructive/40 bg-destructive/5 px-1.5 py-0.5 text-[11px]">
                    <span className="text-destructive">确认删除档案及关联的获知标记？</span>
                    <Button
                      type="button"
                      size="sm"
                      variant="destructive"
                      disabled={busy}
                      className="h-5 px-1.5 text-[10px]"
                      onClick={() => {
                        void onDelete(entity.id).then(() =>
                          setConfirmingDelete(false),
                        );
                      }}
                    >
                      删除
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      disabled={busy}
                      className="h-5 px-1 text-[10px]"
                      onClick={() => setConfirmingDelete(false)}
                    >
                      取消
                    </Button>
                  </span>
                ) : (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    aria-label={`删除档案 ${entity.displayName}`}
                    className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-destructive"
                    onClick={() => setConfirmingDelete(true)}
                  >
                    <Trash2 className="size-3" />
                    删除
                  </Button>
                )}
              </div>
            </>
          )}
        </div>
      ) : null}
    </article>
  );
}
