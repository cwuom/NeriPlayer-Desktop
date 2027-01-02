import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import * as vue from 'vue'
import { compileScript, parse } from 'vue/compiler-sfc'
import ts from 'typescript'
import { format, loadModule } from './bili-subtitle-test-loader.mjs'

const lineSizes = loadModule('../src/modules/lyrics/lineSizes.ts')
const source = await readFile(new URL('../src/components/LyricsView.vue', import.meta.url), 'utf8')
const script = compileScript(parse(source).descriptor, {
  id: 'lyrics-foreground-test', genDefaultAs: 'component',
})
const compiled = ts.transpileModule(script.content, {
  compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS },
}).outputText
const renderer = vue.createRenderer({
  createElement: type => ({ type, children: [] }), createText: text => ({ text }),
  createComment: text => ({ text }), setText() {}, setElementText() {}, patchProp() {},
  parentNode: node => node.parent, nextSibling: () => null,
  insert(node, parent) { node.parent = parent; parent.children.push(node) },
  remove(node) { node.parent.children = node.parent.children.filter(child => child !== node) },
})

class ListenerTarget {
  listeners = new Map()
  addEventListener(type, listener) {
    if (!this.listeners.has(type)) this.listeners.set(type, new Set())
    this.listeners.get(type).add(listener)
  }
  removeEventListener(type, listener) { this.listeners.get(type)?.delete(listener) }
  dispatch(type) {
    for (const listener of [...(this.listeners.get(type) || [])]) listener({ type })
  }
  listenerCount() { return [...this.listeners.values()].reduce((count, set) => count + set.size, 0) }
}

async function mount(overrides = {}) {
  let now = 1000, frameId = 0
  const frames = new Map()
  // The component now uses the shared frame loop (@/utils/frameLoop); wire it to the same
  // fake frame table here
  const scheduleFrame = callback => { const id = ++frameId; frames.set(id, callback); return id }
  const cancelFrame = id => frames.delete(id)
  const document = Object.assign(new ListenerTarget(), {
    visibilityState: 'visible', fonts: Object.assign(new ListenerTarget(), { status: 'loaded' }),
  })
  Object.defineProperty(document, 'hidden', { get: () => document.visibilityState === 'hidden' })
  const window = new ListenerTarget()
  const host = Object.assign(new ListenerTarget(), {
    clientWidth: 700, clientHeight: 600, children: [],
    appendChild(node) { this.children.push(node); node.parentElement = this },
  })
  const players = []
  class FakeDomLyricPlayer extends ListenerTarget {
    size = [0, 0]
    currentLyricGroups = []
    lyricGroupSize = new WeakMap()
    times = []
    resumes = 0
    pauses = 0
    updates = 0
    layouts = 0
    element = { clientWidth: 700, clientHeight: 600 }
    constructor() { super(); players.push(this) }
    setOptimizeOptions() {}
    setLyricLines(lines) { this.lines = lines }
    getLyricLines() { return this.lines }
    getElement() { return this.element }
    setEnableBlur() {}
    setBlurAmount() {}
    setWordFadeWidth() {}
    setCurrentTime(time, seek = false) { this.times.push([time, seek]) }
    update() { this.updates++ }
    calcLayout() { this.layouts++ }
    resetScroll() {}
    resume() { this.resumes++ }
    pause() { this.pauses++ }
    dispose() { this.disposed = true }
  }
  const settings = vue.reactive({
    advancedLyrics: true, showTranslation: true, showRomanization: true,
    lyricBlur: true, lyricBlurAmount: 1, lyricFontScale: 1,
  })
  const dependencies = {
    '@/modules/layout/afterPageLeaves': { afterPageLeaves: release => release() },
    '@/modules/lyrics/lyricsFormat': format,
    '@/modules/lyrics/lineSizes': lineSizes,
    vue,
    '@amll-core/lyric-player/dom/index.ts': { DomLyricPlayer: FakeDomLyricPlayer },
    '@/stores/settings': { useSettingsStore: () => settings },
    'vue-i18n': { useI18n: () => ({ t: key => key }) },
    '@tauri-apps/plugin-clipboard-manager': { writeText: async () => {} },
    '@/components/ui/ContextMenu.vue': { default: {} },
    '@/components/LyricShareDialog.vue': { default: {} },
    '@/utils/frameLoop': { scheduleFrame, cancelFrame },
    '@/utils/contextMenu': { createContextMenuItem: (label, options) => ({ label, ...options }) },
  }
  const component = new Function(
    'require', 'exports', 'document', 'window', 'performance', 'requestAnimationFrame',
    'cancelAnimationFrame', 'ResizeObserver', `${compiled}\nreturn component`,
  )(name => {
    assert.ok(name in dependencies, `unexpected dependency: ${name}`)
    return dependencies[name]
  }, {}, document, window, { now: () => now }, scheduleFrame, cancelFrame, undefined)
  const setup = component.setup
  component.setup = (props, context) => {
    const state = setup(props, context)
    state.hostRef.value = host
    return () => null
  }
  const props = vue.reactive({
    lyrics: [{ startMs: 0, text: 'A long line', words: [{ startMs: 0, durationMs: 30000, text: 'A long line' }] }],
    currentTimeMs: 1000, isPlaying: true, lyricOffsetMs: 0, ...overrides,
  })
  const app = renderer.createApp({ setup: () => () => vue.h(component, { ...props }) })
  app.mount({ children: [] })
  const frame = (elapsed = 16) => {
    now += elapsed
    const pending = [...frames]
    for (const [id, callback] of pending) {
      if (!frames.delete(id)) continue
      callback(now)
    }
  }
  await vue.nextTick()
  // 页面画出来、滑动开始之后才建播放器
  frame()
  frame()
  await new Promise(resolve => setTimeout(resolve))
  for (let index = 0; index < 6; index++) frame()
  await vue.nextTick()
  assert.equal(players.length, 1)
  const player = players[0]
  const clearCalls = () => { player.times = []; player.resumes = 0; player.pauses = 0 }
  clearCalls()
  return {
    props, settings, player, document, window, host, frames, frame, clearCalls,
    queueFrame(callback) { const id = ++frameId; frames.set(id, callback); return id },
    async setProps(patch) { now += 100; Object.assign(props, patch); await vue.nextTick() },
    async emit(target, type) { target.dispatch(type); await vue.nextTick(); frame(); await vue.nextTick() },
    stop: () => app.unmount(),
  }
}

