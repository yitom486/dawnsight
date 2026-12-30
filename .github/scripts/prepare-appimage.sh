#!/usr/bin/env bash
# Tauri CLI 2.11.4 copies the cached launcher into AppDir with its original
# mode. Its first download uses 0770, which excludes users outside the build
# group. Stage the same upstream asset before packaging and updater signing.
set -euo pipefail
cd "$(dirname "$0")/../.."

arch=$(uname -m)
case "$arch" in
  x86_64) digest=f30140a43a0a59e46db21bdefdf749b9e9f2c6946e92afabbacf98b8ae73fb4f ;;
  aarch64) digest=072f17c0895a85c490282fe5395c5007e5fc75da727e553b3b8fb680feb11578 ;;
  *) echo "No pinned AppRun for $arch" >&2; exit 1 ;;
esac

name="AppRun-$arch"
cache="${XDG_CACHE_HOME:-$HOME/.cache}/tauri"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
node scripts/fetch-pinned-archive.mjs \
  "https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/$name" \
  "$digest" "$work/$name" "$work/$name.part"
install -Dm755 "$work/$name" "$cache/$name"
