// Only consider successful runs of the requested workflow in this repository.
// No PR artifacts, ref-only matches, or partial results from an active attempt.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";

export function output(values) {
  for (const [name, value] of Object.entries(values)) {
    if (/[\r\n]/.test(String(value))) throw new Error("Invalid workflow output");
    appendFileSync(process.env.GITHUB_OUTPUT, name + "=" + value + "\n");
  }
}

export function api(path) {
  return JSON.parse(
    execFileSync("gh", ["api", "repos/" + process.env.GITHUB_REPOSITORY + "/actions/" + path], {
      encoding: "utf8",
      timeout: 12000,
      maxBuffer: 4 * 1024 * 1024,
    }),
  );
}

export function completedRuns(workflow, sha, get = api) {
  if (!/^[0-9a-f]{40}$/.test(sha)) throw new Error("Invalid revision");
  const repo = process.env.GITHUB_REPOSITORY;
  const { workflow_runs: runs } = get(
    "workflows/" + workflow + "/runs?head_sha=" + sha + "&status=success&per_page=20",
  );
  return runs.filter(
    (run) =>
      run.path === ".github/workflows/" + workflow &&
      run.head_sha === sha &&
      run.repository?.full_name === repo &&
      run.head_repository?.full_name === repo &&
      run.status === "completed" &&
      run.conclusion === "success" &&
      Number.isSafeInteger(run.id),
  );
}
