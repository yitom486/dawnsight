import type { StoryClaim, StoryEntity } from "./types";

const key = (name: string | null) => name?.trim().toLowerCase() ?? "";

// Endpoints are resolved by SQLite. Only expand searches through unique names.
export function namesForSearch(entities: StoryEntity[]) {
  const owners = new Map<string, Set<number>>();
  for (const e of entities)
    for (const name of [e.displayName, ...e.aliases]) {
      const ids = owners.get(key(name)) ?? new Set<number>();
      ids.add(e.id);
      owners.set(key(name), ids);
    }
  const aliases = new Map(
    entities
      .filter((e) => owners.get(key(e.displayName))?.size === 1)
      .map((e) => [
        key(e.displayName),
        e.aliases.filter((a) => owners.get(key(a))?.size === 1),
      ]),
  );
  return (name: string | null) => aliases.get(key(name)) ?? [];
}

function byTime(a: StoryClaim, b: StoryClaim) {
  return (
    a.revealedSeason - b.revealedSeason ||
    a.revealedEpisode - b.revealedEpisode ||
    a.revealedMs - b.revealedMs
  );
}
const usable = (c: StoryClaim) =>
  c.status !== "disputed" && c.status !== "superseded";

export function relations(claims: StoryClaim[]) {
  const pairs = new Map<string, StoryClaim[]>();
  for (const c of claims) {
    const a = key(c.subjectName),
      b = key(c.objectName);
    const id = a && b && a !== b ? JSON.stringify([a, b].sort()) : String(c.id);
    const group = pairs.get(id) ?? [];
    group.push(c);
    pairs.set(id, group);
  }
  return Array.from(pairs, ([id, items]) => {
    items.sort((a, b) => byTime(b, a) || b.id - a.id);
    const lead = items.find(usable) ?? items[0]!;
    const concurrent = items.filter((c) => usable(c) && byTime(c, lead) === 0);
    const uncertain =
      new Set(
        concurrent.map((c) =>
          JSON.stringify([c.subjectName, c.predicate, c.objectName, c.summary]),
        ),
      ).size > 1;
    return { id, items, lead, uncertain };
  }).sort((a, b) => byTime(b.lead, a.lead));
}

export function recapClaims(claims: StoryClaim[], person?: StoryEntity) {
  return claims
    .filter(
      (c) =>
        usable(c) &&
        c.sourceAgent !== "alias-proposal" &&
        c.evidence.length > 0 &&
        (!person ||
          [c.subjectName, c.objectName].some(
            (name) => key(name) === key(person.displayName),
          ) ||
          c.knownBy?.some((k) => k.entityId === person.id)),
    )
    .sort(byTime);
}
