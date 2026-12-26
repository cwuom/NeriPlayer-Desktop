[English](#english) | [中文](#中文)

# neri-neural

## 中文

设备端推理：卡拉 OK 的实时人声分离，以及按歌声给歌词补逐字时间。算法和模型与 Android 版相同，频谱前后处理、CTC 对齐这些 C++ 是两端共用的一份（`vendor/NeriPlayer-Core/native`，这里的 `native/` 只有给 Rust 用的接口），调度、内存和文件由这个 crate 负责。

| 模块 | 职责 |
| --- | --- |
| `runtime` / `native` | 第一次用到时才加载 `neri_neural` 动态库，并封装它的 C ABI |
| `assets` | 模型清单（固定 SHA-256）、下载、断点续传、从文件导入、删除 |
| `karaoke` | 解码线程送来的音频 → 推理线程 → 输出回调里的混音；按实测速度调整线程数和重叠 |
| `align` | 歌词分词与规划、整首歌的声学后验、CTC 对齐、可信度判断和结果缓存 |
| `priority` | 把推理线程降到低于播放线程的优先级 |

推理运行库是裁剪过的 ExecuTorch + XNNPACK，只含这几个模型用到的算子，由 `scripts/neural/build-runtime.sh` 编译，和 FFmpeg 一样随安装包分发。没有运行库时 `runtime::is_bundled()` 为假，界面会隐藏入口，其他功能不受影响。

实时回调里不加锁、不分配内存。两个功能都没开时不加载运行库；卡拉 OK 空闲 45 秒或关闭 5 秒后释放模型。

模型在应用内按需下载，也可以从文件导入，来自 [NeriPlayer](https://github.com/cwuom/NeriPlayer) 的 Release：`vocal-separation-v4`（`nvs-m-v1.pte` 标准、`nvs-p-v5.pte` 极致，默认）和 `lyric-alignment-v3`（两个声学模型加一份发音表）。文件名、大小和 SHA-256 只在 `src/assets.rs` 里维护。

### 构建运行库

```bash
# linux-x86_64、macos-aarch64、macos-x86_64，或在 Linux 上用 llvm-mingw 交叉编译 windows-x86_64；需要 git、cmake、ninja
bash scripts/neural/build-runtime.sh macos-aarch64
```

产物在 `.cache/neural-build/<目标>/`，开发时会自动找到；也可以取 `neural.yml` 工作流的 `neural-<目标>` artifact 放进去。`NERI_NEURAL_DIR` 可以指定别的目录。打包见 [CONTRIBUTING](../../../CONTRIBUTING.md)。

### 测试

在 `src-tauri/` 下：

```bash
cargo test -p neri-neural
# 用真模型核对运行库的计算结果
node ../scripts/neural/fetch-models.mjs ../.cache/neural-models
NERI_NEURAL_DIR=$PWD/../.cache/neural-build/<目标> NERI_NEURAL_MODELS=$PWD/../.cache/neural-models \
  cargo test -p neri-neural --test real_models -- --ignored
```

`examples/offline.rs` 用真模型离线处理一首歌，参数见文件开头。

## English

On-device inference: real-time vocal separation for karaoke, and word timing for lyrics derived from the singing. The algorithms and models are the same as in the Android app. The C++ for spectral pre/post-processing and CTC alignment is shared by both (`vendor/NeriPlayer-Core/native`; `native/` here only has the interface for Rust); scheduling, memory and files live in this crate.

| Module | Responsibility |
| --- | --- |
| `runtime` / `native` | Loads the `neri_neural` shared library on first use and wraps its C ABI |
| `assets` | Model manifest (pinned SHA-256), download, resume, import from files, removal |
| `karaoke` | Audio from the decode thread → inference thread → mixing in the output callback; adapts threads and overlap to the measured speed |
| `align` | Lyric tokenisation and planning, acoustic posteriors for the whole song, CTC alignment, confidence checks and the result cache |
| `priority` | Runs inference threads below the playback threads |

The runtime is a trimmed ExecuTorch + XNNPACK that only contains the operators these models use. `scripts/neural/build-runtime.sh` builds it, and it ships with the app like FFmpeg does. Without it, `runtime::is_bundled()` is false, the UI hides its entry points, and everything else works as before.

The real-time callback takes no locks and allocates nothing. The runtime is not loaded while both features are off, and karaoke releases its model after 45 idle seconds or 5 seconds after being turned off.

Models are downloaded on demand in the app, or imported from files. They come from the [NeriPlayer](https://github.com/cwuom/NeriPlayer) Releases `vocal-separation-v4` (`nvs-m-v1.pte` standard, `nvs-p-v5.pte` ultra, the default) and `lyric-alignment-v3` (two acoustic models and a pronunciation table). File names, sizes and SHA-256 values are kept only in `src/assets.rs`.

### Building the runtime

```bash
# linux-x86_64, macos-aarch64, macos-x86_64, or windows-x86_64 cross-compiled on Linux with llvm-mingw; needs git, cmake and ninja
bash scripts/neural/build-runtime.sh macos-aarch64
```

The result goes to `.cache/neural-build/<target>/`, where development builds find it. You can also place the `neural-<target>` artifact of the `neural.yml` workflow there. `NERI_NEURAL_DIR` points to a different directory. For packaging see [CONTRIBUTING](../../../CONTRIBUTING_EN.md).

### Tests

In `src-tauri/`:

```bash
cargo test -p neri-neural
# check what the runtime computes, with the real models
node ../scripts/neural/fetch-models.mjs ../.cache/neural-models
NERI_NEURAL_DIR=$PWD/../.cache/neural-build/<target> NERI_NEURAL_MODELS=$PWD/../.cache/neural-models \
  cargo test -p neri-neural --test real_models -- --ignored
```

`examples/offline.rs` processes a whole song offline with the real models; its arguments are listed at the top of the file.
