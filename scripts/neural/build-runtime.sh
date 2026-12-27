#!/usr/bin/env bash
# 构建卡拉 OK 与逐字歌词用的推理运行库 neri_neural：ExecuTorch 核心 + XNNPACK，一个只导出 C 接口的共享库
#
# 用法：scripts/neural/build-runtime.sh <target> [输出目录]
#   target：linux-x86_64、windows-x86_64、macos-aarch64、macos-x86_64
#   输出：<输出目录>/<target>/ 下的动态库、LICENSE.txt 与 BUILDINFO.txt，默认输出目录 .cache/neural-build
#
# 需要 git、cmake ≥ 3.22、ninja、python3 和 C++17 编译器；windows-x86_64 用 llvm-mingw 在 Linux 或 macOS 上交叉编译
# （XNNPACK 在 MSVC 下会关掉一部分内核）。
#
# 环境变量：
#   CROSS_PREFIX     windows-x86_64 的工具链前缀，默认 x86_64-w64-mingw32-
#   NEURAL_WORK_DIR  源码与中间产物目录，默认 <输出目录>/work
#   JOBS             并行编译数
set -euo pipefail

# renovate: datasource=github-releases depName=pytorch/executorch extractVersion=^v(?<version>.+)$
readonly EXECUTORCH_VERSION=1.5.1
# 子模块的版本由这个提交里的记录决定，不需要另外写
readonly EXECUTORCH_COMMIT=3b60683923245cf472b7323426920e15623ba361
readonly EXECUTORCH_URL=https://github.com/pytorch/executorch.git
readonly SUBMODULES=(
  backends/xnnpack/third-party/FP16
  backends/xnnpack/third-party/FXdiv
  backends/xnnpack/third-party/XNNPACK
  backends/xnnpack/third-party/cpuinfo
  backends/xnnpack/third-party/pthreadpool
  third-party/flatbuffers
)

target="${1:?usage: build-runtime.sh <target> [output-dir]}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
output_root="$(mkdir -p "${2:-$root/.cache/neural-build}" && cd "${2:-$root/.cache/neural-build}" && pwd)"
work="${NEURAL_WORK_DIR:-$output_root/work}"
mkdir -p "$work"
work="$(cd "$work" && pwd)"
jobs="${JOBS:-$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)}"
project="$root/src-tauri/crates/neri-neural/native/runtime"

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

cmake_flags=(-G Ninja -DCMAKE_BUILD_TYPE=Release)
case "$target" in
  linux-x86_64)
    library=libneri_neural.so
    if [[ "$(uname -m)" != x86_64 ]]; then
      echo "linux-x86_64 has to be built on an x86_64 machine" >&2
      exit 2
    fi
    ;;
  windows-x86_64)
    library=neri_neural.dll
    cross_prefix="${CROSS_PREFIX:-x86_64-w64-mingw32-}"
    toolchain="$(cd "$(dirname "$(command -v "${cross_prefix}clang")")/.." && pwd)"
    mingw_licenses="$toolchain/x86_64-w64-mingw32/share/mingw32"
    cmake_flags+=(
      -DCMAKE_SYSTEM_NAME=Windows -DCMAKE_SYSTEM_PROCESSOR=AMD64
      -DCMAKE_C_COMPILER="${cross_prefix}clang" -DCMAKE_CXX_COMPILER="${cross_prefix}clang++"
      -DCMAKE_ASM_COMPILER="${cross_prefix}clang"
    )
    ;;
  macos-aarch64 | macos-x86_64)
    library=libneri_neural.dylib
    arch="${target#macos-}"
    [[ "$arch" == aarch64 ]] && arch=arm64
    if [[ "$arch" == arm64 ]]; then default_minimum=11.0; else default_minimum=10.15; fi
    cmake_flags+=(
      -DCMAKE_OSX_ARCHITECTURES="$arch"
      -DCMAKE_OSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-$default_minimum}"
    )
    # 指定系统名后 CMake 才按交叉编译处理；XNNPACK 与 cpuinfo 都从这里判断要编哪些内核
    if [[ "$(uname -m)" != "$arch" ]]; then
      cmake_flags+=(-DCMAKE_SYSTEM_NAME=Darwin -DCMAKE_SYSTEM_PROCESSOR="$arch")
    fi
    ;;
  *)
    echo "unknown target: $target" >&2
    exit 2
    ;;
esac

# ExecuTorch 的头文件按 <executorch/...> 引用，检出目录必须叫这个名字
source_dir="$work/source/executorch"
if [[ "$(git -C "$source_dir" rev-parse HEAD 2>/dev/null || true)" != "$EXECUTORCH_COMMIT" ]]; then
  rm -rf "$source_dir"
  mkdir -p "$source_dir"
  git -C "$source_dir" init -q
  git -C "$source_dir" remote add origin "$EXECUTORCH_URL"
  git -C "$source_dir" fetch -q --depth 1 origin "$EXECUTORCH_COMMIT"
  git -C "$source_dir" checkout -q --detach FETCH_HEAD
