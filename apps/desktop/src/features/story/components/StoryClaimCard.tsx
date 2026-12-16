import { useState } from "react";
import {
  ArrowRight,
  Check,
  Lock,
  Pencil,
  Trash2,
} from "lucide-react";

import { Badge } from "@dawnsight/ui/badge";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { Textarea } from "@dawnsight/ui/textarea";
import { cn } from "@dawnsight/ui/utils";

import { CharacterKnowledge, type ReplayScope } from "./CharacterKnowledge";
import type { StoryClaim, StoryClaimStatus, StoryEntity } from "../types";
import { formatEpisodeMoment, StoryEvidenceRow } from "./StoryEvidenceRow";

const CLAIM_KIND_LABEL: Record<string, string> = {
  event: "事件",
  relation: "关系",
  fact: "事实",
  foreshadow: "伏笔",
  reveal: "揭晓",
};

const CLAIM_STATUS_LABEL: Record<string, string> = {
  active: "进行中",
  confirmed: "已确认",
  disputed: "有争议",
  resolved: "已回收",
  superseded: "已更新",
};

const CLAIM_STATUS_OPTIONS: readonly {
  value: StoryClaimStatus;
  label: string;
}[] = [
  { value: "active", label: "进行中" },
  { value: "confirmed", label: "已确认" },
  { value: "resolved", label: "已回收 / 已揭晓" },
  { value: "disputed", label: "有争议" },
  { value: "superseded", label: "已过时 / 被替代" },
];

type StoryClaimCardProps = {
  claim: StoryClaim;
  actors: StoryEntity[];
  seriesStableId: string;
  currentSeason: number;
  currentEpisode: number;
  busy: boolean;
  readOnly?: boolean;
  replayScope?: ReplayScope;
  onUpdate: (input: {
    claimId: number;
    title: string;
    summary: string;
    status: StoryClaimStatus;
    predicate: string | null;
  }) => Promise<void>;
  onDelete: (claimId: number) => Promise<void>;
};

