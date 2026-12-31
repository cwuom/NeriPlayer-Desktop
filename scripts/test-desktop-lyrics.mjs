import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { ref } from 'vue'
import { parse } from 'vue/compiler-sfc'
import { createI18n } from 'vue-i18n'
import ts from 'typescript'

async function loadModule(path, dependencies) {
  const source = await readFile(new URL(path, import.meta.url), 'utf8')
  let compiled = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.ES2022, target: ts.ScriptTarget.ES2022 },
  }).outputText
  compiled += `\n//# sourceURL=${path.split('/').at(-1)}.test.js\n`
  const key = `desktop-lyrics-test-${Math.random()}`
  if (dependencies) {
    globalThis[key] = dependencies
    compiled = compiled.replace(/import\s*\{([\s\S]*?)\}\s*from\s*['"]([^'"]+)['"];?/g, (_, bindings, specifier) => {
      assert.ok(specifier in dependencies, `unexpected dependency ${specifier}`)
      return `const { ${bindings.replace(/\bas\b/g, ':')} } = globalThis[${JSON.stringify(key)}][${JSON.stringify(specifier)}];`
    })
  }
  try {
    return await import(`data:text/javascript;base64,${Buffer.from(compiled).toString('base64')}`)
  } finally {
    delete globalThis[key]
  }
}

const styleModule = await loadModule('../src/modules/desktopLyrics/style.ts')
const timelineModule = await loadModule('../src/modules/desktopLyrics/timeline.ts')
const frameModule = await loadModule('../src/modules/desktopLyrics/frame.ts', { './style': styleModule, './timeline': timelineModule })
const { buildDesktopLyricsFrame } = frameModule
const track = { id: 'netease:123', title: '互通', artist: '歌手', durationMs: 5000 }
const lines = [
  { startMs: 1000, durationMs: 1000, text: '第一行', translation: 'first', words: [] },
  { startMs: 2000, durationMs: 1000, text: '', words: [{ startMs: 2000, durationMs: 500, text: '逐字' }] },
  { startMs: 3000, durationMs: 1000, text: '第三行', roman: 'dai san', words: [] },
]
const style = styleModule.normalizeDesktopLyricsStyle(null)
const frame = (positionMs, lyricOffsetMs = 0, extra = {}) => buildDesktopLyricsFrame({
  track, lines, positionMs, lyricOffsetMs, isPlaying: true, rate: 1.25, now: 50_000, accent: null, style, ...extra,
})
// 帧带当前行附近的几行（上一行 + 当前 + 后三行），歌词窗口自己按锚点插值
assert.deepEqual(frame(0).lines.map(line => line.text), ['第一行', '逐字', '第三行'], '前奏时带上开头几行')
assert.equal(frame(0).firstIndex, 0)
assert.equal(frame(2000).firstIndex, 0, '当前第二行时从上一行开始带')
assert.equal(frame(2000).lines[1].words[0].text, '逐字', '逐字时间轴随帧带过去')
assert.equal(frame(2000).lines[1].text, '逐字', '只有逐字的行用字拼出文本')
assert.equal(frame(1000).lines[0].translation, 'first')
assert.equal(frame(3000).lines.at(-1).roman, 'dai san')
assert.equal(frameModule.desktopLyricsLineIndex(lines, 1500, 500), 1, '主窗口按加了偏移的位置判断换行')
assert.equal(frameModule.desktopLyricsLineIndex(lines, 3500, -1500), 1, '负偏移从当前位置往前算')
assert.equal(frameModule.desktopLyricsLineIndex(lines, Number.NaN, 0), -1)
assert.deepEqual(
  [frame(2000).positionMs, frame(2000).anchorAt, frame(2000).rate, frame(2000).offsetMs, frame(2000).isPlaying],
  [2000, 50_000, 1.25, 0, true],
  '锚点：位置、墙钟、倍速、偏移',
)
assert.equal(frame(2000, 300).offsetMs, 300)
assert.equal(frame(0, 0, { rate: 0 }).rate, 1, '无效倍速按 1')
assert.equal(frame(0, 0, { accent: '#ABCDEF' }).accent, '#abcdef')
assert.equal(frame(0, 0, { accent: 'red; x: y' }).accent, '', '主题色只收 #rrggbb')
assert.equal(frame(0, 0, { style: { layout: 'double', fontSize: 999 } }).style.fontSize, 96, '外观在发帧前规整')
assert.equal(frame(0, 0, { locale: 'ja' }).locale, 'ja', '语言随帧传递到独立的歌词窗口')
assert.equal(frame(0, 0, { track: null, locale: 'zh-TW' }).locale, 'zh-TW', '没有播放曲目时仍同步语言')
assert.equal(frame(0).locale, undefined, '旧调用未传语言时保留可选字段兼容')
const many = Array.from({ length: 20 }, (_, index) => ({ startMs: index * 1000, durationMs: 1000, text: `L${index}`, words: [] }))
const windowed = buildDesktopLyricsFrame({ track, lines: many, positionMs: 10_500, lyricOffsetMs: 0, isPlaying: true, rate: 1, now: 0, accent: null, style })
assert.equal(windowed.firstIndex, 9)
assert.deepEqual(windowed.lines.map(line => line.text), ['L9', 'L10', 'L11', 'L12', 'L13'], '最多 5 行')
const empty = buildDesktopLyricsFrame({ track: null, lines, positionMs: 5000, lyricOffsetMs: 0, isPlaying: true, rate: 1, now: 1, accent: null, style })
assert.deepEqual([empty.trackId, empty.lines.length, empty.isPlaying], ['', 0, false])
const longWords = Array.from({ length: 400 }, (_, index) => ({ startMs: index, durationMs: 1, text: '字'.repeat(100) }))
const bounded = buildDesktopLyricsFrame({
  track: { ...track, title: 'x'.repeat(5000) },
  lines: [{ startMs: 0, durationMs: 1, text: '😀'.repeat(5000), translation: '\\'.repeat(5000), words: longWords }],
  positionMs: 0, lyricOffsetMs: 0, isPlaying: true, rate: 1, now: 0, accent: null, style,
})
assert.ok(Buffer.byteLength(bounded.title) <= 1024)
assert.ok(Buffer.byteLength(bounded.lines[0].text) <= 1024)
assert.ok(!/[\uD800-\uDBFF]$/.test(bounded.lines[0].text), 'truncation must not split a surrogate pair')
assert.equal(bounded.lines[0].words.length, 128, '每行最多 128 个字')
assert.ok(bounded.lines[0].words.every(word => Buffer.byteLength(word.text) <= 64))
const worst = buildDesktopLyricsFrame({
  track, positionMs: 1, lyricOffsetMs: 0, isPlaying: true, rate: 1, now: 0, accent: null, style,
  lines: [0, 1, 2, 3, 4].map(startMs => ({ startMs, durationMs: 1, text: '\u0001'.repeat(4096), translation: '\\'.repeat(4096), roman: '"'.repeat(4096), words: longWords })),
})
assert.ok(Buffer.byteLength(JSON.stringify(worst)) < 128 * 1024, 'escaped text must still fit the backend frame budget')