fi
git -C "$source_dir" submodule update -q --init --depth 1 --jobs 4 -- "${SUBMODULES[@]}"

# 编译日志、断言里会带源码路径，换成相对的，产物不带出编译机的目录
prefix_map="-ffile-prefix-map=$source_dir=executorch -ffile-prefix-map=$work=build -ffile-prefix-map=$project=neri"
cmake_flags+=(-DCMAKE_C_FLAGS="$prefix_map" -DCMAKE_CXX_FLAGS="$prefix_map" -DCMAKE_ASM_FLAGS="$prefix_map")

# 模型文件的 FlatBuffers 结构由宿主机上的 flatc 生成，与目标平台无关
flatc_build="$work/flatc-$(uname -s)-$(uname -m)"
cmake -S "$source_dir/third-party/flatbuffers" -B "$flatc_build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
  -DFLATBUFFERS_BUILD_TESTS=OFF -DFLATBUFFERS_BUILD_FLATLIB=OFF -DFLATBUFFERS_BUILD_FLATHASH=OFF \
  -DFLATBUFFERS_INSTALL=OFF > /dev/null
cmake --build "$flatc_build" --target flatc -j "$jobs" > /dev/null
schema="$work/schema-$target"
rm -rf "$schema"
mkdir -p "$schema/executorch/schema" "$schema/executorch/backends/xnnpack/serialization"
"$flatc_build/flatc" --cpp --cpp-std c++11 --gen-mutable --scoped-enums \
  -o "$schema/executorch/schema" "$source_dir/schema/program.fbs" "$source_dir/schema/scalar_type.fbs"
"$flatc_build/flatc" --cpp --cpp-std c++11 --scoped-enums \
  -o "$schema/executorch/backends/xnnpack/serialization" \
  "$source_dir/backends/xnnpack/serialization/runtime_schema.fbs"
mv "$schema/executorch/backends/xnnpack/serialization/runtime_schema_generated.h" \
  "$schema/executorch/backends/xnnpack/serialization/schema_generated.h"

build="$work/build-$target"
rm -rf "$build"
cmake -S "$project" -B "$build" "${cmake_flags[@]}" \
  -DEXECUTORCH_PARENT="$work/source" -DNERI_SCHEMA_DIR="$schema"
cmake --build "$build" --target neri_neural -j "$jobs"

destination="$output_root/$target"
rm -rf "$destination"
mkdir -p "$destination"
cp "$build/$library" "$destination/$library"
case "$target" in
  macos-*)
    strip -x "$destination/$library"
    # strip 会破坏链接时自动打上的签名，Apple Silicon 上没有有效签名的代码加载不了
    codesign --force --sign - "$destination/$library"
    ;;
  windows-*) "${cross_prefix}strip" --strip-unneeded "$destination/$library" ;;
  *) strip --strip-unneeded "$destination/$library" ;;
esac

third_party="$source_dir/backends/xnnpack/third-party"
licenses=(
  "ExecuTorch|$source_dir/LICENSE"
  "XNNPACK|$third_party/XNNPACK/LICENSE"
  "cpuinfo|$third_party/cpuinfo/LICENSE"
  "pthreadpool|$third_party/pthreadpool/LICENSE"
  "FXdiv|$third_party/FXdiv/LICENSE"
  "FP16|$third_party/FP16/LICENSE"
  "FlatBuffers|$source_dir/third-party/flatbuffers/LICENSE"
)
# 只有 Arm 上才会用到，由 XNNPACK 的 CMake 按固定校验值下载
if [[ -d "$build/kleidiai-source" ]]; then
  licenses+=("KleidiAI|$build/kleidiai-source/LICENSES/Apache-2.0.txt")
fi
# 静态链接的工具链运行库
if [[ "$target" == windows-* ]]; then
  licenses+=(
    "MinGW-w64 runtime|$mingw_licenses/COPYING.MinGW-w64-runtime.txt"
    "winpthreads|$mingw_licenses/COPYING.winpthreads.txt"
  )
fi
{
  echo "neri_neural links the following components statically."
  for entry in "${licenses[@]}"; do
    printf '\n==== %s ====\n\n' "${entry%%|*}"
    cat "${entry#*|}"
  done
} > "$destination/LICENSE.txt"

{
  echo "neri_neural for NeriPlayer ($target)"
  echo "ExecuTorch ${EXECUTORCH_VERSION}: $EXECUTORCH_URL"
  echo "commit: $EXECUTORCH_COMMIT"
  for submodule in "${SUBMODULES[@]}"; do
    echo "  $(git -C "$source_dir" rev-parse "HEAD:$submodule")  $(basename "$submodule")"
  done
  echo "libraries:"
  echo "  $(sha256 "$destination/$library")  $library  $(wc -c < "$destination/$library" | tr -d ' ') bytes"
} > "$destination/BUILDINFO.txt"
cat "$destination/BUILDINFO.txt"
