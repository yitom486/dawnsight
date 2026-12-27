import { FolderOpen, Link2 } from "lucide-react";
import { Button } from "@dawnsight/ui/button";
import daybreak from "@/assets/daybreak.svg";

type PlayerWelcomeProps = {
  busy: boolean;
  error: string | null;
  onOpenFile: () => void;
  onOpenOnline: () => void;
};

export function PlayerWelcome({ busy, error, onOpenFile, onOpenOnline }: PlayerWelcomeProps) {
  return (
    <div className="@container absolute inset-0 isolate overflow-hidden bg-player-surface text-player-control-foreground">
      <img
        alt=""
        draggable={false}
        src={daybreak}
        className="pointer-events-none absolute inset-0 -z-20 size-full object-cover object-[68%_50%]"
      />
      <div className="pointer-events-none absolute inset-0 -z-10 bg-linear-to-r from-player-surface/70 to-transparent @max-[540px]:to-player-surface/35 @[760px]:hidden" />
      <div className="flex size-full flex-col justify-center-safe gap-6 overflow-auto px-[9%] py-4 @max-[540px]:gap-4 @[800px]:gap-8">
        <div>
          <div className="mb-4 flex items-center gap-3 text-[11px] font-semibold tracking-[0.26em] text-playback-accent">
            <span className="h-px w-7 bg-current" />
            AI VIDEO READER
          </div>
          <h1 className="text-[clamp(1.875rem,4.2cqw,4.5rem)] leading-tight font-semibold tracking-[0.06em]">
            {error ? "视频打开失败" : "开始观看"}
          </h1>
          <p role={error ? "alert" : undefined} className="mt-3 max-w-[25em] text-sm leading-relaxed text-player-control-foreground/80 @[900px]:text-base">
            {error || "跟读字幕、记录笔记，随时向 AI 提问。"}
          </p>
        </div>
        <div className="flex flex-wrap gap-3">
          <Button
            type="button"
            disabled={busy}
            onClick={onOpenFile}
            className="h-11 rounded-xl bg-playback-accent px-5 font-semibold text-playback-accent-foreground hover:bg-playback-accent/90"
          >
            <FolderOpen />
            {error ? "重新选择" : "打开视频"}
          </Button>
          <Button
            type="button"
            disabled={busy}
            variant="outline"
            onClick={onOpenOnline}
            className="h-11 rounded-xl border-player-control-foreground/20 bg-player-control-foreground/10 px-5 hover:bg-player-control-foreground/20 @max-[540px]:bg-player-surface/60 @max-[540px]:hover:bg-player-surface/80 hover:text-player-control-foreground"
          >
            <Link2 />
            打开链接
          </Button>
        </div>
      </div>
    </div>
  );
}
