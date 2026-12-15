// 生成 AppImage 专用的 Tauri 配置，出包时用 `tauri build --config <文件>` 合并
//
// 用法：node scripts/linux/appimage-config.mjs [Rust target] [输出文件]
//   Rust target：默认 x86_64-unknown-linux-gnu
//   输出文件：默认 .cache/linux/tauri.appimage.json
//
// 为什么需要（#129）：托盘图标靠 libappindicator-sys 在运行时 dlopen AppIndicator 库，Tauri 2.12 的
// AppImage 打包不会把它带进去，于是运行时只能打开系统里的那份。系统的 AppIndicator 与它依赖的
// libdbusmenu 是用系统 GLib 编的，AppImage 却自带构建机（Ubuntu 22.04）的 GLib 2.72：在 GLib ≥ 2.80
// 的发行版上缺 g_once_init_leave_pointer 等符号，打不开托盘（以前直接 panic，#130 之后退回无托盘）。
// 把构建机上的 AppIndicator 放进 AppDir 的 usr/lib，linuxdeploy 会接着部署它依赖的 libdbusmenu、
// libayatana-indicator 等库，整套都与自带的 GLib 配套；dlopen 经主程序的 RUNPATH 先找到包里的这份。
//
// 不写进 tauri.conf.json：库的位置随发行版和架构变化，写死路径会让其他发行版上的本地打包直接失败。
import { existsSync, mkdirSync, writeFileSync } from 'node:fs'
import { dirname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

/** 与 libappindicator-sys 的尝试顺序一致：优先 Ayatana，Ubuntu 22.04 上两者都能装 */
export const APPINDICATOR_LIBRARIES = ['libayatana-appindicator3.so.1', 'libappindicator3.so.1']

const MULTIARCH = {
  'x86_64-unknown-linux-gnu': 'x86_64-linux-gnu',
  'aarch64-unknown-linux-gnu': 'aarch64-linux-gnu',
  'i686-unknown-linux-gnu': 'i386-linux-gnu',
  'armv7-unknown-linux-gnueabihf': 'arm-linux-gnueabihf',
}

/** 按 Debian 系、Fedora 系、Arch 系的顺序列出可能放库的目录 */
export function librarySearchDirs(target, root = '/') {
  const multiarch = MULTIARCH[target]
  if (!multiarch) throw new Error(`unsupported Linux target: ${target}`)
  return [`usr/lib/${multiarch}`, 'usr/lib64', 'usr/lib'].map(dir => join(root, dir))
}

/** 找到第一个存在的 AppIndicator 库，返回 { name, path }；都没有时返回 null */
export function findAppIndicator(target, root = '/', exists = existsSync) {
  for (const name of APPINDICATOR_LIBRARIES) {
    for (const dir of librarySearchDirs(target, root)) {
      const path = join(dir, name)
      if (exists(path)) return { name, path }
    }
  }
  return null
}

/** AppImage 的附加文件：键是 AppDir 里的位置，值是构建机上的源文件（符号链接会被跟随复制） */
export function appImageConfig(library) {
  return {
    bundle: {
      linux: {
        appimage: {
          files: { [`usr/lib/${library.name}`]: library.path },
        },
      },
    },
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [target = 'x86_64-unknown-linux-gnu', output = '.cache/linux/tauri.appimage.json'] = process.argv.slice(2)
  const library = findAppIndicator(target)
  if (!library) {
    console.error(
      `no AppIndicator library found for ${target} (looked for ${APPINDICATOR_LIBRARIES.join(', ')} in `
      + `${librarySearchDirs(target).join(', ')}); install libayatana-appindicator3-dev, see `
      + 'scripts/linux/install-build-deps.sh',
    )
    process.exit(1)
  }
  mkdirSync(dirname(resolve(output)), { recursive: true })
  writeFileSync(output, `${JSON.stringify(appImageConfig(library), null, 2)}\n`)
  console.log(`AppImage will bundle ${library.path} as usr/lib/${library.name} -> ${output}`)
}
