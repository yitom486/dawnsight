// Validate Alhazen local playback and loopback HTTP Range playback without any
// external network dependency. All three fixtures support software decoding.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { existsSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const fixtureOnly = process.argv.includes("--fixture-only");
const fixtures = [
  ["seek.webm", "video/webm"],
  ["h264_10bit.mkv", "video/x-matroska"],
  ["hevc_10bit.mp4", "video/mp4"],
];

const extraCargoArgs = process.env.DAWNSIGHT_CARGO_ARGS
  ? process.env.DAWNSIGHT_CARGO_ARGS.split(/\s+/).filter(Boolean)
  : [];

async function run(label, cmd, args, env = {}) {
  console.log(`::group::${label}`);
  try {
    const child = spawn(cmd, args, {
      cwd: root,
      env: { ...process.env, ...env },
      stdio: "inherit",
      windowsHide: true,
    });
    const [code, signal] = await once(child, "exit");
    if (code !== 0) throw new Error(`${label} failed (${signal ?? code})`);
  } finally {
    console.log("::endgroup::");
  }
}

const cargoTest = (label, suite, args, env) =>
  run(
    label,
    "cargo",
    [...extraCargoArgs, "test", "--locked", "-p", "dawnsight-app", "--test", suite, "--", ...args, "--nocapture"],
    env,
  );

if (!fixtureOnly) await cargoTest("Runtime and license gate", "windows_runtime_gate", []);

for (const [name, contentType] of fixtures) {
  const fixture = join(root, "crates", "dawnsight-player", "tests", "fixtures", name);
  assert.ok(existsSync(fixture), `missing playback fixture: ${fixture}`);
  if (!fixtureOnly) {
    await cargoTest(
      `Local Alhazen playback of ${name}`,
      "playback_fixture_e2e",
      ["--ignored", "local_fixture_advances"],
      { DAWNSIGHT_PLAYBACK_FIXTURE_FILE: fixture },
    );
  }

  const video = readFileSync(fixture);
  let gets = 0;
  const server = createServer((request, response) => {
    if (request.url !== `/${name}` || !["GET", "HEAD"].includes(request.method)) {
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
      response
        .writeHead(206, {
          "Content-Type": contentType,
          "Accept-Ranges": "bytes",
          "Content-Length": end - start + 1,
          "Content-Range": `bytes ${start}-${end}/${video.length}`,
        })
        .end(request.method === "HEAD" ? undefined : video.subarray(start, end + 1));
      return;
    }
    response
      .writeHead(200, {
        "Content-Type": contentType,
        "Accept-Ranges": "bytes",
        "Content-Length": video.length,
      })
      .end(request.method === "HEAD" ? undefined : video);
  });
  try {
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const url = `http://127.0.0.1:${server.address().port}/${name}`;
    if (fixtureOnly) {
      const partial = await fetch(url, { headers: { Range: "bytes=0-15" } });
      assert.equal(partial.status, 206);
      assert.deepEqual(Buffer.from(await partial.arrayBuffer()), video.subarray(0, 16));
    } else {
      await cargoTest(
        `Loopback HTTP Alhazen playback of ${name}`,
        "playback_fixture_e2e",
        ["--ignored", "loopback_http_fixture_advances"],
        {
          DAWNSIGHT_PLAYBACK_FIXTURE_URL: url,
          NO_PROXY: "127.0.0.1,localhost",
          no_proxy: "127.0.0.1,localhost",
        },
      );
    }
    assert.ok(gets > 0, `no HTTP GET received for ${name}`);
  } finally {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
}
