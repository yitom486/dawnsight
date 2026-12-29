import { usePlayerStore } from "../store";
import { SelectionCombobox } from "./SelectionCombobox";

const RATES = [0.5, 0.75, 1, 1.25, 1.5, 2];

export function RateSelect({
  compact = false,
  onOpenChange,
}: {
  compact?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const rate = usePlayerStore((s) => s.rate);
  const setRate = usePlayerStore((s) => s.setRate);

  return (
    <SelectionCombobox
      onOpenChange={onOpenChange}
      value={String(rate)}
      options={RATES.map((value) => ({
        value: String(value),
        label: `${value}x`,
      }))}
      placeholder="倍速"
      ariaLabel={compact ? "调整播放倍速" : "选择播放速度"}
      triggerLabel={`${rate}x`}
      className={
        compact
          ? "h-8 w-12 justify-center border-transparent bg-transparent px-1 text-xs tabular-nums [&>span]:text-center [&>svg]:hidden hover:bg-player-control-hover hover:text-player-control-foreground"
          : "h-8 min-w-14 gap-1 px-2 text-xs tabular-nums"
      }
      contentClassName="w-36"
      onValueChange={(value) => void setRate(Number(value))}
    />
  );
}
