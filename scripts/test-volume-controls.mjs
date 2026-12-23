import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import * as vue from 'vue'
import { compileStyleAsync, compileTemplate, parse } from 'vue/compiler-sfc'
import ts from 'typescript'

const sourceRoot = new URL('../src/', import.meta.url)
const sassOptions = { importers: [{ findFileUrl: url => (url.startsWith('@/') ? new URL(url.slice(2), sourceRoot) : null) }] }

async function volumeSlider(component, className) {
  const source = await readFile(new URL(`../src/components/${component}.vue`, import.meta.url), 'utf8')
  const descriptor = parse(source).descriptor
  function find(node) {
    if (node.tag === 'input' && node.props?.some(prop => prop.name === 'class' && prop.value?.content === className)) return node
    for (const child of node.children ?? []) {
      const result = find(child)
      if (result) return result
    }
  }
  const input = find(descriptor.template.ast)
  assert.ok(input, `${component} must render its volume slider`)
  const template = compileTemplate({
    source: input.loc.source, filename: `${component}.vue`, id: 'volume-controls-test',
    compilerOptions: { expressionPlugins: ['typescript'] },
  })
  assert.deepEqual(template.errors, [])
  const exports = {}
  new Function('require', 'exports', ts.transpileModule(template.code, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText)(name => { assert.equal(name, 'vue'); return vue }, exports)
  const player = vue.reactive({ volume: 0.5, setVolume(value) { this.volume = value } })
  const bindings = { player, t: key => key }
  if (component === 'MiniPlayer') {
    const script = ts.createSourceFile(`${component}.ts`, descriptor.scriptSetup.content, ts.ScriptTarget.ES2022, true)
    const percent = script.statements.filter(ts.isVariableStatement)
      .flatMap(statement => [...statement.declarationList.declarations])
      .find(declaration => ts.isIdentifier(declaration.name) && declaration.name.text === 'volumePercent')
    assert.ok(percent?.initializer, 'MiniPlayer must derive its displayed volume from player state')
    const computed = ts.transpileModule(`const actual = ${percent.initializer.getText(script)}`, {
      compilerOptions: { target: ts.ScriptTarget.ES2022 },
    }).outputText
    bindings.volumePercent = new Function('computed', 'player', `${computed}\nreturn actual`)(vue.computed, player)
  }
  const context = vue.proxyRefs(bindings)
  return { player, descriptor, render: () => exports.render(context, []) }
}

let failures = 0
async function test(name, run) {
  try { await run(); console.log(`passed: ${name}`) }
  catch (error) { failures++; console.error(`failed: ${name}: ${error.message}`) }
}

for (const [component, className, orientation] of [['NowPlaying', 'volume-slider', 'vertical'], ['MiniPlayer', 'mp-volume-slider', 'horizontal']]) {
  await test(`${component} keeps native range increases aligned with louder playback`, async () => {
    const slider = await volumeSlider(component, className)
    for (const [volume, nativeStep, expected] of [[0.5, 1, 0.51], [0.5, -1, 0.49], [0, 1, 0.01], [1, -1, 0.99]]) {
      slider.player.volume = volume
      const props = slider.render().props
      const nativeValue = Math.max(Number(props.min), Math.min(Number(props.max), props.value + nativeStep * Number(props.step)))
      props.onInput({ target: { value: String(nativeValue) } })
      assert.equal(slider.player.volume, expected)
    }
  })

  await test(`${component} puts louder where a ${orientation} control should have it`, async () => {
    const slider = await volumeSlider(component, className)
    const style = slider.descriptor.styles[0]
    // 样式可经 src 引用外部文件（NowPlaying 的样式在 now-playing/NowPlaying.scss）
    const styleSource = style.src
      ? await readFile(new URL(style.src, new URL(`../src/components/${component}.vue`, import.meta.url)), 'utf8')
      : style.content
    const compiled = await compileStyleAsync({
      source: styleSource, filename: `${component}.vue`, id: 'volume-controls-test',
      preprocessLang: style.lang, preprocessOptions: sassOptions,
    })
    assert.deepEqual(compiled.errors, [])
    let transform = 'none'
    compiled.rawResult.root.walkRules(rule => {
      if (rule.selector !== `.${className}`) return
      rule.walkDecls('transform', declaration => { transform = declaration.value })
    })
    // 播放条上的音量条是横的：不旋转，右端就是最大音量
    if (orientation === 'horizontal') {
      assert.equal(transform, 'none', 'a horizontal range already grows to the right')
      return
    }
    const rotation = /^rotate\(([-+\d.]+)(deg|rad|turn)\)$/.exec(transform)
    assert.ok(rotation, 'the horizontal range must rotate into a vertical control')
    const radians = Number(rotation[1]) * ({ deg: Math.PI / 180, rad: 1, turn: Math.PI * 2 })[rotation[2]]
    const minimum = { x: -50 * Math.cos(radians), y: -50 * Math.sin(radians) }
    const maximum = { x: 50 * Math.cos(radians), y: 50 * Math.sin(radians) }
    assert.ok(Math.abs(maximum.x - minimum.x) < 0.001, 'the range endpoints must align vertically')
    assert.ok(maximum.y < minimum.y, 'increasing the native range value must move the thumb upward')
  })
}

// 音量条抽出时时间让位，收回时时间回来：两处条件不一致，时间就会一直藏着，或者和音量条叠在一起
await test('MiniPlayer hides the time exactly while the volume drawer is out', async () => {
  const [style] = (await volumeSlider('MiniPlayer', 'mp-volume-slider')).descriptor.styles
  const compiled = await compileStyleAsync({
    source: style.content, filename: 'MiniPlayer.vue', id: 'volume-controls-test',
    preprocessLang: style.lang, preprocessOptions: sassOptions,
  })
  const states = matches => {
    const found = new Set()
    compiled.rawResult.root.walkRules(rule => {
      if (matches(rule)) for (const [state] of rule.selector.matchAll(/:(?:hover|active|focus[a-z-]*)/g)) found.add(state)
    })
    return [...found].sort()
  }
  const hidden = states(rule => /\.mp-time$/.test(rule.selector) && rule.nodes.some(node => node.prop === 'opacity' && node.value === '0'))
  assert.deepEqual(hidden, [':active', ':focus-visible', ':hover'])
  assert.deepEqual(states(rule => /^\.mp-volume:\S+(,\s*\.mp-volume:\S+)*$/.test(rule.selector)), hidden)
})

await test('MiniPlayer fills the track from mute to the current volume', async () => {
  const slider = await volumeSlider('MiniPlayer', 'mp-volume-slider')
  for (const [volume, expectedPercent] of [[0, 0], [0.25, 25], [0.5, 50], [1, 100]]) {
    slider.player.volume = volume
    assert.equal(slider.render().props.style?.['--volume'], `${expectedPercent}%`, 'the slider passes the current volume to its track')
  }
  const track = slider.descriptor.styles[0].content.match(/&::-webkit-slider-runnable-track \{([^}]*)\}/)?.[1] ?? ''
  const [fill, rest] = track.match(/linear-gradient\(to right, (.*?) var\(--volume, 0%\), (.*) var\(--volume, 0%\)\)/)?.slice(1) ?? []
  assert.equal(fill, 'var(--md-primary)', 'the filled portion starts at the minimum end in the theme primary color')
  assert.ok(rest && rest !== fill, 'the remaining track is drawn differently and meets the fill at the current volume')
})

