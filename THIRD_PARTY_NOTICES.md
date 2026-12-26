# Dawnsight

Dawnsight's own code in this source tree is licensed under the Apache
License, Version 2.0. See [LICENSE](LICENSE) in the repository or
`licenses/Apache-2.0.txt` in the application resources. Earlier releases
distributed under GPLv3 retain their original terms. Third-party software
retains its own licenses.

## Alhazen playback builds

The native media engine uses [alhazen-core](https://github.com/alhazen-rs/alhazen-core)
0.9.2 or a local development fork with subtitle, audio-track, DMA-BUF and NVDEC presentation changes.
The [Apache-2.0 license](LICENSE) and the
[upstream notice](licenses/alhazen-core-NOTICE.txt) accompany this distribution.
The current build configuration does not install or bundle mpv, FFmpeg or ffprobe.

The Linux Vulkan presenter uses [wgpu and wgpu-hal 31.0.1](https://github.com/gfx-rs/wgpu)
and [ash 0.38.0+1.3.281](https://crates.io/crates/ash/0.38.0+1.3.281)
under the Apache-2.0 option of their dual licenses.

The local Linux NVDEC presenter uses [libloading 0.9.1](https://crates.io/crates/libloading/0.9.1)
under the ISC license to access the existing system driver. No driver or SDK is bundled.

> Copyright © 2015, Simonas Kazlauskas
>
> Permission to use, copy, modify, and/or distribute this software for any purpose with or without
> fee is hereby granted, provided that the above copyright notice and this permission notice appear
> in all copies.
>
> THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS
> SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE
> AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
> WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT,
> NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF
> THIS SOFTWARE.

The desktop toolchain also includes MPL-2.0 components. The locked Linux
dependency graph includes cssparser 0.36.0, cssparser-macros 0.6.1,
dtoa-short 0.3.5, selectors 0.36.1 and option-ext 0.2.0. Their original
license terms remain in force. See the [MPL-2.0 text](https://mozilla.org/MPL/2.0/)
and the corresponding source archives on crates.io for
[cssparser](https://crates.io/crates/cssparser/0.36.0),
[cssparser-macros](https://crates.io/crates/cssparser-macros/0.6.1),
[dtoa-short](https://crates.io/crates/dtoa-short/0.3.5),
[selectors](https://crates.io/crates/selectors/0.36.1) and
[option-ext](https://crates.io/crates/option-ext/0.2.0).

## Historical media packages for v0.5.5

The following sources and build instructions apply to earlier packages that
included these tools.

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
