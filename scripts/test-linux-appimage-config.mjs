import assert from 'node:assert/strict'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { readFile } from 'node:fs/promises'
import {
  APPINDICATOR_LIBRARIES,
  appImageConfig,
  findAppIndicator,
  librarySearchDirs,
} from './linux/appimage-config.mjs'

const root = mkdtempSync(join(tmpdir(), 'neri-appimage-config-'))
const TARGET = 'x86_64-unknown-linux-gnu'

function place(relativeDir, name) {
  const dir = join(root, relativeDir)
  mkdirSync(dir, { recursive: true })
  const real = join(dir, `${name}.0.0`)
  writeFileSync(real, 'fake ELF')
  symlinkSync(real, join(dir, name))
  return join(dir, name)
}

async function run(name, test) {
  await test()
  console.log(`ok - ${name}`)
}

try {
  await run('the Ayatana library is tried first, like libappindicator-sys', () => {
    assert.deepEqual(APPINDICATOR_LIBRARIES, ['libayatana-appindicator3.so.1', 'libappindicator3.so.1'])
  })

  await run('Debian multiarch directories are searched before lib64 and lib', () => {
    assert.deepEqual(librarySearchDirs(TARGET, '/'), [
      '/usr/lib/x86_64-linux-gnu',
      '/usr/lib64',
      '/usr/lib',
    ])
    assert.equal(librarySearchDirs('aarch64-unknown-linux-gnu', '/')[0], '/usr/lib/aarch64-linux-gnu')
    assert.throws(() => librarySearchDirs('x86_64-pc-windows-msvc'), /unsupported Linux target/)
  })

  await run('nothing installed means no library and no config', () => {
    assert.equal(findAppIndicator(TARGET, root), null)
  })

  await run('the legacy library is used when Ayatana is missing', () => {
    const legacy = place('usr/lib/x86_64-linux-gnu', 'libappindicator3.so.1')
    assert.deepEqual(findAppIndicator(TARGET, root), { name: 'libappindicator3.so.1', path: legacy })
  })

  await run('Ayatana wins over the legacy library wherever it lives', () => {
    const ayatana = place('usr/lib', 'libayatana-appindicator3.so.1')
    assert.deepEqual(findAppIndicator(TARGET, root), { name: 'libayatana-appindicator3.so.1', path: ayatana })
  })

  await run('the config copies the library into usr/lib of the AppDir under its soname', () => {
    const config = appImageConfig({
      name: 'libayatana-appindicator3.so.1',
      path: '/usr/lib/x86_64-linux-gnu/libayatana-appindicator3.so.1',
    })
    assert.deepEqual(config, {
      bundle: {
        linux: {
          appimage: {
            files: {
              'usr/lib/libayatana-appindicator3.so.1': '/usr/lib/x86_64-linux-gnu/libayatana-appindicator3.so.1',
            },
          },
        },
      },
    })
  })

  await run('Linux packaging installs Ayatana and every AppImage build merges and checks the config', async () => {
    const deps = await readFile(new URL('./linux/install-build-deps.sh', import.meta.url), 'utf8')
    assert.match(deps, /^\s*libayatana-appindicator3-dev\s*$/m)
    const containerBuild = await readFile(new URL('./linux/build-in-container.sh', import.meta.url), 'utf8')
    assert.match(containerBuild, /node scripts\/linux\/appimage-config\.mjs/)
    assert.match(containerBuild, /bash scripts\/linux\/check-appimage-tray\.sh/)
    for (const workflow of ['release.yml', 'artifacts.yml']) {
      const text = readFileSync(new URL(`../.github/workflows/${workflow}`, import.meta.url), 'utf8')
      assert.match(text, /node scripts\/linux\/appimage-config\.mjs/, workflow)
      assert.match(text, /--config \.cache\/linux\/tauri\.appimage\.json/, workflow)
      // 打完包要确认托盘库及其依赖确实从包内解析，只合并配置不等于真的打进去了
      assert.match(text, /bash scripts\/linux\/check-appimage-tray\.sh/, workflow)
    }
  })

  await run('deb and rpm packages recommend the tray library', async () => {
    const config = JSON.parse(await readFile(new URL('../src-tauri/tauri.conf.json', import.meta.url), 'utf8'))
    assert.ok(config.bundle.linux.deb.recommends.includes('libayatana-appindicator3-1'))
    assert.ok(config.bundle.linux.rpm.recommends.includes('libayatana-appindicator-gtk3'))
  })
} finally {
  rmSync(root, { recursive: true, force: true })
}
