import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, readdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { prepare, verifyDraft } from "./release-assets.mjs";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "dawnsight-release-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const config = join(root, "apps/desktop/src-tauri");
  mkdirSync(config, { recursive: true });
  writeFileSync(join(config, "tauri.conf.json"), '{"version":"1.2.3"}');
  writeFileSync(join(root, "CHANGELOG.md"), "## 1.2.3 — test\n\nFirst\nSecond\n\n## 1.2.2 — old\nOld text");
  const tool = join(root, "test-blockmap");
  // Stand-in for the Rust CLI. Only the release decision is under test.
  writeFileSync(
    tool,
    '#!/bin/sh\ncase "$1" in\nverify-sig) grep -qx signed "$3";;\ngenerate) echo ok > "$3";;\nverify) test -s "$3";;\n*) exit 1;;\nesac\n',
    { mode: 0o700 },
  );
  const input = join(root, "input");
  const output = join(root, "out");
  for (const [platform, names] of Object.entries({
    windows: ["Dawnsight_1.2.3_x64-setup.exe", "Dawnsight_1.2.3_x64_en-US.msi"],
    linux: ["Dawnsight_1.2.3_amd64.AppImage", "Dawnsight_1.2.3_amd64.deb", "Dawnsight-1.2.3-1.x86_64.rpm"],
    macos: ["Dawnsight_1.2.3_aarch64.dmg", "Dawnsight_aarch64.app.tar.gz", "Dawnsight.app.tar.gz"],
  })) {
    const dir = join(input, platform, "bundle");
    mkdirSync(dir, { recursive: true });
    for (const name of names) {
      writeFileSync(join(dir, name), "binary");
      if (!name.endsWith(".dmg")) writeFileSync(join(dir, name + ".sig"), "signed");
    }
  }
  return { root, input, output, tool, repo: "example/repo", tag: "v1.2.3", mac: true, skipLinux: false };
}

test("signed three-platform set produces the three updater URLs and both Mac indices", (t) => {
  const opts = fixture(t);
  const { platforms, notes } = prepare(opts);
  assert.deepEqual(Object.keys(platforms).sort(), ["darwin-aarch64", "linux-x86_64", "windows-x86_64"]);
  assert.equal(notes, "First\nSecond");
  assert.equal(
    platforms["darwin-aarch64"].url,
    "https://github.com/example/repo/releases/download/v1.2.3/Dawnsight_aarch64.app.tar.gz",
  );
  assert.equal(readdirSync(opts.output).length, 20);
});

for (const mode of ["late", "missing", "bad-signature", "different-alias"]) {
  test("Mac " + mode + " leaves exactly the two verified platforms", (t) => {
    const opts = fixture(t);
    const dir = join(opts.input, "macos", "bundle");
    if (mode === "late") opts.mac = false;
    if (mode === "missing") rmSync(join(dir, "Dawnsight_1.2.3_aarch64.dmg"));
    if (mode === "bad-signature") writeFileSync(join(dir, "Dawnsight.app.tar.gz.sig"), "bad");
    if (mode === "different-alias") writeFileSync(join(dir, "Dawnsight.app.tar.gz"), "different");
    const warn = t.mock.method(console, "warn", () => {});
    const { platforms, notes } = prepare(opts);
    assert.equal(warn.mock.callCount(), mode === "late" ? 0 : 1);
    assert.match(notes, /仅提供 Windows 和 Linux/);
    assert.deepEqual(Object.keys(platforms).sort(), ["linux-x86_64", "windows-x86_64"]);
    assert.equal(readdirSync(opts.output).length, 13);
    assert.equal(
      readdirSync(opts.output).some((n) => /\.(dmg|tar\.gz)/.test(n)),
      false,
    );
    assert.throws(() => verifyDraft(opts.output, [{ name: "stale.dmg" }]), /Unexpected files/);
  });
}

test("invalid mandatory assets, mismatched tags and a Windows-only release are blocked", (t) => {
  const opts = fixture(t);
  assert.throws(() => prepare({ ...opts, tag: "v1.2.4" }), /another version/);
  assert.throws(() => prepare({ ...fixture(t), skipLinux: true, mac: false }), /requires a verified macOS/);
  writeFileSync(join(opts.input, "linux/bundle/Dawnsight_1.2.3_amd64.AppImage.sig"), "bad");
  assert.throws(() => prepare(opts), /verify-sig/);
  const broken = fixture(t);
  rmSync(join(broken.input, "windows/bundle/Dawnsight_1.2.3_x64-setup.exe.sig"));
  assert.throws(() => prepare(broken), /Incomplete/);
});

test("explicit Windows + Mac mode does not include Linux in the updater", (t) => {
  const opts = fixture(t);
  const { platforms, notes } = prepare({ ...opts, skipLinux: true });
  assert.deepEqual(Object.keys(platforms).sort(), ["darwin-aarch64", "windows-x86_64"]);
  assert.match(notes, /不提供 Linux/);
  assert.equal(
    readdirSync(opts.output).some((name) => /\.(rpm|AppImage|deb)/.test(name)),
    false,
  );
});
