import { beforeEach, describe, expect, it } from "vitest";

import { clientSettingsFromStore, mergeAcpSettings, useAcpSettingsStore } from "./acpSettingsStore";
import { transcriptWindowRadiusSec } from "./types";

beforeEach(() => {
  localStorage.clear();
  useAcpSettingsStore.setState({
    permissionMode: "auto",
    thinkingLevel: "minimal",
    agentMode: "default",
    visionCapable: false,
    modelId: "",
    reasoningEffort: "",
    transcriptWindowPreset: "standard",
  });
});

describe("useAcpSettingsStore", () => {
  it("scopes video consent to this profile and does not persist it", () => {
    const { getState } = useAcpSettingsStore;
    getState().patchSettings({ visionCapable: true, allowVideoClips: true });
    expect(clientSettingsFromStore(getState()).allowVideoClips).toBe(true);
    expect(localStorage.getItem("dawnsight-acp-settings")).not.toContain("allowVideoClips");
    getState().patchSettings({ visionCapable: false });
    expect(clientSettingsFromStore(getState()).allowVideoClips).toBe(false);
    getState().selectModelProfile("pi-native", "codex");
    expect(getState().allowVideoClips).toBeUndefined();
  });

  it("persists model and reasoning selections", () => {
    useAcpSettingsStore.getState().patchSettings({
      modelId: "gpt-5.6-luna",
      reasoningEffort: "medium",
      permissionMode: "ask",
      agentMode: "plan",
      thinkingLevel: "verbose",
    });

    const raw = localStorage.getItem("dawnsight-acp-settings");
    expect(raw).toBeTruthy();
    const parsed = JSON.parse(raw!) as {
      state: {
        modelId: string;
        reasoningEffort: string;
        permissionMode: string;
        agentMode: string;
        thinkingLevel: string;
      };
    };

    expect(parsed.state.modelId).toBe("gpt-5.6-luna");
    expect(parsed.state.reasoningEffort).toBe("medium");
    expect(parsed.state.permissionMode).toBe("ask");
    expect(parsed.state.agentMode).toBe("plan");
    expect(parsed.state.thinkingLevel).toBe("verbose");
  });

  it("uses the standard transcript window and maps all presets", () => {
    expect(useAcpSettingsStore.getState().transcriptWindowPreset).toBe("standard");
    expect(transcriptWindowRadiusSec("compact")).toBe(15);
    expect(transcriptWindowRadiusSec("standard")).toBe(30);
    expect(transcriptWindowRadiusSec("expanded")).toBe(60);
  });

  it("keeps the normalized preset when a partial patch omits it", () => {
    useAcpSettingsStore.getState().patchSettings({ modelId: "gpt-5.6-luna" });

    expect(useAcpSettingsStore.getState().transcriptWindowPreset).toBe("standard");
  });

  it("merges legacy persisted settings with a compatible default", () => {
    const merged = mergeAcpSettings(
      { permissionMode: "ask", transcriptWindowPreset: "unexpected" },
      useAcpSettingsStore.getState(),
    );

    expect(merged.permissionMode).toBe("ask");
    expect(merged.transcriptWindowPreset).toBe("standard");
    expect(merged.codeMode).toBe("auto");
  });

  it("persists codeMode preference and normalizes unknown values to auto", () => {
    useAcpSettingsStore.getState().patchSettings({ codeMode: "off" });
    expect(clientSettingsFromStore(useAcpSettingsStore.getState()).codeMode).toBe("off");
    const raw = localStorage.getItem("dawnsight-acp-settings");
    expect(raw).toContain('"codeMode":"off"');

    const merged = mergeAcpSettings(
      { codeMode: "on" as never },
      useAcpSettingsStore.getState(),
    );
    expect(merged.codeMode).toBe("auto");
  });
});
