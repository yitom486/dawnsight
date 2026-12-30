"""Check the ELF dependencies shipped in Linux installers, including AppImage libraries."""

import os
import re
import subprocess
import sys
from pathlib import Path

# Ubuntu 24.04 is the Linux packaging baseline. Keep CI and release builds aligned.
LIMIT = (2, 39)


def requirements(path):
    with path.open("rb") as stream:
        if stream.read(4) != b"\x7fELF":
            return []
    info = subprocess.check_output(
        ["readelf", "--wide", "--version-info", str(path)],
        env={**os.environ, "LC_ALL": "C"},
        text=True,
    )
    return [tuple(map(int, v.split("."))) for v in re.findall(r"Name: GLIBC_([0-9.]+)", info)]


def check(root):
    binary = root / "usr/bin/dawnsight-app"
    if not binary.is_file() or not requirements(binary):
        raise SystemExit(f"Missing native app or glibc requirements in {root}")
    highest = ()
    for path in root.rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        version = max(requirements(path), default=())
        highest = max(highest, version)
        if version > LIMIT:
            name = ".".join(map(str, version))
            raise SystemExit(f"{path} requires GLIBC_{name}, above the Ubuntu 24.04 baseline")
    print(f"{root} maximum required GLIBC_{'.'.join(map(str, highest))}")


if __name__ == "__main__":
    if len(sys.argv) < 2:
        raise SystemExit("Expected one or more unpacked Linux package directories")
    for directory in sys.argv[1:]:
        check(Path(directory))
