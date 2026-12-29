import type { ReactNode } from "react";
import { Captions, Cloud, Library, MonitorPlay, Sparkles } from "lucide-react";

import { Button } from "@dawnsight/ui/button";
import { cn } from "@dawnsight/ui/utils";

export const SETTINGS_CATEGORIES = [
  { id: "playback", label: "播放与界面", icon: MonitorPlay },
  { id: "subtitle", label: "字幕工作坊", icon: Captions },
  { id: "library", label: "影视库", icon: Library },
  { id: "online", label: "在线资源", icon: Cloud },
  { id: "automation", label: "AI 与自动化", icon: Sparkles },
] as const;

export type SettingsCategory = (typeof SETTINGS_CATEGORIES)[number];
export type SettingsCategoryId = SettingsCategory["id"];

export type SettingsWorkspaceFrameProps = {
  activeCategory: SettingsCategoryId;
  onCategoryChange: (category: SettingsCategoryId) => void;
  children?: ReactNode;
  renderContent?: (category: SettingsCategoryId) => ReactNode;
  className?: string;
};

/** The settings workspace replaces the player and owns scrolling for each category. */
export function SettingsWorkspaceFrame({
  activeCategory,
  onCategoryChange,
  children,
  renderContent,
  className,
}: SettingsWorkspaceFrameProps) {
  return (
    <section
      aria-label="设置工作区"
      data-panel-boundary=""
      className={cn(
        "@container/settings flex min-h-0 min-w-0 flex-1 overflow-hidden bg-surface text-surface-foreground",
        className,
      )}
    >
      <nav
        aria-label="设置分类"
        className="w-16 shrink-0 overflow-y-auto border-r border-border bg-surface-elevated px-2 py-5 @[560px]/settings:w-40 @[800px]/settings:w-48 @[800px]/settings:px-3"
      >
        <h1 className="mb-4 text-center text-sm font-semibold @[560px]/settings:px-3 @[560px]/settings:text-left @[560px]/settings:text-lg">
          设置
        </h1>
        <ul className="flex list-none flex-col gap-1 p-0">
          {SETTINGS_CATEGORIES.map(({ id, label, icon: Icon }) => {
            const selected = activeCategory === id;
            return (
              <li key={id}>
                <Button
                  type="button"
                  variant="ghost"
                  className="h-10 w-full gap-2.5 text-muted-foreground aria-[current=page]:bg-surface-subtle aria-[current=page]:text-foreground @[560px]/settings:justify-start"
                  aria-label={label}
                  title={label}
                  aria-current={selected ? "page" : undefined}
                  onClick={() => onCategoryChange(id)}
                >
                  <Icon className={cn("size-4", selected && "text-ai")} aria-hidden />
                  <span className="hidden @[560px]/settings:inline">{label}</span>
                </Button>
              </li>
            );
          })}
        </ul>
      </nav>
      <div
        key={activeCategory}
        className="min-h-0 min-w-0 flex-1 overflow-auto px-3 py-5 @[640px]/settings:px-6 @[960px]/settings:px-9"
      >
        {renderContent ? renderContent(activeCategory) : children}
      </div>
    </section>
  );
}
