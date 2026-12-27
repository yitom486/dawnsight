"""Linux Tauri dev-window replay check with built web assets and a local ACP peer."""
import argparse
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


def comparison_video(mode):
    # Cut at 24 s for recall, otherwise alternate every 400 ms. A narrow changing strip at the top
    # keeps stills distinct. Draw both figures on the same 64x36 logical grid.
    source = ["nullsrc=size=640x360:rate=25", "geq=lum='16+mod(N*13,219)':cb=128:cr=128"]
    for right, x, y, background in [(False, 3, 2, "0a0a0a"), (True, 36, 8, "c5c5c5")]:
        switch = "n,600" if mode == "recall" else "mod(n,20),10"
        condition = "gte" if right else "lt"
        boxes = [(0, 2, 64, 34, background), (x+7, y, 8, 6, "c29979"), (x, y+6, 22, 20, "183a82")]
        if right and mode == "lookalike":
            boxes += [(x+4, y+10, 14, 5, "b42341"), (x+7, y+18, 5, 4, "2f781b")]
        else:
            boxes += [(x+4, y+10, 5, 5, "f0be14"), (x+12, y+10, 5, 5, "64e6a0"),
                      (x+6, y+18, 9, 4, "e6e8f6")]
        for left, top, width, height, color in boxes:
            source.append(f"drawbox={left*10}:{top*10}:{width*10}:{height*10}:0x{color}:fill:"
                          f"enable='{condition}({switch})'")
    return ",".join(source)


