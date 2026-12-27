/**
 * Player-specific slider composed from the shared Base UI primitive. Its
 * compact player styling and vertical volume mode stay at this app boundary.
 */
import * as React from "react";
import { SliderPrimitive } from "@dawnsight/ui/slider";

import { cn } from "@dawnsight/ui/utils";

const PlayerSlider = React.forwardRef<
  React.ElementRef<typeof SliderPrimitive.Root>,
  SliderPrimitive.Root.Props & {
    orientation?: "horizontal" | "vertical";
    tone?: "accent" | "neutral";
  }
>(function PlayerSlider(
  {
    className,
    orientation = "horizontal",
    tone = "accent",
    "aria-label": ariaLabel,
    "aria-valuetext": ariaValueText,
    ...props
  },
  ref,
) {
  return (
    <SliderPrimitive.Root
      ref={ref}
      orientation={orientation}
      className={cn(
        "relative flex touch-none select-none items-center",
        orientation === "horizontal" && "w-full",
        orientation === "vertical" && "h-full w-4 flex-col",
        className,
      )}
      {...props}
    >
      <SliderPrimitive.Control
        className={cn(
          "relative flex w-full touch-none select-none items-center data-[disabled]:opacity-50",
          orientation === "horizontal" && "min-h-5",
          orientation === "vertical" && "h-full w-auto flex-col",
        )}
      >
        <SliderPrimitive.Track
          data-slot="slider-track"
          className={cn(
            "relative grow rounded-full bg-player-control-foreground/20",
            orientation === "horizontal" && "h-1 w-full",
            orientation === "vertical" && "h-full w-1.5",
          )}
        >
          <SliderPrimitive.Indicator
            data-slot="slider-range"
            className={cn(
              "absolute rounded-full",
              tone === "accent" ? "bg-playback-accent" : "bg-player-control-foreground/85",
              orientation === "horizontal" && "h-full",
              orientation === "vertical" && "w-full",
            )}
          />
          <SliderPrimitive.Thumb
            data-slot="slider-thumb"
            index={0}
            aria-label={ariaLabel}
            aria-valuetext={ariaValueText}
            className={cn(
              "block shrink-0 rounded-full shadow transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50",
              tone === "accent" ? "size-3 bg-playback-accent" : "size-2.5 bg-player-control-foreground",
            )}
          />
        </SliderPrimitive.Track>
      </SliderPrimitive.Control>
    </SliderPrimitive.Root>
  );
});

PlayerSlider.displayName = "PlayerSlider";

export { PlayerSlider };
