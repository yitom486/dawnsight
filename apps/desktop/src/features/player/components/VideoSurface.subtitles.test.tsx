import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { usePlayerStore } from "../store";
import { useTrackStore } from "../trackStore";
import { VideoSurface } from "./VideoSurface";

vi.mock("../hooks/useVideoSurface", () => ({
  useVideoSurface: () => ({ surfaceRef: null, underlayActive: true, showEmpty: false }),
}));
vi.mock("./PlayerWelcome", () => ({ PlayerWelcome: () => null }));

afterEach(() => {
  cleanup();
  usePlayerStore.setState(usePlayerStore.getInitialState());
  useTrackStore.setState(useTrackStore.getInitialState());
  localStorage.clear();
});

it("hides immediately and stays hidden when a native delta arrives late", () => {
  usePlayerStore.setState({
    currentFile: "episode.mkv",
    status: "Paused",
    activeSubtitles: ["第一句"],
  });
  useTrackStore.setState({ subtitleVisible: true, subtitleChoiceId: "embedded:2" });
  const view = render(<VideoSurface onOpenOnline={() => {}} />);
  const overlay = () => view.container.querySelector('[data-slot="subtitle-overlay"]');
  expect(overlay()?.textContent).toBe("第一句");
  act(() => useTrackStore.getState().setSubtitleVisible(false));
  expect(overlay()).toBeNull();
  act(() => usePlayerStore.getState().applyEvent({
    type: "SubtitlesChanged", payload: { lines: ["迟到的字幕"] },
  }));
  expect(overlay()).toBeNull();
  expect(useTrackStore.getState().subtitleChoiceId).toBe("embedded:2");
});

function startAss() {
  const text = "<b onclick='x'>東京</b>";
  const line = {
    alignment: 7, opacity: 0.5, layer: 1, left: 0, right: 0, vertical: 0,
    position: { x: 64, y: 36 },
    runs: [{
      text, font: 'Bad";url(x)', size: 24, bold: true, italic: true, underline: true,
      strikeout: false, color: 0xff0000ff, outlineColor: 255, shadowColor: 255, outline: 2, shadow: 1,
    }],
  };
  const ass = { width: 640, height: 360, videoAspect: 16 / 9, lines: [line] };
  usePlayerStore.setState({ currentFile: "episode.mkv", status: "Paused", playlist: ["episode.mkv", "next.mkv"] });
  useTrackStore.setState({ subtitleVisible: true, subtitleChoiceId: "embedded:2" });
  const view = render(<VideoSurface onOpenOnline={() => {}} />);
  const apply = (lines: string[], frame?: typeof ass) => act(() =>
    usePlayerStore.getState().applyEvent({ type: "SubtitlesChanged", payload: { lines, ass: frame } }));
  apply([text], ass);
  const rich = () => view.container.querySelector<HTMLElement>('[data-renderer="ass"]');
  const overlay = () => view.container.querySelector<HTMLElement>('[data-slot="subtitle-overlay"]');
  return { apply, ass, line, text, rich, overlay };
}

it("paints style deltas on identical text, preserving literal text and filtering font labels", () => {
  const { apply, ass, line, text, rich } = startAss();
  expect(rich()?.querySelector("b")).toBeNull();
  expect(rich()?.textContent).toBe(text);
  expect(rich()?.querySelector("span")?.style.fontFamily).toBe("sans-serif");
  expect(rich()?.querySelector("span")?.style.fontStyle).toBe("italic");
  expect(rich()?.querySelector("div")?.style.left).toBe("10%");
  expect(rich()?.querySelector("p")?.style.opacity).toBe("0.5");
  apply([text], { ...ass, lines: [{ ...line, opacity: 1, position: { x: 128, y: 36 } }] });
  expect(rich()?.querySelector("div")?.style.left).toBe("20%");
  expect(rich()?.querySelector("p")?.style.opacity).toBe("1");
});

it("restores plain captions on invalid layout, old events and user override", () => {
  const { apply, ass, text, rich, overlay } = startAss();
  for (const invalid of [{ ...ass, width: 0 }, { ...ass, lines: [] }, { ...ass, videoAspect: NaN }]) {
    apply([text], invalid);
    expect(rich()).toBeNull();
    expect(overlay()?.textContent).toBe(text);
  }
  apply(["other"], ass);
  expect(rich()).toBeNull();
  expect(overlay()?.textContent).toBe("other");
  apply([text], ass);
  act(() => useTrackStore.getState().setCaptionStyle({ useAss: false }));
  expect(rich()).toBeNull();
  expect(overlay()?.textContent).toBe(text);
  act(() => useTrackStore.getState().setCaptionStyle({ useAss: true }));
  expect(rich()).not.toBeNull();
  apply(["SRT"]);
  expect(rich()).toBeNull();
  expect(usePlayerStore.getState().activeAss).toBeNull();
  expect(overlay()?.textContent).toBe("SRT");
});

it("clears both representations on file change and hides both immediately", () => {
  const { rich, overlay } = startAss();
  expect(rich()).not.toBeNull();
  act(() => useTrackStore.getState().setSubtitleVisible(false));
  expect(overlay()).toBeNull();
  act(() => usePlayerStore.getState().applyEvent({
    type: "FileLoaded", payload: { path: "next.mkv", durationMs: 1000 },
  }));
  act(() => useTrackStore.getState().setSubtitleVisible(true));
  expect(overlay()).toBeNull();
  expect(usePlayerStore.getState().activeAss).toBeNull();
});

it("keeps accessible text while suppressing a second overlay only after native presentation", () => {
  const { text, ass, apply, rich, overlay } = startAss();
  act(() => usePlayerStore.getState().applyEvent({
    type: "SubtitlesChanged", payload: { lines: [text], native: true },
  }));
  expect(overlay()).toBeNull();
  expect(usePlayerStore.getState().activeSubtitles).toEqual([text]);
  apply([text], ass);
  expect(rich()?.textContent).toBe(text);
  act(() => usePlayerStore.getState().applyEvent({
    type: "SubtitlesChanged", payload: { lines: [text], native: true },
  }));
  act(() => useTrackStore.getState().setCaptionStyle({ useAss: false }));
  expect(overlay()?.textContent).toBe(text);
  act(() => usePlayerStore.getState().applyEvent({ type: "StateChanged", payload: { status: "Idle" } }));
  expect(usePlayerStore.getState().nativeAss).toBe(false);
  expect(overlay()).toBeNull();
});
