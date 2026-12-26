// Inherit the runner's native environment. On Windows, Git Bash puts its
// own link.exe ahead of MSVC, even after msvc-dev-cmd initialized the job.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));
const replayFixture = fileURLToPath(
  new URL("../crates/dawnsight-player/tests/fixtures/dual-audio.mkv", import.meta.url),
);

function cargoTest(label, args, options = {}) {
  console.log(`::group::${label}`);
  try {
    const result = spawnSync("cargo", ["test", "--locked", ...args], {
      cwd: root,
      encoding: "utf8",
      stdio: "inherit",
      ...options,
    });
    if (result.stdout) process.stdout.write(result.stdout);
    if (result.error) throw result.error;
    if (result.status !== 0) throw new Error(`${label} failed (${result.signal ?? result.status})`);
    return result.stdout;
  } finally {
    console.log("::endgroup::");
  }
}

cargoTest("Playback, split HTTP, media extraction, subtitles and ASR", [
  "-p", "dawnsight-player",
  "-p", "dawnsight-media",
  "-p", "dawnsight-subtitle",
  "-p", "dawnsight-asr",
  "--tests",
]);

const replay = cargoTest(
  "Native replay, cancellation and return",
  ["-p", "dawnsight-player", "--lib", "--", "--ignored", "--exact", "service::replay::tests::native_replay"],
  {
    env: { ...process.env, DAWNSIGHT_REPLAY_FIXTURE: replayFixture },
    stdio: ["ignore", "pipe", "inherit"],
  },
);
// A renamed or missing test also exits successfully with zero matches.
assert.match(replay, /test result: ok\. 1 passed;/, "Native replay did not run exactly once");

cargoTest("MCP media and stdio protocol", [
  "-p", "dawnsight-mcp", "--features", "test-support", "--lib", "--test", "chapter_blackbox_stdio",
]);
