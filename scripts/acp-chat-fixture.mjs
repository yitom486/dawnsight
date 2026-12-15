import os from "node:os";
import path from "node:path";

export function snapshotFixture() {
  const subtitleChoiceId = "online:e2e-fixture";
  return {
    schemaVersion: 5,
    anchor: {
      mediaPath: path.join(os.tmpdir(), "dawnsight-mcp-e2e-fixture.mp4"),
      mediaTitle: "Dawnsight MCP priority fixture",
      libraryRoot: null,
      groupKey: null,
      season: 1,
      episode: 2,
      positionMs: 60000,
      durationMs: 120000,
      sentAtMs: Date.now(),
      subtitleChoiceId,
    },
    currentEpisode: {
      season: 1,
      episode: 2,
      title: "MCP priority fixture",
      overview: "用于验证 Agent 会先读取 Dawnsight 上下文，而不是搜索网络。",
    },
    library: null,
    session: { turn: 1, mediaPath: "fixture", libraryWarmedTurn: 1, libraryWarmEvery: 5 },
    capabilities: {
      visionCapable: false,
      subtitleWorkshopEnabled: false,
      videoAnnotationsEnabled: true,
    },
    online: {
      mediaId: "e2e-fixture",
      title: "Dawnsight MCP priority fixture",
      durationMs: 120000,
      webpageUrl: "https://example.invalid/dawnsight-mcp-e2e",
      extractor: "fixture",
      chapters: [],
      subtitles: [{
        id: subtitleChoiceId,
        source: "Embedded",
        label: "Fixture transcript",
        supported: true,
        streamIndex: null,
        externalPath: null,
        codecName: "webvtt",
        language: "en",
      }],
      transcript: {
        sourcePath: "online-cache",
        choiceId: subtitleChoiceId,
        streamIndex: null,
        language: "en",
        codecName: "webvtt",
        cues: [{
          index: 0,
          startMs: 59000,
          endMs: 61000,
          text: "The fixture verifies that Dawnsight transcript context is available.",
        }],
      },
    },
    updatedAtMs: Date.now(),
  };
}
