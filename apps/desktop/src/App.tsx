/** Keep the native bounds reporter and track selection alive across workspace
 * changes. AI can share a slot with the reader or take an additional column.
 * URL input and authentication stay in the online settings workspace. */
import { useEffect, useState } from "react";
import { Button } from "@dawnsight/ui/button";
import { Collapsible, CollapsibleContent, CollapsibleTrigger } from "@dawnsight/ui/collapsible";
import { TrackControlsProvider } from "@/features/player/components/TrackControlButtons";
import { TimelineMarkersProvider } from "@/features/player/components/TimelineMarkers";
import { TimelinePanel } from "@/features/player/components/TimelinePanel";

import { PanelErrorBoundary } from "@/components/PanelErrorBoundary";
import { AppShell } from "@/layouts/AppShell";
import { WorkspacePanelFrame } from "@/layouts/WorkspacePanelFrame";
import { WorkspaceRail, type WorkspaceRailItem } from "@/layouts/WorkspaceRail";
import {
  SettingsWorkspaceFrame,
} from "@/layouts/SettingsWorkspaceFrame";
import { ChatDock } from "@/features/acp/components/ChatDock";
import { useChatUiStore } from "@dawnsight/chat-ui/chatUiStore";
import { usePairedWorkspace, useRightPanelSize } from "@/layouts/useRightPanelSize";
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
  Info,
  Layers3,
  Library,
  ListTree,
  ListVideo,
  PanelRightClose,
  Settings,
  StickyNote,
} from "lucide-react";

export const WORKSPACE_RAIL_ITEMS: readonly WorkspaceRailItem[] = [
  { id: "playlist", label: "选集列表", icon: ListVideo },
  { id: "transcript", label: "文稿", icon: FileText },
  { id: "notes", label: "笔记", icon: StickyNote },
  { id: "chapters", label: "章节", icon: Layers3 },
  { id: "timeline", label: "时间轴", icon: ListTree },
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
        <TranscriptPanel
          onOpenResearch={onOpenResearch}
          trackControls={
            <Collapsible className="shrink-0">
              <PanelErrorBoundary scope="sidebar:transcript-tracks" panelLabel="音轨/字幕">
                <TrackMenus>
                  <CollapsibleTrigger
                    render={
                      <Button
                        variant="ghost"
                        size="icon"
                        className="ml-auto size-7 text-muted-foreground aria-expanded:text-ai"
                        aria-label="媒体信息"
                        title="媒体信息"
                      />
                    }
                  >
                    <Info />
                  </CollapsibleTrigger>
                </TrackMenus>
              </PanelErrorBoundary>
              <CollapsibleContent className="max-h-32 overflow-auto">
                <PanelErrorBoundary scope="sidebar:transcript-media" panelLabel="媒体信息">
                  <MediaInfoPanel />
                </PanelErrorBoundary>
              </CollapsibleContent>
            </Collapsible>
          }
        />
      );
    case "notes":
      return <NotesPanel />;
    case "chapters":
      return <ChaptersPanel />;
    case "timeline":
      return <TimelinePanel />;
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
  return (
    <TimelineMarkersProvider>
      <PlayerWorkspace />
    </TimelineMarkersProvider>
  );
}

