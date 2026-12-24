# Dawnsight 0.5.5

Dawnsight is distributed under the GNU General Public License version 3.
See the accompanying GPL text (LICENSE in the repository) for terms and
the disclaimer of warranty. Third-party software retains its own licenses.

## Sources and build instructions

- [Application source, lockfiles and build scripts](https://github.com/yitom486/dawnsight/tree/v0.5.5)
  and [native tool setup](https://github.com/yitom486/dawnsight/tree/v0.5.5/.github/actions/setup-native-tools).
- [mpv / libmpv](https://github.com/mpv-player/mpv/blob/master/Copyright)
  is normally GPL-2.0-or-later. Windows uses
  [mpv e8673660ab](https://github.com/mpv-player/mpv/tree/e8673660ab)
  built by [shinchiro](https://github.com/shinchiro/mpv-winbuild-cmake).
  macOS uses [Homebrew mpv](https://formulae.brew.sh/formula/mpv)
  and Linux uses [Ubuntu mpv](https://launchpad.net/ubuntu/+source/mpv).
- [FFmpeg and ffprobe](https://ffmpeg.org/legal.html) are invoked as separate programs.
  These builds use GPL version 3 or later. Windows uses
  [Gyan 9.1 essentials](https://github.com/GyanD/codexffmpeg/releases/tag/9.1)
  from [FFmpeg 74e4393595](https://github.com/FFmpeg/FFmpeg/tree/74e4393595).
  macOS uses [Martin Riedl](https://ffmpeg.martin-riedl.de/) builds of
  [FFmpeg 9.0.2](https://ffmpeg.org/releases/ffmpeg-9.0.2.tar.xz).
  Linux uses unmodified [FFmpeg 9.0.3](https://ffmpeg.org/releases/ffmpeg-9.0.3.tar.xz).
  [Source URLs and SHA-256 pins](https://github.com/yitom486/dawnsight/blob/v0.5.5/apps/desktop/src-tauri/native/ffmpeg/VERSION)
  include x264 and LAME. Additional codec sources are
  [x265](https://bitbucket.org/multicoreware/x265_git), [WebP](https://chromium.googlesource.com/webm/libwebp/),
  [AOM](https://aomedia.googlesource.com/aom/) and [numactl](https://github.com/numactl/numactl).
  The build script records the platform packages and configure flags.

## Turnforge 0.1.8, ACP Client 0.1.3, Agentpools 0.2.0 and Montree Chat 0.5.1

MIT License

Copyright (c) 2026 Yitom
Copyright (c) 2026 yitom486

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
