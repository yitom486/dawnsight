"""Linux Tauri dev-window replay check with built web assets and a local ACP peer."""
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import sqlite3
import subprocess
import tempfile
import threading
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

ROOT = Path(__file__).resolve().parents[1]
DESKTOP = ROOT / "apps/desktop"
FIXTURES = ROOT / "scripts/replay"
DIST = DESKTOP / "dist"
TRACK = """1
00:00:03,000 --> 00:00:05,000
我没到场。

2
00:00:08,000 --> 00:00:10,000
签收单在这里。

3
00:00:14,000 --> 00:00:14,650
门铃响了。

4
00:00:20,000 --> 00:00:20,500
跳过的秘密。

5
00:00:31,000 --> 00:00:31,650
有人开门。
"""


def long_track():
    # Exercise retrieval after playback, without altering any watched range.
    # More than 96 complete but irrelevant cues follow the early exchange.
    lines = [(13600, 13950, "你在找什么？"), (14000, 14650, "小林藏起了车票。"),
             (14700, 14900, "就在抽屉里。"), (20000, 20500, "跳过的秘密是小林的车票。")]
    lines.extend((30600 + i * 10, 30608 + i * 10, f"背景台词{i}") for i in range(120))

    def clock(ms):
        return f"00:00:{ms // 1000:02},{ms % 1000:03}"

    return "".join(f"{i}\n{clock(a)} --> {clock(b)}\n{text}\n\n"
                   for i, (a, b, text) in enumerate(lines, 1))


def prepare(home):
    bin_dir = home / "bin"
    bin_dir.mkdir()
    peer = bin_dir / "codex"
    node = shutil.which("node")
    if not node:
        raise RuntimeError("Node.js is required for the offline test peer")
    peer.write_text("#!/bin/sh\nexec " + shlex.join([node, str(FIXTURES / "codex.mjs")]) + "\n")
    peer.chmod(0o700)
    # Satisfy the local profile discovery probe only. The peer never authenticates.
    (home / ".codex").mkdir()
    (home / ".codex/auth.json").write_text(json.dumps({"OPENAI_API_KEY": "offline-fixture"}))
    video = home / "first.mp4"
    ffmpeg = DESKTOP / "src-tauri/native/ffmpeg/ffmpeg"
    metadata = home / "chapters.ffmeta"
    metadata.write_text(";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=16000\ntitle=PrivateIntro\n"
                        "[CHAPTER]\nTIMEBASE=1/1000\nSTART=16000\nEND=40000\ntitle=PrivateEnding\n")
    subprocess.run([ffmpeg if ffmpeg.is_file() else "ffmpeg", "-loglevel", "error", "-f", "lavfi",
                    "-i", "testsrc2=size=480x270:rate=25", "-f", "ffmetadata", "-i", metadata,
                    "-map", "0:v", "-map_chapters", "1", "-an", "-t", "40", "-g", "250",
                    "-c:v", "libx264", "-preset", "ultrafast", video], check=True)
    shutil.copyfile(video, home / "second.mp4")
    video.with_suffix(".srt").write_text(TRACK)
    (home / "second.srt").write_text("1\n00:00:00,800 --> 00:00:01,900\n我也知道了。\n")
    (home / ".dawnsight").mkdir()
    files = []
    for episode, name in enumerate(["first.mp4", "second.mp4"], 1):
        stat = (home / name).stat()
        files.append(dict(relativePath=name, fileName=name, sizeBytes=stat.st_size,
                          modifiedAtMs=stat.st_mtime_ns // 1_000_000, groupKey="test",
                          season=1, episode=episode))
    group = dict(key="test", displayName="合成剧", kind="series", files=[f["fileName"] for f in files],
                 resolution=dict(state="matched", tmdbId=777, mediaType="tv"))
    (home / ".dawnsight/index.json").write_text(json.dumps(dict(
        schemaVersion=1, root=str(home), updatedAtMs=1, files=files, groups=[group])))
    return video


