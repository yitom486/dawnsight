import { createContext, useContext, useLayoutEffect, useState, type ReactNode } from "react";
import type { TimelineItem } from "./timeline";

type Projection = { path: string; items: TimelineItem[]; showLater: boolean } | null;
const Markers = createContext<Projection>(null);
const Publish = createContext<(projection: Projection) => void>(() => {});

/** A mounted timeline supplies visible results to the seek bar. Other
 * workspaces use the original chapter ticks without loading the timeline. */
export function TimelineMarkersProvider({ children }: { children: ReactNode }) {
  const [markers, setMarkers] = useState<Projection>(null);
  return (
    <Publish.Provider value={setMarkers}>
      <Markers.Provider value={markers}>{children}</Markers.Provider>
    </Publish.Provider>
  );
}

export function usePublishMarkers(path: string, items: TimelineItem[], showLater: boolean) {
  const publish = useContext(Publish);
  useLayoutEffect(() => {
    publish({ path, items, showLater });
    return () => publish(null);
  }, [publish, path, items, showLater]);
}

export function useTimelineMarkers(path: string | null) {
  const projection = useContext(Markers);
  return projection?.path === path ? projection : null;
}