function PlayerWorkspace() {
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
  const sidebarTab = useUiStore((s) => s.sidebarTab);
  const sidebarOpen = useUiStore((s) => s.sidebarOpen);
  const setSidebarOpen = useUiStore((s) => s.setSidebarOpen);
  const setSidebarTab = useUiStore((s) => s.setSidebarTab);
  const chatOpen = useChatUiStore((s) => s.chatOpen);
  const closeChat = useChatUiStore((s) => s.closeChat);
  const paired = usePairedWorkspace();
  const { horizontalRail, chat: pairedChatSize, ...panelSize } = useRightPanelSize(fullscreen, paired);
  const [settingsCategory, setSettingsCategory] =
    useState<SettingsCategoryId>("playback");
  const settingsWorkspace = isSettingsWorkspace(fullscreen, sidebarTab);
  const showSidebar = !settingsWorkspace && !fullscreen && sidebarOpen && (!chatOpen || paired);
  const showRightPanel = showSidebar || (!settingsWorkspace && chatOpen);
  const playerWorkspace = shouldRenderPlayerWorkspace(fullscreen, sidebarTab);
  const activeTab = WORKSPACE_RAIL_ITEMS.find((tab) => tab.id === sidebarTab);

  const ActiveTabIcon = activeTab?.icon;

  useEffect(() => {
    if (settingsWorkspace) closeChat();
  }, [closeChat, settingsWorkspace]);

  // Escape, the fullscreen toggle and other chat entry points all close the
  // same dock. Once closed, a new chat request should use the ordinary layout.
  useEffect(() => {
    if (!chatOpen && useUiStore.getState().paired) setSidebarOpen(true);
  }, [chatOpen, setSidebarOpen]);

  // Composition-layer only: jump to the existing online settings category.
  // Closing the chat follows the existing settings-workspace rule above.
  const openOnlineSettings = async () => {
    if (fullscreen) {
      await useUiStore.getState().setFullscreen(false);
      if (useUiStore.getState().fullscreen) return;
    }
    setSettingsCategory("online");
    setSidebarTab("settings");
  };

  return (
    <TooltipProvider delay={400}>
      {/* Tooltip delay is configured centrally for the desktop shell. */}
      <AppShell>
        <TrackControlsProvider>
          <div className={cn("relative flex min-h-0 flex-1 overflow-hidden", horizontalRail && "flex-col")}>
            {!fullscreen ? (
              <WorkspaceRail
                items={WORKSPACE_RAIL_ITEMS}
                horizontal={horizontalRail}
                paired={paired}
                activeTab={showSidebar || settingsWorkspace ? sidebarTab : null}
                onSelect={(tab) => {
                  if (showSidebar && tab === sidebarTab) setSidebarOpen(false);
                  else setSidebarTab(tab);
                }}
              />
            ) : null}
            <div className="flex min-h-0 min-w-0 flex-1 overflow-hidden max-workspace:flex-col">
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
                      "group/cinema relative flex min-h-0 min-w-0 flex-1 flex-col",
                      "has-[[data-seek-preview-placement=above],[data-resume-chip]]:[--preview-clearance:calc(2.5rem+var(--preview-image-height,0px))]",
                      "has-[[data-seek-frame]]:[--preview-image-height:clamp(4.5rem,14vh,6.75rem)]",
                    )}
                  >
                    <VideoSurface onOpenOnline={openOnlineSettings} />
                    <CompanionBar visible={playerWorkspace} />
                    <PlayerBar onOpenOnline={openOnlineSettings} />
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
                <RightPanelResizeHandle {...panelSize} label={paired ? "调整阅读面板宽度" : undefined} />
              ) : null}

              {showSidebar ? (
                <WorkspacePanelFrame
                  title={activeTab?.label ?? "工作区"}
                  icon={ActiveTabIcon ? <ActiveTabIcon className="size-4 text-ai" /> : null}
                  actions={
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      className="size-7 text-muted-foreground"
                      aria-label="收起工作区"
                      onClick={() => setSidebarOpen(false)}
                    >
                      <PanelRightClose />
                    </Button>
                  }
                  className="max-w-full shrink-0 max-workspace:h-[48%] max-workspace:w-full! max-workspace:border-t max-workspace:border-l-0"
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

              {pairedChatSize && (
                <RightPanelResizeHandle {...pairedChatSize} label="调整 AI 对话宽度" />
              )}
              <div
                className={showRightPanel ? "contents" : "hidden"}
                aria-hidden={!showRightPanel || undefined}
              >
                <ChatDock hidden={!showRightPanel} width={pairedChatSize?.width ?? panelSize.width} />
              </div>
            </div>
          </div>
        </TrackControlsProvider>
      </AppShell>
    </TooltipProvider>
  );
}