def prepare(home, comparison=None, watched_visual=False, backfill=False, cut=False, tone=False):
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
    if comparison:
        (home / "comparison-mode").write_text(comparison)
    source = comparison_video(comparison) if comparison else "testsrc2=size=480x270:rate=25"
    if cut:
        (home / "brief-cut").touch()
        source = "color=red:size=480x270:rate=25,drawbox=color=blue:t=fill:enable='between(t,3.4,3.7)'"
    if watched_visual:
        source = "color=red:size=480x270:rate=25"
    subprocess.run([ffmpeg if ffmpeg.is_file() else "ffmpeg", "-loglevel", "error", "-f", "lavfi",
                    "-i", source, "-f", "ffmetadata", "-i", metadata,
                    *(["-f", "lavfi", "-i", "sine=frequency=440:duration=40", "-map", "2:a"] if tone else ["-an"]),
                    "-map", "0:v", "-map_chapters", "1", "-t", "40", "-g", "250",
                    "-c:v", "libx264", "-preset", "ultrafast", video], check=True)
    shutil.copyfile(video, home / "second.mp4")
    video.with_suffix(".srt").write_text(TRACK)
    (home / "second.srt").write_text("1\n00:00:00,800 --> 00:00:01,900\n我也知道了。\n")
    if watched_visual:
        subprocess.run([ffmpeg if ffmpeg.is_file() else "ffmpeg", "-loglevel", "error", "-y",
                        "-f", "lavfi", "-i", "color=blue:size=480x270:rate=25", "-t", "40",
                        "-c:v", "libx264", "-preset", "ultrafast", home / "second.mp4"], check=True)
        for name, start, word in [("first", 17, "背包"), ("second", 1, "行李")]:
            (home / f"{name}.srt").write_text("".join(
                f"{i+1}\n00:00:{start+i:02d},000 --> 00:00:{start+i:02d},850\n{word}{i}。\n\n"
                for i in range(6)) + "7\n00:00:35,000 --> 00:00:36,000\n跳过的秘密。\n")
    (home / ".dawnsight").mkdir()
    files = []
    names = ["first.mp4", "second.mp4"]
    if backfill:
        (home / "backfill").touch()
        # First stream is a short forced translation. The Korean track is complete.
        names[1] = "episode-2.mkv"
        signs, full = home / "signs.srt", home / "dialogue.srt"
        signs.write_text("1\n00:00:01,000 --> 00:00:02,000\nSigns only.\n")
        full.write_text("1\n00:00:01,000 --> 00:00:02,000\n민수가 왔다.\n\n"
                        "2\n00:00:03,000 --> 00:00:04,000\n지수도 왔다.\n")
        subprocess.run([ffmpeg if ffmpeg.is_file() else "ffmpeg", "-loglevel", "error",
                        "-i", video, "-i", signs, "-i", full, "-map", "0:v", "-map", "1", "-map", "2",
                        "-c", "copy", "-metadata:s:s:0", "language=eng", "-disposition:s:0", "forced",
                        "-metadata:s:s:1", "language=kor", "-metadata:s:s:1", "title=Korean dialogue",
                        home / names[1]], check=True)
        for n in range(3, 9):
            names.append(f"episode-{n}.mp4")
            shutil.copyfile(video, home / names[-1])
    for episode, name in enumerate(names, 1):
        if backfill and episode != 2:
            (home / name).with_suffix(".srt").write_text("".join(
                f"{i+1}\n00:00:{i//10:02d},{i%10}00 --> 00:00:{i//10:02d},{i%10}90\n第{episode}集证词{i+1}。\n\n"
                for i in range(242 if episode == 1 else 2)))
        if backfill and episode in (3, 4):
            person = "周禾" if episode == 3 else "阿禾"
            (home / name).with_suffix(".srt").write_text(
                f"1\n00:00:01,000 --> 00:00:02,500\n第{episode}集证词1。\n\n"
                f"2\n00:00:03,000 --> 00:00:04,500\n{person}收好车票。\n")
        if backfill and episode == 5:
            subtitle = (home / name).with_suffix(".srt")
            subtitle.write_text(subtitle.read_text().replace("第5集证词2。", "第5集证词2。陈真与林雪是同事。"))
        if backfill and episode == 6:
            (home / name).with_suffix(".srt").write_text(
                "1\n00:00:01,000 --> 00:00:02,500\n第6集证词1。\n\n"
                "2\n00:00:11,000 --> 00:00:12,500\n第6集证词2。\n")
        stat = (home / name).stat()
        files.append(dict(relativePath=name, fileName=name, sizeBytes=stat.st_size,
                          modifiedAtMs=stat.st_mtime_ns // 1_000_000, groupKey="test",
                          season=1, episode=episode))
    group = dict(key="test", displayName="合成剧", kind="series", files=[f["fileName"] for f in files],
                 resolution=dict(state="matched", tmdbId=777, mediaType="tv"))
    (home / ".dawnsight/index.json").write_text(json.dumps(dict(
        schemaVersion=1, root=str(home), updatedAtMs=1, files=files, groups=[group])))
    return home / names[6] if backfill else video


