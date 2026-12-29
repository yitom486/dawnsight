import { LibrarySettingsPanel } from "@/features/library";
import { SubtitleWorkshopPanel } from "@/features/transcript";
import { OnlineResourceSettingsPanel } from "@/features/ytdl";

import { AiAutomationSettingsPanel } from "./AiAutomationSettingsPanel";
import { PlaybackInterfaceSettingsPanel } from "./PlaybackInterfaceSettingsPanel";

import { SETTINGS_CATEGORIES, type SettingsCategoryId } from "@/layouts/SettingsWorkspaceFrame";

export type { SettingsCategoryId } from "@/layouts/SettingsWorkspaceFrame";

function SettingsCategoryPanel({ category }: { category: SettingsCategoryId }) {
  switch (category) {
    case "playback":
      return <PlaybackInterfaceSettingsPanel />;
    case "subtitle":
      return <SubtitleWorkshopPanel />;
    case "library":
      return <LibrarySettingsPanel />;
    case "online":
      return <OnlineResourceSettingsPanel />;
    case "automation":
      return <AiAutomationSettingsPanel />;
  }
}

export type SettingsContentProps = {
  category?: SettingsCategoryId;
};

/** Mount only the active feature so other categories do not start queries or listeners. */
export function SettingsContent({ category = "playback" }: SettingsContentProps) {
  const active = SETTINGS_CATEGORIES.find(({ id }) => id === category);
  return (
    <section aria-labelledby={`settings-category-${category}`} className="mx-auto w-full max-w-4xl text-sm">
      <h2 id={`settings-category-${category}`} className="mb-5 text-lg font-semibold">
        {active?.label}
      </h2>
      <SettingsCategoryPanel category={category} />
    </section>
  );
}
