import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import { resolve, dirname } from 'node:path'
import ts from 'typescript'

const require = createRequire(import.meta.url)
const coreRoot = resolve('vendor/applemusic-like-lyrics/packages/core/src')
const modules = new Map()
function loadCore(relativePath) {
  const file = resolve(coreRoot, relativePath)
  if (modules.has(file)) return modules.get(file)
  const exports = {}
  modules.set(file, exports)
  const compiled = ts.transpileModule(readFileSync(file, 'utf8'), {
    compilerOptions: { target: ts.ScriptTarget.ES2022, module: ts.ModuleKind.CommonJS, esModuleInterop: true },
  }).outputText
  new Function('require', 'exports', compiled)(name => {
    if (name.startsWith('#utils/')) return loadCore(`utils/${name.slice(7)}`)
    if (name.startsWith('#lyric/')) return loadCore(`lyric-player/${name.slice(7)}`)
    if (name.startsWith('#styles/')) return { emphasize: 'emphasize', emphasizeWrapper: 'emphasizeWrapper' }
    if (name.startsWith('.')) return loadCore(resolve(dirname(file), name))
    return require(name)
  }, exports)
  return exports
}

const { Spring } = loadCore('utils/spring.ts')
const { LyricLineGroupBase } = loadCore('lyric-player/base/group.ts')
const { LyricLineBase } = loadCore('lyric-player/base/line.ts')
const { LyricLineEl } = loadCore('lyric-player/dom/lyric-line.ts')
class TestLyricGroup extends LyricLineGroupBase {
  lyricPlayer = {
    getEnableSpring: () => true,
    getEnableScale: () => true,
    getIsPlaying: () => true,
    getAlwaysPostpositionBackground: () => false,
  }
  renderStyles() { this.renderedTop = this.posY.getCurrentPosition() }
  get isInSight() { return true }
}

let cases = 0
let failures = 0
function regression(name, run) {
  try {
    run()
    cases++
    console.log(`ok - ${name}`)
  } catch (error) {
    failures++
    console.error(`not ok - ${name}\n${error.stack}`)
  }
}

regression('forced lyric layout cancels an older queued scroll out of the viewport', () => {
  const group = new TestLyricGroup({ setTransform() {}, update() {} })
  group.setTransform(-900, false, 0.2, true, 1, 0)
  group.setTransform(180, true, 0, true, 1, 0)
  for (let frame = 0; frame < 120; frame++) {
    group.update(1 / 60)
    assert.equal(group.renderedTop, 180, `frame ${frame}: forced current line must stay at its new anchor`)
  }
})

regression('forcing a position clears a delayed spring parameter change', () => {
  const spring = new Spring(0)
  spring.updateParams({ stiffness: 220, damping: 30 }, 0.2)
  spring.setPosition(180)
  assert.equal(spring.arrived(), true)
  spring.update(1)
  assert.equal(spring.getCurrentPosition(), 180)
})

regression('ordinary delayed lyric scrolling still moves to its target', () => {
  const spring = new Spring(180)
  spring.setTargetPosition(240, 0.2)
  spring.update(0.1)
  assert.equal(spring.getCurrentPosition(), 180)
  spring.update(0.2)
  spring.update(3)
  assert.ok(Math.abs(spring.getCurrentPosition() - 240) < 0.01)
})

regression('lowering the long note threshold includes shorter Chinese and English notes', () => {
  for (const word of ['长', 'call']) {
    const note = { word, startTime: 0, endTime: 750 }
    assert.equal(LyricLineBase.shouldEmphasize(note), false)
    assert.equal(LyricLineBase.shouldEmphasize(note, 700), true)
    assert.equal(LyricLineBase.shouldEmphasize(note, 1000), false)
  }
  assert.equal(LyricLineBase.shouldEmphasize({ word: 'call', startTime: 0, endTime: 700 }, 700), true)
  assert.equal(LyricLineBase.shouldEmphasize({ word: 'call', startTime: 0, endTime: 699 }, 700), false)
})

regression('the rendered word uses the configured threshold without altering its timing', () => {
  class Element {
    children = []
    classes = new Set()
    classList = { add: value => this.classes.add(value) }
    appendChild(child) { this.children.push(child) }
    animate() { return { pause() {} } }
  }
  globalThis.document = { createElement: () => new Element(), createTextNode: text => ({ textContent: text }) }
  let threshold = '700'
  globalThis.getComputedStyle = () => ({ getPropertyValue: () => threshold })
  const note = { word: 'call', startTime: 0, endTime: 750 }
  const line = Object.assign(Object.create(LyricLineEl.prototype), {
    lyricLine: { words: [note], startTime: 0, endTime: 750, isBG: false },
    lyricPlayer: { getElement: () => new Element(), processObsceneWord: word => word.word },
    splittedWords: [],
  })
  line.buildWord(note, new Element(), false, false)
  assert.equal(line.splittedWords[0].shouldEmphasize, true)
  assert.equal(line.splittedWords[0].endTime, 750)
  threshold = '1000'
  line.splittedWords = []
  line.buildWord(note, new Element(), false, false)
  assert.equal(line.splittedWords[0].shouldEmphasize, false)
  threshold = 'invalid'
  line.splittedWords = []
  line.buildWord(note, new Element(), false, false)
  assert.equal(line.splittedWords[0].shouldEmphasize, false)
})