// 悬停就会展开滑块，原生 title 提示再出现只会盖住滑块下方的百分比。WebKitGTK 在指针移入时
// 就定下提示文字，展开后再去掉 title 也挡不住，所以音量按钮不设 title，靠 aria-label 给读屏
for (const [component, wrapClass] of [['NowPlaying', 'volume-wrap'], ['MiniPlayer', 'mp-volume']]) {
  await test(`${component} volume button has no tooltip to cover its slider`, async () => {
    const source = await readFile(new URL(`../src/components/${component}.vue`, import.meta.url), 'utf8')
    function find(node) {
      if (node.tag === 'div' && node.props?.some(prop => prop.name === 'class' && prop.value?.content === wrapClass)) {
        return node.children.find(child => child.tag === 'button')
      }
      for (const child of node.children ?? []) {
        const result = find(child)
        if (result) return result
      }
    }
    const button = find(parse(source).descriptor.template.ast)
    assert.ok(button, `${component} must render a volume button inside .${wrapClass}`)
    const template = compileTemplate({
      source: button.loc.source, filename: `${component}.vue`, id: 'volume-tooltip-test',
      compilerOptions: { expressionPlugins: ['typescript'] },
    })
    assert.deepEqual(template.errors, [])
    const exports = {}
    new Function('require', 'exports', ts.transpileModule(template.code, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
    }).outputText)(name => { assert.equal(name, 'vue'); return vue }, exports)
    const noop = () => {}
    const state = vue.reactive({ showVolumeSlider: false })
    const context = vue.proxyRefs({
      get showVolumeSlider() { return state.showVolumeSlider },
      t: key => (key === 'player.volume' ? 'Volume' : key),
      player: { volume: 0.5 },
      volumeIcon: 'volume_up',
      volumeHover: { pointerEnter: noop, pointerLeave: noop, click: noop },
      toggleVolumeSlider: noop, toggleToolbarPanel: noop, triggerControlFeedbackPulse: noop, onVolumeWheel: noop, toggleMute: noop,
    })
    for (const open of [false, true]) {
      state.showVolumeSlider = open
      const props = exports.render(context, []).props
      assert.equal(props.title, undefined, 'a native tooltip would cover the slider that hovering opens')
      assert.ok(props['aria-label'], 'screen readers keep the label')
    }
  })
}

if (failures) process.exitCode = 1
