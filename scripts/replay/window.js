// Loaded only by the isolated test server, before React hydrates its stores.
(() => {
  const { path, phase } = window.fixture;
  // Never seed a normal browser profile or overwrite existing desktop data.
  if (!window.__TAURI_INTERNALS__ || (phase === "play" && localStorage.length > 0)) return;
  const report = (body) => fetch("/", { method: "POST", headers: { "X-Replay-Test": window.fixture.token }, body });
  const state = () => window.__TAURI_INTERNALS__.invoke("player_get_state");
  const button = (label) => document.querySelector('button[aria-label="' + label + '"]');
  const byText = (text) => [...document.querySelectorAll("button")].find(b => b.textContent.includes(text));
  const delay = (ms) => new Promise(resolve => setTimeout(resolve, ms));
  async function wait(name, probe, timeout = 14000) {
    const start = performance.now();
    while (performance.now() - start < timeout) {
      const result = await probe();
      if (result) return result;
      await delay(60);
    }
    throw Error("Timeout waiting for " + name);
  }
  if (phase === "play") {
    localStorage.setItem("dawnsight-session", JSON.stringify({
      state: { lastPath: path, lastPositionMs: 16000, updatedAt: Date.now() }, version: 0,
    }));
  }
  function check(ok, name) {
    if (!ok) throw Error(name);
  }
  const key = (code) => window.dispatchEvent(new KeyboardEvent("keydown", { code, key: code, bubbles: true, cancelable: true }));
  const near = (ms, target) => Math.abs(ms - target) < 200;
  async function atRest(target) {
    await wait("paused at " + target, async () => {
      const s = await state();
      return !s.replay && s.status === "Paused" && near(s.currentTimeMs, target);
    });
  }
  async function start() {
    const action = await wait("enabled replay", () => {
      const b = byText("看原片");
      return b && !b.disabled && b;
    });
    action.click();
    await wait("first cue", async () => {
      const s = await state();
      return s.replay?.index === 0 && s.currentTimeMs >= 8000 && s.currentTimeMs < 10000;
    });
  }
  async function run() {
    await report("starting " + phase);
    await wait("paused video", async () => {
      const s = await state();
      return s.currentFile === path && s.status === "Paused" && s.durationMs > 30000;
    });
    const anchor = phase === "play" ? 16000 : 21000;
    await atRest(anchor);
    await report("check paused restore " + anchor);
    button("文稿").click();
    await wait("fixture subtitle selected", () => byText("first.srt"));
    button("打开 AI 对话").click();
    await wait("agent connection", () => document.body.innerText.includes("已连接"));
    if (phase === "reopen") {
      await wait("chat history", () => document.body.innerText.includes("两句台词互相矛盾"));
      check(!byText("看原片"), "restored replay permission");
      await report("check history without stale replay");
    }
    const composer = await wait("chat input", () => document.querySelector("textarea:not(:disabled)"));
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set;
    setter.call(composer, "请引用两句台词");
    composer.dispatchEvent(new Event("input", { bubbles: true }));
    await delay(100);
    composer.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true }));
    await wait("two verified cues", () => byText("看原片 · 2 段"));
    const answer = await state();
    check(answer.status === "Paused" && !answer.replay && near(answer.currentTimeMs, anchor), "autoplay");
    await report("check answer did not play");
    await delay(750);
    if (phase === "play") {
      key("ArrowRight");
      await atRest(21000);
      await delay(350);
      await start();
      check(near((await state()).replay.returnMs, 21000), "wrong click position");
      await wait("second cue", async () => {
        const s = await state();
        return s.replay?.index === 1 && s.currentTimeMs >= 3000 && s.currentTimeMs < 5000;
      });
      await atRest(21000);
      await report("check two cues and return");
      await start();
      (await wait("cancel", () => byText("结束并返回"))).click();
      await atRest(21000);
      await report("check cancel");
      await report("expire");
      (await wait("enabled offer", () => !byText("看原片")?.disabled && byText("看原片"))).click();
      await wait("stale cue refusal", () => document.body.innerText.includes("原始证据已失效"));
      await atRest(21000);
      await report("check edited subtitles refused");
      await report("restore");
      await start();
      await delay(350);
      const saved = (name) => JSON.parse(localStorage.getItem(name)).state;
      check(near(saved("dawnsight-session").lastPositionMs, 21000), "session clobbered");
      check(near(saved("dawnsight-playback-progress").byPath[path].positionMs, 21000), "progress clobbered");
      check(Boolean((await state()).replay), "not closing during replay");
      await report("check close during replay");
    } else {
      await start();
      key("ArrowRight");
      await wait("manual takeover", async () => {
        const s = await state();
        return !s.replay && s.currentTimeMs > 12000 && s.currentTimeMs < 16000;
      });
      await delay(2200);
      check((await state()).currentTimeMs < 20000, "late return after manual seek");
      await report("check manual takeover");
      await start();
      key("KeyF");
      const fullscreen = () => window.__TAURI_INTERNALS__.invoke("plugin:window|is_fullscreen", { label: "main" });
      await wait("fullscreen", fullscreen);
      await delay(150);
      window.dispatchEvent(new MouseEvent("mousemove", {clientY: window.innerHeight - 5}));
      await delay(450);
      const track = document.querySelector('[data-slot="seek-track"] [data-slot="slider-track"]');
      const rect = track.getBoundingClientRect();
      check(rect.width > 50 && rect.top > 0 && rect.bottom <= window.innerHeight && (await state()).replay, "fullscreen track unavailable during replay");
      function pointer(type, ratio) {
        track.dispatchEvent(new PointerEvent(type, {
          bubbles: true, cancelable: true, pointerId: 0, pointerType: "mouse",
          buttons: type === "pointerup" ? 0 : 1, isPrimary: true,
          clientX: rect.left + rect.width * ratio, clientY: rect.top + rect.height / 2,
        }));
      }
      const beforeDrag = (await state()).replay.returnMs;
      pointer("pointerdown", 0.4);
      await delay(800);
      const saved = JSON.parse(localStorage.getItem("dawnsight-session")).state;
      check(near(saved.lastPositionMs, beforeDrag), "drag preview overwrote playback progress");
      pointer("pointermove", 0.75);
      await delay(80);
      pointer("pointerup", 0.75);
      await wait("fullscreen seek", async () => {
        const s = await state();
        return !s.replay && Math.abs(s.currentTimeMs - 30000) < 1200;
      });
      await delay(2400);
      check((await state()).currentTimeMs >= 29000, "late return after drag");
      key("Escape");
      await wait("leave fullscreen", async () => !(await fullscreen()));
      await report("check fullscreen drag");
      const archive = (scopeMode) => window.__TAURI_INTERNALS__.invoke("story_archive_get", {
        mediaPath: path, positionMs: 15000, scopeMode,
      });
      const initial = await archive("strict");
      check(initial.coverage.watchedMs >= 2000, "missing current coverage");
      await report("seed " + initial.seriesStableId);
      const titles = (data) => data.claims.map(c => c.title).sort().join(",");
      check(titles(await archive("strict")) === "early", "strict archive exposed unseen evidence");
      const rewatch = await archive("rewatch");
      check(titles(rewatch) === "early,later", "rewatch did not preserve gaps");
      check(!rewatch.claims.find(c => c.title === "early").occurred, "revealed skipped occurrence");
      check(rewatch.claims.find(c => c.title === "later").occurred.positionMs === 14000, "missing watched occurrence");
      check(titles(await archive("full_series")) === "early,later,replay,skipped", "fixture incomplete");
      await report("check strict and rewatch evidence");
      key("Space");
      await wait("pause after drag", async () => (await state()).status === "Paused");
      const paused = await state();
      const beforeSeek = paused.currentTimeMs;
      const invoke = (command, args) => window.__TAURI_INTERNALS__.invoke(command, args);
      const source = {
        mediaPath: path, seriesStableId: initial.seriesStableId,
        choiceId: "sidecar:" + path.replace(/\.mp4$/, ".srt"),
        revision: paused.revision, positionMs: beforeSeek,
      };
      const lines = await invoke("story_knowledge_cues", { source });
      check(lines.map(c => c.startMs).join() === "31000,14000", "candidate scope");
      const seeded = await archive("strict");
      const fact = seeded.claims.find(c => c.title === "early");
      const mark = (name, line) => invoke("story_knowledge_record", {
        input: {
          source, claimId: fact.id, title: fact.title, summary: fact.summary,
          predicate: fact.predicate, entityId: seeded.entities.find(e => e.displayName === name).id,
          name, line,
        },
      });
      const witnesses = async scope => (await archive(scope)).claims.find(c => c.id === fact.id).knownBy;
      await mark("小何", lines[0]);
      await mark("小林", lines[1]);
      let rejected = false;
      try {
        await mark("小林", { startMs: 20000, endMs: 20500, quote: "跳过的秘密。" });
      } catch (e) { rejected = e.code === "InvalidInput"; }
      check(rejected, "unwatched knowledge accepted");
      const knownAt = async scope => (await witnesses(scope)).map(m => m.name + m.knownByMs).join();
      check(await knownAt("strict") === "小林14650", "later knowledge leaked");
      check(await knownAt("up_to_anchor") === "小林14650", "knowledge used lookahead");
      check(await knownAt("rewatch") === "小林14650,小何31650", "wrong rewatch knowledge");
      await report("change witness");
      check(await knownAt("full_series") === "小林14650", "changed subtitle survived");
      await report("restore");
      const restored = await witnesses("rewatch");
      check(restored.length === 2 && restored[1].quote === "有人开门。", "lost annotation after restoring source");
      await invoke("story_knowledge_remove", { mediaPath: path, seriesStableId: source.seriesStableId, id: restored[1].id });
      check(await knownAt("rewatch") === "小林14650", "removal affected another character");
      await report("check character knowledge, skipped scene, source edits and removal");
      key("ArrowLeft");
      await atRest(beforeSeek - 5000);
      const questionAt = (await state()).currentTimeMs;
      button("已看问答").click();
      await wait("strict chat", () => byText("严格"));
      check(!document.body.innerText.includes("两句台词互相矛盾"), "old chat visible");
      const ask = async (text) => {
        const input = await wait("watched composer", () => document.querySelector("textarea:not(:disabled)"));
        setter.call(input, text);
        input.dispatchEvent(new Event("input", { bubbles: true }));
        await delay(100);
        input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true }));
      };
      await ask("严格提问");
      await wait("strict quote", () => byText("门铃响了"));
      check(!byText("有人开门") && !byText("签收单"), "strict evidence leaked");
      await ask("中断测试");
      const marked = async name => (await fetch("/" + name, {
        headers: { "X-Replay-Test": window.fixture.token },
      })).status === 204;
      await wait("pending ACP turn", () => marked("waiting"));
      byText("取消提问").click();
      await wait("peer received interrupt", () => marked("interrupted"));
      await wait("watched question stopped", () => document.body.innerText.includes("已取消 AI 会话"));
      await report("check watched turn interrupt delivered to peer");
      await ask("伪造卡片");
      await wait("forged card refused", () => document.body.innerText.includes("回答未通过台词核验"));
      check(!document.body.innerText.includes("不能显示的文本"), "raw output leaked");
      byText("二刷").click();
      await wait("rewatch mode", () => byText("二刷")?.getAttribute("aria-pressed") === "true");
      await ask("二刷提问");
      await wait("rewatch quote", () => byText("有人开门"));
      await atRest(questionAt);
      byText("有人开门").click();
      await wait("rewatch beyond question", async () => {
        const s = await state();
        return s.replay && near(s.replay.returnMs, questionAt) && s.currentTimeMs >= 31000;
      });
      await atRest(questionAt);
      byText("严格").click();
      await wait("clear rewatch result", () => !byText("有人开门"));
      button("返回普通对话").click();
      await wait("restore chat", () => document.body.innerText.includes("两句台词互相矛盾"));
      check(!document.body.innerText.includes("二刷提问"), "watched chat stored in normal thread");
      await report("check isolated strict, forged card refusal and later watched replay");
      await start();
      button("下一个").click();
      await wait("second file", async () => (await state()).currentFile?.endsWith("second.mp4"));
      await delay(2500);
      const other = await state();
      check(other.currentFile.endsWith("second.mp4") && !other.replay && other.currentTimeMs < 8000, "late return after switch");
      await report("check episode switch");
      await wait("E02 resume past 5s", async () => (await state()).currentTimeMs >= 5600);
      key("Space");
      await wait("paused on E02", async () => (await state()).status === "Paused");
      const origin = await state();
      const mediaPath = origin.currentFile;
      const positionMs = origin.currentTimeMs;
      const seriesStableId = source.seriesStableId;
      const input = { mediaPath, seriesStableId, positionMs, revision: origin.revision };
      const current = { ...input, choiceId: "sidecar:" + mediaPath.replace(/\.mp4$/, ".srt") };
      const cues = await invoke("story_knowledge_cues", { source: current });
      check(cues.length === 1 && cues[0].startMs === 800, "E02 coverage");
      await invoke("story_knowledge_record", { input: {
        source: current, claimId: fact.id, title: fact.title, summary: fact.summary,
        predicate: fact.predicate, entityId: seeded.entities.find(e => e.displayName === "小何").id,
        name: "小何", line: cues[0],
      } });
      const view = await invoke("story_archive_get", { mediaPath, positionMs, scopeMode: "strict" });
      const proof = view.claims.find(c => c.id === fact.id).knownBy;
      check(proof.map(m => m.episode).join() === "1,2" && !JSON.stringify(proof).includes(".mp4"), "episode preview");
      const replay = (revision) => invoke("story_knowledge_replay", {
        input: { ...input, revision, scopeMode: "strict", claimId: fact.id, marks: proof.map(m => m.id) },
      });
      await report("change earlier");
      let refused = false;
      try { await replay(origin.revision); } catch (e) { refused = e.code === "InvalidInput"; }
      check(refused && !(await state()).replay, "changed earlier evidence accepted");
      await report("restore");
      const progress = () => JSON.parse(localStorage.getItem("dawnsight-playback-progress")).state.byPath;
      const firstProgress = progress()[path].positionMs;
      button("剧情档案").click();
      const select = await wait("story scope", () => document.querySelector('select[aria-label="防剧透范围"]'));
      select.value = "strict";
      select.dispatchEvent(new Event("change", { bubbles: true }));
      (await wait("timeline tab", () => byText("时间线"))).click();
      const playAll = await wait("two visible episodes", () => byText("连续回看 2 段"));
      check(!(await state()).replay && !playAll.disabled, "archive preview autoplayed or locked");
      playAll.click();
      for (const [index, startMs] of [[0, 14000], [1, 800]]) {
        await wait("episode playback " + index, async () => {
          const s = await state();
          return s.currentFile === mediaPath && s.replay?.index === index && !s.replay.returning &&
            s.replay.episodeLabel === "第1季 第" + (index + 1) + "集" && near(s.currentTimeMs, positionMs) &&
            s.replay.episodePositionMs != null && near(s.replay.episodePositionMs, startMs);
        });
        const session = JSON.parse(localStorage.getItem("dawnsight-session")).state;
        check(session.lastPath === mediaPath && near(session.lastPositionMs, positionMs), "origin session changed");
      }
      await atRest(positionMs);
      check((await state()).currentFile === mediaPath && progress()[path].positionMs === firstProgress &&
        near(progress()[mediaPath].positionMs, positionMs), "resume point changed");
      await invoke("story_knowledge_remove", { mediaPath, seriesStableId, id: proof[1].id });
      refused = false;
      try { await replay((await state()).revision); } catch (e) { refused = e.code === "InvalidInput"; }
      check(refused && !(await state()).replay, "removed mark still playable");
      await report("check cross-episode preview, stale source rejection, queue and progress");
    }
  }
  window.addEventListener("load", async () => {
    try {
      await run();
      await report("pass");
    } catch (error) {
      await report("FAIL " + String(error) + " " + JSON.stringify(await state()) + " " + document.body.innerText.slice(-580));
    } finally {
      if (!button("关闭窗口")) {
        key("Escape");
        await delay(550);
      }
      button("关闭窗口")?.click();
    }
  });
})();
