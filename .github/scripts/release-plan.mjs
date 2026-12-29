import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { api, completedRuns, output } from "./workflow-runs.mjs";

function artifactsReady(run, platforms, get) {
  const { artifacts } = get("runs/" + run.id + "/artifacts?per_page=100");
  return platforms.every((platform) => {
    const matches = artifacts.filter((a) => a.name === "lumina-" + platform);
    const [a] = matches;
    return (
      matches.length === 1 &&
      !a.expired &&
      a.size_in_bytes > 0 &&
      /^sha256:[a-f0-9]{64}$/.test(a.digest) &&
      a.workflow_run?.id === run.id &&
      a.workflow_run?.head_sha === run.head_sha
    );
  });
}

// Only the blank-tag path records this step, after all required jobs and
// signature checks. A warm cache or a manual build of another tag cannot qualify.
export function candidate(sha, get = api) {
  for (const run of completedRuns("release.yml", sha, get)) {
    if (run.event !== "workflow_dispatch") continue;
    const { jobs } = get("runs/" + run.id + "/jobs?per_page=100");
    const verified = jobs.some(
      (j) =>
        j.conclusion === "success" &&
        j.steps?.some(
          (s) => s.name === "Record verified Windows and Linux candidate" && s.conclusion === "success",
        ),
    );
    if (verified && artifactsReady(run, ["windows", "linux"], get)) return run.id;
  }
}

export function macBuild(sha, tag, get = api) {
  for (const run of completedRuns("release-macos.yml", sha, get)) {
    const fromTag = run.event === "push" && run.head_branch === tag;
    if ((fromTag || run.event === "workflow_dispatch") && artifactsReady(run, ["macos"], get)) return run.id;
  }
}

// A signed Windows + Linux candidate is already at the cutoff. The stage job
// can still pick up a Mac package prepared alongside it, without starting over.
export function shouldStartMac(sha, tag, get = api) {
  return !candidate(sha, get) && !macBuild(sha, tag, get);
}

export function releaseTag(tag) {
  if (tag && !/^v\d+\.\d+\.\d+(?:-[a-zA-Z0-9.-]+)?$/.test(tag)) throw new Error("Invalid release tag");
  return tag;
}

function findRun(lookup, fallback) {
  try {
    return lookup() ?? "";
  } catch {
    console.warn("::warning::Cannot confirm a reusable run. " + fallback);
    return "";
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const env = process.env;
  const tag = releaseTag(env.RELEASE_TAG || "");
  if (process.argv[2] === "plan") {
    if (tag && env.WARM_CACHE === "true") throw new Error("Choose either a release tag or a cache warm-up");
    const git = (...args) => execFileSync("git", args, { encoding: "utf8" }).trim();
    if (tag) git("fetch", "--no-tags", "--depth=1", "origin", "refs/tags/" + tag);
    const sha = git("rev-parse", tag ? "FETCH_HEAD^{commit}" : "HEAD");
    if (tag && env.GITHUB_EVENT_NAME === "push" && sha !== env.GITHUB_SHA) throw new Error("Tag moved");
    if (
      tag &&
      JSON.parse(git("show", sha + ":apps/desktop/src-tauri/tauri.conf.json")).version !== tag.slice(1)
    ) {
      throw new Error("Tag and application version disagree");
    }
    const reuse = tag && env.SKIP_LINUX !== "true" ? findRun(() => candidate(sha), "Rebuilding.") : "";
    console.log({ sha, tag, reuse });
    output({ sha, tag, reuse });
  } else if (process.argv[2] === "start-mac") {
    const build = findRun(() => shouldStartMac(env.GITHUB_SHA, tag), "Omitting macOS.") === true;
    console.log(build ? "Building alongside Windows and Linux." : "Skipping optional build at cutoff.");
    output({ build });
  } else if (process.argv[2] === "mac") {
    const run = findRun(() => macBuild(env.RELEASE_SHA, tag), "Omitting macOS.");
    console.log(run ? "Using verified macOS run " + run : "No verified macOS build at cutoff.");
    output({ run });
  } else {
    throw new Error("Unknown operation");
  }
}
