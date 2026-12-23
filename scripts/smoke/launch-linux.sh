#!/usr/bin/env bash
# 在干净的 Ubuntu 容器里装上 deb 并启动一次，再启动一次 AppImage。
# deb 只靠它自己声明的依赖安装：少写了一个，用户装完就打不开。用法：CI=true launch-linux.sh <deb> <AppImage>
set -euo pipefail

if (( $# != 2 )); then
  echo "usage: $0 <deb> <AppImage>" >&2
  exit 2
fi
script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
deb="$(realpath "$1")"
app_image="$(realpath "$2")"

sudo_cmd=()
[[ "$(id -u)" -eq 0 ]] || sudo_cmd=(sudo)
export DEBIAN_FRONTEND=noninteractive
"${sudo_cmd[@]}" apt-get install -y --no-install-recommends xvfb xauth dbus "$deb"

package="$(dpkg-deb -f "$deb" Package)"
executable="$(dpkg -L "$package" | grep -m 1 '^/usr/bin/' || true)"
[[ -n "$executable" ]] || { echo "::error::$package installs nothing into /usr/bin" >&2; exit 1; }

# 新系统上 /lib 就是 /usr/lib，dpkg 只登记其中一种写法；一次查两个，有一个查不到就算失败，所以逐个查
owning_package() {
  local path result
  for path in "$1" "$(realpath "$1")"; do
    if result="$(dpkg -S "$path" 2>/dev/null)"; then
      cut -d: -f1 <<<"${result%%$'\n'*}"
      return
    fi
  done
}

# 装的时候会自动带上声明过的依赖，但构建用的容器里本来就有整套开发包，漏写一个也能启动。
# 所以逐个查包里的程序要用的动态库：不是自带的，就得来自声明过的依赖（含间接依赖）
check_declared_dependencies() {
  local files libraries declared needed library path owner missing=0
  # 先整份取出来再查：pipefail 下，后面的命令提前退出会让还在输出的前一个命令也算失败
  files="$(dpkg -L "$package")"
  libraries="$(ldconfig -p)"
  declared="$(apt-cache depends --recurse --no-recommends --no-suggests --no-conflicts --no-breaks \
    --no-replaces --no-enhances "$package" | sed -nE 's/^ *\|?(Pre)?Depends: <?([^>]+)>?$/\2/p' | sort -u)"
  needed="$(while read -r file; do
    [[ -f "$file" && ! -L "$file" ]] && objdump -p "$file" 2>/dev/null
  done <<<"$files" | awk '$1 == "NEEDED" { print $2 }' | sort -u || true)"
  [[ -n "$needed" ]] || { echo "::error::no shared library is needed by $package, the check itself is broken" >&2; return 1; }
  for library in $needed; do
    grep -q "/$library\$" <<<"$files" && continue
    path="$(awk -v name="$library" '$1 == name { print $NF; exit }' <<<"$libraries")"
    owner=""
    [[ -z "$path" ]] || owner="$(owning_package "$path")"
    if [[ -z "$owner" ]] || ! grep -qxF "$owner" <<<"$declared"; then
      echo "::error title=Undeclared dependency::$library (${owner:-no package}) is not covered by the dependencies of $package" >&2
      missing=1
    fi
  done
  return "$missing"
}
check_declared_dependencies

launch() {
  echo "launching $1"
  xvfb-run -a -s '-screen 0 1280x800x24' dbus-run-session -- node "$script_dir/launch-app.mjs" "$1"
}
launch "$executable"
chmod +x "$app_image"
# 容器里没有 FUSE
APPIMAGE_EXTRACT_AND_RUN=1 launch "$app_image"
