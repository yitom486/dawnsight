import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, renameSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { changedFiles, classify, previousCI } from "./ci-scope.mjs";

const docs = { frontend: false, native: false, windows: false, bundles: false };
const all = { frontend: true, native: true, windows: true, bundles: true };

test("release docs and agent instructions need no builds", () => {
  assert.deepEqual(
    classify([
      "README.md",
      "AGENTS.md",
      "ARCHITECTURE.md",
      "ROADMAP.md",
      "CHANGELOG.md",
      "docs/ai-native-video-player.md",
      ".agents/skills/verify-dawnsight/SKILL.md",
    ]),
    docs,
  );
});

test("a shallow checkout sees earlier commits and both sides of a rename into docs", (t) => {
  const dir = mkdtempSync(join(tmpdir(), "dawnsight-git-"));
  const cwd = process.cwd();
  t.after(() => {
    process.chdir(cwd);
    rmSync(dir, { recursive: true, force: true });
  });
  process.chdir(dir);
  const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
  const commit = () => {
    git("add", "--all");
    git(
      "-c",
      "user.name=Test",
      "-c",
      "user.email=test@example.invalid",
      "commit",
      "-qm",
      "test",
      "--no-gpg-sign",
    );
  };
  git("init", "-q", "--initial-branch=main", "origin");
  process.chdir("origin");
  mkdirSync("crates");
  writeFileSync("crates/embedded.md", "prompt");
  commit();
  const base = git("rev-parse", "HEAD");
  renameSync("crates/embedded.md", "README.md");
  commit();
  writeFileSync("AGENTS.md", "docs");
  commit();
  process.chdir(dir);
  git("clone", "-q", "--depth=2", pathToFileURL(join(dir, "origin")).href, "checkout");
  process.chdir("checkout");
  assert.deepEqual(changedFiles("pull_request"), ["AGENTS.md"]);
  assert.deepEqual(classify(changedFiles("push", base)), { ...docs, native: true });
  assert.deepEqual(classify(changedFiles("push", "0".repeat(40))), all);
  assert.deepEqual(classify(changedFiles("workflow_dispatch")), all);
});

test("changes are combined, including moves, deletions and large diffs", () => {
  const frontend = "apps/desktop/src/App.tsx";
  const native = "crates/dawnsight-player/src/service.rs";
  assert.deepEqual(classify([frontend, "docs/start.md", "packages/ui/src/chip.tsx"]), {
    ...docs,
    frontend: true,
  });
  assert.deepEqual(classify([native, "README.md"]), { ...docs, native: true });
  assert.deepEqual(classify([native, frontend]), { ...docs, frontend: true, native: true });
  assert.deepEqual(classify([...Array(301).fill("docs/test.md"), "Cargo.lock"]), all);
});

test("embedded Markdown is code and license resources require installer checks", () => {
  for (const p of ["chat_genui.md", "display_cards.md", "display_replay.md"]) {
    assert.equal(classify(["crates/dawnsight-mcp/src/" + p]).native, true);
  }
  for (const p of [
    "LICENSE",
    "THIRD_PARTY_NOTICES.md",
    "licenses/notice.md",
    "vendor/dirs-sys/LICENSE-MIT",
    "Cargo.lock",
    "bun.lock",
    "apps/desktop/package.json",
    "packages/ui/package.json",
    "crates/dawnsight-mcp/Cargo.toml",
    ".github/workflows/release.yml",
    "apps/desktop/src-tauri/tauri.macos.conf.json",
    "apps/desktop/src-tauri/build.rs",
    "utils/unknown",
    "README.md\nother",
  ]) {
    assert.deepEqual(classify([p]), all, p);
  }
  assert.equal(classify(["apps/desktop/src-tauri/src/player/underlay/mod.rs"]).windows, true);
  assert.equal(classify(["apps/desktop/src-tauri/src/acp/native_engine/mod.rs"]).bundles, true);
  assert.deepEqual(classify(null), all);
  assert.deepEqual(classify([]), all);
});

test("CI reuse requires the same repository, exact commit and complete manual gates", () => {
  const repo = { full_name: process.env.GITHUB_REPOSITORY ?? "org/repo" };
  process.env.GITHUB_REPOSITORY = repo.full_name;
  const sha = "e".repeat(40);
  const run = {
    id: 17,
    head_sha: sha,
    head_repository: repo,
    repository: repo,
    path: ".github/workflows/ci.yml",
    event: "workflow_dispatch",
    status: "completed",
    conclusion: "success",
  };
  const jobs = [
    "Validate (frontend)",
    "Validate (windows)",
    "Validate (linux)",
    "linux-bundle / Linux AppImage + deb",
  ].map((name) => ({ name, conclusion: "success" }));
  jobs[1].steps = [{ name: "Build Windows debug installers", conclusion: "success" }];
  const check = (props = {}) =>
    previousCI(sha, (path) =>
      path.startsWith("workflows/") ? { workflow_runs: [{ ...run, ...props }] } : { jobs },
    );
  assert.equal(check(), 17);
  for (const p of [
    { event: "pull_request" },
    { head_sha: "0".repeat(40) },
    { conclusion: "failure" },
    { head_repository: { full_name: "fork/repo" } },
    { status: "in_progress" },
    { path: ".github/workflows/other.yml" },
  ]) {
    assert.equal(check(p), undefined);
  }
  jobs[1].steps[0].conclusion = "skipped";
  assert.equal(check(), undefined);
  jobs[1].steps[0].conclusion = "success";
  jobs.pop();
  assert.equal(check(), undefined);
});
