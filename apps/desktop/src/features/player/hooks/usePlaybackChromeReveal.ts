import { useLayoutEffect, useRef, useState, type RefObject } from "react";

const BOTTOM_ZONE_PX = 120;
const HIDE_DELAY_MS = 3000;

/**
 * An underlay can observe movement anywhere over the actual picture.
 * A native child window may swallow those events, so fullscreen keeps the
 * screen-edge reveal and never depends on a pointer event over video.
 */
export function usePlaybackChromeReveal(
  enabled: boolean,
  { overlayBar, fullscreen = false, held = false }: {
    overlayBar?: RefObject<HTMLDivElement | null>;
    fullscreen?: boolean;
    held?: boolean;
  } = {},
) {
  const [visible, setVisible] = useState(false);
  const [hovered, setHovered] = useState(false);
  const [keyboardFocus, setKeyboardFocus] = useState(false);
  const [dragging, setDragging] = useState(false);
  const pointer = useRef<number | null>(null);
  const pinned = held || hovered || keyboardFocus || dragging;
  const wasPinned = useRef(false);

  // A fullscreen transition replaces both sets of buttons. No leave/blur
  // event is guaranteed to fire on a button that has been unmounted.
  useLayoutEffect(() => {
    pointer.current = null;
    setDragging(false);
    setKeyboardFocus(false);
    setHovered(false);
  }, [fullscreen]);

  useLayoutEffect(() => {
    if (!dragging) return;
    const release = (event: PointerEvent | FocusEvent) => {
      if ("pointerId" in event && event.pointerId !== pointer.current) return;
      pointer.current = null;
      setDragging(false);
    };
    window.addEventListener("pointerup", release, true);
    window.addEventListener("pointercancel", release, true);
    window.addEventListener("blur", release);
    return () => {
      window.removeEventListener("pointerup", release, true);
      window.removeEventListener("pointercancel", release, true);
      window.removeEventListener("blur", release);
    };
  }, [dragging]);

  useLayoutEffect(() => {
    const released = wasPinned.current;
    wasPinned.current = enabled && pinned;
    if (!enabled || pinned) {
      setVisible(pinned);
      return;
    }

    let timer: ReturnType<typeof setTimeout>;
    const reveal = () => {
      setVisible(true);
      clearTimeout(timer);
      timer = setTimeout(() => setVisible(false), HIDE_DELAY_MS);
    };
    const area = overlayBar?.current?.parentElement;
    const onMove = (event: MouseEvent) => {
      if (area && (!(event.target instanceof Node) || !area.contains(event.target))) return;
      if (area || event.clientY >= window.innerHeight - BOTTOM_ZONE_PX) reveal();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLElement &&
          event.target.closest("input, textarea, select, [contenteditable=true], [data-panel-boundary]")) return;
      if (!event.isComposing && !event.metaKey && !event.ctrlKey && !event.altKey) reveal();
    };

    if (overlayBar || fullscreen || released) reveal();
    else setVisible(false);
    window.addEventListener("mousemove", onMove);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("keydown", onKeyDown);
      clearTimeout(timer);
    };
  }, [enabled, pinned, overlayBar, fullscreen]);

  return {
    visible: !enabled || pinned || visible,
    interactions: {
      "data-playback-keyboard": keyboardFocus || undefined,
      onMouseEnter: () => setHovered(true),
      onMouseLeave: () => setHovered(false),
      onPointerDownCapture: (event: React.PointerEvent) => {
        if (event.button !== 0) return;
        pointer.current = event.pointerId;
        setDragging(true);
        // Mouse clicks also focus buttons. Only keyboard focus should pin
        // controls indefinitely after moving the cursor back into the picture.
        setKeyboardFocus(false);
      },
      onFocusCapture: () => setKeyboardFocus(pointer.current === null),
      onKeyDownCapture: (event: React.KeyboardEvent) => {
        // A global playback shortcut must not turn a previous mouse click
        // into keyboard navigation or the next Space would activate it again.
        if (event.key === "Tab" || event.key === "Enter") setKeyboardFocus(true);
      },
      onBlurCapture: () => setKeyboardFocus(false),
    },
  };
}
