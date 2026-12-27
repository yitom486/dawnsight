import type { ReactNode } from "react";
import {
  Captions,
  FolderOpen,
  Pause,
  Play,
  SkipBack,
  SkipForward,
  Square,
} from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { usePairedWorkspace } from "@/layouts/useRightPanelSize";

import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";
import { OpenUrlButton } from "./OpenUrlButton";
import { RateSelect } from "./RateSelect";
import { StatusLine } from "./StatusLine";
import { VolumeControl } from "./VolumeControl";

type MenuProps = { onMenuOpenChange?: (open: boolean) => void };

function WindowedOptions({ onMenuOpenChange }: MenuProps) {
  const underlay = usePlayerStore((s) => s.underlay);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const closeChat = useChatUiStore((s) => s.closeChat);
  const readingTranscript = useUiStore((s) => s.sidebarOpen && s.sidebarTab === "transcript");
  const setSidebarOpen = useUiStore((s) => s.setSidebarOpen);
  const setSidebarTab = useUiStore((s) => s.setSidebarTab);
  const paired = usePairedWorkspace();
  const tracksVisible = readingTranscript && (!chatOpen || paired);

  return (
    <div className="flex min-w-0 items-center justify-end gap-1">
      {/* A child video window would obscure a popup above the bar. */}
      {underlay && !tracksVisible ? (
        <div className="hidden @[640px]/player:flex">
          <RateSelect compact onOpenChange={onMenuOpenChange} />
        </div>
      ) : null}
      {/* Use the existing selection menus inside the reading panel. */}
      <Button
        variant="ghost"
        size="icon"
        className="hidden size-8 shrink-0 aria-pressed:bg-player-control-hover aria-pressed:text-playback-accent @[460px]/player:inline-flex"
        aria-label={tracksVisible ? "收起音轨和字幕设置" : "打开音轨和字幕设置"}
        aria-pressed={tracksVisible}
        title={tracksVisible ? "收起文稿" : "在文稿中选择音轨、字幕和倍速"}
        onClick={() => {
          if (tracksVisible) {
            setSidebarOpen(false);
            return;
          }
          if (!paired) closeChat();
          setSidebarTab("transcript");
        }}
      >
        <Captions />
      </Button>
      <VolumeControl className="w-24 min-w-0 @[460px]/player:w-28 @[740px]/player:w-36" />
    </div>
  );
}

export function TransportControls({
  windowed = false,
  children,
  onMenuOpenChange,
}: MenuProps & { windowed?: boolean; children?: ReactNode }) {
  const busy = usePlayerStore((s) => s.busy);
  const status = usePlayerStore((s) => s.status);
  const playlist = usePlayerStore((s) => s.playlist);
  const playlistIndex = usePlayerStore((s) => s.playlistIndex);
  const openFile = usePlayerStore((s) => s.openFile);
  const togglePlayPause = usePlayerStore((s) => s.togglePlayPause);
  const stop = usePlayerStore((s) => s.stop);
  const playNext = usePlayerStore((s) => s.playNext);
  const playPrev = usePlayerStore((s) => s.playPrev);

  const playing = status === "Playing";
  const canToggle =
    !busy &&
    status !== "Idle" &&
    status !== "Loading" &&
    status !== "Error";
  const canPrev = !busy && playlistIndex > 0;
  const canNext =
    !busy && playlistIndex >= 0 && playlistIndex < playlist.length - 1;

  const sources = (
    <>
      <Button
        type="button"
        variant="secondary"
        size="icon"
        className="size-8"
        onClick={() => void openFile()}
        disabled={busy}
        aria-label="打开文件"
        title="打开本地视频"
      >
        <FolderOpen className="size-4" />
      </Button>

      <OpenUrlButton />
    </>
  );

  const playback = (
    <>
      <Button
        type="button"
        variant="ghost"
        size="icon"
        className="size-8"
        onClick={() => void playPrev()}
        disabled={!canPrev}
        aria-label="上一个"
        aria-keyshortcuts="P"
        title="上一个 (P)"
      >
        <SkipBack className="size-4" />
      </Button>

      <Button
        type="button"
        variant="default"
        size="icon"
        className="size-10 rounded-full bg-playback-accent text-playback-accent-foreground shadow-sm hover:bg-playback-accent/90 focus-visible:ring-playback-accent @[520px]/player:[&_svg]:size-5"
        onClick={() => void togglePlayPause()}
        disabled={!canToggle}
        aria-label={playing ? "暂停" : "播放"}
        aria-keyshortcuts="Space"
        title="空格或单击画面播放 / 暂停 · F 或双击画面切换全屏 · Esc 退出全屏"
      >
        {playing ? (
          <Pause className="size-4 fill-current" />
        ) : (
          <Play className="ml-0.5 size-4 fill-current" />
        )}
      </Button>

      <Button
        type="button"
        variant="ghost"
        size="icon"
        className="size-8"
        onClick={() => void playNext()}
        disabled={!canNext}
        aria-label="下一个"
        aria-keyshortcuts="N"
        title="下一个 (N)"
      >
        <SkipForward className="size-4" />
      </Button>
    </>
  );
  const stopButton = (
    <Button
      variant="ghost"
      size="icon"
      className="size-8"
      onClick={() => void stop()}
      disabled={busy || status === "Idle"}
      aria-label="停止"
      title="停止"
    >
      <Square className="size-3.5" />
    </Button>
  );

  if (!windowed) {
    return (
      <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-1">
        <div className="contents @[1000px]/player:flex @[1000px]/player:items-center">
          <div className="flex items-center gap-0.5 [&>button]:bg-transparent [&>button]:text-player-control-foreground/85 [&>button:hover]:bg-player-control-hover @max-[360px]/player:[&>button]:size-7">
            {sources}
            {stopButton}
          </div>
          <VolumeControl className="col-start-3 row-start-1 w-full max-w-36 min-w-0 justify-self-end @[1000px]/player:ml-3 @[1000px]/player:border-l @[1000px]/player:border-player-control-foreground/20 @[1000px]/player:pl-3" />
        </div>
        <div className="flex items-center gap-1 @[520px]/player:gap-3 @[780px]/player:gap-5">
          {playback}
        </div>
        <div className="col-span-full flex min-w-0 flex-wrap items-center justify-center gap-1 @[1000px]/player:col-span-1 @[1000px]/player:justify-end">
          {children}
        </div>
      </div>
    );
  }

  return (
    <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-1">
      <div className="flex min-w-0 items-center gap-2 @max-[540px]/player:contents">
        <div className="flex shrink-0 items-center gap-0.5 [&>button]:bg-transparent [&>button]:text-player-control-foreground/85 [&>button:hover]:bg-player-control-hover">
          {sources}
          {stopButton}
        </div>
        <StatusLine />
      </div>
      <div className="flex items-center gap-1 @[520px]/player:gap-2 @[780px]/player:gap-3">
        {playback}
      </div>
      <WindowedOptions onMenuOpenChange={onMenuOpenChange} />
    </div>
  );
}
