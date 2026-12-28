"""Measure local MCP latency on synthetic fixtures using a built test-support server."""
import argparse
import base64
from collections import defaultdict
from contextlib import contextmanager
from functools import partial
from itertools import count
import json
from math import ceil
import os
from pathlib import Path
import shutil
from statistics import median
import struct
import subprocess
import tempfile
from threading import Timer
from time import perf_counter, sleep
import wave

FIXTURES = Path(__file__).resolve().parents[1] / "crates/dawnsight-player/tests/fixtures"
AVC, HEVC = "h264_10bit.mkv", "hevc_10bit.mp4"
TIMES_MS = (100, 400, 800)
META = {"io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}}
IDS = count(1)


def exchange(server, *requests, after_send=None):
    """Send without waiting between calls. Record arrival latency by request ID."""
    ids = [next(IDS) for _ in requests]
    data = b"".join(
        json.dumps({"jsonrpc": "2.0", "id": i, "method": method,
                    "params": {"_meta": META, **params}}).encode() + b"\n"
        for i, (method, params) in zip(ids, requests)
    )
    replies = {}
    start = perf_counter()
    server.stdin.write(data)
    server.stdin.flush()
    if after_send is not None:
        after_send()
    for _ in requests:
        response = json.loads(server.stdout.readline())
        elapsed = (perf_counter() - start) * 1000
        key, result = response["id"], response["result"]
        if (key not in ids or key in replies or result.get("isError")
                or result["resultType"] != "complete"):
            raise SystemExit("Unexpected MCP response")
        replies[key] = elapsed, result
    return [replies[i] for i in ids]


def tool(name, **args):
    return "tools/call", {"name": "dawnsight_" + name, "arguments": args}


def session(exe, home, media, *, seek_only=False):
    anchor = {"mediaPath": str(home / media), "positionMs": 950, "sentAtMs": 1,
              "durationMs": 2000 if media == "seek.webm" else 1000}
    if media == "seek.webm" and not seek_only:
        anchor["subtitleChoiceId"] = "sidecar:" + str(home / "seek.srt")
    snapshot = home / "snapshot.json"
    snapshot.write_text(json.dumps({"schemaVersion": 5, "anchor": anchor,
                                    "capabilities": {"visionCapable": True}, "updatedAtMs": 1}))
    names = ("seek_playback",) if seek_only else (
        "get_playback_context", "get_transcript_window", "capture_frames")
    return server_session(exe, home, snapshot, "chat", names)


@contextmanager
def server_session(exe, home, snapshot, profile, names, *, allow_clips=False):
    # Do not inherit credentials, real data directories or recorded capture overrides.
    env = dict(PATH=os.defpath, HOME=str(home), TMPDIR=str(home), XDG_CONFIG_HOME=str(home),
               XDG_DATA_HOME=str(home), XDG_CACHE_HOME=str(home), XDG_RUNTIME_DIR=str(home),
               DAWNSIGHT_MCP_CONTEXT_FILE=str(snapshot), DAWNSIGHT_MCP_TOOL_PROFILE=profile,
               DAWNSIGHT_MCP_DATABASE_PATH=str(home / "test.db"))
    if allow_clips:
        env["DAWNSIGHT_ALLOW_VIDEO_CLIPS"] = "1"
    if os.name == "nt":
        env.update(SystemRoot=os.environ["SystemRoot"], TEMP=str(home), TMP=str(home),
                   USERPROFILE=str(home), APPDATA=str(home), LOCALAPPDATA=str(home))
    with subprocess.Popen([exe, "--dawnsight-mcp"], cwd=home, env=env,
                          stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as server:
        deadline = Timer(60, server.kill)
        deadline.start()
        try:
            exchange(server, ("server/discover", {}))
            (_, catalog), = exchange(server, ("tools/list", {}))
            needed = {"dawnsight_" + name for name in names}
            if not needed.issubset(t["name"] for t in catalog["tools"]):
                raise SystemExit(f"Missing {profile} tools")
            yield server
            server.stdin.close()
            if server.wait(timeout=5):
                raise SystemExit("MCP server exited unsuccessfully")
        finally:
            deadline.cancel()
            if server.poll() is None:
                server.kill()


def images(result, size):
    frames = [base64.b64decode(c["data"], validate=True) for c in result["content"]
              if c["type"] == "image"]
    if len(frames) != size or any(not f.startswith(b"\xff\xd8") for f in frames):
        raise SystemExit("Invalid frame batch")
    return frames


def context_latency(server, n=0):
    captures = [tool("capture_frames", timestampsMs=[t]) for t in (650, 700, 750, 800)[:n]]
    *frames, (dt, result) = exchange(server, *captures, tool("get_playback_context"))
    for _, frame in frames:
        images(frame, 1)
    if json.loads(result["content"][0]["text"])["anchor"]["positionMs"] != 950:
        raise SystemExit("Unexpected playback context")
    return dt


def stamp(t):
    return f"{t // 3600:02}:{t // 60 % 60:02}:{t % 60:02},000"


def measure_frames(exe, home, codec, media, samples):
    with session(exe, home, media) as server:
        context_latency(server)
        capture = tool("capture_frames", timestampsMs=TIMES_MS)
        (cold, first), = exchange(server, capture)
        (warm, repeat), = exchange(server, capture)
        reference = images(first, len(TIMES_MS))
        if reference != images(repeat, len(TIMES_MS)):
            raise SystemExit("Repeated frames differ")
        samples[f"{codec} / 3 frames / first"].append(cold)
        samples[f"{codec} / 3 frames / repeat"].append(warm)
    # Start fresh so no encoded frame from the batch can satisfy a single call.
    with session(exe, home, media) as server:
        context_latency(server)
        latencies = []
        for ms, expected in zip(TIMES_MS, reference):
            (dt, result), = exchange(server, tool("capture_frames", timestampsMs=[ms]))
            if images(result, 1)[0] != expected:
                raise SystemExit(f"{codec} sequential frame differs at {ms} ms")
            latencies.append(dt)
        samples[f"{codec} / first single"].append(latencies[0])
        samples[f"{codec} / 3 calls / total"].append(sum(latencies))
        samples[f"{codec} / calls 2+3 / total"].append(sum(latencies[1:]))
    return reference


def benchmark_series(versions, home, rounds, results, *, clip, start_ms):
    """Exercise short decoder reuse on a local 12-second fixture, including UHD."""
    media = home / ("series" + clip.suffix)
    shutil.copyfile(clip, media)
    snapshot = home / "snapshot.json"
    anchor = {"mediaPath": str(media), "positionMs": 12000, "durationMs": 12000, "sentAtMs": 1}
    snapshot.write_text(json.dumps({"schemaVersion": 5, "anchor": anchor,
                                    "capabilities": {"visionCapable": True}, "updatedAtMs": 1}))
    first = (400, 800, 1200, 1600)
    cases = {
        f"100 ms @ {start_ms}": [(start_ms + delta,) for delta in range(0, 1200, 100)],
        "sliding": [first, first] + [tuple(t + delta for t in first) for delta in first],
        "four new": [(3100, 3500, 3700, 3900), (4200, 4600, 5000, 5400),
                     (5600, 6000, 6400, 6800), (7000, 7400, 7800, 8200)],
        "jump": [(t,) for t in (1600, 4100, 5600, 8100, 10600)],
    }
    expected = {}
    for case, batches in cases.items():
        for i in range(rounds):
            for label, exe in (versions[::-1] if i % 2 else versions):
                with server_session(exe, home, snapshot, "chat",
                                    ("get_playback_context", "capture_frames")) as server:
                    exchange(server, tool("get_playback_context"))
                    for j, batch in enumerate(batches):
                        (dt, reply), = exchange(server, tool("capture_frames", timestampsMs=batch))
                        for ms, frame in zip(batch, images(reply, len(batch))):
                            if expected.setdefault(ms, frame) != frame:
                                raise SystemExit(f"{case} JPEG differs at {ms} ms")
                        phase = "first" if j == 0 else "repeat" if batch == batches[j - 1] else "next"
                        results[label][f"{case} / {phase}"].append(dt)


def benchmark_batches(versions, home, rounds, results):
    """Start each pair cold. Only the second request can reuse the decoder."""
    points = (0, 100, 301, 501)
    cases = (("forward", points[2:]), ("overlap", points[1:3]))
    for codec, media in (("H.264", AVC), ("HEVC", HEVC)):
        shutil.copyfile(FIXTURES / media, home / media)
        # Capture the union in an independent process for each build. All
        # four pictures differ in these 30 fps clips, well before EOF.
        reference = None
        for _, exe in versions:
            with session(exe, home, media) as server:
                (_, reply), = exchange(server, tool("capture_frames", timestampsMs=points))
                frames = images(reply, len(points))
                if len(set(frames)) != len(points) or (reference is not None and frames != reference):
                    raise SystemExit(f"{codec} reference frames not distinct or differ across builds")
                reference = frames
        expected = dict(zip(points, reference))

        for i in range(rounds):
            for case, second in (cases[::-1] if i % 2 else cases):
                for label, exe in (versions[::-1] if i % 2 else versions):
                    samples = results[label]
                    prefix = f"{codec} / {case}"
                    with session(exe, home, media) as server:
                        context_latency(server)
                        total = 0
                        for phase, batch in (("first", points[:2]), ("second", second)):
                            (dt, reply), = exchange(server, tool("capture_frames", timestampsMs=batch))
                            if images(reply, len(batch)) != [expected[ms] for ms in batch]:
                                raise SystemExit(f"{prefix} / {phase} differs from single-batch JPEGs")
                            samples[f"{prefix} / {phase}"].append(dt)
                            total += dt
                        samples[f"{prefix} / total"].append(total)


def measure_seek(server, home, position, seen):
    """Run the same 1 ms polling host between the stdio write and read."""
    control = home / "mcp-control.json"
    landed = position + 7

    def acknowledge():
        deadline = perf_counter() + 5
        while perf_counter() < deadline:
            try:
                request = json.loads(control.read_bytes())
            except (FileNotFoundError, json.JSONDecodeError):
                # Older servers write the file in place.
                request = None
            if request is not None:
                if not isinstance(request, dict):
                    raise SystemExit("Unexpected seek control request")
                nonce = request.get("nonce")
                if not isinstance(nonce, str) or not nonce:
                    raise SystemExit("Missing seek nonce")
                if nonce not in seen:
                    if request.get("kind") != "seek" or request.get("positionMs") != position:
                        raise SystemExit("Unexpected seek control request")
                    seen.add(nonce)
                    reply = {"nonce": nonce, "status": "ok", "landedPositionMs": landed}
                    staging = home / "reply.tmp"
                    staging.write_text(json.dumps(reply))
                    staging.replace(home / "mcp-control-result.json")
                    return
            sleep(0.001)
        raise SystemExit("Timed out waiting for a fresh seek request")

    (dt, result), = exchange(server, tool("seek_playback", positionMs=position),
                             after_send=acknowledge)
    payload = json.loads(result["content"][0]["text"])
    if payload["requestedPositionMs"] != position or payload["landedPositionMs"] != landed:
        raise SystemExit("Unexpected requested or landed seek position")
    return dt


def benchmark_seeks(versions, home, rounds, results):
    seen = {label: set() for label, _ in versions}
    for label, _ in versions:
        (home / label).mkdir()
        shutil.copyfile(FIXTURES / "seek.webm", home / label / "seek.webm")
    for i in range(rounds):
        order = versions[::-1] if i % 2 else versions
        position = TIMES_MS[i % len(TIMES_MS)]
        for label, server_path in order:
            workspace = home / label
            with session(server_path, workspace, "seek.webm", seek_only=True) as server:
                dt = measure_seek(server, workspace, position, seen[label])
                results[label]["seek / 1 ms mock host"].append(dt)


def benchmark_media(versions, home, rounds, results):
    for name in ("seek.webm", AVC, HEVC):
        shutil.copyfile(FIXTURES / name, home / name)
    (home / "seek.srt").write_text("".join(
        f"{i+1}\n{stamp(i*2)} --> {stamp(i*2+1)}\nTesting simulated cues number {i}.\n\n"
        for i in range(2000)
    ))
    for label, server_path in versions:
        samples = results[label]
        with session(server_path, home, "seek.webm") as server:
            window = tool("get_transcript_window", centerMs=950, radiusSec=1)
            for i in range(rounds + 5):
                (dt, result), = exchange(server, window)
                lines = json.loads(result["content"][0]["text"])["lines"]
                if [line["text"] for line in lines] != ["Testing simulated cues number 0."]:
                    raise SystemExit("Unexpected subtitle window")
                if i >= 5:
                    samples["window / 2000 cues / warm"].append(dt)

    for i in range(rounds):
        order = versions[::-1] if i % 2 else versions
        # Rotate mixed cases independently of which binary runs first.
        for j in range(3):
            n = (i + j) % 3 * 2
            for label, server_path in order:
                with session(server_path, home, AVC) as server:
                    context_latency(server)
                    results[label][f"context / {n} H.264 calls"].append(context_latency(server, n))
        for codec, media in (("H.264", AVC), ("HEVC", HEVC)):
            reference = None
            for label, server_path in order:
                batch = measure_frames(server_path, home, codec, media, results[label])
                if reference is not None and batch != reference:
                    raise SystemExit(f"{codec} frames differ across builds")
                reference = batch


def measure_watched(server, combined):
    options = {"contextLines": 2} if combined else {}
    (dt, result), = exchange(server, tool("search_watched", query="target", **options))
    hit, = json.loads(result["content"][0]["text"])["cues"]
    if combined:
        before, after = hit.pop("before"), hit.pop("after")
        return dt, [*before, hit, *after]
    (extra, result), = exchange(server, tool("watched_context", ref=hit["ref"], radius=2))
    cues = json.loads(result["content"][0]["text"])["cues"]
    if cues[2] != hit:
        raise SystemExit("Watched context center differs from search hit")
    return dt + extra, cues


def benchmark_evidence(versions, home, rounds, results):
    for name in ("seek.webm", "seek.srt"):
        shutil.copyfile(FIXTURES / name, home / name)
    snapshot = home / "watched.json"
    lines = [{"span": 1, "cue": {"ref": f"cue-{i}", "afterAnchor": i > 1000,
                                "quote": "Target" if i == 1000 else f"Line {i}"}}
             for i in range(2000)]
    snapshot.write_text(json.dumps({"lines": lines}))
    expected = [line["cue"] for line in lines[998:1003]]
    tools = ("search_watched", "watched_context")
    for i in range(rounds):
        for label, server_path in (versions[::-1] if i % 2 else versions):
            with session(server_path, home, "seek.webm") as server:
                (dt, result), = exchange(server, tool("get_transcript_window", centerMs=950,
                                                       radiusSec=1))
                window = json.loads(result["content"][0]["text"])["lines"]
                if [line["text"] for line in window] != ["开场", "第二句", "重叠"]:
                    raise SystemExit("Unexpected first subtitle window")
                results[label]["sidecar / first window"].append(dt)
        # Compare the same two request patterns even without an older binary.
        cases = [(False, versions[0][1]), (True, versions[-1][1])]
        for combined, server_path in (cases[::-1] if i % 2 else cases):
            with server_session(server_path, home, snapshot, "watched", tools) as server:
                dt, cues = measure_watched(server, combined)
                if cues != expected:
                    raise SystemExit("Watched evidence differs from the fixture")
                results["combined" if combined else "two-step"]["watched / 2000 cues"].append(dt)


def write_text_mkv(path, cues):
    """Minimal subtitle-only Matroska. One one-second UTF-8 block per cluster."""
    def element(tag, data):
        # All test payloads fit a three-byte EBML size.
        if len(data) >= 0x1fffff:
            raise ValueError("fixture element too large")
        return bytes.fromhex(tag) + (0x200000 | len(data)).to_bytes(3, "big") + data

    def uint(tag, value):
        return element(tag, value.to_bytes(4, "big"))

    header = (FIXTURES / "tracks.mkv").read_bytes().split(bytes.fromhex("18538067"), 1)[0]
    info = (uint("2ad7b1", 1_000_000) + element("4489", struct.pack(">d", 1000 * len(cues)))
            + element("4d80", b"Dawnsight") + element("5741", b"Dawnsight"))
    track = (uint("d7", 1) + uint("73c5", 1) + uint("83", 17) + element("86", b"S_TEXT/UTF8"))
    segment = bytearray(element("1549a966", info) + element("1654ae6b", element("ae", track)))
    for i, text in enumerate(cues):
        block = element("a1", struct.pack(">BhB", 0x81, 0, 0) + text.encode("utf-8"))
        group = element("a0", block + uint("9b", 1000))
        segment.extend(element("1f43b675", uint("e7", i * 1000) + group))
    path.write_bytes(header + element("18538067", segment))


def benchmark_followups(versions, home, rounds, results, *, embedded=False):
    """Three host turns per fresh server. Time only individual stdio round trips."""
    labels = {2: "Beacon", 6: "Lantern"}
    cues = [f"{labels.get(i % 8, 'Scene')} {i} 台词" for i in range(7200)]
    hits = {word.lower(): range(start, len(cues), 8) for start, word in labels.items()}
    if embedded:
        media = home / "dialogue.mkv"
        write_text_mkv(media, cues)
        choice = "embedded:0"
    else:
        media = home / "seek.webm"
        shutil.copyfile(FIXTURES / media.name, media)
        track = media.with_suffix(".srt")
        track.write_text("".join(
            f"{i+1}\n{stamp(i)} --> {stamp(i+1)}\n{text}\n\n" for i, text in enumerate(cues)
        ), encoding="utf-8")
        choice = "sidecar:" + str(track)
    snapshot = home / "snapshot.json"
    tools = ("get_transcript_window", "search_transcript", "collect_chapter_evidence")

    def publish(turn, center, radius):
        anchor = {"mediaPath": str(media), "positionMs": center * 1000, "sentAtMs": turn,
                  "durationMs": len(cues) * 1000, "subtitleChoiceId": choice,
                  "transcriptWindowRadiusSec": radius}
        session = {"turn": turn, "mediaPath": str(media), "libraryWarmedTurn": 1,
                   "libraryWarmEvery": 5}
        snapshot.write_text(json.dumps({"schemaVersion": 5, "anchor": anchor, "session": session,
                                        "capabilities": {"visionCapable": True}, "updatedAtMs": turn}))

    def cited(i):
        ref = stamp(i).split(",")[0]
        return {"startMs": i * 1000, "endMs": (i + 1) * 1000, "text": cues[i],
                "ref": f"[{ref[3:] if i < 3600 else ref}]", "textTruncated": False}

    def measure(server, samples, center):
        def check(name, request, expected):
            (dt, reply), = exchange(server, request)
            if json.loads(reply["content"][0]["text"]) != expected:
                raise SystemExit(f"Unexpected follow-up evidence in {name}")
            samples[name].append(dt)

        def window(name, at, radius):
            lines = [{"startMs": i * 1000, "text": cues[i]} for i in range(at - radius, at + radius)]
            check(name, tool("get_transcript_window"),
                  {"anchorMs": at * 1000, "centerMs": at * 1000, "beforeSec": radius,
                   "afterSec": radius, "lines": lines})

        def search(name, query, offset):
            indices = hits[query.lower()]
            page = [{"hit": cited(i), "before": [cited(i - 1)], "after": [cited(i + 1)]}
                    for i in indices[offset:offset + 4]]
            check(name, tool("search_transcript", query=query, offset=offset, limit=4),
                  {"query": query, "totalMatches": len(indices), "nextOffset": offset + 4,
                   "matches": page})

        window("turn 1 / cold window", center, 1)
        search("turn 1 / first search", "BEACON", 0)
        publish(2, center + 3, 2)
        window("turn 2 / first window", center + 3, 2)
        search("turn 2 / new query", "lantern", 500)
        search("turn 2 / next page", "lantern", 504)
        publish(3, center + 5, 2)
        start = center * 1000
        request = tool("collect_chapter_evidence", startMs=start, endMs=start + 8000,
                       throughMs=start + 4500)
        check("turn 3 / first interval", request,
              {"chapter": {"id": None, "title": None, "startMs": start, "endMs": start + 8000},
               "evidenceEndMs": start + 4500, "subtitleStatus": "available", "subtitleNote": None,
               "totalCues": 4, "evidence": [cited(i) for i in range(center, center + 4)],
               "nextOffset": None, "frameCandidateMs": start + 2250})

    for i in range(rounds):
        center = 3600 + (i * 113) % 3500
        for label, server_path in (versions[::-1] if i % 2 else versions):
            publish(1, center, 1)
            with server_session(server_path, home, snapshot, "chat", tools) as server:
                measure(server, results[label], center)


def check_audio(clip, marks, padding):
    # Both fixtures pulse for 400 ms per second. The 8 kHz source has an extra
    # 20 ms silence detection frame on either side of each gap.
    offsets = range(0, 10000, 1000)
    expected = {"anchorMs": 10000, "centerMs": 5000,
                "silences": [{"startMs": i + 400 - padding, "endMs": min(i + 1000 + padding, 10000)}
                             for i in offsets],
                "peaks": [{"atMs": i + 400} for i in offsets]}
    if json.loads(marks["content"][0]["text"]) != expected:
        raise SystemExit("Unexpected audio marks")
    info, block = clip["content"]
    wav = base64.b64decode(block["data"], validate=True)
    if ("startMs: 0, endMs: 10000, format: wav, audioTrackIndex: 0," not in info["text"]
            or block["type"] != "audio" or block["mimeType"] != "audio/wav"
            or not wav.startswith(b"RIFF") or wav[8:12] != b"WAVE" or len(wav) != 44 + 16000 * 2 * 10
            or struct.unpack_from("<HHI", wav, 20) != (1, 1, 16000) or not any(wav[44:])):
        raise SystemExit("Unexpected 10-second WAV")
    return wav


def benchmark_joint(versions, home, rounds, results):
    """Cold MKV dialogue, four concurrent tools and a separate 48 kHz audio pair."""
    media = home / "dual-audio.mkv"
    shutil.copyfile(FIXTURES / media.name, media)
    snapshot = home / "snapshot.json"
    stereo = home / "stereo.wav"
    # One 1 kHz cycle with different channel amplitudes, 400 ms on / 600 ms off.
    cycle = struct.pack("<hh", 12000, -4000) * 24 + struct.pack("<hh", -12000, 4000) * 24
    with wave.open(str(stereo), "wb") as audio:
        audio.setparams((2, 2, 48000, 0, "NONE", "not compressed"))
        audio.writeframes((cycle * 400 + bytes(28800 * 4)) * 10)
    names = ("capture_audio_clip", "get_audio_marks", "get_transcript_window", "capture_frames")
    # The first three tools read [0, 10s). Both audio tools use the default track.
    window = {"centerMs": 5000, "radiusSec": 5}
    clip, marks, dialogue = [tool(name, **window) for name in names[:3]]
    frames = tool("capture_frames", timestampsMs=[1200, 4500])
    expected = {"anchorMs": 10000, "centerMs": 5000, "beforeSec": 5, "afterSec": 5,
                "lines": [{"startMs": i * 2000, "text": f"中文 · 第 {i+1} 段"} for i in range(5)]}

    def open_server(exe, path, duration, tools, **options):
        anchor = {"mediaPath": str(path), "positionMs": 10000, "sentAtMs": 1,
                  "durationMs": duration, **options}
        snapshot.write_text(json.dumps({"schemaVersion": 5, "anchor": anchor, "updatedAtMs": 1,
                                        "capabilities": {"visionCapable": True}}))
        return server_session(exe, home, snapshot, "chat", tools, allow_clips=True)

    reference = None
    for i in range(rounds):
        for label, server_path in (versions[::-1] if i % 2 else versions):
            with open_server(server_path, media, 12000, names, subtitleChoiceId="embedded:2") as server:
                (cold, first), = exchange(server, dialogue)
                group = exchange(server, clip, marks, dialogue, frames)
            with open_server(server_path, stereo, 10000, names[:2]) as server:
                (wav_ms, wav_clip), (marks_ms, wav_marks) = exchange(server, clip, marks)
            (_, audio), (_, analysis), (_, repeat), (_, stills) = group
            if any(json.loads(r["content"][0]["text"]) != expected for r in (first, repeat)):
                raise SystemExit("Unexpected embedded subtitles")
            captions = [item["text"] for item in stills["content"] if item["type"] == "text"]
            if captions[1:] != ["frame 0 @ 1.2s", "frame 1 @ 4.5s"]:
                raise SystemExit("Unexpected capture timestamps")
            evidence = (check_audio(audio, analysis, 20), images(stills, 2),
                        check_audio(wav_clip, wav_marks, 0))
            if reference is not None and evidence != reference:
                raise SystemExit("Audio or frames differ across rounds or builds")
            reference = evidence
            samples = results[label]
            samples["embedded / first window"].append(cold)
            for name, (dt, _) in zip(("WAV", "marks", "repeat window", "two frames"), group):
                samples[f"joint / {name}"].append(dt)
            samples["joint / all four"].append(max(dt for dt, _ in group))
            samples["48 kHz / WAV"].append(wav_ms)
            samples["48 kHz / marks"].append(marks_ms)
            samples["48 kHz / both"].append(max(wav_ms, marks_ms))


def benchmark(exe, home, rounds, baseline=None, run=benchmark_media):
    versions = [("current", exe)]
    if baseline:
        versions.insert(0, ("baseline", baseline))
    results = defaultdict(lambda: defaultdict(list))
    run(versions, home, rounds, results)
    for name in dict.fromkeys(key for samples in results.values() for key in samples):
        for label, samples in results.items():
            if name not in samples:
                continue
            values = samples[name]
            p95 = sorted(values)[ceil(0.95 * len(values)) - 1]
            print(f"{name:28} {label:8} n={len(values)}  p50={median(values):8.3f} ms  p95={p95:8.3f} ms")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path, help="Path to dawnsight-mcp-stdio-test-server")
    parser.add_argument("--baseline", type=Path, help="Alternate order with this earlier build")
    parser.add_argument("--rounds", type=int, default=30)
    parser.add_argument("--series-start-ms", type=int,
                        help="Start the 100 ms sampling case here (default 2700 ms)")
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--series-clip", type=Path, metavar="FILE",
                       help="Compare cold, adjacent, overlapping and jump captures on a 12s clip")
    group.add_argument("--batch-only", action="store_const", dest="run", const=benchmark_batches,
                       help="Compare forward and overlapping H.264 and HEVC still batches")
    group.add_argument("--seek-only", action="store_const", dest="run", const=benchmark_seeks,
                       help="Measure stdio seek round trips with a 1 ms polling mock host")
    group.add_argument("--evidence-only", action="store_const", dest="run", const=benchmark_evidence,
                       help="Measure first sidecar read and two-step vs combined watched search")
    group.add_argument("--followup-only", action="store_const", dest="run", const=benchmark_followups,
                       help="Compare three chat turns over a synthetic 7,200-line subtitle track")
    group.add_argument("--embedded-only", action="store_const", dest="run",
                       const=lambda *args: benchmark_followups(*args, embedded=True),
                       help="Repeat the 7,200-line test using an embedded Matroska track")
    group.add_argument("--joint-only", action="store_const", dest="run", const=benchmark_joint,
                       help="Measure embedded subtitles, concurrent WAV, audio marks and stills")
    parser.set_defaults(run=benchmark_media)
    args = parser.parse_args()
    if args.rounds < 1 or not args.server.is_file() or (args.baseline and not args.baseline.is_file()):
        parser.error("Provide a built server and a positive round count")
    if args.series_start_ms is not None and (not args.series_clip or not 0 <= args.series_start_ms < 10900):
        parser.error("--series-start-ms requires --series-clip and a start from 0 to 10899")
    if args.series_clip:
        if not args.series_clip.is_file():
            parser.error("Provide a local 12-second video fixture")
        start = 2700 if args.series_start_ms is None else args.series_start_ms
        args.run = partial(benchmark_series, clip=args.series_clip.resolve(), start_ms=start)
    try:
        with tempfile.TemporaryDirectory(prefix="dawnsight-bench-") as directory:
            benchmark(args.server.resolve(), Path(directory).resolve(), args.rounds,
                      args.baseline.resolve() if args.baseline else None, args.run)
    except (OSError, ValueError, KeyError, IndexError, TypeError, subprocess.TimeoutExpired):
        raise SystemExit("MCP benchmark failed or timed out") from None
