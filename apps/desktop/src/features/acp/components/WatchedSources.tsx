import { useState } from "react";
import { Plus, X } from "lucide-react";
import { Button } from "@dawnsight/ui/button";
import { errorMessage } from "@/lib/format";
import { watchedEpisodes, watchedTracks, type WatchedMode, type WatchedSource, type WatchedTrack } from "../api";

export type Selection = WatchedSource & { label: string };
type Props = {
  mediaPath: string;
  mode: WatchedMode;
  sources: Selection[];
  onChange: (sources: Selection[]) => void;
  disabled: boolean;
};
type Episode = [number, number];

function name(season: number, episode: number) {
  return `第${season}季 第${episode}集`;
}

export function WatchedSources({ mediaPath, mode, sources, onChange, disabled }: Props) {
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [episodes, setEpisodes] = useState<Episode[]>([]);
  const [target, setTarget] = useState<Episode>();
  const [tracks, setTracks] = useState<WatchedTrack[]>([]);
  const [error, setError] = useState("");
  const load = async (ep?: Episode) => {
    setOpen(true);
    setTarget(ep);
    setLoading(true);
    setError("");
    try {
      if (ep) {
        setTracks(await watchedTracks(mediaPath, mode, ...ep));
      } else {
        const list = await watchedEpisodes(mediaPath, mode);
        setEpisodes(list.filter(([s, e]) => !sources.some(item => item.season === s && item.episode === e)));
      }
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setLoading(false);
    }
  };
  const change = (next: Selection[]) => {
    setOpen(false);
    onChange(next);
  };
  return (
    <section aria-label="问答范围" className="space-y-2 text-xs">
      <div className="flex flex-wrap items-center gap-1">
        <span className="mr-1 text-muted-foreground">本集</span>
        {sources.map(item => (
          <Button key={item.token} size="sm" variant="secondary" disabled={disabled || loading}
            aria-label={`移除${name(item.season, item.episode)}`} title={item.label}
            onClick={() => change(sources.filter(s => s !== item))}>
            {name(item.season, item.episode)}<X className="size-3" />
          </Button>
        ))}
        {sources.length < 3 && (
          <Button size="sm" variant="ghost" disabled={disabled || loading} aria-expanded={open}
            onClick={() => open ? setOpen(false) : void load()}>
            {open ? "收起" : <><Plus className="size-3" />添加剧集</>}
          </Button>
        )}
      </div>
      {open && (
        <div className="space-y-1 rounded-md border p-2">
          {loading ? <p role="status">正在核对来源…</p> : error ? <p role="alert" className="text-destructive">{error}</p> : target ? (
            <>
              <Button variant="ghost" size="sm" disabled={disabled} onClick={() => void load()}>重选剧集</Button>
              <p>{name(...target)} · {tracks.length ? "选择一条文本字幕" : "没有可用的文本字幕"}</p>
              {tracks.map(track => (
                <Button key={track.token} variant="outline" size="sm" disabled={disabled}
                  onClick={() => change([...sources, { season: target[0], episode: target[1], ...track }])}>
                  {track.label}
                </Button>
              ))}
            </>
          ) : (
            <>
              <p>{episodes.length ? "同剧已看过的剧集，最多添加 3 集" : "当前范围没有其他可添加的已看剧集"}</p>
              <div className="flex max-h-36 flex-wrap gap-1 overflow-y-auto">
                {episodes.map(ep => (
                  <Button key={ep.join("-")} variant="outline" size="sm" disabled={disabled} onClick={() => void load(ep)}>
                    {name(...ep)}
                  </Button>
                ))}
              </div>
            </>
          )}
        </div>
      )}
    </section>
  );
}