def verify_backfill(home, after_replay=False):
    db = sqlite3.connect((home / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=ro", uri=True)
    try:
        assets = db.execute("SELECT episode_number,json_array_length(cues_json),model "
                            "FROM subtitle_assets WHERE analyzed_ms IS NOT NULL ORDER BY episode_number").fetchall()
        if assets != [(n, 242 if n == 1 else 2, "small") for n in range(1, 7)]:
            raise RuntimeError(f"Unexpected imported assets {assets}")
        if db.execute("SELECT COUNT(*) FROM agent_tasks WHERE task_type='story-backfill-part'").fetchone()[0]:
            raise RuntimeError("Draft left after episode commit")
        if db.execute("SELECT COUNT(*) FROM story_claims WHERE title='审核排除项'").fetchone()[0]:
            raise RuntimeError("Excluded proposal committed")
        for table, expected in [("story_claims", 7), ("story_evidence", 14)]:
            if db.execute(f"SELECT COUNT(*) FROM {table}").fetchone()[0] != expected:
                raise RuntimeError(f"Unexpected {table} count")
        links = db.execute("""SELECT a.display_name,c.predicate,b.display_name FROM story_claims c
            JOIN story_entities a ON c.subject_entity_id=a.id JOIN story_entities b ON c.object_entity_id=b.id
            WHERE c.kind='relation' AND c.epistemic='inferred'""").fetchall()
        if links != [("陈真","同事","林雪")]:
            raise RuntimeError("Missing structured relation from episode five")
        if db.execute("SELECT COUNT(*) FROM subtitle_cues WHERE episode_number < 7").fetchone()[0] != 252:
            raise RuntimeError("Incomplete subtitle index")
        if not after_replay:
            if db.execute("SELECT COUNT(*) FROM watched_ranges").fetchone()[0]:
                raise RuntimeError("Import granted viewing credit")
            print("check 6 assets, 252 lines, 7 claims, 14 citations, no viewing credit", flush=True)
        else:
            spans = db.execute("SELECT start_ms,end_ms FROM watched_ranges WHERE replay=1").fetchall()
            if not spans or not all(1000 <= a < b <= 2500 for a,b in spans):
                raise RuntimeError(f"Wrong saved subtitle replay spans {spans}")
            print("check saved subtitle replay within watched cue", flush=True)
    finally:
        db.close()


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
        if self.path in ("/visual-coverage", "/visual-recent") and self.server.phase == "visual":
            if self.headers.get("X-Replay-Test") != self.server.token:
                return self.send_error(403)
            database = self.server.video.parent / "data/dawnsight/dawnsight.sqlite3"
            connection = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)
            try:
                row = connection.execute(
                    "SELECT start_ms,end_ms FROM watched_ranges WHERE replay=0 AND start_ms >= ? "
                    "ORDER BY end_ms-start_ms DESC LIMIT 1", (28000 if self.path == "/visual-recent" else 0,)
                ).fetchone()
            finally:
                connection.close()
            self.send_response(200)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(json.dumps(row or [0, 0]).encode())
            return
        if self.path == "/cast-ready" and self.server.phase == "story-auto":
            if self.headers.get("X-Replay-Test") != self.server.token:
                return self.send_error(403)
            path = self.server.video.parent / "data/dawnsight/dawnsight.sqlite3"
            ready = False
            if path.is_file():
                with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
                    ready = db.execute("SELECT COUNT(*) FROM story_entities WHERE source='metadata_cast'").fetchone()[0] == 2
            self.send_response(204 if ready else 202)
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            return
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
        config = {"token": self.server.token, "path": str(self.server.video), "phase": self.server.phase,
                  "recall": self.server.recall}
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
        if self.server.phase == "backfill":
            if message == "verify local subtitles":
                db = sqlite3.connect((self.server.video.parent / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=ro", uri=True)
                try:
                    if db.execute("SELECT COUNT(*),SUM(json_array_length(cues_json)),COUNT(analyzed_ms) "
                                  "FROM subtitle_assets").fetchone() != (6,252,0):
                        raise RuntimeError("Missing local-only imports")
                    if db.execute("SELECT COUNT(*) FROM story_claims").fetchone()[0]:
                        raise RuntimeError("Local import invented plot claims")
                finally:
                    db.close()
            if message == "verify pending review":
                db = sqlite3.connect((self.server.video.parent / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=ro", uri=True)
                try:
                    if db.execute("SELECT COUNT(*) FROM agent_tasks WHERE task_type='story-backfill-part'").fetchone()[0] != 2:
                        raise RuntimeError("Missing verified batches")
                    if db.execute("SELECT COUNT(*) FROM story_claims").fetchone()[0]:
                        raise RuntimeError("Unapproved claims committed")
                finally:
                    db.close()
            if message == "verify analysis":
                verify_backfill(self.server.video.parent)
            if message in ("seed shelf aliases", "dispute fourth", "restore fourth"):
                db = sqlite3.connect((self.server.video.parent / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=rw", uri=True)
                try:
                    with db:
                        if message == "seed shelf aliases":
                            entity = db.execute("""INSERT INTO story_entities(series_stable_id,kind,canonical_key,display_name,
                                first_seen_season,first_seen_episode,first_seen_ms,source,created_at_ms,updated_at_ms)
                                VALUES ('tmdb:tv:777','character','周禾','周禾',1,3,3000,'chapter',1,1)""")
                            for label, episode in [("阿禾", 4), ("未来身份", 7)]:
                                db.execute("""INSERT INTO story_entity_aliases(series_stable_id,entity_id,alias,alias_key,
                                    revealed_season,revealed_episode,revealed_ms,source,created_at_ms)
                                    VALUES ('tmdb:tv:777',?,?,?,1,?,4500,'chapter',1)""",
                                    (entity.lastrowid, label, label, episode))
                        else:
                            status = "disputed" if message == "dispute fourth" else "active"
                            db.execute("UPDATE story_claims SET status=? WHERE revealed_episode=4", (status,))
                finally:
                    db.close()
            if message == "check sixth coverage":
                db = sqlite3.connect((self.server.video.parent / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=ro", uri=True)
                try:
                    spans = db.execute("SELECT start_ms,end_ms FROM watched_ranges WHERE replay=0").fetchall()
                    print("observed before shelf replay", spans, flush=True)
                    if not any(a <= 1000 and b >= 2500 for a, b in spans):
                        raise RuntimeError("No continuous playback for first cue")
                finally:
                    db.close()
            if message == "change sixth":
                (self.server.video.parent / "episode-6.srt").write_text(TRACK)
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


def verify_visual(home):
    marker = home / "four-jpegs"
    if not marker.is_file():
        raise RuntimeError("ACP peer did not receive four valid JPEGs")
    # One initialize plus one turn/start. Neither model discovery nor the
    # refused first question should create another thread or submit a turn.
    calls = (home / "agent-calls").stat().st_size
    if calls != 2:
        raise RuntimeError(f"Expected one initialization and one visual turn, got {calls} calls")
    if any(home.glob("dawnsight-chat-*")):
        raise RuntimeError("Private chat context survived shutdown")
    print("check one assistant initialization, one turn and released chat files", flush=True)
    intervals = json.loads(marker.read_text())
    database = home / "data/dawnsight/dawnsight.sqlite3"
    connection = sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)
    try:
        rows = connection.execute("SELECT replay,start_ms,end_ms FROM watched_ranges").fetchall()
    finally:
        connection.close()
    for start, end in intervals:
        if not 1000 <= end - start <= 4000 or not any(
            not replay and a <= start and end <= b for replay, a, b in rows
        ):
            raise RuntimeError("Frame interval exceeds continuous viewing")
        if not any(replay and start <= a < b <= end for replay, a, b in rows):
            raise RuntimeError("No replay observed within the sampled interval")
        print("check four JPEGs, watched interval and independent replay", start, end, flush=True)


def run(home, visual_only=False, comparison=None, watched_visual=False, backfill=False, research=False, reference=False, cut=False, story_auto=False):
    video = prepare(home, comparison, watched_visual, backfill, cut, tone=research and not visual_only)
    if story_auto:
        video.with_suffix(".srt").write_text(TRACK.replace("门铃响了。", "小夏是周禾的妹妹。"))
        group = home / ".dawnsight/groups/test-afd071e5"
        group.mkdir(parents=True)
        (group / "series.json").write_text(json.dumps(dict(schemaVersion=2, kind="series", tmdbId=777,
            title="合成剧", updatedAtMs=1, cast=[dict(name="演员甲",character="小夏",order=0),
            dict(name="演员乙",character="周禾",order=1)])))
        (home / "backfill").touch()
    visual_only = visual_only or bool(comparison) or cut
    if visual_only:
        video.with_suffix(".srt").unlink()
    env = {key: os.environ[key] for key in (
        "DISPLAY", "XAUTHORITY", "XDG_RUNTIME_DIR", "LANG", "LD_LIBRARY_PATH", "DBUS_SESSION_BUS_ADDRESS"
    ) if key in os.environ}
    env.update(DAWNSIGHT_TEST_MARKERS=str(home), TMPDIR=str(home), HOME=str(home), XAUTHORITY=os.environ.get("XAUTHORITY", str(Path.home() / ".Xauthority")),
               XDG_CONFIG_HOME=str(home/"config"), XDG_CACHE_HOME=str(home/"cache"),
               XDG_DATA_HOME=str(home/"data"), XDG_STATE_HOME=str(home/"state"),
               PATH=f"{home}/bin:{DESKTOP}/src-tauri/native/ffmpeg:/usr/bin:/bin",
               LC_ALL="C.UTF-8", RUST_LOG="info")
    with ThreadingHTTPServer(("127.0.0.1", 1421), Handler) as server:
        server.video = video
        server.recall = comparison == "recall"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            phases = ["visual"] if visual_only else ["play", "reopen"]
            if story_auto:
                phases = ["story-auto"]
            if backfill:
                phases = ["backfill"]
            if research or reference or cut:
                phases = ["research-visual" if visual_only else "research-reference" if reference else "research"]
                if cut:
                    phases = ["research-cut"]
                if phases == ["research"]:
                    phases.append("research-reopen")
                (home / "research").touch()
            for phase in (["watched-visual"] if watched_visual else phases):
                server.token = secrets.token_hex(24)
                server.phase = phase
                server.passed = False
                marker = home / "data/dawnsight/logs/last-session.json"
                prior = marker.stat().st_mtime_ns if marker.exists() else None
                subprocess.run([ROOT / "target/debug/dawnsight-app"], cwd=home, env=env,
                               # Reopen now plays short cues at half speed and
                               # checks multiple episode switches with real mpv.
                               check=True, timeout=120 if phase == "reopen" else 55)
                if marker.stat().st_mtime_ns == prior or json.loads(marker.read_text()).get("clean") is not True:
                    raise RuntimeError(f"Desktop {phase} did not complete shutdown")
                if any(home.glob("dawnsight-evidence-*")) or any(home.glob("dawnsight-question-*")):
                    raise RuntimeError("Private question files survived shutdown")
                print("check clean shutdown", phase, flush=True)
                if phase == "research-reopen":
                    path = home / "data/dawnsight/dawnsight.sqlite3"
                    with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as index:
                        spans = index.execute("SELECT start_ms,end_ms FROM watched_ranges WHERE replay=0").fetchall()
                        print("observed before report replay", spans, flush=True)
                        if not any(a <= 14000 and b >= 14650 for a, b in spans):
                            raise RuntimeError("Missing actual viewing before report replay")
                if not server.passed:
                    raise RuntimeError(f"Desktop {phase} assertions did not complete")
                if phase.startswith("research"):
                    db = sqlite3.connect((home / "data/dawnsight/dawnsight.sqlite3").as_uri() + "?mode=ro", uri=True)
                    try:
                        rows = db.execute("SELECT series_stable_id,season_number,episode_number,"
                                          "json_array_length(cues_json),analyzed_ms FROM subtitle_assets").fetchall()
                        expected = [] if phase in ("research-visual","research-cut") else [("tmdb:tv:777", 1, 1, 5, None)]
                        if rows != expected or db.execute("SELECT COUNT(*) FROM story_claims").fetchone()[0]:
                            raise RuntimeError("Report changed episode identity, analysis receipt or plot claims")
                        if phase == "research-reopen":
                            continue
                        if db.execute("SELECT COUNT(*) FROM watched_ranges").fetchone()[0]:
                            raise RuntimeError("Report analysis created watch history while paused")
                        print("check subtitle persistence, no story writes or watched ranges", flush=True)
                        if phase == "research":
                            path = home / "data/dawnsight/reports.sqlite3"
                            with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as archive:
                                documents = [row[0] for row in archive.execute("SELECT document FROM reports_v1 ORDER BY id")]
                                if [len(json.loads(doc)["report"]["discussion"]) for doc in documents] != [0, 3]:
                                    raise RuntimeError("Report version or discussion lost")
                                if any(key in doc for doc in documents for key in (b"first.mp4", b"image/jpeg", b"profiles")):
                                    raise RuntimeError("Unexpected private report content")
                            cache = next((home / "cache").rglob("report-visual.sqlite3"))
                            with sqlite3.connect(cache.as_uri() + "?mode=ro", uri=True) as index:
                                data = index.execute("SELECT payload FROM report_cache").fetchall()
                                if len(data) != 2 or any(b"first.mp4" in row[0] or b"image/jpeg" in row[0] for row in data):
                                    raise RuntimeError("Expected one feature index and one observation cache")
                            print("check local visual cache", flush=True)
                    finally:
                        db.close()
                elif phase == "story-auto":
                    path = home / "data/dawnsight/dawnsight.sqlite3"
                    with sqlite3.connect(path.as_uri() + "?mode=ro", uri=True) as db:
                        records = db.execute("""SELECT a.display_name,c.predicate,b.display_name,e.quote,c.revealed_ms
                            FROM story_claims c JOIN story_evidence e ON e.claim_id=c.id
                            JOIN story_entities a ON a.id=c.subject_entity_id JOIN story_entities b ON b.id=c.object_entity_id
                            WHERE c.source_agent='watched-subtitle' AND c.epistemic='inferred' AND c.kind='relation'""").fetchall()
                        if records != [("小夏","妹妹","周禾","小夏是周禾的妹妹。",14650)]:
                            raise RuntimeError(f"Invalid watched relationship {records}")
                        if db.execute("SELECT ordinal FROM story_analysis_lines").fetchall() != [(3,)] or db.execute("SELECT COUNT(*) FROM subtitle_assets").fetchone()[0]:
                            raise RuntimeError("Incorrect receipts or automatic full import")
                        print("check structured endpoints, verified cue and isolated receipt", flush=True)
                elif phase == "backfill":
                    verify_backfill(home, after_replay=True)
                elif phase == "watched-visual":
                    if not (home / "read-both-frames").is_file():
                        raise RuntimeError("Missing current and earlier episode JPEGs")
                elif phase == "visual":
                    verify_visual(home)
                    if comparison:
                        count = int((home / "comparison-count").read_text())
                        if (count > 0) != (comparison in ("match", "recall")):
                            raise RuntimeError(f"Unexpected comparison count for {comparison}: {count}")
                        print("check visual comparison", comparison, count, flush=True)
                else:
                    verify_history(home, phase)
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--research-cut", action="store_true", help="Check a brief cut between the old fixed sampling times")
    parser.add_argument("--research-reference", action="store_true", help="Run the report fixture and fetch the public Chinese Wikipedia article on doorbells")
    parser.add_argument("--research", action="store_true", help="Save the current track and generate an offline report")
    parser.add_argument("--story-auto", action="store_true", help="Check opt-in incremental watched story analysis")
    parser.add_argument("--backfill", action="store_true", help="Import episodes 1–6 from episode 7")
    parser.add_argument("--watched-visual", action="store_true", help="Exercise scoped cross-episode frame reads")
    parser.add_argument("--visual-only", action="store_true", help="Exercise visual chat without a subtitle track")
    parser.add_argument("--visual-comparison", choices=["match", "lookalike", "recall"],
                        help="Check the regions sent with the four images across changing views")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="dawnsight-window-") as temp:
        run(Path(temp), args.visual_only, args.visual_comparison, args.watched_visual, args.backfill, args.research, args.research_reference, args.research_cut, args.story_auto)
