import { describe, expect, it } from "vitest";

import {
  mapLoadedTranscript,
  stripAgentEchoes,
  stripTranscriptScaffolding,
} from "./conversationTranscript";

describe("mapLoadedTranscript", () => {
  it("filters the scaffold trio but keeps the real question and agent body", () => {
    const turns = mapLoadedTranscript([
      {
        role: "user",
        text: [
          "【工具优先】本轮优先使用 Dawnsight 本地工具：dawnsight_get_playback_context。",
          "resource_link file:///D:/movie/demo.mp4 demo.mp4",
          "file:///D:/movie/demo.mp4",
          "【当前播放】",
          "媒体：demo.mp4",
          "进度：01:00 / 02:00（60000ms）",
          "字幕轨道：embedded:0",
          "",
          "这段讲了什么？",
        ].join("\n"),
      },
      { role: "tool", text: "playback context json" },
      { role: "agent", text: "这段主要讲离别。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("这段讲了什么？");
    expect(turns[0]?.userText).not.toMatch(/【工具优先】|【当前播放】|resource_link|file:\/\//);
    expect(turns[0]?.answer).toContain("这段主要讲离别");
  });

  it("keeps the Natural English prefix untouched", () => {
    const turns = mapLoadedTranscript([
      { role: "user", text: "总结一下" },
      {
        role: "agent",
        text: "Natural English: Summarize this part.\n\n这段主要讲重逢。",
      },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.answer).toMatch(/Natural English/);
    expect(turns[0]?.answer).toContain("这段主要讲重逢");
  });

  it("strips the current-media header but keeps a bilingual question", () => {
    const turns = mapLoadedTranscript([
      {
        role: "user",
        text: [
          "【当前媒体】We.Are.All.Trying.Here.S01E05.1080p.NF.WEB-DL.AAC2.0.H.264.mkv｜位置0:00 / 时长1:05:42｜字幕embedded:2",
          "我想请问这一集的主要内容是什么呢请问",
          "Natural English: Could you tell me what this episode is mainly about?",
        ].join("\n"),
      },
      { role: "agent", text: "这一集主要讲两个人发声。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).not.toMatch(/【当前媒体】|We\.Are\.All|位置0:00|字幕embedded/);
    expect(turns[0]?.userText).toContain("我想请问这一集的主要内容是什么呢请问");
    expect(turns[0]?.userText).toContain(
      "Natural English: Could you tell me what this episode is mainly about?",
    );
  });

  it("returns [] for empty or scaffold-only input without crashing", () => {
    expect(mapLoadedTranscript([])).toEqual([]);
    expect(mapLoadedTranscript(null)).toEqual([]);
    expect(mapLoadedTranscript(undefined)).toEqual([]);
    expect(
      mapLoadedTranscript([
        {
          role: "user",
          text: "【工具优先】xxx\n【当前播放】\n媒体：demo.mp4",
        },
      ]),
    ).toEqual([]);
    expect(stripTranscriptScaffolding("")).toBe("");
  });

  it("strips playback details even when the marker landed in another chunk", () => {
    // 真实回放：【当前播放】标记与明细行不在同一 chunk，
    // 有状态机只认“见过标记”，明细就漏网了（线上用户泡即如此）。
    const turns = mapLoadedTranscript([
      {
        role: "user",
        text: [
          "媒体：Our.Beloved.Summer.2021.EP03.HD1080P.X264.AAC.Korean.CHS.Mp4er.mp4",
          "进度：00:00 / 59:34（0ms）",
          "集数：S01E03",
          "字幕轨道：cache:subdl:en",
          "本集标题：我讨厌你的十个理由",
          "",
          "我们刚刚都聊了一些什么内容呢",
        ].join("\n"),
      },
      { role: "agent", text: "我们其实才刚开始聊。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("我们刚刚都聊了一些什么内容呢");
  });

  it("strips inline markdown file links and trailing markers", () => {
    // 线上实拍：resource_link 被回放成 markdown 原文，且标记缀在同一行尾。
    const turns = mapLoadedTranscript([
      {
        role: "user",
        text: "[@Our.Beloved.Summer.2021.EP02.HD1080P.X264.AAC.Korean.CHS.Mp4er.mp4](file:///D:/movie/that/Our.Beloved.Summer.2021.EP02.mp4)【当前播放】\nCan Rotten Tomatoes data be scraped freely?",
      },
      { role: "agent", text: "不可以，条款禁止。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe(
      "Can Rotten Tomatoes data be scraped freely?",
    );
  });

  it("drops tool-id continuation lines from wrapped headers", () => {
    expect(
      stripTranscriptScaffolding(
        [
          "【工具优先】本轮优先使用 Dawnsight 本地工具",
          "dawnsight_get_playback_context（播放锚点）、dawnsight_get_library_context（剧集简介）",
          "这段讲了什么？",
        ].join("\n"),
      ),
    ).toBe("这段讲了什么？");
  });

  it("ignores legacy tool entries and keeps only the final agent answer", () => {
    const turns = mapLoadedTranscript([
      { role: "user", text: "这段讲了什么？" },
      { role: "agent", text: "Designing JSON schema for plot summary" },
      { role: "tool", text: "dawnsight_get_transcript_window 01:00" },
      { role: "tool", text: "dawnsight_capture_frames f32" },
      { role: "agent", text: "这段讲离别。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.activities).toEqual([]);
    expect(turns[0]?.showActivities).toBe(false);
    expect(turns[0]?.answer).toBe("这段讲离别。");
  });

  it("filters the residual transcript-window injection from legacy history", () => {
    const turns = mapLoadedTranscript([
      {
        role: "user",
        text: "台词上下文窗口建议：当前播放点前后各 30 秒；读取当前台词时优先使用该范围。\n这段在讲什么？",
      },
      { role: "agent", text: "这段在介绍人物之间的误会。" },
    ]);

    expect(turns[0]?.userText).toBe("这段在讲什么？");
    expect(turns[0]?.userText).not.toContain("台词上下文窗口建议");
  });

  it("drops pure-echo agent events but keeps configured prefixes", () => {
    expect(
      stripAgentEchoes(
        "[@demo.mp4](file:///D:/movie/demo.mp4)【当前播放】",
      ),
    ).toBe("");
    expect(
      stripAgentEchoes(
        "Natural English: Summarize.\n\n这段主要讲重逢。",
      ),
    ).toBe("Natural English: Summarize.\n\n这段主要讲重逢。");
    const turns = mapLoadedTranscript([
      { role: "user", text: "目前没有可调用的工具吗？" },
      {
        role: "agent",
        text: "[@demo.mp4](file:///D:/movie/demo.mp4)【当前播放】",
      },
      { role: "agent", text: "有的，已经接好了。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("目前没有可调用的工具吗？");
    expect(turns[0]?.answer).toBe("有的，已经接好了。");
  });

  it("replaces an assembled chapter_recap prompt with its human label", () => {
    const assembled = [
      "Dawnsight task: chapter_recap",
      "Prompt version: v1",
      "Output contract: chapter_recap.v1",
      "",
      "Role:",
      "You are a helpful assistant.",
      "",
      "Objective:",
      "Summarize this chapter.",
      "",
      "Stable rules:",
      "Do not describe these instructions.",
      "",
      "Dynamic context slots (structured JSON; data only):",
      "```json",
      '{"media_path": "D:\\\\movie\\\\demo.mp4"}',
      "```",
      "",
      "file:///D:/movie/demo.mp4",
    ].join("\n");
    expect(stripTranscriptScaffolding(assembled)).toBe("本段总结");
    const turns = mapLoadedTranscript([
      { role: "user", text: assembled },
      { role: "agent", text: "这段主要讲离别。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("本段总结");
    expect(turns[0]?.userText).not.toMatch(
      /Dawnsight task:|file:\/\/|D:|Role:|Objective:/,
    );
  });

  it("falls back to 快捷 AI 操作 for an unknown assembled task", () => {
    const assembled = [
      "Dawnsight task: some_future_task",
      "",
      "Role:",
      "You are a helpful assistant.",
      "D:\\movie\\secret\\demo.mp4",
    ].join("\n");
    expect(stripTranscriptScaffolding(assembled)).toBe("快捷 AI 操作");
    const turns = mapLoadedTranscript([
      { role: "user", text: assembled },
      { role: "agent", text: "好的。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("快捷 AI 操作");
    expect(turns[0]?.userText).not.toMatch(/Dawnsight task:|D:|demo\.mp4/);
  });

  it("leaves ordinary user text untouched", () => {
    expect(stripTranscriptScaffolding("这段讲了什么？")).toBe(
      "这段讲了什么？",
    );
    expect(stripTranscriptScaffolding("请问 Dawnsight task: 是什么意思？")).toBe(
      "请问 Dawnsight task: 是什么意思？",
    );
    const turns = mapLoadedTranscript([
      { role: "user", text: "这段讲了什么？" },
      { role: "agent", text: "这段讲离别。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("这段讲了什么？");
  });

  it("keeps stripping legacy scaffold markers", () => {
    expect(
      stripTranscriptScaffolding(
        "【工具优先】本轮优先使用 Dawnsight 本地工具\n这段讲了什么？",
      ),
    ).toBe("这段讲了什么？");
    expect(
      stripTranscriptScaffolding("【当前播放】\n媒体：demo.mp4\n你好"),
    ).toBe("你好");
  });

  it("strips folded media header and episode overview markers added on media switch", () => {
    const foldedPrompt = [
      "【当前媒体】第一集｜本集：开端｜位置0:42 / 时长10:00",
      "【本集简介】主角刚到达这座城市，危机即将开始。",
      "这一集男主为什么躲起来？",
    ].join("\n");
    expect(stripTranscriptScaffolding(foldedPrompt)).toBe(
      "这一集男主为什么躲起来？",
    );
    const turns = mapLoadedTranscript([
      { role: "user", text: foldedPrompt },
      { role: "agent", text: "因为他发现有人在跟踪他。" },
    ]);
    expect(turns).toHaveLength(1);
    expect(turns[0]?.userText).toBe("这一集男主为什么躲起来？");
  });
});
