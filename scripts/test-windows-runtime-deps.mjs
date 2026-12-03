import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { isPeImage, readPeImports, redistributableRuntimes } from './windows/check-runtime-deps.mjs'

const checker = fileURLToPath(new URL('./windows/check-runtime-deps.mjs', import.meta.url))

function run(name, test) {
  test()
  console.log(`ok - ${name}`)
}

const SECTION_RVA = 0x1000
const SECTION_FILE_OFFSET = 0x200

/** 拼一个只有一个节、带导入表与延迟导入表的最小 PE 映像 */
function buildPe({ pe32Plus = true, imports = [], delayImports = [], delayAttributes = 1 }) {
  const imageBase = pe32Plus ? 0x140000000n : 0x400000n
  const data = Buffer.alloc(0x400)
  const importTable = 0
  const delayTable = importTable + (imports.length + 1) * 20
  let cursor = delayTable + (delayImports.length + 1) * 32
  const writeName = name => {
    const offset = cursor
    data.write(`${name}\0`, offset, 'latin1')
    cursor += name.length + 1
    return SECTION_RVA + offset
  }
  imports.forEach((name, index) => {
    data.writeUInt32LE(writeName(name), importTable + index * 20 + 12)
    data.writeUInt32LE(0x2000, importTable + index * 20 + 16)
  })
  delayImports.forEach((name, index) => {
    const rva = writeName(name)
    data.writeUInt32LE(delayAttributes, delayTable + index * 32)
    data.writeUInt32LE(delayAttributes & 1 ? rva : Number(imageBase) + rva, delayTable + index * 32 + 4)
  })

  const image = Buffer.alloc(SECTION_FILE_OFFSET + data.length)
  const signature = 0x80
  const optionalHeaderSize = pe32Plus ? 240 : 224
  image.write('MZ', 0, 'latin1')
  image.writeUInt32LE(signature, 0x3c)
  image.writeUInt32LE(0x00004550, signature)
  const coff = signature + 4
  image.writeUInt16LE(pe32Plus ? 0x8664 : 0x14c, coff)
  image.writeUInt16LE(1, coff + 2)
  image.writeUInt16LE(optionalHeaderSize, coff + 16)
  const optional = coff + 20
  image.writeUInt16LE(pe32Plus ? 0x20b : 0x10b, optional)
  if (pe32Plus) image.writeBigUInt64LE(imageBase, optional + 24)
  else image.writeUInt32LE(Number(imageBase), optional + 28)
  const directoryCount = optional + (pe32Plus ? 108 : 92)
  image.writeUInt32LE(16, directoryCount)
  if (imports.length) image.writeUInt32LE(SECTION_RVA + importTable, directoryCount + 4 + 1 * 8)
  if (delayImports.length) image.writeUInt32LE(SECTION_RVA + delayTable, directoryCount + 4 + 13 * 8)
  const section = optional + optionalHeaderSize
  image.write('.idata', section, 'latin1')
  image.writeUInt32LE(data.length, section + 8)
  image.writeUInt32LE(SECTION_RVA, section + 12)
  image.writeUInt32LE(data.length, section + 16)
  image.writeUInt32LE(SECTION_FILE_OFFSET, section + 20)
  data.copy(image, SECTION_FILE_OFFSET)
  return image
}

run('reads the import table of a 64-bit image in order', () => {
  const image = buildPe({ imports: ['KERNEL32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll', 'USER32.dll'] })
  assert.equal(isPeImage(image), true)
  assert.deepEqual(readPeImports(image), {
    imports: ['KERNEL32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll', 'USER32.dll'],
    delayImports: [],
  })
})

run('reads delay-load imports of a 32-bit image in both descriptor formats', () => {
  for (const delayAttributes of [1, 0]) {
    const image = buildPe({ pe32Plus: false, imports: ['KERNEL32.dll'], delayImports: ['MSVCP140.dll'], delayAttributes })
    assert.deepEqual(readPeImports(image), { imports: ['KERNEL32.dll'], delayImports: ['MSVCP140.dll'] })
  }
})

run('flags VC++ and MinGW runtimes but not the DLLs Windows ships', () => {
  const shipped = ['KERNEL32.dll', 'msvcrt.dll', 'ucrtbase.dll', 'api-ms-win-crt-heap-l1-1-0.dll', 'ole32.dll', 'bcrypt.dll']
  assert.deepEqual(redistributableRuntimes(shipped), [])
  const redistributable = [
    'MSVCP140.dll', 'msvcp140_atomic_wait.dll', 'msvcp140d.dll', 'VCRUNTIME140.dll', 'VCRUNTIME140_1.dll',
    'vcruntime140d.dll', 'msvcr120.dll', 'concrt140.dll', 'vcomp140.dll', 'ucrtbased.dll',
    'libwinpthread-1.dll', 'libgcc_s_seh-1.dll', 'libstdc++-6.dll', 'libc++.dll', 'libunwind.dll',
  ]
  assert.deepEqual(redistributableRuntimes(redistributable), redistributable)
})

run('rejects buffers that are not PE images', () => {
  assert.equal(isPeImage(Buffer.from('not a binary')), false)
  assert.equal(isPeImage(Buffer.alloc(0x40)), false)
  assert.throws(() => readPeImports(Buffer.alloc(0x100)), /not a PE image/)
})

run('rejects an import table that points outside the file', () => {
  const image = buildPe({ imports: ['KERNEL32.dll'] })
  const directoryCount = image.readUInt32LE(0x3c) + 4 + 20 + 108
  image.writeUInt32LE(0x9000, directoryCount + 4 + 8)
  assert.throws(() => readPeImports(image), /outside the file/)
})

run('the command fails when a shipped binary needs the VC++ runtime', () => {
  const root = mkdtempSync(join(tmpdir(), 'neri-runtime-deps-'))
  try {
    mkdirSync(join(root, 'ffmpeg'))
    writeFileSync(join(root, 'app.exe'), buildPe({ imports: ['KERNEL32.dll', 'api-ms-win-crt-runtime-l1-1-0.dll'] }))
    writeFileSync(join(root, 'ffmpeg', 'avcodec-61.dll'), buildPe({ imports: ['KERNEL32.dll'] }))
    writeFileSync(join(root, 'app.pdb'), 'debug symbols are skipped')
    const clean = spawnSync(process.execPath, [checker, root], { encoding: 'utf8' })
    assert.equal(clean.status, 0, clean.stderr)
    assert.match(clean.stdout, /checked 2 PE files, 0 depend on redistributable runtimes/)

    writeFileSync(join(root, 'ffmpeg', 'avutil-59.dll'), buildPe({ imports: ['KERNEL32.dll', 'VCRUNTIME140.dll'] }))
    const broken = spawnSync(process.execPath, [checker, root], { encoding: 'utf8' })
    assert.equal(broken.status, 1)
    assert.match(broken.stderr, /FAIL .*avutil-59\.dll\n\s+needs VCRUNTIME140\.dll/)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})

run('the command refuses to pass when it finds nothing to check', () => {
  const root = mkdtempSync(join(tmpdir(), 'neri-runtime-deps-'))
  try {
    const empty = spawnSync(process.execPath, [checker, root], { encoding: 'utf8' })
    assert.equal(empty.status, 2)
    assert.match(empty.stderr, /no PE files found/)
    const usage = spawnSync(process.execPath, [checker], { encoding: 'utf8' })
    assert.equal(usage.status, 2)
  } finally {
    rmSync(root, { recursive: true, force: true })
  }
})
