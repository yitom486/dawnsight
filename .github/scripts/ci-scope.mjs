import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { api, completedRuns, output } from "./workflow-runs.mjs";

const full = { frontend: true, native: true, windows: true, bundles: true };

// Some Markdown is embedded by Rust or shipped in installers. Only skip known docs.
const docs =
  /^(?:(?:AGENTS|README|ARCHITECTURE|ROADMAP|CHANGELOG)\.md|docs\/.*\.(?:md|png|webp|jpe?g|svg)|ui\/.*\.(?:md|png)|\.agents\/skills\/.*\.md|\.cursor\/rules\/.*\.mdc|apps\/desktop\/src\/test\/manual-.*\.md)$/;
const ui =
  /^(?:apps\/desktop\/(?:src\/|public\/|build\/|index\.html$|vite\.config\.ts$|tsconfig[^/]*\.json$)|packages\/[^/]+\/(?:src\/|tsconfig[^/]*\.json$)|\.oxlintrc\.json$)/;
const rust = /^(?:crates|vendor|apps\/desktop\/src-tauri)\//;
const desktop = "apps/desktop/src-tauri/";
const win = /^(?:windows\/|src\/player\/underlay\/)/;
const linux = /^src\/acp\/(?:engine\.rs$|native_engine\/)/;
const packaging =
  /^(?:tauri[^/]*\.conf\.json$|build\.rs$|icons\/|native\/|capabilities\/|permissions\/|Info\.plist$|.*\.entitlements$)/;

export function classify(files) {
  if (!files?.length) return full;
  const scope = { frontend: false, native: false, windows: false, bundles: false };
  for (const file of files) {
    if (docs.test(file)) continue;
    if (ui.test(file)) {
      scope.frontend = true;
      continue;
    }
    // Lockfiles, manifests, shared scripts, CI logic and unknown paths get all checks.
    if (!rust.test(file) || /\/(?:Cargo\.toml|Cargo\.lock|LICENSE[^/]*)$/.test(file)) return full;
    scope.native = true;
    if (file.startsWith(desktop)) {
      const path = file.slice(desktop.length);
      if (packaging.test(path)) return full;
      scope.windows ||= win.test(path);
      scope.bundles ||= linux.test(path);
    }
  }
  return scope;
}

export function changedFiles(event, before) {
  if (event !== "push" && event !== "pull_request") return null;
  const git = (...args) => execFileSync("git", args, { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 });
  const base = event === "pull_request" ? "HEAD^1" : before;
  if (event === "push" && (!/^[a-f0-9]{40}$/.test(base) || /^0+$/.test(base))) return null;
  try {
    if (event === "push" && git("rev-parse", "HEAD^1").trim() !== base) {
      git("fetch", "--no-tags", "--depth=1", "origin", base);
    }
    // Include both sides of moves and the full push, not just the last commit.
    return git("diff", "--name-only", "-z", "--no-renames", base, "HEAD").split("\0").filter(Boolean);
  } catch {
    console.warn("::warning::Cannot determine changed paths. Running all gates.");
    return null;
  }
}

export function previousCI(sha, get = api) {
  for (const run of completedRuns("ci.yml", sha, get)) {
    if (run.event !== "workflow_dispatch") continue;
    const { jobs } = get("runs/" + run.id + "/jobs?per_page=100");
    const passed = (name) => jobs.some((j) => j.name === name && j.conclusion === "success");
    if (
      ["Validate (frontend)", "Validate (windows)", "Validate (linux)"].every(passed) &&
      jobs.some((j) => j.name.endsWith("Linux AppImage + deb") && j.conclusion === "success") &&
      jobs.some(
        (j) =>
          j.name === "Validate (windows)" &&
          j.steps?.some((s) => s.name === "Build Windows debug installers" && s.conclusion === "success"),
      )
    ) {
      return run.id;
    }
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { GITHUB_EVENT_NAME: event, PUSH_BASE, GITHUB_SHA } = process.env;
  const scope = classify(changedFiles(event, PUSH_BASE));
  let reuse;
  if (event === "push" && (scope.frontend || scope.native)) {
    try {
      reuse = previousCI(GITHUB_SHA);
    } catch {
      console.warn("::warning::Could not verify prior CI. Running the applicable checks.");
    }
  }
  console.log(reuse ? "Verified exact-commit CI run " + reuse : scope);
  output(reuse ? { frontend: false, native: false, windows: false, bundles: false } : scope);
}
