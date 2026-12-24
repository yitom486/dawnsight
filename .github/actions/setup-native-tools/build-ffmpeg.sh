#!/usr/bin/env bash
# Run from the repository root. Build shared FFmpeg/ffprobe with statically
# linked codec archives so the tools share one set of libav*/libsw* libraries
# and never depend on distro-specific codec sonames or AppImage LD_LIBRARY_PATH.
set -euo pipefail
out="${1:-$PWD/apps/desktop/src-tauri/native/ffmpeg}"
runtime="$out/runtime"
pins=apps/desktop/src-tauri/native/ffmpeg/VERSION
work=$(mktemp -d "${RUNNER_TEMP:-/tmp}/dawn-ffmpeg.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
prefix="$work/local"
stage="$work/stage"
mkdir -p "$prefix/include" "$prefix/lib/pkgconfig" "$out" "$runtime"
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
for codec in webp webpmux x265 aom; do
  cp "$lib/lib$codec.a" "$prefix/lib/"
done
if [[ -f "$lib/libsharpyuv.a" ]]; then
  cp "$lib/libsharpyuv.a" "$prefix/lib/"
fi

extract_source lame
(
  cd "$work/lame"
  CFLAGS="-O2 -fPIC -std=gnu11 -Wno-implicit-function-declaration" ./configure \
    --prefix="$prefix" --enable-static --disable-shared --with-pic \
    --disable-frontend --disable-decoder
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
  ./configure --prefix="$stage" \
    --disable-autodetect --disable-doc --disable-debug --disable-ffplay \
    --disable-avdevice \
    --enable-shared --disable-static --enable-pic --pkg-config-flags=--static \
    --extra-cflags="-I$prefix/include" --extra-ldflags="-L$prefix/lib" \
    --enable-gpl --enable-version3 --enable-zlib --enable-bzlib --enable-iconv --enable-openssl \
    --enable-libx264 --enable-libx265 --enable-libaom --enable-libmp3lame --enable-libwebp
  make -j"$jobs" install
)

rm -f "$out/ffmpeg" "$out/ffprobe" "$out"/lib*.so* \
      "$runtime/ffmpeg" "$runtime/ffprobe" "$runtime"/lib*.so*

staged_libs=()
for libpath in "$stage"/lib/lib*.so.*; do
  [[ -f "$libpath" && ! -L "$libpath" ]] || continue
  soname=$(readelf -d "$libpath" | sed -n 's/.*SONAME.*\[\(.*\)\].*/\1/p' | head -n 1)
  [[ -n "$soname" ]] || { echo "Missing SONAME in $libpath" >&2; exit 1; }
  install -m 0755 "$libpath" "$out/$soname"
  strip --strip-unneeded "$out/$soname"
  # Force DT_RPATH (not DT_RUNPATH) so $ORIGIN takes precedence over AppImage LD_LIBRARY_PATH.
  patchelf --force-rpath --set-rpath '$ORIGIN' "$out/$soname"
  staged_libs+=("$out/$soname")
done
# Ubuntu's libnuma.a uses local-exec TLS (incompatible with -shared); bundle the
# tiny (~52 KiB, libc-only) libnuma SONAME alongside libavcodec.so instead.
numa_soname=$(readelf -d "$lib/libnuma.so" | sed -n 's/.*SONAME.*\[\(.*\)\].*/\1/p' | head -n 1)
[[ -n "$numa_soname" && -e "$lib/$numa_soname" ]] || { echo "Missing libnuma SONAME under $lib" >&2; exit 1; }
install -m 0755 "$(readlink -f "$lib/$numa_soname")" "$out/$numa_soname"
strip --strip-unneeded "$out/$numa_soname"
patchelf --force-rpath --set-rpath '$ORIGIN' "$out/$numa_soname"
staged_libs+=("$out/$numa_soname")
[[ "${#staged_libs[@]}" -gt 1 ]] || { echo "No shared FFmpeg libraries staged" >&2; exit 1; }

for tool in ffmpeg ffprobe; do
  install -m 0755 "$stage/bin/$tool" "$out/$tool"
  strip "$out/$tool"
  patchelf --force-rpath --set-rpath '$ORIGIN' "$out/$tool"
done

for bin in "$out/ffmpeg" "$out/ffprobe" "${staged_libs[@]}"; do
  rpath=$(readelf -d "$bin" | sed -n 's/.*(RPATH).*\[\(.*\)\].*/\1/p' | head -n 1)
  if [[ "$rpath" != '$ORIGIN' ]]; then
    echo "Expected DT_RPATH=\$ORIGIN on $bin, got ${rpath:-<none>}" >&2
    exit 1
  fi
  deps=$(LD_LIBRARY_PATH="" ldd "$bin")
  if grep -E 'not found|lib(x26[45]|aom|webp|sharpyuv|mp3lame)' <<<"$deps"; then
    echo "Missing dependency or dynamically linked codec in $bin" >&2
    exit 1
  fi
  # Every FFmpeg library and libnuma dependency must resolve to our sibling $out directory.
  if grep -E 'lib(avcodec|avformat|avfilter|avutil|swscale|swresample|numa)\.so' <<<"$deps" \
      | grep -vF "=> $out/"; then
    echo "Bundled library dependency escaped sibling directory in $bin" >&2
    exit 1
  fi
done

# Verify DT_RPATH beats a distro LD_LIBRARY_PATH (simulating AppImage AppRun).
LD_LIBRARY_PATH="/usr/lib/x86_64-linux-gnu" "$out/ffmpeg" -version >/dev/null
LD_LIBRARY_PATH="/usr/lib/x86_64-linux-gnu" "$out/ffprobe" -version >/dev/null

# Stage a clean runtime directory for Tauri resources (excludes README.md / VERSION).
for item in "$out/ffmpeg" "$out/ffprobe" "${staged_libs[@]}"; do
  ln -f "$item" "$runtime/$(basename "$item")"
done
ls -lh "$runtime"
du -sh "$runtime"
