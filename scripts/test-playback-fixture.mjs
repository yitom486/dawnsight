// Generate a small synthetic video without a network dependency. Validate the
// Windows loader, local playback and loopback HTTP playback in separate steps.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const isWindows = process.platform === "win32";
const ffmpegName = isWindows ? "ffmpeg.exe" : "ffmpeg";
const stagedFfmpeg = join(root, "apps", "desktop", "src-tauri", "native", "ffmpeg", ffmpegName);
const ffmpeg = process.env.DAWNSIGHT_FIXTURE_FFMPEG ?? (existsSync(stagedFfmpeg) ? stagedFfmpeg : ffmpegName);
const dir = mkdtempSync(join(tmpdir(), "dawnsight-playback-"));
const fixture = join(dir, "fixture.mp4");
let server;

async function run(label, cmd, args, env = {}) {
  console.log(`::group::${label}`);
  try {
    const child = spawn(cmd, args, {
      cwd: root, env: { ...process.env, ...env }, stdio: "inherit", windowsHide: true,
    });
    const [code, signal] = await once(child, "exit");
    if (code !== 0) throw new Error(`${label} failed (${signal ?? code})`);
  } finally {
    console.log("::endgroup::");
  }
}

const cargoTest = (label, suite, args, env) => run(
  label, "cargo", ["test", "--locked", "-p", "dawnsight-app", "--test", suite, "--", ...args, "--nocapture"], env,
);

try {
  if (isWindows && !process.argv.includes("--fixture-only")) {
    await cargoTest("1. Windows native library load", "windows_runtime_gate", []);
  }
  await run("Generate local H.264 fixture", ffmpeg, [
    "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi",
    "-i", "testsrc2=size=160x90:rate=15", "-t", "4", "-an",
    "-c:v", "libx264", "-threads", "1", "-pix_fmt", "yuv420p", "-movflags", "+faststart", fixture,
  ]);

  if (!process.argv.includes("--fixture-only")) {
    await cargoTest("2. Local libmpv playback", "playback_fixture_e2e", ["--ignored", "local_fixture_advances"], {
      DAWNSIGHT_PLAYBACK_FIXTURE_FILE: fixture,
    });
  }

  const video = readFileSync(fixture);
  let gets = 0;
  server = createServer((request, response) => {
    if (request.url !== "/fixture.mp4" || !["GET", "HEAD"].includes(request.method)) {
      response.writeHead(404).end();
      return;
    }
    if (request.method === "GET") gets++;
    const range = request.headers.range;
    if (range) {
      const match = /^bytes=(\d+)-(\d*)$/.exec(range);
      const start = match ? Number(match[1]) : video.length;
      const end = match?.[2] ? Math.min(Number(match[2]), video.length - 1) : video.length - 1;
      if (start > end || start >= video.length) {
        response.writeHead(416, { "Content-Range": `bytes */${video.length}` }).end();
        return;
      }
      response.writeHead(206, {
        "Content-Type": "video/mp4",
        "Accept-Ranges": "bytes",
        "Content-Length": end - start + 1,
        "Content-Range": `bytes ${start}-${end}/${video.length}`,
      }).end(request.method === "HEAD" ? undefined : video.subarray(start, end + 1));
      return;
    }
    response.writeHead(200, {
      "Content-Type": "video/mp4",
      "Accept-Ranges": "bytes",
      "Content-Length": video.length,
    }).end(request.method === "HEAD" ? undefined : video);
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const url = `http://127.0.0.1:${server.address().port}/fixture.mp4`;

  if (process.argv.includes("--fixture-only")) {
    // Support checking the server and asset even on hosts without the GUI
    // build dependencies. This mode is not a substitute for libmpv playback.
    const partial = await fetch(url, { headers: { Range: "bytes=0-15" } });
    assert.equal(partial.status, 206);
    assert.deepEqual(Buffer.from(await partial.arrayBuffer()), video.subarray(0, 16));
    await run("Decode the local and HTTP fixtures without Tauri", ffmpeg, [
      "-hide_banner", "-loglevel", "error", "-i", fixture, "-i", url, "-map", "0:v", "-map", "1:v", "-f", "null", "-",
    ]);
  } else {
    await cargoTest("3. Loopback HTTP libmpv playback", "playback_fixture_e2e", ["--ignored", "loopback_http_fixture_advances"], {
      DAWNSIGHT_PLAYBACK_FIXTURE_URL: url,
      NO_PROXY: "127.0.0.1,localhost",
      no_proxy: "127.0.0.1,localhost",
    });
  }
  assert.ok(gets > 0, "the fixture server never received an HTTP GET");
} finally {
  if (server) {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
  rmSync(dir, { force: true, recursive: true });
}
