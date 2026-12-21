#!/usr/bin/env node
// Build the ACP sidecar engine binary from @yitom/acp-client.
//
// The engine (src/adapters/driving/sidecar/main.ts in the acp-client repo) speaks newline
// JSON-RPC over stdio; the Tauri backend spawns it as an externalBin
// sidecar (`bin/acp-engine`) and translates its protocol into the
// long-standing `acp_*` Tauri commands the frontend already uses.
//
// Usage:
//   node scripts/build-acp-engine.mjs [--target <triple>]
// Env:
//   ACP_CLIENT_DIR  explicit local acp-client checkout (optional)
//   ACP_ENGINE_OUT  output directory (default: apps/desktop/src-tauri/bin)
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const require = createRequire(import.meta.url);
const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");

function argValue(flag) {
  const i = process.argv.indexOf(flag);
  return i >= 0 ? process.argv[i + 1] : undefined;
}

function defaultTriple() {
  // Tauri resolves externalBin by the Rust host triple, so ask rustc first.
  try {
    const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(/^host: (\S+)$/m);
    if (host) return host[1];
  } catch {
    // rustc missing: fall back to the per-OS default below
  }
  if (process.platform === "win32") return "x86_64-pc-windows-msvc";
  if (process.platform === "darwin") return "aarch64-apple-darwin";
  return "x86_64-unknown-linux-gnu";
}

function resolveSidecarEntry() {
  if (process.env.ACP_CLIENT_DIR) {
    const candidate = resolve(process.env.ACP_CLIENT_DIR, "src", "adapters", "driving", "sidecar", "main.ts");
    if (!existsSync(candidate)) {
      throw new Error(`ACP_CLIENT_DIR does not contain the current sidecar entry: ${candidate}`);
    }
    return candidate;
  }
  try {
    return require.resolve("@yitom/acp-client/sidecar");
  } catch {
    return null;
  }
}

const outDir = resolve(
  process.env.ACP_ENGINE_OUT ??
  join(root, "apps", "desktop", "src-tauri", "bin"),
);
const triple = argValue("--target") ?? process.env.ACP_TARGET ?? defaultTriple();
const exe = process.platform === "win32" ? ".exe" : "";
const entry = resolveSidecarEntry();
const out = join(outDir, `acp-engine-${triple}${exe}`);

if (!entry) {
  console.error(`[acp-engine] sidecar entry could not be resolved from @yitom/acp-client or an explicit ACP_CLIENT_DIR.`);
  console.error(`[acp-engine] please run: bun install --frozen-lockfile`);
  process.exit(1);
}
mkdirSync(outDir, { recursive: true });

console.log(`[acp-engine] building ${entry}`);
console.log(`[acp-engine]   -> ${out}`);
execFileSync("bun", ["build", entry, "--compile", "--outfile", out],
  { cwd: root, stdio: "inherit" });
console.log("[acp-engine] done");