let total = 0, failed = 0
async function test(name, run) {
  total++
  try { await run(); console.log(`PASS ${name}`) }
  catch (error) { failed++; console.error(`FAIL ${name}: ${error.stack}`) }
}

await test('changing the lyric font reflows the existing player at the current time', async () => {
  const r = await mount({ isPlaying: false, currentTimeMs: 5400, lyricOffsetMs: 700 })
  try {
    const layouts = r.player.layouts
    const lines = r.player.lines
    let maskRefreshes = 0
    const group = {
      element: { parentElement: r.host, clientWidth: 600, clientHeight: 80 },
      onLineSizeChange() { maskRefreshes++ },
    }
    r.player.currentLyricGroups = [group]
    r.player.lyricGroupSize.set(group, [600, 80])
    r.settings.lyricFontFamily = 'KaiTi'
    await vue.nextTick()
    for (let index = 0; index < 6; index++) r.frame()
    assert.ok(r.player.layouts > layouts, 'font changes must remeasure lyric line geometry')
    assert.ok(maskRefreshes > 0, 'font changes must refresh word masks even when the line box keeps its dimensions')
    assert.equal(r.player.lines, lines, 'font changes retain the existing lyric timeline')
    assert.ok(r.player.times.length > 0)
    assert.ok(r.player.times.every(([time]) => time === 6100), 'font reflow retains the current time and offset')
    assert.equal(r.player.resumes, 0, 'paused playback stays paused')
  } finally { r.stop() }
})

await test('a font that loads after the initial layout triggers another reflow', async () => {
  const r = await mount({ isPlaying: false, currentTimeMs: 5400 })
  try {
    const layouts = r.player.layouts
    await r.emit(r.document.fonts, 'loadingdone')
    for (let index = 0; index < 6; index++) r.frame()
    assert.ok(r.player.layouts > layouts, 'first-use font loading must update cached lyric dimensions')
    assert.ok(r.player.times.every(([time]) => time === 5400))
    r.stop()
    assert.equal(r.document.fonts.listenerCount(), 0, 'font loading listeners must be removed on unmount')
  } finally { if (!r.player.disposed) r.stop() }
})

