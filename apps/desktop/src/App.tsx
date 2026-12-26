/**
 * Layout stacking (must keep):
 *
 *   AppShell
 *   ├─ header (+ ChatToggleButton: ★ + chat, parallel chrome)
 *   └─ main
 *      ├─ row
 *      │   ├─ player column (min-w-0 flex-1; hidden, not unmounted, while Settings is active)
 *      │   │   ├─ VideoSurface  ← ONLY this rect maps to libmpv HWND
 *      │   │   └─ PlayerBar     ← HTML only (transport / seek / volume)
 *      │   │   (fullscreen: pt-12 top strip + hover chrome above HWND)
 *      │   ├─ SettingsWorkspaceFrame ← Settings replaces the player workspace when non-fullscreen
 *      │   ├─ aside (sidebar)   ← playlist / transcript / notes / chapters / library
 *      │   └─ ChatDock           ← layout sibling; never overlays the HWND
 *      │   (sidebar 与 ChatDock 互斥出现，共用 RightPanelResizeHandle 调整宽度；
 *      │    宽度变化只引起 flex 重排，VideoSurface 的 ResizeObserver 会重新上报
 *      │    bounds，libmpv HWND 自动跟随，无需 Rust 侧改动)
  *
 * Never put upward-opening menus or center dialogs on PlayerBar — HWND always
 * paints above WebView. Online media reading lives in the workspace rail;
 * URL open / download / resolve / login configuration stays under Settings.
 */

import { useEffect, useState } from "react";

import { PanelErrorBoundary } from "@/components/PanelErrorBoundary";
import { AppShell } from "@/layouts/AppShell";
import { FullscreenTopChrome } from "@/layouts/FullscreenTopChrome";
import { WorkspacePanelFrame } from "@/layouts/WorkspacePanelFrame";
import { WorkspaceRail, type WorkspaceRailItem } from "@/layouts/WorkspaceRail";
import {
  SettingsWorkspaceFrame,
} from "@/layouts/SettingsWorkspaceFrame";
import { ChatDock } from "@/features/acp/components/ChatDock";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { useRightPanelSize } from "@/layouts/useRightPanelSize";
import { RightPanelResizeHandle } from "@/layouts/RightPanelResizeHandle";
import { ChaptersPanel, useChapterProgressEvents } from "@/features/chapters";
import { MediaInfoPanel } from "@/features/media";
import { MediaLibraryPanel, useLibraryPlaybackRootSync } from "@/features/library";
import {
  SettingsContent,
  type SettingsCategoryId,
} from "@/features/settings";
import { NotesPanel } from "@/features/notes";
import {
  PlayerBar,
  PlaylistPanel,
  TrackMenus,
  usePlayerEvents,
  usePlayerHotkeys,
  usePlayerStore,
  useProgressPersistence,
  useSessionPersistence,
  useSessionRestore,
  useUiStore,
  useWindowFullscreenSync,
  type SidebarTab,
  VideoSurface,
} from "@/features/player";
import { TranscriptPanel } from "@/features/transcript";
import { CompanionBar, StoryArchivePanel, useStoryInitialization } from "@/features/story";
import { OnlineSourcePanel } from "@/features/ytdl";
import { TooltipProvider } from "@dawnsight/ui/tooltip";
import { cn } from "@dawnsight/ui/utils";
import {
  BookOpen,
  FileText,
  Globe,
  Layers3,
  Library,
  ListVideo,
  Settings,
  StickyNote,
} from "lucide-react";

export const WORKSPACE_RAIL_ITEMS: readonly WorkspaceRailItem[] = [
  { id: "playlist", label: "选集列表", icon: ListVideo },
  { id: "transcript", label: "文稿", icon: FileText },
  { id: "notes", label: "笔记", icon: StickyNote },
  { id: "chapters", label: "章节", icon: Layers3 },
  { id: "story", label: "剧情档案", icon: BookOpen },
  { id: "library", label: "媒体库", icon: Library },
  { id: "online", label: "在线媒体", icon: Globe },
  { id: "settings", label: "设置", icon: Settings },
];

export function isSettingsWorkspace(
  fullscreen: boolean,
  sidebarTab: SidebarTab,
): boolean {
  return !fullscreen && sidebarTab === "settings";
}

export function shouldRenderPlayerWorkspace(
  fullscreen: boolean,
  sidebarTab: SidebarTab,
): boolean {
  return !isSettingsWorkspace(fullscreen, sidebarTab);
}

function SidebarTabPanel({
  tab,
  onOpenOnlineSettings,
  onOpenResearch,
}: {
  tab: SidebarTab;
  onOpenOnlineSettings: () => void;
  onOpenResearch: () => void;
}) {
  switch (tab) {
    case "playlist":
      return <PlaylistPanel />;
    case "transcript":
      return (
        <>
          <PanelErrorBoundary
            scope="sidebar:transcript-media"
            panelLabel="媒体信息"
            className="relative z-20 shrink-0"
          >
            <MediaInfoPanel />
          </PanelErrorBoundary>
          <PanelErrorBoundary
            scope="sidebar:transcript-tracks"
            panelLabel="音轨/字幕"
            className="relative z-20 shrink-0"
          >
            <TrackMenus />
          </PanelErrorBoundary>
          <TranscriptPanel onOpenResearch={onOpenResearch} />
        </>
      );
    case "notes":
      return <NotesPanel />;
    case "chapters":
      return <ChaptersPanel />;
    case "story":
      return <StoryArchivePanel />;
    case "library":
      return <MediaLibraryPanel />;
    case "online":
      return <OnlineSourcePanel onOpenSettings={onOpenOnlineSettings} />;
    case "settings":
      return null;
    default:
      return null;
  }
}

