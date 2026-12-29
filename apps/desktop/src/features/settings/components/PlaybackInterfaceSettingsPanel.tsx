import { Field as SharedField, FieldContent, FieldDescription, FieldLabel } from "@dawnsight/ui/field";
import { Switch } from "@dawnsight/ui/switch";
import { QualitySelect } from "@/features/player/components/QualitySelect";
import { usePlayerStore } from "@/features/player";
import { useUiStore } from "@/features/player/uiStore";

/**
 * Pure display mapping for the media identity line. Remote sources never
 * surface the raw URL (query/fragment/userinfo signatures stay out of text,
 * tooltips and ARIA); illegal URLs fall back to a fixed label.
 */
function describeMediaIdentity(
  currentFile: string | null,
  sourceKind: string | null | undefined,
): string {
  if (!currentFile) return "未打开";
  const remote =
    sourceKind === "remote" || /^https?:/i.test(currentFile.trimStart());
  if (!remote) return currentFile;
  try {
    const url = new URL(currentFile);
    if (url.protocol !== "http:" && url.protocol !== "https:") {
      return "在线视频";
    }
    const host = url.hostname.replace(/^www\./, "");
    return host || "在线视频";
  } catch {
    return "在线视频";
  }
}

export function PlaybackInterfaceSettingsPanel() {
  const currentFile = usePlayerStore((state) => state.currentFile);
  const sourceKind = usePlayerStore((state) => state.sourceKind);
  const fullscreen = useUiStore((state) => state.fullscreen);
  const setFullscreen = useUiStore((state) => state.setFullscreen);
  const label = describeMediaIdentity(currentFile, sourceKind);

  return (
    <div className="space-y-4">
      <SharedField orientation="horizontal" className="items-center justify-between gap-3">
        <FieldContent className="gap-1">
          <FieldLabel htmlFor="playback-fullscreen" className="font-medium">
            全屏播放
          </FieldLabel>
          <FieldDescription className="text-xs">
            按 F 切换全屏，Esc 退出。
          </FieldDescription>
        </FieldContent>
        <Switch
          id="playback-fullscreen"
          checked={fullscreen}
          onCheckedChange={(checked) => void setFullscreen(checked)}
        />
      </SharedField>
      {sourceKind === "remote" && (
        <div
          role="group"
          aria-label="在线视频清晰度"
          className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-4"
        >
          <span className="font-medium">在线视频清晰度</span>
          <QualitySelect />
        </div>
      )}
      <p className="border-t border-border pt-4 text-xs wrap-anywhere text-muted-foreground">
        当前媒体：{label}
      </p>
    </div>
  );
}