export function StoryClaimCard({
  claim,
  actors,
  seriesStableId,
  currentSeason,
  currentEpisode,
  busy,
  readOnly,
  replayScope,
  onUpdate,
  onDelete,
}: StoryClaimCardProps) {
  const [editing, setEditing] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const [title, setTitle] = useState(claim.title);
  const [summary, setSummary] = useState(claim.summary);
  const [predicate, setPredicate] = useState(claim.predicate ?? "");
  const [status, setStatus] = useState<StoryClaimStatus>(
    (CLAIM_STATUS_OPTIONS.some((item) => item.value === claim.status)
      ? claim.status
      : "active") as StoryClaimStatus,
  );

  const openEdit = () => {
    setTitle(claim.title);
    setSummary(claim.summary);
    setPredicate(claim.predicate ?? "");
    setStatus(
      (CLAIM_STATUS_OPTIONS.some((item) => item.value === claim.status)
        ? claim.status
        : "active") as StoryClaimStatus,
    );
    setConfirmingDelete(false);
    setEditing(true);
  };

  const handleSave = () => {
    if (!title.trim() || !summary.trim()) return;
    void onUpdate({
      claimId: claim.id,
      title: title.trim(),
      summary: summary.trim(),
      status,
      predicate: predicate.trim() ? predicate.trim() : null,
    }).then(() => {
      setEditing(false);
    });
  };

  const handleQuickStatus = (nextStatus: StoryClaimStatus) => {
    void onUpdate({
      claimId: claim.id,
      title: claim.title,
      summary: claim.summary,
      status: nextStatus,
      predicate: claim.predicate,
    });
  };

  if (editing) {
    return (
      <article className="space-y-2 rounded-lg border border-primary/40 bg-card p-2.5 text-xs">
        <div className="flex items-center justify-between gap-2">
          <span className="font-medium text-foreground">修正剧情记忆（保存后锁定）</span>
          <span className="text-[11px] text-muted-foreground">
            AI 后续不会覆盖你的修正
          </span>
        </div>
        <Input
          value={title}
          onChange={(e) => setTitle(e.target.value)}
          placeholder="标题"
          aria-label="剧情记忆标题"
          className="h-7 text-xs"
        />
        {claim.kind === "relation" ? (
          <Input
            value={predicate}
            onChange={(e) => setPredicate(e.target.value)}
            placeholder="关系描述（如：父子、互相怀疑、盟友）"
            aria-label="人物关系谓词"
            className="h-7 text-xs"
          />
        ) : null}
        <Textarea
          value={summary}
          onChange={(e) => setSummary(e.target.value)}
          rows={3}
          placeholder="剧情内容摘要"
          aria-label="剧情记忆摘要"
          className="min-h-16 text-xs"
        />
        <div className="flex flex-wrap items-center justify-between gap-2">
          <select
            value={status}
            onChange={(e) => setStatus(e.target.value as StoryClaimStatus)}
            aria-label="剧情记忆状态"
            className="h-7 rounded-md border border-input bg-background px-2 text-xs text-foreground"
          >
            {CLAIM_STATUS_OPTIONS.map((opt) => (
              <option
                key={opt.value}
                value={opt.value}
                className="bg-popover text-popover-foreground"
              >
                {opt.label}
              </option>
            ))}
          </select>
          <div className="flex items-center gap-1.5">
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
              disabled={busy || !title.trim() || !summary.trim()}
              className="h-7 px-2.5 text-xs"
              onClick={handleSave}
            >
              保存并锁定
            </Button>
          </div>
        </div>
      </article>
    );
  }

  const isInferred = claim.epistemic === "inferred";
  const unverified = isInferred && !claim.userLocked && claim.status === "confirmed";
  const isForeshadowOpen =
    claim.kind === "foreshadow" &&
    claim.status !== "resolved" &&
    claim.status !== "superseded";

  return (
    <article className="space-y-1.5 rounded-lg border border-border bg-card/70 p-2.5 text-xs transition-colors hover:border-border/80">
      <div className="flex items-start justify-between gap-2">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex flex-wrap items-center gap-1">
            <Badge variant="secondary" className="px-1.5 py-0 text-[10px]">
              {CLAIM_KIND_LABEL[claim.kind] ?? claim.kind}
            </Badge>
            <Badge
              variant="outline"
              className={cn(
                "px-1.5 py-0 text-[10px]",
                claim.status === "confirmed" && !unverified &&
                  "border-transparent bg-success/15 text-foreground dark:text-success",
                claim.status === "resolved" &&
                  "border-transparent bg-primary/15 text-primary",
                claim.status === "disputed" &&
                  "border-destructive/40 text-destructive",
              )}
            >
              {unverified ? "待核实" : CLAIM_STATUS_LABEL[claim.status] ?? claim.status}
            </Badge>
            {isInferred && !claim.userLocked ? (
              <Badge
                variant="outline"
                className="border-border px-1.5 py-0 text-[10px] text-muted-foreground"
              >
                AI 推断
              </Badge>
            ) : null}
            {claim.userLocked ? (
              <Badge
                variant="outline"
                className="gap-0.5 border-primary/40 bg-primary/10 px-1.5 py-0 text-[10px] text-primary"
                title="已由你手动确认或修正，AI 后续不会覆盖"
              >
                <Lock className="size-2.5" />
                已锁定
              </Badge>
            ) : null}
          </div>

          {claim.kind === "relation" &&
          (claim.subjectName || claim.objectName) ? (
            <div className="flex flex-wrap items-center gap-1 text-[11px] font-medium text-foreground">
              <span>{claim.subjectName ?? "未知"}</span>
              <ArrowRight className="size-3 text-muted-foreground" />
              <span className="rounded bg-accent px-1.5 py-0.5 text-[10px] text-accent-foreground">
                {claim.predicate ?? claim.title}
              </span>
              {claim.objectName ? (
                <>
                  <ArrowRight className="size-3 text-muted-foreground" />
                  <span>{claim.objectName}</span>
                </>
              ) : null}
            </div>
          ) : (
            <p className="font-medium text-foreground">{claim.title}</p>
          )}
        </div>

      </div>

      <div className="flex flex-wrap gap-x-3 gap-y-0.5 text-[10px] text-muted-foreground">
        {claim.occurred ? (
          <span>
            发生于 {formatEpisodeMoment(
              claim.occurred.season,
              claim.occurred.episode,
              claim.occurred.positionMs,
            )}
          </span>
        ) : null}
        <span>
          揭晓于 {formatEpisodeMoment(
            claim.revealedSeason,
            claim.revealedEpisode,
            claim.revealedMs,
          )}
        </span>
      </div>

      <p className="whitespace-pre-wrap leading-relaxed text-muted-foreground">
        {claim.summary}
      </p>

      {claim.evidence.length > 0 ? (
        <div className="space-y-1 border-t border-border/60 pt-1.5">
          {claim.evidence.map((ev, idx) => (
            <StoryEvidenceRow
              key={`${claim.id}-ev-${idx}-${ev.season}-${ev.episode}-${ev.startMs}`}
              readOnly={readOnly}
              evidence={ev}
              currentSeason={currentSeason}
              currentEpisode={currentEpisode}
            />
          ))}
        </div>
      ) : null}

      <CharacterKnowledge
        key={JSON.stringify([claim.id, claim.title, claim.summary, claim.predicate])}
        claim={claim} actors={actors} seriesStableId={seriesStableId}
        readOnly={readOnly} busy={busy} replayScope={replayScope}
      />

      <div className="flex flex-wrap items-center justify-end gap-1 pt-0.5">
        {isForeshadowOpen ? (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
            onClick={() => handleQuickStatus("resolved")}
          >
            <Check className="size-3" />
            标为已回收
          </Button>
        ) : !claim.userLocked || claim.status !== "confirmed" ? (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-foreground"
            onClick={() => handleQuickStatus("confirmed")}
          >
            <Check className="size-3" />
            确认
          </Button>
        ) : null}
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
            <span className="text-destructive">{claim.knownBy?.length ? "同时删除角色获知标记？" : "确认删除？"}</span>
            <Button
              type="button"
              size="sm"
              variant="destructive"
              disabled={busy}
              className="h-5 px-1.5 text-[10px]"
              onClick={() => {
                void onDelete(claim.id).then(() => setConfirmingDelete(false));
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
            aria-label={`删除剧情记忆 ${claim.title}`}
            className="h-6 gap-1 px-1.5 text-[11px] text-muted-foreground hover:text-destructive"
            onClick={() => setConfirmingDelete(true)}
          >
            <Trash2 className="size-3" />
            删除
          </Button>
        )}
      </div>
    </article>
  );
}