def seed_story(home, series):
    # Synthetic claims, in the fixture database only. The player has watched
    # 14s and 31s, skipped 20s and seen 8s exclusively in a replay.
    connection = sqlite3.connect((home / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=rw", uri=True)
    try:
        spans = connection.execute("SELECT start_ms,end_ms FROM watched_ranges WHERE replay=0").fetchall()
        print("observed before archive check", spans, flush=True)
        with connection:
            for name in ["小林", "小何"]:
                connection.execute(
                    """INSERT INTO story_entities(series_stable_id,kind,canonical_key,display_name,
                       first_seen_season,first_seen_episode,first_seen_ms,source,created_at_ms,updated_at_ms)
                       VALUES (?,'character',?,?,1,1,14000,'user',1,1)""",
                    (series, name, name))
            for title, at in [("early", 14000), ("later", 31000), ("skipped", 20000), ("replay", 8200)]:
                claim = connection.execute(
                    """INSERT INTO story_claims(series_stable_id,kind,epistemic,status,title,summary,
                       dedupe_key,revealed_season,revealed_episode,revealed_ms,source_agent,created_at_ms,updated_at_ms)
                       VALUES (?,'event','observed','active',?,'fixture',?,1,1,?,'chat',1,1)""",
                    (series, title, title, at))
                if title in ("early", "later"):
                    # An event can be revealed during a watched scene even
                    # though the scene where it happened was skipped.
                    connection.execute(
                        "UPDATE story_claims SET occurred_season=1, occurred_episode=1, occurred_ms=? WHERE id=?",
                        (20000 if title == "early" else 14000, claim.lastrowid))
                connection.execute(
                    """INSERT INTO story_evidence(claim_id,season_number,episode_number,start_ms,end_ms,
                       media_type,created_at_ms) VALUES (?,1,1,?,?,'video',1)""",
                    (claim.lastrowid, at, at + 150))
    finally:
        connection.close()


class Handler(SimpleHTTPRequestHandler):
    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(DIST), **kwargs)

    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.headers.get("Host") not in ("localhost:1421", "127.0.0.1:1421"):
            return self.send_error(403)
        if self.path in ("/waiting", "/interrupted", "/agent-calls"):
            if self.headers.get("X-Replay-Test") != self.server.token:
                return self.send_error(403)
            marker = self.server.video.parent / self.path[1:]
            self.send_response(204 if marker.is_file() else 202)
            if self.path == "/agent-calls":
                self.send_header("X-Agent-Calls", str(marker.stat().st_size if marker.is_file() else 0))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return
        if self.path != "/":
            return super().do_GET()
        config = {"token": self.server.token, "path": str(self.server.video), "phase": self.server.phase}
        script = (FIXTURES / "window.js").read_text()
        html = (DIST / "index.html").read_text().replace(
            "<head>", "<head><script>window.fixture=" + json.dumps(config) + ";\n" + script + "</script>")
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.end_headers()
        self.wfile.write(html.encode())

    def do_POST(self):
        if self.headers.get("X-Replay-Test") != self.server.token:
            return self.send_error(403)
        message = self.rfile.read(min(4096, int(self.headers["Content-Length"]))).decode()
        print(message, flush=True)
        if message == "seed tmdb:tv:777" and self.server.phase == "reopen":
            seed_story(self.server.video.parent, message.removeprefix("seed "))
        if message == "expire":
            self.server.video.with_suffix(".srt").write_text(TRACK.replace("签收单", "收据"))
        if message == "change witness":
            self.server.video.with_suffix(".srt").write_text(TRACK.replace("有人开门", "字幕被更改"))
        if message == "phrase earlier":
            lines = long_track().replace("小林藏起了车票。", "Blue Station 开放。").replace("背景台词", "Station Blue ")
            self.server.video.with_suffix(".srt").write_text(lines)
        if message == "story earlier":
            self.server.video.with_suffix(".srt").write_text(long_track().replace("小林藏起了车票。", "门铃响了。"))
        if message in ("confirm story", "correct story", "restore story"):
            fixture = self.server.video.parent / "data/dawnsight/dawnsight.sqlite3"
            connection = sqlite3.connect(fixture.as_uri() + "?mode=rw", uri=True)
            try:
                with connection:
                    summary = "corrected" if message == "correct story" else "fixture"
                    source = "chat" if message == "restore story" else "user"
                    connection.execute(
                        "UPDATE story_claims SET summary=?,source_agent=? WHERE series_stable_id='tmdb:tv:777' AND title='early'",
                        (summary, source))
            finally:
                connection.close()
        if message == "long earlier":
            self.server.video.with_suffix(".srt").write_text(long_track())
        if message == "change earlier":
            self.server.video.with_suffix(".srt").write_text(TRACK.replace("门铃响了", "改过的台词"))
        if message == "restore":
            self.server.video.with_suffix(".srt").write_text(TRACK)
        if message == "pass":
            self.server.passed = True
        self.send_response(204)
        self.end_headers()


def verify_history(home, phase):
    database = home / "data/dawnsight/dawnsight.sqlite3"
    connection = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)
    try:
        rows = connection.execute(
            "SELECT media_key, replay, start_ms, end_ms FROM watched_ranges"
        ).fetchall()
        if phase == "reopen":
            marks = connection.execute(
                """SELECT e.display_name,k.end_ms,k.media_key FROM story_character_knowledge k
                   JOIN story_entities e ON e.id=k.entity_id""").fetchall()
            if len(marks) != 1 or marks[0][:2] != ("小林", 14650):
                raise RuntimeError(f"Incorrect persisted knowledge after removal: {marks}")
    finally:
        connection.close()
    keys = {key for key, replay, _, _ in rows if replay}
    if len(keys) != (2 if phase == "reopen" else 1):
        raise RuntimeError(f"Incorrect count of files with replay observations: {len(keys)}")
    first = marks[0][2] if phase == "reopen" else next(iter(keys))
    normal = [(a, b) for key, replay, a, b in rows if not replay and key == first]
    if any(a < 10000 and b > 3000 or a < 29000 and b > 17000 for a, b in normal):
        raise RuntimeError(f"Skipped or replayed time credited as watched: {normal}")
    if phase == "reopen":
        if not all(any(a <= t < b for a, b in normal) for t in (14500, 31500)):
            raise RuntimeError(f"Missing actual playback after takeover: {normal}")
        if not any(key != first and not replay and a <= 800 and b >= 1900 for key, replay, a, b in rows):
            raise RuntimeError("Second file has no independent playback history")
        for own, start, end in [(True, 14000, 14650), (False, 800, 1900), (True, 31000, 31650)]:
            if not any((key == first) == own and replay and a >= start and b <= end for key, replay, a, b in rows):
                raise RuntimeError(f"Missing replay span for {start}")
        if any(key != first and not replay and b > 8000 for key, replay, a, b in rows):
            raise RuntimeError("Cross-episode replay contaminated second file")
    print("check isolated watch history", phase, normal, flush=True)


