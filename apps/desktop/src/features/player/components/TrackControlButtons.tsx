import { createContext, useContext, useState, type ReactNode } from "react";
import { Captions, Languages } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@dawnsight/ui/tooltip";
import { cn } from "@dawnsight/ui/utils";

import { audioTrackLabel, useTrackControls } from "../hooks/useTrackControls";
import { usePlayerStore } from "../store";
import { SelectionCombobox } from "./SelectionCombobox";
import { SubtitleAppearanceMenu } from "./SubtitleAppearanceMenu";

const TrackControlsContext = createContext<ReturnType<typeof useTrackControls> | null>(null);

/** Track selection follows the open media even while both menus are absent. */
export function TrackControlsProvider({ children }: { children: ReactNode }) {
  const controls = useTrackControls();
  return (
    <TrackControlsContext.Provider value={controls}>
      {children}
    </TrackControlsContext.Provider>
  );
}

function subtitleName(label: string) {
  return label.startsWith("内嵌 · ")
    ? label.split(" · ")[1] ?? label
    : label.replace(/^外挂 · |^下载 · /, "");
}

function languageKeywords(language?: string | null) {
  if (!language) return "";
  const tag = language.toLowerCase().split("-")[0];
  if (["chi", "zho", "zh"].includes(tag)) return "中文 汉语 zh chi";
  if (["eng", "en"].includes(tag)) return "英语 英文 en eng";
  if (["kor", "ko"].includes(tag)) return "韩语 韩文 ko kor";
  if (["jpn", "ja"].includes(tag)) return "日语 日文 ja jpn";
  return tag;
}

type Props = {
  variant?: "sidebar" | "bar";
  /** Cinema bar: keep menus inside HTML chrome (no popover over HWND). */
  cinema?: boolean;
  onMenuOpenChange?: (open: boolean) => void;
};

