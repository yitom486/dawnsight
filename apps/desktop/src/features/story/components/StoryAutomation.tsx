import { useState } from "react";
import { useAcpProfilesStore } from "@dawnsight/chat-ui/acpProfilesStore";
import { Button } from "@dawnsight/ui/button";
import { Input } from "@dawnsight/ui/input";
import { useStoryPreferences, useStoryRuntime } from "../automatic";

export function StoryAutomation({
  series,
  path,
}: {
  series: string;
  path: string;
}) {
  const option = useStoryPreferences((s) => s.enabled[series]);
  const configure = useStoryPreferences((s) => s.configure);
  const status = useStoryRuntime((s) =>
    s.status?.path === path ? s.status : undefined,
  );
  const profileId = useAcpProfilesStore((s) => s.activeProfileId);
  const [expanded, setExpanded] = useState(false);
  const [model, setModel] = useState("");
  const run = () => useStoryRuntime.setState({ request: { path, series } });
  return (
    <section aria-label="本剧自动整理" className="space-y-1 text-[11px]">
      <div className="flex items-center gap-2">
        <Button
          variant="outline"
          size="sm"
          className="h-6 px-2 text-[11px]"
          aria-expanded={expanded}
          onClick={() => setExpanded((v) => !v)}
        >
          {option ? "自动整理已开启" : "自动整理关系与事件"}
        </Button>
        {option && (
          <Button
            variant="ghost"
            size="sm"
            className="ml-auto h-6 text-[11px]"
            onClick={() => {
              configure(series);
              setExpanded(false);
            }}
          >
            关闭自动整理
          </Button>
        )}
      </div>
      {expanded && (
        <div className="space-y-1.5 text-muted-foreground">
          <p>
            仅本剧，跨集保留。开启时、播放中及暂停后，将本集新增的已看台词分批发给{" "}
            {option?.profileId ?? profileId}
            ，可能产生费用。使用文稿所选轨或唯一文本轨。结果标为推断，不改变观看记录。
          </p>
          {option ? (
            <div className="flex items-center justify-between">
              <span className="truncate">
                {option.modelId || "助手默认模型"}
              </span>
              <Button
                size="sm"
                variant="secondary"
                disabled={status?.running}
                onClick={run}
              >
                立即整理
              </Button>
            </div>
          ) : (
            <div className="flex gap-1">
              <Input
                className="h-7 min-w-0 text-xs"
                aria-label="自动整理模型"
                placeholder="模型 ID，留空用默认模型"
                value={model}
                maxLength={512}
                onChange={(e) => setModel(e.target.value)}
              />
              <Button
                size="sm"
                className="h-7"
                onClick={() => {
                  configure(series, {
                    profileId,
                    modelId: model.trim() || null,
                  });
                  run();
                  setExpanded(false);
                }}
              >
                为本剧开启
              </Button>
            </div>
          )}
        </div>
      )}
      {option && status && (
        <p
          className={
            status.failed ? "text-destructive" : "text-muted-foreground"
          }
          role={status.failed ? "alert" : "status"}
        >
          {status.text}
        </p>
      )}
    </section>
  );
}
