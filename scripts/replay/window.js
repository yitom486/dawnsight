// Loaded only by the isolated test server, before React hydrates its stores.
(() => {
  const { path, phase, recall } = window.fixture;
  // Never seed a normal browser profile or overwrite existing desktop data.
  const reopening = phase === "reopen" || phase === "research-reopen";
  if (!window.__TAURI_INTERNALS__ || (!reopening && localStorage.length > 0)) return;
  // Use the isolated local peer so negative cases reach source and permission checks.
  const fixtureProfiles = {
    activeProfileId: "fixture",
    profiles: [{ id: "fixture", name: "Fixture", kind: "Codex", command: "codex" }],
  };
  const report = (body) => fetch("/", { method: "POST", headers: { "X-Replay-Test": window.fixture.token }, body });
  const marked = async name => (await fetch("/" + name, {
    headers: { "X-Replay-Test": window.fixture.token },
  })).status === 204;
  const state = () => window.__TAURI_INTERNALS__.invoke("player_get_state");
  const button = (label) => document.querySelector('button[aria-label="' + label + '"]');
  const byText = (text) => [...document.querySelectorAll("button")].find(b => b.textContent.includes(text));
  // The transcript panel may also contain clickable copies of the same
  // lines. Only the current answer's buttons can establish replay access.
  const replayButtons = () => [...(byText("看原片 ·")?.parentElement.querySelectorAll("button") ?? [])];
  const quote = text => replayButtons().find(b => b.textContent.includes(text));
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
  if (!reopening) {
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
    if (phase.startsWith("research")) {
      await atRest(16000);
      if (reopening) {
        const invoke = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args);
        await invoke("player_set_rate", { rate: 0.5 });
        key("ArrowLeft");
        await atRest(11000);
        key("Space");
        await wait("playing before quote", async () => {
          const s = await state();
          return s.status === "Playing" && s.currentTimeMs > 11500 && s.currentTimeMs < 13000;
        });
        await wait("watched entire quote", async () => (await state()).currentTimeMs > 15600);
        key("Space");
        await wait("settled pause", async () => (await state()).status === "Paused");
      }
      (await wait("transcript", () => button("文稿") || byText("文稿"))).click();
      (await wait("research", () => byText("字幕与 AI 报告"))).click();
      const action = label => wait(label, () => {
        const b = byText(label);
        return b && !b.disabled && b;
      });
      const shown = text => wait(text, () => document.body.innerText.includes(text));
      const select = async (label, value) => {
        const field = await wait(label, () => document.querySelector('select[aria-label="' + label + '"]'));
        field.value = value;
        check(field.value === value, label + " missing option");
        field.dispatchEvent(new Event("change", { bubbles: true }));
      };
      const openVersion = async id => {
        (await action("本片报告历史")).click();
        await select("已保存报告", id);
        (await action("打开所选版本")).click();
        await shown("已打开报告版本 #" + id);
      };
      if (reopening) {
        check(!byText("回看原句"), "report opened without consent");
        await openVersion("2");
        await shown("需要核对来访者身份");
        const returnPoint = (await state()).currentTimeMs;
        (await action("回看原句")).click();
        await wait("saved quote replay", async () => {
          const error = document.querySelector('[aria-label="字幕研究报告"] [role="alert"]');
          if (error) throw Error("Replay failed: " + error.innerText);
          const s = await state();
          return s.replay?.index === 0 && near(s.replay.returnMs, returnPoint) &&
            s.currentTimeMs >= 14000 && s.currentTimeMs < 14650;
        });
        await atRest(returnPoint);
        check(!byText("回看原句"), "report still covers the player");
        await report("check saved report, watched replay and return after restart");
        (await action("字幕与 AI 报告")).click();
        await openVersion("2");
        // Edit a different cue. The quoted words still match but belong
        // to a different revision, so even this watched clip must fail.
        await report("expire");
        (await action("回看原句")).click();
        await shown("请切换回生成报告时的原始字幕轨，或检查字幕是否已修改");
        await atRest(returnPoint);
        await shown("需要核对来访者身份");
        await report("check changed track rejected without losing saved discussion");
        return;
      }
      const cut = phase === "research-cut";
      const visualOnly = phase === "research-visual" || cut;
      if (!visualOnly) {
        (await action("仅本地入库")).click();
        await wait("saved", () => document.body.innerText.includes("已入库 5 句"));
        (await action("仅本地入库")).click();
        await wait("idempotent", () => document.body.innerText.includes("已在库中"));
      }
      const frames = await wait("sampling", () => document.querySelector('select[aria-label="本次画面抽样"]'));
      const choose = async () => {
        check(frames.value === "0" && !frames.disabled, "default sample policy");
        frames.value = "12";
        frames.dispatchEvent(new Event("change", { bubbles: true }));
        if (phase === "research") {
          const cache = await wait("opt-in cache", () => [...document.querySelectorAll("label")].find(l=>l.textContent.includes("保存并复用本机画面缓存")));
          const box = cache.querySelector('[role="checkbox"]');
          check(box.getAttribute("aria-checked") !== "true", "cache consent reused");
          box.click();
          const parts = await wait("opt-in resume", () => [...document.querySelectorAll("label")].find(l=>l.textContent.includes("本次保存并复用报告分析进度"))?.querySelector('[role="checkbox"]'));
          check(parts.getAttribute("aria-checked") !== "true", "reused checkpoint consent");
          parts.click();
        }
      };
      if (phase === "research") {
        const model = await wait("model", () => [...document.querySelectorAll("label")].find(l=>l.textContent.includes("本次报告模型"))?.querySelector("input,select"));
        if (model.tagName === "INPUT") {
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(model, "small");
          model.dispatchEvent(new Event("input",{bubbles:true}));
        } else {
          model.value = "small";
          model.dispatchEvent(new Event("change",{bubbles:true}));
        }
      }
      if (phase === "research") {
        (await action("报告选项")).click();
        await choose();
        const field=document.querySelector('input[aria-label="每次生成调用上限"]');
        const limit=value=>{
          Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(field,value);
          field.dispatchEvent(new Event("input",{bubbles:true}));
        };
        limit("1");
        (await action("生成详细报告")).click();
        await shown("已达本次调用上限");
        check(!document.querySelector('article[aria-label="报告预览"]'), "partial report appeared");
        limit("");
      }
      await choose();
      (await action("生成详细报告")).click();
      const preview = await wait("preview", () => document.querySelector('article[aria-label="报告预览"]'));
      const expected = visualOnly ? ["仅分析静帧", "仅画面，未分析台词或音频"] :
        ["合并字幕与抽样", "门铃响了。", "有人开门。", "0:31 – 0:31.650", "0:14 – 0:14.650", "AI 扩展（待核实）", "考虑其他可能的解释"];
      const evidence = cut ? ["全片抽样 2 张", "样本编号2", "画面变化"] : ["样本编号4","模型补看"];
      for (const text of [...evidence,"上限 12 张",...expected]) {
        check(preview.innerText.includes(text), "missing " + text);
      }
      check(preview.innerText.includes("缓存读"), "missing reported usage");
      if (phase === "research") {
        check(preview.innerText.includes("复用画面 4 张"),"first batch not recovered");
        await choose();
        (await action("重新生成报告")).click();
        await wait("cached observations",()=>preview.innerText.includes("复用缓存观察"));
        check(preview.innerText.includes("生成报告调用 0 次 · 发送 0 张图 · 复用字幕 1 段"), "bad resumed cost");
        check(!preview.innerText.includes("缓存读"), "cached report billed again");
        (await action("清除本机分析进度")).click();
        (await action("确认清除全部视频的报告分析进度")).click();
        await wait("cleared checkpoints",()=>/已清除 [3-9] 条报告分析进度/.test(document.body.innerText));
      }
      await report("check adaptive selection, bounded supplements and "+phase);
      for (const fmt of ["MD", "TXT", "HTML", "PPTX"]) await action(fmt);
      if (phase === "research-reference") {
        (await action("查外部资料")).click();
        const field = await wait("topic", () => document.querySelector('input[aria-label="中文维基百科词条"]'));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, "门铃");
        field.dispatchEvent(new Event("input", { bubbles: true }));
        (await action("查询并扩展")).click();
        await wait("reference", () => preview.innerText.includes("查看引用版本"), 15000);
        check(preview.innerText.includes("用于提示来访") && preview.innerText.includes("有人开门。"), "missing explanation or original");
        await report("check reference and preserved subtitle evidence");
      }
      check(frames.value === "0", "sample consent was reused");
      await atRest(16000);
      await report(visualOnly ? "check visual report without a transcript" : "check research full transcript, original citations and separate expansion");
      await report("check sampled frames " + preview.innerText.match(/抽样 (\d+) 张/)?.[1]);
      (await action("保存报告版本")).click();
      await shown("已保存报告版本 #1");
      if (phase === "research") {
        (await action("回看原句")).click();
        await shown("仅支持回看当前位置之前已完整看过的片段");
        await atRest(16000);
        await select("追问范围", "1");
        const question = document.querySelector('input[aria-label="追问报告"]');
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(question, "证据够吗");
        question.dispatchEvent(new Event("input", { bubbles: true }));
        (await action("发送追问")).click();
        await shown("需要核对来访者身份");
        const sample = [...document.querySelector('select[aria-label="追问范围"]').options].find(o=>o.textContent.startsWith("画面 2 ·"));
        await select("追问范围", sample.value);
        const review = await wait("review toggle", () => [...document.querySelectorAll("label")].find(l=>l.textContent.includes("本次高清复查"))?.querySelector('[role="checkbox"]'));
        check(review.getAttribute("aria-checked") !== "true","review not opt-in");
        review.click();
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(question, "看清局部了吗");
        question.dispatchEvent(new Event("input",{bubbles:true}));
        (await action("发送追问")).click();
        await wait("review answer",()=>{
          const error=document.querySelector('[aria-label="字幕研究报告"] [role="alert"]');
          if(error) throw Error(error.innerText);
          return document.body.innerText.includes("已检查局部图和音量");
        });
        await shown("全图与局部共 2 张");
        check(review.getAttribute("aria-checked") !== "true","review permission reused");
        const timed=await wait("timed review",()=>[...document.querySelectorAll("label")].find(l=>l.textContent.includes("时序对照"))?.querySelector('[role="checkbox"]'));
        timed.click();
        const audio = await wait("audio opt-in",()=>[...document.querySelectorAll("label")].find(l=>l.textContent.includes("本次附首音轨原声"))?.querySelector('[role="checkbox"]'));
        check(audio.getAttribute("aria-checked") !== "true","unexpected audio opt-in");
        audio.click();
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(question, "对照相邻帧");
        question.dispatchEvent(new Event("input",{bubbles:true}));
        (await action("发送追问")).click();
        await shown("当前助手未确认支持原声");
        check(!document.body.innerText.includes("已经对照前后画面"),"unsupported audio silently retried");
        check(timed.getAttribute("aria-checked") !== "true","failed review kept consent");
        timed.click();
        (await action("发送追问")).click();
        await shown("已经对照前后画面");
        await shown("未发送原声");
        check(timed.getAttribute("aria-checked") !== "true","sequence permission reused");
        (await action("保存报告版本")).click();
        await shown("已保存报告版本 #2");
        await openVersion("1");
        check(!document.body.innerText.includes("需要核对来访者身份"), "old report changed");
        await report("check unwatched denial and isolated report versions");
      } else {
        await openVersion("1");
        await shown(visualOnly ? "仅画面，未分析台词或音频" : "查看引用版本");
        (await action("回看画面")).click();
        await shown("仅支持回看当前位置之前已完整看过的片段");
        await atRest(16000);
        await report("check reopened evidence and blocked unseen sample");
      }
      return;
    }
    if (phase === "story-auto") {
      await atRest(16000);
      await wait("cast before archive", () => marked("cast-ready"));
      check(!await marked("agent-calls"), "model started on cold open");
      await report("check local cast before opening archive and no assistant");
      const archive = async () => (await wait("archive", () => button("剧情档案") || byText("剧情档案"))).click();
      const shown = text => wait(text, () => {
        const error = document.querySelector('[aria-label="本剧自动整理"] [role="alert"]');
        if (error) throw Error(error.innerText);
        return document.body.innerText.includes(text);
      });
      await archive();
      const aliasAction = async remove => {
        (await wait("expand actor",()=>button("展开或收起 周禾 档案"))).click();
        const field=await wait("alias",()=>document.querySelector('input[aria-label="人物别名"]'));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(field,"Helen");
        field.dispatchEvent(new Event("input",{bubbles:true}));
        const submit=await wait("alias action",()=>{
          const b=byText(remove?"撤销手动别名":"确认别名");
          return b && !b.disabled && b;
        });
        submit.click();
        await shown(remove?"已撤销手动别名":"已确认别名");
        await wait("alias reload",()=> !document.querySelector('input[aria-label="人物别名"]') &&
          document.body.innerText.includes("Helen")!==remove);
      };
      await aliasAction(false);
      await aliasAction(true);
      await report("check alias confirmation and removal");
      (await wait("auto setup", () => byText("自动整理关系与事件"))).click();
      const model = await wait("model", () => document.querySelector('input[aria-label="自动整理模型"]'));
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,"value").set.call(model,"small");
      model.dispatchEvent(new Event("input",{bubbles:true}));
      byText("为本剧开启").click();
      await shown("暂无新增的完整已看台词");
      check(!await marked("agent-calls"), "model received an unwatched episode");
      (await wait("playlist", () => button("选集列表") || byText("选集列表"))).click();
      await window.__TAURI_INTERNALS__.invoke("player_set_rate", { rate: 0.5 });
      key("ArrowLeft");
      await atRest(11000);
      key("Space");
      await wait("before cue", async () => {
        const s = await state();
        return s.status === "Playing" && s.currentTimeMs > 11500 && s.currentTimeMs < 13000;
      });
      await wait("after cue", async () => (await state()).currentTimeMs > 15500);
      key("Space");
      await wait("paused", async () => (await state()).status === "Paused");
      await wait("background model", () => marked("agent-calls"));
      await archive();
      await shown("已整理 1 句，写入 1 条剧情");
      (await wait("relations", () => button("查看关系（1）"))).click();
      await shown("AI 推断");
      await shown("小夏\n妹妹\n周禾");
      await shown("“小夏是周禾的妹妹。”");
      (await wait("recap tab", () => byText("回顾"))).click();
      await shown("仅使用本地档案");
      (await wait("episode recap", () => [...document.querySelectorAll("button")].find(b=>b.innerText.includes("核对 1 条")))).click();
      await shown("“小夏是周禾的妹妹。”");
      byText("自动整理已开启").click();
      (await wait("manual run", () => byText("立即整理"))).click();
      await shown("暂无新增的完整已看台词");
      byText("关闭自动整理").click();
      await shown("自动整理关系与事件");
      await report("check playback-only opt-in, background analysis, no duplicate sends and disable");
      (await wait("companion setup",()=>byText("AI 主动陪看"))).click();
      const style=await wait("mode selector",()=>document.querySelector('select[aria-label="陪看模式"]'));
      style.value="language";
      style.dispatchEvent(new Event("change",{bubbles:true}));
      (await wait("opt-in companion",()=>byText("开启本片陪看"))).click();
      await shown("留意妹妹这个称呼");
      (await wait("quote toggle",()=>byText("查看原句"))).click();
      await wait("companion citation",()=>document.querySelector('[aria-label="陪看提示"]').innerText.includes("小夏是周禾的妹妹。"));
      check(document.querySelector('[aria-label="陪看提示"]').innerText.includes("上次 101 tokens"), "missing companion usage");
      (await wait("companion follow-up", () => byText("追问这段"))).click();
      const ask = async text => {
        const question = await wait("question field", () => document.querySelector('input[aria-label="陪看问题"]'));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(question, text);
        question.dispatchEvent(new Event("input", { bubbles: true }));
        (await wait("submit companion question", () => question.form.querySelector('button[type="submit"]:not(:disabled)'))).click();
      };
      await ask("这里的妹妹指谁？");
      await shown("妹妹指的是小夏");
      (await wait("follow-up quote", () => byText("查看原句"))).click();
      await wait("shared companion budget and quote", () => {
        const bar = document.querySelector('[aria-label="陪看提示"]').innerText;
        return bar.includes("2/12") && bar.includes("小夏是周禾的妹妹。");
      });
      byText("关闭陪看").click();
      await wait("companion closed",()=>!document.querySelector('[aria-label="陪看提示"]'));
      await report("check opt-in language companion, follow-up, shared limit and original watched quote");
      const calls = async () => (await fetch("/agent-calls", {
        headers: { "X-Replay-Test": window.fixture.token },
      })).headers.get("X-Agent-Calls");
      const before = await calls();
      (await wait("manual setup", () => byText("AI 主动陪看"))).click();
      for (const [label, value] of [["陪看模式", "chat"], ["陪看频率", "0"], ["陪看调用上限", "1"]]) {
        const field = await wait(label, () => document.querySelector(`select[aria-label="${label}"]`));
        field.value = value;
        field.dispatchEvent(new Event("change", { bubbles: true }));
      }
      byText("开启本片陪看").click();
      (await wait("open manual question", () => byText("问一句"))).click();
      check(Number(before) > 0 && await calls() === before, "manual mode contacted agent before submit");
      await ask("谁和周禾是一家人？");
      await shown("小夏呀，她是周禾的妹妹。");
      await shown("本次已达调用上限");
      check(!byText("追问这段") && !byText("问一句") && Number(await calls()) > Number(before), "manual limit");
      byText("关闭陪看").click();
      await wait("manual closed", () => !document.querySelector('[aria-label="陪看提示"]'));
      await report("check manual-only casual companion and one-call limit");
      return;
    }
    if (phase === "backfill") {
      await atRest(16000);
      (await wait("archive", () => button("剧情档案") || byText("剧情档案"))).click();
      const local = async (text) => {
        const field = await wait("shelf input", () => document.querySelector('input[aria-label="搜索已存字幕"]'));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, text);
        field.dispatchEvent(new Event("input", { bubbles: true }));
        (await wait("search saved", () => field.form.querySelector('button[type="submit"]:not(:disabled)'))).click();
      };
      const contains = (text) => document.body.innerText.includes(text);
      (await wait("shelf", () => byText("字幕库"))).click();
      (await wait("local import", () => byText("本地导入字幕"))).click();
      const option = text => [...document.querySelectorAll("label")].find(l => l.textContent.includes(text))?.querySelector('[role="checkbox"]');
      const chooseKorean = async () => {
        const track = await wait("embedded tracks", () => document.querySelector('select[aria-label="第 1 季 · 第 2 集字幕"]'));
        check(track.options.length === 2 && track.options[0].textContent.includes("强制字幕") &&
          track.selectedOptions[0].textContent.includes("Korean dialogue"), "incorrect subtitle suggestion");
        option("第 1 季 · 第 2 集").click();
      };
      await chooseKorean();
      (await wait("local six", () => byText("仅本地入库 · 6 集"))).click();
      (await wait("browse", () => byText("浏览已存字幕"))).click();
      await wait("all saved lines", () => contains("1–20 / 252 处"));
      await report("verify local subtitles");
      byText("下一页").click();
      await wait("next page", () => contains("21–40 / 252 处") && contains("第1集证词21。"));
      byText("上一页").click();
      await wait("previous page", () => contains("1–20 / 252 处") && contains("第1集证词1。"));
      const tracks = document.querySelector('select[aria-label="选择已存字幕轨道"]');
      check(tracks.options.length === 7 && tracks.options[1].textContent.includes("242 句"), "wrong saved track count");
      tracks.value = tracks.options[6].value;
      tracks.dispatchEvent(new Event("change", { bubbles: true }));
      await wait("only sixth track", () => contains("1–2 / 2 处") && contains("第6集证词1。") && !contains("第1集证词1。"));
      const restore = document.querySelector('select[aria-label="选择已存字幕轨道"]');
      restore.value = "";
      restore.dispatchEvent(new Event("change", { bubbles: true }));
      await wait("all six tracks", () => contains("1–20 / 252 处"));
      await local("证词241 第1集证词242");
      await wait("wrapped phrase", () => contains("1–1 / 1 处") && contains("第1集证词242。"));
      byText("看上下文").click();
      await wait("earlier context", () => contains("第1集证词239。"));
      check(!contains("민수가 왔다.") && !byText("回看原句"), "context leak or false watched credit");
      await local("第7集");
      await wait("exclude current", () => contains("没找到匹配的台词"));
      check(!await marked("agent-calls"), "offline subtitle shelf contacted agent");
      await report("check local-only import, pagination, split cues and boundaries");
      (await wait("backfill", () => byText("AI 补录前集"))).click();
      const models = await wait("small model", () => document.querySelector('select[aria-label="补录模型"] option[value="small"]')?.parentElement);
      models.value = "small";
      models.dispatchEvent(new Event("change", { bubbles: true }));
      await chooseKorean();
      await wait("six earlier episodes", () => byText("分析并入库 · 6 集"));
      check(!document.body.innerText.includes("第 8 集"), "future episode offered");
      button("第 1 季 · 第 1 集预览字幕").click();
      await wait("local sample", () => contains("本机抽样") && contains("第1集证词242。"));
      option("逐集审核后入库").click();
      (await wait("review mode", () => byText("分析并审核 · 6 集"))).click();
      await wait("exhausted second batch", () => contains("两次修复后仍未通过核验") && contains("本集已核验 1 批"));
      byText("分析并审核 · 6 集").click();
      await wait("three proposals", () => byText("确认入库 · 3 条") && contains("复用 1 批"));
      await report("verify pending review");
      option("审核排除项").click();
      (await wait("two proposals", () => byText("确认入库 · 2 条"))).click();
      await wait("episode 2 in progress", () => marked("waiting"));
      byText("停止补录").click();
      await wait("backfill interrupted", () => marked("interrupted"));
      (await wait("disable review", () => option("逐集审核后入库"))).click();
      const retry = await wait("five remaining episodes", () => byText("分析并入库 · 5 集"));
      check(document.body.innerText.includes("已入库 1 集"), "missing partial result");
      await report("check interruption while processing episode 2 and retry without episode 1");
      retry.click();
      (await wait("completed import", () => byText("查看剧情时间线"), 30000)).click();
      await wait("imported story", () => document.body.innerText.includes("第6集线索"));
      await atRest(16000);
      await report("check episode 7 imports earlier episodes using small model");
      await report("verify analysis");
      await report("seed shelf aliases");
      const calls = async () => (await fetch("/agent-calls", {
        headers: { "X-Replay-Test": window.fixture.token },
      })).headers.get("X-Agent-Calls");
      const beforeLinks = await calls();
      (await wait("search analysis", () => byText("字幕库"))).click();
      await local("周禾 车票");
      await wait("literal only", () => contains("1 集 · 1 处") && contains("周禾收好车票。"));
      check(!contains("阿禾收好车票。"), "implicit alias");
      byText("联查别名与剧情").click();
      await wait("alias and original", () => contains("2 集 · 2 处") && contains("周禾 → 阿禾") && contains("阿禾收好车票。"));
      check(!contains("未来身份") && !byText("回看原句"), "future alias or unexpected viewing credit");
      (await wait("open title", () => button("跨集查找剧情「第4集线索1」"))).click();
      await wait("exact title evidence", () => contains("1 集 · 2 处") && contains("第4集证词1。") && contains("标题命中"));
      await local("线索");
      await wait("title matches across series", () => contains("6 集 · 14 处"));
      const linkQuery = { mediaPath: path, text: "线索", related: true, source: null, offset: 0, snapshot: null };
      const searchLinks = input => window.__TAURI_INTERNALS__.invoke("story_subtitle_search", { input });
      const previous = await searchLinks(linkQuery);
      await report("dispute fourth");
      const changed = await searchLinks({ ...linkQuery, snapshot: previous.snapshot }).then(() => null, e => e);
      check(changed?.message?.includes("剧集或字幕已变化"), "old claim snapshot accepted");
      await local("线索");
      await wait("disputed claim removed", () => contains("5 集 · 12 处") && !contains("第4集线索1"));
      await local("未来身份");
      await wait("hidden alias", () => contains("没找到匹配的台词"));
      check(await calls() === beforeLinks, "shelf search contacted agent");
      await report("restore fourth");
      await report("check opt-in aliases, title citations, disputes and unchanged agent calls");
      byText("返回档案").click();
      const player = (command, args) => window.__TAURI_INTERNALS__.invoke(command, args);
      const invoke = (command, input) => player(command, { input });
      const query = { mediaPath: path, text: "第6集", source: null, offset: 0, snapshot: null };
      const returnToShelf = async () => {
        button("下一个").click();
        await wait("episode seven", async () => (await state()).currentFile === path && (await state()).durationMs > 30000);
        // A resume seek can already expose the saved time while mpv is still
        // waiting. Let the playhead advance, then pause via the normal UI.
        await wait("episode seven resumed", async () => (await state()).currentTimeMs >= 16000);
        if ((await state()).status === "Paused") await player("player_play");
        const resumedAt = (await state()).currentTimeMs;
        await wait("resume landing", async () => (await state()).currentTimeMs >= resumedAt + 500);
        key("Space");
        await wait("paused again", async () => (await state()).status === "Paused");
        (await wait("return to shelf", () => byText("字幕库"))).click();
        await local("第6集");
        await wait("sixth episode results", () => contains("1–2 / 2 处"));
      };
      const sixth = async () => {
        button("上一个").click();
        await wait("episode six", async () => {
          const s = await state();
          // Native open completes before playPrev finishes auto-play. Wait
          // for the next button to unlock so auto-play cannot undo a pause.
          return s.currentFile?.endsWith("episode-6.mp4") && s.durationMs > 30000 &&
            s.status === "Playing" && button("下一个")?.disabled === false;
        });
      };
      // Deliberately interrupt the line midway. No continuous proof yet.
      await sixth();
      await player("player_play");
      await wait("mid cue", async () => (await state()).currentTimeMs >= 1500);
      await player("player_pause");
      check((await state()).currentTimeMs < 2500, "first viewing reached the end of the cue");
      await returnToShelf();
      const partial = (await invoke("story_subtitle_search", query)).hits[0];
      check(!partial.playable && !byText("回看原句"), "partial viewing enabled replay");
      const denied = await invoke("story_subtitle_replay", { mediaPath: path, revision: (await state()).revision,
        source: partial.source, ordinal: partial.ordinal, span: partial.span }).then(() => null, e => e);
      check(denied?.message === "本机没有这段原片的完整观看记录", "replayed partial cue");
      await report("check partial cue rejected by UI and host");
      byText("返回档案").click();
      await sixth();
      await player("player_pause");
      await player("player_set_rate", { rate: 0.5 });
      await player("player_seek", { positionMs: 0 });
      await atRest(0);
      await player("player_play");
      await wait("watched first cue", async () => (await state()).currentTimeMs >= 3800);
      await player("player_set_rate", { rate: 1 });
      await returnToShelf();
      const anchor = (await state()).currentTimeMs;
      await report("check sixth coverage");
      const play = await wait("playable line", () => byText("回看原句"));
      check(contains("1–2 / 2 处") && document.querySelectorAll("article").length >= 2 &&
        [...document.querySelectorAll("button")].filter(b => b.textContent.includes("回看原句")).length === 1, "incorrect watch scope");
      const page = await invoke("story_subtitle_search", query);
      const hidden = page.hits[1];
      const rejected = await invoke("story_subtitle_replay", { mediaPath: path, revision: (await state()).revision,
        source: hidden.source, ordinal: hidden.ordinal, span: hidden.span }).then(() => null, e => e);
      check(rejected?.message === "本机没有这段原片的完整观看记录", "accepted unobserved line");
      play.click();
      await wait("sixth episode clip", async () => (await state()).replay?.episodeLabel === "第1季 第6集");
      await atRest(anchor);
      await report("change sixth");
      const stale = await invoke("story_subtitle_search", { ...query, offset: 20, snapshot: page.snapshot })
        .then(() => null, e => e);
      check(stale?.message?.includes("剧集或字幕已变化"), "accepted changed pagination snapshot");
      (await wait("recheck", () => byText("回看原句")?.disabled === false && byText("回看原句"))).click();
      await wait("reject stale source", () => contains("剧集或字幕已变化"));
      button("刷新字幕库").click();
      await wait("hide stale version", () => contains("1 个版本因文件缺失或变更已隐藏") && contains("1–20 / 250 处"));
      await atRest(anchor);
      await report("check watched-only replay, return and stale subtitle rejection");
      return;
    }
    if (phase === "watched-visual") {
      await atRest(16000);
      button("文稿").click();
      await wait("first subtitle", () => byText("first.srt"));
      key("Space");
      await wait("first normal playback", async () => (await state()).currentTimeMs >= 22000);
      button("下一个").click();
      await wait("second file", async () => (await state()).currentFile?.endsWith("second.mp4"));
      if ((await state()).status === "Paused") key("Space");
      await wait("second normal playback", async () => (await state()).currentTimeMs >= 6000);
      key("Space");
      await wait("paused", async () => (await state()).status === "Paused");
      const anchor = (await state()).currentTimeMs;
      await wait("second subtitle", () => byText("second.srt"));
      button("打开 AI 对话").click();
      (await wait("watched entry", () => button("已看问答"))).click();
      (await wait("episode picker", () => byText("添加剧集"))).click();
      (await wait("earlier episode", () => byText("第1季 第1集"))).click();
      (await wait("earlier track", () => byText("字幕 1 · 外挂"))).click();
      await wait("episode selected", () => button("移除第1季 第1集"));
      const current = await state();
      const denied = {
        mediaPath: current.currentFile, mode: "strict", requestId: crypto.randomUUID(),
        positionMs: anchor, revision: current.revision, text: "本轮不应发送",
        subtitleChoiceId: "sidecar:" + current.currentFile.replace(/\.mp4$/, ".srt"), allowFrames: true,
      };
      const invoke = (name, args) => window.__TAURI_INTERNALS__.invoke(name, args);
      for (const settings of [{ visionCapable: false, allowVideoClips: true }, { visionCapable: true, allowVideoClips: false }]) {
        const refusal = await invoke("acp_watched_prompt", {
          question: denied, profiles: fixtureProfiles, clientSettings: settings,
        }).then(() => null, e => e);
        check(refusal?.code === "VisualUnavailable", "frame settings ignored " + JSON.stringify(refusal));
      }
      const localError = await invoke("search_watched_dialogue", { question: denied }).then(() => null, e => e);
      check(localError?.message === "本地搜索不能请求画面", "local search allowed frames");
      await report("check disabled vision, clip consent and local-only rejection");
      const consent = await wait("frame consent", () => byText("本次允许 AI 查画面"));
      check(consent.getAttribute("aria-pressed") === "false", "unexpected consent");
      consent.click();
      const input = await wait("question", () => document.querySelector("textarea:not(:disabled)"));
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value").set.call(input, "对照背包和行李的画面");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      await delay(150);
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", code: "Enter", bubbles: true }));
      const play = await wait("cross-episode frame answer", () => byText("看原片 · 2 段"));
      check(quote("背包")?.textContent.includes("第1季 第1集 · 已取帧") &&
        quote("行李")?.textContent.includes("第1季 第2集 · 已取帧"), "frame origin mismatch");
      check(byText("本次允许 AI 查画面")?.getAttribute("aria-pressed") === "false", "consent carried over");
      await atRest(anchor);
      await report("check scoped MCP images and one-turn consent");
      play.click();
      for (const index of [0, 1]) {
        await wait("cross-episode frame " + index, async () => {
          const s = await state();
          return s.replay?.index === index && !s.replay.returning &&
            s.replay.episodeLabel === "第1季 第" + (index + 1) + "集";
        });
      }
      await atRest(anchor);
      check((await state()).currentFile.endsWith("second.mp4"), "did not return to second episode");
      await report("check cross-episode frame replay and return");
      return;
    }
    if (phase === "visual") {
      await atRest(16000);
      button("打开 AI 对话").click();
      await wait("agent connection", () => document.body.innerText.includes("已连接"));
      const analyze = async () => {
        const trigger = await wait("visual menu", () => {
          const control = button("画面提问");
          return control && !control.disabled && control;
        });
        // Exercise the real layout with a dock open in the desktop WebView.
        const row = (name, controls) => {
          const centers = controls.map(control => {
            const rect = control?.getBoundingClientRect();
            check(rect?.width > 0 && rect.height > 0, name + " control missing");
            return rect.top + rect.height / 2;
          });
          check(Math.max(...centers) - Math.min(...centers) <= 2, name + " controls wrapped");
        };
        row("playback", [button("播放"), document.querySelector('[data-slot="seek-track"]'),
          button("静音") || button("取消静音")]);
        row("composer", [trigger, button("语音输入"), button("发送")]);
        trigger.click();
        const label = recall ? "找相似画面" : "分析刚才画面";
        return wait("visual action", () => [...document.querySelectorAll('[role="menuitem"]')]
          .find(item => item.textContent.includes(label + " · 发送 4 帧") && item.getAttribute("aria-disabled") !== "true"));
      };
      (await analyze()).click();
      await wait("insufficient viewing", () => document.body.innerText.includes("请先连续播放几秒正片"));
      check(!byText("看原片"), "offered replay before watching");
      await report("check no prior viewing refused");
      async function watch(route) {
        key("Space");
        // Software rendering can drop ticks. Wait for a real persisted interval
        // before pausing instead of assuming a wall-clock delay proves coverage.
        const observedEnd = await wait("continuous viewing", async () => {
          const result = await fetch(route, { headers: { "X-Replay-Test": window.fixture.token } });
          const [start, end] = await result.json();
          return end - start >= 1400 && end;
        }, 20000);
        key("Space");
        await wait("pause after watching", async () => (await state()).status === "Paused");
        await delay(400);
        return observedEnd;
      }
      async function seek(target) {
        const track = await wait("seek track", () =>
          document.querySelector('[data-slot="seek-track"] [data-slot="slider-track"]'));
        const rect = track.getBoundingClientRect();
        const ratio = target / (await state()).durationMs;
        for (const type of ["pointerdown", "pointerup"]) {
          track.dispatchEvent(new PointerEvent(type, {
            bubbles: true, cancelable: true, pointerId: 0, pointerType: "mouse",
            buttons: type === "pointerup" ? 0 : 1, isPrimary: true,
            clientX: rect.left + rect.width * ratio, clientY: rect.top + rect.height / 2,
          }));
          await delay(150);
        }
        await atRest(target);
        await delay(400);
      }
      let observedEnd = await watch("/visual-coverage");
      if (recall) {
        await seek(30000);
        observedEnd = await watch("/visual-recent");
      }
      // Rewind inside the last verified interval, even if the last tick was dropped.
      await seek(observedEnd - 120);
      const anchor = (await state()).currentTimeMs;
      (await analyze()).click();
      await wait("four frames delivered", () => document.body.innerText.includes("收到四张有序画面"));
      const replay = await wait("visual replay", () => byText(recall ? "看原片 · 2 段" : "本集画面"));
      if (recall) check(quote("较早画面 · 第 1、2 张") && quote("刚才画面 · 第 3、4 张"), "missing frame labels");
      await atRest(anchor);
      await report("check visual answer did not play");
      replay.click();
      if (recall) {
        await wait("earlier sampled interval", async () => {
          const s = await state();
          return s.replay?.index === 0 && near(s.replay.returnMs, anchor) &&
            s.currentTimeMs >= 16000 && s.currentTimeMs < 24000;
        });
        await report("check earlier visual replay before gap");
      }
      await wait("playing sampled interval", async () => {
        const s = await state();
        return s.replay?.index === (recall ? 1 : 0) && near(s.replay.returnMs, anchor) &&
          s.currentTimeMs >= anchor - 4900 && s.currentTimeMs < anchor;
      });
      await atRest(anchor);
      await report("check visual replay and return");
      return;
    }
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
    await wait("turn usage", () => document.body.innerText.includes("101 tokens") && document.body.innerText.includes("缓存读 32"));
    check(!/废弃的草稿|fixture_retry_details/.test(document.body.innerText), "unsafe draft");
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
      // Give the headless renderer more observations across both short cues.
      // Keep the same strict full-interval checks, including the skipped gaps.
      await window.__TAURI_INTERNALS__.invoke("player_set_rate", { rate: 0.5 });
      await start();
      key("ArrowRight");
      await wait("manual takeover", async () => {
        const s = await state();
        return !s.replay && s.currentTimeMs > 12000 && s.currentTimeMs < 16000;
      });
      await delay(2200);
      check((await state()).currentTimeMs < 20000, "late return after manual seek");
      // A WebView timer can elapse while native playback is stalled. Wait for
      // the actual playhead to cross the whole fixture cue before the next seek.
      await wait("played past E01 first cue", async () => (await state()).currentTimeMs >= 15000);
      await report("check manual takeover");
      await start();
      key("KeyF");
      const fullscreen = () => window.__TAURI_INTERNALS__.invoke("plugin:window|is_fullscreen", { label: "main" });
      await wait("fullscreen", fullscreen);
      // Native fullscreen can precede WebView resize and toolbar animation.
      // Wait for a usable track while the original replay is still active.
      const replayId = (await state()).replay?.id;
      check(replayId != null, "fullscreen track unavailable during replay");
      function visibleTrack(track) {
        if (!track?.isConnected) return false;
        const rect = track.getBoundingClientRect();
        return rect.width > 50 && rect.top > 0 && rect.bottom <= window.innerHeight;
      }
      // Keep the original settling period. During the resize, native pointer
      // events can end a synthetic drag before its explicit pointerup.
      await delay(150);
      window.dispatchEvent(new MouseEvent("mousemove", {clientY: window.innerHeight - 5}));
      await delay(450);
      const track = await wait("visible fullscreen track", async () => {
        check((await state()).replay?.id === replayId, "replay ended before fullscreen drag");
        const slider = document.querySelector('[data-slot="seek-track"] [data-slot="slider-track"]');
        if (visibleTrack(slider)) return slider;
        window.dispatchEvent(new MouseEvent("mousemove", {clientY: window.innerHeight - 5}));
        return false;
      });
      function pointer(type, ratio) {
        // The window manager may finish resizing during the 800 ms hold.
        const rect = track.getBoundingClientRect();
        check(visibleTrack(track), "fullscreen track unavailable during " + type);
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
      await wait("played past E01 later cue", async () => (await state()).currentTimeMs >= 32000);
      const dock = document.querySelector('aside[aria-label="AI 对话"]');
      const video = document.querySelector('[aria-label="Native video surface"]');
      const grip = document.querySelector('[aria-label="调整右侧面板宽度"]');
      check(dock?.offsetWidth > 0 && grip && video, "fullscreen lost AI dock");
      const oldWidth = dock.offsetWidth;
      const oldVideoWidth = video.offsetWidth;
      const edge = grip.getBoundingClientRect().left;
      const delta = oldWidth + 60 <= Number(grip.getAttribute("aria-valuemax")) ? 60 : -60;
      for (const [type, x] of [["pointerdown", edge], ["pointermove", edge - delta], ["pointerup", edge - delta]]) {
        grip.dispatchEvent(new PointerEvent(type, {
          bubbles: true, pointerId: 1, pointerType: "mouse", button: 0, clientX: x,
        }));
      }
      await wait("fullscreen side-by-side resize", () =>
        dock.offsetWidth === oldWidth + delta && video.offsetWidth === oldVideoWidth - delta &&
        video.getBoundingClientRect().right <= dock.getBoundingClientRect().left);
      key("Escape");
      await wait("collapse AI before exiting fullscreen", () => !dock.offsetWidth && video.offsetWidth > oldVideoWidth);
      check(await fullscreen(), "first Escape exited fullscreen");
      button("打开 AI 对话").click();
      await wait("restore fullscreen AI width", () => dock.offsetWidth === oldWidth + delta);
      check(composer.isConnected && dock.contains(composer), "fullscreen replaced chat session");
      button("收起 AI 对话").click();
      await wait("close fullscreen AI", () => !dock.offsetWidth);
      key("Escape");
      await wait("leave fullscreen", async () => !(await fullscreen()));
      await wait("windowed title bar", () => document.querySelector('header[aria-label="应用标题栏"]'));
      button("打开 AI 对话").click();
      await wait("windowed AI width", () => dock.offsetWidth === oldWidth);
      await report("check fullscreen AI toggle, resize, session and Escape");
      await report("check fullscreen drag");
      await window.__TAURI_INTERNALS__.invoke("player_set_rate", { rate: 1 });
      const archive = (scopeMode) => window.__TAURI_INTERNALS__.invoke("story_archive_get", {
        mediaPath: path, positionMs: 15000, scopeMode,
      });
      const initial = await archive("strict");
      check(initial.coverage.watchedMs >= 2000, "missing current coverage");
      await report("seed " + initial.seriesStableId);
      const titles = (data) => data.claims.map(c => c.title).sort().join(",");
      const visible = titles(await archive("strict"));
      check(visible === "early", "unexpected strict archive selection " + JSON.stringify(visible));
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
      await ask("小林得知此事了吗");
      await wait("strict quote", () => quote("门铃响了"));
      const reading = () => document.querySelector('section[aria-label="AI 解读"]');
      check(document.body.innerText.includes("101 tokens"), "missing watched prompt usage");
      check(reading()?.textContent.includes("无法确认小林是否知情"), "single interpretation missing");
      check(!quote("有人开门") && !quote("签收单"), "strict evidence leaked");
      await report("confirm story");
      quote("门铃响了").click();
      await wait("reject changed source with identical text", () => document.body.innerText.includes("无法核实已看范围"));
      check(!(await state()).replay, "stale single witness played");
      await report("restore story");
      await report("check same-text single-episode witness revocation");
      await ask("中断测试");
      await wait("pending ACP turn", () => marked("waiting"));
      byText("取消提问").click();
      await wait("peer received interrupt", () => marked("interrupted"));
      await wait("watched question stopped", () => document.body.innerText.includes("已取消 AI 会话"));
      await report("check watched turn interrupt delivered to peer");
      await ask("伪造卡片");
      await wait("forged card refused", () => document.body.innerText.includes("回答未通过台词核验"));
      check(!reading() && !byText("看原片 ·") && !document.body.innerText.includes("不能显示的文本"), "raw output leaked");
      byText("二刷").click();
      await wait("rewatch mode", () => byText("二刷")?.getAttribute("aria-pressed") === "true");
      await ask("第1章：本章台词");
      await wait("rewatch inside one chapter", () => quote("门铃响了"));
      check(!quote("有人开门"), "rewatch widened the selected chapter");
      await report("check same-file chapter limits on rewatch");
      await ask("二刷提问");
      await wait("rewatch quote", () => quote("有人开门"));
      await atRest(questionAt);
      quote("有人开门").click();
      await wait("rewatch beyond question", async () => {
        const s = await state();
        return s.replay && near(s.replay.returnMs, questionAt) && s.currentTimeMs >= 31000;
      });
      await atRest(questionAt);
      byText("严格").click();
      await wait("clear rewatch result", () => !quote("有人开门"));
      button("返回普通对话").click();
      await wait("restore chat", () => document.body.innerText.includes("两句台词互相矛盾"));
      check(!document.body.innerText.includes("二刷提问"), "watched chat stored in normal thread");
      await report("check isolated strict, forged card refusal and later watched replay");
      await start();
      button("下一个").click();
      await wait("second file", async () => (await state()).currentFile?.endsWith("second.mp4"));
      await invoke("player_set_rate", { rate: 0.5 });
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
      button("文稿").click();
      await wait("second subtitle selected", () => byText("second.srt"));
      button("打开 AI 对话").click();
      (await wait("watched entry", () => button("已看问答"))).click();
      const addEarlier = async () => {
        (await wait("episode picker", () => byText("添加剧集"))).click();
        (await wait("earlier watched episode", () => byText("第1季 第1集"))).click();
        (await wait("sidecar option", () => byText("字幕 1 · 外挂"))).click();
        await wait("episode selected", () => button("移除第1季 第1集"));
      };
      await addEarlier();
      const episode = { season: 1, episode: 1 };
      const [choice] = await invoke("acp_watched_tracks", { mediaPath, mode: "strict", ...episode });
      check(choice.token && !/first|sidecar:|\//.test(JSON.stringify(choice)), "track leaked a path");
      const selected = { ...episode, token: choice.token };
      const mustReject = async (mode, sources) => {
        try {
          await invoke("acp_watched_prompt", {
            question: { mediaPath, mode, sources, requestId: crypto.randomUUID(), revision: (await state()).revision,
              positionMs, text: "无效来源", subtitleChoiceId: current.choiceId },
            profiles: fixtureProfiles, clientSettings: {},
          });
        } catch (error) {
          if (error.message?.includes("无法核验所选剧集")) return;
          throw Error("unexpected validation failure " + JSON.stringify(error));
        }
        throw Error("accepted invalid scope");
      };
      await mustReject("rewatch", [selected]);
      await mustReject("strict", [{ ...selected, token: "invented" }]);
      await mustReject("strict", [selected, selected]);
      await mustReject("strict", [{ ...selected, episode: 2 }]);
      await report("check forged, duplicate, wrong-mode and wrong-episode tokens rejected");
      await ask("第3章：这章说了什么");
      await wait("absent chapter refused", () => document.body.innerText.includes("无法核验所选视频的内嵌章节"));
      await ask("第1章：两集开头说了什么");
      await wait("two scoped quotes", () => byText("看原片 · 2 段"));
      check(quote("门铃响了") && quote("我也知道了") && !quote("有人开门"), "chapter scope widened");
      await report("check container chapter limits, missing chapter rejection and private titles");
      await ask("两集里谁开了门");
      const answer = await wait("three watched quotes", () => byText("看原片 · 3 段"));
      check(reading()?.textContent.includes("不能据此确认来人身份") &&
        [...reading().querySelectorAll("button")].map(b => b.textContent.trim()).join() === "原句 1,原句 2,原句 3,原句 1",
        "wrong cross-episode paragraph citations");
      for (const [line, episode] of [["有人开门", 1], ["我也知道了", 2], ["门铃响了", 1]]) {
        check(quote(line)?.textContent.includes("第1季 第" + episode + "集"), "quote missing episode " + line);
      }
      await atRest(positionMs);
      key("ArrowRight");
      await atRest(positionMs + 5000);
      // mpv still rejects replay tickets during an in-flight seek. The IPC
      // snapshot can contain its target before playback-restart reaches the UI.
      const targetLabel = "0:" + String(Math.floor((positionMs + 5000) / 1000)).padStart(2, "0");
      await wait("visible return time", () =>
        document.querySelector('[data-slot="seek-track"]')?.previousElementSibling?.textContent === targetLabel);
      await delay(350);
      await atRest(positionMs + 5000);
      const clicked = (await state()).currentTimeMs;
      answer.click();
      for (const [index, ep, at] of [[0, 1, 31000], [1, 2, 800], [2, 1, 14000]]) {
        let observed = false;
        await wait("answer clip " + index, async () => {
          const s = await state();
          if (!observed && s.replay?.index === index && s.replay.episodePositionMs != null) {
            observed = true;
            void report("observed answer clip " + [index, s.replay.episodeLabel, s.replay.episodePositionMs, s.currentTimeMs, clicked].join(" "));
          }
          return s.currentFile === mediaPath && s.replay?.index === index && !s.replay.returning &&
            s.replay.episodeLabel === "第1季 第" + ep + "集" && near(s.currentTimeMs, clicked) &&
            s.replay.episodePositionMs != null && near(s.replay.episodePositionMs, at);
        });
      }
      await atRest(clicked);
      check(progress()[path].positionMs === firstProgress && near(progress()[mediaPath].positionMs, clicked),
        "watched question polluted progress");
      (await wait("enabled paragraph citation", () => !byText("原句 3")?.disabled && byText("原句 3"))).click();
      await wait("single selected clip", async () => {
        const r = (await state()).replay;
        return r?.count === 1 && r.episodePositionMs != null && near(r.episodePositionMs, 14000);
      });
      (await wait("question anchor", () => byText("回到提问点"))).click();
      await atRest(positionMs);
      await report("change earlier");
      (await wait("old result", () => !answer.disabled && answer)).click();
      await wait("reject edited subtitle", () => document.body.innerText.includes("跨集引用或已看范围已失效"));
      check(!(await state()).replay, "stale watched plan played");
      await report("restore");
      button("移除第1季 第1集").click();
      await wait("removed watched answer", () => !byText("看原片 · 3 段"));
      check(!reading(), "interpretation survived source removal");
      await report("check interpreted paragraphs, repeated citations, interleaved queue, anchors, progress and stale subtitle");
      await mustReject("strict", [selected]);
      await report("phrase earlier");
      await addEarlier();
      await ask("谁提到「Blue Station」");
      const phrase = await wait("quoted phrase among reversed words", () => quote("Blue Station 开放"));
      check(phrase.textContent.includes("第1季 第1集"), "wrong phrase source");
      phrase.click();
      await wait("phrase replay", async () => {
        const r = (await state()).replay;
        return r?.episodeLabel === "第1季 第1集" && r.episodePositionMs != null && near(r.episodePositionMs, 14000);
      });
      await atRest(positionMs);
      button("移除第1季 第1集").click();
      await wait("removed phrase source", () => !quote("Blue Station 开放"));
      await report("check quoted phrase priority, replay and return");
      await report("story earlier");
      await addEarlier();
      await ask("小林得知此事了吗");
      const witness = await wait("SQLite witness beyond nearest 96", () => quote("门铃响了"));
      check(witness.textContent.includes("第1季 第1集"), "missing witness episode");
      await report("correct story");
      witness.click();
      await wait("reject corrected fact", () => document.body.innerText.includes("跨集引用或已看范围已失效"));
      check(!(await state()).replay, "corrected fact authorized a stale plan");
      await ask("小林得知此事了吗？");
      await wait("corrected witness excluded", () => document.body.innerText.includes("已查的台词中没有找到相关原句"));
      await report("restore story");
      button("移除第1季 第1集").click();
      await wait("cleared story answer", () => !document.body.innerText.includes("已查的台词中没有找到相关原句"));
      await report("check SQLite witness beyond nearest 96, private archive and correction revocation");
      await report("long earlier");
      await addEarlier();
      await ask("请查暗号");
      const extra = await wait("supplemental context beyond 96", () => quote("就在抽屉里"));
      check(extra.textContent.includes("第1季 第1集") && !quote("跳过的秘密"), "supplemental source");
      await atRest(positionMs);
      check(reading()?.textContent.includes("车票可能藏在抽屉里") && byText("看原片 · 2 段"), "missing tool-backed interpretation");
      byText("原句 1").click();
      await wait("supplemental replay", async () => {
        const s = await state();
        return s.currentFile === mediaPath && s.replay?.episodeLabel === "第1季 第1集" && s.replay.count === 1 && near(s.replay.episodePositionMs, 14700);
      });
      await atRest(positionMs);
      await report("check optional MCP search and context beyond initial 96 with cross-episode replay");
      await ask("小林把车票放在哪里");
      const hit = await wait("early quote beyond nearest 96", () => !reading() && quote("小林藏起了车票"));
      check(hit.textContent.includes("第1季 第1集") && !quote("跳过的秘密"), "wrong long-track source");
      await atRest(positionMs);
      hit.click();
      await wait("early quote replay", async () => {
        const s = await state();
        return s.currentFile === mediaPath && s.replay?.episodeLabel === "第1季 第1集" &&
          s.replay.episodePositionMs != null && near(s.replay.episodePositionMs, 14000);
      });
      await atRest(positionMs);
      check(progress()[path].positionMs === firstProgress, "early quote changed resume point");
      await report("check full watched search, bounded context, skipped match and early quote replay");
      const agentCalls = async () => Number((await fetch("/agent-calls", {
        headers: { "X-Replay-Test": window.fixture.token },
      })).headers.get("X-Agent-Calls"));
      const beforeLocal = await agentCalls();
      check(beforeLocal > 0, "offline peer counter missing");
      byText("本地搜索").click();
      const findLocal = async (text) => {
        const field = await wait("local search input", () => document.querySelector('input[aria-label="搜索已看台词"]:not(:disabled)'));
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(field, text);
        field.dispatchEvent(new Event("input", { bubbles: true }));
        (await wait("submit literal search", () => field.form.querySelector('button[type="submit"]:not(:disabled)'))).click();
      };
      await findLocal("跳过的秘密");
      await wait("no skipped match", () => document.body.innerText.includes("已看范围内没有匹配的原句"));
      check(!byText("看原片"), "offline search returned a skipped quote");
      // Eleven background lines match 11, 110 ... 119. The second
      // episode has one hit. The earliest line in E01 should be on page 3.
      const phrases = "背景台词11 | 车票 | 我也知道了";
      const pageReady = async n => wait("page " + n, () =>
        document.body.innerText.includes("第 " + n + " / 3 页 · 共 13 段"));
      const displayed = () => replayButtons()
        .map(b => b.textContent.match(/背景台词(\d+)/)?.[1]).filter(Boolean).join();
      await findLocal(phrases);
      await pageReady(1);
      check(displayed() === "115,116,117,118,119" && quote("我也知道了") && byText("上一页").disabled,
        "first local page allocation");
      byText("下一页").click();
      await pageReady(2);
      check(displayed() === "11,110,111,112,113,114" && !quote("我也知道了"), "second local page overlap");
      byText("上一页").click();
      await pageReady(1);
      check(displayed() === "115,116,117,118,119", "revisited page changed");
      byText("下一页").click();
      await pageReady(2);
      byText("下一页").click();
      await pageReady(3);
      check(byText("下一页").disabled && byText("看原片 · 1 段") && !displayed(), "last local page size");
      quote("小林藏起了车票").click();
      await wait("last page replay", async () => {
        const r = (await state()).replay;
        return r?.count === 1 && r.episodeLabel === "第1季 第1集" &&
          r.episodePositionMs != null && near(r.episodePositionMs, 14000);
      });
      await atRest(positionMs);
      await report("check 13 matches on three local pages, stable previous and last-page replay");
      await findLocal("林医生 | 车票 | 我也知道了");
      await wait("offline matches across both episodes", () => byText("看原片 · 2 段"));
      check(quote("小林藏起了车票")?.textContent.includes("第1季 第1集") &&
        quote("我也知道了")?.textContent.includes("第1季 第2集"), "wrong literal match");
      await atRest(positionMs);
      quote("小林藏起了车票").click();
      await wait("offline replay", async () => {
        const s = await state();
        return s.currentFile === mediaPath && s.replay?.episodeLabel === "第1季 第1集" &&
          s.replay.episodePositionMs != null && near(s.replay.episodePositionMs, 14000);
      });
      await atRest(positionMs);
      const [liveChoice] = await invoke("acp_watched_tracks", { mediaPath, mode: "strict", ...episode });
      const fetchPage = async from => invoke("search_watched_dialogue", {
        question: {
          mediaPath, positionMs, revision: (await state()).revision, mode: "strict", text: phrases,
          requestId: crypto.randomUUID(), subtitleChoiceId: current.choiceId,
          sources: [{ ...episode, token: liveChoice.token }],
          ...(from ? { page: { from, direction: "next" } } : {}),
        },
      });
      const p1 = await fetchPage();
      const p2 = await fetchPage(p1.id);
      check(p2.page.number === 2 && p1.id !== p2.id, "continuation reused a plan");
      const rejectReplay = async id => {
        try { await invoke("player_start_replay", { id, index: null }); }
        catch (error) { if (error.code === "InvalidState") return; throw error; }
        throw Error("obsolete page still playable");
      };
      await rejectReplay(p1.id);
      const rejectPage = async (id, message) => {
        try { await fetchPage(id); }
        catch (error) { if (error.message?.includes(message)) return; throw error; }
        throw Error("obsolete continuation accepted");
      };
      await rejectPage(p1.id, "搜索结果已失效");
      await report("change earlier");
      await rejectPage(p2.id, "无法核验所选剧集");
      await rejectReplay(p2.id);
      check(!(await state()).replay, "old page played after a track edit");
      await report("check consumed local grants, stale continuation and subtitle revision rejection");
      check(await agentCalls() === beforeLocal, "local search contacted the agent");
      byText("AI 问答").click();
      await wait("return to AI composer", () => document.querySelector("textarea:not(:disabled)"));
      check(!byText("看原片") && !document.querySelector("textarea").value.includes("林医生"), "local query leaked");
      await report("check offline literal search, scope, replay and unchanged agent call count");
      await report("restore");
      button("上一个").click();
      await wait("back to E01", async () => {
        const s = await state();
        return s.currentFile === path && ["Playing", "Paused"].includes(s.status) && s.durationMs > 30000;
      });
      const list = mode => invoke("acp_watched_episodes", { mediaPath: path, mode });
      check((await list("strict")).length === 0, "later episode disclosed in strict mode");
      check(JSON.stringify(await list("rewatch")) === "[[1,2]]", "watched later episode missing");
      await report("check strict hides watched later episode, rewatch lists it");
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
