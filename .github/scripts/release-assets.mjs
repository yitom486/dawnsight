// Build the release and updater manifest from one allowlist. Never infer
// platforms from a previous draft or from an unfinished optional build.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { releaseTag } from "./release-plan.mjs";

const text = (file) => readFileSync(file, "utf8");
const digest = (file) => "sha256:" + createHash("sha256").update(readFileSync(file)).digest("hex");

function filesUnder(root, files = new Map()) {
  for (const entry of readdirSync(root, { withFileTypes: true })) {
    const path = join(root, entry.name);
    if (entry.isDirectory()) filesUnder(path, files);
    else {
      if (!entry.isFile() || files.has(entry.name) || !statSync(path).size) {
        throw new Error("Invalid or duplicate file: " + entry.name);
      }
      files.set(entry.name, path);
    }
  }
  return files;
}

function checkedFiles(dir, names, tool, config) {
  const run = (...args) => execFileSync(tool, args, { stdio: "inherit" });
  const files = filesUnder(dir);
  const expected = names.flatMap((name) => (name.endsWith(".dmg") ? [name] : [name, name + ".sig"]));
  if (files.size !== expected.length || !expected.every((name) => files.has(name))) {
    throw new Error("Incomplete or unexpected installer set in " + dir);
  }
  for (const name of names) {
    if (!name.endsWith(".dmg")) {
      run("verify-sig", files.get(name), files.get(name + ".sig"), config);
    }
  }
  for (const name of names) {
    if (!name.endsWith("-setup.exe") && !name.endsWith(".AppImage") && !name.endsWith(".app.tar.gz"))
      continue;
    const file = files.get(name);
    for (const op of ["generate", "verify"]) {
      run(op, file, file + ".blockmap");
    }
    files.set(name + ".blockmap", file + ".blockmap");
  }
  return files;
}

export function prepare({ root, input, output, tool, repo, tag, mac, skipLinux }) {
  const config = join(root, "apps/desktop/src-tauri/tauri.conf.json");
  const { version } = JSON.parse(text(config));
  const expectedTag = releaseTag("v" + version);
  if (tag && tag !== expectedTag) throw new Error("Cannot stage another version");
  const app = "Dawnsight_" + version;
  const win = app + "_x64-setup.exe";
  const linux = app + "_amd64.AppImage";
  const darwin = "Dawnsight_aarch64.app.tar.gz";
  const alias = "Dawnsight.app.tar.gz";
  const targets = { "windows-x86_64": win };
  const selected = [checkedFiles(join(input, "windows"), [win, app + "_x64_en-US.msi"], tool, config)];
  if (!skipLinux) {
    selected.push(
      checkedFiles(
        join(input, "linux"),
        [linux, app + "_amd64.deb", "Dawnsight-" + version + "-1.x86_64.rpm"],
        tool,
        config,
      ),
    );
    targets["linux-x86_64"] = linux;
  }

  const lines = text(join(root, "CHANGELOG.md")).split(/\r?\n/);
  const section = lines.findIndex(
    (line) => line.startsWith("## " + version + " ") || line === "## " + version,
  );
  const next = lines.findIndex((line, i) => i > section && line.startsWith("## "));
  let notes =
    section < 0
      ? ""
      : lines
          .slice(section + 1, next < 0 ? undefined : next)
          .join("\n")
          .trim();
  if (!notes) notes = "Dawnsight " + expectedTag;
  if (skipLinux) notes += "\n\n> 本版本不提供 Linux 安装包，请继续使用上一版本。";

  if (mac) {
    try {
      const files = checkedFiles(join(input, "macos"), [app + "_aarch64.dmg", darwin, alias], tool, config);
      if (digest(files.get(darwin)) !== digest(files.get(alias))) throw new Error("macOS aliases differ");
      selected.push(files);
      targets["darwin-aarch64"] = darwin;
    } catch (error) {
      console.warn("::warning::Omitting macOS: " + error.message.split("\n")[0]);
    }
  }
  if (!targets["darwin-aarch64"]) {
    if (skipLinux) throw new Error("Windows + macOS mode requires a verified macOS build");
    notes += "\n\n> 发布时没有通过完整验证的 macOS 安装包，本次仅提供 Windows 和 Linux 版本。";
  }

  // A fresh directory prevents stale assets from leaking into two-platform releases.
  mkdirSync(output);
  for (const files of selected) {
    for (const [name, path] of files) copyFileSync(path, join(output, name));
  }
  const platforms = {};
  for (const [platform, name] of Object.entries(targets)) {
    const url = "https://github.com/" + repo + "/releases/download/" + expectedTag + "/" + name;
    platforms[platform] = { signature: text(join(output, name + ".sig")), url };
  }
  const manifest = { version, notes, pub_date: new Date().toISOString(), platforms };
  writeFileSync(join(output, "latest.json"), JSON.stringify(manifest, null, 2) + "\n");
  return manifest;
}

export function verifyDraft(dir, remote) {
  const files = filesUnder(dir);
  if (files.size !== remote.length || new Set(remote.map((asset) => asset.name)).size !== files.size) {
    throw new Error("Unexpected files in release draft");
  }
  for (const asset of remote) {
    const path = files.get(asset.name);
    if (
      !path ||
      asset.state !== "uploaded" ||
      asset.size !== statSync(path).size ||
      digest(path) !== asset.digest
    ) {
      throw new Error("Draft asset mismatch: " + asset.name);
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv[2] === "verify") {
    verifyDraft("public-assets", JSON.parse(text(0)));
  } else {
    const env = process.env;
    const result = prepare({
      root: "source",
      input: "downloads",
      output: "public-assets",
      tool: "source/target/release/dawnsight-blockmap",
      repo: env.GITHUB_REPOSITORY,
      tag: env.RELEASE_TAG,
      mac: env.MAC_DOWNLOADED === "true",
      skipLinux: env.SKIP_LINUX === "true",
    });
    writeFileSync("release-notes.md", result.notes + "\n");
    console.log("Verified update targets: " + Object.keys(result.platforms).join(", "));
  }
}
