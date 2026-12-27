/** Audio / subtitle / rate controls for the HTML sidebar (never over HWND). */

import type { ReactNode } from "react";
import { QualitySelect } from "./QualitySelect";
import { RateSelect } from "./RateSelect";
import { TrackControlButtons } from "./TrackControlButtons";

/** Compact track + rate row for the reader sidebar. */
export function TrackMenus({ children }: { children?: ReactNode }) {
  return (
    <div
      className="relative z-20 flex flex-wrap items-center gap-1.5"
    >
      <TrackControlButtons variant="sidebar" />
      <RateSelect />
      <QualitySelect />
      {children}
    </div>
  );
}
