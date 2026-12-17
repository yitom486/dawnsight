#!/usr/bin/env bash
# Run from the repository root. Stage only static codec archives so the
# installed tools never need distro-specific codec sonames.
set -euo pipefail
out="${1:-$PWD/apps/desktop/src-tauri/native/ffmpeg}"
pins=apps/desktop/src-tauri/native/ffmpeg/VERSION
work=$(mktemp -d "${RUNNER_TEMP:-/tmp}/dawn-ffmpeg.XXXXXXXX")
prefix="$work/local"
mkdir -p "$prefix/include" "$prefix/lib/pkgconfig" "$out"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"

extract_source() {
  local name=$1 url digest
  url=$(sed -n "s/^${name}_url=//p" "$pins")
  digest=$(sed -n "s/^${name}_sha256=//p" "$pins")
  node scripts/fetch-pinned-archive.mjs "$url" "$digest" "$work/$name.tar" "$work/$name.part"
  mkdir "$work/$name"
  tar -xf "$work/$name.tar" --strip-components=1 -C "$work/$name"
}

jobs=$(nproc)
lib="/usr/lib/$(gcc -print-multiarch)"
for codec in webp webpmux x265 numa aom; do
  cp "$lib/lib$codec.a" "$prefix/lib/"
done
if [[ -f "$lib/libsharpyuv.a" ]]; then
  cp "$lib/libsharpyuv.a" "$prefix/lib/"
fi

extract_source lame
(
  cd "$work/lame"
  CFLAGS="-O2 -std=gnu11 -Wno-implicit-function-declaration" ./configure \
    --prefix="$prefix" --enable-static --disable-shared --disable-frontend --disable-decoder
  make -j"$jobs" install
)
extract_source x264
(
  cd "$work/x264"
  ./configure --prefix="$prefix" --enable-static --enable-pic --disable-cli --disable-opencl
  make -j"$jobs" install
)
extract_source linux
(
  cd "$work/linux"
  ./configure --disable-autodetect --disable-doc --disable-debug --disable-ffplay \
    --enable-static --disable-shared --pkg-config-flags=--static \
    --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib" \
    --enable-gpl --enable-version3 --enable-zlib --enable-bzlib --enable-iconv --enable-openssl \
    --enable-libx264 --enable-libx265 --enable-libaom --enable-libmp3lame --enable-libwebp
  make -j"$jobs" ffmpeg ffprobe
)
for tool in ffmpeg ffprobe; do
  deps=$(ldd "$work/linux/$tool")
  if grep -E 'not found|lib(x26[45]|aom|webp|sharpyuv|mp3lame|numa)' <<<"$deps"; then
    echo "Missing dependency or dynamically linked codec in $tool" >&2
    exit 1
  fi
  install -m 0755 "$work/linux/$tool" "$out/$tool"
done
