#!/usr/bin/env bash
# 检查 AppImage 里的托盘库是否齐全（#129）：AppIndicator 必须在包内，它依赖的 libdbusmenu、
# libayatana-indicator 等也必须从包内解析，才会与包里自带的 GLib 配套。
# 用法：check-appimage-tray.sh <AppImage 文件或解包后的 squashfs-root 目录>
set -euo pipefail

if (( $# != 1 )); then
  echo "usage: $0 <AppImage|squashfs-root>" >&2
  exit 2
fi
command -v ldd >/dev/null || { echo "ldd not found" >&2; exit 2; }

input="$1"
cleanup=""
if [[ -d "$input" ]]; then
  root="$(realpath "$input")"
else
  [[ -f "$input" ]] || { echo "not found: $input" >&2; exit 2; }
  app_image="$(realpath "$input")"
  chmod +x "$app_image"
  cleanup="$(mktemp -d)"
  trap 'rm -rf "$cleanup"' EXIT
  (cd "$cleanup" && "$app_image" --appimage-extract >/dev/null)
  root="$cleanup/squashfs-root"
fi

library_dir="$root/usr/lib"
indicator=""
# 与 libappindicator-sys 的尝试顺序一致
for name in libayatana-appindicator3.so.1 libappindicator3.so.1; do
  if [[ -e "$library_dir/$name" ]]; then
    indicator="$library_dir/$name"
    break
  fi
done
if [[ -z "$indicator" ]]; then
  echo "::error title=AppImage tray library missing::no AppIndicator library in usr/lib; pass --config .cache/linux/tauri.appimage.json (scripts/linux/appimage-config.mjs) to tauri build" >&2
  exit 1
fi
echo "tray library: ${indicator#"$root"/}"

# 只用包内目录解析，看包里这份 AppIndicator 实际会加载哪些库
resolved="$(LD_LIBRARY_PATH="$library_dir" ldd "$indicator")"
failed=0
while read -r name _ path _; do
  [[ -n "$name" && "$name" == *.so* ]] || continue
  case "$path" in
    "not")
      echo "  FAIL    $name not found" >&2
      failed=1
      ;;
    "$root"/*)
      echo "  bundled $name"
      ;;
    *)
      # 托盘这一套与 GLib 绑在一起，必须来自包内；其余（libc、X11 等）按 AppImage 惯例用系统的
      if [[ "$name" =~ ^lib(dbusmenu|ayatana|indicator|appindicator) ]]; then
        echo "  FAIL    $name resolves to the host ($path)" >&2
        failed=1
      else
        echo "  host    $name"
      fi
      ;;
  esac
done <<< "$resolved"

if (( failed )); then
  echo "::error title=AppImage tray dependencies incomplete::AppIndicator dependencies are missing from the AppImage or resolve to the host" >&2
  exit 1
fi
echo "AppImage tray libraries: OK"
