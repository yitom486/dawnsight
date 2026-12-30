/** Zustand mirror of Rust Player Runtime. Do not invent Playing/Paused locally. */

import { create } from "zustand";

import { errorMessage } from "@/lib/format";

import * as api from "./api";
import {
  shouldOfferResume,
  shouldRestoreSessionPosition,
  useProgressStore,
} from "@dawnsight/player-ui";
import { planResumeToast, seekForResume } from "@dawnsight/player-ui";
import {
  isRemotePath,
  resolveRestorePositionMs,
  useSessionStore,
} from "@dawnsight/player-ui";
import {
  IDLE_SNAPSHOT,
  type PlayerErrorDto,
  type AssFrame,
  type PlayerEvent,
  type PlayerSnapshot,
} from "@dawnsight/contracts";
import { ensureSurfaceBounds } from "./surfaceBridge";
import { useUiStore } from "./uiStore";

export type ResumeToast = {
  path: string;
  positionMs: number;
};

type ColdRestore = { path: string; positionMs: number; awaitingDuration: boolean };

type PlayerStore = PlayerSnapshot & {
  coldRestore: ColdRestore | null;
  /** Rust is authoritative; false means the WebView must not hide/show HWND yet. */
  runtimeSynced: boolean;
  busy: boolean;
  /** Local lifetime of a format list. Never put signed media URLs in query keys. */
  formatSession: number;
  switchingQuality: boolean;
  statusMessage: string;
  isSeeking: boolean;
  seekOriginMs: number | null;
  /** Non-blocking MX-style chip; auto-resume already applied. */
  resumeToast: ResumeToast | null;
  /** Skip auto-resume once after handled for this open. */
  resumeHandledForPath: string | null;
  /** Resume deferred until duration is known (remote / early demux). */
  pendingResumePath: string | null;
  /** Same-folder videos (sorted). */
  playlist: string[];
  playlistIndex: number;
  /** Active subtitle lines synced to playback clock when running in Underlay mode. */
  activeSubtitles: string[];
  activeAss: AssFrame | null;
  nativeAss: boolean;

  applySnapshot: (snapshot: PlayerSnapshot) => void;
  applyEvent: (event: PlayerEvent) => void;
  setRuntimeSynced: (runtimeSynced: boolean) => void;
  setSeeking: (seeking: boolean) => void;
  setPreviewTime: (currentTimeMs: number) => void;
  setStatusMessage: (message: string) => void;
  dismissResumeToast: () => void;
  restartFromBeginning: () => Promise<void>;

  openFile: () => Promise<void>;
  openUrl: (url: string) => Promise<void>;
  openPath: (
    path: string,
    options?: { rebuildPlaylist?: boolean; restorePaused?: boolean },
  ) => Promise<boolean>;
  /** Rebuild same-folder playlist when UI resyncs but list was lost (HMR / remount). */
  syncPlaylistForPath: (path: string) => Promise<void>;
  playNext: () => Promise<void>;
  playPrev: () => Promise<void>;
  play: () => Promise<void>;
  pause: () => Promise<void>;
  stop: () => Promise<void>;
  togglePlayPause: () => Promise<void>;
  seek: (positionMs: number) => Promise<void>;
  setVolume: (volume: number) => Promise<void>;
  setRate: (rate: number) => Promise<void>;
  setPlaybackFormat: (formatId: string) => Promise<void>;
  setSubtitle: (args: {
    source: "Embedded" | "Sidecar" | "None";
    streamIndex?: number | null;
    externalPath?: string | null;
    choiceId?: string | null;
    mediaPath?: string | null;
  }) => Promise<void>;
  setAudio: (streamIndex: number) => Promise<void>;
};

/** A pending switch owns only the quality picker. Other playback controls stay usable. */
export function canSwitchPlaybackFormat(state: PlayerStore): boolean {
  return state.sourceKind === "remote" && !!state.currentFile &&
    (state.status === "Playing" || state.status === "Paused") &&
    !state.busy && !state.switchingQuality;
}

export function fileName(path: string | null): string | null {
  if (!path) return null;
  if (isRemotePath(path)) {
    try {
      const host = new URL(path).hostname;
      return host || "在线视频";
    } catch {
      return "在线视频";
    }
  }
  const parts = path.split(/[/\\]/);
  return parts[parts.length - 1] || path;
}

