import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const native = "apps/desktop/src-tauri/native/ffmpeg";
const dir = process.argv[2] ?? native;
const win = process.platform === "win32";
const pins = new Map(readFileSync(join(native, "VERSION"), "utf8").trim().split(/\r?\n/).map(line => line.split("=")));
const version = pins.get(win ? "version" : process.platform === "darwin" ? "macos_version" : "linux_version");

for (const tool of ["ffmpeg", "ffprobe"]) {
  const binary = join(dir, win ? tool + ".exe" : tool);
  const run = (...args) => execFileSync(binary, args, { encoding: "utf8" });
  const config = run("-version");
  const actual = config.split(/\s+/)[2];
  if (!version || !(actual === version || actual?.startsWith(version + "-"))) {
    throw new Error(`Unexpected ${tool} build: ${actual}, expected ${version}`);
  }
  const license = run("-hide_banner", "-L");
  if (/--enable-nonfree|not redistributable|nonfree/i.test(config + license)
      || !/GNU General Public License/i.test(license) || !/version 3/i.test(license)) {
    throw new Error(`Expected a redistributable GPLv3 build of ${tool}`);
  }
  console.log(`${tool} ${actual}: GPLv3 build flags and license checked`);
  if (tool === "ffmpeg") {
    if (!/^\s*https\s*$/m.test(run("-hide_banner", "-protocols"))) throw new Error("Missing HTTPS support");
    const encoders = new Set(run("-hide_banner", "-encoders").split("\n").map(line => line.trim().split(/\s+/)[1]));
    for (const encoder of ["libx264", "libx265", "libwebp", "libmp3lame", "aac"]) {
      if (!encoders.has(encoder)) throw new Error("Missing encoder: " + encoder);
    }
    if (!encoders.has("libaom-av1") && !encoders.has("libsvtav1")) throw new Error("Missing AV1 encoder");
  }
}
