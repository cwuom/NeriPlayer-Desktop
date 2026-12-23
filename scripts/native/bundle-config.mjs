// 生成随包分发动态库（FFmpeg、推理运行库）的 Tauri 配置，出安装包时用 `tauri build --config <文件>` 合并
//
// 用法：node scripts/native/bundle-config.mjs <target> [组件...]
//   target：linux-x86_64、windows-x86_64、macos-aarch64、macos-x86_64
//   组件：ffmpeg、neural，默认两个都要；只写其中一个就只打包它
//   输出：.cache/native-bundle/<target>.json
//
// 动态库按各自 BUILDINFO.txt 的清单逐个核对存在与 SHA-256；Windows、Linux 作为资源放进
// 资源目录的 <组件>/，macOS 放进 Frameworks（签名应用时一并签名）。
// 几个组件写进同一份配置：Tauri 合并多份 --config 时数组整个替换，分开写会丢掉前一份的 frameworks。
// 不写进 tauri.conf.json：那里的资源每次 cargo build 都会检查，没编这些库的开发环境就编不过了。
import { createHash } from 'node:crypto'
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

export const NATIVE_TARGETS = ['linux-x86_64', 'windows-x86_64', 'macos-aarch64', 'macos-x86_64']

/** 组件名就是资源目录里的文件夹名；值是构建脚本的输出目录 */
export const NATIVE_COMPONENTS = { ffmpeg: '.cache/ffmpeg-build', neural: '.cache/neural-build' }

/** 读 BUILDINFO.txt 里的库清单：每行「sha256  文件名  字节数 bytes」 */
export function bundledLibraries(buildInfo) {
  const lines = buildInfo.split(/\r?\n/)
  const start = lines.indexOf('libraries:')
  if (start < 0) return []
  return lines.slice(start + 1)
    .map(line => line.trim().match(/^([0-9a-f]{64})\s+(\S+)\s+\d+ bytes$/))
    .filter(Boolean)
    .map(([, sha256, file]) => ({ sha256, file }))
}

function verifiedLibraries(directory) {
  const buildInfoPath = join(directory, 'BUILDINFO.txt')
  const libraries = bundledLibraries(readFileSync(buildInfoPath, 'utf8'))
  if (libraries.length === 0) throw new Error(`${buildInfoPath} lists no libraries`)
  for (const { sha256, file } of libraries) {
    const actual = createHash('sha256').update(readFileSync(join(directory, file))).digest('hex')
    if (actual !== sha256) throw new Error(`${file} does not match BUILDINFO.txt (sha256 ${actual})`)
  }
  return libraries.map(({ file }) => file)
}

/** `components`：组件名 → 构建脚本的输出目录 */
export function nativeBundleConfig(target, components) {
  if (!NATIVE_TARGETS.includes(target)) throw new Error(`unknown target: ${target}`)
  const resources = {}
  const frameworks = []
  for (const [component, buildRoot] of Object.entries(components)) {
    const directory = resolve(buildRoot, target)
    const libraries = verifiedLibraries(directory)
    for (const file of ['LICENSE.txt', 'BUILDINFO.txt']) resources[join(directory, file)] = `${component}/${file}`
    if (target.startsWith('macos-')) frameworks.push(...libraries.map(file => join(directory, file)))
    else for (const file of libraries) resources[join(directory, file)] = `${component}/${file}`
  }
  return { bundle: frameworks.length ? { resources, macOS: { frameworks } } : { resources } }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const [target, ...names] = process.argv.slice(2)
  const wanted = names.length ? names : Object.keys(NATIVE_COMPONENTS)
  const unknown = wanted.filter(name => !(name in NATIVE_COMPONENTS))
  if (!target || unknown.length) {
    console.error('usage: node scripts/native/bundle-config.mjs <target> [ffmpeg] [neural]')
    process.exit(2)
  }
  const components = Object.fromEntries(wanted.map(name => [name, NATIVE_COMPONENTS[name]]))
  const destination = `.cache/native-bundle/${target}.json`
  mkdirSync('.cache/native-bundle', { recursive: true })
  writeFileSync(destination, `${JSON.stringify(nativeBundleConfig(target, components), null, 2)}\n`)
  console.log(destination)
}
