// Regression checks for the desktop toolchain. Run with Bun after a frozen
// install. An unfamiliar license expression needs review, including OR cases.
// This does not audit system libraries, patents or the final installers.
import { execFileSync } from "node:child_process";

const problems = new Set();
const cargo = Bun.TOML.parse(await Bun.file("Cargo.lock").text()).package;
const bun = Object.values(Bun.JSONC.parse(await Bun.file("bun.lock").text()).packages);
const locked = new Set(bun.map(([ref]) => ref));
const removed = new Set(["option-ext", "cssparser", "cssparser-macros", "selectors", "dtoa-short"]);
for (const { name } of cargo) {
  if (removed.has(name)) problems.add("Cargo.lock reintroduced " + name);
}
for (const name of ["dirs-sys", "dom_query"]) {
  const entries = cargo.filter((pkg) => pkg.name === name);
  if (entries.length !== 1 || entries[0].source || !entries[0].version.includes("+dawnsight.")) {
    problems.add("Review the workspace patch for " + name);
  }
}
// Match resolved packages. Vite declares an optional peer even when absent.
for (const ref of locked) {
  if (/^(?:lightningcss|@parcel\/css)(?:-[^@]+)?@/.test(ref)) {
    problems.add("bun.lock resolved " + ref);
  }
}

function checkProblems() {
  if (!problems.size) return;
  for (const problem of problems) console.error(problem);
  process.exit(1);
}
checkProblems();

const review = /\b(?:[AL]?GPL|MPL|EPL|EUPL|CDDL|CPL|OSL|SSPL|BUSL|CC-BY-(?:NC|SA))(?:\b|v?\d)/i;
const choices = new Map([
  // Selected terms and notices are recorded in THIRD_PARTY_NOTICES.md.
  ["dompurify@3.5.1", "(MPL-2.0 OR Apache-2.0)"],
  ["jszip@3.10.2", "(MIT OR GPL-3.0-or-later)"],
  ["khroma@2.1.0", undefined], // MIT in the package's lowercase license file
]);

// Inspect physical installations for this host in Bun's isolated workspace.
// Ignore stale cached versions and foreign-platform optional binaries.
const installed = new Set();
for (const pattern of ["*/node_modules/*/package.json", "*/node_modules/@*/*/package.json"]) {
  const manifests = new Bun.Glob(pattern).scanSync({ cwd: "node_modules/.bun", absolute: true });
  for (const file of manifests) {
    const { name, version, license } = await Bun.file(file).json();
    const ref = name + "@" + version;
    if (!locked.has(ref)) continue;
    installed.add(ref);
    if (choices.has(ref) && choices.get(ref) === license) continue;
    if (typeof license !== "string" || !license || review.test(license)) {
      problems.add(ref + " needs license review (" + (license || "unspecified") + ")");
    }
  }
}
for (const [ref, , meta] of bun) {
  if (ref.includes("@workspace:") || meta?.os || meta?.cpu) continue;
  // Optional dependencies of the WASM fallback are absent on native hosts.
  if (!installed.has(ref) && !/^(?:@emnapi\/|@napi-rs\/wasm-runtime@|@tybys\/wasm-util@)/.test(ref)) {
    problems.add("Missing " + ref + ". Run bun install --frozen-lockfile");
  }
}
checkProblems();

const target = process.argv[2];
function checkCargo(experimental) {
  const tree = execFileSync("cargo", [
    "tree", "--locked", "--workspace", "--edges", "normal,build,dev",
    ...(experimental ? ["--features", "dawnsight-app/experimental-truehd"] : []),
    "--prefix", "none", "--format", "{p}|{l}|{f}", ...(target ? ["--target", target] : []),
  ], { encoding: "utf8", maxBuffer: 8 * 1024 * 1024 });
  const crates = new Set(
    tree.trim().split(/\r?\n/).filter(Boolean).map((line) => line.replace(/ \(\*\)$/, "")),
  );
  const required = new Set(["dawnsight-engine", "oxideav-ac3", "alac", "oxideav-dts"]);
  if (experimental) {
    required.add("truehd");
    required.add("oamd");
  }
  for (const line of crates) {
    const [pkg, license, enabled] = line.split("|");
    const name = pkg.split(" ")[0];
    required.delete(name);
    if (name === "alhazen-core") {
      problems.add("Unexpected upstream alhazen-core alongside the Dawnsight engine");
    }
    if (name === "dawnsight-engine") {
      const features = new Set(enabled.split(","));
      for (const feature of ["native-ac3", "native-alac", "native-dts"]) {
        if (!features.has(feature)) problems.add("dawnsight-engine " + feature + " is disabled");
      }
      if (features.has("native-truehd") !== experimental) {
        problems.add("TrueHD must be opt-in through dawnsight-app/experimental-truehd");
      }
      if (features.has("ffmpeg-cli")) problems.add("dawnsight-engine ffmpeg-cli must stay disabled");
    }
    if (name === "truehd" || name === "oamd") {
      if (!experimental) problems.add(pkg + " in default build");
      if (license !== "Apache-2.0") problems.add(pkg + " no longer matches Apache-2.0");
    }
    if (name === "alac" && license !== "MIT/Apache-2.0") {
      problems.add(pkg + " no longer matches the selected Apache-2.0 terms");
    }
    if (["oxideav-ac3", "oxideav-core", "oxideav-dts"].includes(name) && license !== "MIT") {
      problems.add(pkg + " no longer matches the MIT notice");
    }
    if (review.test(license) || (!license && !pkg.startsWith("dawnsight-"))) {
      problems.add(pkg + " needs license review (" + (license || "unspecified") + ")");
    }
  }
  for (const name of required) problems.add("Missing playback dependency " + name);
  return crates.size;
}

const standard = checkCargo(false);
const experimental = checkCargo(true);
checkProblems();
console.log("Checked both lockfiles, " + standard + " default and " + experimental + " experimental Cargo packages (" + (target || "host") +
  ") and " + installed.size + " installed Bun packages (host).");
