/** Global player hotkeys. Ignores typing in form fields. */

import { useEffect, useRef } from "react";

import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";
import { shouldSuppressPlayerHotkeyDuringAcp } from "@dawnsight/player-ui";

function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  if (tag === "INPUT" || tag === "TEXTAREA" || tag === "SELECT") return true;
  if (target.closest('[role="menu"], [data-slot="combobox-content"]')) return true;
  if (target.isContentEditable) return true;
  return false;
}

export function usePlayerHotkeys() {
  const volumeBeforeMute = useRef(100);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      if (isTypingTarget(event.target)) return;
      // Panel actions and keyboard-focused playback controls own Space. A
      // button that merely retained focus after a mouse click does not.
      if (event.code === "Space" && event.target instanceof HTMLElement &&
          event.target.closest("[data-panel-boundary], [data-playback-keyboard]") &&
          event.target.closest('button, [role="switch"], [role="checkbox"]')) return;
      if (event.metaKey || event.ctrlKey || event.altKey) return;

      const store = usePlayerStore.getState();
      const ui = useUiStore.getState();
      const chat = useChatUiStore.getState();

      if (event.key === "Escape") {
        // ChatDock owns Escape while open, including when typing. One key
        // must never both close the dock and leave fullscreen.
        if (chat.chatOpen) return;
        if (ui.fullscreen) {
          event.preventDefault();
          void ui.setFullscreen(false);
          return;
        }
        if (chat.acpResponding) {
          event.preventDefault();
          return;
        }
      }

      if (shouldSuppressPlayerHotkeyDuringAcp(event.code, chat.acpResponding)) {
        event.preventDefault();
        return;
      }

      const busy = store.busy;
      const status = store.status;
      const ready =
        status !== "Idle" && status !== "Loading" && status !== "Error";

      const episodeReady = !store.replay?.episodeLabel || store.replay.episodePositionMs != null;
      switch (event.code) {
        case "Space": {
          event.preventDefault();
          if (busy || !ready) return;
          if (status === "Playing") {
            void store.pause();
          } else {
            void store.play();
          }
          break;
        }
        case "ArrowLeft": {
          event.preventDefault();
          if (!ready || !episodeReady) return;
          void store.seek(Math.max(0, (store.replay?.episodePositionMs ?? store.currentTimeMs) - 5_000));
          break;
        }
        case "ArrowRight": {
          event.preventDefault();
          if (!ready || !episodeReady) return;
          const duration = store.replay?.episodeDurationMs ?? store.durationMs;
          const next = (store.replay?.episodePositionMs ?? store.currentTimeMs) + 5_000;
          // Allow skip even when duration is still unknown (mpv demux lag).
          void store.seek(duration > 0 ? Math.min(duration, next) : next);
          break;
        }
        case "ArrowUp": {
          event.preventDefault();
          void store.setVolume(Math.min(100, store.volume + 5));
          break;
        }
        case "ArrowDown": {
          event.preventDefault();
          void store.setVolume(Math.max(0, store.volume - 5));
          break;
        }
        case "KeyM": {
          event.preventDefault();
          if (store.volume > 0) {
            volumeBeforeMute.current = store.volume;
            void store.setVolume(0);
          } else {
            void store.setVolume(volumeBeforeMute.current || 100);
          }
          break;
        }
        case "KeyF": {
          event.preventDefault();
          void ui.toggleFullscreen();
          break;
        }
        case "KeyN": {
          event.preventDefault();
          void store.playNext();
          break;
        }
        case "KeyP": {
          event.preventDefault();
          void store.playPrev();
          break;
        }
        default:
          break;
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);
}