export function TrackControlButtons({
  variant = "sidebar",
  cinema = false,
  onMenuOpenChange,
}: Props) {
  const controls = useContext(TrackControlsContext);
  if (!controls) throw new Error("TrackControlButtons requires TrackControlsProvider");
  const {
    mediaReady,
    choices,
    audioTracks,
    subtitleChoiceId,
    setSubtitleChoiceId,
    subtitleVisible,
    setSubtitleVisible,
    audioStreamIndex,
    setAudioStreamIndex,
    selectedSub,
    selectedAudio,
  } = controls;

  const [audioInlineOpen, setAudioInlineOpen] = useState(false);
  const [subtitleInlineOpen, setSubtitleInlineOpen] = useState(false);

  const underlay = usePlayerStore((s) => s.underlay);
  const episode = usePlayerStore((s) => s.replay?.episodeLabel);
  if (episode) return variant === "bar" ? null : <p className="text-xs text-muted-foreground">回看使用原句字幕，返回后恢复原音轨和字幕。</p>;

  if (!mediaReady) {
    if (variant === "bar") return null;
    return (
      <div className="px-3 py-1.5 text-[11px] text-muted-foreground">
        打开视频后可切换音轨 / 字幕 / 倍速
      </div>
    );
  }

  const compact = variant === "bar";
  const btnClass = cn(
    compact && "h-8 gap-1 border-transparent bg-transparent px-2 text-xs text-player-control-foreground hover:bg-player-control-hover",
    compact && "@max-[1080px]/player:size-8 @max-[1080px]/player:justify-center @max-[1080px]/player:px-0 @max-[1080px]/player:[&>span]:sr-only @max-[1080px]/player:[&>svg:last-child]:hidden",
    !compact && "@max-[340px]/tracks:size-8 @max-[340px]/tracks:justify-center @max-[340px]/tracks:px-0 @max-[340px]/tracks:[&>span]:sr-only @max-[340px]/tracks:[&>svg:last-child]:hidden",
    compact ? "max-w-[7rem]" : "h-8 max-w-[9rem] shrink gap-1 px-2 text-xs",
  );

  const notifyPin = (open: boolean) => {
    onMenuOpenChange?.(open);
  };

  const toggleAudioInline = () => {
    setAudioInlineOpen((value) => {
      const next = !value;
      if (next) setSubtitleInlineOpen(false);
      notifyPin(next || subtitleInlineOpen);
      return next;
    });
  };

  const toggleSubtitleInline = () => {
    setSubtitleInlineOpen((value) => {
      const next = !value;
      if (next) setAudioInlineOpen(false);
      notifyPin(next || audioInlineOpen);
      return next;
    });
  };

  const closeInline = () => {
    setAudioInlineOpen(false);
    setSubtitleInlineOpen(false);
    notifyPin(false);
  };

  const audioButton = (
    <Button
      type="button"
      variant="outline"
      size="sm"
      className={cn(btnClass, compact && "max-w-[6rem]")}
      disabled={audioTracks.length === 0}
      onClick={cinema ? toggleAudioInline : undefined}
      aria-expanded={cinema ? audioInlineOpen : undefined}
    >
      <Languages className="size-3.5 shrink-0" />
      <span className="truncate">
        {selectedAudio
          ? (selectedAudio.language ?? selectedAudio.codecName ?? "音轨")
          : "音轨"}
      </span>
    </Button>
  );

  const subtitleButton = (
    <Button
      type="button"
      variant="outline"
      size="sm"
      className={cn(btnClass, compact && "max-w-[6.5rem]")}
      disabled={choices.length === 0}
      onClick={cinema ? toggleSubtitleInline : undefined}
      aria-expanded={cinema ? subtitleInlineOpen : undefined}
    >
      <Captions className="size-3.5 shrink-0" />
      <span className="truncate">
        {selectedSub
          ? `${selectedSub.label.replace(/^内嵌 · |^外挂 · |^下载 · /, "")}${subtitleVisible ? "" : " · 已隐藏"}`
          : "字幕"}
      </span>
    </Button>
  );

  return (
    <>
      <div className={cn("flex items-center gap-1", compact ? "shrink-0" : "min-w-0 flex-1")}>
        {cinema ? (
          <>
            <Tooltip>
              <TooltipTrigger render={audioButton} />
              <TooltipContent>音轨</TooltipContent>
            </Tooltip>
            <Tooltip>
              <TooltipTrigger render={subtitleButton} />
              <TooltipContent>字幕</TooltipContent>
            </Tooltip>
          </>
        ) : (
          <>
            <SelectionCombobox
              aboveBar={compact}
              value={audioStreamIndex == null ? null : String(audioStreamIndex)}
              options={audioTracks.map((track) => ({
                value: String(track.index),
                label: audioTrackLabel(track),
                keywords: `${track.language ?? ""} ${track.codecName ?? ""}`,
              }))}
              placeholder="音轨"
              ariaLabel="选择音轨"
              triggerLabel={
                selectedAudio
                  ? (selectedAudio.language ?? selectedAudio.codecName ?? "音轨")
                  : "音轨"
              }
              leadingIcon={<Languages className="size-3.5 shrink-0" />}
              disabled={audioTracks.length === 0}
              className={cn(btnClass, compact && "max-w-[6rem]")}
              onValueChange={(value) => setAudioStreamIndex(Number(value))}
              onOpenChange={notifyPin}
            />
            <SelectionCombobox
              aboveBar={compact}
              value={subtitleChoiceId}
              options={choices.map((choice) => ({
                value: choice.id,
                label: choice.label,
                keywords: `${choice.language ?? ""} ${languageKeywords(choice.language)} ${choice.codecName ?? ""}`,
                disabled: Boolean(underlay) && !choice.supported,
              }))}
              placeholder="字幕"
              ariaLabel="选择字幕"
              triggerLabel={
                selectedSub
                  ? `${subtitleName(selectedSub.label)}${subtitleVisible ? "" : " · 已隐藏"}`
                  : "字幕"
              }
              leadingIcon={<Captions className="size-3.5 shrink-0" />}
              disabled={choices.length === 0}
              className={cn(btnClass, compact && "max-w-[9rem]")}
              onValueChange={setSubtitleChoiceId}
              onOpenChange={notifyPin}
              toggle={{
                label: "显示字幕",
                checked: subtitleVisible,
                onChange: () => setSubtitleVisible(!subtitleVisible),
              }}
            />
            {underlay && choices.length > 0 ? (
              <SubtitleAppearanceMenu fullscreen={compact} onOpenChange={notifyPin} />
            ) : null}
          </>
        )}
      </div>

      {cinema && (audioInlineOpen || subtitleInlineOpen) ? (
        <div className="order-last flex basis-full flex-wrap gap-1 border-t border-player-control/50 px-3 py-2">
          {audioInlineOpen
            ? audioTracks.map((track) => (
                <Button
                  key={track.index}
                  type="button"
                  size="sm"
                  variant={
                    audioStreamIndex === track.index ? "secondary" : "ghost"
                  }
                  className="h-7 text-xs"
                  onClick={() => {
                    setAudioStreamIndex(track.index);
                    closeInline();
                  }}
                >
                  {audioTrackLabel(track)}
                </Button>
              ))
            : null}
          {subtitleInlineOpen ? (
            <>
              <Button
                type="button"
                size="sm"
                variant={subtitleVisible ? "secondary" : "ghost"}
                className="h-7 text-xs"
                onClick={() => {
                  setSubtitleVisible(!subtitleVisible);
                  closeInline();
                }}
              >
                {subtitleVisible ? "隐藏字幕" : "显示字幕"}
              </Button>
              {choices.map((choice) => (
                <Button
                  key={choice.id}
                  type="button"
                  size="sm"
                  variant={
                    subtitleChoiceId === choice.id ? "secondary" : "ghost"
                  }
                  className="h-7 max-w-full truncate text-xs"
                  onClick={() => {
                    setSubtitleChoiceId(choice.id);
                    closeInline();
                  }}
                >
                  {choice.label}
                </Button>
              ))}
            </>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
