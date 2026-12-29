import { Captions, Pause, Play, SkipBack, SkipForward } from "lucide-react";

import { cn } from "@dawnsight/ui/utils";
import { Button } from "@dawnsight/ui/button";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { usePairedWorkspace } from "@/layouts/useRightPanelSize";

import { usePlayerStore } from "../store";
import { useUiStore } from "../uiStore";
import { PlaybackActions } from "./PlaybackActions";
import { RateSelect } from "./RateSelect";
import { ResumeChip } from "./ResumeChip";
import { SeekBar } from "./SeekBar";
import { TrackControlButtons } from "./TrackControlButtons";
import { VolumeControl } from "./VolumeControl";

type MenuProps = { onMenuOpenChange: (open: boolean) => void };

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
    <>
      {/* A child video window would obscure a popup above the bar. */}
      {underlay && !tracksVisible ? (
        <div className="hidden @[580px]/player:flex">
          <RateSelect compact onOpenChange={onMenuOpenChange} />
        </div>
      ) : null}
      {/* Use the existing selection menus inside the reading panel. */}
      <Button
        variant="ghost"
        size="icon"
        className="hidden size-8 shrink-0 aria-pressed:bg-player-control-hover aria-pressed:text-playback-accent @[440px]/player:inline-flex"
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
    </>
  );
}

export function TransportControls({
  onMenuOpenChange,
  onOpenOnline,
}: MenuProps & { onOpenOnline: () => void }) {
  const fullscreen = useUiStore((s) => s.fullscreen);
  const underlay = usePlayerStore((s) => s.underlay);
  const busy = usePlayerStore((s) => s.busy);
  const status = usePlayerStore((s) => s.status);
  const playlist = usePlayerStore((s) => s.playlist);
  const playlistIndex = usePlayerStore((s) => s.playlistIndex);
  const togglePlayPause = usePlayerStore((s) => s.togglePlayPause);
  const playNext = usePlayerStore((s) => s.playNext);
  const playPrev = usePlayerStore((s) => s.playPrev);

  const playing = status === "Playing";
  const canToggle =
    !busy &&
    status !== "Idle" &&
    status !== "Loading" &&
    status !== "Error";
  const hasPlaylist = playlistIndex >= 0 && playlist.length > 1;
  const canPrev = !busy && playlistIndex > 0;
  const canNext =
    !busy && playlistIndex >= 0 && playlistIndex < playlist.length - 1;

  return (
    <div
      data-slot="transport-controls"
      className={cn(
        "relative flex min-w-0 items-center gap-1 @[780px]/player:gap-1.5",
        // Only the explicitly expanded native track list takes a separate row.
        fullscreen && !underlay && "flex-wrap",
      )}
    >
      <div className="flex shrink-0 items-center @[540px]/player:gap-1">
        {hasPlaylist && (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7 @[540px]/player:size-8"
            onClick={() => void playPrev()}
            disabled={!canPrev}
            aria-label="上一个"
            aria-keyshortcuts="P"
            title="上一个 (P)"
          >
            <SkipBack className="size-4" />
          </Button>
        )}

        <Button
          type="button"
          variant="default"
          size="icon"
          className="size-8 rounded-full @[540px]/player:size-9 bg-playback-accent text-playback-accent-foreground shadow-sm hover:bg-playback-accent/90 focus-visible:ring-playback-accent @[540px]/player:[&_svg]:size-5"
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

        {hasPlaylist && (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            className="size-7 @[540px]/player:size-8"
            onClick={() => void playNext()}
            disabled={!canNext}
            aria-label="下一个"
            aria-keyshortcuts="N"
            title="下一个 (N)"
          >
            <SkipForward className="size-4" />
          </Button>
        )}
      </div>
      <SeekBar />
      <ResumeChip />
      {fullscreen ? (
        <>
          {underlay && (
            <div className="hidden @[680px]/player:flex">
              <RateSelect compact onOpenChange={onMenuOpenChange} />
            </div>
          )}
          <TrackControlButtons variant="bar" cinema={!underlay} onMenuOpenChange={onMenuOpenChange} />
        </>
      ) : (
        <WindowedOptions onMenuOpenChange={onMenuOpenChange} />
      )}
      <VolumeControl className="w-8 shrink-0 @[600px]/player:w-24 @[1080px]/player:w-28" />
      <PlaybackActions onOpenOnline={onOpenOnline} onOpenChange={onMenuOpenChange} />
    </div>
  );
}
