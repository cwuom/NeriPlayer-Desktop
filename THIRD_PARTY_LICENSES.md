[English](#english) | [中文](#中文)

# 第三方许可引用 / Third-Party License References

## 中文

NeriPlayer Desktop 按根目录的 [GPL-3.0-or-later 许可证](LICENSE) 发布；2026-10-07 之前按 MIT 发布的代码保留
[原声明](LICENSES/MIT.txt)。

本文记录直接引入、改编或随应用分发的源码与资源，不是 Cargo / npm 依赖、字体和其他素材的完整清单。
这些组件遵循各自的版权和许可证声明，以组件自带的声明为准。完整依赖可在 `src-tauri/` 下用 `cargo metadata`、
在仓库根目录用 `pnpm licenses list` 查看。

### 源码与子模块

- [NeriPlayer Android](https://github.com/cwuom/NeriPlayer) 的 DSP 核心
  - 位置：[`src-tauri/crates/neri-playback/native/dsp/`](src-tauri/crates/neri-playback/native/dsp/README.md)
  - 引用：均衡、音色、空间与动态处理的 C++ 实现，来源提交与桌面扩展见该目录 README
  - 许可：GPL-3.0，见目录内 [LICENSE](src-tauri/crates/neri-playback/native/dsp/LICENSE)；不采用上游 USB 路径的替代授权
- [FFmpeg](https://ffmpeg.org/) 公共头文件与共享库
  - 位置：[`src-tauri/crates/neri-playback/native/ffmpeg/include/`](src-tauri/crates/neri-playback/native/ffmpeg/README.md)（头文件）；共享库只随安装包分发
  - 许可：LGPL-2.1-or-later，以每个头文件的声明为准；共享库未启用 GPL / nonfree 组件，Release 附对应源码与构建脚本
- [ExecuTorch](https://github.com/pytorch/executorch) 核心与 [XNNPACK](https://github.com/google/XNNPACK) 后端
  - 位置：源码由 [`scripts/neural/build-runtime.sh`](scripts/neural/build-runtime.sh) 按固定提交下载，不进仓库；编译出的推理运行库只随安装包分发
  - 许可：BSD-3-Clause；一并编入的 cpuinfo、pthreadpool、FXdiv、FP16、FlatBuffers（Apple Silicon 版另含 KleidiAI，Windows 版另含 MinGW-w64 运行库与 winpthreads）的许可证全文在安装包的 `neural/LICENSE.txt`
- [NeriPlayer Android](https://github.com/cwuom/NeriPlayer) 的人声分离与歌词对齐
  - 位置：[`src-tauri/crates/neri-neural/native/`](src-tauri/crates/neri-neural/README.md)；模型在应用内按需从上游 Release 下载，不随安装包分发
  - 许可：GPL-3.0
- [NeriPlayer Android](https://github.com/cwuom/NeriPlayer) 的模组运行库、自带模组与示例
  - 位置：[`src-tauri/crates/neri-mod/`](src-tauri/crates/neri-mod/README.md) 的 `assets/` 与 `testdata/`
  - 许可：GPL-3.0
- [yt-dlp/ejs](https://github.com/yt-dlp/ejs) 生成的 challenge 求解脚本
  - 位置：[`src-tauri/crates/neri-platform/src/api/youtube/assets/`](src-tauri/crates/neri-platform/src/api/youtube/assets/README.md)
  - 许可：Unlicense；捆绑的 Meriyah 为 ISC，Astring 为 MIT，以文件头部声明为准
- [applemusic-like-lyrics (AMLL)](https://github.com/cwuom/applemusic-like-lyrics)
  - 位置：Git 子模块 `vendor/applemusic-like-lyrics`，构建时打包进前端产物
  - 许可：AGPL-3.0，见子模块内 `LICENSE`

### 字体

| 字体 | 位置 | 许可 |
| --- | --- | --- |
| Inter | `public/fonts/Inter-Variable.woff2` | SIL Open Font License 1.1 |
| Material Symbols Rounded | `public/fonts/MaterialSymbolsRounded.woff2` | Apache-2.0 |
| MiSans | `public/fonts/MiSans-*.woff2`、`public/fonts/misans-normal/` | 小米 MiSans 字体知识产权许可协议，以官方协议为准 |
| Fraunces、Geist Mono、Caveat | npm 包 `@fontsource-variable/*` | SIL Open Font License 1.1 |

## English

NeriPlayer Desktop is released under the repository-root [GPL-3.0-or-later license](LICENSE); code released under
MIT before 2026-10-07 keeps its [original notice](LICENSES/MIT.txt).

This document records sources and assets that are directly included, adapted, or shipped with the app. It is not a
complete inventory of Cargo / npm dependencies, fonts, or other assets. Each component keeps its own copyright and
license notices, and the notices shipped with the component prevail. Use `cargo metadata` in `src-tauri/` and
`pnpm licenses list` at the repository root for the full dependency list.

### Sources and submodules

- DSP core from [NeriPlayer Android](https://github.com/cwuom/NeriPlayer)
  - Location: [`src-tauri/crates/neri-playback/native/dsp/`](src-tauri/crates/neri-playback/native/dsp/README.md)
  - Use: C++ equalizer, tone, spatial, and dynamics processing; the source commit and desktop extensions are listed in that README
  - License: GPL-3.0, see the directory's [LICENSE](src-tauri/crates/neri-playback/native/dsp/LICENSE); the upstream USB-path alternative grant does not apply
- [FFmpeg](https://ffmpeg.org/) public headers and shared libraries
  - Location: [`src-tauri/crates/neri-playback/native/ffmpeg/include/`](src-tauri/crates/neri-playback/native/ffmpeg/README.md) (headers); the shared libraries ship only in installers
  - License: LGPL-2.1-or-later per each header's notice; the shared libraries are built without GPL / nonfree components, and Releases attach the corresponding sources and build scripts
- [ExecuTorch](https://github.com/pytorch/executorch) core with the [XNNPACK](https://github.com/google/XNNPACK) backend
  - Location: sources are downloaded at pinned commits by [`scripts/neural/build-runtime.sh`](scripts/neural/build-runtime.sh) and are not in this repository; the compiled inference runtime ships only in installers
  - License: BSD-3-Clause; the full license texts of cpuinfo, pthreadpool, FXdiv, FP16, and FlatBuffers (plus KleidiAI on Apple Silicon, and the MinGW-w64 runtime and winpthreads on Windows) are in `neural/LICENSE.txt` of the installed app
- Vocal separation and lyric alignment from [NeriPlayer Android](https://github.com/cwuom/NeriPlayer)
  - Location: [`src-tauri/crates/neri-neural/native/`](src-tauri/crates/neri-neural/README.md); the models are downloaded on demand from the upstream Releases and do not ship in installers
  - License: GPL-3.0
- Mod runtime scripts, bundled mods, and examples from [NeriPlayer Android](https://github.com/cwuom/NeriPlayer)
  - Location: `assets/` and `testdata/` in [`src-tauri/crates/neri-mod/`](src-tauri/crates/neri-mod/README.md)
  - License: GPL-3.0
- Challenge solver scripts generated by [yt-dlp/ejs](https://github.com/yt-dlp/ejs)
  - Location: [`src-tauri/crates/neri-platform/src/api/youtube/assets/`](src-tauri/crates/neri-platform/src/api/youtube/assets/README.md)
  - License: Unlicense; the bundled Meriyah is ISC and Astring is MIT, as stated in the file headers
- [applemusic-like-lyrics (AMLL)](https://github.com/cwuom/applemusic-like-lyrics)
  - Location: Git submodule `vendor/applemusic-like-lyrics`, bundled into the frontend build
  - License: AGPL-3.0, see `LICENSE` inside the submodule

### Fonts

| Font | Location | License |
| --- | --- | --- |
| Inter | `public/fonts/Inter-Variable.woff2` | SIL Open Font License 1.1 |
| Material Symbols Rounded | `public/fonts/MaterialSymbolsRounded.woff2` | Apache-2.0 |
| MiSans | `public/fonts/MiSans-*.woff2`, `public/fonts/misans-normal/` | Xiaomi MiSans font license; the official agreement prevails |
| Fraunces, Geist Mono, Caveat | npm packages `@fontsource-variable/*` | SIL Open Font License 1.1 |
