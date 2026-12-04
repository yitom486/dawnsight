// Resumable download for a pinned native dependency. Only a file that has
// passed the expected SHA-256 is written to the cache destination.
import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { once } from "node:events";
import { createReadStream } from "node:fs";
import { mkdir, rename, rm, stat } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

async function sha256(file) {
  const hash = createHash("sha256");
  try {
    for await (const chunk of createReadStream(file)) hash.update(chunk);
  } catch (error) {
    if (error.code === "ENOENT") return null;
    throw error;
  }
  return hash.digest("hex");
}

export async function fetchPinnedArchive({
  url, digest, archive, partial, attempts = 5, attemptSeconds = 300, retryDelayMs = 1000,
}) {
  if (!/^[a-f0-9]{64}$/.test(digest) || resolve(archive) === resolve(partial)) {
    throw new Error("Expected a SHA-256 digest and distinct archive/partial paths");
  }
  const cached = await sha256(archive);
  if (cached === digest) {
    console.log("Native archive cache hit (SHA-256 verified)");
    return;
  }
  if (cached !== null) {
    console.warn("Discarding a cached archive with the wrong SHA-256");
    await rm(archive);
  }
  await mkdir(dirname(archive), { recursive: true });
  await mkdir(dirname(partial), { recursive: true });
  for (let i = 1; i <= attempts; i++) {
    const bytes = (await stat(partial).catch((error) => {
      if (error.code === "ENOENT") return null;
      throw error;
    }))?.size ?? 0;
    if (bytes > 0 && await sha256(partial) === digest) {
      await rename(partial, archive);
      return;
    }
    console.log(`Native archive download ${i}/${attempts}, offset ${bytes} bytes`);
    const child = spawn(process.platform === "win32" ? "curl.exe" : "curl", [
      "--location", "--fail", "--silent", "--show-error",
      "--connect-timeout", "20", "--max-time", String(attemptSeconds),
      ...(bytes ? ["--continue-at", "-"] : []),
      "--output", partial, url,
    ], { stdio: "inherit", windowsHide: true });
    const [code] = await once(child, "exit");
    if (await sha256(partial) === digest) {
      await rename(partial, archive);
      return;
    }
    if (code === 0 || code === 33 || code === 36) {
      console.warn(code === 0 ? "Downloaded archive failed SHA-256" : "Server refused the resume range; restarting");
      await rm(partial, { force: true });
    }
    if (i < attempts) await delay(retryDelayMs);
  }
  throw new Error("Pinned native archive could not be downloaded and verified");
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [url, digest, archive, partial] = process.argv.slice(2);
  await fetchPinnedArchive({ url, digest, archive, partial });
}
