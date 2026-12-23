import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { bundledLibraries, nativeBundleConfig } from './native/bundle-config.mjs'

const root = mkdtempSync(join(tmpdir(), 'neri-native-bundle-'))
const COMPONENTS = { ffmpeg: join(root, 'ffmpeg-build'), neural: join(root, 'neural-build') }
const sha256 = bytes => createHash('sha256').update(bytes).digest('hex')
const LIBRARIES = {
  ffmpeg: {
    'windows-x86_64': ['avutil-61.dll', 'swresample-7.dll', 'avcodec-63.dll', 'avformat-63.dll'],
    'linux-x86_64': ['libavutil.so.61', 'libswresample.so.7', 'libavcodec.so.63', 'libavformat.so.63'],
    'macos-aarch64': ['libavutil.61.dylib', 'libswresample.7.dylib', 'libavcodec.63.dylib', 'libavformat.63.dylib'],
  },
  neural: {
    'windows-x86_64': ['neri_neural.dll'],
    'linux-x86_64': ['libneri_neural.so'],
    'macos-aarch64': ['libneri_neural.dylib'],
  },
}

// 与 build-ffmpeg.sh、build-runtime.sh 输出的目录结构和 BUILDINFO.txt 格式一致
function stage(component, target) {
  const directory = join(COMPONENTS[component], target)
  mkdirSync(directory, { recursive: true })
  const lines = LIBRARIES[component][target].map(file => {
    const bytes = Buffer.from(`fake ${file}`)
    writeFileSync(join(directory, file), bytes)
    return `  ${sha256(bytes)}  ${file}  ${bytes.length} bytes`
  })
  writeFileSync(join(directory, 'LICENSE.txt'), 'LICENSE')
  writeFileSync(join(directory, 'BUILDINFO.txt'), [
    `${component} for NeriPlayer (${target})`,
    `source sha256: ${'a'.repeat(64)}`,
    'libraries:',
    ...lines,
    '',
  ].join('\n'))
  return directory
}

async function run(name, test) {
  await test()
  console.log(`ok - ${name}`)
}

try {
  await run('Windows and Linux ship each component as resources under its own directory', () => {
    for (const target of ['windows-x86_64', 'linux-x86_64']) {
      const expected = Object.fromEntries(['ffmpeg', 'neural'].flatMap(component => {
        const directory = stage(component, target)
        return ['LICENSE.txt', 'BUILDINFO.txt', ...LIBRARIES[component][target]]
          .map(file => [join(directory, file), `${component}/${file}`])
      }))
      assert.deepEqual(nativeBundleConfig(target, COMPONENTS), { bundle: { resources: expected } })
    }
  })

  await run('macOS puts the libraries of all components into one Frameworks list', () => {
    const [ffmpeg, neural] = ['ffmpeg', 'neural'].map(component => stage(component, 'macos-aarch64'))
    const config = nativeBundleConfig('macos-aarch64', COMPONENTS)
    assert.deepEqual(config.bundle.macOS.frameworks, [
      ...LIBRARIES.ffmpeg['macos-aarch64'].map(file => join(ffmpeg, file)),
      join(neural, 'libneri_neural.dylib'),
    ])
    assert.deepEqual(Object.values(config.bundle.resources), [
      'ffmpeg/LICENSE.txt', 'ffmpeg/BUILDINFO.txt', 'neural/LICENSE.txt', 'neural/BUILDINFO.txt',
    ])
  })

  await run('a single component can be bundled on its own', () => {
    stage('ffmpeg', 'linux-x86_64')
    const { bundle } = nativeBundleConfig('linux-x86_64', { ffmpeg: COMPONENTS.ffmpeg })
    assert.ok(Object.values(bundle.resources).every(path => path.startsWith('ffmpeg/')))
  })

  await run('a library that differs from BUILDINFO.txt or is missing stops the bundle', () => {
    for (const [component, file] of [['ffmpeg', 'avcodec-63.dll'], ['neural', 'neri_neural.dll']]) {
      stage('ffmpeg', 'windows-x86_64')
      stage('neural', 'windows-x86_64')
      writeFileSync(join(COMPONENTS[component], 'windows-x86_64', file), 'tampered')
      assert.throws(() => nativeBundleConfig('windows-x86_64', COMPONENTS), new RegExp(`${file.replace('.', '\\.')} does not match BUILDINFO\\.txt`))
      rmSync(join(COMPONENTS[component], 'windows-x86_64', file))
      assert.throws(() => nativeBundleConfig('windows-x86_64', COMPONENTS), /ENOENT/)
    }
    assert.throws(() => nativeBundleConfig('freebsd-x86_64', COMPONENTS), /unknown target/)
  })

  await run('the library list is read only from the libraries section, with any line endings', () => {
    const text = `source sha256: ${'b'.repeat(64)}\r\nlibraries:\r\n  ${'c'.repeat(64)}  avutil-61.dll  10 bytes\r\n`
    assert.deepEqual(bundledLibraries(text), [{ sha256: 'c'.repeat(64), file: 'avutil-61.dll' }])
    assert.deepEqual(bundledLibraries('no libraries here'), [])
  })
} finally {
  rmSync(root, { recursive: true, force: true })
}

console.log('native bundle config tests passed')
