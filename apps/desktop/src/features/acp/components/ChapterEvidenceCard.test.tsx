import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usePlayerStore } from "@/features/player";
import { canSeekEvidence, localEvidenceSource, parseChapterEvidence, parseEvidenceRange } from "../chapterEvidence";
import ChapterEvidenceCard from "./ChapterEvidenceCard";

const source = "/videos/one.mp4";
const initial = usePlayerStore.getState();
const answer = JSON.stringify({
  version: "chapter_recap.v1", chapter: { title: "开场" }, summary: "这一段涉及选择。",
  evidence: [
    { text: "第一条", ref: "[01:20]-[01:22]" },
    { text: "他集", ref: "[第2集 · 00:20]" },
    { text: "<strong>纯文本</strong>", ref: "[09:00]" },
  ],
  uncertainty: ["字幕不完整"],
});
afterEach(() => { cleanup(); usePlayerStore.setState(initial); });

describe("chapter evidence", () => {
  it("rejects ordinary replies, malformed JSON, drifted task ids and invalid ranges", () => {
    for (const raw of ["普通回复", "{broken", answer.replace("chapter_recap", "plot_summary")]) {
      expect(parseChapterEvidence(raw)).toBeNull();
    }
    expect(parseEvidenceRange("[01:20]-[01:19]")).toBeNull();
    expect(parseEvidenceRange("[第2集 · 00:20]")).toBeNull();
    expect(parseEvidenceRange("[01:20]-[01:22]")).toEqual({ startMs: 80000, endMs: 82000 });
    expect(localEvidenceSource("https://media.example/watch?token=secret")).toBeUndefined();
    expect(localEvidenceSource("/videos/bad\u0007.mp4")).toBeUndefined();
    expect(localEvidenceSource("C:\\video\\one.mp4")).toBe("C:\\video\\one.mp4");
    const row = parseChapterEvidence(answer)!.rows[0];
    expect(canSeekEvidence(source, source, 81_000, row)).toBe(false);
  });

  it("renders via the shared GenUI card and only seeks within the originating video", () => {
    const seek = vi.fn().mockResolvedValue(undefined);
    usePlayerStore.setState({ currentFile: source, durationMs: 200_000, seek });
    render(<ChapterEvidenceCard id="turn-1" source={source} evidence={parseChapterEvidence(answer)!} />);
    expect(screen.getByTestId("gen-ui-card")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /放大/ })).not.toBeInTheDocument();
    expect(screen.getByText("待确认：字幕不完整")).toBeInTheDocument();
    expect(screen.getByText("<strong>纯文本</strong>")).toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: /^跳转到/ })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "跳转到 [01:20]-[01:22]" }));
    expect(seek).toHaveBeenCalledWith(80000);
  });

  it("does not offer a jump when media identity was not recorded or differs", () => {
    usePlayerStore.setState({ currentFile: "/videos/two.mp4", durationMs: 200_000 });
    const evidence = parseChapterEvidence(answer)!;
    const view = render(<ChapterEvidenceCard id="old-1" evidence={evidence} />);
    expect(screen.queryByRole("button", { name: /^跳转到/ })).not.toBeInTheDocument();
    view.rerender(<ChapterEvidenceCard id="old-1" source={source} evidence={evidence} />);
    expect(screen.queryByRole("button", { name: /^跳转到/ })).not.toBeInTheDocument();
  });
});