// WebKit 在悬停触发样式重算时会把 composite: add 的结果再叠到自己身上，已唱的字会整行上下跳
regression('the sung word lift replaces the transform instead of adding to it', () => {
  const calls = []
  const wordEl = { animate: (frames, options) => { calls.push({ frames, options }); return { pause() {} } } }
  for (const isBG of [false, true]) {
    const line = Object.assign(Object.create(LyricLineEl.prototype), { lyricLine: { startTime: 1000, isBG } })
    line.initFloatAnimation({ word: '年', startTime: 1300, endTime: 1600 }, wordEl)
  }
  assert.deepEqual(calls.map(({ options }) => options.composite), ['replace', 'replace'])
  assert.deepEqual(calls.map(({ frames }) => frames.at(-1).transform), ['translateY(-0.05em)', 'translateY(-0.1em)'])
  assert.deepEqual(calls.map(({ options }) => [options.delay, options.duration, options.fill]), [[300, 1000, 'both'], [300, 1000, 'both']])
})

// 每写一次内联样式浏览器都要重新解析，值没变也一样；整首歌的行每帧都写会堆出几百 MB 临时对象
class StyledElement {
  writes = 0
  values = {}
  children = []
  classList = { add() {}, remove() {}, toggle() {} }
  style = new Proxy({ setProperty: (name, value) => { this.writes++; this.values[name] = value } }, {
    get: (target, name) => target[name] ?? this.values[name],
    set: (_, name, value) => { this.writes++; this.values[name] = value; return true },
  })
  setAttribute(name, value) { assert.equal(name, 'style'); this.writes++; this.values = { text: value } }
  appendChild(child) { this.children.push(child) }
}
const springPlayer = {
  getEnableSpring: () => true, getEnableScale: () => true, getIsPlaying: () => true,
  getAlwaysPostpositionBackground: () => false, resizeObserver: { observe() {} },
}

regression('a lyric line that stands still writes no style at all', () => {
  const { LyricLineGroup } = loadCore('lyric-player/dom/lyric-group.ts')
  globalThis.document = { createElement: () => new StyledElement() }
  globalThis.window = { innerHeight: 800 }
  const group = new LyricLineGroup(springPlayer, { getElement: () => new StyledElement(), setTransform() {}, update() {} })
  group.show = group.hide = () => {}
  Object.defineProperty(group, 'isInSight', { value: true })
  group.setTransform(180, true, 0, false, 0.5, 2)
  assert.deepEqual(group.element.values, { transform: 'translateY(180.0px)', opacity: '0.5', filter: 'blur(2px)' })
  group.element.writes = 0
  for (let frame = 0; frame < 320; frame++) group.update(1 / 320)
  assert.equal(group.element.writes, 0)

  group.setTransform(120, false, 0, true, 1, 0)
  const seen = new Set()
  for (let frame = 0; frame < 320 * 4; frame++) {
    group.update(1 / 320)
    seen.add(group.element.values.transform)
  }
  assert.ok(seen.size > 30, `scrolling stays smooth, saw ${seen.size} positions`)
  assert.deepEqual(group.element.values, { transform: 'translateY(120.0px)', opacity: '1', filter: 'blur(0px)' })
  group.element.writes = 0
  for (let frame = 0; frame < 320; frame++) group.update(1 / 320)
  assert.equal(group.element.writes, 0)
})

regression('word brightness survives a rewrite of the whole line style', () => {
  const element = new StyledElement()
  const line = Object.assign(Object.create(LyricLineEl.prototype), {
    element, built: true, blur: 0, delay: 0, lastStyle: '', lyricPlayer: springPlayer, renderMode: 0,
    lineTransforms: { scale: new Spring(100) },
    currentBrightAlpha: 0.2, currentDarkAlpha: 0.2, targetBrightAlpha: 0.2, targetDarkAlpha: 0.2,
  })
  const settle = () => { for (let frame = 0; frame < 320 * 4; frame++) line.update(1 / 320) }
  settle()
  const alphas = () => [element.values['--bright-mask-alpha'], element.values['--dark-mask-alpha']]
  const before = alphas()
  assert.ok(before.every(Boolean), `both alphas are written, got ${before}`)
  element.writes = 0
  settle()
  assert.equal(element.writes, 0)

  // 只有模糊变了，亮度没变：整段样式重写后变量仍要在
  line.blur = 3
  line.update(1 / 320)
  assert.ok(element.values.text.includes('blur(3px)'))
  assert.deepEqual(alphas(), before)
})

regression('a settled spring follows a new target, also a delayed one and new parameters', () => {
  const spring = new Spring(0)
  spring.update(5)
  spring.setTargetPosition(50, 0.2)
  for (let frame = 0; frame < 300; frame++) spring.update(1 / 60)
  assert.equal(spring.getCurrentPosition(), 50)
  spring.updateParams({ stiffness: 200 })
  spring.setTargetPosition(10)
  spring.update(1 / 60)
  assert.notEqual(spring.getCurrentPosition(), 50)
  for (let frame = 0; frame < 300; frame++) spring.update(1 / 60)
  assert.equal(spring.getCurrentPosition(), 10)
})

console.log(`${cases} lyric animation regressions passed, ${failures} failed`)
if (failures) process.exitCode = 1