await test('fonts still loading behind a settled ready promise never starve the page', async () => {
  // WebKitGTK 2.50：又有字体开始加载时 status 变回 loading，ready 却还是早已兑现的那一个，也不派发 loadingdone。
  // 读到上限就换成不兑现的 Promise，否则出错时测试进程自己也会卡死
  const r = await mount({ isPlaying: false, currentTimeMs: 5400 })
  const { fonts } = r.document
  const settled = Promise.resolve(fonts)
  let reads = 0
  Object.defineProperty(fonts, 'ready', { get: () => (++reads > 50 ? new Promise(() => {}) : settled) })
  const settle = async () => {
    await new Promise(resolve => setTimeout(resolve, 150))
    for (let index = 0; index < 6; index++) r.frame()
  }
  try {
    fonts.status = 'loading'
    r.settings.lyricFontFamily = 'KaiTi'
    await vue.nextTick()
    await settle()
    assert.ok(reads <= 1, `waiting for fonts must not spin on the ready promise (read ${reads} times)`)

    const layouts = r.player.layouts
    await settle()
    assert.equal(r.player.layouts, layouts, 'nothing is laid out again while the fonts are still loading')
    fonts.status = 'loaded'
    await settle()
    assert.ok(r.player.layouts > layouts, 'the loaded fonts must update cached lyric dimensions')

    const settledLayouts = r.player.layouts
    await settle()
    assert.equal(r.player.layouts, settledLayouts, 'the wait ends once the fonts are loaded')

    fonts.status = 'loading'
    r.settings.lyricFontFamily = 'SimSun'
    await vue.nextTick()
    r.stop()
    fonts.status = 'loaded'
    const unmounted = r.player.layouts
    await settle()
    assert.equal(r.player.layouts, unmounted, 'unmounting cancels the wait')
  } finally { if (!r.player.disposed) r.stop() }
})

for (const [name, loadedAfterPass] of [['after the layout settles', Infinity], ['between layout passes', 2]]) {
  await test(`fonts first requested by the layout itself refresh the lyrics when they load ${name}`, async () => {
    // 排版时才用到的字体分片在帧回调里开始加载，WebKitGTK 不派发 loadingdone
    const r = await mount({ isPlaying: false, currentTimeMs: 5400 })
    const { fonts } = r.document
    let maskRefreshes = 0
    const group = {
      element: { parentElement: r.host, clientWidth: 600, clientHeight: 80 },
      onLineSizeChange() { maskRefreshes++ },
    }
    r.player.currentLyricGroups = [group]
    r.player.lyricGroupSize.set(group, [600, 80])
    try {
      r.settings.lyricFontFamily = 'KaiTi'
      await vue.nextTick()
      assert.equal(fonts.status, 'loaded', 'nothing is loading when the layout is scheduled')
      const calcLayout = r.player.calcLayout
      r.player.calcLayout = function () {
        fonts.status = 'loading'
        r.player.calcLayout = calcLayout
        return calcLayout.call(this)
      }
      for (let pass = 1; pass <= 6; pass++) {
        r.frame()
        if (pass === loadedAfterPass) fonts.status = 'loaded'
      }
      const refreshes = maskRefreshes
      fonts.status = 'loaded'
      await new Promise(resolve => setTimeout(resolve, 150))
      for (let index = 0; index < 6; index++) r.frame()
      assert.ok(maskRefreshes > refreshes, 'the loaded fonts must refresh the word masks')
    } finally { r.stop() }
  })
}

await test('visible restoration seeks even when the background watcher already consumed the current time', async () => {
  const r = await mount()
  try {
    r.document.visibilityState = 'hidden'
    await r.emit(r.document, 'visibilitychange')
    await r.setProps({ currentTimeMs: 1400 })
    r.clearCalls()
    r.document.visibilityState = 'visible'
    await r.emit(r.document, 'visibilitychange')
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[1400, true]])
  } finally { r.stop() }
})

