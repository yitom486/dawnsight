"""Linux smoke test of the opt-in evaluator with a synthetic Codex peer only."""
import json
import os
from pathlib import Path
import shlex
import shutil
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]


def build():
    result = subprocess.run(
        ["cargo", "test", "--locked", "-p", "dawnsight-app", "--lib",
         "--no-run", "--message-format=json-render-diagnostics"],
        cwd=ROOT, check=True, stdout=subprocess.PIPE, text=True,
    )
    for line in result.stdout.splitlines():
        record = json.loads(line)
        if record.get("executable") and record["target"]["name"] == "dawnsight_lib":
            return record["executable"]
    raise RuntimeError("No desktop test executable")


def run(binary, home):
    node = shutil.which("node")
    if not node:
        raise RuntimeError("Node.js is required for the offline peer")
    # Do not inherit a real CLI, user home, credentials or provider overrides.
    commands = home / "bin"
    commands.mkdir()
    # The ACP runtime uses which to discover its CLI.
    (commands / "which").symlink_to("/usr/bin/which")
    peer = commands / "codex"
    peer.write_text("#!/bin/sh\nexec " + shlex.join([node, str(ROOT / "scripts/replay/codex.mjs")]) + "\n")
    peer.chmod(0o700)
    (home / ".codex").mkdir()
    (home / ".codex/auth.json").write_text(json.dumps({"OPENAI_API_KEY": "offline-fixture"}))
    report = home / "report.jsonl"
    env = dict(PATH=str(commands), HOME=str(home), TMPDIR=str(home), LC_ALL="C.UTF-8",
               DAWNSIGHT_WATCHED_REPORT=str(report), DAWNSIGHT_WATCHED_EVAL="3",
               DAWNSIGHT_TEST_MARKERS=str(home), DAWNSIGHT_EVAL_PEER="1",
               DAWNSIGHT_ACP_ENGINE=str(next((ROOT / "apps/desktop/src-tauri/bin").glob("acp-engine-*-unknown-linux-gnu"))),
               DAWNSIGHT_MCP_COMMAND=str(ROOT / "target/debug/dawnsight-app"))
    if "LD_LIBRARY_PATH" in os.environ:
        env["LD_LIBRARY_PATH"] = os.environ["LD_LIBRARY_PATH"]
    subprocess.run([binary, "--ignored", "--exact",
                    "acp::watched::evaluation::agent::watched_evaluation_agent", "--nocapture"],
                   cwd=home, env=env, timeout=100, check=True)
    rows = [json.loads(line) for line in report.read_text().splitlines()]
    search, context = "dawnsight_search_watched", "dawnsight_watched_context"
    if [r["case"] for r in rows] != ["alias", "pronoun", "skipped"] or not all(
        r["fixture"] and r["citation_score"]["exact"] for r in rows
    ):
        raise RuntimeError("Unexpected fixture citation scores")
    if [r["tools"] for r in rows] != [[search], [search, context], [search]]:
        raise RuntimeError("Tool activity was not recorded accurately")
    if [r["acp"]["tools"] for r in rows] != [1, 2, 1]:
        raise RuntimeError("Timing counters differ from tool activity")
    if [r["acp"]["reused"] for r in rows] != [False, True, True]:
        raise RuntimeError("Expected one cold and two warm private questions")
    if not (rows[0]["acp"]["connect_us"] > 0 and rows[1]["acp"]["connect_us"] == 0 and rows[2]["acp"]["connect_us"] == 0):
        raise RuntimeError("Expected warm private Codex questions to skip reconnect")
    if not all(r["acp"]["prompt_us"] > 0 and r["acp"]["first_text_us"] > 0 for r in rows):
        raise RuntimeError("Missing per-question timing data")
    if [r["citation_score"]["outside_initial"] for r in rows] != [1, 1, 0]:
        raise RuntimeError("Unexpected number of supplemental citations")
    if not rows[0]["review"]["interpretation"] or not rows[2]["citation_score"]["abstained"]:
        raise RuntimeError("Missing review or abstention")
    if any(home.glob("dawnsight-question-*")) or any(home.glob("dawnsight-evidence-*")):
        raise RuntimeError("Question workspace or evidence survived teardown")
    print("Offline ACP evaluation verified three reports and clean teardown")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="dawnsight-eval-") as directory:
        run(build(), Path(directory))
