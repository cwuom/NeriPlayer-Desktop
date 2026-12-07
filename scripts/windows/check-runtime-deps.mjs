// 列出 Windows PE 文件（exe / dll）导入的 DLL；依赖了 Windows 不自带的运行库时失败。
// 用法：node scripts/windows/check-runtime-deps.mjs <文件或目录>...
// 目录会递归检查其中的 .exe 与 .dll（例如静默安装后的目录、FFmpeg 动态库目录）。
// 纯 JS 解析导入表，不依赖 dumpbin，macOS / Linux 上也能跑单测。

import { readdirSync, readFileSync, statSync } from 'node:fs'
import { extname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'

// 这些 DLL 随 VC++ 或 MinGW 运行库安装，系统不自带：用户没装时程序直接报缺 DLL、打不开，
// 装了旧版又可能缺导出函数或行为不一致。UCRT（ucrtbase、api-ms-win-crt-*）从 Windows 10 起是系统组件
const REDISTRIBUTABLE_RUNTIMES = [
  /^msvcp\d+\w*\.dll$/i,
  /^vcruntime\d+\w*\.dll$/i,
  /^msvcr\d+\w*\.dll$/i,
  /^concrt\d+\w*\.dll$/i,
  /^vccorlib\d+\w*\.dll$/i,
  /^vcomp\d+\w*\.dll$/i,
  /^ucrtbased\.dll$/i,
  /^libwinpthread-\d+\.dll$/i,
  /^libgcc_s_[\w-]+\.dll$/i,
  /^libstdc\+\+-\d+\.dll$/i,
  /^libc\+\+\.dll$/i,
  /^libunwind\.dll$/i,
]

const IMPORT_DIRECTORY = 1
const DELAY_IMPORT_DIRECTORY = 13
const PE32_MAGIC = 0x10b
const PE32_PLUS_MAGIC = 0x20b

export function isPeImage(buffer) {
  if (buffer.length < 0x40 || buffer.readUInt16LE(0) !== 0x5a4d) return false
  const signature = buffer.readUInt32LE(0x3c)
  return signature + 4 <= buffer.length && buffer.readUInt32LE(signature) === 0x00004550
}

/** 读出导入表与延迟导入表里的 DLL 名；格式不对时抛错，不静默放过 */
export function readPeImports(buffer) {
  if (!isPeImage(buffer)) throw new Error('not a PE image')
  const coffHeader = buffer.readUInt32LE(0x3c) + 4
  const sectionCount = buffer.readUInt16LE(coffHeader + 2)
  const optionalHeaderSize = buffer.readUInt16LE(coffHeader + 16)
  const optionalHeader = coffHeader + 20
  const magic = buffer.readUInt16LE(optionalHeader)
  let imageBase
  let directoryCountOffset
  if (magic === PE32_MAGIC) {
    imageBase = BigInt(buffer.readUInt32LE(optionalHeader + 28))
    directoryCountOffset = optionalHeader + 92
  } else if (magic === PE32_PLUS_MAGIC) {
    imageBase = buffer.readBigUInt64LE(optionalHeader + 24)
    directoryCountOffset = optionalHeader + 108
  } else {
    throw new Error(`unknown optional header magic 0x${magic.toString(16)}`)
  }
  const directoryCount = buffer.readUInt32LE(directoryCountOffset)
  const directoryRva = index =>
    index < directoryCount ? buffer.readUInt32LE(directoryCountOffset + 4 + index * 8) : 0

  const sectionTable = optionalHeader + optionalHeaderSize
  const sections = Array.from({ length: sectionCount }, (_, index) => {
    const header = sectionTable + index * 40
    return {
      virtualSize: buffer.readUInt32LE(header + 8),
      virtualAddress: buffer.readUInt32LE(header + 12),
      rawSize: buffer.readUInt32LE(header + 16),
      rawPointer: buffer.readUInt32LE(header + 20),
    }
  })
  const fileOffset = rva => {
    const section = sections.find(candidate =>
      rva >= candidate.virtualAddress
      && rva < candidate.virtualAddress + Math.max(candidate.virtualSize, candidate.rawSize))
    const offset = section ? rva - section.virtualAddress + section.rawPointer : -1
    if (offset < 0 || offset >= buffer.length) {
      throw new Error(`RVA 0x${rva.toString(16)} is outside the file`)
    }
    return offset
  }
  const readName = rva => {
    const start = fileOffset(rva)
    const end = buffer.indexOf(0, start)
    if (end < 0) throw new Error(`unterminated DLL name at RVA 0x${rva.toString(16)}`)
    return buffer.toString('latin1', start, end)
  }

  const imports = []
  const importTable = directoryRva(IMPORT_DIRECTORY)
  if (importTable) {
    // IMAGE_IMPORT_DESCRIPTOR 每项 20 字节，Name 在偏移 12，以全零项结束
    for (let entry = fileOffset(importTable); ; entry += 20) {
      const nameRva = buffer.readUInt32LE(entry + 12)
      if (nameRva === 0) break
      imports.push(readName(nameRva))
    }
  }

  const delayImports = []
  const delayTable = directoryRva(DELAY_IMPORT_DIRECTORY)
  if (delayTable) {
    // IMAGE_DELAYLOAD_DESCRIPTOR 每项 32 字节；属性第 0 位为 0 的旧格式存的是 VA 而不是 RVA
    for (let entry = fileOffset(delayTable); ; entry += 32) {
      const attributes = buffer.readUInt32LE(entry)
      const name = buffer.readUInt32LE(entry + 4)
      if (name === 0) break
      delayImports.push(readName(attributes & 1 ? name : Number(BigInt(name) - imageBase)))
    }
  }
  return { imports, delayImports }
}

export function redistributableRuntimes(dllNames) {
  return dllNames.filter(name => REDISTRIBUTABLE_RUNTIMES.some(pattern => pattern.test(name)))
}

function collectPeFiles(path, files) {
  const stat = statSync(path)
  if (stat.isDirectory()) {
    for (const entry of readdirSync(path).sort()) {
      const child = join(path, entry)
      // 目录里只看 exe / dll：测试产物目录还有几百 MB 的 pdb、rlib，没必要读
      if (statSync(child).isDirectory() || ['.exe', '.dll'].includes(extname(entry).toLowerCase())) {
        collectPeFiles(child, files)
      }
    }
    return
  }
  const buffer = readFileSync(path)
  if (isPeImage(buffer)) files.push({ path, buffer })
  else if (['.exe', '.dll'].includes(extname(path).toLowerCase())) throw new Error(`not a PE image: ${path}`)
}

function main(paths) {
  if (paths.length === 0) {
    console.error('usage: check-runtime-deps.mjs <exe-dll-or-dir>...')
    return 2
  }
  const files = []
  for (const path of paths) collectPeFiles(resolve(path), files)
  if (files.length === 0) {
    console.error(`no PE files found in: ${paths.join(' ')}`)
    return 2
  }
  let failed = 0
  for (const { path, buffer } of files) {
    const { imports, delayImports } = readPeImports(buffer)
    const offending = redistributableRuntimes([...imports, ...delayImports])
    const listing = [...imports, ...delayImports.map(name => `${name} (delay)`)].join(', ')
    if (offending.length > 0) {
      failed++
      console.error(`  FAIL    ${path}\n          needs ${offending.join(', ')}\n          imports: ${listing}`)
    } else {
      console.log(`  ok      ${path}\n          imports: ${listing || '(none)'}`)
    }
  }
  console.log(`checked ${files.length} PE files, ${failed} depend on redistributable runtimes`)
  if (failed) {
    console.error('::error title=Windows runtime dependency::a shipped binary needs a DLL that Windows does not ship '
      + '(VC++ or MinGW runtime); build MSVC code with -C target-feature=+crt-static (.cargo/config.toml)')
    return 1
  }
  return 0
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = main(process.argv.slice(2))
}
