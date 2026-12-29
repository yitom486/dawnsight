import { describe, expect, it } from "vitest";

import {
  buildAnchoredVideoPromptContext,
  buildVideoPromptContext,
} from "./context";

describe("buildVideoPromptContext", () => {
  it("includes media identity, timing, and subtitle choice", () => {
    const ctx = buildVideoPromptContext({
      mediaPath: "D:\\videos\\demo.mp4",
      positionMs: 1500,
      durationMs: 60_000,
      subtitleChoiceId: "embedded:0",
      transcriptWindowRadiusSec: 60,
    });

    expect(ctx?.mediaTitle).toBe("demo.mp4");
    expect(ctx?.subtitleChoiceId).toBe("embedded:0");
    expect(ctx?.transcriptWindowRadiusSec).toBe(60);
  });

  it("uses resolved online title instead of the URL tail", () => {
    const ctx = buildVideoPromptContext({
      mediaPath: "https://www.youtube.com/watch?v=demo",
      mediaTitle: "Resolved video title",
    });

    expect(ctx?.mediaTitle).toBe("Resolved video title");
  });
});

describe("buildAnchoredVideoPromptContext", () => {
  it("rebuilds the context at the typing anchor while preserving normalization", () => {
    const base = buildVideoPromptContext({
      mediaPath: "  D:\\videos\\demo.mp4  ",
      mediaTitle: "  Demo  ",
      positionMs: 9_000,
      durationMs: 60_000,
      subtitleChoiceId: "  embedded:0  ",
      transcriptWindowRadiusSec: 60,
    });

    const anchored = buildAnchoredVideoPromptContext({
      base,
      focus: {
        origin: "typing", positionMs: 1_500, mediaPath: base?.mediaPath ?? null,
        mediaVersion: "v1", subtitleChoiceId: "embedded:0", subtitleDelayMs: -300, audioStreamIndex: 2,
      },
      durationMs: 60_000,
    });

    expect(anchored).toMatchObject({ positionMs: 1_500, mediaVersion: "v1", subtitleDelayMs: -300, audioStreamIndex: 2 });
    expect(anchored?.mediaPath).toBe("D:\\videos\\demo.mp4");
    expect(anchored?.mediaTitle).toBe("Demo");
    expect(anchored?.durationMs).toBe(60_000);
    expect(anchored?.subtitleChoiceId).toBe("embedded:0");
    expect(anchored?.transcriptWindowRadiusSec).toBe(60);
  });
});