def run(home):
    video = prepare(home)
    env = {key: os.environ[key] for key in (
        "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "LANG", "LD_LIBRARY_PATH", "DBUS_SESSION_BUS_ADDRESS"
    ) if key in os.environ}
    env.update(DAWNSIGHT_TEST_MARKERS=str(home), TMPDIR=str(home), HOME=str(home), XAUTHORITY=os.environ.get("XAUTHORITY", str(Path.home() / ".Xauthority")),
               XDG_CONFIG_HOME=str(home/"config"), XDG_CACHE_HOME=str(home/"cache"),
               XDG_DATA_HOME=str(home/"data"), XDG_STATE_HOME=str(home/"state"),
               PATH=f"{home}/bin:{DESKTOP}/src-tauri/native/ffmpeg:/usr/bin:/bin",
               LC_ALL="C.UTF-8", RUST_LOG="info",
               DAWNSIGHT_ACP_ENGINE=str(next((DESKTOP/"src-tauri/bin").glob("acp-engine-*-unknown-linux-gnu"))))
    with ThreadingHTTPServer(("127.0.0.1", 1421), Handler) as server:
        server.video = video
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for phase in ["play", "reopen"]:
                server.token = secrets.token_hex(24)
                server.phase = phase
                server.passed = False
                marker = home / "data/dawnsight/logs/last-session.json"
                prior = marker.stat().st_mtime_ns if marker.exists() else None
                subprocess.run([ROOT / "target/debug/dawnsight-app"], cwd=home, env=env,
                               check=True, timeout=55)
                if marker.stat().st_mtime_ns == prior or json.loads(marker.read_text()).get("clean") is not True:
                    raise RuntimeError(f"Desktop {phase} did not complete shutdown")
                if any(home.glob("dawnsight-evidence-*")) or any(home.glob("dawnsight-question-*")):
                    raise RuntimeError("Private question files survived shutdown")
                print("check clean shutdown", phase, flush=True)
                if not server.passed:
                    raise RuntimeError(f"Desktop {phase} assertions did not complete")
                verify_history(home, phase)
        finally:
            server.shutdown()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="dawnsight-window-") as temp:
        run(Path(temp))
