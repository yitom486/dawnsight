import { useState, type ReactNode } from "react";
import { Button } from "@dawnsight/ui/button";
import { NativeSelect, NativeSelectOption } from "@dawnsight/ui/native-select";
import { relations, recapClaims } from "../depth";
import type { StoryClaim, StoryEntity } from "../types";

type ListProps = {
  claims: StoryClaim[];
  render: (items: StoryClaim[], empty: string) => ReactNode;
};

export function Pages<T>({
  items,
  children,
}: {
  items: T[];
  children: (item: T) => ReactNode;
}) {
  const [limit, setLimit] = useState(30);
  return (
    <>
      {items.slice(0, limit).map(children)}
      {items.length > limit && (
        <Button
          variant="outline"
          size="sm"
          onClick={() => setLimit(limit + 30)}
        >
          显示更多（剩余 {items.length - limit}）
        </Button>
      )}
    </>
  );
}

export function RelationHistory({ claims, render }: ListProps) {
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});
  if (!claims.length)
    return render(
      [],
      "当前范围内暂无关系。人物名单来自角色资料，关系需要台词等证据。",
    );
  return (
    <div className="space-y-3">
      <Pages items={relations(claims)}>
        {({ items, lead, id, uncertain }) => {
          const open = expanded[id] ?? uncertain;
          return (
            <div key={id} className="space-y-1">
              {items.length > 1 && (
                <Button
                  variant="ghost"
                  size="sm"
                  aria-expanded={open}
                  onClick={() => setExpanded({ ...expanded, [id]: !open })}
                >
                  {open ? "收起" : "展开"}关系历程 · {items.length} 条
                </Button>
              )}
              {uncertain && (
                <p className="text-xs text-muted-foreground">
                  同一时刻有不同说法，请核对原句。
                </p>
              )}
              {render(open ? items : [lead], "")}
            </div>
          );
        }}
      </Pages>
    </div>
  );
}

export function StoryRecap({
  claims,
  entities,
  render,
}: ListProps & { entities: StoryEntity[] }) {
  const [person, setPerson] = useState("");
  const [season, setSeason] = useState("");
  const [episode, setEpisode] = useState("");
  const [open, setOpen] = useState("");
  const actors = entities.filter((e) => e.kind === "character");
  const actor = actors.find((e) => String(e.id) === person);
  const records = person && !actor ? [] : recapClaims(claims, actor);
  const seasons = [...new Set(records.map((c) => c.revealedSeason))];
  const selected = records.filter(
    (c) => !season || String(c.revealedSeason) === season,
  );
  const episodes = [...new Set(selected.map((c) => c.revealedEpisode))];
  const groups = new Map<string, StoryClaim[]>();
  for (const c of selected) {
    if (episode && String(c.revealedEpisode) !== episode) continue;
    const label =
      "第 " + c.revealedSeason + " 季 · 第 " + c.revealedEpisode + " 集";
    const items = groups.get(label) ?? [];
    items.push(c);
    groups.set(label, items);
  }
  return (
    <div className="space-y-2 text-xs">
      <p className="text-muted-foreground">
        按揭晓顺序回顾有证据的记录，人物筛选包含关系和知情记录。仅使用本地档案。
      </p>
      <div className="grid grid-cols-3 gap-1">
        <NativeSelect
          size="sm"
          className="w-full"
          aria-label="回顾人物"
          value={person}
          onChange={(e) => {
            setPerson(e.target.value);
            setSeason("");
            setEpisode("");
          }}
        >
          <NativeSelectOption value="">全部人物</NativeSelectOption>
          {actors.map((e) => (
            <NativeSelectOption key={e.id} value={e.id}>
              {e.displayName}
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <NativeSelect
          size="sm"
          className="w-full"
          aria-label="回顾季"
          value={season}
          onChange={(e) => {
            setSeason(e.target.value);
            setEpisode("");
          }}
        >
          <NativeSelectOption value="">全部季</NativeSelectOption>
          {seasons.map((n) => (
            <NativeSelectOption key={n} value={n}>
              第 {n} 季
            </NativeSelectOption>
          ))}
        </NativeSelect>
        <NativeSelect
          size="sm"
          className="w-full"
          aria-label="回顾集"
          value={episode}
          onChange={(e) => setEpisode(e.target.value)}
        >
          <NativeSelectOption value="">全部集</NativeSelectOption>
          {episodes.map((n) => (
            <NativeSelectOption key={n} value={n}>
              第 {n} 集
            </NativeSelectOption>
          ))}
        </NativeSelect>
      </div>
      {!groups.size && <p>当前范围内没有可核对的剧情记录。</p>}
      <Pages items={Array.from(groups)}>
        {([label, items]) => {
          const expanded = label === open;
          return (
            <section key={label} className="space-y-2 rounded-md border p-2">
              <Button
                size="sm"
                variant="ghost"
                aria-expanded={expanded}
                onClick={() => setOpen(expanded ? "" : label)}
              >
                {label} · {expanded ? "收起" : "核对"} {items.length} 条
              </Button>
              {expanded
                ? render(items, "")
                : items.slice(0, 3).map((c) => (
                    <p key={c.id}>
                      <span className="text-muted-foreground">
                        {c.userLocked && c.status === "confirmed"
                          ? "已确认"
                          : c.epistemic === "inferred"
                            ? "推断"
                            : "记录"}{" "}
                        ·{" "}
                      </span>
                      {c.summary}
                    </p>
                  ))}
            </section>
          );
        }}
      </Pages>
    </div>
  );
}