const playerCalls = []
const player = {
  currentTrack: track, livePositionMs: () => 1000, isPlaying: true,
  isPlaybackClockAdvancing: () => player.isPlaying,
  effectivePlaybackSpeed: () => 1,
  pause: async () => { playerCalls.push('pause') },
  resume: async () => { playerCalls.push('resume') },
  next: async () => { playerCalls.push('next') },
  previous: async () => { playerCalls.push('previous') },
}
const settings = { locale: 'ja', preferWordTimedLyrics: false, defaultLyricSource: 'automatic', desktopLyrics: undefined }
const watchers = []
const intervals = new Map()
const invocations = []
const listeners = {}
const listener = event => listeners['desktop-lyrics:closed'](event)
let releasedListeners = 0
let openedSettings = 0
let rejectOpen = false
let deferredOpens = false
const openRequests = []
let nativeSession = ''
let childExists = false
async function flushMicrotasks() { for (let i = 0; i < 6; i++) await Promise.resolve() }
// 桌面歌词不再自己取词：读正在播放页共用的那份，打开时登记为使用者，关闭时归还
const currentLyrics = {
  lines: [lines[0]],
  consumers: 0,
  acquire() {
    this.consumers++
    let released = false
    return () => { if (!released) { released = true; this.consumers-- } }
  },
}
const originalTimeout = globalThis.setTimeout
const originalClearTimeout = globalThis.clearTimeout
let timerId = 0
globalThis.setTimeout = callback => { intervals.set(++timerId, callback); return timerId }
globalThis.clearTimeout = id => intervals.delete(id)
try {
  const bridgeModule = await loadModule('../src/modules/desktopLyrics/bridge.ts', {
    vue: { ref: value => ({ value }) },
  })
  const { openDesktopLyricsWindow } = bridgeModule
  const vue = {
    watch: (_, callback, options) => {
      const watcher = { callback, stopped: false }
      watchers.push(watcher)
      if (options?.immediate) callback()
      return () => { watcher.stopped = true }
    },
  }
  const { installDesktopLyricsBridge } = await loadModule('../src/integrations/desktopLyrics.ts', {
    vue,
    '@/modules/desktopLyrics/playbackPoll': await loadModule('../src/modules/desktopLyrics/playbackPoll.ts', { vue }),
    '@tauri-apps/api/core': { invoke: async (command, args) => {
      invocations.push([command, args])
      if (command === 'open_desktop_lyrics' && rejectOpen) throw new Error('window creation failed')
      if (command === 'open_desktop_lyrics') {
        nativeSession = args.sessionId
        childExists = true
        if (deferredOpens) return new Promise(resolve => openRequests.push({ sessionId: args.sessionId, resolve }))
      }
      if (command === 'close_desktop_lyrics' && args.sessionId === nativeSession) childExists = false
    } },
    '@tauri-apps/api/event': { listen: async (name, handler) => {
      listeners[name] = handler
      return () => { releasedListeners++ }
    } },
    '@/stores/player': { usePlayerStore: () => player },
    '@/stores/settings': { useSettingsStore: () => settings },
    '@/stores/lyricOffset': { useLyricOffsetStore: () => ({ effectiveOffsetMs: () => 0 }) },
    '@/stores/currentLyrics': { useCurrentLyricsStore: () => currentLyrics },
    '@/modules/desktopLyrics/bridge': bridgeModule,
    '@/modules/desktopLyrics/frame': frameModule,
    '@/modules/desktopLyrics/style': styleModule,
    '@/modules/desktopLyrics/timeline': timelineModule,
    '@/utils/logger': { createLogger: () => ({ warn() {} }) },
    '@/utils/compat/uuid': { randomUuid: () => crypto.randomUUID() },
    '@/utils/logSanitizer': { summarizeLogError: String },
  })
  const dispose = installDesktopLyricsBridge({ openSettings: () => { openedSettings++ } })
  assert.equal(intervals.size, 0, 'inactive bridge must not start a timer')
  assert.equal(watchers.length, 0, 'inactive bridge must not fetch lyrics')
  assert.equal(currentLyrics.consumers, 0, 'inactive bridge must not ask for lyrics')
  await openDesktopLyricsWindow()
  await Promise.resolve()
  assert.equal(intervals.size, 1)
  assert.equal(watchers.length, 3, '歌词、锁定状态和播放轮询各一个')
  assert.equal(currentLyrics.consumers, 1, '打开后与正在播放页共用当前歌词')
  const firstFrame = invocations.filter(([command]) => command === 'publish_desktop_lyrics').at(-1)[1].frame
  assert.equal(firstFrame.lines[0].text, '第一行', '发出去的是共用的那份歌词')
  assert.equal(firstFrame.locale, 'ja', '首次发布使用主窗口选择的语言')
  const opened = invocations.find(([command]) => command === 'open_desktop_lyrics')[1]
  assert.equal(opened.bounds, null, '第一次打开没有保存的位置，由后端放到屏幕底部居中')
  assert.deepEqual(invocations.find(([command]) => command === 'set_desktop_lyrics_lock')[1].locked, false, '打开后同步锁定状态')
  const frameCount = invocations.filter(([command]) => command === 'publish_desktop_lyrics').length
  for (const tick of [...intervals.values()]) tick()
  await Promise.resolve()
  assert.equal(invocations.filter(([command]) => command === 'publish_desktop_lyrics').length, frameCount, '没变化时不发帧：歌词窗口自己插值')
  player.livePositionMs = () => 60_000
  for (const tick of [...intervals.values()]) tick()
  await Promise.resolve()
  assert.equal(invocations.filter(([command]) => command === 'publish_desktop_lyrics').length, frameCount + 1, 'seek 后位置对不上锚点，马上发新帧')
  player.livePositionMs = () => 1000
  for (const tick of [...intervals.values()]) tick()
  await flushMicrotasks()
  const beforeLocaleChange = invocations.filter(([command]) => command === 'publish_desktop_lyrics').length
  settings.locale = 'zh-TW'
  for (const tick of [...intervals.values()]) tick()
  await flushMicrotasks()
  const localizedFrames = invocations.filter(([command]) => command === 'publish_desktop_lyrics')
  assert.equal(localizedFrames.length, beforeLocaleChange + 1, '仅语言变化也会及时发布，不等待锚点刷新')
  assert.equal(localizedFrames.at(-1)[1].frame.locale, 'zh-TW')

  // 工具栏操作在主窗口执行
  listeners['desktop-lyrics:action']({ payload: { action: 'font-larger' } })
  assert.equal(settings.desktopLyrics.fontSize, 38)
  listeners['desktop-lyrics:action']({ payload: { action: 'cycle-layout' } })
  assert.equal(settings.desktopLyrics.layout, 'double')
  listeners['desktop-lyrics:action']({ payload: { action: 'toggle-play' } })
  listeners['desktop-lyrics:action']({ payload: { action: 'next' } })
  assert.deepEqual(playerCalls, ['pause', 'next'])
  listeners['desktop-lyrics:action']({ payload: { action: 'open-settings' } })
  assert.equal(openedSettings, 1)
  listeners['desktop-lyrics:action']({ payload: { action: 'lock' } })
  assert.equal(settings.desktopLyrics.locked, true)
  watchers[1].callback()
  assert.equal(invocations.filter(([command]) => command === 'set_desktop_lyrics_lock').at(-1)[1].locked, true, '锁定交给后端设置点击穿透')
  listeners['desktop-lyrics:bounds']({ payload: { x: 100.4, y: 900, width: 50, height: 200 } })
  assert.deepEqual(settings.desktopLyrics.bounds, { x: 100, y: 900, width: 360, height: 200 }, '记住位置，尺寸按下限规整')
  listeners['desktop-lyrics:bounds']({ payload: { x: 'nope' } })
  assert.deepEqual(settings.desktopLyrics.bounds, { x: 100, y: 900, width: 360, height: 200 }, '坏数据不覆盖已记住的位置')
  settings.desktopLyrics = undefined

  // 正在播放页换了歌词（逐字升级、编辑）：桌面歌词马上发新帧
  const beforeUpgrade = invocations.filter(([command]) => command === 'publish_desktop_lyrics').length
  currentLyrics.lines = [lines[1]]
  watchers[0].callback()
  await flushMicrotasks()
  const upgraded = invocations.filter(([command]) => command === 'publish_desktop_lyrics')
  assert.equal(upgraded.length, beforeUpgrade + 1)
  assert.equal(upgraded.at(-1)[1].frame.lines[0].words[0].text, '逐字')
  currentLyrics.lines = [lines[0]]

  const firstSession = invocations.find(([command]) => command === 'open_desktop_lyrics')[1].sessionId
  listener({ payload: { sessionId: firstSession } })
  assert.equal(intervals.size, 0)
  assert.equal(watchers[0].stopped, true)
  assert.equal(currentLyrics.consumers, 0, '关闭后归还当前歌词，没有界面时换歌不再取词')

  rejectOpen = true
  await assert.rejects(openDesktopLyricsWindow(), /window creation failed/)
  assert.equal(intervals.size, 0, 'failed window creation must clean up the timer')
  assert.equal(watchers.length, 6)
  assert.ok(watchers.every(watcher => watcher.stopped), 'failed window creation must stop every watcher')
  dispose()
  assert.equal(releasedListeners, 3, '关闭、工具栏操作、位置三个监听都要释放')
  assert.equal(intervals.size, 0)

  rejectOpen = false
  deferredOpens = true
  const disposeSingle = installDesktopLyricsBridge()
  const firstOpen = openDesktopLyricsWindow()
  const secondOpen = openDesktopLyricsWindow()
  await flushMicrotasks()
  assert.equal(openRequests.length, 1, 'concurrent clicks must share one native open request')
  openRequests[0].resolve()
  await Promise.all([firstOpen, secondOpen])
  assert.equal(intervals.size, 1)
  listener({ payload: { sessionId: crypto.randomUUID() } })
  assert.equal(intervals.size, 1, 'an old window destroy event cannot deactivate the current session')
  disposeSingle()
  assert.equal(intervals.size, 0)

  const disposeOld = installDesktopLyricsBridge()
  const oldOpen = openDesktopLyricsWindow()
  await flushMicrotasks()
  assert.equal(openRequests.length, 2)
  disposeOld()
  assert.equal(intervals.size, 0)
  const disposeNew = installDesktopLyricsBridge()
  const newOpen = openDesktopLyricsWindow()
  await flushMicrotasks()
  assert.equal(openRequests.length, 3)
  openRequests[2].resolve()
  await newOpen
  assert.equal(intervals.size, 1)
  openRequests[1].resolve()
  await oldOpen
  assert.equal(intervals.size, 1, 'late old open cleanup cannot stop the new bridge')
  assert.equal(childExists, true, 'session-bound cleanup must preserve a child adopted by the new bridge')
  const cleanup = invocations.filter(([command]) => command === 'close_desktop_lyrics').at(-1)[1]
  assert.equal(cleanup.sessionId, openRequests[1].sessionId)
  assert.notEqual(cleanup.sessionId, nativeSession)
  listener({ payload: { sessionId: openRequests[1].sessionId } })
  assert.equal(intervals.size, 1)
  disposeNew()
  assert.equal(intervals.size, 0)
  assert.equal(childExists, false)
  assert.equal(currentLyrics.consumers, 0, '每次打开登记的使用者都要归还')
} finally {
  globalThis.setTimeout = originalTimeout
  globalThis.clearTimeout = originalClearTimeout
}

