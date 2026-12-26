import { useQuery, useQueryClient } from "@tanstack/react-query";
import { LoaderCircle } from "lucide-react";

import { listPlaybackFormats } from "../api";
import { canSwitchPlaybackFormat, usePlayerStore } from "../store";
import { SelectionCombobox } from "./SelectionCombobox";

export function QualitySelect() {
  const sourceKind = usePlayerStore((s) => s.sourceKind);
  const playbackFormatId = usePlayerStore((s) => s.playbackFormatId);
  const formatSession = usePlayerStore((s) => s.formatSession);
  const canSwitch = usePlayerStore(canSwitchPlaybackFormat);
  const pending = usePlayerStore((s) => s.switchingQuality);
  const setPlaybackFormat = usePlayerStore((s) => s.setPlaybackFormat);
  const queryClient = useQueryClient();

  const remote = sourceKind === "remote";
  const queryKey = ["playback-formats", formatSession] as const;
  const { data } = useQuery({
    queryKey,
    queryFn: listPlaybackFormats,
    enabled: remote,
    staleTime: 30_000,
    gcTime: 0,
  });

  if (!remote || !data?.formats.length) {
    return null;
  }

  return (
    <SelectionCombobox
      value={playbackFormatId}
      options={data.formats.map((format) => ({
        value: format.formatId,
        label: format.label,
      }))}
      placeholder="清晰度"
      ariaLabel="选择清晰度"
      leadingIcon={pending ? (
        <LoaderCircle aria-hidden className="size-3.5 shrink-0 motion-safe:animate-spin" />
      ) : undefined}
      disabled={!canSwitch}
      className="min-w-16 tabular-nums"
      contentClassName="w-48"
      onValueChange={(formatId) => {
        void setPlaybackFormat(formatId).then(() =>
          queryClient.invalidateQueries({ queryKey, exact: true }),
        );
      }}
    />
  );
}