function indexOfPath(playlist: string[], path: string): number {
  const needle = path.replace(/\//g, "\\").toLowerCase();
  return playlist.findIndex(
    (p) => p.replace(/\//g, "\\").toLowerCase() === needle,
  );
}

/** MX Player style: seek first, show chip only when position actually resumed. */
function maybeResume(
  path: string,
  /** Must be mpv demux duration — never yt-dlp hint alone. */
  durationMs: number,
  get: () => PlayerStore,
  set: (partial: Partial<PlayerStore>) => void,
) {
  if (get().resumeHandledForPath === path) return;

  const saved = useProgressStore.getState().getProgress(path);
  if (!saved || !shouldOfferResume(saved.positionMs, durationMs || Number.POSITIVE_INFINITY)) {
    if (saved && durationMs <= 0 && shouldOfferResume(saved.positionMs, Number.POSITIVE_INFINITY)) {
      set({ pendingResumePath: path, resumeToast: null });
      return;
    }
    set({ resumeHandledForPath: path, pendingResumePath: null, resumeToast: null });
    return;
  }

  // Remote CDN demux lags; never seek until mpv reports a real duration.
  if (durationMs <= 0) {
    set({ pendingResumePath: path, resumeToast: null });
    return;
  }

  set({ resumeHandledForPath: path, pendingResumePath: null });

  const targetMs = saved.positionMs;

  void (async () => {
    try {
      const actualMs = await seekForResume(targetMs, async (positionMs) => {
        const snapshot = await api.seekPlayer(positionMs);
        get().applySnapshot(snapshot);
        return snapshot;
      });
      if (actualMs == null) {
        // Stale progress (e.g. ghost position from another file) — drop it.
        useProgressStore.getState().clearProgress(path);
        set({ resumeToast: null });
        return;
      }
      const resolvedDurationMs = get().durationMs || durationMs;
      const planned = planResumeToast(
        targetMs,
        resolvedDurationMs,
        actualMs,
      );
      if (planned.kind === "toast") {
        set({ resumeToast: { path, positionMs: planned.positionMs } });
        if (get().status !== "Playing") {
          await get().play();
        }
      } else {
        set({ resumeToast: null });
      }
    } catch (error) {
      useProgressStore.getState().clearProgress(path);
      set({ resumeToast: null, statusMessage: errorMessage(error) });
    }
  })();
}

/** Keep the pre-open position while mpv is loading, including on window close. */
export function persistedPosition(state: PlayerStore) {
  if (state.isSeeking && state.seekOriginMs != null) return state.seekOriginMs;
  if (state.coldRestore?.path === state.currentFile) return state.coldRestore.positionMs;
  return state.replay?.returnMs ?? state.currentTimeMs;
}

async function restorePausedPosition(
  request: ColdRestore,
  get: () => PlayerStore,
  set: (partial: Partial<PlayerStore>) => void,
) {
  const { path, positionMs } = request;
  const ownsRestore = () => get().coldRestore === request && get().currentFile === path;
  if (!ownsRestore()) return;
  const duration = get().durationMs;
  if (!duration && positionMs > 0) {
    set({ coldRestore: { ...request, awaitingDuration: true } });
    return;
  }
  if (shouldRestoreSessionPosition(positionMs, duration)) {
    const landed = await seekForResume(positionMs, async (targetMs) => {
      if (!ownsRestore()) return null;
      const snapshot = await api.seekPlayer(targetMs);
      if (ownsRestore()) get().applySnapshot(snapshot);
      return snapshot;
    });
    if (!ownsRestore()) return;
    if (landed === null) {
      set({ statusMessage: "未能恢复上次播放位置，请手动定位" });
      return;
    }
  }
  set({ coldRestore: null });
}

// Either FileLoaded or DurationChanged may be the first event with a duration.
function resumeWhenReady(get: () => PlayerStore, set: (partial: Partial<PlayerStore>) => void) {
  const { coldRestore, currentFile, durationMs, pendingResumePath } = get();
  if (!currentFile || durationMs <= 0) return;
  if (coldRestore?.awaitingDuration && coldRestore.path === currentFile) {
    const request = { ...coldRestore, awaitingDuration: false };
    set({ coldRestore: request });
    void restorePausedPosition(request, get, set);
  } else if (pendingResumePath === currentFile) {
    maybeResume(currentFile, durationMs, get, set);
  }
}

export const usePlayerStore = create<PlayerStore>((set, get) => ({
  ...IDLE_SNAPSHOT,
  coldRestore: null,
  runtimeSynced: false,
  busy: false,
  formatSession: 0,
  switchingQuality: false,
  statusMessage: "打开本地视频开始观看",
  isSeeking: false,
  seekOriginMs: null,
  resumeToast: null,
  resumeHandledForPath: null,
  pendingResumePath: null,
  playlist: [],
  playlistIndex: -1,
  activeSubtitles: [], activeAss: null, nativeAss: false,

  applySnapshot: (snapshot) => {
    // A seek reply may arrive before the matching ReplayChanged event.
    const before = get();
    const adopted = before.replay?.episodeLabel && !snapshot.replay &&
      snapshot.revision > before.revision && snapshot.currentFile !== before.currentFile;
    set((state) => {
      if (snapshot.revision < state.revision) return state;
      const fileChanged =
        (snapshot.currentFile ?? null) !== (state.currentFile ?? null);
      return {
        revision: snapshot.revision,
        replay: snapshot.replay ?? null,
        status: snapshot.status,
        currentTimeMs: snapshot.currentTimeMs,
        // Same file: never clobber a known duration with 0 (mpv demux lag).
        // New file: always take snapshot duration (even 0) — never keep the previous video's length.
        durationMs: fileChanged
          ? snapshot.durationMs
          : snapshot.durationMs > 0
            ? snapshot.durationMs
            : snapshot.currentFile
              ? state.durationMs
              : 0,
        volume: snapshot.volume,
        rate: snapshot.rate,
        currentFile: snapshot.currentFile,
        mediaVersion: snapshot.mediaVersion ?? null,
        mediaId: snapshot.mediaId ?? null,
        sourceKind: snapshot.sourceKind ?? null,
        playbackFormatId: snapshot.playbackFormatId ?? null,
        durationHintMs: snapshot.durationHintMs ?? null,
        subtitleDelayMs: snapshot.subtitleDelayMs ?? 0,
        underlay: snapshot.underlay ?? state.underlay ?? false,
        error: snapshot.error,
        ...(fileChanged
          ? {
              formatSession: state.formatSession + 1,
              switchingQuality: false,
              pendingResumePath: null,
              resumeHandledForPath: null,
              isSeeking: false,
              seekOriginMs: null,
              activeSubtitles: [], activeAss: null, nativeAss: false,
            }
          : {}),
      };
    });
    if (adopted && snapshot.currentFile) {
      const path = snapshot.currentFile;
      set({ statusMessage: fileName(path) ?? path, resumeHandledForPath: path, resumeToast: null });
      void get().syncPlaylistForPath(path);
    }
  },

  applyEvent: (event) => {
    switch (event.type) {
      case "ReplayChanged": {
        const { snapshot, message } = event.payload;
        if (snapshot.revision <= get().revision) break;
        const changed = snapshot.currentFile !== get().currentFile;
        // Only an active episode replay may transfer ownership to another file.
        if (changed && !(get().replay?.episodeLabel && !snapshot.replay && snapshot.currentFile)) break;
        const preview = get().isSeeking ? get().currentTimeMs : null;
        get().applySnapshot(snapshot);
        if (preview !== null) set({
          currentTimeMs: preview,
          ...(changed ? { isSeeking: true, seekOriginMs: snapshot.currentTimeMs } : {}),
        });
        if (message) set({ statusMessage: message });
        break;
      }
      case "StateChanged":
        if (get().replay && ["Playing", "Paused", "Ended"].includes(event.payload.status)) break;
        set({
          status: event.payload.status,
          ...(["Idle", "Error"].includes(event.payload.status)
            ? { activeSubtitles: [], activeAss: null, nativeAss: false } : {}),
        });
        break;
      case "PositionChanged":
        // Ignore ghost ticks after HMR reset (Zustand idle, mpv still ticking).
        if (!get().currentFile || get().replay) break;
        // Remote streams often report 0 duration until HLS/DASH settles; ignore
        // stale position ticks so we don't persist another file's offset onto this URL.
        if (get().sourceKind === "remote" && get().durationMs <= 0) break;
        if (!get().isSeeking) {
          set({ currentTimeMs: event.payload.positionMs });
        }
        break;
      case "DurationChanged": {
        const durationMs = event.payload.durationMs;
        set({ durationMs });
        resumeWhenReady(get, set);
        break;
      }
      case "FileLoaded": {
        const path = event.payload.path;
        const durationMs = event.payload.durationMs;
        const idx = indexOfPath(get().playlist, path);
        set((state) => ({
          currentFile: path,
          activeSubtitles: [], activeAss: null, nativeAss: false,
          mediaVersion: state.currentFile === path ? state.mediaVersion : null,
          // Reopening the same page can produce different signed streams.
          formatSession: state.formatSession + 1,
          switchingQuality: false,
          playbackFormatId: state.currentFile === path ? state.playbackFormatId : null,
          replay: null,
          currentTimeMs: state.currentFile === path && !state.replay ? state.currentTimeMs : 0,
          durationMs:
            durationMs > 0 || state.currentFile !== path ? durationMs : state.durationMs,
          error: null,
          statusMessage: fileName(path) ?? path,
          playlistIndex: idx >= 0 ? idx : state.playlistIndex,
        }));
        if (get().playlist.length === 0 || idx < 0) {
          void get().syncPlaylistForPath(path);
        }
        resumeWhenReady(get, set);
        break;
      }
      case "Ended":
        if (get().replay) break;
        set({ status: "Ended", statusMessage: "播放结束" });
        // Auto-advance folder playlist when possible.
        void get().playNext();
        break;
      case "SubtitlesChanged":
        if (!get().currentFile || ["Idle", "Error"].includes(get().status)) break;
        set({
          activeSubtitles: event.payload.lines,
          activeAss: event.payload.ass ?? null,
          nativeAss: event.payload.native === true,
        });
        break;
      case "Error":
        set({
          activeSubtitles: [], activeAss: null, nativeAss: false,
          coldRestore: null,
          replay: null,
          status: "Error",
          error: event.payload.error,
          statusMessage: event.payload.error.message,
        });
        break;
    }
  },

  setRuntimeSynced: (runtimeSynced) => set({ runtimeSynced }),

  setSeeking: (seeking) => {
    const { isSeeking, replay, revision } = get();
    if (seeking === isSeeking) return;
    const notify = seeking && replay
      ? api.controlReplay(replay.id, "takeOver")
      : api.setSeekPreview(revision, seeking);
    void notify.catch((error) => {
      if (get().revision === revision) set({ statusMessage: errorMessage(error) });
    });
    if (seeking) {
      set({ isSeeking: true, seekOriginMs: persistedPosition(get()), coldRestore: null });
    } else {
      set({ isSeeking: false, currentTimeMs: get().seekOriginMs ?? get().currentTimeMs, seekOriginMs: null });
      void api.getPlayerState().then((snapshot) => {
        if (!get().isSeeking) get().applySnapshot(snapshot);
      }).catch((error) => set({ statusMessage: errorMessage(error) }));
    }
  },
  setPreviewTime: (currentTimeMs) => set({ currentTimeMs }),
  setStatusMessage: (statusMessage) => set({ statusMessage }),

  dismissResumeToast: () => set({ resumeToast: null }),

  restartFromBeginning: async () => {
    const toast = get().resumeToast;
    set({ resumeToast: null });
    const path = toast?.path ?? get().currentFile;
    if (path) {
      useProgressStore.getState().clearProgress(path);
    }
    try {
      await get().seek(0);
      await get().play();
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  openFile: async () => {
    set({ busy: true });
    try {
      const path = await api.pickVideoFile(
        useSessionStore.getState().lastDirectory,
      );
      if (!path) return;
      // Rebuild the episode list without switching away from the chosen workspace.
      await get().openPath(path, { rebuildPlaylist: true });
    } finally {
      set({ busy: false });
    }
  },

  openUrl: async (url) => {
    const trimmed = url.trim();
    if (!trimmed) return;
    set({ busy: true, error: null });
    try {
      const ok = await get().openPath(trimmed, { rebuildPlaylist: true });
      // Stay on「在线」so install/cookie errors remain visible; do not jump to 列表.
      if (ok) {
        useUiStore.getState().setSidebarTab("online");
      }
    } finally {
      set({ busy: false });
    }
  },

  syncPlaylistForPath: async (path) => {
    if (isRemotePath(path)) {
      set({ playlist: [path], playlistIndex: 0 });
      return;
    }

    const idx = indexOfPath(get().playlist, path);
    if (get().playlist.length > 0 && idx >= 0) {
      if (get().playlistIndex !== idx) {
        set({ playlistIndex: idx });
      }
      return;
    }

    try {
      const listed = await api.listSiblingVideos(path);
      // The IPC contract is string[], but a missing/mocked command resolves
      // null; treat anything else as "no siblings" instead of throwing.
      const siblings = Array.isArray(listed) ? listed : [];
      const nextIdx = indexOfPath(siblings, path);
      set({
        playlist: siblings.length > 0 ? siblings : [path],
        playlistIndex: nextIdx >= 0 ? nextIdx : 0,
      });
    } catch (error) {
      console.error("list siblings failed", error);
      set({ playlist: [path], playlistIndex: 0 });
    }
  },

  openPath: async (path, options) => {
    const rebuild = options?.rebuildPlaylist ?? false;
    const restorePaused = options?.restorePaused ?? false;
    // FileLoaded and persistence effects may run before openPlayer resolves.
    const restore = restorePaused && !isRemotePath(path) ? {
      path,
      positionMs: resolveRestorePositionMs(
        path, useSessionStore.getState(), useProgressStore.getState().getProgress(path)?.positionMs,
      ),
      awaitingDuration: false,
    } : null;
    set({
      coldRestore: restore,
      isSeeking: false,
      seekOriginMs: null,
      resumeHandledForPath: null,
      pendingResumePath: null,
      resumeToast: null,
    });

    if (rebuild) {
      await get().syncPlaylistForPath(path);
    } else {
      const idx = indexOfPath(get().playlist, path);
      if (idx >= 0) {
        set({ playlistIndex: idx });
      } else if (get().playlist.length === 0) {
        await get().syncPlaylistForPath(path);
      }
    }

    try {
      const snapshot = await api.openPlayer(path);
      get().applySnapshot(snapshot);
      set({
        statusMessage: snapshot.currentFile
          ? (fileName(snapshot.currentFile) ?? snapshot.currentFile)
          : "已打开",
        error: snapshot.error,
      });
      if (snapshot.currentFile) {
        useSessionStore.getState().saveSession({
          path: snapshot.currentFile,
          positionMs: persistedPosition(get()),
        });
        const remote =
          snapshot.sourceKind === "remote" ||
          isRemotePath(snapshot.currentFile);
        if (remote) {
          // Stale localStorage progress + yt-dlp duration hint caused seek storms
          // (Raw(-12)) before CDN demux. Skip auto-resume for remote; play from start.
          useProgressStore.getState().clearProgress(snapshot.currentFile);
          set({
            resumeHandledForPath: snapshot.currentFile,
            pendingResumePath: null,
            resumeToast: null,
          });
          if (restorePaused) {
            try {
              await get().pause();
            } catch (error) {
              set({ statusMessage: errorMessage(error) });
            }
          }
        } else if (restore) {
          if (get().coldRestore === restore) {
            set({ resumeHandledForPath: snapshot.currentFile });
            await get().pause();
            await restorePausedPosition(restore, get, set);
          }
        } else {
          maybeResume(
            snapshot.currentFile,
            get().durationMs || snapshot.durationMs,
            get,
            set,
          );
        }
      }
      await ensureSurfaceBounds();
      return true;
    } catch (error) {
      const message = errorMessage(error);
      set({
        status: "Error",
        error: toErrorDto(error),
        coldRestore: null,
        statusMessage: message,
      });
      return false;
    }
  },

  playNext: async () => {
    const { playlist, playlistIndex } = get();
    if (playlist.length === 0) return;
    const next = playlistIndex + 1;
    if (next >= playlist.length) return;
    set({ busy: true });
    try {
      await get().openPath(playlist[next], { rebuildPlaylist: false });
      // Auto-resume already plays; otherwise start playback.
      if (!get().resumeToast) {
        await get().play();
      }
    } finally {
      set({ busy: false });
    }
  },

  playPrev: async () => {
    const { playlist, playlistIndex } = get();
    if (playlist.length === 0) return;
    const prev = playlistIndex - 1;
    if (prev < 0) return;
    set({ busy: true });
    try {
      await get().openPath(playlist[prev], { rebuildPlaylist: false });
      if (!get().resumeToast) {
        await get().play();
      }
    } finally {
      set({ busy: false });
    }
  },

  play: async () => {
    set({ coldRestore: null });
    try {
      get().applySnapshot(await api.playPlayer());
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  pause: async () => {
    try {
      get().applySnapshot(await api.pausePlayer());
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  togglePlayPause: async () => {
    const { status } = get();
    if (status === "Playing") {
      await get().pause();
    } else {
      await get().play();
    }
  },

  stop: async () => {
    set({ coldRestore: null });
    try {
      get().applySnapshot(await api.stopPlayer());
      set({ statusMessage: "已停止" });
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  seek: async (positionMs) => {
    set({ coldRestore: null });
    try {
      get().applySnapshot(await api.seekPlayer(positionMs));
    } catch (error) {
      if (get().isSeeking) get().setSeeking(false);
      set({ statusMessage: errorMessage(error) });
    } finally {
      set({ isSeeking: false, seekOriginMs: null });
    }
  },

  setVolume: async (volume) => {
    const clamped = Math.max(0, Math.min(100, volume));
    set({ volume: clamped });
    try {
      get().applySnapshot(await api.setPlayerVolume(clamped));
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  setRate: async (rate) => {
    try {
      get().applySnapshot(await api.setPlayerRate(rate));
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  setPlaybackFormat: async (formatId) => {
    const start = get();
    if (!canSwitchPlaybackFormat(start) || start.playbackFormatId === formatId) return;
    const sameSession = () => get().formatSession === start.formatSession;
    // Channel errors and end-of-playback can precede a command reply without
    // advancing the snapshot revision. Keep those newer status messages.
    const stillActive = () => sameSession() && get().status === start.status;
    set({ switchingQuality: true });
    try {
      const snapshot = await api.setPlaybackFormat(formatId);
      if (
        !stillActive() ||
        snapshot.currentFile !== start.currentFile ||
        snapshot.sourceKind !== "remote" ||
        snapshot.revision <= start.revision ||
        snapshot.revision < get().revision
      ) return;
      // Until the seek commits, the slider owns the displayed time.
      const { isSeeking, currentTimeMs, applySnapshot } = get();
      applySnapshot(isSeeking ? { ...snapshot, currentTimeMs } : snapshot);
      if (snapshot.error || snapshot.status === "Error") {
        set({ statusMessage: errorMessage(snapshot.error) });
      } else if (snapshot.playbackFormatId === formatId) {
        set({ statusMessage: "已切换清晰度" });
      }
    } catch (error) {
      if (stillActive() && get().revision === start.revision) {
        set({ statusMessage: errorMessage(error) });
      }
    } finally {
      if (sameSession()) set({ switchingQuality: false });
    }
  },

  setSubtitle: async (args) => {
    try {
      get().applySnapshot(await api.setPlayerSubtitle(args));
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },

  setAudio: async (streamIndex) => {
    try {
      get().applySnapshot(await api.setPlayerAudio(streamIndex));
    } catch (error) {
      set({ statusMessage: errorMessage(error) });
    }
  },
}));

function toErrorDto(error: unknown): PlayerErrorDto | null {
  if (typeof error === "object" && error && "code" in error && "message" in error) {
    return {
      code: String((error as { code: string }).code),
      message: String((error as { message: string }).message),
      details:
        "details" in error && (error as { details?: string }).details != null
          ? String((error as { details?: string }).details)
          : undefined,
    };
  }
  return { code: "InternalError", message: errorMessage(error) };
}