await test('focus restoration seeks without a visibility event', async () => {
  const r = await mount()
  try {
    await r.emit(r.window, 'blur')
    await r.setProps({ currentTimeMs: 1400 })
    r.clearCalls()
    await r.emit(r.window, 'focus')
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[1400, true]])
  } finally { r.stop() }
})

await test('restoration reads the latest function clock and coalesces visibility and focus events', async () => {
  const clock = vue.ref(1000)
  const r = await mount({ currentTimeMs: () => clock.value })
  try {
    r.document.visibilityState = 'hidden'
    await r.emit(r.document, 'visibilitychange')
    clock.value = 1200
    await vue.nextTick()
    r.clearCalls()
    r.document.visibilityState = 'visible'
    r.document.dispatch('visibilitychange')
    r.window.dispatch('focus')
    clock.value = 1400
    await vue.nextTick()
    r.frame()
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[1400, true]])
    assert.equal(r.player.resumes, 1)
  } finally { r.stop() }
})

await test('focus restoration waits for a playback clock frame queued after the existing lyric frame', async () => {
  const clock = vue.ref(1000)
  const r = await mount({ currentTimeMs: () => clock.value })
  try {
    r.queueFrame(() => { clock.value = 1400 })
    r.window.dispatch('focus')
    r.frame()
    await vue.nextTick()
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[1400, true]])
  } finally { r.stop() }
})

await test('restoring a paused player aligns lyrics without resuming playback', async () => {
  const r = await mount({ isPlaying: false, currentTimeMs: 5000 })
  try {
    r.document.visibilityState = 'hidden'
    await r.emit(r.document, 'visibilitychange')
    r.clearCalls()
    r.document.visibilityState = 'visible'
    await r.emit(r.document, 'visibilitychange')
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[5000, true]])
    assert.equal(r.player.resumes, 0)
  } finally { r.stop() }
})

await test('restoration wakes a paused player after its idle frame loop has stopped', async () => {
  const r = await mount({ isPlaying: false, currentTimeMs: 5000 })
  try {
    r.frame(3000)
    assert.equal(r.frames.size, 0)
    r.clearCalls()
    await r.emit(r.window, 'focus')
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[5000, true]])
    assert.equal(r.player.resumes, 0)
    assert.ok(r.frames.size > 0)
  } finally { r.stop() }
})

for (const [name, overrides, expected] of [
  ['source offset', { lyricOffsetMs: 700 }, 1700],
  ['preview time and offset', { previewTimeMs: 2500, lyricOffsetMs: 700 }, 3200],
]) {
  await test(`foreground synchronization uses ${name}`, async () => {
    const r = await mount(overrides)
    try {
      await r.emit(r.window, 'focus')
      assert.deepEqual(r.player.times.filter(([, seek]) => seek), [[expected, true]])
    } finally { r.stop() }
  })
}

await test('focus while hidden does not restore lyric animations', async () => {
  const r = await mount()
  try {
    r.document.visibilityState = 'hidden'
    await r.emit(r.document, 'visibilitychange')
    r.clearCalls()
    await r.emit(r.window, 'focus')
    assert.deepEqual(r.player.times, [])
    assert.equal(r.player.resumes, 0)
  } finally { r.stop() }
})

await test('normal playback updates do not force seek on every frame', async () => {
  const r = await mount()
  try {
    for (let time = 1040; time <= 2000; time += 40) {
      await r.setProps({ currentTimeMs: time })
      r.frame()
    }
    assert.ok(r.player.times.some(([, seek]) => !seek))
    assert.deepEqual(r.player.times.filter(([, seek]) => seek), [])
  } finally { r.stop() }
})

await test('unmount removes foreground listeners and scheduled frames', async () => {
  const r = await mount()
  r.stop()
  r.clearCalls()
  assert.equal(r.window.listenerCount(), 0)
  assert.equal(r.document.listenerCount(), 0)
  assert.equal(r.host.listenerCount(), 0)
  assert.equal(r.frames.size, 0)
  r.window.dispatch('focus')
  r.document.dispatch('visibilitychange')
  assert.deepEqual(r.player.times, [])
})

console.log(`Lyrics foreground regressions: ${total - failed} passed, ${failed} failed`)
if (failed) process.exitCode = 1