export default function App() {
  usePlayerEvents();
  usePlayerHotkeys();
  useProgressPersistence();
  useSessionPersistence();
  useSessionRestore();
  useWindowFullscreenSync();
  useLibraryPlaybackRootSync();
  useStoryInitialization();
  useChapterProgressEvents();

  const fullscreen = useUiStore((s) => s.fullscreen);
  const underlay = Boolean(usePlayerStore((s) => s.underlay));
  const sidebarTab = useUiStore((s) => s.sidebarTab);
  const setSidebarTab = useUiStore((s) => s.setSidebarTab);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const closeChat = useChatUiStore((s) => s.closeChat);
  const panelSize = useRightPanelSize(fullscreen);
  const [settingsCategory, setSettingsCategory] =
    useState<SettingsCategoryId>("playback");
  const settingsWorkspace = isSettingsWorkspace(fullscreen, sidebarTab);
  const showRightPanel = !settingsWorkspace && (!fullscreen || chatOpen);
  const playerWorkspace = shouldRenderPlayerWorkspace(fullscreen, sidebarTab);
  const activeTab = WORKSPACE_RAIL_ITEMS.find((tab) => tab.id === sidebarTab);

  const ActiveTabIcon = activeTab?.icon;

  useEffect(() => {
    if (settingsWorkspace) closeChat();
  }, [closeChat, settingsWorkspace]);

  // Composition-layer only: jump to the existing online settings category.
  // Closing the chat follows the existing settings-workspace rule above.
  const openOnlineSettings = () => {
    setSettingsCategory("online");
    setSidebarTab("settings");
  };

  return (
    <TooltipProvider delay={400}>
      {/* Tooltip delay is configured centrally for the desktop shell. */}
      <AppShell>
        <div className="relative flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="flex min-h-0 flex-1 overflow-hidden">
            {!fullscreen ? (
              <WorkspaceRail
                items={WORKSPACE_RAIL_ITEMS}
                activeTab={sidebarTab}
                onSelect={setSidebarTab}
              />
            ) : null}

            {/* Keep one bounds reporter across workspace switches. A remount
                creates a second queue whose hide can race an older show. */}
            <div
              className={cn(
                "relative z-0 min-h-0 min-w-0 flex-1 flex-col",
                playerWorkspace ? "flex" : "hidden",
              )}
              aria-hidden={!playerWorkspace || undefined}
            >
              <PanelErrorBoundary
                scope="playback"
                panelLabel="播放区域"
                className="relative flex min-h-0 min-w-0 flex-1 flex-col"
              >
                <div
                  className={cn(
                    "relative flex min-h-0 min-w-0 flex-1 flex-col",
                    fullscreen && !underlay && "pt-12",
                  )}
                >
                  {fullscreen ? <FullscreenTopChrome /> : null}
                  <VideoSurface />
                  <CompanionBar />
                  <PlayerBar />
                </div>
              </PanelErrorBoundary>
            </div>

            {settingsWorkspace ? (
              <SettingsWorkspaceFrame
                activeCategory={settingsCategory}
                onCategoryChange={setSettingsCategory}
                renderContent={(category) => (
                  <SettingsContent category={category} />
                )}
              />
            ) : null}

            {showRightPanel ? (
              <RightPanelResizeHandle {...panelSize} />
            ) : null}

            {!fullscreen && !chatOpen && !settingsWorkspace ? (
              <WorkspacePanelFrame
                title={activeTab?.label ?? "工作区"}
                subtitle="与播放器并行的阅读面板"
                icon={ActiveTabIcon ? <ActiveTabIcon className="size-3.5" /> : null}
                className="max-w-[100vw] shrink-0"
                style={{ width: panelSize.width }}
              >
                <PanelErrorBoundary
                  scope={`sidebar:${sidebarTab}`}
                  resetKey={sidebarTab}
                  panelLabel={activeTab?.label ?? "面板"}
                  className="flex min-h-0 flex-1 flex-col overflow-hidden"
                >
                  <SidebarTabPanel
                    tab={sidebarTab}
                    onOpenOnlineSettings={openOnlineSettings}
                    onOpenResearch={() => {
                      setSettingsCategory("subtitle");
                      setSidebarTab("settings");
                    }}
                  />
                </PanelErrorBoundary>
              </WorkspacePanelFrame>
            ) : null}

            <div
              className={showRightPanel ? "contents" : "hidden"}
              aria-hidden={!showRightPanel || undefined}
            >
              <ChatDock hidden={!showRightPanel} width={panelSize.width} />
            </div>
          </div>
        </div>
      </AppShell>
    </TooltipProvider>
  );
}
