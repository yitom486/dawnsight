/**
 * Shared TanStack Query keys for the 「剧情档案」 (Story Archive) feature.
 *
 * Story memory lives in Rust SQLite; the Query cache is a spoiler-scoped read
 * mirror plus invalidation target after user corrections or resets.
 */

export function storyArchiveRootKey(mediaPath: string | null | undefined) {
  return ["story-archive", mediaPath] as const;
}

export function storyArchiveKey(
  mediaPath: string | null | undefined,
  scopeMode: string,
) {
  return ["story-archive", mediaPath, scopeMode] as const;
}