const viewSource = await readFile(new URL('../src/views/DesktopLyricsView.vue', import.meta.url), 'utf8')
const viewScript = parse(viewSource).descriptor.scriptSetup.content
const viewParsed = ts.createSourceFile('DesktopLyricsView.ts', viewScript, ts.ScriptTarget.ES2022, true)
const acceptFrame = viewParsed.statements.find(statement => ts.isFunctionDeclaration(statement) && statement.name?.text === 'accept')
assert.ok(acceptFrame, 'exercise the real desktop lyrics frame receiver')
const i18nSource = await readFile(new URL('../src/i18n/index.ts', import.meta.url), 'utf8')
const i18nParsed = ts.createSourceFile('i18n.ts', i18nSource, ts.ScriptTarget.ES2022, true)
const localeDefinitions = i18nParsed.statements.filter(statement => (
  ts.isFunctionDeclaration(statement) && statement.name?.text === 'setLocale'
) || (
  ts.isVariableStatement(statement) && statement.declarationList.declarations.some(declaration => declaration.name.getText(i18nParsed) === 'SUPPORTED_LOCALES')
)).map(statement => statement.getText(i18nParsed).replace(/^export\s+/, ''))
assert.equal(localeDefinitions.length, 2, 'use the real locale setter and supported locales')
const receiverCompiled = ts.transpileModule([...localeDefinitions, acceptFrame.getText(viewParsed)].join('\n'), {
  compilerOptions: { target: ts.ScriptTarget.ES2022 },
}).outputText
for (const storedLocale of [null, 'zh-CN']) {
  const i18n = createI18n({ legacy: false, locale: storedLocale ?? 'en', messages: { 'zh-CN': {}, 'zh-TW': {}, en: {}, ja: {} } })
  const document = { documentElement: { lang: i18n.global.locale.value } }
  const writes = []
  const receive = new Function('i18n', 'document', 'localStorage', 'frame', 'lockedByEvent', 'emptyDesktopLyricsFrame', 'normalizeDesktopLyricsStyle', `${receiverCompiled}\nreturn accept`)(
    i18n, document, { setItem: (...args) => writes.push(args) }, ref(frameModule.emptyDesktopLyricsFrame()), ref(null), frameModule.emptyDesktopLyricsFrame, styleModule.normalizeDesktopLyricsStyle,
  )
  receive(frame(0))
  assert.equal(i18n.global.locale.value, storedLocale ?? 'en', '旧帧缺失语言时保留窗口原来的语言')
  for (const locale of ['ja', 'zh-TW', 'en', 'zh-CN']) {
    receive(frame(0, 0, { locale }))
    assert.equal(i18n.global.locale.value, locale, '共享目录或独立目录的歌词窗口都跟随主窗口语言')
    assert.equal(document.documentElement.lang, locale)
  }
  receive({ ...frame(0), locale: 'unsupported' })
  assert.equal(i18n.global.locale.value, 'zh-CN', '未知语言不能覆盖已选语言')
  assert.deepEqual(writes, [], '帧同步只更新当前窗口，不写独立目录的 localStorage')
}

console.log('desktop lyrics frame, locale and bridge lifecycle tests passed')
