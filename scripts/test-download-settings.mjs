import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import ts from 'typescript'
import * as pinia from 'pinia'
import * as vue from 'vue'
import { loadAudioEffectsModel } from './audio-effects-model-loader.mjs'
import { loadSourceModules } from './source-module-loader.mjs'

const audioEffectsModel = await loadAudioEffectsModel()
const { '@/i18n/systemLocale': systemLocale, '@/modules/lyricsApi/port': lyricsApiPort } = loadSourceModules(['@/i18n/systemLocale', '@/modules/lyricsApi/port'])

const storage = new Map()
globalThis.localStorage = {
  getItem: key => storage.get(key) ?? null,
  setItem: (key, value) => storage.set(key, value),
}
const timers = new Map()
let timerId = 0
globalThis.setTimeout = callback => {
  const id = ++timerId
  timers.set(id, callback)
  return id
}
globalThis.clearTimeout = id => timers.delete(id)
let loadResult = { settings: {}, persisted: false }
const saved = []
const bridge = {
  async invoke(command, args) {
    if (command === 'get_settings') return loadResult
    assert.equal(command, 'save_settings')
    saved.push(args.settings)
  },
}

const source = await readFile(new URL('../src/stores/settings.ts', import.meta.url), 'utf8')
const compiled = ts.transpileModule(source, {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText
const desktopLyricsStyle = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/desktopLyrics/style.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(desktopLyricsStyle)
const desktopPlatform = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/utils/platform.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(desktopPlatform)
const shortcutPlatform = {}
new Function('require', 'exports', ts.transpileModule(await readFile(new URL('../src/modules/shortcuts/platform.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(() => desktopPlatform, shortcutPlatform)
const lyricSourcePreference = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/lyrics/lyricSourcePreference.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(lyricSourcePreference)
const uiScaleRange = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/settings/uiScaleRange.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(uiScaleRange)
const textScale = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/settings/textScale.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(textScale)
const appIcon = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/settings/appIcon.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(appIcon)
const cleanScheme = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/utils/theme/cleanScheme.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(cleanScheme)
const libraryTabOrder = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/library/libraryTabOrder.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(libraryTabOrder)
const homeLayout = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/home/homeLayout.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(homeLayout)
const musicMood = {}
new Function('exports', ts.transpileModule(await readFile(new URL('../src/modules/insight/musicMood.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(musicMood)
const shortcutBindings = {}
new Function('require', 'exports', ts.transpileModule(await readFile(new URL('../src/modules/shortcuts/bindings.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(() => shortcutPlatform, shortcutBindings)
const karaoke = {}
new Function('require', 'exports', ts.transpileModule(await readFile(new URL('../src/modules/neural/karaoke.ts', import.meta.url), 'utf8'), {
  compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
}).outputText)(() => bridge, karaoke)
const exports = {}
new Function('require', 'exports', compiled)(name => {
  if (name === 'pinia') return pinia
  if (name === 'vue') return vue
  if (name === '@tauri-apps/api/core') return bridge
  if (name === '@/utils/logger') return { createLogger: () => ({ info() {}, warn() {}, error() {}, debug() {} }) }
  if (name === '@/modules/desktopLyrics/style') return desktopLyricsStyle
  if (name === '@/modules/shortcuts/bindings') return shortcutBindings
  if (name === '@/modules/audioEffects/model') return audioEffectsModel
  if (name === '@/modules/lyrics/lyricSourcePreference') return lyricSourcePreference
  if (name === '@/modules/settings/uiScaleRange') return uiScaleRange
  if (name === '@/modules/settings/textScale') return textScale
  if (name === '@/modules/settings/appIcon') return appIcon
  if (name === '@/utils/theme/cleanScheme') return cleanScheme
  if (name === '@/modules/library/libraryTabOrder') return libraryTabOrder
  if (name === '@/modules/home/homeLayout') return homeLayout
  if (name === '@/modules/insight/musicMood') return musicMood
  if (name === '@/modules/neural/karaoke') return karaoke
  if (name === '@/i18n/systemLocale') return systemLocale
  if (name === '@/modules/lyricsApi/port') return lyricsApiPort
  throw new Error(`Unexpected settings dependency: ${name}`)
}, exports)

let cases = 0
async function regression(name, run) {
  storage.clear()
  timers.clear()
  saved.length = 0
  loadResult = { settings: {}, persisted: false }
  const instance = pinia.createPinia()
  pinia.setActivePinia(instance)
  try {
    await run(exports.useSettingsStore())
    await vue.nextTick()
    cases++
    console.log(`ok - ${name}`)
  } finally {
    pinia.disposePinia(instance)
  }
}

await regression('old snapshots adopt Android download defaults', async store => {
  await store.hydrate()
  assert.equal(store.downloadParallelism, 6)
  assert.equal(store.downloadAutoFillMetadata, true)
  assert.equal(store.downloadEmbedLyrics, false)
  assert.equal(store.downloadFollowPlaybackQuality, true)
  assert.equal(store.downloadNameTemplate, '%title% - %artist% - %album% - %source%')
  assert.equal(saved[0].downloadParallelism, 6)
})

await regression('parallelism is an integer from one to eight', store => {
  for (const [value, expected] of [[-1, 1], [0, 1], [2.6, 3], [6, 6], [99, 8], [NaN, 6], [Infinity, 6]]) {
    store.applySnapshot({ downloadParallelism: value })
    assert.equal(store.downloadParallelism, expected)
    assert.equal(store.snapshot().downloadParallelism, expected)
  }
})

await regression('invalid flags and quality choices use defaults', store => {
  store.applySnapshot({
    downloadAutoFillMetadata: 'false', downloadEmbedLyrics: 'true',
    downloadFollowPlaybackQuality: 0, downloadNeteaseQuality: 'invalid',
    downloadQqMusicQuality: 'invalid', downloadYoutubeQuality: 'invalid', downloadBiliQuality: 'invalid',
  })
  assert.equal(store.downloadAutoFillMetadata, true)
  assert.equal(store.downloadEmbedLyrics, false)
  assert.equal(store.downloadFollowPlaybackQuality, true)
  assert.equal(store.downloadNeteaseQuality, 'exhigh')
  assert.equal(store.downloadQqMusicQuality, 'high')
  assert.equal(store.downloadYoutubeQuality, 'high')
  assert.equal(store.downloadBiliQuality, 'high')
})

await regression('NetEase download high alias becomes Android higher', store => {
  for (const value of ['high', ' high ', 'higher', ' higher ']) {
    store.applySnapshot({ downloadNeteaseQuality: value })
    assert.equal(store.downloadNeteaseQuality, 'higher')
    assert.equal(store.snapshot().downloadNeteaseQuality, 'higher')
  }
})

await regression('persisted choices retain custom templates and normalize directory', async store => {
  loadResult = {
    persisted: true,
    settings: {
      downloadParallelism: 2, downloadAutoFillMetadata: false, downloadEmbedLyrics: true,
      downloadFollowPlaybackQuality: false, downloadNeteaseQuality: 'lossless',
      downloadQqMusicQuality: 'lossless', downloadYoutubeQuality: 'medium', downloadBiliQuality: 'hires',
      downloadNameTemplate: '  {artist} - {title}  ', downloadDir: '  E:\\Music  ',
    },
  }
  await store.hydrate()
  assert.equal(store.downloadParallelism, 2)
  assert.equal(store.downloadAutoFillMetadata, false)
  assert.equal(store.downloadEmbedLyrics, true)
  assert.equal(store.downloadFollowPlaybackQuality, false)
  assert.equal(store.downloadNameTemplate, '{artist} - {title}')
  assert.equal(store.downloadDir, 'E:\\Music')
  assert.equal(store.downloadNeteaseQuality, 'lossless')
  assert.equal(storage.get('neri:download_parallelism'), '2')
  assert.equal(storage.get('neri:download_embed_lyrics'), 'true')
})

await regression('download settings round trip through exported snapshots', store => {
  store.downloadParallelism = 4
  store.downloadAutoFillMetadata = false
  store.downloadEmbedLyrics = true
  store.downloadFollowPlaybackQuality = false
  store.downloadNeteaseQuality = 'hires'
  store.downloadQqMusicQuality = 'lossless'
  store.downloadYoutubeQuality = 'low'
  store.downloadBiliQuality = 'lossless'
  const snapshot = JSON.parse(JSON.stringify(store.snapshot()))
  store.applySnapshot({})
  store.applySnapshot(snapshot)
  assert.deepEqual(store.snapshot(), snapshot)
})

await regression('download changes persist to Rust and browser shadow together', async store => {
  await store.hydrate()
  saved.length = 0
  timers.clear()
  store.downloadParallelism = 8
  store.downloadAutoFillMetadata = false
  store.downloadEmbedLyrics = true
  store.downloadFollowPlaybackQuality = false
  store.downloadYoutubeQuality = 'high'
  await vue.nextTick()
  assert.equal(timers.size, 1)
  for (const callback of timers.values()) callback()
  timers.clear()
  await Promise.resolve()
  assert.equal(saved.length, 1)
  assert.equal(saved[0].downloadParallelism, 8)
  assert.equal(saved[0].downloadAutoFillMetadata, false)
  assert.equal(saved[0].downloadEmbedLyrics, true)
  assert.equal(saved[0].downloadFollowPlaybackQuality, false)
  assert.equal(saved[0].downloadYoutubeQuality, 'high')
  assert.equal(storage.get('neri:download_parallelism'), '8')
  assert.equal(storage.get('neri:download_auto_fill_metadata'), 'false')
})

console.log(`Download settings regressions: ${cases} passed`)
