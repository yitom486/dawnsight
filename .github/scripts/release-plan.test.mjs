import { test } from "node:test";
import assert from "node:assert/strict";
import { candidate, macBuild, releaseTag, shouldStartMac } from "./release-plan.mjs";

const sha = "a".repeat(40);
const tag = "v1.2.3";
const repo = { full_name: process.env.GITHUB_REPOSITORY ?? "org/repo" };
process.env.GITHUB_REPOSITORY = repo.full_name;

function history({ mac = false, patch = {}, artifact = {}, proof = "success" } = {}) {
  const file = mac ? "release-macos.yml" : "release.yml";
  const run = {
    id: 90,
    path: ".github/workflows/" + file,
    status: "completed",
    conclusion: "success",
    repository: repo,
    head_repository: repo,
    head_sha: sha,
    head_branch: tag,
    event: mac ? "push" : "workflow_dispatch",
    ...patch,
  };
  return (path) => {
    if (path.startsWith("workflows/" + file + "/runs?head_sha=" + sha)) return { workflow_runs: [run] };
    if (path.startsWith("runs/90/jobs"))
      return {
        jobs: [
          {
            conclusion: "success",
            steps: [{ name: "Record verified Windows and Linux candidate", conclusion: proof }],
          },
        ],
      };
    assert.match(path, /^runs\/90\/artifacts/);
    const platforms = mac ? ["macos"] : ["windows", "linux"];
    return {
      artifacts: platforms.map((platform) => ({
        name: "lumina-" + platform,
        size_in_bytes: 1000,
        expired: false,
        digest: "sha256:" + "a".repeat(64),
        workflow_run: { id: 90, head_sha: sha },
        ...artifact,
      })),
    };
  };
}

test("a completed signed candidate can be promoted without repeating package jobs", () => {
  assert.equal(candidate(sha, history()), 90);
  for (const proof of ["failure", "skipped", "cancelled"]) {
    assert.equal(candidate(sha, history({ proof })), undefined);
  }
  assert.equal(candidate(sha, history({ patch: { event: "push" } })), undefined);
});

test("wrong repository, workflow, revision, incomplete runs and stale artifacts are ineligible", () => {
  for (const patch of [
    { repository: { full_name: "fork/other" } },
    { head_repository: { full_name: "fork/other" } },
    { path: ".github/workflows/ci.yml" },
    { head_sha: "b".repeat(40) },
    { event: "pull_request" },
    { conclusion: "failure" },
    { conclusion: "cancelled" },
    { status: "queued" },
    { status: "in_progress" },
  ]) {
    assert.equal(candidate(sha, history({ patch })), undefined);
    assert.equal(macBuild(sha, tag, history({ mac: true, patch })), undefined);
  }
  for (const artifact of [
    { expired: true },
    { size_in_bytes: 0 },
    { digest: null },
    { name: "lumina-windows" },
    { workflow_run: { id: 91, head_sha: sha } },
  ]) {
    assert.equal(candidate(sha, history({ artifact })), undefined);
    assert.equal(macBuild(sha, tag, history({ mac: true, artifact })), undefined);
  }
});

test("Mac is eligible only from this tag or a manual build of the very same commit", () => {
  assert.equal(macBuild(sha, tag, history({ mac: true })), 90);
  assert.equal(macBuild(sha, tag, history({ mac: true, patch: { head_branch: "v1.2.2" } })), undefined);
  assert.equal(
    macBuild(
      sha,
      tag,
      history({ mac: true, patch: { event: "workflow_dispatch", head_branch: "candidate" } }),
    ),
    90,
  );
});

test("automatic Mac builds run alongside fresh builds only, never after the cutoff", () => {
  const empty = () => ({ workflow_runs: [] });
  assert.equal(shouldStartMac(sha, tag, empty), true);
  assert.equal(shouldStartMac(sha, tag, history()), false);
  const mac = history({ mac: true, patch: { event: "workflow_dispatch" } });
  assert.equal(
    shouldStartMac(sha, tag, (path) => (path.startsWith("workflows/release.yml/") ? empty() : mac(path))),
    false,
  );
});

test("blank candidate, release tag and invalid tag inputs", () => {
  assert.equal(releaseTag(""), "");
  assert.equal(releaseTag(tag), tag);
  for (const name of ["master", "v1.2", "--help", "v1.2.3\nother", "v1.2.3/other"]) {
    assert.throws(() => releaseTag(name), /Invalid release tag/);
  }
});
