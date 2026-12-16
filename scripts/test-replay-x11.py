"""Exercise PlayerService with two generated videos with two silent audio tracks and a real X11 window."""

import ctypes as c
from ctypes.util import find_library
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def video(target, source):
    bundled = ROOT / "apps/desktop/src-tauri/native/ffmpeg/ffmpeg"
    ffmpeg = str(bundled) if bundled.is_file() else shutil.which("ffmpeg")
    if not ffmpeg:
        raise RuntimeError("ffmpeg is required")
    subprocess.run(
        [ffmpeg, "-loglevel", "error", "-f", "lavfi", "-i", source,
         "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo",
         "-map", "0:v", "-map", "1:a", "-map", "1:a", "-c:a", "aac",
         "-t", "4", "-c:v", "libx264", "-g", "10", target],
        check=True,
    )


def run_fixture(first, second):
    lib = find_library("X11")
    if not lib:
        raise RuntimeError("libX11 is required")
    x = c.CDLL(lib)
    x.XOpenDisplay.restype = c.c_void_p
    x.XDefaultRootWindow.restype = c.c_ulong
    x.XCreateSimpleWindow.restype = c.c_ulong
    display = c.c_void_p(x.XOpenDisplay(None))
    if not display:
        raise RuntimeError("No X11 display available")
    root = c.c_ulong(x.XDefaultRootWindow(display))
    window = c.c_ulong(x.XCreateSimpleWindow(display, root, 0, 0, 480, 270, 0, 0, 0))
    try:
        x.XStoreName(display, window, b"Dawnsight - replay fixture")
        x.XMapWindow(display, window)
        x.XSync(display, 0)
        env = dict(os.environ, DAWNSIGHT_TEST_WID=str(window.value),
                   DAWNSIGHT_REPLAY_EPISODES="1", DAWNSIGHT_REPLAY_FIXTURE=str(first), DAWNSIGHT_REPLAY_OTHER=str(second))
        run = subprocess.run(
            ["cargo", "test", "--locked", "-p", "dawnsight-player", "--lib",
             "native_replay", "--", "--ignored", "--nocapture"],
            cwd=ROOT, env=env, check=True, timeout=180, stdout=subprocess.PIPE, text=True,
        )
        print(run.stdout)
        if "native_replay ... ok" not in run.stdout:
            raise RuntimeError("Native replay test did not run")
    finally:
        x.XDestroyWindow(display, window)
        x.XCloseDisplay(display)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory(prefix="dawnsight-replay-") as directory:
        a = Path(directory) / "first.mp4"
        b = Path(directory) / "second.mp4"
        video(a, "testsrc2=size=480x270:rate=25")
        video(b, "color=blue:size=480x270:rate=25")
        for target in (a, b):
            target.with_suffix(".srt").write_text("1\n00:00:00,400 --> 00:00:01,600\n" + target.stem + "\n")
        run_fixture(a, b)
