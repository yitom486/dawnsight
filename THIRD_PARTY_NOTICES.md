# Dawnsight

Dawnsight's own code in this source tree is licensed under the Apache
License, Version 2.0. See [LICENSE](LICENSE) in the repository or
`licenses/Apache-2.0.txt` in the application resources. Earlier releases
distributed under GPLv3 retain their original terms. Third-party software
retains its own licenses.

## Alhazen playback builds

The native media engine is [dawnsight-engine 0.1.0](https://crates.io/crates/dawnsight-engine/0.1.0) ([source](https://github.com/yitom486/alhazen-core/commit/645b61273e2a5203e19a26c362215a2eb7df38ff)),
an independently versioned fork of [alhazen-core 0.9.2](https://github.com/alhazen-rs/alhazen-core).
Dawnsight maintains changes for subtitle extraction, raw ASS packets, on-demand Matroska fonts, audio tracks, DMA-BUF, NVDEC presentation, AVC/HEVC software decoding, indexed seeking and preroll output filtering.
This fork adds native AC-3, E-AC-3, Apple Lossless and DTS Core decoding (including legacy Core playback in DTS-HD packets), audio track and decoder fallback, and default audio device recovery.
The [Apache-2.0 license](LICENSE) and the
[upstream notice](licenses/alhazen-core-NOTICE.txt) accompany this distribution.
The current build configuration does not install or bundle mpv, FFmpeg or ffprobe.

The optional `experimental-truehd` build uses [truehd 0.9.0](https://crates.io/crates/truehd/0.9.0)
and [oamd 0.1.3](https://crates.io/crates/oamd/0.1.3) under Apache-2.0.
Both are copyright 2025–2026 Rainbaby. Their notices are included in
[alhazen-core-NOTICE.txt](licenses/alhazen-core-NOTICE.txt). The test fixtures
reuse two diagnostic access units from the truehd example, repackaged with
new container timestamps. Test fixtures are excluded from the application bundle.

Apple Lossless uses [alac 0.5.0](https://crates.io/crates/alac/0.5.0), copyright
2016 Edward Barnard, under the Apache-2.0 option of its dual license.

DTS Core uses [oxideav-dts 0.0.5](https://crates.io/crates/oxideav-dts/0.0.5).
It shares the following MIT terms and copyright with the AC-3 and E-AC-3
decoders [oxideav-ac3 0.0.15](https://crates.io/crates/oxideav-ac3/0.0.15)
and [oxideav-core 0.3.0](https://crates.io/crates/oxideav-core/0.3.0) under the MIT license.

> MIT License
>
> Copyright (c) 2026 Karpelès Lab Inc.
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

The native AVC and HEVC software decoders use the following Rust libraries.

- [rust_h264 0.6.1](https://crates.io/crates/rust_h264/0.6.1), copyright 2025 roticv,
  is used under the Apache-2.0 option of its dual license.
- [rusty_h265 1.0.0 and rusty_h265-accel 1.0.0](https://github.com/Remade-With-Rust/rusty_h265/tree/ca8c64df8a3d849bd10d75394ae3eb3778b2c23e)
  by Mata Network are distributed under Apache-2.0. The latter supplies CPU SIMD kernels.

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

## Native ASS display

The desktop subtitle renderer uses [subrs-core 0.2.1](https://github.com/sharriffajar/subrs)
under its Apache-2.0 option, along with the Apache-2.0 options for read-fonts, font-types,
skrifa, kurbo, polycool and unicode-bidi. Font attachments remain local to the open
media. The app does not distribute the viewer's fonts.

### harfrust-0.16.2/LICENSE

> The MIT License (MIT)
>
> Copyright (c) HarfBuzz developers
> Copyright (c) 2020 Yevhenii Reizner
>
> Permission is hereby granted, free of charge, to any person obtaining a copy
> of this software and associated documentation files (the "Software"), to deal
> in the Software without restriction, including without limitation the rights
> to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
> copies of the Software, and to permit persons to whom the Software is
> furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all
> copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
> IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
> FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
> AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
> LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
> OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
> SOFTWARE.

### harfrust-0.16.2/LICENSE-UNICODE

> UNICODE LICENSE V3
>
> COPYRIGHT AND PERMISSION NOTICE
>
> Copyright © 1991-2026 Unicode, Inc.
>
> NOTICE TO USER: Carefully read the following legal agreement. BY
> DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
> SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
> TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
> DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.
>
> Permission is hereby granted, free of charge, to any person obtaining a
> copy of data files and any associated documentation (the "Data Files") or
> software and any associated documentation (the "Software") to deal in the
> Data Files or Software without restriction, including without limitation
> the rights to use, copy, modify, merge, publish, distribute, and/or sell
> copies of the Data Files or Software, and to permit persons to whom the
> Data Files or Software are furnished to do so, provided that either (a)
> this copyright and permission notice appear with all copies of the Data
> Files or Software, or (b) this copyright and permission notice appear in
> associated Documentation.
>
> THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
> KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
> MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
> THIRD PARTY RIGHTS.
>
> IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
> BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
> OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
> WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
> ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
> FILES OR SOFTWARE.
>
> Except as contained in this notice, the name of a copyright holder shall
> not be used in advertising or otherwise to promote the sale, use or other
> dealings in these Data Files or Software without prior written
> authorization of the copyright holder.

### synstructure-0.14.0/LICENSE

> Copyright 2016 Nika Layzell
>
> Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:
>
> The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.
>
> THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Desktop dependencies and build tools

- [dirs-sys 0.5.0](https://crates.io/crates/dirs-sys/0.5.0) is used under
  the MIT option. Dawnsight's [local patch](vendor/dirs-sys/README.md)
  uses standard Rust equality for XDG directory lookups. The copyright
  and permission notice is bundled as `licenses/dirs-sys-MIT.txt`.
- [Dawnsight's private HTML adapter](crates/tauri-dom/README.md) is
  independent Apache-2.0 code. Its Cargo package name `dom_query` matches
  Tauri's dependency key. It uses [html5ever 0.38](https://crates.io/crates/html5ever/0.38.0)
  under the Apache-2.0 option to parse and serialize HTML.
- [DOMPurify 3.5.1](https://github.com/cure53/DOMPurify) is used under
  the Apache-2.0 option. The license accompanies this application.
- [JSZip 3.10.2](https://github.com/Stuk/jszip) is used under the MIT
  option. [Khroma 2.1.0](https://github.com/fabiospampinato/khroma)
  includes an MIT license in its package.
- [Tailwind CSS and @tailwindcss/oxide 4.3.3](https://github.com/tailwindlabs/tailwindcss)
  are MIT-licensed build tools. The build also uses [caniuse-lite](https://github.com/browserslist/caniuse-lite),
  based on [Can I use](https://caniuse.com/) browser data by Alexis Deveria
  and contributors, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).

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

## Turnforge 0.1.8, ACP Client 0.1.3, Agentpools 0.2.0, Montree Chat 0.7.0 and GenUI 0.1.9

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

## JSZip 3.10.2 (MIT)

Copyright (c) 2009-2016 Stuart Knightley, David Duponchel, Franz Buchinger, António Afonso

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.

## Khroma 2.1.0

The MIT License (MIT)

Copyright (c) 2019-present Fabio Spampinato, Andrew Maney

Permission is hereby granted, free of charge, to any person obtaining a
copy of this software and associated documentation files (the "Software"),
to deal in the Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, sublicense,
and/or sell copies of the Software, and to permit persons to whom the
Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.

## Tailwind CSS and @tailwindcss/oxide 4.3.3

MIT License

Copyright (c) Tailwind Labs, Inc.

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
