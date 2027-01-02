// 回归 #232：页面容器用 `> * { max-width: 1480px; margin-left/right: auto }` 把内容居中，
// 直接子元素再写 `margin: 0 0 20px` 会把左右 auto 清零，窗口宽过 1480px 后这一块贴在最左边，与标题错开。
// 这里编译真实模板和样式，检查每个直接子元素的左右外边距仍跟着内容列
import assert from 'node:assert/strict'
import { readFile, readdir } from 'node:fs/promises'
import { join } from 'node:path'
import { fileURLToPath, pathToFileURL } from 'node:url'
import { parse } from 'vue/compiler-sfc'
import { compileString } from 'sass'

const root = fileURLToPath(new URL('../src/', import.meta.url))
const COLUMN = '1480px'
const CONTAINERS = ['library-view', 'explore-view', 'detail-view']
// 吸顶栏本来就要铺满整个页面宽度
const FULL_BLEED = new Set(['detail-header'])
// 这些标签不产生自己的元素，里面的内容才是容器的直接子元素
const TRANSPARENT = new Set(['template', 'Transition', 'KeepAlive'])
const ELEMENT = 1

const classesOf = node => node.props.find(prop => prop.name === 'class' && prop.value)?.value.content.split(/\s+/) ?? []

function directChildren(node) {
  return node.children.filter(child => child.type === ELEMENT)
    .flatMap(child => TRANSPARENT.has(child.tag) ? directChildren(child) : [child])
}

function columnClasses(node) {
  const own = node.type === ELEMENT && classesOf(node).some(name => CONTAINERS.includes(name))
    ? directChildren(node).flatMap(classesOf) : []
  return [...own, ...(node.children ?? []).filter(child => child.type === ELEMENT).flatMap(columnClasses)]
}

// 按空格拆开简写，括号里的空格不算
function splitValue(value) {
  const parts = ['']
  let depth = 0
  for (const char of value.replace(/!important/, '').trim()) {
    if (char === '(') depth++
    if (char === ')') depth--
    if (char === ' ' && depth === 0) parts.push('')
    else parts[parts.length - 1] += char
  }
  return parts.filter(Boolean)
}

function horizontalMargins(property, value) {
  const parts = splitValue(value)
  if (property === 'margin') return [parts[1] ?? parts[0], parts[3] ?? parts[1] ?? parts[0]]
  return /^margin-(left|right|inline(-start|-end)?)$/.test(property) ? parts : []
}

const followsColumn = value => value === 'auto' || value.includes(COLUMN)

function brokenRules(css, classes) {
  const broken = []
  for (const [, selectors, body] of css.replace(/\/\*[\s\S]*?\*\//g, '').matchAll(/([^{};]+)\{([^{}]*)\}/g)) {
    const hit = selectors.split(',').map(part => part.trim())
      .find(part => (part.split(/[\s>+~]+/).pop().match(/\.[\w-]+/g) ?? []).some(name => classes.has(name.slice(1))))
    if (!hit) continue
    for (const declaration of body.split(';')) {
      const [property, ...rest] = declaration.split(':')
      const value = rest.join(':').trim()
      if (!horizontalMargins(property.trim(), value).every(followsColumn)) broken.push(`${hit} { ${property.trim()}: ${value} }`)
    }
  }
  return broken
}

// 先确认检查本身认得出 #232 的写法，也放过正确的写法
const sample = new Set(['tabs'])
assert.equal(brokenRules('.tabs { margin: 0 0 20px !important; }', sample).length, 1)
assert.equal(brokenRules('.page > .tabs { margin-left: 0; }', sample).length, 1)
assert.deepEqual(brokenRules(`.tabs { margin: 0 auto 20px; } .tabs { margin-left: max(0px, calc((100% - ${COLUMN}) / 2)); } .tabs .icon { margin: 0; }`, sample), [])

const importers = [{ findFileUrl: url => url.startsWith('@/') ? new URL(url.slice(2), pathToFileURL(root)) : null }]
const offenders = []
const checked = new Set()
for (const entry of await readdir(root, { recursive: true })) {
  if (!entry.endsWith('.vue')) continue
  const file = join(root, entry)
  const { descriptor } = parse(await readFile(file, 'utf8'), { filename: file })
  if (!descriptor.template?.ast) continue
  const classes = new Set(columnClasses(descriptor.template.ast).filter(name => !FULL_BLEED.has(name)))
  if (!classes.size) continue
  checked.add(entry.replaceAll('\\', '/'))
  for (const style of descriptor.styles) {
    const path = style.src ? join(file, '..', style.src) : file
    const content = style.src ? await readFile(path, 'utf8') : style.content
    const css = style.lang === 'scss' ? compileString(content, { url: pathToFileURL(path), importers }).css : content
    offenders.push(...brokenRules(css, classes).map(rule => `src/${entry}: ${rule}`))
  }
}

for (const view of ['views/LibraryView.vue', 'views/ExploreView.vue', 'views/NeteasePlaylistView.vue']) {
  assert.ok(checked.has(view), `${view} was not checked; its page container changed`)
}
assert.deepEqual(offenders, [], `blocks leave the ${COLUMN} content column in wide windows (set margin-top / margin-bottom instead of the shorthand):\n${offenders.join('\n')}`)

// 内嵌的下载页是音乐库的直接子元素，不限宽就会铺满整页，同样与标题错开
const downloads = await readFile(join(root, 'views/DownloadsView.vue'), 'utf8')
const embedded = /\.downloads-view\.embedded \{([^}]*)\}/.exec(downloads)
assert.ok(embedded, '.downloads-view.embedded rule missing')
assert.match(embedded[1], new RegExp(`max-width:\\s*${COLUMN};`), 'embedded downloads must stay inside the content column')

console.log(`content column alignment: ok (${checked.size} pages)`)
